//! Deskew spike: how well `deskew::detect` finds the tilt of real pages.
//! Uses the pages rendered by `layout_spike render` (spike/layout/pages/).
//! Usage (from src-tauri/):
//!   cargo run --release --example deskew_spike
//!   cargo run --release --example deskew_spike -- clean b1-p068-1 ...
//!     before/after sheets of `clean::page` (after straightening) in
//!     spike/deskew/clean/
//! Each spread is cut at the spine into its two pages. For every page:
//! the tilt found on the page as scanned, then the page tilted by a known
//! amount and found again (error = found - expected), both unrounded
//! (`deskew::measure`); the app leaves turns under 0.3° alone. Writes
//! spike/deskew/results.json and before/after sheets for tilted pages to
//! spike/deskew/review/.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use akkhara_lib::{deskew, layout};
use image::{imageops, DynamicImage, GenericImageView, RgbImage};
use serde_json::json;

const TILTS: [f32; 6] = [-3.0, -1.2, -0.4, 0.5, 1.5, 4.0];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike")
}

fn sheet(a: &DynamicImage, b: &DynamicImage, path: &Path) {
    let a = a.resize(500, 700, imageops::FilterType::Triangle).to_rgb8();
    let b = b.resize(500, 700, imageops::FilterType::Triangle).to_rgb8();
    let mut out = RgbImage::from_pixel(
        a.width() + b.width() + 10,
        a.height().max(b.height()),
        image::Rgb([200, 0, 0]),
    );
    imageops::replace(&mut out, &a, 0, 0);
    imageops::replace(&mut out, &b, (a.width() + 10) as i64, 0);
    out.save(path).unwrap();
}

/// A page of a book: `b1-p068-1` is the right half of b1's 68th scan.
fn load_page(name: &str) -> DynamicImage {
    let mut it = name.split('-');
    let (book, file, part) = (it.next().unwrap(), it.next().unwrap(), it.next().unwrap());
    let img = image::open(root().join(format!("layout/pages/{book}/{file}.jpg"))).unwrap();
    let g = layout::guess(&img);
    if g.kind != layout::Kind::Spread {
        return if part == "0" {
            img
        } else {
            DynamicImage::new_rgb8(1, 1)
        };
    }
    let parts = layout::cut(&img, g.cut, layout::Action::Split);
    parts[part.parse::<usize>().unwrap()].1.clone()
}

fn clean(names: &[String]) {
    let dir = root().join("deskew/clean");
    fs::create_dir_all(&dir).unwrap();
    for name in names {
        let page = load_page(name);
        let turn = deskew::detect(&page).unwrap_or(0.0);
        let straight = deskew::rotate(page.clone(), turn);
        let t0 = Instant::now();
        let out = akkhara_lib::clean::page(straight);
        let ms = t0.elapsed().as_millis();
        let kind = if out.as_luma8().is_some() {
            "cleaned"
        } else {
            "colour: kept"
        };
        println!("{name}: turn {turn}, {kind}, {ms} ms");
        let (w, h) = page.dimensions();
        let mut sheet = RgbImage::from_pixel(w * 2 + 10, h, image::Rgb([200, 0, 0]));
        imageops::replace(&mut sheet, &page.to_rgb8(), 0, 0);
        imageops::replace(&mut sheet, &out.to_rgb8(), (w + 10) as i64, 0);
        sheet.save(dir.join(format!("{name}.jpg"))).unwrap();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("colour") {
        // Which pages count as colour (kept as scanned by the clean export).
        for book in ["b1", "b2"] {
            let n = fs::read_dir(root().join("layout/pages").join(book))
                .unwrap()
                .count();
            for i in 1..=n {
                for part in 0..2 {
                    let name = format!("{book}-p{i:03}-{part}");
                    let page = load_page(&name);
                    if akkhara_lib::clean::has_colour(&page.to_rgb8()) {
                        println!("{name}");
                    }
                }
            }
        }
        return;
    }
    if args.first().map(String::as_str) == Some("clean") {
        return clean(&args[1..]);
    }
    let review = root().join("deskew/review");
    fs::create_dir_all(&review).unwrap();
    let mut rows = Vec::new();
    let (mut errs, mut misses, mut found_none) = (Vec::new(), 0, 0);
    let mut ms = Vec::new();
    for book in ["b1", "b2"] {
        let mut files: Vec<PathBuf> = fs::read_dir(root().join("layout/pages").join(book))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for (fi, f) in files.iter().enumerate() {
            let img = image::open(f).unwrap();
            let g = layout::guess(&img);
            let parts: Vec<DynamicImage> = if g.kind == layout::Kind::Spread {
                layout::cut(&img, g.cut, layout::Action::Split)
                    .into_iter()
                    .map(|p| p.1)
                    .collect()
            } else {
                vec![img]
            };
            for (pi, page) in parts.iter().enumerate() {
                let name = format!("{book}-{}-{pi}", f.file_stem().unwrap().to_string_lossy());
                let t0 = Instant::now();
                let base = deskew::measure(page);
                ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                if base.is_none() {
                    found_none += 1;
                }
                let tilt = TILTS[(fi * 2 + pi) % TILTS.len()];
                let tilted = deskew::rotate(page.clone(), tilt);
                let found = deskew::measure(&tilted);
                let expected = base.map(|b| b - tilt);
                let err = match (found, expected) {
                    (Some(f), Some(e)) => {
                        errs.push((f - e).abs());
                        Some(f - e)
                    }
                    _ => {
                        if base.is_some() {
                            misses += 1;
                        }
                        None
                    }
                };
                if base.is_some_and(|b| b.abs() >= 0.3) {
                    let fixed = deskew::rotate(page.clone(), base.unwrap());
                    sheet(page, &fixed, &review.join(format!("{name}.jpg")));
                }
                let (w, h) = page.dimensions();
                rows.push(json!({"page": name, "w": w, "h": h, "base": base, "tilt": tilt, "found": found, "err": err}));
            }
        }
    }
    errs.sort_by(|a, b| a.total_cmp(b));
    let pct = |p: f64| errs[((errs.len() as f64 - 1.0) * p) as usize];
    let tilted: Vec<f32> = rows
        .iter()
        .filter_map(|r| r["base"].as_f64())
        .map(|b| b as f32)
        .collect();
    let summary = json!({
        "pages": rows.len(),
        "no_lines_found": found_none,
        "tilted_copy_missed": misses,
        "err_median": pct(0.5), "err_p90": pct(0.9), "err_p99": pct(0.99), "err_max": pct(1.0),
        "err_over_0_2": errs.iter().filter(|e| **e > 0.2).count(),
        "scanned_tilt_ge_0_3": tilted.iter().filter(|b| b.abs() >= 0.3).count(),
        "scanned_tilt_ge_1": tilted.iter().filter(|b| b.abs() >= 1.0).count(),
        "scanned_tilt_max": tilted.iter().fold(0f32, |m, b| m.max(b.abs())),
        "detect_ms_mean": ms.iter().sum::<f64>() / ms.len() as f64,
    });
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
    fs::write(
        root().join("deskew/results.json"),
        serde_json::to_string_pretty(&json!({"summary": summary, "pages": rows})).unwrap(),
    )
    .unwrap();
}
