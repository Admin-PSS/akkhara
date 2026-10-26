//! Searchable PDF export: each page image with an invisible Unicode text
//! layer. Text is placed per block using the provider's regions (approximate,
//! so search hits land on the right block, not the exact word); blocks
//! without a region are stacked down the page so they are still searchable.

use image::{DynamicImage, GenericImageView};
use pdfium_render::prelude::*;
use std::io::Cursor;

use crate::error::{msg, Result};
use crate::transcript::Block;

/// Padauk covers Myanmar and Latin, so mixed text extracts correctly.
const FONT: &[u8] = include_bytes!("../../src/assets/fonts/Padauk-Regular.ttf");
/// Page size assumes this resolution for the image.
const DPI: f32 = 150.0;
const JPEG_QUALITY: u8 = 85;

pub struct PageInput {
    pub image: DynamicImage,
    pub blocks: Vec<Block>,
}

fn pdf_err(e: PdfiumError) -> crate::error::AppError {
    msg(format!("PDF error: {e:?}"))
}

pub(crate) fn jpeg(img: &DynamicImage) -> Result<Vec<u8>> {
    let mut out = Cursor::new(Vec::new());
    let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&rgb)?;
    Ok(out.into_inner())
}

/// Build the PDF one page at a time: each image is dropped once its page is
/// written. `progress(n)` runs after page n.
pub fn build(
    pdfium: &Pdfium,
    pages: impl IntoIterator<Item = Result<PageInput>>,
    mut progress: impl FnMut(usize),
) -> Result<Vec<u8>> {
    let mut doc = pdfium.create_new_pdf().map_err(pdf_err)?;
    let font = doc
        .fonts_mut()
        .load_true_type_from_bytes(FONT, true)
        .map_err(pdf_err)?;
    for (i, input) in pages.into_iter().enumerate() {
        let input = input?;
        let (px_w, px_h) = input.image.dimensions();
        let (w, h) = (px_w as f32 * 72.0 / DPI, px_h as f32 * 72.0 / DPI);
        let mut page = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::from_points(
                PdfPoints::new(w),
                PdfPoints::new(h),
            ))
            .map_err(pdf_err)?;

        let mut img =
            PdfPageImageObject::new_from_jpeg_reader(&doc, Cursor::new(jpeg(&input.image)?))
                .map_err(pdf_err)?;
        img.scale(w, h).map_err(pdf_err)?;
        page.objects_mut().add_image_object(img).map_err(pdf_err)?;

        // Blocks without a region go one under another from the top.
        let mut cursor = h - 36.0;
        for b in input.blocks.iter().filter(|b| !b.text.trim().is_empty()) {
            let lines: Vec<&str> = b.text.lines().filter(|l| !l.trim().is_empty()).collect();
            // (left, top, font size, width available for each line)
            let (x, top, size, avail) = match &b.region {
                Some(r) => {
                    let box_h = (r.h as f32 * h).max(1.0);
                    let size = (box_h / lines.len() as f32 * 0.8).clamp(4.0, 48.0);
                    let x = r.x as f32 * w;
                    (
                        x,
                        h - r.y as f32 * h,
                        size,
                        (r.w as f32 * w).min(w - x).max(8.0),
                    )
                }
                None => {
                    let size = 10.0;
                    let top = cursor;
                    cursor -= size * 1.4 * lines.len() as f32 + 4.0;
                    (36.0, top, size, w - 72.0)
                }
            };
            for (i, line) in lines.iter().enumerate() {
                let mut t = PdfPageTextObject::new(&doc, *line, font, PdfPoints::new(size))
                    .map_err(pdf_err)?;
                t.set_render_mode(PdfPageTextRenderMode::Invisible)
                    .map_err(pdf_err)?;
                // A line wider than its box would run off the page, and text
                // outside the page is not extracted: squeeze it horizontally.
                let width = t.width().map_err(pdf_err)?.value;
                if width > avail {
                    t.scale(avail / width, 1.0).map_err(pdf_err)?;
                }
                t.translate(
                    PdfPoints::new(x),
                    PdfPoints::new(top - size * (i as f32 + 1.0) * 1.15),
                )
                .map_err(pdf_err)?;
                page.objects_mut().add_text_object(t).map_err(pdf_err)?;
            }
        }
        progress(i + 1);
    }
    doc.save_to_bytes().map_err(pdf_err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Region;
    use image::{Rgb, RgbImage};

    fn squash(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }

    fn pdfium() -> &'static Pdfium {
        crate::pdf::load(&crate::pdf::search_dirs(None))
            .expect("PDFium missing: run `bun run fetch:pdfium`")
    }

    #[test]
    fn long_paragraphs_are_kept_whole() {
        let p = pdfium();
        let long = "မြန်မာနိုင်ငံသည် စိုက်ပျိုးရေးကို အခြေခံသော နိုင်ငံဖြစ်သည်။ ".repeat(6);
        let mut with_region = Block::text_only("b1", long.trim());
        with_region.region = Some(Region {
            x: 0.6,
            y: 0.2,
            w: 0.3,
            h: 0.05,
        });
        let without = Block::text_only("b2", long.trim());
        let page = PageInput {
            image: DynamicImage::ImageRgb8(RgbImage::from_pixel(400, 300, Rgb([255, 255, 255]))),
            blocks: vec![with_region, without],
        };
        let bytes = build(p, [Ok(page)], |_| {}).unwrap();
        let doc = p.load_pdf_from_byte_slice(&bytes, None).unwrap();
        let text = doc.pages().get(0).unwrap().text().unwrap().all();
        assert_eq!(
            squash(&text),
            squash(&format!("{long}{long}")),
            "nothing may be cut off at the page edge"
        );
    }

    #[test]
    fn text_layer_extracts_back_exactly() {
        let p = pdfium();
        let mut b1 = Block::text_only("b1", "ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။");
        b1.region = Some(Region {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.1,
        });
        let b2 = Block::text_only("b2", "Wi-Fi ချိတ်ဆက်ရန် Settings > Network\nမင်္ဂလာပါ ကျွန်ုပ် မြှင့်တင်");
        let page = |blocks| PageInput {
            image: DynamicImage::ImageRgb8(RgbImage::from_pixel(600, 800, Rgb([250, 250, 240]))),
            blocks,
        };
        let mut seen = Vec::new();
        let pages = [page(vec![b1.clone(), b2.clone()]), page(vec![])];
        let bytes = build(p, pages.into_iter().map(Ok), |n| seen.push(n)).unwrap();
        assert_eq!(seen, vec![1, 2]);
        assert!(bytes.starts_with(b"%PDF"));

        let doc = p.load_pdf_from_byte_slice(&bytes, None).unwrap();
        assert_eq!(doc.pages().len(), 2);
        let first = doc.pages().get(0).unwrap();
        // 600 px at 150 DPI = 288 pt.
        assert!((first.width().value - 288.0).abs() < 0.5);
        let text = first.text().unwrap().all();
        assert_eq!(
            squash(&text),
            squash(&format!("{}{}", b1.text, b2.text)),
            "extracted: {text}"
        );
        // The text is invisible: the rendered page shows only the image.
        let img = first
            .render_with_config(&PdfRenderConfig::new())
            .unwrap()
            .as_image()
            .unwrap();
        assert!(img.to_luma8().pixels().all(|px| px.0[0] > 200));
    }
}
