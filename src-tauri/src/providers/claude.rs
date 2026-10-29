//! Claude Code CLI adapter. Flags confirmed in Phase 0 (dev/phase-0-spike.md):
//! the image goes in a stream-JSON user message and the agent gets no tools.

use base64::Engine;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::process::{self, Killed};
use super::{
    discover, CallOutput, ModelInfo, OcrProvider, ProviderId, ProviderStatus, RunError,
    StageRequest,
};

pub struct Claude {
    pub override_path: Option<String>,
}

impl Claude {
    fn bin(&self) -> Option<PathBuf> {
        discover::find_claude(self.override_path.as_deref())
    }
}

pub fn build_args(schema: &str, model: Option<&str>, effort: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--tools",
        "",
        "--safe-mode",
        "--strict-mcp-config",
        "--no-session-persistence",
        "--permission-prompts",
        "none",
        "--json-schema",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.push(schema.to_string());
    if let Some(m) = model {
        a.extend(["--model".into(), m.into()]);
    }
    if let Some(e) = effort {
        a.extend(["--effort".into(), e.into()]);
    }
    a
}

/// Media type from the file's first bytes (PNG or JPEG).
pub fn media_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else {
        "image/png"
    }
}

/// One user message: the image(s), then the prompt. Several images are
/// labelled "Image 1:", "Image 2:" … so the prompt can refer to them.
pub fn build_message(prompt: &str, images: &[Vec<u8>]) -> String {
    let mut content = Vec::new();
    for (i, bytes) in images.iter().enumerate() {
        if images.len() > 1 {
            content.push(json!({"type": "text", "text": format!("Image {}:", i + 1)}));
        }
        let data = base64::engine::general_purpose::STANDARD.encode(bytes);
        content.push(json!({"type": "image", "source": {"type": "base64", "media_type": media_type(bytes), "data": data}}));
    }
    content.push(json!({"type": "text", "text": prompt}));
    format!(
        "{}\n",
        json!({"type": "user", "message": {"role": "user", "content": content}})
    )
}

/// Turn a stream-JSON transcript into the final answer or a friendly error.
pub fn parse_stream(stdout: &str) -> Result<CallOutput, RunError> {
    let events: Vec<Value> = stdout
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    for ev in &events {
        for c in ev
            .pointer("/message/content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("");
            if c.get("type").and_then(Value::as_str) == Some("tool_use")
                && name != "StructuredOutput"
            {
                // We disabled all tools; if one shows up, refuse the result.
                return Err(RunError::Failed(format!(
                    "Claude tried to use a tool ({name}); result discarded."
                )));
            }
        }
    }
    let Some(result) = events
        .iter()
        .rev()
        .find(|e| e.get("type").and_then(Value::as_str) == Some("result"))
    else {
        return Err(RunError::Failed("Claude Code returned no result.".into()));
    };
    let usage = json!({"cost_usd": result.get("total_cost_usd"), "usage": result.get("usage"), "duration_ms": result.get("duration_ms")});
    if result.get("is_error").and_then(Value::as_bool) == Some(true) {
        let code = result
            .get("api_error_code")
            .and_then(Value::as_str)
            .unwrap_or("");
        let text = result.get("result").and_then(Value::as_str).unwrap_or("");
        return Err(RunError::Failed(friendly_error(code, text)));
    }
    let text = match result.get("structured_output") {
        Some(v) if !v.is_null() => v.to_string(),
        _ => result
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    };
    Ok(CallOutput { text, usage })
}

pub fn friendly_error(code: &str, text: &str) -> String {
    let lower = text.to_lowercase();
    if code == "credits_required" || lower.contains("usage credits") {
        "This model needs usage credits on your Claude plan. Choose another model (Sonnet works on all plans).".into()
    } else if lower.contains("/login")
        || lower.contains("not logged in")
        || lower.contains("invalid api key")
        || lower.contains("authenticat")
    {
        "Claude Code is not signed in. Open a terminal, run `claude`, and sign in with /login."
            .into()
    } else if lower.contains("rate limit") || lower.contains("usage limit") || code.contains("rate")
    {
        format!(
            "Claude usage limit reached. Try again later. ({})",
            text.chars().take(200).collect::<String>()
        )
    } else {
        format!(
            "Claude Code error: {}",
            text.chars().take(300).collect::<String>()
        )
    }
}

impl OcrProvider for Claude {
    fn id(&self) -> ProviderId {
        ProviderId::Claude
    }

    fn check(&self) -> ProviderStatus {
        let bin = self.bin();
        let version = bin.as_deref().and_then(discover::version);
        let warning = match (&bin, &version) {
            (Some(_), None) => Some(
                "Found Claude Code but it did not start. Reinstall it or pick the right file."
                    .into(),
            ),
            _ => None,
        };
        ProviderStatus {
            id: ProviderId::Claude,
            found: bin.is_some() && version.is_some(),
            path: bin.map(|p| p.display().to_string()),
            version,
            warning,
        }
    }

    fn list_models(&self) -> Vec<ModelInfo> {
        [
            ("sonnet", "Sonnet (recommended)", true),
            ("opus", "Opus (best quality)", false),
            ("haiku", "Haiku (fastest)", false),
            ("fable", "Fable (needs usage credits)", false),
        ]
        .iter()
        .map(|(id, label, d)| ModelInfo {
            id: (*id).into(),
            label: (*label).into(),
            default: *d,
        })
        .collect()
    }

    fn call(
        &self,
        dir: &Path,
        prompt: &str,
        images: &[&Path],
        req: &StageRequest,
        cancel: &AtomicBool,
    ) -> Result<CallOutput, RunError> {
        let bin = self
            .bin()
            .ok_or_else(|| RunError::Failed("Claude Code CLI was not found.".into()))?;
        let bytes = images
            .iter()
            .map(std::fs::read)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| RunError::Failed(e.to_string()))?;
        let schema =
            serde_json::to_string(&serde_json::from_str::<Value>(req.schema).expect("schema"))
                .expect("schema");
        let mut cmd = process::command(&bin);
        cmd.args(build_args(&schema, req.model, req.effort));
        let out = process::run(
            cmd,
            dir,
            build_message(prompt, &bytes).as_bytes(),
            req.timeout,
            cancel,
        )
        .map_err(|e| RunError::Failed(format!("Could not start Claude Code: {e}")))?;
        match out.killed {
            Some(Killed::Cancelled) => return Err(RunError::Cancelled),
            Some(Killed::Timeout) => return Err(RunError::Timeout(req.timeout)),
            Some(Killed::OutputCap) => {
                return Err(RunError::Failed(
                    "Claude Code produced too much output.".into(),
                ))
            }
            None => {}
        }
        parse_stream(&out.stdout).map_err(|e| match e {
            RunError::Failed(m)
                if m == "Claude Code returned no result." && !out.stderr.trim().is_empty() =>
            {
                RunError::Failed(format!(
                    "Claude Code failed: {}",
                    super::last_lines(&out.stderr, 4)
                ))
            }
            other => other,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_disable_all_tools() {
        let a = build_args("{}", Some("sonnet"), None);
        let i = a.iter().position(|x| x == "--tools").unwrap();
        assert_eq!(a[i + 1], "");
        assert!(a.contains(&"--safe-mode".to_string()));
        assert!(a.contains(&"--no-session-persistence".to_string()));
        assert!(!a
            .iter()
            .any(|x| x.contains("dangerously") || x == "bypassPermissions"));
        assert_eq!(&a[a.len() - 2..], ["--model", "sonnet"]);
    }

    #[test]
    fn message_carries_image_block_first() {
        let m: Value =
            serde_json::from_str(&build_message("transcribe", &[b"\x89PNG".to_vec()])).unwrap();
        let c = m.pointer("/message/content").unwrap().as_array().unwrap();
        assert_eq!(c[0]["type"], "image");
        assert_eq!(c[1]["text"], "transcribe");
        let t: Value = serde_json::from_str(&build_message("fix", &[])).unwrap();
        assert_eq!(
            t.pointer("/message/content")
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn several_images_are_labelled_in_order() {
        let m: Value = serde_json::from_str(&build_message(
            "layout",
            &[vec![0xFF, 0xD8, 1], vec![0x89, b'P', b'N', b'G']],
        ))
        .unwrap();
        let c = m.pointer("/message/content").unwrap().as_array().unwrap();
        let kinds: Vec<&str> = c.iter().map(|x| x["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["text", "image", "text", "image", "text"]);
        assert_eq!(
            (c[0]["text"].as_str(), c[2]["text"].as_str()),
            (Some("Image 1:"), Some("Image 2:"))
        );
        assert_eq!(c[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(c[3]["source"]["media_type"], "image/png");
        assert_eq!(c[4]["text"], "layout");
    }

    #[test]
    fn parses_structured_output() {
        let s = r#"{"type":"system"}
{"type":"assistant","message":{"content":[{"type":"tool_use","name":"StructuredOutput","input":{}}]}}
{"type":"result","is_error":false,"result":"","structured_output":{"blocks":[]},"total_cost_usd":0.01}"#;
        let out = parse_stream(s).unwrap();
        assert_eq!(out.text, r#"{"blocks":[]}"#);
        assert_eq!(out.usage["cost_usd"], 0.01);
    }

    #[test]
    fn maps_known_errors() {
        let s = r#"{"type":"result","is_error":true,"api_error_code":"credits_required","result":"You're out of usage credits."}"#;
        let Err(RunError::Failed(m)) = parse_stream(s) else {
            panic!()
        };
        assert!(m.contains("usage credits"));
        assert!(friendly_error("", "Invalid API key · Please run /login").contains("not signed in"));
    }

    #[test]
    fn refuses_results_after_unexpected_tool_use() {
        let s = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{}}]}}
{"type":"result","is_error":false,"result":"{}"}"#;
        assert!(matches!(parse_stream(s), Err(RunError::Failed(m)) if m.contains("Bash")));
    }
}
