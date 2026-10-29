//! OCR providers (SPEC §5). Each run happens in a fresh temp directory that
//! holds only that run's files and is deleted afterwards, whatever happens.
//! Least privilege: Claude Code gets no tools at all (the image travels in the
//! stream-JSON message); Codex runs read-only with shell and web disabled;
//! Copilot gets no tools and its own empty settings folder per call.

pub mod api;
pub mod claude;
pub mod codex;
pub mod copilot;
pub mod discover;
pub mod process;

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::transcript::{self, Transcription};

pub const PROMPT_VERSION: &str = "transcribe/v1";
const PROMPT: &str = include_str!("../../prompts/transcribe/v1.md");
const MODES: &str = include_str!("../../prompts/transcribe/modes.json");
const REPAIR: &str = include_str!("../../prompts/transcribe/repair-v1.md");
pub const SCHEMA: &str = include_str!("../../prompts/transcribe/v1.schema.json");

pub const CORRECT_PROMPT_VERSION: &str = "correct/v1";
const CORRECT_PROMPT: &str = include_str!("../../prompts/correct/v1.md");
const STANDARDS: &str = include_str!("../../prompts/correct/standards.json");
pub const CORRECT_SCHEMA: &str = include_str!("../../prompts/correct/v1.schema.json");
pub const STANDARD_IDS: [&str; 2] = ["mlc", "keep_original"];

/// Correction prompt with the transcription embedded as data.
pub fn build_correct_prompt(
    standard: &str,
    reason_lang: &str,
    blocks_json: &str,
) -> Result<String, String> {
    let standards: serde_json::Value =
        serde_json::from_str(STANDARDS).map_err(|e| e.to_string())?;
    let rules = standards
        .get(standard)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("unknown standard {standard}"))?;
    let lang = if reason_lang == "my" {
        "Burmese (Myanmar Unicode)"
    } else {
        "English"
    };
    Ok(strip_header(CORRECT_PROMPT)
        .replace("{{STANDARD_RULES}}", rules)
        .replace("{{REASON_LANGUAGE}}", lang)
        .replace("{{BLOCKS_JSON}}", blocks_json))
}

/// Text-only call (translation, analysis) in a fresh temp dir: no image, no
/// files, the provider only sees the prompt.
pub fn text_call(
    p: &dyn OcrProvider,
    req: &StageRequest,
    prompt: &str,
    cancel: &AtomicBool,
) -> Result<CallOutput, RunError> {
    let dir = RunDir::new()
        .map_err(|e| RunError::Failed(format!("Could not create a temp folder: {e}")))?;
    p.call(dir.path(), prompt, &[], req, cancel)
}

/// Stage D call: page image plus text, one structured answer.
pub fn correct(
    p: &dyn OcrProvider,
    req: &StageRequest,
    prompt: &str,
    cancel: &AtomicBool,
) -> Result<CallOutput, RunError> {
    let dir = RunDir::new()
        .map_err(|e| RunError::Failed(format!("Could not create a temp folder: {e}")))?;
    let image = dir.path().join("page.png");
    std::fs::copy(req.image, &image)
        .map_err(|e| RunError::Failed(format!("Could not copy the page image: {e}")))?;
    p.call(dir.path(), prompt, &[&image], req, cancel)
}

pub const MODE_IDS: [&str; 5] = ["print", "old_print", "handwriting", "sign", "screenshot"];

fn strip_header(s: &str) -> &str {
    match s.strip_prefix("<!--") {
        Some(rest) => rest
            .split_once("-->\n")
            .or_else(|| rest.split_once("-->\r\n"))
            .map_or(s, |(_, b)| b),
        None => s,
    }
}

pub fn build_prompt(mode: &str) -> Result<String, String> {
    let modes: serde_json::Value = serde_json::from_str(MODES).map_err(|e| e.to_string())?;
    let rules = modes
        .get(mode)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("unknown mode {mode}"))?;
    Ok(strip_header(PROMPT).replace("{{MODE_RULES}}", rules))
}

pub fn build_repair_prompt(raw: &str) -> String {
    // Cap what we send back; a runaway output is not worth repairing.
    let raw: String = raw.chars().take(200_000).collect();
    strip_header(REPAIR).replace("{{RAW}}", &raw)
}

// Page layout check (dev/spike-layout.md): kind and rotation axis from small
// thumbnails, then which way up from full-resolution text crops shown both
// ways round.
pub const LAYOUT_PROMPT_VERSION: &str = "layout/v1";
const LAYOUT_PROMPT: &str = include_str!("../../prompts/layout/v1.md");
pub const LAYOUT_SCHEMA: &str = include_str!("../../prompts/layout/v1.schema.json");
pub const PAIR_PROMPT_VERSION: &str = "layout/pair-v1";
const PAIR_PROMPT: &str = include_str!("../../prompts/layout/pair-v1.md");
pub const PAIR_SCHEMA: &str = include_str!("../../prompts/layout/pair-v1.schema.json");
const LAYOUT_REPAIR: &str = include_str!("../../prompts/layout/repair-v1.md");

pub fn build_layout_prompt(images: usize) -> String {
    strip_header(LAYOUT_PROMPT).replace("{{COUNT}}", &images.to_string())
}

pub fn build_pair_prompt(images: usize) -> String {
    strip_header(PAIR_PROMPT).replace("{{COUNT}}", &images.to_string())
}

/// Several images in one call, parsed by `parse`; one text-only repair call
/// if the first answer does not parse. The images must be inside `dir`.
pub fn structured_call<T>(
    p: &dyn OcrProvider,
    dir: &Path,
    prompt: &str,
    images: &[&Path],
    req: &StageRequest,
    cancel: &AtomicBool,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<(T, serde_json::Value), RunError> {
    let first = p.call(dir, prompt, images, req, cancel)?;
    match parse(&first.text) {
        Ok(v) => Ok((v, first.usage)),
        Err(err) => {
            let raw: String = first.text.chars().take(100_000).collect();
            let repaired = p.call(
                dir,
                &strip_header(LAYOUT_REPAIR).replace("{{RAW}}", &raw),
                &[],
                req,
                cancel,
            )?;
            parse(&repaired.text)
                .map(|v| (v, serde_json::json!([first.usage, repaired.usage])))
                .map_err(|e2| {
                    RunError::Failed(format!(
                        "The answer was not valid JSON ({err}); repair failed ({e2})."
                    ))
                })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Claude,
    Codex,
    /// GitHub Copilot CLI.
    Copilot,
    /// API-key providers (keys from environment variables only).
    Anthropic,
    #[serde(rename = "openai")]
    OpenAi,
    Gemini,
}

impl ProviderId {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::Claude => "claude",
            ProviderId::Codex => "codex",
            ProviderId::Copilot => "copilot",
            ProviderId::Anthropic => "anthropic",
            ProviderId::OpenAi => "openai",
            ProviderId::Gemini => "gemini",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "claude" => Some(ProviderId::Claude),
            "codex" => Some(ProviderId::Codex),
            "copilot" => Some(ProviderId::Copilot),
            "anthropic" => Some(ProviderId::Anthropic),
            "openai" => Some(ProviderId::OpenAi),
            "gemini" => Some(ProviderId::Gemini),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatus {
    pub id: ProviderId,
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    /// Shown to the user, e.g. "update Codex".
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub default: bool,
}

pub struct StageRequest<'a> {
    pub image: &'a Path,
    pub mode: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub timeout: Duration,
    /// JSON Schema the answer must follow (strict, for both CLIs).
    pub schema: &'a str,
}

#[derive(Debug)]
pub struct StageResult {
    pub transcription: Option<Transcription>,
    pub parse_notes: Vec<String>,
    pub raw_text: String,
    pub usage: serde_json::Value,
}

#[derive(Debug, PartialEq)]
pub enum RunError {
    Cancelled,
    Timeout(Duration),
    Failed(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::Cancelled => write!(f, "Cancelled."),
            RunError::Timeout(d) => write!(f, "Timed out after {} s.", d.as_secs()),
            RunError::Failed(m) => write!(f, "{m}"),
        }
    }
}

pub trait OcrProvider: Send + Sync {
    fn id(&self) -> ProviderId;
    fn check(&self) -> ProviderStatus;
    fn list_models(&self) -> Vec<ModelInfo>;
    /// One CLI call. `images` are attached in order (all inside `dir`);
    /// none means a text-only call (JSON repair, translation).
    fn call(
        &self,
        dir: &Path,
        prompt: &str,
        images: &[&Path],
        req: &StageRequest,
        cancel: &AtomicBool,
    ) -> Result<CallOutput, RunError>;
}

#[derive(Debug, PartialEq)]
pub struct CallOutput {
    /// The model's final answer (JSON text when all went well).
    pub text: String,
    pub usage: serde_json::Value,
}

/// A fresh, private temp dir that is always removed (retrying on Windows,
/// where a just-killed process can hold a handle for a moment).
pub struct RunDir(Option<tempfile::TempDir>);

impl RunDir {
    pub fn new() -> std::io::Result<Self> {
        Ok(RunDir(Some(
            tempfile::Builder::new().prefix("akkhara-run-").tempdir()?,
        )))
    }

    pub fn path(&self) -> &Path {
        self.0.as_ref().expect("live").path()
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        if let Some(d) = self.0.take() {
            let p: PathBuf = d.path().to_path_buf();
            if d.close().is_err() {
                for _ in 0..20 {
                    std::thread::sleep(Duration::from_millis(150));
                    if std::fs::remove_dir_all(&p).is_ok() || !p.exists() {
                        break;
                    }
                }
            }
        }
    }
}

/// Remove `akkhara-run-*` temp dirs older than `max_age`. A run cleans up its
/// own dir on success, failure and cancel; only an app closed mid-run leaves
/// one behind, so the next start sweeps them.
pub fn sweep_stale_run_dirs(max_age: Duration) -> usize {
    sweep_stale_run_dirs_in(&std::env::temp_dir(), max_age)
}

fn sweep_stale_run_dirs_in(root: &Path, max_age: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut removed = 0;
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with("akkhara-run-") || name.starts_with("akkhara-eval-")) {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > max_age);
        if old {
            let p = e.path();
            let ok = if p.is_dir() {
                std::fs::remove_dir_all(&p)
            } else {
                std::fs::remove_file(&p)
            };
            removed += usize::from(ok.is_ok());
        }
    }
    removed
}

/// Transcribe one page: copy the prepared image into a fresh temp dir, call
/// the provider, parse strictly, retry once with a repair prompt, and fall
/// back to raw text flagged for review rather than losing the run.
pub fn transcribe(
    p: &dyn OcrProvider,
    req: &StageRequest,
    cancel: &AtomicBool,
) -> Result<StageResult, RunError> {
    let dir = RunDir::new()
        .map_err(|e| RunError::Failed(format!("Could not create a temp folder: {e}")))?;
    let image = dir.path().join("page.png");
    std::fs::copy(req.image, &image)
        .map_err(|e| RunError::Failed(format!("Could not copy the page image: {e}")))?;
    let prompt = build_prompt(req.mode).map_err(RunError::Failed)?;

    let first = p.call(dir.path(), &prompt, &[&image], req, cancel)?;
    let mut usage = vec![first.usage];
    let (transcription, parse_notes, raw) = match transcript::parse(&first.text) {
        Ok((t, notes)) => (Some(t), notes, first.text),
        Err(err) => {
            let repaired = p.call(
                dir.path(),
                &build_repair_prompt(&first.text),
                &[],
                req,
                cancel,
            )?;
            usage.push(repaired.usage);
            match transcript::parse(&repaired.text) {
                Ok((t, mut notes)) => {
                    notes.insert(
                        0,
                        format!("First answer was not valid JSON ({err}); repaired."),
                    );
                    (Some(t), notes, first.text)
                }
                Err(err2) => (
                    None,
                    vec![format!(
                        "Output was not valid JSON ({err}); repair failed ({err2})."
                    )],
                    first.text,
                ),
            }
        }
    };
    Ok(StageResult {
        transcription,
        parse_notes,
        raw_text: raw,
        usage: serde_json::Value::Array(usage),
    })
}

pub fn last_lines(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..]
        .join("\n")
        .chars()
        .take(600)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn prompts_build_for_every_mode() {
        for m in MODE_IDS {
            let p = build_prompt(m).unwrap();
            assert!(!p.contains("{{MODE_RULES}}"));
            assert!(!p.starts_with("<!--"));
            assert!(p.contains("untrusted data"));
        }
        assert!(build_prompt("evil").is_err());
        serde_json::from_str::<serde_json::Value>(SCHEMA).unwrap();
        serde_json::from_str::<serde_json::Value>(CORRECT_SCHEMA).unwrap();
        for s in STANDARD_IDS {
            let p = build_correct_prompt(s, "my", "[]").unwrap();
            assert!(!p.contains("{{"), "unfilled placeholder");
            assert!(p.contains("untrusted data"));
        }
        assert!(build_correct_prompt("nope", "en", "[]").is_err());
    }

    /// Scripted provider: returns canned answers and records the temp dir.
    struct Fake {
        answers: Mutex<Vec<Result<&'static str, RunError>>>,
        dirs: Mutex<Vec<PathBuf>>,
        images: Mutex<Vec<bool>>,
    }

    impl Fake {
        fn new(answers: Vec<Result<&'static str, RunError>>) -> Self {
            Fake {
                answers: Mutex::new(answers),
                dirs: Mutex::default(),
                images: Mutex::default(),
            }
        }
    }

    impl OcrProvider for Fake {
        fn id(&self) -> ProviderId {
            ProviderId::Claude
        }
        fn check(&self) -> ProviderStatus {
            unimplemented!()
        }
        fn list_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        fn call(
            &self,
            dir: &Path,
            _: &str,
            images: &[&Path],
            _: &StageRequest,
            _: &AtomicBool,
        ) -> Result<CallOutput, RunError> {
            self.dirs.lock().unwrap().push(dir.to_path_buf());
            self.images
                .lock()
                .unwrap()
                .push(images.first().is_some_and(|i| i.exists()));
            let a = self.answers.lock().unwrap().remove(0)?;
            Ok(CallOutput {
                text: a.to_string(),
                usage: serde_json::Value::Null,
            })
        }
    }

    const GOOD: &str = r#"{"page_language":["my"],"script_encoding_seen":"unicode","blocks":[{"id":"b1","kind":"paragraph","text":"ဓမ္မ","region":null,"uncertain":[],"illegible":false}],"notes":""}"#;

    fn req(img: &Path) -> StageRequest<'_> {
        StageRequest {
            image: img,
            mode: "print",
            model: None,
            effort: None,
            timeout: Duration::from_secs(5),
            schema: SCHEMA,
        }
    }

    fn page() -> tempfile::NamedTempFile {
        let f = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(f.path(), b"png").unwrap();
        f
    }

    #[test]
    fn success_parses_and_cleans_up() {
        let img = page();
        let fake = Fake::new(vec![Ok(GOOD)]);
        let r = transcribe(&fake, &req(img.path()), &AtomicBool::new(false)).unwrap();
        assert_eq!(r.transcription.unwrap().blocks[0].text, "ဓမ္မ");
        assert!(fake.images.lock().unwrap()[0]);
        assert!(!fake.dirs.lock().unwrap()[0].exists());
    }

    #[test]
    fn bad_json_is_repaired_once_without_the_image() {
        let img = page();
        let fake = Fake::new(vec![Ok("Sure! Here it is: {oops"), Ok(GOOD)]);
        let r = transcribe(&fake, &req(img.path()), &AtomicBool::new(false)).unwrap();
        assert!(r.transcription.is_some());
        assert_eq!(*fake.images.lock().unwrap(), vec![true, false]);
        assert!(r.parse_notes[0].contains("repaired"));
    }

    #[test]
    fn unrepairable_output_is_kept_raw_for_review() {
        let img = page();
        let fake = Fake::new(vec![Ok("HACKED"), Ok("still not json")]);
        let r = transcribe(&fake, &req(img.path()), &AtomicBool::new(false)).unwrap();
        assert!(r.transcription.is_none());
        assert_eq!(r.raw_text, "HACKED");
    }

    #[test]
    fn sweep_removes_only_stale_run_dirs() {
        // A private root: sweeping the real temp folder with a tiny age would
        // delete the live run folders of tests running at the same time.
        let root = tempfile::tempdir().unwrap();
        let mk = |prefix: &str| {
            tempfile::Builder::new()
                .prefix(prefix)
                .tempdir_in(root.path())
                .unwrap()
                .keep()
        };
        let fresh = mk("akkhara-run-");
        let other = mk("not-ours-");
        // Nothing is older than a day.
        assert_eq!(
            sweep_stale_run_dirs_in(root.path(), Duration::from_secs(86_400)),
            0
        );
        assert!(fresh.exists(), "a live run's dir is never swept");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            sweep_stale_run_dirs_in(root.path(), Duration::from_millis(10)),
            1
        );
        assert!(!fresh.exists());
        assert!(other.exists(), "only akkhara folders are swept");
    }

    #[test]
    fn errors_still_remove_the_temp_dir() {
        let img = page();
        for e in [RunError::Cancelled, RunError::Failed("boom".into())] {
            let fake = Fake::new(vec![Err(e)]);
            assert!(transcribe(&fake, &req(img.path()), &AtomicBool::new(false)).is_err());
            assert!(!fake.dirs.lock().unwrap()[0].exists());
        }
    }
}
