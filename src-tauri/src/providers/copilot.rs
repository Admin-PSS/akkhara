//! GitHub Copilot CLI adapter. Flags confirmed in the spike
//! (dev/spike-copilot.md): the prompt goes on stdin (no length limit), the
//! image as an attachment, and the agent gets no tools. `--available-tools=`
//! with an empty list does NOT remove tools (it ran a shell command in the
//! spike); an allowlist naming a tool that does not exist does. Each call
//! gets its own empty COPILOT_HOME so the user's plugins, skills and hooks
//! never load, and the session files Copilot writes there are deleted with it.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::process::{self, Killed};
use super::{
    discover, CallOutput, ModelInfo, OcrProvider, ProviderId, ProviderStatus, RunDir, RunError,
    StageRequest,
};

/// Allowlist with one tool that does not exist: the agent has no tools.
pub const NO_TOOLS: &str = "--available-tools=akkhara_no_tools";

pub struct Copilot {
    pub override_path: Option<String>,
}

impl Copilot {
    fn bin(&self) -> Option<PathBuf> {
        discover::find_copilot(self.override_path.as_deref())
    }
}

pub fn build_args(images: &[&Path], model: Option<&str>, effort: Option<&str>) -> Vec<String> {
    let mut a: Vec<String> = [
        NO_TOOLS,
        "--disable-builtin-mcps",
        "--no-custom-instructions",
        "--disallow-temp-dir",
        "--no-auto-update",
        "--output-format",
        "json",
        "--stream",
        "off",
        "--no-color",
        "--log-level",
        "none",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for i in images {
        a.extend(["--attachment".into(), i.display().to_string()]);
    }
    if let Some(m) = model {
        a.extend(["--model".into(), m.into()]);
    }
    if let Some(e) = effort {
        a.extend(["--effort".into(), e.into()]);
    }
    a
}

/// Copilot has no schema flag, so the schema is part of the prompt.
pub fn build_input(prompt: &str, schema: &str, images: usize) -> String {
    let image = match images {
        0 => String::new(),
        1 => "The page image is attached. ".to_string(),
        n => format!("The {n} images are attached in order. "),
    };
    format!(
        "{prompt}\n\n{image}Reply with only one JSON object that matches this JSON Schema, with no prose:\n{schema}\n"
    )
}

/// Strip one surrounding ```json fence; Copilot adds it to most answers.
pub fn unfence(text: &str) -> &str {
    let t = text.trim();
    let Some(rest) = t.strip_prefix("```") else {
        return t;
    };
    let Some(body) = rest.strip_suffix("```") else {
        return t;
    };
    // Drop the info string ("json") on the opening line.
    body.split_once('\n').map_or(body, |(_, b)| b).trim()
}

/// Turn Copilot's JSONL events into the final answer or a friendly error.
pub fn parse_events(stdout: &str) -> Result<CallOutput, RunError> {
    let mut answer: Option<String> = None;
    let mut usage = Value::Null;
    for ev in stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        let data = ev.get("data").unwrap_or(&Value::Null);
        match ev.get("type").and_then(Value::as_str).unwrap_or("") {
            // The agent has no tools; if one runs anyway, refuse the result.
            "tool.execution_start" => {
                let name = data.get("toolName").and_then(Value::as_str).unwrap_or("?");
                return Err(RunError::Failed(format!(
                    "Copilot tried to use a tool ({name}); result discarded."
                )));
            }
            "session.error" => {
                let m = data.get("message").and_then(Value::as_str).unwrap_or("");
                let status = data.get("statusCode").and_then(Value::as_u64);
                return Err(RunError::Failed(friendly_error(status, m)));
            }
            "assistant.message" => {
                if let Some(c) = data.get("content").and_then(Value::as_str) {
                    if !c.trim().is_empty() {
                        answer = Some(c.to_string());
                    }
                }
            }
            "session.usage_checkpoint" => {
                usage = json!({
                    "premium_requests": data.get("totalPremiumRequests"),
                    "nano_aiu": data.get("totalNanoAiu"),
                });
            }
            _ => {}
        }
    }
    let answer = answer.ok_or_else(|| RunError::Failed("Copilot returned no answer.".into()))?;
    Ok(CallOutput {
        text: unfence(&answer).to_string(),
        usage,
    })
}

pub fn friendly_error(status: Option<u64>, text: &str) -> String {
    let lower = text.to_lowercase();
    let short: String = text.chars().take(300).collect();
    if status == Some(401)
        || lower.contains("not logged in")
        || lower.contains("not authenticated")
        || lower.contains("/login")
    {
        "GitHub Copilot is not signed in. Open a terminal, run `copilot`, and sign in with /login."
            .into()
    } else if status == Some(429)
        || lower.contains("rate limit")
        || lower.contains("quota")
        || lower.contains("premium request")
    {
        format!("Copilot usage limit reached. Try again later or choose another model. ({short})")
    } else if lower.contains("not supported for this model") || lower.contains("model not") {
        format!("This model does not work through Copilot right now; choose another. ({short})")
    } else {
        format!("Copilot error: {short}")
    }
}

impl OcrProvider for Copilot {
    fn id(&self) -> ProviderId {
        ProviderId::Copilot
    }

    fn check(&self) -> ProviderStatus {
        let bin = self.bin();
        let version = bin.as_deref().and_then(discover::version);
        let warning = match (&bin, &version) {
            (Some(_), None) => Some(
                "Found GitHub Copilot CLI but it did not start. Reinstall it or pick the right file."
                    .into(),
            ),
            _ => None,
        };
        ProviderStatus {
            id: ProviderId::Copilot,
            found: bin.is_some() && version.is_some(),
            path: bin.map(|p| p.display().to_string()),
            version,
            warning,
        }
    }

    /// Only models measured on the test set (dev/spike-copilot.md).
    fn list_models(&self) -> Vec<ModelInfo> {
        [
            ("claude-sonnet-5.5", "Claude Sonnet 5.5 (recommended)", true),
            (
                "claude-opus-5.5",
                "Claude Opus 5.5 (best quality, slower)",
                false,
            ),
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
            .ok_or_else(|| RunError::Failed("GitHub Copilot CLI was not found.".into()))?;
        let home = RunDir::new()
            .map_err(|e| RunError::Failed(format!("Could not create a temp folder: {e}")))?;
        let mut cmd = process::command(&bin);
        cmd.args(build_args(images, req.model, req.effort))
            .env("COPILOT_HOME", home.path())
            .env("COPILOT_AUTO_UPDATE", "false")
            // A user-wide "allow all" or extra instruction folders must not
            // widen what this run may do.
            .env_remove("COPILOT_ALLOW_ALL")
            .env_remove("COPILOT_CUSTOM_INSTRUCTIONS_DIRS");
        let input = build_input(prompt, req.schema, images.len());
        let out = process::run(cmd, dir, input.as_bytes(), req.timeout, cancel)
            .map_err(|e| RunError::Failed(format!("Could not start GitHub Copilot CLI: {e}")))?;
        match out.killed {
            Some(Killed::Cancelled) => return Err(RunError::Cancelled),
            Some(Killed::Timeout) => return Err(RunError::Timeout(req.timeout)),
            Some(Killed::OutputCap) => {
                return Err(RunError::Failed("Copilot produced too much output.".into()))
            }
            None => {}
        }
        parse_events(&out.stdout).map_err(|e| match e {
            RunError::Failed(m)
                if m == "Copilot returned no answer." && !out.stderr.trim().is_empty() =>
            {
                RunError::Failed(format!(
                    "Copilot failed: {}",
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
    fn args_leave_the_agent_without_tools() {
        let a = build_args(&[Path::new("page.png")], Some("claude-sonnet-5.5"), None);
        assert!(a.contains(&NO_TOOLS.to_string()));
        // The empty form keeps every tool; it must never be used.
        assert!(!a
            .iter()
            .any(|x| x == "--available-tools=" || x == "--available-tools"));
        for f in [
            "--disable-builtin-mcps",
            "--no-custom-instructions",
            "--no-auto-update",
        ] {
            assert!(a.contains(&f.to_string()), "{f}");
        }
        assert!(!a
            .iter()
            .any(|x| x.starts_with("--allow") || x.contains("yolo") || x == "-p"));
        let i = a.iter().position(|x| x == "--attachment").unwrap();
        assert_eq!(a[i + 1], "page.png");
        assert_eq!(&a[a.len() - 2..], ["--model", "claude-sonnet-5.5"]);
        assert!(!build_args(&[], None, None).contains(&"--attachment".to_string()));
        let two = build_args(&[Path::new("a.jpg"), Path::new("b.jpg")], None, None);
        assert_eq!(two.iter().filter(|x| *x == "--attachment").count(), 2);
    }

    #[test]
    fn input_carries_prompt_and_schema() {
        let s = build_input("ဗုဒ္ဓ transcribe", "{\"type\":\"object\"}", 1);
        assert!(s.starts_with("ဗုဒ္ဓ transcribe"));
        assert!(s.contains("attached"));
        assert!(s.contains("{\"type\":\"object\"}"));
        assert!(!build_input("fix", "{}", 0).contains("attached"));
        assert!(build_input("layout", "{}", 8).contains("8 images are attached in order"));
    }

    #[test]
    fn strips_a_json_fence() {
        assert_eq!(unfence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(unfence("```\n{}\n```"), "{}");
        assert_eq!(unfence("  {\"a\":1} "), "{\"a\":1}");
        assert_eq!(unfence("```json {\"a\":1}"), "```json {\"a\":1}");
    }

    #[test]
    fn parses_the_last_answer_and_usage() {
        let s = r#"{"type":"session.tools_updated","data":{}}
{"type":"assistant.message","data":{"content":"```json\n{\"blocks\":[]}\n```"}}
{"type":"session.usage_checkpoint","data":{"totalPremiumRequests":1,"totalNanoAiu":5}}
{"type":"result","data":null}"#;
        let out = parse_events(s).unwrap();
        assert_eq!(out.text, r#"{"blocks":[]}"#);
        assert_eq!(out.usage["premium_requests"], 1);
    }

    #[test]
    fn refuses_results_after_tool_use() {
        let s = r#"{"type":"tool.execution_start","data":{"toolName":"powershell"}}
{"type":"assistant.message","data":{"content":"{}"}}"#;
        assert!(matches!(parse_events(s), Err(RunError::Failed(m)) if m.contains("powershell")));
    }

    #[test]
    fn maps_known_errors() {
        let s = r#"{"type":"session.error","data":{"message":"Execution failed: CAPIError: 400 \"thinking.type.enabled\" is not supported for this model.","statusCode":400}}"#;
        let Err(RunError::Failed(m)) = parse_events(s) else {
            panic!()
        };
        assert!(m.contains("choose another"));
        assert!(friendly_error(Some(401), "").contains("not signed in"));
        assert!(friendly_error(Some(429), "slow down").contains("usage limit"));
        assert!(matches!(parse_events(""), Err(RunError::Failed(_))));
    }
}
