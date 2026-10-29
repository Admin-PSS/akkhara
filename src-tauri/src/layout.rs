//! Page layout: find the spine of a two-page spread scan and cut it into
//! single pages. Local only; the spike (dev/spike-layout.md) measured the
//! rule on two real Burmese books.

use image::{imageops, DynamicImage, GenericImageView};
use serde::{Deserialize, Serialize};

/// Width the spine finder works at.
const WORK_W: u32 = 1200;
/// Wider than this (width / height) is proposed as a spread.
const SPREAD_ASPECT: f64 = 1.1;
/// The spine is searched in this band of the width.
const SEARCH: (f64, f64) = (0.35, 0.65);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Spread,
    Single,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Guess {
    pub kind: Kind,
    /// Proposed cut, as a fraction of the width.
    pub cut: f64,
}

/// What to do with one scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Left page, then right page (Burmese books read left to right).
    Split,
    /// An unfolded cover: keep only the front cover, right of the cut.
    FrontCover,
}

/// Which part of the original scan a page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Left,
    Right,
    Front,
}

impl Part {
    pub fn as_str(self) -> &'static str {
        match self {
            Part::Left => "left",
            Part::Right => "right",
            Part::Front => "front",
        }
    }
}

/// Turn an image `deg` degrees clockwise (0, 90, 180 or 270).
pub fn rotate(img: &DynamicImage, deg: u16) -> DynamicImage {
    match deg % 360 {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img.clone(),
    }
}

pub fn guess(img: &DynamicImage) -> Guess {
    let (w, h) = img.dimensions();
    let kind = if w as f64 / h.max(1) as f64 > SPREAD_ASPECT {
        Kind::Spread
    } else {
        Kind::Single
    };
    Guess {
        kind,
        cut: find_spine(img),
    }
}

/// The spine is the column whose *median* brightness is lowest near the
/// centre. A fold, sewing line or gutter shadow runs the full height of the
/// page and darkens the median; text, sewing holes and stains cover only part
/// of a column and do not. A mild pull towards 50% breaks ties.
pub fn find_spine(img: &DynamicImage) -> f64 {
    let g = img
        .resize(WORK_W, WORK_W * 4, imageops::FilterType::Triangle)
        .to_luma8();
    let (w, h) = g.dimensions();
    if w < 20 || h < 20 {
        return 0.5;
    }
    // Skip the top and bottom margins (watermarks, scanner edges).
    let (y0, y1) = ((h as f64 * 0.08) as u32, (h as f64 * 0.95) as u32);
    let half = (y1 - y0) / 2;
    let med: Vec<f64> = (0..w)
        .map(|x| {
            let mut hist = [0u32; 256];
            for y in y0..y1 {
                hist[g.get_pixel(x, y)[0] as usize] += 1;
            }
            let mut acc = 0;
            hist.iter()
                .position(|c| {
                    acc += c;
                    acc > half
                })
                .unwrap_or(255) as f64
        })
        .collect();
    let smooth = box_mean(&med, 2);
    let mut sorted = med.clone();
    sorted.sort_by(f64::total_cmp);
    let paper = sorted[sorted.len() * 3 / 4].max(1.0);
    let cost = |x: usize| smooth[x] / paper + 0.5 * ((x as f64 / w as f64 - 0.5) / 0.15).powi(2);
    let lo = (w as f64 * SEARCH.0) as usize;
    let hi = (w as f64 * SEARCH.1) as usize;
    let best = (lo..hi)
        .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
        .unwrap_or(w as usize / 2);
    (best as f64 + 0.5) / w as f64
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

/// Cut a scan at `cut` (fraction of the width, kept within 5–95%).
pub fn cut(img: &DynamicImage, cut: f64, action: Action) -> Vec<(Part, DynamicImage)> {
    let (w, h) = img.dimensions();
    let x =
        ((cut.clamp(0.05, 0.95) * w as f64).round() as u32).clamp(1, w.saturating_sub(1).max(1));
    let left = || img.crop_imm(0, 0, x, h);
    let right = || img.crop_imm(x, 0, w - x, h);
    match action {
        Action::Split => vec![(Part::Left, left()), (Part::Right, right())],
        Action::FrontCover => vec![(Part::Front, right())],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma};

    /// A light page with fake text lines on both halves and a dark fold
    /// line at `fold`; `holes` adds dark blobs near the fold, like stitching.
    fn spread(w: u32, h: u32, fold: f64, holes: bool) -> DynamicImage {
        let mut g = GrayImage::from_pixel(w, h, Luma([225]));
        let fx = (fold * w as f64) as u32;
        for y in (h / 10..h * 9 / 10).step_by(24) {
            for x in (w / 12..w * 11 / 12).filter(|x| x.abs_diff(fx) > w / 25) {
                for dy in 0..9 {
                    if (x / 7 + y) % 3 != 0 {
                        g.put_pixel(x, y + dy, Luma([60]));
                    }
                }
            }
        }
        for y in 0..h {
            for dx in 0..3 {
                g.put_pixel(fx - 1 + dx, y, Luma([120]));
            }
        }
        if holes {
            for cy in [h / 5, h / 2, h * 4 / 5] {
                for (cx, r) in [(fx - w / 30, 9i64), (fx + w / 30, 9)] {
                    for y in cy as i64 - r..cy as i64 + r {
                        for x in cx as i64 - r..cx as i64 + r {
                            g.put_pixel(x as u32, y as u32, Luma([70]));
                        }
                    }
                }
            }
        }
        DynamicImage::ImageLuma8(g)
    }

    #[test]
    fn finds_an_off_centre_fold() {
        for fold in [0.47, 0.5, 0.536] {
            let s = find_spine(&spread(1500, 1000, fold, false));
            assert!((s - fold).abs() < 0.004, "fold {fold}: got {s}");
        }
    }

    #[test]
    fn stitching_holes_do_not_move_the_cut() {
        let s = find_spine(&spread(1500, 1000, 0.52, true));
        assert!((s - 0.52).abs() < 0.004, "got {s}");
    }

    #[test]
    fn wide_gutter_shadow_cut_in_its_middle() {
        let mut g = GrayImage::from_pixel(1400, 1000, Luma([230]));
        for x in 700..760 {
            // darkest at 730, fading both ways
            let d = (x as i32 - 730).unsigned_abs() as u8;
            for y in 0..1000 {
                g.put_pixel(x, y, Luma([30 + d * 5]));
            }
        }
        let s = find_spine(&DynamicImage::ImageLuma8(g));
        assert!((s - 730.5 / 1400.0).abs() < 0.004, "got {s}");
    }

    #[test]
    fn plain_page_falls_back_near_centre() {
        let g = GrayImage::from_pixel(800, 1100, Luma([240]));
        let r = guess(&DynamicImage::ImageLuma8(g));
        assert_eq!(r.kind, Kind::Single);
        assert!((r.cut - 0.5).abs() < 0.01);
    }

    #[test]
    fn wide_scan_is_a_spread() {
        assert_eq!(guess(&spread(1500, 1000, 0.5, false)).kind, Kind::Spread);
    }

    #[test]
    fn split_and_front_cover_crop_at_the_cut() {
        let img = spread(1000, 600, 0.5, false);
        let parts = cut(&img, 0.4, Action::Split);
        assert_eq!(parts.len(), 2);
        assert_eq!(
            (parts[0].0, parts[0].1.dimensions()),
            (Part::Left, (400, 600))
        );
        assert_eq!(
            (parts[1].0, parts[1].1.dimensions()),
            (Part::Right, (600, 600))
        );
        let front = cut(&img, 0.55, Action::FrontCover);
        assert_eq!(front.len(), 1);
        assert_eq!(
            (front[0].0, front[0].1.dimensions()),
            (Part::Front, (450, 600))
        );
        // Out-of-range cuts are clamped, never empty.
        assert_eq!(cut(&img, 1.5, Action::Split)[1].1.width(), 50);
    }
}
