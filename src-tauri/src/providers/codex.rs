//! Codex CLI adapter. Flags confirmed in Phase 0 (dev/phase-0-spike.md):
//! `codex exec -i`, read-only sandbox, shell/web/apps disabled, strict schema.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use super::process::{self, Killed};
use super::{
    discover, CallOutput, ModelInfo, OcrProvider, ProviderId, ProviderStatus, RunError,
    StageRequest,
};

/// Oldest version known to work with current ChatGPT-plan models.
pub const MIN_TESTED: (u64, u64, u64) = (0, 164, 0);
const FALLBACK_MODELS: [&str; 3] = ["gpt-6-luna", "gpt-5.6-terra", "gpt-5.6-luna"];

pub struct Codex {
    pub override_path: Option<String>,
}

impl Codex {
    fn bin(&self) -> Option<PathBuf> {
        discover::find_codex(self.override_path.as_deref())
    }
}

pub fn build_args(
    dir: &Path,
    images: &[String],
    model: Option<&str>,
    effort: Option<&str>,
) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "exec".into(),
        "--skip-git-repo-check".into(),
        "--ephemeral".into(),
        // The user's config may pin a model the server no longer accepts.
        "--ignore-user-config".into(),
        "--ignore-rules".into(),
        "--sandbox".into(),
        "read-only".into(),
        "-C".into(),
        dir.display().to_string(),
        "-c".into(),
        "web_search=\"disabled\"".into(),
    ];
    for f in [
        "shell_tool",
        "unified_exec",
        "apps",
        "image_generation",
        "browser_use",
        "computer_use",
    ] {
        a.extend(["--disable".into(), f.into()]);
    }
    for i in images {
        a.extend(["-i".into(), i.clone()]);
    }
    a.extend([
        "--output-schema".into(),
        "schema.json".into(),
        "-o".into(),
        "last.json".into(),
        "--json".into(),
    ]);
    if let Some(m) = model {
        a.extend(["-m".into(), m.into()]);
    }
    if let Some(e) = effort {
        a.extend(["-c".into(), format!("model_reasoning_effort=\"{e}\"")]);
    }
    a.push("-".into());
    a
}

/// Scan the JSONL event stream for tool calls, usage and errors.
pub fn scan_events(stdout: &str) -> (Vec<String>, Value, Option<String>) {
    let (mut tools, mut usage, mut error) = (Vec::new(), Value::Null, None);
    for ev in stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let ty = ev.get("type").and_then(Value::as_str).unwrap_or("");
        let item = ev
            .pointer("/item/type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if ty == "item.started"
            && !item.is_empty()
            && item != "agent_message"
            && item != "reasoning"
        {
            tools.push(item.to_string());
        }
        if ty == "turn.completed" {
            usage = ev.get("usage").cloned().unwrap_or(Value::Null);
        }
        if (ty == "turn.failed" || ty == "error") && error.is_none() {
            let m = ev
                .pointer("/error/message")
                .or_else(|| ev.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            error = Some(m.to_string());
        }
    }
    (tools, usage, error)
}

pub fn friendly_error(text: &str) -> String {
    let lower = text.to_lowercase();
    if lower.contains("requires a newer version of codex") {
        "Codex CLI is too old for this model. Update it: npm i -g @openai/codex@latest".into()
    } else if lower.contains("not supported when using codex with a chatgpt account") {
        "This model is not available on your ChatGPT plan. Choose another Codex model.".into()
    } else if lower.contains("401")
        || lower.contains("unauthorized")
        || lower.contains("not logged in")
        || lower.contains("codex login")
    {
        "Codex is not signed in. Open a terminal and run `codex login`.".into()
    } else if lower.contains("usage limit") || lower.contains("rate limit") {
        format!(
            "Codex usage limit reached. Try again later. ({})",
            text.chars().take(200).collect::<String>()
        )
    } else {
        format!(
            "Codex error: {}",
            text.chars().take(300).collect::<String>()
        )
    }
}

pub fn parse_models(json: &str) -> Vec<ModelInfo> {
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    let mut out: Vec<ModelInfo> = v
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
        .filter(|m| {
            m.get("input_modalities")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|x| x == "image"))
        })
        .filter_map(|m| {
            let id = m.get("slug")?.as_str()?.to_string();
            let label = m
                .get("display_name")
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            Some(ModelInfo {
                id,
                label,
                default: false,
            })
        })
        .collect();
    if let Some(i) = out
        .iter()
        .position(|m| m.id == "gpt-6-luna")
        .or(if out.is_empty() { None } else { Some(0) })
    {
        out[i].default = true;
    }
    out
}

impl OcrProvider for Codex {
    fn id(&self) -> ProviderId {
        ProviderId::Codex
    }

    fn check(&self) -> ProviderStatus {
        let bin = self.bin();
        let version = bin.as_deref().and_then(discover::version);
        let warning = match (&bin, version.as_deref().and_then(discover::parse_semver)) {
            (Some(_), None) => Some("Found Codex but could not read its version.".into()),
            (_, Some(v)) if v < MIN_TESTED => Some(format!(
                "Codex {}.{}.{} is older than the tested {}.{}.{}; current models may refuse it. Update: npm i -g @openai/codex@latest",
                v.0, v.1, v.2, MIN_TESTED.0, MIN_TESTED.1, MIN_TESTED.2
            )),
            _ => None,
        };
        ProviderStatus {
            id: ProviderId::Codex,
            found: bin.is_some() && version.is_some(),
            path: bin.map(|p| p.display().to_string()),
            version,
            warning,
        }
    }

    fn list_models(&self) -> Vec<ModelInfo> {
        let listed = self.bin().and_then(|bin| {
            let mut cmd = process::command(&bin);
            cmd.args(["debug", "models"]);
            let out = process::run(
                cmd,
                &std::env::temp_dir(),
                b"",
                Duration::from_secs(30),
                &AtomicBool::new(false),
            )
            .ok()?;
            let models = parse_models(&out.stdout);
            (!models.is_empty()).then_some(models)
        });
        listed.unwrap_or_else(|| {
            FALLBACK_MODELS
                .iter()
                .enumerate()
                .map(|(i, m)| ModelInfo {
                    id: (*m).into(),
                    label: (*m).into(),
                    default: i == 0,
                })
                .collect()
        })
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
            .ok_or_else(|| RunError::Failed("Codex CLI was not found.".into()))?;
        std::fs::write(dir.join("schema.json"), req.schema)
            .map_err(|e| RunError::Failed(e.to_string()))?;
        let last = dir.join("last.json");
        let _ = std::fs::remove_file(&last);
        let mut cmd = process::command(&bin);
        // Codex reads files relative to its working folder; only files in
        // this run's own folder may be attached.
        let names = images
            .iter()
            .map(|p| match (p.parent(), p.file_name()) {
                (Some(parent), Some(name)) if parent == dir => {
                    Ok(name.to_string_lossy().to_string())
                }
                _ => Err(RunError::Failed(
                    "An image outside the run folder cannot be attached.".into(),
                )),
            })
            .collect::<Result<Vec<_>, _>>()?;
        cmd.args(build_args(dir, &names, req.model, req.effort));
        let out = process::run(cmd, dir, prompt.as_bytes(), req.timeout, cancel)
            .map_err(|e| RunError::Failed(format!("Could not start Codex: {e}")))?;
        match out.killed {
            Some(Killed::Cancelled) => return Err(RunError::Cancelled),
            Some(Killed::Timeout) => return Err(RunError::Timeout(req.timeout)),
            Some(Killed::OutputCap) => {
                return Err(RunError::Failed("Codex produced too much output.".into()))
            }
            None => {}
        }
        let (tools, usage, error) = scan_events(&out.stdout);
        if let Some(e) = error {
            return Err(RunError::Failed(friendly_error(&e)));
        }
        if !tools.is_empty() {
            return Err(RunError::Failed(format!(
                "Codex tried to use a tool ({}); result discarded.",
                tools.join(", ")
            )));
        }
        match std::fs::read_to_string(&last) {
            Ok(text) => Ok(CallOutput { text, usage }),
            Err(_) => Err(RunError::Failed(format!(
                "Codex gave no answer. {}",
                super::last_lines(&out.stderr, 4)
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_are_read_only_and_tool_free() {
        let a = build_args(
            Path::new("C:/tmp/x"),
            &["page.png".into()],
            Some("gpt-6-luna"),
            Some("high"),
        );
        let s = a.join(" ");
        assert!(s.contains("--sandbox read-only"));
        assert!(s.contains("--disable shell_tool"));
        assert!(s.contains("--ignore-user-config"));
        assert!(s.contains("-i page.png"));
        assert!(s.contains("model_reasoning_effort=\"high\""));
        assert!(
            !s.contains("danger") && !s.contains("full-auto") && !s.contains("workspace-write")
        );
        assert_eq!(a.last().unwrap(), "-");
        assert!(!build_args(Path::new("x"), &[], None, None).contains(&"-i".to_string()));
        let two = build_args(
            Path::new("x"),
            &["a.jpg".into(), "b.jpg".into()],
            None,
            None,
        )
        .join(" ");
        assert!(two.contains("-i a.jpg -i b.jpg"));
    }

    #[test]
    fn scans_events() {
        let s = r#"{"type":"thread.started"}
{"type":"item.started","item":{"type":"command_execution"}}
{"type":"turn.completed","usage":{"input_tokens":5}}"#;
        let (tools, usage, err) = scan_events(s);
        assert_eq!(tools, ["command_execution"]);
        assert_eq!(usage["input_tokens"], 5);
        assert!(err.is_none());
        let (_, _, err) = scan_events(
            r#"{"type":"turn.failed","error":{"message":"The 'gpt-5.6-terra' model requires a newer version of Codex."}}"#,
        );
        assert!(friendly_error(&err.unwrap()).contains("npm i -g @openai/codex@latest"));
    }

    #[test]
    fn parses_model_list() {
        let j = r#"{"models":[
            {"slug":"gpt-reserve","visibility":"hide","input_modalities":["text","image"]},
            {"slug":"gpt-5.6-terra","display_name":"GPT-5.6 Terra","visibility":"list","input_modalities":["text","image"]},
            {"slug":"gpt-6-luna","visibility":"list","input_modalities":["text","image"]},
            {"slug":"text-only","visibility":"list","input_modalities":["text"]}]}"#;
        let m = parse_models(j);
        assert_eq!(
            m.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["gpt-5.6-terra", "gpt-6-luna"]
        );
        assert!(m[1].default);
        assert!(parse_models("not json").is_empty());
    }
}
