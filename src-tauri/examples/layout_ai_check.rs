//! Runs the app's AI layout check (`layout_ai::check_batch`) on the layout
//! spike's test images with a real CLI, and scores it against the labels.
//! Usage (from src-tauri/, after `layout_spike -- render` and `-- thumbs`):
//!   cargo run --release --example layout_ai_check -- claude sonnet
//!   cargo run --release --example layout_ai_check -- copilot claude-sonnet-5.5
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use akkhara_lib::layout_ai::{check_batch, rotate, CheckRequest, BATCH};
use akkhara_lib::providers::{claude::Claude, codex::Codex, copilot::Copilot, OcrProvider};
use serde_json::Value;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (who, model) = (
        args.get(1).map_or("claude", String::as_str),
        args.get(2).cloned(),
    );
    let p: Box<dyn OcrProvider> = match who {
        "codex" => Box::new(Codex {
            override_path: None,
        }),
        "copilot" => Box::new(Copilot {
            override_path: None,
        }),
        _ => Box::new(Claude {
            override_path: None,
        }),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike/layout");
    let manifest: Vec<Value> =
        serde_json::from_str(&fs::read_to_string(root.join("ai-input/manifest.json")).unwrap())
            .unwrap();
    let labels: Value =
        serde_json::from_str(&fs::read_to_string(root.join("labels.json")).unwrap()).unwrap();
    // Every turned test image, and as many upright pages (every 3rd).
    let mut items: Vec<(String, u16, String)> = Vec::new();
    for (i, m) in manifest.iter().enumerate() {
        let rot = m["rotated"].as_u64().unwrap() as u16;
        if rot != 0 || (i % 3 == 0 && m["half"].is_null()) {
            items.push((
                m["page"].as_str().unwrap().into(),
                rot,
                m["half"].as_str().unwrap_or("").into(),
            ));
        }
    }
    items.truncate(156);
    let load = |(page, rot, half): &(String, u16, String)| {
        let img = image::open(root.join(format!("pages/{page}.jpg"))).unwrap();
        let img = match half.as_str() {
            "" => img,
            side => {
                let cut = labels["pages"][page]["detector_cut"]
                    .as_f64()
                    .unwrap_or(0.5);
                let x = (img.width() as f64 * cut) as u32;
                if side == "L" {
                    img.crop_imm(0, 0, x, img.height())
                } else {
                    img.crop_imm(x, 0, img.width() - x, img.height())
                }
            }
        };
        // Turned counter-clockwise by `rot`, so it needs `rot` clockwise.
        rotate(&img, (360 - rot) % 360)
    };
    let req = CheckRequest {
        provider: &*p,
        model: model.as_deref(),
        effort: None,
    };
    let cancel = AtomicBool::new(false);
    let (mut ok_turned, mut n_turned, mut ok_up, mut n_up, mut failed, mut kind_ok, mut kind_n) =
        (0, 0, 0, 0, 0, 0, 0);
    let mut misses = Vec::new();
    for (bi, chunk) in items.chunks(BATCH).enumerate() {
        let imgs: Vec<_> = chunk.iter().map(load).collect();
        match check_batch(&req, &imgs, bi * BATCH, &cancel) {
            Ok(out) => {
                for (it, r) in chunk.iter().zip(out) {
                    let Ok(r) = r else {
                        failed += 1;
                        continue;
                    };
                    let truth_kind = if it.2.is_empty() {
                        labels["pages"][&it.0]["kind"].as_str().unwrap()
                    } else {
                        "single"
                    };
                    kind_n += 1;
                    kind_ok += usize::from(r.kind == truth_kind);
                    if it.1 == 0 {
                        n_up += 1;
                        ok_up += usize::from(r.rotate == 0);
                    } else {
                        n_turned += 1;
                        ok_turned += usize::from(r.rotate == it.1);
                    }
                    if r.rotate != it.1 {
                        misses.push(format!(
                            "{} {} turned {} -> {} (confident {})",
                            it.0, it.2, it.1, r.rotate, r.confident
                        ));
                    }
                }
            }
            Err(e) => {
                failed += chunk.len();
                eprintln!("batch {bi}: {e}");
            }
        }
        eprintln!("batch {}/{}", bi + 1, items.len().div_ceil(BATCH));
    }
    println!("{who} {model:?}: turned images right {ok_turned}/{n_turned}, upright kept {ok_up}/{n_up}, kind right {kind_ok}/{kind_n}, no answer {failed}");
    for m in misses {
        println!("  miss: {m}");
    }
}
