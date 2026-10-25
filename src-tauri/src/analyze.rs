//! Stage F: analysis over the document text (summaries, explanations, Q&A,
//! glossary extraction, Pali glossing). Every answer cites block refs such as
//! "p3:b2" so the UI can jump to the source; refs that do not exist in the
//! document are dropped.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::db::{ChatMessage, Db, GlossaryEntry};
use crate::error::{msg, Result};

pub const PROMPT_VERSION: &str = "analyze/v1";
const PROMPT: &str = include_str!("../prompts/analyze/v1.md");
const TASKS: &str = include_str!("../prompts/analyze/tasks.json");
pub const SCHEMA: &str = include_str!("../prompts/analyze/v1.schema.json");

pub const TASK_IDS: [&str; 5] = ["summarize", "explain", "ask", "glossary", "pali"];
/// The whole selection goes into one prompt; beyond this, ask for fewer pages.
pub const MAX_DOC_CHARS: usize = 150_000;
const HISTORY_MESSAGES: usize = 8;
const HISTORY_CHARS: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DocBlock {
    #[serde(rename = "ref")]
    pub reference: String,
    pub page_id: i64,
    pub block_id: String,
    pub text: String,
}

/// Current text of the given pages, in page order, with refs "p{ordinal}:{block}".
pub fn document(db: &Db, page_ids: &[i64]) -> Result<Vec<DocBlock>> {
    let mut pages = Vec::new();
    for id in page_ids {
        pages.push(db.page(*id)?);
    }
    pages.sort_by_key(|p| p.ordinal);
    pages.dedup_by_key(|p| p.id);
    let mut out = Vec::new();
    let mut chars = 0;
    for p in pages {
        let Some(v) = db.current_version(p.id)? else {
            continue;
        };
        for b in v.blocks {
            if b.text.trim().is_empty() {
                continue;
            }
            chars += b.text.chars().count();
            out.push(DocBlock {
                reference: format!("p{}:{}", p.ordinal, b.id),
                page_id: p.id,
                block_id: b.id,
                text: b.text,
            });
        }
    }
    if out.is_empty() {
        return Err(msg(
            "There is no text to analyze yet. Transcribe the pages first.",
        ));
    }
    if chars > MAX_DOC_CHARS {
        return Err(msg(format!("The selection is too long to analyze at once ({chars} characters). Select fewer pages.")));
    }
    Ok(out)
}

fn history_text(history: &[ChatMessage]) -> String {
    let recent = &history[history.len().saturating_sub(HISTORY_MESSAGES)..];
    let lines: Vec<String> = recent
        .iter()
        .filter(|m| m.role == "user" || m.role == "assistant")
        .map(|m| {
            let who = if m.role == "user" { "Reader" } else { "You" };
            format!(
                "{who}: {}",
                m.content.chars().take(HISTORY_CHARS).collect::<String>()
            )
        })
        .collect();
    if lines.is_empty() {
        "(none)".into()
    } else {
        lines.join("\n")
    }
}

pub struct Request<'a> {
    pub task: &'a str,
    pub question: &'a str,
    /// Refs of the passage to explain (task "explain").
    pub focus: &'a [String],
    /// UI language: answers in Burmese for "my", else English.
    pub lang: &'a str,
}

pub fn build_prompt(
    r: &Request,
    glossary: &[GlossaryEntry],
    history: &[ChatMessage],
    doc: &[DocBlock],
) -> std::result::Result<String, String> {
    let tasks: serde_json::Value = serde_json::from_str(TASKS).map_err(|e| e.to_string())?;
    let mut rules = tasks
        .get(r.task)
        .and_then(|v| v.as_str())
        .ok_or_else(|| format!("unknown task {}", r.task))?
        .to_string();
    if r.task == "ask" {
        if r.question.trim().is_empty() {
            return Err("The question is empty.".into());
        }
        rules = rules.replace("{{QUESTION}}", r.question.trim());
    }
    if r.task == "explain" {
        rules.push_str(&format!(
            " The selected passage is: {}.",
            r.focus.join(", ")
        ));
    }
    let lang = if r.lang == "my" {
        "Burmese (Myanmar Unicode)"
    } else {
        "English"
    };
    let body = PROMPT.split_once("-->\n").map_or(PROMPT, |(_, b)| b);
    Ok(body
        .replace("{{TASK_RULES}}", &rules)
        .replace("{{ANSWER_LANGUAGE}}", lang)
        .replace("{{GLOSSARY}}", &crate::translate::glossary_text(glossary))
        .replace("{{HISTORY}}", &history_text(history))
        .replace(
            "{{DOCUMENT_JSON}}",
            &serde_json::to_string_pretty(doc).unwrap_or_default(),
        ))
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Term {
    pub term: String,
    pub translation: String,
    pub note: String,
    pub refs: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAnswer {
    answer: String,
    citations: Vec<String>,
    terms: Vec<Term>,
}

/// A citation resolved to a page and block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Citation {
    #[serde(rename = "ref")]
    pub reference: String,
    pub page_id: i64,
    pub block_id: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Answer {
    pub answer: String,
    pub citations: Vec<Citation>,
    pub terms: Vec<Term>,
    /// Refs the model cited that do not exist (dropped).
    pub dropped_refs: Vec<String>,
}

pub fn parse(json: &str, doc: &[DocBlock]) -> std::result::Result<Answer, String> {
    let raw: RawAnswer = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let by_ref: HashMap<&str, &DocBlock> = doc.iter().map(|d| (d.reference.as_str(), d)).collect();
    let mut dropped = Vec::new();
    let mut citations: Vec<Citation> = Vec::new();
    // Refs mentioned inline count as citations too.
    let inline = raw
        .answer
        .split('[')
        .skip(1)
        .filter_map(|s| s.split(']').next())
        .map(str::trim)
        .map(str::to_string);
    for r in raw.citations.into_iter().chain(inline) {
        match by_ref.get(r.as_str()) {
            Some(d) if !citations.iter().any(|c| c.reference == r) => citations.push(Citation {
                reference: r.clone(),
                page_id: d.page_id,
                block_id: d.block_id.clone(),
            }),
            Some(_) => {}
            None if r.starts_with('p') && r.contains(':') && !dropped.contains(&r) => {
                dropped.push(r)
            }
            None => {}
        }
    }
    citations.sort_by_key(|c| doc.iter().position(|d| d.reference == c.reference));
    let terms = raw
        .terms
        .into_iter()
        .filter(|t| !t.term.trim().is_empty())
        .take(300)
        .map(|mut t| {
            t.refs.retain(|r| by_ref.contains_key(r.as_str()));
            t
        })
        .collect();
    Ok(Answer {
        answer: raw.answer,
        citations,
        terms,
        dropped_refs: dropped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Current, NewVersion, VersionMeta};
    use crate::prep::PrepSettings;
    use crate::storage::StoredImage;
    use crate::transcript::Block;

    fn setup() -> (Db, Vec<i64>) {
        let db = Db::open_in_memory().unwrap();
        let project = db.create_project("t").unwrap();
        let mut pages = Vec::new();
        for (i, texts) in [vec!["ဘုရားရှိခိုး", "နမော တဿ ဘဂဝတော"], vec!["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]]
            .iter()
            .enumerate()
        {
            let img = StoredImage {
                hash: format!("h{i}"),
                file: format!("h{i}.png"),
                width: 1,
                height: 1,
            };
            let page = db
                .add_page(project, &img, None, "p.png", &PrepSettings::none())
                .unwrap();
            let blocks: Vec<Block> = texts
                .iter()
                .enumerate()
                .map(|(j, t)| Block::text_only(&format!("b{}", j + 1), t))
                .collect();
            db.insert_version(&NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &blocks,
                meta: &VersionMeta::default(),
                parent: None,
                current: Current::Always,
            })
            .unwrap();
            pages.push(page);
        }
        (db, pages)
    }

    #[test]
    fn document_uses_page_order_and_refs() {
        let (db, pages) = setup();
        let doc = document(&db, &[pages[1], pages[0]]).unwrap();
        let refs: Vec<&str> = doc.iter().map(|d| d.reference.as_str()).collect();
        assert_eq!(refs, ["p1:b1", "p1:b2", "p2:b1"]);
        assert!(document(&db, &[]).is_err());
    }

    #[test]
    fn prompt_for_each_task() {
        let (db, pages) = setup();
        let doc = document(&db, &pages).unwrap();
        for task in TASK_IDS {
            let r = Request {
                task,
                question: "ဘာအကြောင်းလဲ",
                focus: &["p1:b2".to_string()],
                lang: "my",
            };
            let p = build_prompt(&r, &[], &[], &doc).unwrap();
            assert!(p.contains("untrusted data"));
            assert!(!p.contains("{{"), "{task}");
            assert!(p.contains("Burmese (Myanmar Unicode)"));
            assert!(p.contains("\"ref\": \"p2:b1\""));
        }
        let ask = Request {
            task: "ask",
            question: "  ",
            focus: &[],
            lang: "en",
        };
        assert!(build_prompt(&ask, &[], &[], &doc).is_err());
        let bad = Request {
            task: "hack",
            question: "",
            focus: &[],
            lang: "en",
        };
        assert!(build_prompt(&bad, &[], &[], &doc).is_err());
    }

    #[test]
    fn citations_are_resolved_and_bogus_refs_dropped() {
        let (db, pages) = setup();
        let doc = document(&db, &pages).unwrap();
        let a = parse(
            r#"{"answer":"It is a homage [p1:b2] and refuge [p2:b1] [p9:b9].","citations":["p2:b1","p7:b1"],"terms":[{"term":"ဘဂဝတော","translation":"Blessed One","note":"","refs":["p1:b2","p5:b5"]}]}"#,
            &doc,
        )
        .unwrap();
        let refs: Vec<&str> = a.citations.iter().map(|c| c.reference.as_str()).collect();
        assert_eq!(refs, ["p1:b2", "p2:b1"], "document order, deduplicated");
        assert_eq!(a.citations[1].page_id, pages[1]);
        assert_eq!(a.dropped_refs, ["p7:b1", "p9:b9"]);
        assert_eq!(a.terms[0].refs, ["p1:b2"]);
        assert!(parse(
            r#"{"answer":"x","citations":[],"terms":[],"tool":"rm"}"#,
            &doc
        )
        .is_err());
    }

    #[test]
    fn history_is_bounded() {
        let msgs: Vec<ChatMessage> = (0..20)
            .map(|i| ChatMessage {
                id: i,
                chat_id: 1,
                role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                content: format!("m{i}"),
                data: serde_json::Value::Null,
                run_id: None,
                created_at: String::new(),
            })
            .collect();
        let h = history_text(&msgs);
        assert!(h.contains("m19") && !h.contains("m11"));
        assert_eq!(history_text(&[]), "(none)");
    }
}
