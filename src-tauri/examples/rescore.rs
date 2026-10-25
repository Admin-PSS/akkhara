//! Re-scores Phase 0 results with the app's Unicode 17 grapheme rules.
//! Usage: cargo run --example rescore  (from src-tauri/)
use std::collections::BTreeMap;
use std::fs;

use akkhara_lib::grapheme;
use akkhara_lib::normalize::{normalize_blocks, Level};
use akkhara_lib::transcript::{blocks_to_text, Block};

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike");
    let mut totals: BTreeMap<String, (f64, f64, usize)> = BTreeMap::new();
    for dir in fs::read_dir(root.join("results")).unwrap().flatten() {
        if !dir.path().is_dir() {
            continue;
        }
        let tag = dir.file_name().to_string_lossy().to_string();
        for f in fs::read_dir(dir.path()).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !name.ends_with(".json") || name == "config.json" {
                continue;
            }
            let r: serde_json::Value =
                serde_json::from_str(&fs::read_to_string(f.path()).unwrap()).unwrap();
            let page = r["page"].as_str().unwrap();
            let gt = fs::read_to_string(root.join(format!("testset/gt/{page}.txt"))).unwrap();
            let hyp = if r["ok"].as_bool() == Some(true) {
                r["text"].as_str().unwrap_or("")
            } else {
                ""
            };
            let gt = gt.replace("\r\n", "\n");
            let gt = gt.trim_end_matches('\n');
            let n: String = gt.chars().filter(|c| !c.is_whitespace()).collect();
            let len = grapheme::count(&n);
            let e = totals.entry(tag.clone()).or_default();
            let blocks: Vec<Block> = hyp
                .lines()
                .enumerate()
                .map(|(i, l)| Block::text_only(&format!("b{i}"), l))
                .collect();
            let normalized = blocks_to_text(&normalize_blocks(&blocks, Level::Full).blocks);
            e.0 += grapheme::cer(gt, hyp) * len as f64;
            e.1 += grapheme::cer(gt, &normalized) * len as f64;
            e.2 += len;
        }
    }
    println!("| Config | CER raw | CER after normalize |\n|---|---|---|");
    for (tag, (raw, norm, len)) in totals {
        let pct = |x: f64| 100.0 * x / len as f64;
        println!("| `{tag}` | {:.2}% | {:.2}% |", pct(raw), pct(norm));
    }
}
