//! Offline evaluation of Stage G on the Phase 0 outputs (no API calls):
//! do disagreements between two readings point at the real errors?
//! Usage: cargo run --example crosscheck_eval
use similar::{capture_diff_slices, Algorithm, DiffOp};
use std::collections::{BTreeMap, HashSet};
use std::fs;

use akkhara_lib::grapheme;
use akkhara_lib::normalize::{normalize_blocks, Level};
use akkhara_lib::transcript::{blocks_to_text, Block};

fn seq(text: &str) -> Vec<String> {
    grapheme::graphemes(text)
        .into_iter()
        .filter(|g| !g.trim().is_empty())
        .map(str::to_string)
        .collect()
}

/// Indices of `a` that differ from `b` (insertions attach to the grapheme
/// before), exactly as crosscheck::mark places its spans.
fn differing(a: &[String], b: &[String]) -> HashSet<usize> {
    let mut out = HashSet::new();
    for op in capture_diff_slices(Algorithm::Myers, a, b) {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete {
                old_index, old_len, ..
            }
            | DiffOp::Replace {
                old_index, old_len, ..
            } => out.extend(old_index..old_index + old_len),
            DiffOp::Insert { old_index, .. } => {
                out.insert(old_index.saturating_sub(1).min(a.len().saturating_sub(1)));
            }
        }
    }
    out
}

fn normalized(text: &str) -> String {
    let blocks: Vec<Block> = text
        .lines()
        .enumerate()
        .map(|(i, l)| Block::text_only(&format!("b{i}"), l))
        .collect();
    blocks_to_text(&normalize_blocks(&blocks, Level::Full).blocks)
}

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike");
    let read = |tag: &str, page: &str| -> Option<String> {
        let v: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(root.join(format!("results/{tag}/{page}.json"))).ok()?,
        )
        .ok()?;
        (v["ok"] == true).then(|| v["text"].as_str().unwrap_or("").to_string())
    };
    let pages: Vec<String> = fs::read_dir(root.join("testset/gt"))
        .unwrap()
        .flatten()
        .map(|f| {
            f.file_name()
                .to_string_lossy()
                .trim_end_matches(".txt")
                .to_string()
        })
        .collect();
    let pairs = [
        (
            "claude-sonnet",
            "codex-luna-enhance",
            "Sonnet × Codex (enhanced)",
        ),
        (
            "claude-sonnet",
            "claude-sonnet-enhance",
            "Sonnet × Sonnet (other prep)",
        ),
        ("claude-sonnet", "claude-opus", "Sonnet × Opus"),
        (
            "claude-sonnet-enhance",
            "claude-opus",
            "Sonnet (enh.) × Opus",
        ),
    ];
    println!("| Pair | Errors in A | Flagged | Recall | Precision | Text flagged |\n|---|---|---|---|---|---|");
    for (a_tag, b_tag, label) in pairs {
        let mut t: BTreeMap<&str, usize> = BTreeMap::new();
        for page in &pages {
            let (Some(a), Some(b)) = (read(a_tag, page), read(b_tag, page)) else {
                continue;
            };
            let gt = fs::read_to_string(root.join(format!("testset/gt/{page}.txt"))).unwrap();
            let (a, b) = (seq(&normalized(&a)), seq(&normalized(&b)));
            let errors = differing(&a, &seq(&gt));
            let flagged = differing(&a, &b);
            *t.entry("len").or_default() += a.len();
            *t.entry("err").or_default() += errors.len();
            *t.entry("flag").or_default() += flagged.len();
            *t.entry("hit").or_default() += errors.intersection(&flagged).count();
        }
        let pct = |n: usize, d: usize| {
            if d == 0 {
                "–".to_string()
            } else {
                format!("{:.0}%", 100.0 * n as f64 / d as f64)
            }
        };
        println!(
            "| {label} | {} | {} | {} | {} | {} |",
            t["err"],
            t["flag"],
            pct(t["hit"], t["err"]),
            pct(t["hit"], t["flag"]),
            pct(t["flag"], t["len"])
        );
    }
}
