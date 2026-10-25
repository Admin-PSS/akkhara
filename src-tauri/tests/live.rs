//! Live checks against the real CLIs (they spend the user's quota, so they
//! are ignored by default). Run: cargo test --test live -- --ignored --nocapture
//! Optional: AKKHARA_CODEX=<path to codex.exe> to pick a Codex binary.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use akkhara_lib::grapheme;
use akkhara_lib::normalize::{normalize_blocks, Level};
use akkhara_lib::prep::{self, PrepSettings};
use akkhara_lib::providers::{self, claude::Claude, codex::Codex, OcrProvider, StageRequest};
use akkhara_lib::transcript::blocks_to_text;

fn testset() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike/testset")
}

fn prepared(id: &str, dir: &Path) -> PathBuf {
    let img = prep::apply(
        prep::load_oriented(&testset().join(format!("pages/{id}.png"))).unwrap(),
        &PrepSettings::enhance(),
    );
    let out = dir.join(format!("{id}.png"));
    img.save(&out).unwrap();
    out
}

fn check(p: &dyn OcrProvider, model: &str, pages: &[(&str, &str)]) {
    let status = p.check();
    println!("{:?}", status);
    assert!(status.found, "provider not found");
    let dir = tempfile::tempdir().unwrap();
    for (id, mode) in pages {
        let image = prepared(id, dir.path());
        let req = StageRequest {
            image: &image,
            mode,
            model: Some(model),
            effort: None,
            timeout: Duration::from_secs(300),
            schema: providers::SCHEMA,
        };
        let t = std::time::Instant::now();
        let r = providers::transcribe(p, &req, &AtomicBool::new(false)).expect("run");
        let tr = r.transcription.expect("valid JSON");
        let text = blocks_to_text(&normalize_blocks(&tr.blocks, Level::Full).blocks);
        let gt = std::fs::read_to_string(testset().join(format!("gt/{id}.txt"))).unwrap();
        println!(
            "{id} {model}: {:.1}s CER {:.2}% blocks={} usage={}",
            t.elapsed().as_secs_f32(),
            100.0 * grapheme::cer(&gt, &text),
            tr.blocks.len(),
            r.usage
        );
    }
    // No temp dirs left behind by our runs.
    let leftovers = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("akkhara-run-"))
        .count();
    assert_eq!(leftovers, 0, "temp dirs left behind");
}

#[test]
#[ignore]
fn live_claude() {
    check(
        &Claude {
            override_path: None,
        },
        "sonnet",
        &[
            ("09-pali-itipiso", "print"),
            ("15-screen-chat", "screenshot"),
        ],
    );
}

#[test]
#[ignore]
fn live_codex() {
    check(
        &Codex {
            override_path: std::env::var("AKKHARA_CODEX").ok(),
        },
        "gpt-6-luna",
        &[("11-mixed-unicode", "print")],
    );
}

#[test]
#[ignore]
fn live_codex_global_install_reports_clear_status() {
    let s = Codex {
        override_path: None,
    }
    .check();
    println!("{s:?}");
}

/// Stage D against the real CLI: plant OCR errors in correct text and check
/// that the proposals fix them (and nothing else) when applied.
#[test]
#[ignore]
fn live_claude_correction() {
    use akkhara_lib::correction;
    use akkhara_lib::transcript::Block;
    let p = Claude {
        override_path: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut out = Vec::new();
    for (id, plant) in [
        ("02-clean-weather", [("ရာသီဥတု", "ရာသီဉတု")].as_slice()),
        ("03-clean-school", [("မြှင့်တင်", "မြင့်တင်")].as_slice()),
        ("04-clean-farming", [("ကျွဲ၊", "ကွဲ၊")].as_slice()),
    ] {
        let gt = std::fs::read_to_string(testset().join(format!("gt/{id}.txt")))
            .unwrap()
            .replace("\r\n", "\n");
        let blocks: Vec<Block> = gt
            .trim_end()
            .lines()
            .enumerate()
            .map(|(i, l)| Block::text_only(&format!("b{}", i + 1), l))
            .collect();
        let damaged: Vec<Block> = blocks
            .iter()
            .map(|b| {
                let mut b = b.clone();
                for (good, bad) in plant {
                    b.text = b.text.replacen(good, bad, 1);
                }
                b
            })
            .collect();
        let image = prepared(id, dir.path());
        let req = StageRequest {
            image: &image,
            mode: "print",
            model: Some("sonnet"),
            effort: None,
            timeout: Duration::from_secs(300),
            schema: providers::CORRECT_SCHEMA,
        };
        let prompt =
            providers::build_correct_prompt("mlc", "en", &correction::blocks_for_prompt(&damaged))
                .unwrap();
        let r = providers::correct(&p, &req, &prompt, &AtomicBool::new(false)).expect("run");
        let (props, notes) = correction::parse(&r.text, &damaged).expect("valid proposals");
        // Apply all proposals and compare with the ground truth.
        let mut fixed = damaged.clone();
        for b in &mut fixed {
            let mut ps: Vec<_> = props.iter().filter(|x| x.block_id == b.id).collect();
            ps.sort_by_key(|x| std::cmp::Reverse(x.start));
            for x in ps {
                let (b0, b1) = (
                    grapheme::byte_offset(&b.text, x.start),
                    grapheme::byte_offset(&b.text, x.end),
                );
                b.text.replace_range(b0..b1, &x.after);
            }
        }
        let after = blocks_to_text(&fixed);
        println!("{id}: {} proposals, dropped {:?}", props.len(), notes);
        for x in &props {
            println!("   {} → {}  ({}: {})", x.before, x.after, x.kind, x.reason);
        }
        println!(
            "   CER damaged {:.2}% → after accepting all {:.2}%",
            100.0 * grapheme::cer(&gt, &blocks_to_text(&damaged)),
            100.0 * grapheme::cer(&gt, &after)
        );
        out.push(grapheme::cer(&gt, &after));
    }
    assert!(out.iter().all(|c| *c < 0.01));
}
