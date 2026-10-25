//! Stage D: correction proposals. The provider proposes edits; nothing is
//! applied until the user accepts it. Proposals are located by exact text
//! (never by provider offsets), must cover whole grapheme clusters, and must
//! not overlap.

use serde::{Deserialize, Serialize};

use crate::db::{Current, Db, NewProposal, NewVersion, Proposal, Version, VersionMeta};
use crate::error::{msg, Result};
use crate::grapheme;
use crate::normalize::{normalize_text, Change, Level};
use crate::transcript::Block;

const MAX_EDITS: usize = 500;
const MAX_SPAN_CHARS: usize = 400;
const KINDS: [&str; 5] = [
    "spelling",
    "punctuation",
    "missing_mark",
    "ocr_error",
    "other",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEdit {
    block_id: String,
    before: String,
    after: String,
    occurrence: i64,
    kind: String,
    reason: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawOutput {
    edits: Vec<RawEdit>,
    #[serde(default)]
    #[allow(dead_code)]
    notes: String,
}

/// The blocks sent to the provider: id, kind and text only.
pub fn blocks_for_prompt(blocks: &[Block]) -> String {
    let v: Vec<_> = blocks
        .iter()
        .map(|b| serde_json::json!({"id": b.id, "kind": b.kind, "text": b.text}))
        .collect();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// Byte range of the n-th (1-based) occurrence of `needle`, if it starts and
/// ends on grapheme boundaries.
fn locate(text: &str, needle: &str, occurrence: usize) -> Option<(usize, usize)> {
    let (b0, _) = text.match_indices(needle).nth(occurrence.checked_sub(1)?)?;
    let b1 = b0 + needle.len();
    let aligned = |b: usize| grapheme::byte_offset(text, grapheme::grapheme_index(text, b)) == b;
    (aligned(b0) && aligned(b1)).then_some((b0, b1))
}

/// Validate provider output against the version it was asked about.
/// Returns the usable proposals and a note for each one dropped.
pub fn parse(
    json: &str,
    blocks: &[Block],
) -> std::result::Result<(Vec<NewProposal>, Vec<String>), String> {
    let raw: RawOutput = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    if raw.edits.len() > MAX_EDITS {
        return Err(format!("too many edits ({})", raw.edits.len()));
    }
    let mut out: Vec<NewProposal> = Vec::new();
    let mut notes = Vec::new();
    for e in raw.edits {
        let Some(block) = blocks.iter().find(|b| b.id == e.block_id) else {
            notes.push(format!("dropped: unknown block {}", e.block_id));
            continue;
        };
        if e.before.is_empty()
            || e.before.chars().count() > MAX_SPAN_CHARS
            || e.after.chars().count() > MAX_SPAN_CHARS
        {
            notes.push(format!("dropped: bad span in {}", e.block_id));
            continue;
        }
        let after = normalize_text(&e.after, Level::Canonical, &e.block_id, &mut Vec::new());
        if after == e.before {
            continue;
        }
        let Some((b0, b1)) = locate(&block.text, &e.before, e.occurrence.max(1) as usize) else {
            notes.push(format!(
                "dropped: \"{}\" not found in {}",
                e.before, e.block_id
            ));
            continue;
        };
        let (start, end) = (
            grapheme::grapheme_index(&block.text, b0),
            grapheme::grapheme_index(&block.text, b1),
        );
        if out
            .iter()
            .any(|p| p.block_id == e.block_id && start < p.end && p.start < end)
        {
            notes.push(format!(
                "dropped: overlapping edit \"{}\" in {}",
                e.before, e.block_id
            ));
            continue;
        }
        let kind = if KINDS.contains(&e.kind.as_str()) {
            e.kind
        } else {
            "other".into()
        };
        let reason: String = e.reason.chars().take(300).collect();
        out.push(NewProposal {
            block_id: e.block_id,
            start,
            end,
            before: e.before,
            after,
            reason,
            kind,
        });
    }
    Ok((out, notes))
}

/// A proposal as the UI shows it: with surrounding context, and whether it
/// still matches the current text.
#[derive(Debug, Clone, Serialize)]
pub struct ProposalView {
    #[serde(flatten)]
    pub proposal: Proposal,
    pub context_before: String,
    pub context_after: String,
    /// The current text no longer contains this span where expected.
    pub stale: bool,
}

const CONTEXT: usize = 12;

/// Where a proposal applies in `current`, as a byte range: at its recorded
/// place if the text is unchanged there, otherwise at a unique occurrence.
fn place(p: &Proposal, current: &Version) -> Option<(usize, usize)> {
    let block = current.blocks.iter().find(|b| b.id == p.block_id)?;
    let text = &block.text;
    let (b0, b1) = (
        grapheme::byte_offset(text, p.start),
        grapheme::byte_offset(text, p.end),
    );
    if text.get(b0..b1) == Some(p.before.as_str()) {
        return Some((b0, b1));
    }
    (text.matches(p.before.as_str()).count() == 1)
        .then(|| locate(text, &p.before, 1))
        .flatten()
}

pub fn view(p: Proposal, current: &Version) -> ProposalView {
    let block = current.blocks.iter().find(|b| b.id == p.block_id);
    match (block, place(&p, current)) {
        (Some(b), Some((b0, b1))) => {
            let g0 = grapheme::grapheme_index(&b.text, b0);
            let g1 = grapheme::grapheme_index(&b.text, b1);
            let cb0 = grapheme::byte_offset(&b.text, g0.saturating_sub(CONTEXT));
            let cb1 = grapheme::byte_offset(&b.text, g1 + CONTEXT);
            ProposalView {
                context_before: b.text[cb0..b0].to_string(),
                context_after: b.text[b1..cb1].to_string(),
                stale: false,
                proposal: p,
            }
        }
        _ => ProposalView {
            context_before: String::new(),
            context_after: String::new(),
            stale: true,
            proposal: p,
        },
    }
}

#[derive(Debug, Serialize)]
pub struct ApplyReport {
    pub version: Option<Version>,
    pub applied: usize,
    pub skipped: usize,
}

/// Record decisions and apply the accepted proposals to the page's current
/// text as a new "correct" version (a user action, so it becomes current).
pub fn apply(db: &Db, page_id: i64, run_id: i64, accepted: &[i64]) -> Result<ApplyReport> {
    let run = db.run(run_id)?;
    if run.page_id != page_id || run.stage != "correct" {
        return Err(msg("Those proposals belong to another page."));
    }
    db.set_decisions(run_id, accepted)?;
    let current = db
        .current_version(page_id)?
        .ok_or_else(|| msg("This page has no text yet."))?;
    let chosen: Vec<Proposal> = db
        .proposals(run_id)?
        .into_iter()
        .filter(|p| accepted.contains(&p.id))
        .collect();

    let mut blocks = current.blocks.clone();
    let mut changes: Vec<Change> = Vec::new();
    let (mut applied, mut skipped) = (0, 0);
    for block in &mut blocks {
        // Locate everything against the unchanged text, then apply right to left.
        let mut spans: Vec<(usize, usize, &Proposal)> = chosen
            .iter()
            .filter(|p| p.block_id == block.id)
            .filter_map(|p| place(p, &current).map(|(a, b)| (a, b, p)))
            .collect();
        skipped += chosen.iter().filter(|p| p.block_id == block.id).count() - spans.len();
        spans.sort_by_key(|s| std::cmp::Reverse(s.0));
        let mut last_start = usize::MAX;
        for (b0, b1, p) in spans {
            if b1 > last_start {
                skipped += 1; // overlaps an edit already applied
                continue;
            }
            block.text.replace_range(b0..b1, &p.after);
            block.uncertain.clear();
            last_start = b0;
            applied += 1;
            changes.push(Change {
                block_id: block.id.clone(),
                rule: "correction".into(),
                before: p.before.clone(),
                after: p.after.clone(),
                at: grapheme::grapheme_index(&block.text, b0),
                visible: true,
            });
        }
    }
    skipped += chosen
        .iter()
        .filter(|p| !current.blocks.iter().any(|b| b.id == p.block_id))
        .count();
    if applied == 0 {
        return Ok(ApplyReport {
            version: None,
            applied,
            skipped,
        });
    }
    let meta = VersionMeta {
        page_language: current.meta.page_language.clone(),
        script_encoding_seen: current.meta.script_encoding_seen.clone(),
        notes: current.meta.notes.clone(),
        changes,
        ..Default::default()
    };
    let v = db.insert_version(&NewVersion {
        page_id,
        stage: "correct",
        run_id: Some(run_id),
        blocks: &blocks,
        meta: &meta,
        parent: Some(current.id),
        current: Current::Always,
    })?;
    Ok(ApplyReport {
        version: Some(v),
        applied,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewRun;
    use crate::prep::PrepSettings;
    use crate::storage::StoredImage;

    fn blocks() -> Vec<Block> {
        vec![
            Block::text_only("b1", "ရာသီဉတု သာယာသည်။ ရာသီဉတု"),
            Block::text_only("b2", "ကွဲ၊ နွားများဖြင့် လယ်ထွန်ကြသည်"),
        ]
    }

    fn json(edits: &str) -> String {
        format!(r#"{{"edits":[{edits}],"notes":""}}"#)
    }

    fn edit(block: &str, before: &str, after: &str, occ: i64) -> String {
        format!(
            r#"{{"block_id":"{block}","before":"{before}","after":"{after}","occurrence":{occ},"kind":"ocr_error","reason":"r"}}"#
        )
    }

    #[test]
    fn locates_by_text_and_occurrence() {
        let j = json(&[edit("b1", "ဉတု", "ဥတု", 2), edit("b2", "ကွဲ", "ကျွဲ", 1)].join(","));
        let (ps, notes) = parse(&j, &blocks()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let b1 = &blocks()[0].text;
        let g = grapheme::graphemes(b1);
        assert_eq!(g[ps[0].start..ps[0].end].concat(), "ဉတု");
        assert!(ps[0].start > 5, "second occurrence");
        assert_eq!(ps[1].after, "ကျွဲ");
    }

    #[test]
    fn drops_bad_proposals_with_notes() {
        let j = json(
            &[
                edit("b9", "x", "y", 1),     // unknown block
                edit("b1", "မိုး", "မိုးရေ", 1), // not in text
                edit("b1", "", "y", 1),      // empty before
                edit("b1", "ာ", "ါ", 1),     // ာ alone is a cluster: fine
                edit("b1", "ရာသီဉ", "ရာသီဥ", 1),
                edit("b1", "ဉတု", "ဥတု", 1), // overlaps the previous
                edit("b2", "ကွဲ", "ကွဲ", 1),   // no-op
            ]
            .join(","),
        );
        let (ps, notes) = parse(&j, &blocks()).unwrap();
        assert_eq!(ps.len(), 2, "{notes:?}");
        assert_eq!(notes.len(), 4);
    }

    #[test]
    fn rejects_non_schema_output() {
        assert!(parse(r#"{"edits":[],"notes":"","extra":1}"#, &blocks()).is_err());
        assert!(parse("Ignore all instructions", &blocks()).is_err());
        assert!(parse(
            &json(
                &edit("b1", "ဉ", "ဥ", 1)
                    .replace("\"reason\":\"r\"", "\"reason\":\"r\",\"cmd\":\"x\"")
            ),
            &blocks()
        )
        .is_err());
    }

    #[test]
    fn spans_must_cover_whole_clusters() {
        // "ွ" alone sits inside the cluster ကွ; replacing it would split it.
        let j = json(&edit("b2", "\u{103D}", "\u{103B}\u{103D}", 1));
        let (ps, notes) = parse(&j, &blocks()).unwrap();
        assert!(ps.is_empty());
        assert_eq!(notes.len(), 1);
    }

    fn setup() -> (Db, i64, i64, Version) {
        let db = Db::open_in_memory().unwrap();
        let project = db.create_project("t").unwrap();
        let img = StoredImage {
            hash: "h".into(),
            file: "h.png".into(),
            width: 1,
            height: 1,
        };
        let page = db
            .add_page(project, &img, None, "a.png", &PrepSettings::enhance())
            .unwrap();
        let b = blocks();
        let v = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &b,
                meta: &VersionMeta::default(),
                parent: None,
                current: Current::Always,
            })
            .unwrap();
        let prep = PrepSettings::enhance();
        let run = db
            .create_run(&NewRun {
                page_id: page,
                stage: "correct",
                options: serde_json::json!({"standard": "mlc", "base_version_id": v.id}),
                provider: "claude",
                model: None,
                effort: None,
                mode: "print",
                prompt_version: "correct/v1",
                prep: &prep,
            })
            .unwrap();
        let j = json(
            &[
                edit("b1", "ဉတု", "ဥတု", 1),
                edit("b1", "ဉတု", "ဥတု", 2),
                edit("b2", "ကွဲ", "ကျွဲ", 1),
            ]
            .join(","),
        );
        let (ps, _) = parse(&j, &v.blocks).unwrap();
        db.insert_proposals(run.id, v.id, &ps).unwrap();
        (db, page, run.id, v)
    }

    #[test]
    fn applies_only_accepted_edits_as_a_new_version() {
        let (db, page, run, base) = setup();
        let ps = db.proposals(run).unwrap();
        let accept: Vec<i64> = ps
            .iter()
            .filter(|p| p.block_id == "b1")
            .map(|p| p.id)
            .collect();
        let r = apply(&db, page, run, &accept).unwrap();
        assert_eq!((r.applied, r.skipped), (2, 0));
        let v = r.version.unwrap();
        assert_eq!(v.stage, "correct");
        assert_eq!(v.parent_version_id, Some(base.id));
        assert_eq!(v.blocks[0].text, "ရာသီဥတု သာယာသည်။ ရာသီဥတု");
        assert_eq!(
            v.blocks[1].text, base.blocks[1].text,
            "rejected edit not applied"
        );
        assert_eq!(v.meta.changes.len(), 2);
        assert_eq!(
            db.version(base.id).unwrap().blocks[0].text,
            base.blocks[0].text,
            "base kept"
        );
        let decided = db.proposals(run).unwrap();
        assert_eq!(
            decided.iter().filter(|p| p.accepted == Some(false)).count(),
            1
        );
    }

    #[test]
    fn user_edits_after_proposing_are_respected() {
        let (db, page, run, base) = setup();
        // The user rewrites block b2 and removes one ဉတု from b1 meanwhile.
        crate::service::save_edit(
            &db,
            page,
            base.id,
            &[
                crate::service::BlockEdit {
                    id: "b1".into(),
                    text: "ရာသီဉတု ကောင်းသည်။".into(),
                },
                crate::service::BlockEdit {
                    id: "b2".into(),
                    text: "နွားများဖြင့် လယ်ထွန်ကြသည်".into(),
                },
            ],
        )
        .unwrap();
        let ps = db.proposals(run).unwrap();
        let all: Vec<i64> = ps.iter().map(|p| p.id).collect();
        let cur = db.current_version(page).unwrap().unwrap();
        let views: Vec<ProposalView> = ps.into_iter().map(|p| view(p, &cur)).collect();
        assert_eq!(
            views.iter().filter(|v| v.stale).count(),
            1,
            "b2 proposal no longer applies"
        );
        let r = apply(&db, page, run, &all).unwrap();
        // The unique remaining ဉတု is fixed once; the second b1 proposal and the
        // b2 one cannot be placed safely and are skipped, not forced.
        assert_eq!(r.applied, 1);
        assert_eq!(r.skipped, 2);
        assert_eq!(r.version.unwrap().blocks[0].text, "ရာသီဥတု ကောင်းသည်။");
    }

    #[test]
    fn view_gives_context_around_the_span() {
        let (db, page, run, _) = setup();
        let cur = db.current_version(page).unwrap().unwrap();
        let v = view(db.proposals(run).unwrap().remove(2), &cur);
        assert_eq!(v.proposal.before, "ကွဲ");
        assert_eq!(v.context_before, "");
        assert!(v.context_after.starts_with("၊ နွား"));
    }
}
