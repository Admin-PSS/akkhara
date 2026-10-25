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
