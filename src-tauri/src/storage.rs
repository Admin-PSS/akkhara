//! App-owned file storage. The user's original files are only ever opened for
//! reading; their bytes are copied once into `images/<sha256>.<ext>`.
//! Prepared images and thumbnails are derived caches.

use image::{GenericImageView, ImageFormat};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{msg, Result};
use crate::prep::{self, PrepSettings};

#[derive(Debug, Clone)]
pub struct StoredImage {
    pub hash: String,
    pub file: String,
    pub width: u32,
    pub height: u32,
}

pub struct Storage {
    root: PathBuf,
}

const MAX_IMPORT_BYTES: usize = 200 * 1024 * 1024;

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Write via a temp file in the same folder, then rename, so a crash never
/// leaves a half-written file under the final name.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or_else(|| msg("bad path"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    match tmp.persist(path) {
        Ok(_) => Ok(()),
        // Another request built the same cached file first (Windows refuses to
        // replace a file that is open). Content is keyed by hash, so it is equal.
        Err(_) if path.exists() => Ok(()),
        Err(e) => Err(e.error.into()),
    }
}

fn reject_unsupported(bytes: &[u8]) -> Result<()> {
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if [b"heic", b"heix", b"hevc", b"mif1", b"msf1", b"avif"]
            .iter()
            .any(|b| brand == *b)
        {
            return Err(msg(
                "HEIC/AVIF photos are not supported yet. Convert the photo to JPG or PNG first.",
            ));
        }
    }
    if bytes.starts_with(b"%PDF") {
        return Err(msg(
            "PDF import arrives in a later version. Export the pages as images for now.",
        ));
    }
    Ok(())
}

impl Storage {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        for d in ["images", "prepared", "thumbs"] {
            fs::create_dir_all(root.join(d))?;
        }
        Ok(Storage { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn image_path(&self, file: &str) -> PathBuf {
        self.root.join("images").join(file)
    }

    /// Copy an image file into storage. `src` is opened read-only.
    pub fn import_file(&self, src: &Path) -> Result<StoredImage> {
        let len = fs::metadata(src)?.len() as usize;
        if len > MAX_IMPORT_BYTES {
            return Err(msg("File is larger than 200 MB."));
        }
        let bytes = fs::read(src)?;
        self.import_bytes(&bytes)
    }

    pub fn import_bytes(&self, bytes: &[u8]) -> Result<StoredImage> {
        reject_unsupported(bytes)?;
        let format = image::guess_format(bytes)
            .map_err(|_| msg("Not a supported image (use PNG, JPG, WEBP, TIFF, GIF or BMP)."))?;
        let ext = match format {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::WebP => "webp",
            ImageFormat::Tiff => "tiff",
            ImageFormat::Gif => "gif",
            ImageFormat::Bmp => "bmp",
            _ => {
                return Err(msg(
                    "Not a supported image (use PNG, JPG, WEBP, TIFF, GIF or BMP).",
                ))
            }
        };
        let hash = sha256_hex(bytes);
        let file = format!("{hash}.{ext}");
        let path = self.image_path(&file);
        if !path.exists() {
            write_atomic(&path, bytes)?;
        }
        let (width, height) = prep::load_oriented(&path)?.dimensions();
        Ok(StoredImage {
            hash,
            file,
            width,
            height,
        })
    }

    /// Prepared PNG for this image and settings, built once and cached.
    pub fn prepared(&self, image_file: &str, settings: &PrepSettings) -> Result<PathBuf> {
        // Tiling does not change the image; keep it out of the cache key.
        let settings = &PrepSettings {
            tiles: 0,
            ..settings.clone()
        };
        let key =
            sha256_hex(format!("{image_file}|{}", serde_json::to_string(settings)?).as_bytes());
        let out = self
            .root
            .join("prepared")
            .join(format!("{}.png", &key[..32]));
        if !out.exists() {
            let img = prep::apply(prep::load_oriented(&self.image_path(image_file))?, settings);
            let mut buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut buf, ImageFormat::Png)?;
            write_atomic(&out, buf.get_ref())?;
        }
        Ok(out)
    }

    /// The page as it goes into an exported book with cleaned pages: its
    /// geometry from `settings` (no enhancement), then `clean::page`. Cached.
    pub fn cleaned(&self, image_file: &str, settings: &PrepSettings) -> Result<PathBuf> {
        let geometry = settings.geometry();
        let key = sha256_hex(
            format!(
                "clean-v1|{image_file}|{}",
                serde_json::to_string(&geometry)?
            )
            .as_bytes(),
        );
        let out = self
            .root
            .join("prepared")
            .join(format!("{}.png", &key[..32]));
        if !out.exists() {
            let img = prep::apply(
                prep::load_oriented(&self.image_path(image_file))?,
                &geometry,
            );
            let img = crate::clean::page(img);
            let mut buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut buf, ImageFormat::Png)?;
            write_atomic(&out, buf.get_ref())?;
        }
        Ok(out)
    }

    /// Cut a prepared image into overlapping horizontal strips (cached).
    /// Returns each strip's file and its [y0, y1) as fractions of the page.
    pub fn strips(&self, prepared: &Path, n: usize) -> Result<Vec<(PathBuf, f64, f64)>> {
        let stem = prepared
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| msg("bad path"))?;
        let (_, h) = image::image_dimensions(prepared)?;
        let rows = crate::tiling::strips(h, n);
        let mut img = None;
        let mut out = Vec::new();
        for (i, (y0, y1)) in rows.into_iter().enumerate() {
            let path = self
                .root
                .join("prepared")
                .join(format!("{stem}-t{n}-{i}.png"));
            if !path.exists() {
                let full = match &img {
                    Some(i) => i,
                    None => img.insert(image::open(prepared)?),
                };
                let strip = full.crop_imm(0, y0, full.width(), y1 - y0);
                let mut buf = std::io::Cursor::new(Vec::new());
                strip.write_to(&mut buf, ImageFormat::Png)?;
                write_atomic(&path, buf.get_ref())?;
            }
            out.push((path, y0 as f64 / h as f64, y1 as f64 / h as f64));
        }
        Ok(out)
    }

    pub fn thumbnail(&self, image_file: &str, max: u32) -> Result<PathBuf> {
        let stem = image_file.split('.').next().unwrap_or(image_file);
        let out = self.root.join("thumbs").join(format!("{stem}-{max}.jpg"));
        if !out.exists() {
            let img = prep::load_oriented(&self.image_path(image_file))?.thumbnail(max, max);
            let mut buf = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageRgb8(img.to_rgb8()).write_to(&mut buf, ImageFormat::Jpeg)?;
            write_atomic(&out, buf.get_ref())?;
        }
        Ok(out)
    }

    /// Delete stored images (and their derived files) no page refers to.
    /// Only touches files inside app storage.
    pub fn collect_garbage(&self, referenced: &std::collections::HashSet<String>) -> Result<usize> {
        let mut removed = 0;
        for e in fs::read_dir(self.root.join("images"))?.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !referenced.contains(&name) {
                fs::remove_file(e.path())?;
                removed += 1;
                let stem = name.split('.').next().unwrap_or("").to_string();
                for t in fs::read_dir(self.root.join("thumbs"))?.flatten() {
                    if t.file_name().to_string_lossy().starts_with(&stem) {
                        let _ = fs::remove_file(t.path());
                    }
                }
            }
        }
        // Prepared files are keyed by a hash we cannot reverse; clear them all.
        // They are rebuilt on demand.
        if removed > 0 {
            for p in fs::read_dir(self.root.join("prepared"))?.flatten() {
                let _ = fs::remove_file(p.path());
            }
        }
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbImage};

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, image::Rgb([200, 200, 200])))
            .write_to(&mut buf, ImageFormat::Png)
            .unwrap();
        buf.into_inner()
    }

    #[test]
    fn import_never_modifies_the_original() {
        let user = tempfile::tempdir().unwrap();
        let app = tempfile::tempdir().unwrap();
        let src = user.path().join("ဓမ္မ page.png");
        fs::write(&src, png_bytes(30, 20)).unwrap();
        let before = fs::read(&src).unwrap();
        let mtime = fs::metadata(&src).unwrap().modified().unwrap();

        let st = Storage::new(app.path()).unwrap();
        let img = st.import_file(&src).unwrap();
        st.prepared(&img.file, &PrepSettings::enhance()).unwrap();
        st.thumbnail(&img.file, 64).unwrap();

        assert_eq!(fs::read(&src).unwrap(), before);
        assert_eq!(fs::metadata(&src).unwrap().modified().unwrap(), mtime);
        assert_eq!((img.width, img.height), (30, 20));
        assert_eq!(fs::read(st.image_path(&img.file)).unwrap(), before);
    }

    #[test]
    fn concurrent_builds_of_the_same_cache_file_all_succeed() {
        let app = tempfile::tempdir().unwrap();
        let st = std::sync::Arc::new(Storage::new(app.path()).unwrap());
        let img = st.import_bytes(&png_bytes(400, 300)).unwrap();
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (st, f) = (st.clone(), img.file.clone());
                std::thread::spawn(move || {
                    st.thumbnail(&f, 64)?;
                    st.prepared(&f, &PrepSettings::enhance())
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
    }

    #[test]
    fn strips_overlap_and_cover_the_page() {
        let app = tempfile::tempdir().unwrap();
        let st = Storage::new(app.path()).unwrap();
        let img = st.import_bytes(&png_bytes(300, 1200)).unwrap();
        let prepared = st.prepared(&img.file, &PrepSettings::none()).unwrap();
        let s = st.strips(&prepared, 3).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].1, s[2].2), (0.0, 1.0));
        assert!(s[1].1 < s[0].2);
        let (w, h) = image::image_dimensions(&s[1].0).unwrap();
        assert_eq!(w, 300);
        assert!(h > 400 && h < 600);
        // Same tiles setting or not, the prepared image is the same file.
        let tiled = PrepSettings {
            tiles: 3,
            ..PrepSettings::none()
        };
        assert_eq!(st.prepared(&img.file, &tiled).unwrap(), prepared);
    }

    #[test]
    fn same_bytes_are_stored_once() {
        let app = tempfile::tempdir().unwrap();
        let st = Storage::new(app.path()).unwrap();
        let a = st.import_bytes(&png_bytes(10, 10)).unwrap();
        let b = st.import_bytes(&png_bytes(10, 10)).unwrap();
        assert_eq!(a.file, b.file);
        assert_eq!(fs::read_dir(app.path().join("images")).unwrap().count(), 1);
    }

    #[test]
    fn rejects_heic_pdf_and_junk_with_clear_messages() {
        let app = tempfile::tempdir().unwrap();
        let st = Storage::new(app.path()).unwrap();
        let heic = [&[0, 0, 0, 24][..], b"ftypheic", &[0; 16]].concat();
        assert!(st
            .import_bytes(&heic)
            .unwrap_err()
            .to_string()
            .contains("HEIC"));
        assert!(st
            .import_bytes(b"%PDF-1.7 ...")
            .unwrap_err()
            .to_string()
            .contains("PDF"));
        assert!(st.import_bytes(b"hello").is_err());
    }

    #[test]
    fn garbage_collection_keeps_referenced_images() {
        let app = tempfile::tempdir().unwrap();
        let st = Storage::new(app.path()).unwrap();
        let keep = st.import_bytes(&png_bytes(10, 10)).unwrap();
        let drop = st.import_bytes(&png_bytes(11, 10)).unwrap();
        let refs = [keep.file.clone()].into_iter().collect();
        assert_eq!(st.collect_garbage(&refs).unwrap(), 1);
        assert!(st.image_path(&keep.file).exists());
        assert!(!st.image_path(&drop.file).exists());
    }
}
