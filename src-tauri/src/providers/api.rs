//! API-key providers (SPEC §5.1 "Later" row): direct vision API calls for
//! users without a CLI. Keys are read from environment variables only and
//! never stored, logged or shown (CLAUDE.md: no credentials stored).
//!
//! Anthropic follows the Messages API reference (anthropic-version
//! 2026-10-21, structured outputs via `output_config.format`). The OpenAI and
//! Gemini shapes are built from their public REST docs and covered by
//! fixture tests only: they are marked experimental until tested with a key.

use base64::Engine;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{
    CallOutput, ModelInfo, OcrProvider, ProviderId, ProviderStatus, RunError, StageRequest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Anthropic,
    OpenAi,
    Gemini,
}

const ANTHROPIC_VERSION: &str = "2026-10-21";
const ANTHROPIC_DEFAULT: &str = "claude-opus-5-5";
/// Server-side refusal fallback ("default" routing), enabled on the models
/// that support it so a policy decline is retried on a fallback model.
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const FALLBACK_MODELS: [&str; 2] = ["claude-opus-5-5", "claude-sonnet-5-5"];
const MAX_IMAGE_BYTES: usize = 4_500_000;
const RETRIES: usize = 2;

impl Api {
    pub fn id(self) -> ProviderId {
        match self {
            Api::Anthropic => ProviderId::Anthropic,
            Api::OpenAi => ProviderId::OpenAi,
            Api::Gemini => ProviderId::Gemini,
        }
    }

    pub fn env_vars(self) -> &'static [&'static str] {
        match self {
            Api::Anthropic => &["ANTHROPIC_API_KEY"],
            Api::OpenAi => &["OPENAI_API_KEY"],
            Api::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        }
    }

    fn name(self) -> &'static str {
        match self {
            Api::Anthropic => "Anthropic API",
            Api::OpenAi => "OpenAI API",
            Api::Gemini => "Gemini API",
        }
    }

    /// Which variable holds the key (never the key itself).
    fn key_source(self) -> Option<(&'static str, String)> {
        self.env_vars().iter().find_map(|v| {
            std::env::var(v)
                .ok()
                .filter(|k| !k.trim().is_empty())
                .map(|k| (*v, k))
        })
    }
}

pub struct ApiProvider {
    pub api: Api,
}

/// What we send: url, headers (without the key) and body.
#[derive(Debug)]
pub struct HttpRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Value,
}

/// Image bytes as sent: PNG if small enough, else JPEG.
pub fn image_payload(png: &[u8]) -> Result<(&'static str, Vec<u8>), String> {
    if png.len() <= MAX_IMAGE_BYTES {
        return Ok(("image/png", png.to_vec()));
    }
    let img = image::load_from_memory(png).map_err(|e| e.to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&image::DynamicImage::ImageRgb8(img.to_rgb8()))
        .map_err(|e| e.to_string())?;
    Ok(("image/jpeg", out.into_inner()))
}

pub fn build_request(
    api: Api,
    model: &str,
    prompt: &str,
    images: &[(&str, &[u8])],
    schema: &Value,
) -> HttpRequest {
    let b64: Vec<(&str, String)> = images
        .iter()
        .map(|(mt, bytes)| (*mt, base64::engine::general_purpose::STANDARD.encode(bytes)))
        .collect();
    let many = b64.len() > 1;
    match api {
        Api::Anthropic => {
            let mut content = Vec::new();
            for (i, (mt, data)) in b64.iter().enumerate() {
                if many {
                    content.push(json!({"type": "text", "text": format!("Image {}:", i + 1)}));
                }
                content.push(json!({"type": "image", "source": {"type": "base64", "media_type": mt, "data": data}}));
            }
            content.push(json!({"type": "text", "text": prompt}));
            let mut body = json!({
                "model": model,
                "max_tokens": 16000,
                "messages": [{"role": "user", "content": content}],
                "output_config": {"format": {"type": "json_schema", "schema": schema}, "effort": "medium"},
            });
            let mut headers = vec![(
                "anthropic-version".to_string(),
                ANTHROPIC_VERSION.to_string(),
            )];
            if FALLBACK_MODELS.contains(&model) {
                body["fallbacks"] = json!("default");
                headers.push(("anthropic-beta".into(), FALLBACK_BETA.into()));
            }
            HttpRequest {
                url: "https://api.anthropic.com/v1/messages".into(),
                headers,
                body,
            }
        }
        Api::OpenAi => {
            let mut content = vec![json!({"type": "input_text", "text": prompt})];
            for (mt, data) in &b64 {
                content.push(
                    json!({"type": "input_image", "image_url": format!("data:{mt};base64,{data}")}),
                );
            }
            HttpRequest {
                url: "https://api.openai.com/v1/responses".into(),
                headers: vec![],
                body: json!({
                    "model": model,
                    "input": [{"role": "user", "content": content}],
                    "text": {"format": {"type": "json_schema", "name": "akkhara_output", "schema": schema, "strict": true}},
                }),
            }
        }
        Api::Gemini => {
            let mut parts = Vec::new();
            for (mt, data) in &b64 {
                parts.push(json!({"inline_data": {"mime_type": mt, "data": data}}));
            }
            parts.push(json!({"text": prompt}));
            HttpRequest {
                url: format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"),
                headers: vec![],
                body: json!({
                    "contents": [{"role": "user", "parts": parts}],
                    "generationConfig": {"responseMimeType": "application/json", "responseJsonSchema": schema},
                }),
            }
        }
    }
}

fn auth_header(api: Api, key: &str) -> (String, String) {
    match api {
        Api::Anthropic => ("x-api-key".into(), key.into()),
        Api::OpenAi => ("Authorization".into(), format!("Bearer {key}")),
        Api::Gemini => ("x-goog-api-key".into(), key.into()),
    }
}

#[derive(Debug, PartialEq)]
pub enum ApiError {
    /// Worth retrying after the wait (rate limit, overload, server error).
    Retry(Duration, String),
    Fatal(String),
}

fn error_message(body: &Value) -> String {
    body.pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("unknown error")
        .chars()
        .take(300)
        .collect()
}

/// Interpret an HTTP response. `retry_after` is the header value in seconds.
pub fn parse_response(
    api: Api,
    status: u16,
    body: &str,
    retry_after: Option<u64>,
) -> Result<CallOutput, ApiError> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let var = api.env_vars()[0];
    match status {
        200..=299 => {}
        401 => {
            return Err(ApiError::Fatal(format!(
                "{} rejected the API key in {var}. Check the key.",
                api.name()
            )))
        }
        402 => {
            return Err(ApiError::Fatal(format!(
                "{} billing problem: {}",
                api.name(),
                error_message(&v)
            )))
        }
        403 => {
            return Err(ApiError::Fatal(format!(
                "{} denied access: {}",
                api.name(),
                error_message(&v)
            )))
        }
        429 | 500..=599 => {
            let wait = Duration::from_secs(
                retry_after
                    .unwrap_or(if status == 429 { 20 } else { 5 })
                    .min(120),
            );
            let what = match status {
                429 => "rate limit reached",
                529 => "overloaded",
                _ => "server error",
            };
            return Err(ApiError::Retry(
                wait,
                format!("{} {what}: {}", api.name(), error_message(&v)),
            ));
        }
        _ => {
            return Err(ApiError::Fatal(format!(
                "{} error {status}: {}",
                api.name(),
                error_message(&v)
            )))
        }
    }
    let text = match api {
        Api::Anthropic => {
            if v.get("stop_reason").and_then(Value::as_str) == Some("refusal") {
                let cat = v
                    .pointer("/stop_details/category")
                    .and_then(Value::as_str)
                    .unwrap_or("unspecified");
                return Err(ApiError::Fatal(format!(
                    "The model declined this page (category: {cat})."
                )));
            }
            v.get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|b| b["type"] == "text")
                .filter_map(|b| b["text"].as_str())
                .collect::<String>()
        }
        Api::OpenAi => {
            let items = v
                .get("output")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let parts: Vec<&Value> = items
                .iter()
                .filter(|i| i["type"] == "message")
                .flat_map(|i| i["content"].as_array().into_iter().flatten())
                .collect();
            if let Some(r) = parts.iter().find(|p| p["type"] == "refusal") {
                return Err(ApiError::Fatal(format!(
                    "The model declined this page: {}",
                    r["refusal"].as_str().unwrap_or("")
                )));
            }
            parts
                .iter()
                .filter(|p| p["type"] == "output_text")
                .filter_map(|p| p["text"].as_str())
                .collect()
        }
        Api::Gemini => {
            if let Some(reason) = v
                .pointer("/promptFeedback/blockReason")
                .and_then(Value::as_str)
            {
                return Err(ApiError::Fatal(format!(
                    "The model declined this page ({reason})."
                )));
            }
            let cand = v.pointer("/candidates/0").cloned().unwrap_or(Value::Null);
            if cand["finishReason"] == "SAFETY" {
                return Err(ApiError::Fatal(
                    "The model declined this page (SAFETY).".into(),
                ));
            }
            cand.pointer("/content/parts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|p| p["text"].as_str())
                .collect()
        }
    };
    if text.trim().is_empty() {
        return Err(ApiError::Fatal(format!("{} returned no text.", api.name())));
    }
    let usage = v
        .get("usage")
        .or_else(|| v.get("usageMetadata"))
        .cloned()
        .unwrap_or(Value::Null);
    Ok(CallOutput { text, usage })
}

pub fn parse_models(api: Api, body: &str) -> Vec<ModelInfo> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let mut out: Vec<ModelInfo> = match api {
        Api::Anthropic => v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| {
                let id = m["id"].as_str()?.to_string();
                Some(ModelInfo {
                    label: m["display_name"].as_str().unwrap_or(&id).to_string(),
                    id,
                    default: false,
                })
            })
            .collect(),
        Api::OpenAi => v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str())
            .filter(|id| id.starts_with("gpt-"))
            .map(|id| ModelInfo {
                id: id.into(),
                label: id.into(),
                default: false,
            })
            .collect(),
        Api::Gemini => v["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| {
                m["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == "generateContent"))
            })
            .filter_map(|m| {
                let id = m["name"]
                    .as_str()?
                    .trim_start_matches("models/")
                    .to_string();
                Some(ModelInfo {
                    label: m["displayName"].as_str().unwrap_or(&id).to_string(),
                    id,
                    default: false,
                })
            })
            .collect(),
    };
    let preferred = out
        .iter()
        .position(|m| api == Api::Anthropic && m.id == ANTHROPIC_DEFAULT)
        .or(if out.is_empty() { None } else { Some(0) });
    if let Some(i) = preferred {
        out[i].default = true;
    }
    out
}

fn models_url(api: Api) -> &'static str {
    match api {
        Api::Anthropic => "https://api.anthropic.com/v1/models?limit=100",
        Api::OpenAi => "https://api.openai.com/v1/models",
        Api::Gemini => "https://generativelanguage.googleapis.com/v1beta/models?pageSize=200",
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(timeout))
        .build()
        .into()
}

/// One HTTP exchange on a worker thread, so cancel returns at once (the
/// abandoned request finishes in the background and is discarded).
fn send(
    api: Api,
    key: &str,
    req: &HttpRequest,
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<CallOutput, ApiError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (url, mut headers, body) = (req.url.clone(), req.headers.clone(), req.body.clone());
    headers.push(auth_header(api, key));
    std::thread::spawn(move || {
        let mut r = agent(timeout).post(&url);
        for (k, v) in &headers {
            r = r.header(k.as_str(), v.as_str());
        }
        let result = r
            .send_json(&body)
            .map_err(|e| e.to_string())
            .and_then(|mut resp| {
                let status = resp.status().as_u16();
                let retry = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|h| h.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok());
                resp.body_mut()
                    .with_config()
                    .limit(32 * 1024 * 1024)
                    .read_to_string()
                    .map(|t| (status, t, retry))
                    .map_err(|e| e.to_string())
            });
        let _ = tx.send(result);
    });
    let started = Instant::now();
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(ApiError::Fatal("cancelled".into()));
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Ok((status, text, retry))) => return parse_response(api, status, &text, retry),
            Ok(Err(e)) => {
                return Err(ApiError::Retry(
                    Duration::from_secs(3),
                    format!("{}: network error: {e}", api.name()),
                ))
            }
            Err(_) if started.elapsed() > timeout + Duration::from_secs(5) => {
                return Err(ApiError::Fatal("timeout".into()))
            }
            Err(_) => {}
        }
    }
}

impl OcrProvider for ApiProvider {
    fn id(&self) -> ProviderId {
        self.api.id()
    }

    fn check(&self) -> ProviderStatus {
        let src = self.api.key_source();
        ProviderStatus {
            id: self.api.id(),
            found: src.is_some(),
            path: src.map(|(var, _)| format!("API key from {var}")),
            version: None,
            warning: (self.api != Api::Anthropic)
                .then(|| "Experimental: not yet tested with a live key.".to_string()),
        }
    }

    fn list_models(&self) -> Vec<ModelInfo> {
        let listed = self.api.key_source().and_then(|(_, key)| {
            let (k, v) = auth_header(self.api, &key);
            let mut r = agent(Duration::from_secs(20))
                .get(models_url(self.api))
                .header(k.as_str(), v.as_str());
            if self.api == Api::Anthropic {
                r = r.header("anthropic-version", ANTHROPIC_VERSION);
            }
            let mut resp = r.call().ok()?;
            (resp.status().as_u16() == 200).then_some(())?;
            let models = parse_models(self.api, &resp.body_mut().read_to_string().ok()?);
            (!models.is_empty()).then_some(models)
        });
        listed.unwrap_or_else(|| match self.api {
            Api::Anthropic => [
                ("claude-opus-5-5", "Claude Opus 5.5 (best quality)", true),
                ("claude-sonnet-5-5", "Claude Sonnet 5.5", false),
                ("claude-haiku-5-5", "Claude Haiku 5.5 (fastest)", false),
            ]
            .iter()
            .map(|(id, label, d)| ModelInfo {
                id: (*id).into(),
                label: (*label).into(),
                default: *d,
            })
            .collect(),
            _ => vec![],
        })
    }

    fn call(
        &self,
        _dir: &Path,
        prompt: &str,
        images: &[&Path],
        req: &StageRequest,
        cancel: &AtomicBool,
    ) -> Result<CallOutput, RunError> {
        let (_, key) = self.api.key_source().ok_or_else(|| {
            RunError::Failed(format!(
                "Set {} to use the {}.",
                self.api.env_vars()[0],
                self.api.name()
            ))
        })?;
        let model = match (req.model, self.api) {
            (Some(m), _) => m,
            (None, Api::Anthropic) => ANTHROPIC_DEFAULT,
            (None, _) => {
                return Err(RunError::Failed(format!(
                    "Choose a model for the {}.",
                    self.api.name()
                )))
            }
        };
        let files = images
            .iter()
            .map(std::fs::read)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| RunError::Failed(e.to_string()))?;
        let payload = files
            .iter()
            .map(|b| image_payload(b))
            .collect::<Result<Vec<_>, _>>()
            .map_err(RunError::Failed)?;
        let schema: Value =
            serde_json::from_str(req.schema).map_err(|e| RunError::Failed(e.to_string()))?;
        let http = build_request(
            self.api,
            model,
            prompt,
            &payload
                .iter()
                .map(|(mt, b)| (*mt, b.as_slice()))
                .collect::<Vec<_>>(),
            &schema,
        );
        let mut last = String::new();
        for attempt in 0..=RETRIES {
            match send(self.api, &key, &http, req.timeout, cancel) {
                Ok(out) => return Ok(out),
                Err(ApiError::Fatal(m)) if m == "cancelled" => return Err(RunError::Cancelled),
                Err(ApiError::Fatal(m)) if m == "timeout" => {
                    return Err(RunError::Timeout(req.timeout))
                }
                Err(ApiError::Fatal(m)) => return Err(RunError::Failed(m)),
                Err(ApiError::Retry(wait, m)) => {
                    last = m;
                    if attempt == RETRIES {
                        break;
                    }
                    let until = Instant::now() + wait;
                    while Instant::now() < until {
                        if cancel.load(Ordering::SeqCst) {
                            return Err(RunError::Cancelled);
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        }
        Err(RunError::Failed(last))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Value {
        json!({"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"], "additionalProperties": false})
    }

    #[test]
    fn anthropic_request_shape() {
        let r = build_request(
            Api::Anthropic,
            "claude-opus-5-5",
            "Transcribe",
            &[("image/png", b"\x89PNG")],
            &schema(),
        );
        assert_eq!(r.url, "https://api.anthropic.com/v1/messages");
        assert!(r
            .headers
            .contains(&("anthropic-version".into(), "2026-10-21".into())));
        assert!(r
            .headers
            .contains(&("anthropic-beta".into(), FALLBACK_BETA.into())));
        let b = &r.body;
        assert_eq!(
            b["messages"][0]["content"][0]["source"]["media_type"],
            "image/png"
        );
        assert_eq!(b["messages"][0]["content"][1]["text"], "Transcribe");
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert_eq!(b["fallbacks"], "default");
        assert!(
            b.get("temperature").is_none(),
            "sampling params are rejected on this API version"
        );
        // Haiku has no server-side fallback: neither the field nor the beta.
        let h = build_request(Api::Anthropic, "claude-haiku-5-5", "x", &[], &schema());
        assert!(h.body.get("fallbacks").is_none() && h.headers.len() == 1);
        assert_eq!(
            h.body["messages"][0]["content"].as_array().unwrap().len(),
            1,
            "text-only call"
        );
    }

    #[test]
    fn openai_and_gemini_request_shapes() {
        let o = build_request(
            Api::OpenAi,
            "gpt-x",
            "Transcribe",
            &[("image/png", b"img")],
            &schema(),
        );
        assert_eq!(
            o.body["input"][0]["content"][1]["image_url"],
            "data:image/png;base64,aW1n"
        );
        assert_eq!(o.body["text"]["format"]["strict"], true);
        let g = build_request(
            Api::Gemini,
            "gemini-x",
            "Transcribe",
            &[("image/png", b"img")],
            &schema(),
        );
        assert!(g.url.ends_with("/models/gemini-x:generateContent"));
        assert_eq!(
            g.body["contents"][0]["parts"][0]["inline_data"]["data"],
            "aW1n"
        );
        assert_eq!(
            g.body["generationConfig"]["responseMimeType"],
            "application/json"
        );
    }

    #[test]
    fn parses_success_bodies() {
        let a = r#"{"content":[{"type":"thinking","thinking":""},{"type":"text","text":"{\"text\":\"ဓမ္မ\"}"}],"stop_reason":"end_turn","usage":{"input_tokens":5}}"#;
        assert_eq!(
            parse_response(Api::Anthropic, 200, a, None).unwrap().text,
            r#"{"text":"ဓမ္မ"}"#
        );
        let o = r#"{"output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":"{}"}]}]}"#;
        assert_eq!(
            parse_response(Api::OpenAi, 200, o, None).unwrap().text,
            "{}"
        );
        let g = r#"{"candidates":[{"content":{"parts":[{"text":"{}"}]},"finishReason":"STOP"}],"usageMetadata":{"totalTokenCount":3}}"#;
        let out = parse_response(Api::Gemini, 200, g, None).unwrap();
        assert_eq!(out.text, "{}");
        assert_eq!(out.usage["totalTokenCount"], 3);
    }

    #[test]
    fn maps_errors_refusals_and_retries() {
        let err = r#"{"type":"error","error":{"type":"rate_limit_error","message":"slow down"},"request_id":"req_1"}"#;
        assert_eq!(
            parse_response(Api::Anthropic, 429, err, Some(7)),
            Err(ApiError::Retry(
                Duration::from_secs(7),
                "Anthropic API rate limit reached: slow down".into()
            ))
        );
        assert!(
            matches!(parse_response(Api::Anthropic, 529, err, None), Err(ApiError::Retry(_, m)) if m.contains("overloaded"))
        );
        let Err(ApiError::Fatal(m)) = parse_response(Api::Anthropic, 401, err, None) else {
            panic!()
        };
        assert!(m.contains("ANTHROPIC_API_KEY") && !m.contains("sk-"));
        let refused = r#"{"content":[],"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber"}}"#;
        assert!(
            matches!(parse_response(Api::Anthropic, 200, refused, None), Err(ApiError::Fatal(m)) if m.contains("cyber"))
        );
        let blocked = r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#;
        assert!(matches!(
            parse_response(Api::Gemini, 200, blocked, None),
            Err(ApiError::Fatal(_))
        ));
        let oref =
            r#"{"output":[{"type":"message","content":[{"type":"refusal","refusal":"no"}]}]}"#;
        assert!(matches!(
            parse_response(Api::OpenAi, 200, oref, None),
            Err(ApiError::Fatal(_))
        ));
        assert!(matches!(
            parse_response(Api::Anthropic, 200, r#"{"content":[]}"#, None),
            Err(ApiError::Fatal(_))
        ));
    }

    #[test]
    fn model_lists() {
        let a = parse_models(
            Api::Anthropic,
            r#"{"data":[{"id":"claude-sonnet-5-5","display_name":"Claude Sonnet 5.5"},{"id":"claude-opus-5-5","display_name":"Claude Opus 5.5"}]}"#,
        );
        assert!(a[1].default && !a[0].default);
        let o = parse_models(
            Api::OpenAi,
            r#"{"data":[{"id":"text-embedding-x"},{"id":"gpt-x"}]}"#,
        );
        assert_eq!(o.len(), 1);
        let g = parse_models(
            Api::Gemini,
            r#"{"models":[{"name":"models/gemini-x","displayName":"Gemini X","supportedGenerationMethods":["generateContent"]},{"name":"models/embed","supportedGenerationMethods":["embedContent"]}]}"#,
        );
        assert_eq!(g[0].id, "gemini-x");
    }

    #[test]
    fn large_images_are_sent_as_jpeg() {
        assert_eq!(image_payload(b"small").unwrap().0, "image/png");
        let mut big = std::io::Cursor::new(Vec::new());
        // Noise does not compress: a PNG well over the limit.
        let img = image::RgbImage::from_fn(1600, 1200, |x, y| {
            image::Rgb([
                (x * 7 % 251) as u8,
                (y * 13 % 241) as u8,
                ((x ^ y) % 239) as u8,
            ])
        });
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut big, image::ImageFormat::Png)
            .unwrap();
        let png = big.into_inner();
        if png.len() > MAX_IMAGE_BYTES {
            let (mt, bytes) = image_payload(&png).unwrap();
            assert_eq!(mt, "image/jpeg");
            assert!(bytes.len() < png.len());
        }
    }
}
