//! Straighten slightly tilted scans (local, no AI). The tilt is found from
//! the lines of text: projected along the right angle, ink piles up into
//! sharp rows with clean gaps between them.

use image::imageops::FilterType;
#[cfg(test)]
use image::Luma;
use image::{DynamicImage, GenericImageView, GrayImage, Rgb, RgbImage};

/// Largest tilt looked for, in degrees. Scans are rarely off by more; a
/// sideways page is a rotation, not a tilt.
pub const MAX_ANGLE: f32 = 8.0;
/// Below this the page is left alone: the detector is good to about 0.1°,
/// and every turn softens the image a little.
pub const MIN_ANGLE: f32 = 0.3;
/// Longest side the detector works at.
const WORK_SIDE: u32 = 1000;
/// Best projection score over the median score: below this the page has no
/// clear lines of text (a photo, a blank page) and is left alone.
const MIN_PEAK: f64 = 1.4;

/// Otsu threshold of a histogram.
fn otsu(hist: &[u64; 256]) -> u8 {
    let total: u64 = hist.iter().sum();
    let sum: f64 = hist
        .iter()
        .enumerate()
        .map(|(i, n)| i as f64 * *n as f64)
        .sum();
    let (mut w0, mut sum0, mut best, mut t) = (0f64, 0f64, -1f64, 128u8);
    for (i, n) in hist.iter().enumerate() {
        w0 += *n as f64;
        if w0 == 0.0 {
            continue;
        }
        let w1 = total as f64 - w0;
        if w1 == 0.0 {
            break;
        }
        sum0 += i as f64 * *n as f64;
        let (m0, m1) = (sum0 / w0, (sum - sum0) / w1);
        let between = w0 * w1 * (m0 - m1) * (m0 - m1);
        if between > best {
            best = between;
            t = i as u8;
        }
    }
    t
}

/// Ink pixels of the middle of the page (scan edges and the spine shadow
/// left out), at the detector's working size.
fn ink(img: &DynamicImage) -> Vec<(f32, f32)> {
    let (w, h) = img.dimensions();
    let scale = WORK_SIDE as f32 / w.max(h) as f32;
    let g: GrayImage = if scale < 1.0 {
        img.resize(
            ((w as f32 * scale) as u32).max(1),
            ((h as f32 * scale) as u32).max(1),
            FilterType::Triangle,
        )
        .to_luma8()
    } else {
        img.to_luma8()
    };
    let (w, h) = g.dimensions();
    let (x0, x1, y0, y1) = (w / 20, w - w / 20, h / 20, h - h / 20);
    let mut hist = [0u64; 256];
    for y in y0..y1 {
        for x in x0..x1 {
            hist[g.get_pixel(x, y).0[0] as usize] += 1;
        }
    }
    let t = otsu(&hist);
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    // Only inside an ellipse: the edges of a box would line up at 0°, so
    // specks on a blank page would vote for "straight" whatever the tilt.
    let (rx, ry) = (w as f32 * 0.45, h as f32 * 0.45);
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            if (dx / rx).powi(2) + (dy / ry).powi(2) <= 1.0 && g.get_pixel(x, y).0[0] < t {
                out.push((dx, dy));
            }
        }
    }
    out
}

/// How sharply the ink falls into rows when the page is tilted by `tilt`
/// degrees (clockwise): the sum of squared steps between adjacent rows.
fn score(ink: &[(f32, f32)], tilt: f32, rows: &mut Vec<u32>) -> f64 {
    let tan = tilt.to_radians().tan();
    let off = WORK_SIDE as f32;
    rows.clear();
    rows.resize(2 * WORK_SIDE as usize + 2, 0);
    for &(x, y) in ink {
        let r = (y - x * tan + off) as usize;
        if r < rows.len() {
            rows[r] += 1;
        }
    }
    rows.windows(2)
        .map(|p| {
            let d = p[1] as f64 - p[0] as f64;
            d * d
        })
        .sum()
}

/// The clockwise turn, in degrees, that straightens the page, unrounded;
/// `None` when no lines of text were found.
pub fn measure(img: &DynamicImage) -> Option<f32> {
    let ink = ink(img);
    let (w, h) = img.dimensions();
    let area = (w.max(h) as f32 / WORK_SIDE as f32).max(1.0);
    let pixels = (w as f32 * h as f32) / (area * area);
    // Too little ink to see lines, or so much it is a picture or a dark border.
    if ink.len() < 300 || ink.len() as f32 > pixels * 0.45 {
        return None;
    }
    let mut rows = Vec::new();
    let step = 0.25f32;
    let n = (MAX_ANGLE / step) as i32;
    let coarse: Vec<(f32, f64)> = (-n..=n)
        .map(|i| {
            let a = i as f32 * step;
            (a, score(&ink, a, &mut rows))
        })
        .collect();
    let mut sorted: Vec<f64> = coarse.iter().map(|c| c.1).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let median = sorted[sorted.len() / 2];
    let (mut best, mut best_score) = coarse
        .iter()
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0.0, 0.0));
    if median <= 0.0 || best_score / median < MIN_PEAK {
        return None;
    }
    let centre = best;
    for i in -10..=10 {
        let a = centre + i as f32 * step / 10.0;
        let s = score(&ink, a, &mut rows);
        if s > best_score {
            (best, best_score) = (a, s);
        }
    }
    if best.abs() >= MAX_ANGLE - step / 2.0 {
        // The best is at the edge of the range: not a small tilt.
        return None;
    }
    Some(-best)
}

/// The clockwise turn, in degrees, that straightens the page: `Some(0.0)`
/// when it is already straight (under `MIN_ANGLE`), `None` when no lines of
/// text were found.
pub fn detect(img: &DynamicImage) -> Option<f32> {
    measure(img).map(|turn| {
        if turn.abs() < MIN_ANGLE {
            0.0
        } else {
            (turn * 100.0).round() / 100.0
        }
    })
}

/// The paper's colour: the bright end of each channel.
fn paper(img: &RgbImage) -> Rgb<u8> {
    let mut hist = [[0u32; 256]; 3];
    for p in img.pixels().step_by(7) {
        for c in 0..3 {
            hist[c][p.0[c] as usize] += 1;
        }
    }
    let pick = |h: &[u32; 256]| {
        let total: u32 = h.iter().sum();
        let mut acc = 0;
        for v in (0..256).rev() {
            acc += h[v];
            if acc * 10 > total {
                return v as u8;
            }
        }
        255
    };
    Rgb([pick(&hist[0]), pick(&hist[1]), pick(&hist[2])])
}

/// Turn the page `deg` degrees clockwise about its centre, keeping its size;
/// the corners that come in are filled with the paper's colour.
pub fn rotate(img: DynamicImage, deg: f32) -> DynamicImage {
    if deg.abs() < 0.01 {
        return img;
    }
    let (sin, cos) = deg.to_radians().sin_cos();
    match img {
        DynamicImage::ImageLuma8(g) => {
            let fill = paper(&DynamicImage::ImageLuma8(g.clone()).to_rgb8()).0[0];
            let (w, h) = g.dimensions();
            let src = g.as_raw();
            let mut out = GrayImage::new(w, h);
            turn(w, h, sin, cos, 1, src, &[fill], &mut out);
            DynamicImage::ImageLuma8(out)
        }
        other => {
            let rgb = other.to_rgb8();
            let fill = paper(&rgb).0;
            let (w, h) = rgb.dimensions();
            let mut out = RgbImage::new(w, h);
            turn(w, h, sin, cos, 3, rgb.as_raw(), &fill, &mut out);
            DynamicImage::ImageRgb8(out)
        }
    }
}

/// Bilinear inverse mapping of a `ch`-channel 8-bit image into `out`.
#[allow(clippy::too_many_arguments)]
fn turn<P: image::Pixel<Subpixel = u8>>(
    w: u32,
    h: u32,
    sin: f32,
    cos: f32,
    ch: usize,
    src: &[u8],
    fill: &[u8],
    out: &mut image::ImageBuffer<P, Vec<u8>>,
) {
    let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
    let stride = w as usize * ch;
    let dst: &mut [u8] = out;
    for y in 0..h as usize {
        let dy = y as f32 - cy;
        for x in 0..w as usize {
            let dx = x as f32 - cx;
            // Where this output pixel comes from in the source.
            let sx = cos * dx + sin * dy + cx;
            let sy = -sin * dx + cos * dy + cy;
            let o = (y * w as usize + x) * ch;
            if sx < 0.0 || sy < 0.0 || sx > w as f32 - 1.0 || sy > h as f32 - 1.0 {
                dst[o..o + ch].copy_from_slice(fill);
                continue;
            }
            let (x0, y0) = (sx as usize, sy as usize);
            let (x1, y1) = ((x0 + 1).min(w as usize - 1), (y0 + 1).min(h as usize - 1));
            let (fx, fy) = (sx - x0 as f32, sy - y0 as f32);
            for c in 0..ch {
                let p = |xx: usize, yy: usize| src[yy * stride + xx * ch + c] as f32;
                let top = p(x0, y0) * (1.0 - fx) + p(x1, y0) * fx;
                let bottom = p(x0, y1) * (1.0 - fx) + p(x1, y1) * fx;
                dst[o + c] = (top * (1.0 - fy) + bottom * fy + 0.5) as u8;
            }
        }
    }
}

/// A plain grey page with dark lines of "text" on it, for tests.
#[cfg(test)]
pub(crate) fn lined_page(w: u32, h: u32) -> DynamicImage {
    let mut g = GrayImage::from_pixel(w, h, Luma([235]));
    let mut y = h / 10;
    while y + 14 < h - h / 10 {
        // Words of varying length with gaps, like a line of print.
        let mut x = w / 10;
        let mut k = 0u32;
        while x < w - w / 10 {
            let len = 30 + (k * 37) % 70;
            for xx in x..(x + len).min(w - w / 10) {
                for yy in y..y + 14 {
                    if (xx + yy * 3) % 5 != 0 {
                        g.put_pixel(xx, yy, Luma([40]));
                    }
                }
            }
            x += len + 18;
            k += 1;
        }
        y += 34;
    }
    DynamicImage::ImageLuma8(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_page_needs_no_turn() {
        assert_eq!(detect(&lined_page(900, 1200)), Some(0.0));
    }

    #[test]
    fn finds_the_turn_that_undoes_a_tilt() {
        for tilt in [-4.0f32, -1.5, -0.6, 0.8, 2.0, 5.0] {
            let tilted = rotate(lined_page(900, 1200), tilt);
            let turn = detect(&tilted).expect("lines found");
            assert!((turn + tilt).abs() < 0.15, "tilt {tilt}: turn {turn}");
        }
    }

    #[test]
    fn blank_or_dark_pages_are_left_alone() {
        let blank = DynamicImage::ImageLuma8(GrayImage::from_pixel(800, 1000, Luma([240])));
        assert_eq!(detect(&blank), None);
        let dark = DynamicImage::ImageLuma8(GrayImage::from_pixel(800, 1000, Luma([20])));
        assert_eq!(detect(&dark), None);
    }

    #[test]
    fn rotate_keeps_size_and_fills_corners_with_paper() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(300, 200, Rgb([250, 245, 230])));
        let out = rotate(img, 3.0).to_rgb8();
        assert_eq!(out.dimensions(), (300, 200));
        assert_eq!(out.get_pixel(0, 0).0, [250, 245, 230]);
        // A turn of zero is the same image.
        let g = lined_page(200, 300);
        assert_eq!(rotate(g.clone(), 0.0).to_luma8(), g.to_luma8());
    }
}
