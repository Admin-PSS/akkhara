//! PDF import: rasterize each page with PDFium (bundled build without V8, so
//! PDF JavaScript never runs). The PDF itself is only read.

use image::DynamicImage;
use pdfium_render::prelude::*;
use std::path::{Path, PathBuf};

use crate::error::{msg, Result};

pub const DPI_CHOICES: [u32; 3] = [150, 200, 300];
/// Longest side of a rendered page; huge pages are scaled down to this.
const MAX_SIDE_PX: f32 = 7000.0;

/// Bind PDFium from the first folder that has it, else from the system.
/// PDFium can be bound only once per process, so the first successful bind
/// is shared (the thread_safe build serializes calls into it).
static PDFIUM: std::sync::Mutex<Option<&'static Pdfium>> = std::sync::Mutex::new(None);

pub fn load(search: &[PathBuf]) -> Result<&'static Pdfium> {
    let mut slot = PDFIUM.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = *slot {
        return Ok(p);
    }
    let bindings = search
        .iter()
        .find_map(|dir| Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(dir)).ok())
        .or_else(|| Pdfium::bind_to_system_library().ok())
        .ok_or_else(|| msg("The PDF engine (PDFium) is missing. Reinstall Akkhara, or in a dev checkout run: bun run fetch:pdfium"))?;
    let p: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
    *slot = Some(p);
    Ok(p)
}

fn friendly(e: PdfiumError) -> crate::error::AppError {
    let s = format!("{e:?}");
    if s.contains("Password") {
        msg("This PDF is password-protected. Akkhara does not open protected PDFs; export the pages as images from a program you are allowed to use with it.")
    } else if s.contains("Format") || s.contains("File") {
        msg("This file could not be read as a PDF (it may be damaged).")
    } else {
        msg(format!("PDF error: {s}"))
    }
}

pub fn page_count(pdfium: &Pdfium, path: &Path) -> Result<usize> {
    let doc = pdfium.load_pdf_from_file(path, None).map_err(friendly)?;
    Ok(doc.pages().len() as usize)
}

/// Render every page at `dpi`, calling `on_page(index, total, image)` in
/// order. Stops at the first error `on_page` returns.
pub fn render_pages(
    pdfium: &Pdfium,
    path: &Path,
    dpi: u32,
    mut on_page: impl FnMut(usize, usize, DynamicImage) -> Result<()>,
) -> Result<usize> {
    if !DPI_CHOICES.contains(&dpi) {
        return Err(msg(format!("DPI must be one of {DPI_CHOICES:?}")));
    }
    let doc = pdfium.load_pdf_from_file(path, None).map_err(friendly)?;
    let pages = doc.pages();
    let total = pages.len() as usize;
    for (i, page) in pages.iter().enumerate() {
        let scale = dpi as f32 / 72.0;
        let longest_pt = page.width().value.max(page.height().value);
        let scale = scale.min(MAX_SIDE_PX / longest_pt.max(1.0));
        let cfg = PdfRenderConfig::new()
            .scale_page_by_factor(scale)
            .render_form_data(true);
        let bitmap = page.render_with_config(&cfg).map_err(friendly)?;
        let img = bitmap.as_image().map_err(friendly)?;
        on_page(i, total, DynamicImage::ImageRgb8(img.to_rgb8()))?;
    }
    Ok(total)
}

/// Where to look for the bundled library, most specific first.
pub fn search_dirs(resource_dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(r) = resource_dir {
        v.push(r.join("pdfium"));
        v.push(r);
    }
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        v.push(exe_dir.join("pdfium"));
        v.push(exe_dir);
    }
    if cfg!(debug_assertions) {
        v.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/pdfium"));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    fn data(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/pdf")
            .join(name)
    }

    fn pdfium() -> &'static Pdfium {
        load(&search_dirs(None)).expect("PDFium missing: run `bun run fetch:pdfium`")
    }

    #[test]
    fn renders_each_page_at_the_chosen_dpi() {
        let p = pdfium();
        let src = data("burmese-2p.pdf");
        let before = std::fs::read(&src).unwrap();
        let mut sizes = Vec::new();
        let n = render_pages(p, &src, 150, |i, total, img| {
            assert_eq!(total, 2);
            assert_eq!(i, sizes.len());
            sizes.push(img.dimensions());
            // Not blank: some dark pixels (the text).
            assert!(img.to_luma8().pixels().any(|px| px.0[0] < 100));
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 2);
        // A4 at 150 DPI is about 1240 x 1754.
        for (w, h) in sizes {
            assert!(
                (1230..=1250).contains(&w) && (1745..=1760).contains(&h),
                "{w}x{h}"
            );
        }
        assert_eq!(std::fs::read(&src).unwrap(), before, "PDF untouched");
        assert_eq!(page_count(p, &src).unwrap(), 2);
    }

    #[test]
    fn concurrent_loads_share_one_engine() {
        let hs: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| pdfium() as *const Pdfium as usize))
            .collect();
        let ptrs: Vec<usize> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(ptrs.windows(2).all(|w| w[0] == w[1]));
    }

    #[test]
    fn refuses_protected_and_damaged_files_clearly() {
        let p = pdfium();
        let e = render_pages(p, &data("protected.pdf"), 150, |_, _, _| Ok(())).unwrap_err();
        assert!(e.to_string().contains("password-protected"), "{e}");
        let dir = tempfile::tempdir().unwrap();
        let junk = dir.path().join("junk.pdf");
        std::fs::write(&junk, b"%PDF-1.7 this is not really a pdf").unwrap();
        assert!(render_pages(p, &junk, 150, |_, _, _| Ok(())).is_err());
        assert!(
            render_pages(p, &data("burmese-2p.pdf"), 72, |_, _, _| Ok(())).is_err(),
            "unsupported DPI"
        );
    }
}
