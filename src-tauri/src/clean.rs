//! Clean page images for export (local, no AI): even out the paper (yellowed
//! or shadowed scans), drop faint show-through to white, and darken the ink.
//! Black-and-white pages come out grayscale; pages with colour in them
//! (covers, pictures, stamps) are left as scanned.

use image::{DynamicImage, GenericImageView, GrayImage, Luma, RgbImage};

/// Above this share of the paper's brightness a pixel becomes white.
const WHITE: f32 = 0.92;
/// Darkens the greys between ink and paper, so the soft edges of thin
/// strokes are kept and the text keeps its weight.
const GAMMA: f32 = 1.8;
/// A block of the page darker than this share of the paper is not paper (a
/// picture, a dark scan edge) and is not used to estimate the paper.
const NOT_PAPER: f32 = 0.6;

/// Colour strength (once the paper's tint is taken out) of a strongly
/// coloured pixel, any hue.
const STRONG: f32 = 60.0;
/// Colour strength of a pixel whose hue is cool (blue, green, purple), so not
/// the paper's own yellow-brown family: a faded teal print is about 43,
/// black ink about 16.
const COOL: f32 = 25.0;
/// A page is a colour page above these shares of strong or cool pixels.
/// Measured on two scanned books: text pages reach 1.6% strong and 2.4% cool
/// (brown stains, a blue scanner watermark, a library stamp); covers and
/// colour plates 5% strong or 11% cool and up.
const STRONG_SHARE: f32 = 0.03;
const COOL_SHARE: f32 = 0.06;

/// The paper's colour: the bright end of each channel.
fn paper(img: &RgbImage) -> [f32; 3] {
    let mut hist = [[0u32; 256]; 3];
    for p in img.pixels().step_by(5) {
        for c in 0..3 {
            hist[c][p.0[c] as usize] += 1;
        }
    }
    let mut out = [255.0; 3];
    for (c, h) in hist.iter().enumerate() {
        let total: u32 = h.iter().sum();
        let mut acc = 0;
        for v in (0..256).rev() {
            acc += h[v];
            if acc * 10 > total {
                out[c] = (v as f32).max(1.0);
                break;
            }
        }
    }
    out
}

/// Whether the page has real colour in it (a cover, a colour picture), once
/// the paper's own tint (yellowed or grey paper) is taken out.
pub fn has_colour(img: &RgbImage) -> bool {
    let p = paper(img);
    let (mut n, mut strong, mut cool) = (0u32, 0u32, 0u32);
    for px in img.pixels().step_by(3) {
        let [r, g, b] = [0, 1, 2].map(|c| (px.0[c] as f32 * 255.0 / p[c]).min(255.0));
        let chroma = r.max(g).max(b) - r.min(g).min(b);
        n += 1;
        if chroma > STRONG {
            strong += 1;
        } else if chroma > COOL && (r + g) / 2.0 < b {
            cool += 1;
        }
    }
    let n = n.max(1) as f32;
    strong as f32 > n * STRONG_SHARE || (cool + strong) as f32 > n * COOL_SHARE
}

/// p-th percentile (0–1) of a histogram.
fn percentile(hist: &[u32; 256], p: f32) -> f32 {
    let total: u32 = hist.iter().sum();
    let target = (total as f32 * p) as u32;
    let mut acc = 0;
    for (v, n) in hist.iter().enumerate() {
        acc += n;
        if acc > target {
            return v as f32;
        }
    }
    255.0
}

/// The paper's brightness across the page, on a coarse grid of blocks.
fn background(g: &GrayImage, block: u32) -> (Vec<f32>, usize, usize) {
    let (w, h) = g.dimensions();
    let (gw, gh) = (w.div_ceil(block) as usize, h.div_ceil(block) as usize);
    let mut grid = vec![0f32; gw * gh];
    for by in 0..gh {
        for bx in 0..gw {
            let mut hist = [0u32; 256];
            let (x0, y0) = (bx as u32 * block, by as u32 * block);
            for y in y0..(y0 + block).min(h) {
                for x in x0..(x0 + block).min(w) {
                    hist[g.get_pixel(x, y).0[0] as usize] += 1;
                }
            }
            grid[by * gw + bx] = percentile(&hist, 0.9);
        }
    }
    let mut sorted = grid.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let paper = sorted[sorted.len() / 2].max(1.0);
    // Blocks that are not paper take the value of the paper around them.
    let mut valid: Vec<bool> = grid.iter().map(|v| *v >= paper * NOT_PAPER).collect();
    for _ in 0..gw.max(gh) {
        if valid.iter().all(|v| *v) {
            break;
        }
        let (prev, ok) = (grid.clone(), valid.clone());
        for by in 0..gh {
            for bx in 0..gw {
                if ok[by * gw + bx] {
                    continue;
                }
                let (mut sum, mut n) = (0.0, 0);
                for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                    let (x, y) = (bx as i32 + dx, by as i32 + dy);
                    if x >= 0 && y >= 0 && (x as usize) < gw && (y as usize) < gh {
                        let i = y as usize * gw + x as usize;
                        if ok[i] {
                            sum += prev[i];
                            n += 1;
                        }
                    }
                }
                if n > 0 {
                    grid[by * gw + bx] = sum / n as f32;
                    valid[by * gw + bx] = true;
                }
            }
        }
    }
    for (v, ok) in grid.iter_mut().zip(&valid) {
        if !ok {
            *v = paper;
        }
    }
    // Smooth, so the estimate follows the light and not single words.
    for _ in 0..2 {
        let prev = grid.clone();
        for by in 0..gh {
            for bx in 0..gw {
                let (mut sum, mut n) = (0.0, 0);
                for y in by.saturating_sub(1)..(by + 2).min(gh) {
                    for x in bx.saturating_sub(1)..(bx + 2).min(gw) {
                        sum += prev[y * gw + x];
                        n += 1;
                    }
                }
                grid[by * gw + bx] = sum / n as f32;
            }
        }
    }
    (grid, gw, gh)
}

/// A black-and-white page with the paper made even and white, the ink dark.
fn clean_gray(g: &GrayImage) -> GrayImage {
    let (w, h) = g.dimensions();
    let block = (w.max(h) / 48).max(16);
    let (grid, gw, gh) = background(g, block);
    let at = |x: usize, y: usize| grid[y.min(gh - 1) * gw + x.min(gw - 1)];
    let mut flat = GrayImage::new(w, h);
    let mut hist = [0u32; 256];
    for y in 0..h {
        // Block centres sit at (i + 0.5) * block.
        let fy = (y as f32 / block as f32 - 0.5).max(0.0);
        let (y0, ty) = (fy as usize, fy.fract());
        for x in 0..w {
            let fx = (x as f32 / block as f32 - 0.5).max(0.0);
            let (x0, tx) = (fx as usize, fx.fract());
            let bg = (at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx) * (1.0 - ty)
                + (at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx) * ty;
            let v = (g.get_pixel(x, y).0[0] as f32 / bg.max(1.0)).min(1.0) * 255.0;
            flat.put_pixel(x, y, Luma([v as u8]));
            hist[v as usize] += 1;
        }
    }
    // The darkest ink becomes black; a page with no ink keeps its greys.
    let black = percentile(&hist, 0.01).min(110.0);
    let white = WHITE * 255.0;
    for p in flat.pixels_mut() {
        let v = ((p.0[0] as f32 - black) / (white - black)).clamp(0.0, 1.0);
        p.0[0] = (v.powf(GAMMA) * 255.0).round() as u8;
    }
    flat
}

/// The page as it goes into an exported book.
pub fn page(img: DynamicImage) -> DynamicImage {
    let rgb = img.to_rgb8();
    if has_colour(&rgb) {
        return img;
    }
    let (w, h) = img.dimensions();
    if w < 32 || h < 32 {
        return DynamicImage::ImageLuma8(img.to_luma8());
    }
    DynamicImage::ImageLuma8(clean_gray(&DynamicImage::ImageRgb8(rgb).to_luma8()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    /// Yellowed paper that darkens towards the spine (left), with a line of
    /// brown ink and faint show-through from the other side.
    fn old_page() -> DynamicImage {
        let (w, h) = (600, 800);
        let mut img = RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let shade = 0.65 + 0.35 * (x as f32 / w as f32);
                let mut px = [230.0 * shade, 215.0 * shade, 175.0 * shade];
                if (300..320).contains(&y) && (100..500).contains(&x) {
                    px = [70.0 * shade, 55.0 * shade, 40.0 * shade];
                }
                if (500..520).contains(&y) && (100..500).contains(&x) {
                    // Show-through: only a little darker than the paper.
                    px = px.map(|v| v * 0.9);
                }
                img.put_pixel(x, y, Rgb(px.map(|v| v as u8)));
            }
        }
        DynamicImage::ImageRgb8(img)
    }

    #[test]
    fn yellowed_shadowed_paper_comes_out_white_with_black_ink() {
        let out = page(old_page());
        let g = out.as_luma8().expect("black-and-white pages are grayscale");
        // Paper is white both in the shadow and in the light.
        assert!(
            g.get_pixel(30, 100).0[0] > 245,
            "{:?}",
            g.get_pixel(30, 100)
        );
        assert!(g.get_pixel(570, 100).0[0] > 245);
        // Ink is black, show-through is gone.
        assert!(g.get_pixel(120, 310).0[0] < 30);
        assert!(g.get_pixel(480, 310).0[0] < 30);
        assert!(g.get_pixel(300, 510).0[0] > 230);
    }

    #[test]
    fn colour_pages_are_left_as_scanned() {
        let mut img = old_page().to_rgb8();
        for y in 100..300 {
            for x in 100..300 {
                img.put_pixel(x, y, Rgb([40, 150, 150]));
            }
        }
        let img = DynamicImage::ImageRgb8(img);
        assert!(has_colour(&img.to_rgb8()));
        assert_eq!(page(img.clone()), img);
        assert!(
            !has_colour(&old_page().to_rgb8()),
            "paper tint is not colour"
        );
    }

    #[test]
    fn faded_cool_print_is_colour_but_brown_stains_are_not() {
        // Measured on a real inside cover: paper (206, 188, 168), a pale teal
        // circle (129, 145, 135) over an eighth of the page.
        let mut img = RgbImage::from_pixel(400, 400, Rgb([206, 188, 168]));
        for y in 0..400 {
            for x in 0..400 {
                if x < 140 && y > 260 {
                    img.put_pixel(x, y, Rgb([129, 145, 135]));
                } else if (x / 10 + y / 10) % 31 == 0 && x > 200 {
                    // Foxing: a few brown spots (about 1.5% of the page).
                    img.put_pixel(x, y, Rgb([170, 120, 80]));
                }
            }
        }
        assert!(has_colour(&img));
        for y in 260..400 {
            for x in 0..140 {
                img.put_pixel(x, y, Rgb([206, 188, 168]));
            }
        }
        assert!(!has_colour(&img), "stains alone");
    }

    #[test]
    fn a_dark_picture_keeps_its_shape() {
        // A dark photo block must not be taken for shadowed paper.
        let mut g = GrayImage::from_pixel(600, 800, Luma([220]));
        for y in 200..500 {
            for x in 150..450 {
                g.put_pixel(
                    x,
                    y,
                    Luma([if (x / 20 + y / 20) % 2 == 0 { 40 } else { 90 }]),
                );
            }
        }
        let out = page(DynamicImage::ImageLuma8(g)).to_luma8();
        assert!(out.get_pixel(50, 50).0[0] > 245);
        let (dark, light) = (out.get_pixel(305, 305).0[0], out.get_pixel(325, 305).0[0]);
        assert!(dark < light && light < 200, "{dark} {light}");
    }
}
