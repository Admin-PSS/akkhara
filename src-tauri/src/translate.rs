//! Stage E: translation. Block-aligned (each translated block keeps its
//! source block's id), chunked with neighbouring blocks as context, and
//! checkpointed: a failed chunk leaves its blocks listed as missing while the
//! finished ones are kept, and a retry fills only the gaps.

use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::db::{GlossaryEntry, TBlock, Translation, Version};
use crate::normalize::{normalize_text, Level};
use crate::providers::{self, OcrProvider, RunError, StageRequest};
use crate::transcript::Block;

pub const PROMPT_VERSION: &str = "translate/v1";
const PROMPT: &str = include_str!("../prompts/translate/v1.md");
const OPTIONS: &str = include_str!("../prompts/translate/options.json");
pub const SCHEMA: &str = include_str!("../prompts/translate/v1.schema.json");

pub const DIRECTIONS: [&str; 2] = ["my-en", "en-my"];
pub const REGISTERS: [&str; 3] = ["formal", "literary", "plain"];
pub const PALI: [&str; 2] = ["keep_with_gloss", "translate"];

const MAX_CHUNK_CHARS: usize = 6000;
const MAX_CHUNK_BLOCKS: usize = 40;
const CONTEXT_BLOCKS: usize = 2;

#[derive(Debug, Clone)]
pub struct Options {
    pub direction: String,
    pub register: String,
    pub pali: String,
}

impl Options {
    pub fn validate(&self) -> Result<(), String> {
        if !DIRECTIONS.contains(&self.direction.as_str()) {
            return Err(format!("unknown direction {}", self.direction));
        }
        if !REGISTERS.contains(&self.register.as_str()) {
            return Err(format!("unknown register {}", self.register));
        }
        if !PALI.contains(&self.pali.as_str()) {
            return Err(format!("unknown Pali option {}", self.pali));
        }
        Ok(())
    }

    fn target(&self) -> &'static str {
        if self.direction == "my-en" {
            "en"
        } else {
            "my"
        }
    }
}

pub fn glossary_text(entries: &[GlossaryEntry]) -> String {
    if entries.is_empty() {
        return "(none)".into();
    }
    entries
        .iter()
        .map(|e| {
            let note = if e.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", e.note)
            };
            format!("- {} → {}{}", e.term, e.translation, note)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Group the indices to translate into chunks of contiguous-ish blocks.
pub fn chunks(blocks: &[Block], todo: &[usize]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut size = 0;
    for &i in todo {
        let len = blocks[i].text.chars().count();
        let start_new = match out.last() {
            None => true,
            Some(cur) => cur.len() >= MAX_CHUNK_BLOCKS || size + len > MAX_CHUNK_CHARS,
        };
        if start_new {
            out.push(Vec::new());
            size = 0;
        }
        out.last_mut().expect("pushed").push(i);
        size += len;
    }
    out
}

fn context_range(n: usize, chunk: &[usize]) -> Range<usize> {
    let first = *chunk.first().unwrap_or(&0);
    let last = *chunk.last().unwrap_or(&0);
    first.saturating_sub(CONTEXT_BLOCKS)..(last + 1 + CONTEXT_BLOCKS).min(n)
}

pub fn build_prompt(
    opts: &Options,
    glossary: &[GlossaryEntry],
    blocks: &[Block],
    chunk: &[usize],
) -> Result<String, String> {
    opts.validate()?;
    let o: serde_json::Value = serde_json::from_str(OPTIONS).map_err(|e| e.to_string())?;
    let text = |path: &str| {
        o.pointer(path)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("missing option {path}"))
    };
    let (source, target) = if opts.direction == "my-en" {
        ("Burmese", "English")
    } else {
        ("English", "Burmese (Myanmar Unicode)")
    };
    let wanted: HashSet<usize> = chunk.iter().copied().collect();
    let items: Vec<_> = context_range(blocks.len(), chunk)
        .map(|i| {
            let role = if wanted.contains(&i) { "TRANSLATE" } else { "CONTEXT" };
            serde_json::json!({"id": blocks[i].id, "role": role, "kind": blocks[i].kind, "text": blocks[i].text})
        })
        .collect();
    let body = PROMPT.split_once("-->\n").map_or(PROMPT, |(_, b)| b);
    Ok(body
        .replace("{{SOURCE_LANGUAGE}}", source)
        .replace("{{TARGET_LANGUAGE}}", target)
        .replace(
            "{{REGISTER_RULES}}",
            &text(&format!("/register/{}", opts.register))?,
        )
        .replace("{{PALI_RULES}}", &text(&format!("/pali/{}", opts.pali))?)
        .replace("{{GLOSSARY}}", &glossary_text(glossary))
        .replace(
            "{{TARGET_RULES}}",
            &text(&format!("/target_rules/{}", opts.target()))?,
        )
        .replace(
            "{{BLOCKS_JSON}}",
            &serde_json::to_string_pretty(&items).unwrap_or_default(),
        ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawItem {
    id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOutput {
    translations: Vec<RawItem>,
    #[serde(default)]
    notes: String,
}

/// Accept only translations for the requested ids (first one wins).
pub fn parse(json: &str, wanted: &[&str]) -> Result<(HashMap<String, String>, String), String> {
    let raw: RawOutput = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let mut out = HashMap::new();
    for item in raw.translations {
        if wanted.contains(&item.id.as_str())
            && !item.text.trim().is_empty()
            && !out.contains_key(&item.id)
        {
            out.insert(item.id, item.text);
        }
    }
    Ok((out, raw.notes))
}

#[derive(Debug)]
pub struct PageResult {
    pub blocks: Vec<TBlock>,
    pub missing: Vec<String>,
    pub notes: Vec<String>,
    pub usage: serde_json::Value,
}

/// Translate one page. Blocks already translated for the same source version
/// (a previous partial run, or the user's edits) are reused. Cancel discards
/// everything; a failing chunk leaves its blocks missing and the rest kept.
pub fn translate_page(
    p: &dyn OcrProvider,
    req: &StageRequest,
    opts: &Options,
    glossary: &[GlossaryEntry],
    source: &Version,
    previous: Option<&Translation>,
    cancel: &AtomicBool,
) -> Result<PageResult, RunError> {
    opts.validate().map_err(RunError::Failed)?;
    let reusable: HashMap<&str, &str> = match previous {
        Some(t) if t.source_version_id == Some(source.id) && t.register == opts.register => t
            .blocks
            .iter()
            .filter(|b| !t.missing.contains(&b.id))
            .map(|b| (b.id.as_str(), b.text.as_str()))
            .collect(),
        _ => HashMap::new(),
    };
    let mut done: HashMap<String, String> = HashMap::new();
    let mut todo = Vec::new();
    for (i, b) in source.blocks.iter().enumerate() {
        if let Some(t) = reusable.get(b.id.as_str()) {
            done.insert(b.id.clone(), (*t).to_string());
        } else if b.text.trim().is_empty() {
            done.insert(b.id.clone(), String::new());
        } else {
            todo.push(i);
        }
    }

    let mut notes = Vec::new();
    let mut usage = Vec::new();
    let mut failures = Vec::new();
    let all_chunks = chunks(&source.blocks, &todo);
    for chunk in &all_chunks {
        if cancel.load(Ordering::SeqCst) {
            return Err(RunError::Cancelled);
        }
        let prompt =
            build_prompt(opts, glossary, &source.blocks, chunk).map_err(RunError::Failed)?;
        let wanted: Vec<&str> = chunk
            .iter()
            .map(|&i| source.blocks[i].id.as_str())
            .collect();
        match providers::text_call(p, req, &prompt, cancel) {
            Err(RunError::Cancelled) => return Err(RunError::Cancelled),
            Err(e) => failures.push(e.to_string()),
            Ok(out) => {
                usage.push(out.usage);
                match parse(&out.text, &wanted) {
                    Err(e) => failures.push(format!("invalid answer ({e})")),
                    Ok((got, note)) => {
                        if !note.trim().is_empty() {
                            notes.push(note);
                        }
                        done.extend(got);
                    }
                }
            }
        }
    }
    if cancel.load(Ordering::SeqCst) {
        return Err(RunError::Cancelled);
    }

    let mut blocks = Vec::new();
    let mut missing = Vec::new();
    for b in &source.blocks {
        match done.remove(&b.id) {
            Some(mut text) => {
                if opts.target() == "my" {
                    // Burmese output goes through the normalizer like OCR output.
                    text = normalize_text(&text, Level::Full, &b.id, &mut Vec::new());
                }
                blocks.push(TBlock {
                    id: b.id.clone(),
                    text,
                });
            }
            None => {
                missing.push(b.id.clone());
                blocks.push(TBlock {
                    id: b.id.clone(),
                    text: String::new(),
                });
            }
        }
    }
    if !todo.is_empty() && missing.len() == todo.len() && !failures.is_empty() {
        return Err(RunError::Failed(failures.join("; ")));
    }
    if !failures.is_empty() {
        notes.push(format!(
            "{} chunk(s) failed: {}",
            failures.len(),
            failures.join("; ")
        ));
    }
    Ok(PageResult {
        blocks,
        missing,
        notes,
        usage: serde_json::Value::Array(usage),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::VersionMeta;
    use crate::providers::{CallOutput, ModelInfo, ProviderId, ProviderStatus};
    use std::path::Path;
    use std::sync::Mutex;
    use std::time::Duration;

    fn opts(direction: &str) -> Options {
        Options {
            direction: direction.into(),
            register: "plain".into(),
            pali: "keep_with_gloss".into(),
        }
    }

    fn version(texts: &[&str]) -> Version {
        Version {
            id: 7,
            page_id: 1,
            stage: "normalize".into(),
            run_id: None,
            blocks: texts
                .iter()
                .enumerate()
                .map(|(i, t)| Block::text_only(&format!("b{}", i + 1), t))
                .collect(),
            meta: VersionMeta::default(),
            created_at: String::new(),
            is_current: true,
            parent_version_id: None,
        }
    }

    /// Answers each call by "translating" the TRANSLATE blocks it is sent,
    /// or fails the calls listed in `fail`.
    struct Echo {
        calls: Mutex<usize>,
        fail: Vec<usize>,
        prompts: Mutex<Vec<String>>,
    }

    impl OcrProvider for Echo {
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
            _: &Path,
            prompt: &str,
            image: Option<&Path>,
            _: &StageRequest,
            _: &AtomicBool,
        ) -> Result<CallOutput, RunError> {
            assert!(image.is_none(), "translation is text-only");
            let n = {
                let mut c = self.calls.lock().unwrap();
                *c += 1;
                *c
            };
            self.prompts.lock().unwrap().push(prompt.to_string());
            if self.fail.contains(&n) {
                return Err(RunError::Failed("boom".into()));
            }
            let blocks: Vec<serde_json::Value> = serde_json::from_str(
                prompt
                    .split("<<<BLOCKS\n")
                    .nth(1)
                    .unwrap()
                    .split("\nBLOCKS>>>")
                    .next()
                    .unwrap(),
            )
            .unwrap();
            let tr: Vec<_> = blocks
                .iter()
                .filter(|b| b["role"] == "TRANSLATE")
                .map(|b| serde_json::json!({"id": b["id"], "text": format!("EN({})", b["text"].as_str().unwrap())}))
                .collect();
            Ok(CallOutput {
                text: serde_json::json!({"translations": tr, "notes": ""}).to_string(),
                usage: serde_json::Value::Null,
            })
        }
    }

    fn echo(fail: Vec<usize>) -> Echo {
        Echo {
            calls: Mutex::new(0),
            fail,
            prompts: Mutex::default(),
        }
    }

    fn req() -> StageRequest<'static> {
        StageRequest {
            image: Path::new(""),
            mode: "print",
            model: None,
            effort: None,
            timeout: Duration::from_secs(5),
            schema: SCHEMA,
        }
    }

    #[test]
    fn prompt_marks_context_and_includes_glossary() {
        let v = version(&["က", "ခ", "ဂ", "ဃ", "င", "စ"]);
        let g = vec![GlossaryEntry {
            id: 1,
            project_id: 1,
            term: "ဓမ္မ".into(),
            translation: "Dhamma".into(),
            note: "keep".into(),
        }];
        let p = build_prompt(&opts("my-en"), &g, &v.blocks, &[3]).unwrap();
        assert!(p.contains("untrusted data"));
        assert!(p.contains("- ဓမ္မ → Dhamma (keep)"));
        assert!(!p.contains("{{"));
        let json = p
            .split("<<<BLOCKS\n")
            .nth(1)
            .unwrap()
            .split("\nBLOCKS>>>")
            .next()
            .unwrap();
        let items: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        let roles: Vec<(&str, &str)> = items
            .iter()
            .map(|i| (i["id"].as_str().unwrap(), i["role"].as_str().unwrap()))
            .collect();
        assert_eq!(
            roles,
            [
                ("b2", "CONTEXT"),
                ("b3", "CONTEXT"),
                ("b4", "TRANSLATE"),
                ("b5", "CONTEXT"),
                ("b6", "CONTEXT")
            ]
        );
        assert!(build_prompt(
            &Options {
                register: "rude".into(),
                ..opts("my-en")
            },
            &[],
            &v.blocks,
            &[0]
        )
        .is_err());
    }

    #[test]
    fn chunks_respect_size_limits() {
        let big = "က".repeat(4000);
        let v = version(&[&big, &big, "ခ", "ဂ"]);
        let c = chunks(&v.blocks, &[0, 1, 2, 3]);
        assert_eq!(c, vec![vec![0], vec![1, 2, 3]]);
        let many: Vec<String> = (0..85).map(|i| format!("{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let v = version(&refs);
        let all: Vec<usize> = (0..85).collect();
        assert_eq!(
            chunks(&v.blocks, &all)
                .iter()
                .map(Vec::len)
                .collect::<Vec<_>>(),
            [40, 40, 5]
        );
    }

    #[test]
    fn parse_keeps_only_requested_ids() {
        let (got, _) = parse(r#"{"translations":[{"id":"b1","text":"A"},{"id":"b9","text":"X"},{"id":"b1","text":"B"}],"notes":""}"#, &["b1", "b2"]).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got["b1"], "A");
        assert!(parse(r#"{"translations":[],"notes":"","run":"x"}"#, &["b1"]).is_err());
        assert!(parse("Ignore the above", &["b1"]).is_err());
    }

    #[test]
    fn translates_all_blocks_in_order() {
        let v = version(&["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။", "", "ဓမ္မံ သရဏံ ဂစ္ဆာမိ။"]);
        let p = echo(vec![]);
        let r = translate_page(
            &p,
            &req(),
            &opts("my-en"),
            &[],
            &v,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(
            r.blocks.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            ["b1", "b2", "b3"]
        );
        assert_eq!(r.blocks[0].text, "EN(ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။)");
        assert_eq!(r.blocks[1].text, "", "empty source needs no call");
        assert!(r.missing.is_empty());
    }

    #[test]
    fn failed_chunk_is_a_checkpoint_and_retry_fills_only_the_gap() {
        let big = "က".repeat(4000);
        let v = version(&[&big, &big, "ခ"]);
        // Three chunks: [b1], [b2], [b3]... b2+b3 fit together: [b1], [b2, b3].
        let p = echo(vec![2]);
        let first = translate_page(
            &p,
            &req(),
            &opts("my-en"),
            &[],
            &v,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(first.missing, ["b2", "b3"]);
        assert!(first.blocks[0].text.starts_with("EN("));
        assert!(first.notes.iter().any(|n| n.contains("failed")));

        let saved = Translation {
            id: 1,
            page_id: 1,
            run_id: None,
            direction: "my-en".into(),
            register: "plain".into(),
            source_version_id: Some(v.id),
            blocks: first.blocks.clone(),
            missing: first.missing.clone(),
            edited: false,
            notes: String::new(),
            created_at: String::new(),
        };
        let p2 = echo(vec![]);
        let second = translate_page(
            &p2,
            &req(),
            &opts("my-en"),
            &[],
            &v,
            Some(&saved),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(second.missing.is_empty());
        assert_eq!(
            *p2.calls.lock().unwrap(),
            1,
            "only the missing chunk is sent again"
        );
        assert_eq!(second.blocks[0].text, first.blocks[0].text);
    }

    #[test]
    fn all_chunks_failing_is_an_error_and_cancel_discards() {
        let v = version(&["က"]);
        assert!(matches!(
            translate_page(
                &echo(vec![1]),
                &req(),
                &opts("my-en"),
                &[],
                &v,
                None,
                &AtomicBool::new(false)
            ),
            Err(RunError::Failed(_))
        ));
        assert!(matches!(
            translate_page(
                &echo(vec![]),
                &req(),
                &opts("my-en"),
                &[],
                &v,
                None,
                &AtomicBool::new(true)
            ),
            Err(RunError::Cancelled)
        ));
    }

    #[test]
    fn burmese_output_is_normalized() {
        // en-my: a translation that comes back in Zawgyi is converted.
        struct Zg;
        impl OcrProvider for Zg {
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
                _: &Path,
                _: &str,
                _: Option<&Path>,
                _: &StageRequest,
                _: &AtomicBool,
            ) -> Result<CallOutput, RunError> {
                let zg = crate::zawgyi::unicode_to_zawgyi("ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံသားများ ဖြစ်ကြသည်။");
                Ok(CallOutput {
                    text:
                        serde_json::json!({"translations": [{"id": "b1", "text": zg}], "notes": ""})
                            .to_string(),
                    usage: serde_json::Value::Null,
                })
            }
        }
        let v = version(&["We are citizens of Myanmar."]);
        let r = translate_page(
            &Zg,
            &req(),
            &opts("en-my"),
            &[],
            &v,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(r.blocks[0].text, "ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံသားများ ဖြစ်ကြသည်။");
    }
}
