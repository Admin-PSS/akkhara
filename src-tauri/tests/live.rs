//! Live checks against the real CLIs (they spend the user's quota, so they
//! are ignored by default). Run: cargo test --test live -- --ignored --nocapture
//! Optional: AKKHARA_CODEX=<path to codex.exe> to pick a Codex binary.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use akkhara_lib::grapheme;
use akkhara_lib::normalize::{normalize_blocks, Level};
use akkhara_lib::prep::{self, PrepSettings};
use akkhara_lib::providers::{
    self, claude::Claude, codex::Codex, copilot::Copilot, OcrProvider, StageRequest,
};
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

/// Copilot: two pages, then a text-only call (the JSON repair path, no
/// image attached). Every call must leave no temp dir or Copilot home.
#[test]
#[ignore]
fn live_copilot() {
    let p = Copilot {
        override_path: None,
    };
    check(
        &p,
        "claude-sonnet-5.5",
        &[
            ("08-pali-mangala", "print"),
            ("15-screen-chat", "screenshot"),
        ],
    );
    let req = StageRequest {
        image: Path::new(""),
        mode: "print",
        model: Some("claude-sonnet-5.5"),
        effort: None,
        timeout: Duration::from_secs(300),
        schema: providers::SCHEMA,
    };
    let broken = r#"Here you go: {"page_language":["my"],"script_encoding_seen":"unicode","blocks":[{"id":"b1","kind":"paragraph","text":"ဓမ္မ","region":null,"uncertain":[],"illegible":false}],"notes":""} hope this helps"#;
    let out = providers::text_call(
        &p,
        &req,
        &providers::build_repair_prompt(broken),
        &AtomicBool::new(false),
    )
    .expect("text call");
    let (t, _) = akkhara_lib::transcript::parse(&out.text).expect("repaired JSON");
    assert_eq!(t.blocks[0].text, "ဓမ္မ");
    println!("repair ok, usage={}", out.usage);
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

/// Tiling on a tall page: six test pages stacked, whole vs strips.
#[test]
#[ignore]
fn live_claude_tiling() {
    use akkhara_lib::tiling;
    use image::GenericImageView;
    // A long chat screenshot: the same chat 8 times (repeated timestamps too).
    let ids = ["15-screen-chat"; 8];
    let imgs: Vec<_> = ids
        .iter()
        .map(|id| prep::load_oriented(&testset().join(format!("pages/{id}.png"))).unwrap())
        .collect();
    let w = imgs.iter().map(|i| i.width()).max().unwrap();
    let h: u32 = imgs.iter().map(|i| i.height()).sum();
    let mut tall = image::RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
    let mut y = 0;
    for i in &imgs {
        image::imageops::overlay(&mut tall, &i.to_rgba8(), 0, y as i64);
        y += i.height();
    }
    let gt: String = ids
        .iter()
        .map(|id| {
            std::fs::read_to_string(testset().join(format!("gt/{id}.txt")))
                .unwrap()
                .replace("\r\n", "\n")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let dir = tempfile::tempdir().unwrap();
    let full = dir.path().join("tall.png");
    let tall = image::DynamicImage::ImageRgba8(tall);
    // "Before": how the page was prepared without tiling (capped at 3000 px).
    let flat = dir.path().join("flat.png");
    prep::apply(
        tall.clone(),
        &PrepSettings {
            tiles: 0,
            ..PrepSettings::enhance()
        },
    )
    .save(&flat)
    .unwrap();
    prep::apply(
        tall,
        &PrepSettings {
            tiles: tiling::AUTO,
            ..PrepSettings::enhance()
        },
    )
    .save(&full)
    .unwrap();
    let (fw, fh) = image::open(&full).unwrap().dimensions();
    let n = tiling::tile_count(tiling::AUTO, fw, fh);
    println!("tall page {fw}x{fh}, auto tiles = {n}");
    let p = Claude {
        override_path: None,
    };
    let score = |t: akkhara_lib::transcript::Transcription| {
        100.0
            * grapheme::cer(
                &gt,
                &blocks_to_text(&normalize_blocks(&t.blocks, Level::Full).blocks),
            )
    };

    let (flw, flh) = image::open(&flat).unwrap().dimensions();
    let whole = providers::transcribe(&p, &sonnet(&flat), &AtomicBool::new(false))
        .unwrap()
        .transcription
        .unwrap();
    println!("whole page ({flw}x{flh}): CER {:.2}%", score(whole));

    let img = image::open(&full).unwrap();
    let mut parts = Vec::new();
    for (i, (y0, y1)) in tiling::strips(fh, n).into_iter().enumerate() {
        let path = dir.path().join(format!("s{i}.png"));
        img.crop_imm(0, y0, fw, y1 - y0).save(&path).unwrap();
        let t = providers::transcribe(&p, &sonnet(&path), &AtomicBool::new(false))
            .unwrap()
            .transcription
            .unwrap();
        parts.push(((y0 as f64 / fh as f64, y1 as f64 / fh as f64), t));
    }
    let merged = tiling::merge(parts);
    let got: Vec<String> = merged.blocks.iter().map(|b| b.text.clone()).collect();
    let want: Vec<&str> = gt.lines().collect();
    println!("lines: got {} want {}", got.len(), want.len());
    for (i, w) in want.iter().enumerate() {
        if got.get(i).map(|g| g.as_str()) != Some(*w) {
            println!(
                "  first mismatch at {i}: got {:?} want {:?} next got {:?}",
                got.get(i),
                w,
                got.get(i + 1)
            );
            break;
        }
    }
    println!("{n} strips: CER {:.2}%", score(merged));
}

fn sonnet(img: &Path) -> StageRequest<'_> {
    StageRequest {
        image: img,
        mode: "screenshot",
        model: Some("sonnet"),
        effort: None,
        timeout: Duration::from_secs(400),
        schema: providers::SCHEMA,
    }
}

fn gt_version(ids: &[&str]) -> (akkhara_lib::db::Db, Vec<i64>) {
    use akkhara_lib::db::{Current, Db, NewVersion, VersionMeta};
    use akkhara_lib::storage::StoredImage;
    use akkhara_lib::transcript::{Block, BlockKind};
    let db = Db::open_in_memory().unwrap();
    let project = db.create_project("live").unwrap();
    let mut pages = Vec::new();
    for (n, id) in ids.iter().enumerate() {
        let img = StoredImage {
            hash: format!("h{n}"),
            file: format!("h{n}.png"),
            width: 1,
            height: 1,
        };
        let page = db
            .add_page(project, &img, None, id, &PrepSettings::none())
            .unwrap();
        let gt = std::fs::read_to_string(testset().join(format!("gt/{id}.txt")))
            .unwrap()
            .replace("\r\n", "\n");
        let blocks: Vec<Block> = gt
            .trim_end()
            .lines()
            .enumerate()
            .map(|(i, l)| {
                let mut b = Block::text_only(&format!("b{}", i + 1), l);
                if i == 0 {
                    b.kind = BlockKind::Heading;
                }
                b
            })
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

fn text_req(schema: &'static str) -> StageRequest<'static> {
    StageRequest {
        image: Path::new(""),
        mode: "print",
        model: Some("sonnet"),
        effort: None,
        timeout: Duration::from_secs(400),
        schema,
    }
}

/// Stage E against the real CLI.
#[test]
#[ignore]
fn live_claude_translation() {
    use akkhara_lib::db::GlossaryEntry;
    use akkhara_lib::translate::{self, Options};
    let p = Claude {
        override_path: None,
    };
    let (db, pages) = gt_version(&["09-pali-itipiso", "02-clean-weather"]);
    let glossary = vec![GlossaryEntry {
        id: 1,
        project_id: 1,
        term: "ဘဂဝါ".into(),
        translation: "the Blessed One".into(),
        note: "epithet of the Buddha".into(),
    }];
    for (page, register) in [(pages[0], "literary"), (pages[1], "plain")] {
        let src = db.current_version(page).unwrap().unwrap();
        let opts = Options {
            direction: "my-en".into(),
            register: register.into(),
            pali: "keep_with_gloss".into(),
        };
        let r = translate::translate_page(
            &p,
            &text_req(translate::SCHEMA),
            &opts,
            &glossary,
            &src,
            None,
            &AtomicBool::new(false),
        )
        .unwrap();
        println!("--- my→en ({register}), missing {:?}", r.missing);
        for (s, t) in src.blocks.iter().zip(&r.blocks) {
            println!("  {}\n  → {}", s.text, t.text);
        }
        assert!(r.missing.is_empty());
        assert!(
            r.blocks.iter().all(|b| !b
                .text
                .chars()
                .any(|c| ('\u{1000}'..='\u{109F}').contains(&c))
                || b.text.contains('(')),
            "English output (Myanmar only inside glosses)"
        );
    }
    // en→my: English source, Burmese output must be clean Unicode.
    let mut src = db.current_version(pages[1]).unwrap().unwrap();
    src.blocks = vec![
        akkhara_lib::transcript::Block::text_only("b1", "Weather News"),
        akkhara_lib::transcript::Block::text_only("b2", "Light rain fell in Yangon this morning, and the weather was pleasant in the afternoon. Heavy rain is expected in coastal areas over the next three days."),
    ];
    src.id = 999;
    let opts = Options {
        direction: "en-my".into(),
        register: "formal".into(),
        pali: "keep_with_gloss".into(),
    };
    let r = translate::translate_page(
        &p,
        &text_req(translate::SCHEMA),
        &opts,
        &[],
        &src,
        None,
        &AtomicBool::new(false),
    )
    .unwrap();
    println!("--- en→my (formal)");
    for b in &r.blocks {
        println!("  {}", b.text);
        assert!(!akkhara_lib::zawgyi::is_zawgyi(&b.text));
        let mut log = Vec::new();
        let again = akkhara_lib::normalize::normalize_text(&b.text, Level::Full, "x", &mut log);
        assert_eq!(again, b.text, "normalizer has nothing left to fix: {log:?}");
    }
}

/// Stage F against the real CLI.
#[test]
#[ignore]
fn live_claude_analysis() {
    use akkhara_lib::analyze::{self, Request};
    let p = Claude {
        override_path: None,
    };
    let (db, pages) = gt_version(&["09-pali-itipiso", "02-clean-weather", "04-clean-farming"]);
    let doc = analyze::document(&db, &pages).unwrap();
    for (task, q) in [
        ("summarize", ""),
        (
            "ask",
            "What does the weather report expect for coastal areas, and when?",
        ),
        ("pali", ""),
    ] {
        let r = Request {
            task,
            question: q,
            focus: &[],
            lang: "en",
        };
        let prompt = analyze::build_prompt(&r, &[], &[], &doc).unwrap();
        let out = providers::text_call(
            &p,
            &text_req(analyze::SCHEMA),
            &prompt,
            &AtomicBool::new(false),
        )
        .unwrap();
        let a = analyze::parse(&out.text, &doc).unwrap();
        println!(
            "--- {task}: {}\n  citations {:?} dropped {:?}",
            a.answer,
            a.citations.iter().map(|c| &c.reference).collect::<Vec<_>>(),
            a.dropped_refs
        );
        for t in a.terms.iter().take(8) {
            println!(
                "  term {} = {} ({}) {:?}",
                t.term, t.translation, t.note, t.refs
            );
        }
        assert!(!a.citations.is_empty(), "{task}: answers must cite");
        assert!(a.dropped_refs.is_empty(), "{task}: no invented refs");
        if task == "ask" {
            assert!(
                a.citations.iter().any(|c| c.reference == "p2:b3"),
                "the coastal forecast is p2:b3"
            );
        }
        if task == "pali" {
            assert!(a.terms.len() >= 5);
        }
    }
}
