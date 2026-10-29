//! Layout spike: find the spine of two-page spread scans.
//! Usage (from src-tauri/):
//!   cargo run --release --example layout_spike -- render   PDFs -> spike/layout/pages/
//!   cargo run --release --example layout_spike -- spine    pages -> spike/layout/results/spine.json
//!                                                          and review sheets in spike/layout/review/
//!   cargo run --release --example layout_spike -- score    spine.json vs spike/layout/labels.json
//!   cargo run --release --example layout_spike -- thumbs   AI test images -> spike/layout/ai-input/
//!   cargo run --release --example layout_spike -- check-lib  app's layout::find_spine vs spine.json
use std::fs;
use std::path::{Path, PathBuf};

use image::{imageops, DynamicImage, GrayImage, Luma, Rgb, RgbImage};
use serde_json::{json, Value};

const DPI: u32 = 150;
/// Width the detector works at; spine positions are reported as fractions.
const WORK_W: u32 = 1200;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike/layout")
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    match cmd.as_str() {
        "render" => render(),
        "spine" => spine_all(),
        "score" => score(),
        "thumbs" => thumbs(),
        "check-lib" => check_lib(),
        _ => eprintln!("usage: layout_spike render|spine|score|thumbs"),
    }
}

/// Books in a fixed order: b1, b2, ... by file name.
fn books() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(root().join("samples"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    v.sort();
    v
}

fn render() {
    let pdfium =
        akkhara_lib::pdf::load(&[Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium")])
            .unwrap();
    for (bi, pdf) in books().iter().enumerate() {
        let dir = root().join(format!("pages/b{}", bi + 1));
        fs::create_dir_all(&dir).unwrap();
        let n = akkhara_lib::pdf::render_pages(pdfium, pdf, DPI, |i, _, img| {
            img.to_rgb8()
                .save(dir.join(format!("p{:03}.jpg", i + 1)))
                .unwrap();
            Ok(())
        })
        .unwrap();
        println!(
            "b{} {} pages <- {}",
            bi + 1,
            n,
            pdf.file_name().unwrap().to_string_lossy()
        );
    }
}

fn pages() -> Vec<(String, PathBuf)> {
    let mut v = Vec::new();
    let mut dirs: Vec<_> = fs::read_dir(root().join("pages"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for d in dirs {
        let book = d.file_name().unwrap().to_string_lossy().to_string();
        let mut files: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for f in files {
            let stem = f.file_stem().unwrap().to_string_lossy().to_string();
            v.push((format!("{book}/{stem}"), f));
        }
    }
    v
}

#[derive(Debug, Clone)]
struct Spine {
    /// Cut position, fraction of the width.
    cut: f64,
    /// Text-free band around the cut, fractions of the width.
    band: (f64, f64),
    /// Text found on both sides of the band (a real spread).
    two_sided: bool,
    /// Text density in the band divided by the density beside it.
    ratio: f64,
}

fn box_mean(v: &[f64], r: usize) -> Vec<f64> {
    let n = v.len();
    let mut pre = vec![0.0; n + 1];
    for i in 0..n {
        pre[i + 1] = pre[i] + v[i];
    }
    (0..n)
        .map(|i| {
            let a = i.saturating_sub(r);
            let b = (i + r + 1).min(n);
            (pre[b] - pre[a]) / (b - a) as f64
        })
        .collect()
}

fn median_filter(v: &[f64], r: usize) -> Vec<f64> {
    let n = v.len();
    (0..n)
        .map(|i| {
            let mut w: Vec<f64> = v[i.saturating_sub(r)..(i + r + 1).min(n)].to_vec();
            w.sort_by(|a, b| a.partial_cmp(b).unwrap());
            w[w.len() / 2]
        })
        .collect()
}

/// Text mask: pixels that differ strongly from their local mean. Smooth
/// shadows (the dark gutter band) and paper tone drop out; print stays.
fn text_mask(g: &GrayImage) -> GrayImage {
    let blur = imageops::blur(g, 6.0);
    let mut m = GrayImage::new(g.width(), g.height());
    for (x, y, p) in g.enumerate_pixels() {
        let d = blur.get_pixel(x, y)[0] as i32 - p[0] as i32;
        if d > 28 {
            m.put_pixel(x, y, Luma([255]));
        }
    }
    m
}

fn detect(img: &DynamicImage) -> Spine {
    let g = img
        .resize(WORK_W, WORK_W * 4, imageops::FilterType::Triangle)
        .to_luma8();
    let (w, h) = g.dimensions();
    let mask = text_mask(&g);
    // Skip the top and bottom margins (watermarks, scanner edges).
    let (y0, y1) = ((h as f64 * 0.08) as u32, (h as f64 * 0.95) as u32);
    let mut ink = vec![0.0; w as usize];
    let mut lum = vec![0.0; w as usize];
    for x in 0..w {
        let mut c = 0u32;
        let mut s = 0u64;
        for y in y0..y1 {
            if mask.get_pixel(x, y)[0] > 0 {
                c += 1;
            }
            s += g.get_pixel(x, y)[0] as u64;
        }
        ink[x as usize] = c as f64 / (y1 - y0) as f64;
        lum[x as usize] = s as f64 / (y1 - y0) as f64;
    }
    // A thin crease or sewing line is a narrow spike in `ink`; the median
    // removes it. The wide mean then bridges sewing holes and stains, which
    // would otherwise split the gutter into small gaps.
    let inks = box_mean(&median_filter(&ink, 6), (w as usize) / 40);
    let lo = (w as f64 * 0.35) as usize;
    let hi = (w as f64 * 0.65) as usize;
    let min_i = (lo..hi)
        .min_by(|&a, &b| inks[a].partial_cmp(&inks[b]).unwrap())
        .unwrap();
    // Typical text density: median of the side regions.
    let mut side: Vec<f64> = inks[(w as usize / 10)..lo]
        .iter()
        .chain(&inks[hi..(w as usize * 9 / 10)])
        .copied()
        .collect();
    side.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let typical = side[side.len() * 3 / 4].max(1e-6);
    let thr = inks[min_i] + 0.25 * (typical - inks[min_i]);
    let mut a = min_i;
    while a > 0 && inks[a - 1] <= thr {
        a -= 1;
    }
    let mut b = min_i;
    while b + 1 < w as usize && inks[b + 1] <= thr {
        b += 1;
    }
    // Cut at the fold: the column whose *median* brightness is lowest near
    // the centre. A crease, sewing line or gutter shadow runs the full page
    // height and darkens the median; text, holes and stains cover only part
    // of a column and do not. A mild pull towards 50% breaks ties.
    let mut med = vec![0.0; w as usize];
    for x in 0..w {
        let mut hist = [0u32; 256];
        for y in y0..y1 {
            hist[g.get_pixel(x, y)[0] as usize] += 1;
        }
        let half = (y1 - y0) / 2;
        let mut acc = 0;
        for (v, c) in hist.iter().enumerate() {
            acc += c;
            if acc > half {
                med[x as usize] = v as f64;
                break;
            }
        }
    }
    let meds = box_mean(&med, 2);
    let mut paper: Vec<f64> = med.clone();
    paper.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let paper = paper[paper.len() * 3 / 4].max(1.0);
    let cost = |x: usize| meds[x] / paper + 0.5 * ((x as f64 / w as f64 - 0.5) / 0.15).powi(2);
    let cut = (lo..hi)
        .min_by(|&p, &q| cost(p).partial_cmp(&cost(q)).unwrap())
        .unwrap();
    let left: f64 = inks[(w as usize / 10)..a.max(w as usize / 10 + 1)]
        .iter()
        .copied()
        .fold(0.0, f64::max);
    let right: f64 = inks[b.min(w as usize * 9 / 10 - 1)..(w as usize * 9 / 10)]
        .iter()
        .copied()
        .fold(0.0, f64::max);
    let two_sided = left > 0.03 && right > 0.03;
    Spine {
        cut: cut as f64 / w as f64,
        band: (a as f64 / w as f64, b as f64 / w as f64),
        two_sided,
        ratio: inks[min_i] / typical,
    }
}

fn spine_all() {
    let ps = pages();
    let out = root().join("results");
    let review = root().join("review");
    fs::create_dir_all(&out).unwrap();
    fs::create_dir_all(&review).unwrap();
    let mut res = serde_json::Map::new();
    // Review sheet: the middle 40% of each page with the cut (red), band
    // edges (green), the plain centre (blue) and ticks every 5%.
    let (cw, ch, cols, rows) = (200u32, 300u32, 12u32, 3u32);
    let per = (cols * rows) as usize;
    let mut sheet_no = 0;
    for chunk in ps.chunks(per) {
        let mut sheet = RgbImage::from_pixel(cols * cw, rows * (ch + 18), Rgb([255, 255, 255]));
        for (k, (id, path)) in chunk.iter().enumerate() {
            let img = image::open(path).unwrap();
            let s = detect(&img);
            res.insert(
                id.clone(),
                json!({ "cut": round4(s.cut), "band": [round4(s.band.0), round4(s.band.1)], "two_sided": s.two_sided, "ratio": round4(s.ratio) }),
            );
            let rgb = img.to_rgb8();
            let (w, h) = rgb.dimensions();
            let x0 = (w as f64 * 0.30) as u32;
            let cwid = (w as f64 * 0.40) as u32;
            let mut crop = imageops::crop_imm(&rgb, x0, 0, cwid, h).to_image();
            let fx = |f: f64| ((f * w as f64) as i64 - x0 as i64).clamp(0, cwid as i64 - 1) as u32;
            for t in 0..=8 {
                let x = fx(0.30 + 0.05 * t as f64);
                for y in 0..(h / 30) {
                    crop.put_pixel(x, y, Rgb([0, 0, 0]));
                }
            }
            vline(&mut crop, fx(0.5), Rgb([40, 90, 255]), 2, true);
            vline(&mut crop, fx(s.band.0), Rgb([0, 170, 0]), 2, false);
            vline(&mut crop, fx(s.band.1), Rgb([0, 170, 0]), 2, false);
            vline(&mut crop, fx(s.cut), Rgb([230, 0, 0]), 3, false);
            let t = imageops::resize(&crop, cw - 6, ch, imageops::FilterType::Triangle);
            let (cx, cy) = (
                (k as u32 % cols) * cw + 3,
                (k as u32 / cols) * (ch + 18) + 16,
            );
            imageops::overlay(&mut sheet, &t, cx as i64, cy as i64);
            draw_label(&mut sheet, cx, cy - 14, id);
        }
        sheet_no += 1;
        sheet
            .save(review.join(format!("spine-{sheet_no:02}.jpg")))
            .unwrap();
    }
    fs::write(
        out.join("spine.json"),
        serde_json::to_string_pretty(&Value::Object(res)).unwrap(),
    )
    .unwrap();
    println!("{} pages, {} review sheets", ps.len(), sheet_no);
}

fn round4(f: f64) -> f64 {
    (f * 10000.0).round() / 10000.0
}

fn vline(img: &mut RgbImage, x: u32, c: Rgb<u8>, width: u32, dashed: bool) {
    let (w, h) = img.dimensions();
    for dx in 0..width {
        let xx = (x + dx).min(w - 1);
        for y in 0..h {
            if !dashed || (y / 12) % 2 == 0 {
                img.put_pixel(xx, y, c);
            }
        }
    }
}

/// Tiny 3x5 digit font for page ids like "b1/p012" (letters drawn as blocks).
fn draw_label(img: &mut RgbImage, x: u32, y: u32, text: &str) {
    const D: [u16; 10] = [
        0x7B6F, 0x2C97, 0x73E7, 0x73CF, 0x5BC9, 0x79CF, 0x79EF, 0x7249, 0x7BEF, 0x7BCF,
    ];
    let mut cx = x;
    for ch in text.chars() {
        let bits = match ch {
            '0'..='9' => D[ch as usize - '0' as usize],
            '/' => 0x1294,
            'b' => 0x49EF,
            'p' => 0x7BE4,
            _ => 0,
        };
        for r in 0..5u32 {
            for c in 0..3u32 {
                if bits >> (14 - (r * 3 + c)) & 1 == 1 {
                    for oy in 0..2 {
                        for ox in 0..2 {
                            let (px, py) = (cx + c * 2 + ox, y + r * 2 + oy);
                            if px < img.width() && py < img.height() {
                                img.put_pixel(px, py, Rgb([0, 0, 200]));
                            }
                        }
                    }
                }
            }
        }
        cx += 8;
    }
}

/// How many text rows a vertical cut at `cut` would slice through: rows
/// (in the main text area) with print on *both* sides of the cut, 3–14 px
/// away, as a share of the rows that have any print. A fold line or the
/// edge of a gutter shadow is one-sided or sits on the cut, so it does not
/// count; a line of text running across the cut does.
fn rows_cut(mask: &GrayImage, cut: f64) -> f64 {
    let (w, h) = mask.dimensions();
    let (y0, y1) = ((h as f64 * 0.08) as u32, (h as f64 * 0.95) as u32);
    let x = (cut * w as f64) as i64;
    let on = |xx: i64, y: u32| xx >= 0 && xx < w as i64 && mask.get_pixel(xx as u32, y)[0] > 0;
    let (mut hit, mut text) = (0u32, 0u32);
    for y in y0..y1 {
        if (0..w as i64).any(|xx| on(xx, y)) {
            text += 1;
        }
        let rows = y.saturating_sub(2)..(y + 3).min(h);
        let left = rows.clone().any(|yy| (x - 14..=x - 3).any(|xx| on(xx, yy)));
        let right = rows.clone().any(|yy| (x + 3..=x + 14).any(|xx| on(xx, yy)));
        if left && right {
            hit += 1;
        }
    }
    hit as f64 / text.max(1) as f64
}

/// Score the detector and a plain centre cut on the labelled spreads.
fn score() {
    let lab: Value =
        serde_json::from_str(&fs::read_to_string(root().join("labels.json")).unwrap()).unwrap();
    let paths: std::collections::HashMap<String, PathBuf> = pages().into_iter().collect();
    let mut n = 0;
    let (mut det_clean, mut ctr_clean, mut det_bad, mut ctr_bad) = (0, 0, 0, 0);
    let mut offsets = Vec::new();
    let mut worst = Vec::new();
    for (id, l) in lab["pages"].as_object().unwrap() {
        if l["kind"] != "spread" {
            continue;
        }
        let img = image::open(&paths[id]).unwrap();
        let g = img
            .resize(WORK_W, WORK_W * 4, imageops::FilterType::Triangle)
            .to_luma8();
        let mask = text_mask(&g);
        let s = detect(&img);
        let spine = l["detector_cut"].as_f64().unwrap();
        let d = rows_cut(&mask, s.cut);
        let c = rows_cut(&mask, 0.5);
        n += 1;
        offsets.push((spine - 0.5).abs());
        // <1% of text rows touched = clean; >5% = visibly cuts text.
        det_clean += (d < 0.01) as usize;
        ctr_clean += (c < 0.01) as usize;
        det_bad += (d > 0.05) as usize;
        ctr_bad += (c > 0.05) as usize;
        worst.push((c, d, id.clone(), spine));
    }
    offsets.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let q = |p: f64| offsets[((offsets.len() - 1) as f64 * p) as usize] * 100.0;
    println!("spreads: {n}");
    println!(
        "detector cut offset from centre, % of width: median {:.1}, 90th {:.1}, max {:.1}",
        q(0.5),
        q(0.9),
        q(1.0)
    );
    println!("detector cut: clean (<1% text rows) {det_clean} ({:.1}%), cuts text (>5%) {det_bad} ({:.1}%)", pct(det_clean, n), pct(det_bad, n));
    println!("centre cut:   clean (<1% text rows) {ctr_clean} ({:.1}%), cuts text (>5%) {ctr_bad} ({:.1}%)", pct(ctr_clean, n), pct(ctr_bad, n));
    worst.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("worst centre cuts (centre / detector share of text rows cut):");
    for (c, d, id, sp) in worst.iter().take(8) {
        println!(
            "  {id}: centre {:.0}%  detector {:.0}%  spine at {:.1}%",
            c * 100.0,
            d * 100.0,
            sp * 100.0
        );
    }
    worst.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    println!("worst detector cuts:");
    for (c, d, id, sp) in worst.iter().take(5) {
        println!(
            "  {id}: detector {:.0}%  centre {:.0}%  spine at {:.1}%",
            d * 100.0,
            c * 100.0,
            sp * 100.0
        );
    }
}

fn pct(a: usize, b: usize) -> f64 {
    100.0 * a as f64 / b.max(1) as f64
}

/// AI test images: every page as a 768px thumbnail, plus rotated copies of
/// every 7th page (90/180/270 in turn) and of split halves.
fn thumbs() {
    let out = root().join("ai-input");
    fs::create_dir_all(&out).unwrap();
    let det: Value =
        serde_json::from_str(&fs::read_to_string(root().join("results/spine.json")).unwrap())
            .unwrap();
    let mut manifest = Vec::new();
    for (i, (id, path)) in pages().iter().enumerate() {
        let img = image::open(path).unwrap();
        let t = img.thumbnail(768, 768);
        let name = id.replace('/', "-");
        t.to_rgb8().save(out.join(format!("{name}.jpg"))).unwrap();
        manifest
            .push(json!({ "file": format!("{name}.jpg"), "page": id, "rotated": 0, "half": null }));
        if i % 7 == 3 {
            let rot = [90, 180, 270][(i / 7) % 3];
            // The image is turned counter-clockwise by `rot`, so it needs
            // `rot` degrees clockwise to be upright again.
            let r = match rot {
                90 => t.rotate270(),
                180 => t.rotate180(),
                _ => t.rotate90(),
            };
            r.to_rgb8()
                .save(out.join(format!("{name}-r{rot}.jpg")))
                .unwrap();
            manifest.push(json!({ "file": format!("{name}-r{rot}.jpg"), "page": id, "rotated": rot, "half": null }));
        }
        if i % 7 == 5 {
            // One half of the spread, rotated, to test single-page rotation.
            let cut = det[id]["cut"].as_f64().unwrap_or(0.5);
            let (w, h) = (img.width(), img.height());
            let left = (i / 7) % 2 == 0;
            let cx = (w as f64 * cut) as u32;
            let half = if left {
                img.crop_imm(0, 0, cx, h)
            } else {
                img.crop_imm(cx, 0, w - cx, h)
            };
            let rot = [90, 180, 270][(i / 7) % 3];
            let ht = half.thumbnail(768, 768);
            let r = match rot {
                90 => ht.rotate270(),
                180 => ht.rotate180(),
                _ => ht.rotate90(),
            };
            let side = if left { "L" } else { "R" };
            r.to_rgb8()
                .save(out.join(format!("{name}-{side}-r{rot}.jpg")))
                .unwrap();
            manifest.push(json!({ "file": format!("{name}-{side}-r{rot}.jpg"), "page": id, "rotated": rot, "half": side }));
        }
    }
    fs::write(
        out.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    println!("{} AI test images", manifest.len());
}

/// The app's `layout::find_spine` must give the cuts measured in the spike.
fn check_lib() {
    let det: Value =
        serde_json::from_str(&fs::read_to_string(root().join("results/spine.json")).unwrap())
            .unwrap();
    let mut worst: f64 = 0.0;
    let mut n = 0;
    for (id, path) in pages() {
        let img = image::open(&path).unwrap();
        let lib = akkhara_lib::layout::find_spine(&img);
        let spike = det[&id]["cut"].as_f64().unwrap();
        worst = worst.max((lib - spike).abs());
        n += 1;
    }
    println!(
        "{n} pages: largest difference between app and spike cut {:.4} of the width",
        worst
    );
}
