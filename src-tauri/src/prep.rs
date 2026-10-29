//! Stage A: local image preparation (no AI). Pure functions on images; the
//! storage layer caches results by (image hash, settings).

use image::imageops::FilterType;
use image::{DynamicImage, GenericImageView, ImageDecoder, ImageReader};
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::error::Result;

/// Crop box as fractions of the (rotated) page, 0–1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrepSettings {
    /// Clockwise rotation in degrees: 0, 90, 180 or 270.
    pub rotate: u16,
    /// Clockwise turn in degrees that straightens a tilted scan, applied
    /// after `rotate` and before `crop` (0 = none; left out of the JSON then,
    /// so pages without it keep their cached images).
    #[serde(skip_serializing_if = "is_zero")]
    pub deskew: f32,
    pub crop: Option<Crop>,
    pub grayscale: bool,
    /// Stretch the 1st–99th luminance percentile to full range.
    pub auto_levels: bool,
    /// Extra contrast, -100..100 (0 = none).
    pub contrast: f32,
    /// Double the size when the page is narrower than 1600 px.
    pub upscale: bool,
    pub sharpen: bool,
    /// Tiling: 0 = off (default), 1 = auto (tall pages only), 2..=6 strips.
    pub tiles: u8,
}

impl Default for PrepSettings {
    fn default() -> Self {
        Self::enhance()
    }
}

impl PrepSettings {
    pub fn none() -> Self {
        PrepSettings {
            rotate: 0,
            deskew: 0.0,
            crop: None,
            grayscale: false,
            auto_levels: false,
            contrast: 0.0,
            upscale: false,
            sharpen: false,
            tiles: 0,
        }
    }

    /// The Phase 0 default for vision providers.
    pub fn enhance() -> Self {
        PrepSettings {
            grayscale: true,
            auto_levels: true,
            upscale: true,
            sharpen: true,
            ..Self::none()
        }
    }

    /// `self` with the page geometry (rotation, straightening, crop) of `page`.
    pub fn with_geometry_of(self, page: &PrepSettings) -> Self {
        PrepSettings {
            rotate: page.rotate,
            deskew: page.deskew,
            crop: page.crop,
            ..self
        }
    }

    /// Only the page geometry: the page as scanned, turned, straightened and
    /// cropped, with no enhancement.
    pub fn geometry(&self) -> Self {
        Self::none().with_geometry_of(self)
    }

    pub fn is_identity(&self) -> bool {
        *self == Self::none()
    }
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// Longest side of a prepared image; bigger pages are scaled down.
pub const MAX_SIDE: u32 = 3000;
/// Longest side of a tall page that will be cut into strips.
pub const MAX_TALL_SIDE: u32 = 8000;

/// Decode and apply EXIF orientation so the page is upright.
pub fn load_oriented(path: &Path) -> Result<DynamicImage> {
    let mut decoder = ImageReader::open(path)?
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

fn auto_levels(img: DynamicImage) -> DynamicImage {
    let luma = img.to_luma8();
    let mut hist = [0u64; 256];
    for p in luma.pixels() {
        hist[p.0[0] as usize] += 1;
    }
    let total = luma.pixels().len() as u64;
    let pick = |frac: f64| {
        let target = (total as f64 * frac) as u64;
        let mut acc = 0;
        for (v, n) in hist.iter().enumerate() {
            acc += n;
            if acc > target {
                return v as f32;
            }
        }
        255.0
    };
    let (lo, hi) = (pick(0.01), pick(0.99));
    if hi - lo < 8.0 {
        return img;
    }
    let map = |v: u8| (((v as f32 - lo) * 255.0 / (hi - lo)).clamp(0.0, 255.0)) as u8;
    let mut rgba = img.to_rgba8();
    for p in rgba.pixels_mut() {
        for c in 0..3 {
            p.0[c] = map(p.0[c]);
        }
    }
    DynamicImage::ImageRgba8(rgba)
}

pub fn apply(mut img: DynamicImage, s: &PrepSettings) -> DynamicImage {
    img = match s.rotate % 360 {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        _ => img,
    };
    if s.deskew != 0.0 {
        img = crate::deskew::rotate(
            img,
            s.deskew
                .clamp(-crate::deskew::MAX_ANGLE, crate::deskew::MAX_ANGLE),
        );
    }
    if let Some(c) = s.crop {
        let (w, h) = img.dimensions();
        let x = (c.x.clamp(0.0, 1.0) * w as f64) as u32;
        let y = (c.y.clamp(0.0, 1.0) * h as f64) as u32;
        let cw = ((c.w.clamp(0.0, 1.0) * w as f64) as u32).min(w - x).max(1);
        let ch = ((c.h.clamp(0.0, 1.0) * h as f64) as u32).min(h - y).max(1);
        img = img.crop_imm(x, y, cw, ch);
    }
    if s.grayscale {
        img = DynamicImage::ImageLuma8(img.to_luma8());
    }
    if s.auto_levels {
        img = auto_levels(img);
        if s.grayscale {
            img = DynamicImage::ImageLuma8(img.to_luma8());
        }
    }
    if s.contrast != 0.0 {
        img = img.adjust_contrast(s.contrast.clamp(-100.0, 100.0));
    }
    let (w, h) = img.dimensions();
    let mut scale = if s.upscale && w < 1600 { 2.0 } else { 1.0 };
    // Tall pages are transcribed in strips, so keep their resolution: the cap
    // grows with the number of strips (up to the CLIs' 8000 px limit).
    let strips = crate::tiling::tile_count(s.tiles, w, h) as f64;
    let cap = (MAX_SIDE as f64 * strips).min(MAX_TALL_SIDE as f64);
    let longest = (w.max(h) as f64) * scale;
    if longest > cap {
        scale *= cap / longest;
    }
    if (scale - 1.0f64).abs() > 1e-3 {
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        img = img.resize_exact(nw, nh, FilterType::Lanczos3);
    }
    if s.sharpen {
        img = img.unsharpen(1.0, 2);
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Luma, RgbImage};

    #[test]
    fn rotate_and_crop_change_dimensions() {
        let img = DynamicImage::ImageRgb8(RgbImage::new(400, 200));
        let s = PrepSettings {
            rotate: 90,
            ..PrepSettings::none()
        };
        assert_eq!(apply(img.clone(), &s).dimensions(), (200, 400));
        let s = PrepSettings {
            crop: Some(Crop {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 0.5,
            }),
            ..PrepSettings::none()
        };
        assert_eq!(apply(img, &s).dimensions(), (200, 100));
    }

    #[test]
    fn enhance_upscales_small_pages_and_caps_big_ones() {
        let small = DynamicImage::ImageRgb8(RgbImage::new(800, 300));
        assert_eq!(
            apply(small, &PrepSettings::enhance()).dimensions(),
            (1600, 600)
        );
        let big = DynamicImage::ImageRgb8(RgbImage::new(5000, 1000));
        assert_eq!(
            apply(big, &PrepSettings::enhance()).dimensions().0,
            MAX_SIDE
        );
    }

    #[test]
    fn tall_pages_keep_resolution_only_when_tiled() {
        let tall = DynamicImage::ImageRgb8(RgbImage::new(420, 3080));
        let auto = PrepSettings {
            tiles: crate::tiling::AUTO,
            ..PrepSettings::enhance()
        };
        assert_eq!(apply(tall.clone(), &auto).dimensions(), (840, 6160));
        assert_eq!(
            apply(tall, &PrepSettings::enhance()).dimensions().1,
            MAX_SIDE
        );
    }

    #[test]
    fn auto_levels_stretches_faded_ink() {
        // Faded scan: ink at 120, paper at 180.
        let mut g = GrayImage::from_pixel(100, 100, Luma([180]));
        for x in 0..100 {
            for y in 40..60 {
                g.put_pixel(x, y, Luma([120]));
            }
        }
        let s = PrepSettings {
            grayscale: true,
            auto_levels: true,
            ..PrepSettings::none()
        };
        let out = apply(DynamicImage::ImageLuma8(g), &s).to_luma8();
        assert!(out.get_pixel(0, 50).0[0] < 20);
        assert!(out.get_pixel(0, 0).0[0] > 235);
    }
}
