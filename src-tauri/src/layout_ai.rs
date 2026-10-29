//! AI page layout check (dev/spike-layout.md). Two calls per batch of pages:
//! 1. `layout/v1` on small thumbnails: kind (spread, single, cover…) and the
//!    rotation axis, which the models get right almost always;
//! 2. `layout/pair-v1` on a full-resolution text crop shown both ways round
//!    ("which panel is upright, A or B?"): which way up. Asked directly,
//!    models lean to "upright" and miss most upside-down pages.
//!
//! Only page images go to the provider; the answers are proposals the user
//! reviews before anything changes.

use image::{imageops, DynamicImage, GenericImageView, Rgb, RgbImage};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::providers::{self, OcrProvider, RunDir, RunError, StageRequest};

/// Pages per provider call (the spike used 8).
pub const BATCH: usize = 8;
const THUMB_SIDE: u32 = 768;
/// Longest side of one panel of the direction check.
const CROP_SIDE: u32 = 700;
const TIMEOUT: Duration = Duration::from_secs(600);

const KINDS: [&str; 5] = ["spread", "single", "wrap_cover", "blank", "other"];

/// What the AI proposed for one page image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiLayout {
    /// spread | single | wrap_cover | blank | other
    pub kind: String,
    /// Degrees clockwise that make the page upright: 0, 90, 180 or 270.
    pub rotate: u16,
    /// Both answers were marked confident.
    pub confident: bool,
    pub note: String,
    pub provider: String,
    pub model: Option<String>,
    /// Prompt versions used, e.g. "layout/v1+layout/pair-v1".
    pub prompts: String,
}

#[derive(Debug, Clone, Deserialize)]
struct LayoutAnswer {
    image: usize,
    kind: String,
    rotation: u16,
    confident: bool,
    #[serde(default)]
    note: String,
}

#[derive(Debug, Clone, Deserialize)]
struct PairAnswer {
    image: usize,
    upright: String,
    confident: bool,
}

/// Strip one ```json fence (Copilot adds one).
fn unfence(text: &str) -> &str {
    let t = text.trim();
    t.strip_prefix("```json")
        .or_else(|| t.strip_prefix("```"))
        .and_then(|r| r.strip_suffix("```"))
        .map_or(t, str::trim)
}

/// Accept only the expected shape: answers for images 1..=n, unknown values
/// dropped. At least one valid answer, or it is an error.
fn parse_answers<T: for<'de> Deserialize<'de>>(
    text: &str,
    n: usize,
    index: impl Fn(&T) -> usize,
    valid: impl Fn(&T) -> bool,
) -> Result<Vec<Option<T>>, String> {
    #[derive(Deserialize)]
    struct Pages {
        pages: Vec<serde_json::Value>,
    }
    let pages: Pages = serde_json::from_str(unfence(text)).map_err(|e| e.to_string())?;
    let mut out: Vec<Option<T>> = (0..n).map(|_| None).collect();
    for v in pages.pages {
        if let Ok(a) = serde_json::from_value::<T>(v) {
            let i = index(&a);
            if (1..=n).contains(&i) && valid(&a) && out[i - 1].is_none() {
                out[i - 1] = Some(a);
            }
        }
    }
    if out.iter().all(Option::is_none) {
        return Err("no valid answer".into());
    }
    Ok(out)
}

fn parse_layout(text: &str, n: usize) -> Result<Vec<Option<LayoutAnswer>>, String> {
    parse_answers(
        text,
        n,
        |a: &LayoutAnswer| a.image,
        |a| KINDS.contains(&a.kind.as_str()) && [0, 90, 180, 270].contains(&a.rotation),
    )
}

fn parse_pair(text: &str, n: usize) -> Result<Vec<Option<PairAnswer>>, String> {
    parse_answers(
        text,
        n,
        |a: &PairAnswer| a.image,
        |a| a.upright == "A" || a.upright == "B",
    )
}

pub use crate::layout::rotate;

fn jpeg(img: &DynamicImage) -> Result<Vec<u8>, String> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode_image(&DynamicImage::ImageRgb8(img.to_rgb8()))
        .map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// The middle of the text: one page of a spread, middle 80% of its width and
/// middle half of its height, at most `CROP_SIDE` on its longest side.
pub fn text_crop(upright: &DynamicImage) -> DynamicImage {
    let (w, h) = upright.dimensions();
    let (x0, pw) = if w as f64 > 1.1 * h as f64 {
        (w / 2, w - w / 2)
    } else {
        (0, w)
    };
    let c = upright.crop_imm(x0 + pw / 10, h / 4, (pw * 8 / 10).max(1), (h / 2).max(1));
    if c.width().max(c.height()) > CROP_SIDE {
        c.resize(CROP_SIDE, CROP_SIDE, imageops::FilterType::Triangle)
    } else {
        c
    }
}

/// 5x7 bitmaps for the panel labels.
const GLYPH_A: [u8; 7] = [
    0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
];
const GLYPH_B: [u8; 7] = [
    0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
];

fn draw_glyph(img: &mut RgbImage, glyph: &[u8; 7], x: u32, y: u32, scale: u32) {
    for (r, bits) in glyph.iter().enumerate() {
        for c in 0..5u32 {
            if bits >> (4 - c) & 1 == 1 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (px, py) = (x + c * scale + dx, y + r as u32 * scale + dy);
                        if px < img.width() && py < img.height() {
                            img.put_pixel(px, py, Rgb([210, 20, 20]));
                        }
                    }
                }
            }
        }
    }
}

/// Panel A on the left, B on the right, labelled, with a red line between.
pub fn pair_image(a: &DynamicImage, b: &DynamicImage) -> DynamicImage {
    let (w, h) = a.dimensions();
    let (gap, top) = (30u32, 40u32);
    let mut out = RgbImage::from_pixel(2 * w + gap, h + top, Rgb([255, 255, 255]));
    imageops::overlay(&mut out, &a.to_rgb8(), 0, top as i64);
    imageops::overlay(&mut out, &b.to_rgb8(), (w + gap) as i64, top as i64);
    draw_glyph(&mut out, &GLYPH_A, w / 2, 6, 4);
    draw_glyph(&mut out, &GLYPH_B, w + gap + w / 2, 6, 4);
    for y in top..h + top {
        for dx in 0..3 {
            out.put_pixel(w + gap / 2 - 1 + dx, y, Rgb([210, 20, 20]));
        }
    }
    DynamicImage::ImageRgb8(out)
}

pub struct CheckRequest<'a> {
    pub provider: &'a dyn OcrProvider,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
}

fn stage_req<'a>(image: &'a Path, req: &CheckRequest<'a>, schema: &'a str) -> StageRequest<'a> {
    StageRequest {
        image,
        mode: "print",
        model: req.model,
        effort: req.effort,
        timeout: TIMEOUT,
        schema,
    }
}

fn write_images(
    dir: &Path,
    prefix: &str,
    imgs: &[DynamicImage],
) -> Result<Vec<std::path::PathBuf>, String> {
    imgs.iter()
        .enumerate()
        .map(|(i, img)| {
            let p = dir.join(format!("{prefix}{:02}.jpg", i + 1));
            std::fs::write(&p, jpeg(img)?).map_err(|e| e.to_string())?;
            Ok(p)
        })
        .collect()
}

/// Check one batch of upright-as-stored page images (at most `BATCH`).
/// `index0` is the batch's position in the whole run; it decides which side
/// of each direction pair shows the axis answer, so the model cannot score
/// by always picking one side.
pub fn check_batch(
    req: &CheckRequest,
    pages: &[DynamicImage],
    index0: usize,
    cancel: &AtomicBool,
) -> Result<Vec<Result<AiLayout, String>>, RunError> {
    let n = pages.len();
    let failed = |e: String| RunError::Failed(e);
    // 1. Kind and axis from thumbnails, in a fresh folder holding only them.
    let layout = {
        let dir = RunDir::new().map_err(|e| failed(e.to_string()))?;
        let thumbs: Vec<DynamicImage> = pages
            .iter()
            .map(|p| p.thumbnail(THUMB_SIDE, THUMB_SIDE))
            .collect();
        let files = write_images(dir.path(), "img", &thumbs).map_err(failed)?;
        let refs: Vec<&Path> = files.iter().map(|p| p.as_path()).collect();
        let r = stage_req(refs[0], req, providers::LAYOUT_SCHEMA);
        providers::structured_call(
            req.provider,
            dir.path(),
            &providers::build_layout_prompt(n),
            &refs,
            &r,
            cancel,
            |t| parse_layout(t, n),
        )?
        .0
    };
    if cancel.load(Ordering::SeqCst) {
        return Err(RunError::Cancelled);
    }
    // 2. Which way up: each page turned by the axis answer, shown both ways.
    let axis: Vec<u16> = layout
        .iter()
        .map(|a| a.as_ref().map_or(0, |a| a.rotation))
        .collect();
    let a_is_axis: Vec<bool> = (0..n).map(|i| (index0 + i).is_multiple_of(2)).collect();
    let pairs: Vec<DynamicImage> = pages
        .iter()
        .zip(&axis)
        .zip(&a_is_axis)
        .map(|((img, &r), &a_axis)| {
            let crop = text_crop(&rotate(img, r));
            let flipped = crop.rotate180();
            if a_axis {
                pair_image(&crop, &flipped)
            } else {
                pair_image(&flipped, &crop)
            }
        })
        .collect();
    let pair = {
        let dir = RunDir::new().map_err(|e| failed(e.to_string()))?;
        let files = write_images(dir.path(), "pair", &pairs).map_err(failed)?;
        let refs: Vec<&Path> = files.iter().map(|p| p.as_path()).collect();
        let r = stage_req(refs[0], req, providers::PAIR_SCHEMA);
        providers::structured_call(
            req.provider,
            dir.path(),
            &providers::build_pair_prompt(n),
            &refs,
            &r,
            cancel,
            |t| parse_pair(t, n),
        )?
        .0
    };
    let provider = req.provider.id().as_str().to_string();
    Ok((0..n)
        .map(|i| {
            let la = layout[i].as_ref().ok_or("no layout answer for this page")?;
            let pa = pair[i]
                .as_ref()
                .ok_or("no direction answer for this page")?;
            let axis_up = (pa.upright == "A") == a_is_axis[i];
            Ok(AiLayout {
                kind: la.kind.clone(),
                rotate: if axis_up {
                    la.rotation
                } else {
                    (la.rotation + 180) % 360
                },
                confident: la.confident && pa.confident,
                note: la.note.chars().take(120).collect(),
                provider: provider.clone(),
                model: req.model.map(str::to_string),
                prompts: format!(
                    "{}+{}",
                    providers::LAYOUT_PROMPT_VERSION,
                    providers::PAIR_PROMPT_VERSION
                ),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{CallOutput, ModelInfo, ProviderId, ProviderStatus};
    use std::sync::Mutex;

    #[test]
    fn answers_are_validated_per_image() {
        let t = r#"```json
{"pages":[{"image":1,"kind":"spread","rotation":0,"spine_x":0.5,"confident":true,"note":""},
 {"image":2,"kind":"evil","rotation":0,"confident":true},
 {"image":3,"kind":"single","rotation":45,"confident":true},
 {"image":9,"kind":"single","rotation":0,"confident":true},
 {"image":1,"kind":"single","rotation":90,"confident":true}]}
```"#;
        let a = parse_layout(t, 3).unwrap();
        assert_eq!(a[0].as_ref().unwrap().kind, "spread");
        assert!(a[1].is_none() && a[2].is_none());
        assert!(parse_layout("I think image 1 is a spread.", 3).is_err());
        assert!(parse_pair(
            r#"{"pages":[{"image":1,"upright":"C","confident":true}]}"#,
            1
        )
        .is_err());
    }

    #[test]
    fn pair_image_has_both_panels_and_labels() {
        let a = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 60, Rgb([0, 0, 255])));
        let b = DynamicImage::ImageRgb8(RgbImage::from_pixel(100, 60, Rgb([0, 255, 0])));
        let p = pair_image(&a, &b).to_rgb8();
        assert_eq!(p.dimensions(), (230, 100));
        assert_eq!(p.get_pixel(10, 70), &Rgb([0, 0, 255]));
        assert_eq!(p.get_pixel(140, 70), &Rgb([0, 255, 0]));
        assert_eq!(p.get_pixel(115, 70), &Rgb([210, 20, 20]));
        // Label A drawn in the top strip above the first panel.
        assert!((0..40).any(|y| (40..80).any(|x| p.get_pixel(x, y) == &Rgb([210, 20, 20]))));
    }

    #[test]
    fn text_crop_takes_one_page_of_a_spread() {
        let mut img = RgbImage::from_pixel(2000, 1000, Rgb([255, 255, 255]));
        for y in 0..1000 {
            for x in 1000..2000 {
                img.put_pixel(x, y, Rgb([0, 0, 0]));
            }
        }
        let c = text_crop(&DynamicImage::ImageRgb8(img)).to_rgb8();
        assert!(c.width().max(c.height()) <= CROP_SIDE);
        assert!(
            c.pixels().all(|p| p == &Rgb([0, 0, 0])),
            "crop is from the right page only"
        );
    }

    /// Answers like the spike's models: the axis from the layout call, and
    /// for the pair call it looks at the pixels to say which panel is upright.
    struct Fake {
        layout_rotation: u16,
        calls: Mutex<Vec<(usize, bool)>>,
        first_answer_prose: bool,
    }

    impl OcrProvider for Fake {
        fn id(&self) -> ProviderId {
            ProviderId::Claude
        }
        fn check(&self) -> ProviderStatus {
            unimplemented!()
        }
        fn list_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        fn call(
            &self,
            dir: &Path,
            prompt: &str,
            images: &[&Path],
            _req: &StageRequest,
            _cancel: &AtomicBool,
        ) -> Result<CallOutput, RunError> {
            let mut calls = self.calls.lock().unwrap();
            assert!(images.iter().all(|i| i.parent() == Some(dir) && i.exists()));
            assert!(images.len() <= BATCH);
            calls.push((images.len(), prompt.contains("panel A")));
            let text = if images.is_empty() {
                // repair call
                r#"{"pages":[{"image":1,"kind":"single","rotation":90,"confident":true,"note":""}]}"#.to_string()
            } else if prompt.contains("panel A") {
                // The upright panel is the one whose top half is darker
                // (the test page has a dark top band).
                let pages: Vec<String> = images
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let img = image::open(p).unwrap().to_luma8();
                        let (w, h) = img.dimensions();
                        let mean = |x0: u32, y0: u32| {
                            let mut s = 0u64;
                            for y in y0..y0 + (h - 40) / 2 {
                                for x in x0..x0 + 50 {
                                    s += img.get_pixel(x, y)[0] as u64;
                                }
                            }
                            s
                        };
                        let a_top_dark = mean(10, 40) < mean(10, 40 + (h - 40) / 2);
                        let _ = w;
                        format!(
                            r#"{{"image":{},"upright":"{}","confident":true}}"#,
                            i + 1,
                            if a_top_dark { "A" } else { "B" }
                        )
                    })
                    .collect();
                format!(r#"{{"pages":[{}]}}"#, pages.join(","))
            } else if self.first_answer_prose && calls.len() == 1 {
                "Image 1 looks like a sideways single page.".to_string()
            } else {
                let pages: Vec<String> = (1..=images.len())
                    .map(|i| format!(r#"{{"image":{i},"kind":"single","rotation":{},"confident":true,"note":""}}"#, self.layout_rotation))
                    .collect();
                format!(r#"{{"pages":[{}]}}"#, pages.join(","))
            };
            Ok(CallOutput {
                text,
                usage: serde_json::Value::Null,
            })
        }
    }

    /// A portrait page with a dark band at the top (its "upright" marker),
    /// turned by `deg` clockwise as if scanned that way.
    fn page_turned(deg: u16) -> DynamicImage {
        let mut img = RgbImage::from_pixel(600, 900, Rgb([240, 240, 240]));
        for y in 0..450 {
            for x in 0..600 {
                if (x / 6 + y / 6) % 2 == 0 {
                    img.put_pixel(x, y, Rgb([40, 40, 40]));
                }
            }
        }
        rotate(&DynamicImage::ImageRgb8(img), deg)
    }

    #[test]
    fn direction_pair_corrects_a_wrong_way_axis_answer() {
        // Scanned turned 90 clockwise: needs 270 to be upright. The layout
        // call says 90 (right axis, wrong way, like the spike's misses); the
        // pair call must turn that into 270, whichever side A is.
        for index0 in [0, 1] {
            let fake = Fake {
                layout_rotation: 90,
                calls: Mutex::default(),
                first_answer_prose: false,
            };
            let req = CheckRequest {
                provider: &fake,
                model: Some("sonnet"),
                effort: None,
            };
            let out = check_batch(
                &req,
                &[page_turned(90), page_turned(90)],
                index0,
                &AtomicBool::new(false),
            )
            .unwrap();
            for r in out {
                let r = r.unwrap();
                assert_eq!(r.rotate, 270, "index0 {index0}");
                assert_eq!(r.prompts, "layout/v1+layout/pair-v1");
            }
            assert_eq!(*fake.calls.lock().unwrap(), vec![(2, false), (2, true)]);
        }
        // A right answer stays right.
        let fake = Fake {
            layout_rotation: 270,
            calls: Mutex::default(),
            first_answer_prose: false,
        };
        let req = CheckRequest {
            provider: &fake,
            model: None,
            effort: None,
        };
        let out = check_batch(&req, &[page_turned(90)], 0, &AtomicBool::new(false)).unwrap();
        assert_eq!(out[0].as_ref().unwrap().rotate, 270);
    }

    #[test]
    fn prose_answer_is_repaired_once() {
        let fake = Fake {
            layout_rotation: 0,
            calls: Mutex::default(),
            first_answer_prose: true,
        };
        let req = CheckRequest {
            provider: &fake,
            model: None,
            effort: None,
        };
        let out = check_batch(&req, &[page_turned(90)], 0, &AtomicBool::new(false)).unwrap();
        assert_eq!(out[0].as_ref().unwrap().kind, "single");
        // layout, repair (text only), pair
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![(1, false), (0, false), (1, true)]
        );
    }
}
