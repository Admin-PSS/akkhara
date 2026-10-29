//! Operations used by the Tauri commands, kept free of Tauri so they can be
//! tested directly.

use image::GenericImageView;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::db::{Current, Db, NewPart, NewVersion, Version, VersionMeta};
use crate::error::{msg, Result};
use crate::normalize::{normalize_blocks, Level};
use crate::storage::Storage;
use crate::transcript::Block;

#[derive(Debug, Clone, Deserialize)]
pub struct BlockEdit {
    pub id: String,
    pub text: String,
}

/// Save the user's edits as a new "edit" version on top of `base_version_id`.
/// Only invisible canonicalization is applied to typed text. Uncertainty
/// marks on changed blocks are dropped (their offsets no longer apply).
pub fn save_edit(
    db: &Db,
    page_id: i64,
    base_version_id: i64,
    edits: &[BlockEdit],
) -> Result<Version> {
    let base = db.version(base_version_id)?;
    if base.page_id != page_id {
        return Err(msg("That version belongs to another page."));
    }
    let by_id: HashMap<&str, &str> = edits
        .iter()
        .map(|e| (e.id.as_str(), e.text.as_str()))
        .collect();
    let mut blocks = base.blocks.clone();
    let mut changed = false;
    for b in &mut blocks {
        if let Some(t) = by_id.get(b.id.as_str()) {
            if *t != b.text {
                b.text = (*t).to_string();
                b.uncertain.clear();
                b.illegible = false;
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(base);
    }
    let n = normalize_blocks(&blocks, Level::Canonical);
    let meta = VersionMeta {
        page_language: base.meta.page_language.clone(),
        script_encoding_seen: base.meta.script_encoding_seen.clone(),
        notes: base.meta.notes.clone(),
        changes: n.changes,
        warnings: n.warnings,
        ..Default::default()
    };
    db.insert_version(&NewVersion {
        page_id,
        stage: "edit",
        run_id: None,
        blocks: &n.blocks,
        meta: &meta,
        parent: Some(base.id),
        current: Current::Always,
    })
}

pub fn page_text(db: &Db, page_id: i64) -> Result<String> {
    Ok(db
        .current_version(page_id)?
        .map(|v| crate::transcript::blocks_to_text(&v.blocks))
        .unwrap_or_default())
}

/// What an export or copy contains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Transcript,
    /// The latest translation in this direction ("my-en" / "en-my").
    Translation(String),
    /// Each source block followed by its translation (parallel text).
    Both(String),
}

impl Content {
    pub fn parse(content: &str, direction: &str) -> Result<Self> {
        if !crate::translate::DIRECTIONS.contains(&direction) && content != "transcript" {
            return Err(msg(format!("unknown direction {direction}")));
        }
        match content {
            "transcript" => Ok(Content::Transcript),
            "translation" => Ok(Content::Translation(direction.into())),
            "both" => Ok(Content::Both(direction.into())),
            _ => Err(msg(format!("unknown content {content}"))),
        }
    }
}

/// Blocks of one page for export. Translated blocks take the kind (heading,
/// list item…) of their source block. Pages without the requested text are
/// empty.
pub fn page_blocks(db: &Db, page_id: i64, content: &Content) -> Result<Vec<Block>> {
    let Some(source) = db.current_version(page_id)? else {
        return Ok(vec![]);
    };
    let direction = match content {
        Content::Transcript => return Ok(source.blocks),
        Content::Translation(d) | Content::Both(d) => d,
    };
    let Some(t) = db.latest_translation(page_id, direction)? else {
        return Ok(if matches!(content, Content::Both(_)) {
            source.blocks
        } else {
            vec![]
        });
    };
    let by_id: std::collections::HashMap<&str, &str> = t
        .blocks
        .iter()
        .map(|b| (b.id.as_str(), b.text.as_str()))
        .collect();
    let mut out = Vec::new();
    for b in &source.blocks {
        let tr = by_id.get(b.id.as_str()).copied().unwrap_or("");
        if matches!(content, Content::Both(_)) {
            out.push(b.clone());
            if !tr.is_empty() {
                let mut tb = Block::text_only(&format!("{}-t", b.id), tr);
                tb.kind = b.kind;
                out.push(tb);
            }
        } else {
            let mut tb = b.clone();
            tb.text = tr.to_string();
            tb.uncertain.clear();
            out.push(tb);
        }
    }
    Ok(out)
}

/// All pages in order. With `page_breaks`, pages are separated by a form
/// feed (Word and most editors treat it as a page break).
pub fn project_text(
    db: &Db,
    project_id: i64,
    page_breaks: bool,
    content: &Content,
) -> Result<String> {
    let mut parts = Vec::new();
    for p in db.list_pages(project_id)? {
        let t = crate::transcript::blocks_to_text(&page_blocks(db, p.id, content)?);
        if !t.trim().is_empty() {
            parts.push(t);
        }
    }
    Ok(parts.join(if page_breaks { "\n\u{000C}\n" } else { "\n\n" }))
}

/// One page for the PDF and EPUB exports: its image (rotation,
/// straightening and crop applied, no enhancement; cleaned when `clean`),
/// the current transcript, and the languages the transcription saw.
fn export_page(
    db: &Db,
    storage: &crate::storage::Storage,
    p: &crate::db::Page,
    clean: bool,
) -> Result<(crate::searchable::PageInput, Vec<String>)> {
    let image = if clean {
        image::open(storage.cleaned(&p.image_file, &p.prep)?)?
    } else {
        crate::prep::apply(
            crate::prep::load_oriented(&storage.image_path(&p.image_file))?,
            &p.prep.geometry(),
        )
    };
    let (blocks, seen) = db
        .current_version(p.id)?
        .map(|v| (v.blocks, v.meta.page_language))
        .unwrap_or_default();
    Ok((crate::searchable::PageInput { image, blocks }, seen))
}

/// Searchable PDF of the whole project: each page image (as in
/// `export_page`) with the current transcript as invisible text. Pages are
/// loaded one at a time; `progress(done, total)` after each.
pub fn export_pdf(
    db: &Db,
    storage: &crate::storage::Storage,
    pdfium: &pdfium_render::prelude::Pdfium,
    project_id: i64,
    path: &Path,
    clean: bool,
    progress: &dyn Fn(usize, usize),
) -> Result<()> {
    guard_target(db, path)?;
    let pages = db.list_pages(project_id)?;
    if pages.is_empty() {
        return Err(msg("This project has no pages."));
    }
    let total = pages.len();
    let inputs = pages
        .iter()
        .map(|p| export_page(db, storage, p, clean).map(|(input, _)| input));
    let bytes = crate::searchable::build(pdfium, inputs, |n| progress(n, total))?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Fixed-layout EPUB of the whole project: each page image (as in
/// `export_page`), at its own size, with the current transcript as
/// transparent, selectable text. Pages are loaded one at a time;
/// `progress(done, total)` after each.
pub fn export_epub(
    db: &Db,
    storage: &crate::storage::Storage,
    project_id: i64,
    path: &Path,
    clean: bool,
    progress: &dyn Fn(usize, usize),
) -> Result<()> {
    guard_target(db, path)?;
    let pages = db.list_pages(project_id)?;
    let total = pages.len();
    let modified = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let bytes = crate::epub::build(
        &db.project_name(project_id)?,
        &modified,
        pages.iter().map(|p| export_page(db, storage, p, clean)),
        |n| progress(n, total),
    )?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// The user edits a translation: a new translation row marked edited
/// (kept on later runs for the same source text).
pub fn save_translation(
    db: &Db,
    page_id: i64,
    direction: &str,
    edits: &[BlockEdit],
) -> Result<crate::db::Translation> {
    let base = db
        .latest_translation(page_id, direction)?
        .ok_or_else(|| msg("There is no translation to edit yet."))?;
    let by_id: HashMap<&str, &str> = edits
        .iter()
        .map(|e| (e.id.as_str(), e.text.as_str()))
        .collect();
    let mut blocks = base.blocks.clone();
    for b in &mut blocks {
        if let Some(t) = by_id.get(b.id.as_str()) {
            b.text = (*t).to_string();
        }
    }
    let missing: Vec<String> = base
        .missing
        .iter()
        .filter(|m| !by_id.get(m.as_str()).is_some_and(|t| !t.trim().is_empty()))
        .cloned()
        .collect();
    db.insert_translation(&crate::db::NewTranslation {
        page_id,
        run_id: None,
        direction,
        register: &base.register,
        source_version_id: base.source_version_id,
        blocks: &blocks,
        missing: &missing,
        edited: true,
        notes: &base.notes,
    })
}

/// Exports never overwrite a file the user imported from.
fn guard_target(db: &Db, path: &Path) -> Result<()> {
    if path.exists() {
        let target = std::fs::canonicalize(path)?;
        for src in db.source_paths()? {
            if std::fs::canonicalize(&src).is_ok_and(|s| s == target) {
                return Err(msg(
                    "That file is one of your original files; choose another name.",
                ));
            }
        }
    }
    Ok(())
}

/// Write the project as UTF-8 text to a path the user chose. `zawgyi`
/// writes a Zawgyi copy for legacy systems (Unicode stays the source).
pub fn export_txt(
    db: &Db,
    project_id: i64,
    path: &Path,
    page_breaks: bool,
    zawgyi: bool,
    content: &Content,
) -> Result<()> {
    guard_target(db, path)?;
    let mut text = project_text(db, project_id, page_breaks, content)?;
    if zawgyi {
        text = crate::zawgyi::unicode_to_zawgyi(&text);
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    std::fs::write(path, text)?;
    Ok(())
}

/// Write the project as .docx: one section per page, headings preserved,
/// Burmese runs in `font`.
pub fn export_docx(
    db: &Db,
    project_id: i64,
    path: &Path,
    page_breaks: bool,
    font: &str,
    content: &Content,
) -> Result<()> {
    guard_target(db, path)?;
    let mut pages = Vec::new();
    for p in db.list_pages(project_id)? {
        let blocks = page_blocks(db, p.id, content)?;
        if !blocks.is_empty() {
            pages.push(blocks);
        }
    }
    let bytes = crate::docx::build(&db.project_name(project_id)?, &pages, font, page_breaks)?;
    std::fs::write(path, bytes)?;
    Ok(())
}

// ---- page layout: rotation and two-page scans

/// One row of the page layout review grid.
#[derive(Debug, Clone, Serialize)]
pub struct LayoutRow {
    pub page_id: i64,
    /// Rotation set in Prepare now.
    pub rotate: u16,
    /// Rotation to start from: the AI's if it has checked, else the current.
    pub proposed_rotate: u16,
    /// Wide enough to be a two-page spread (after `proposed_rotate`).
    pub kind: crate::layout::Kind,
    /// Proposed cut after `proposed_rotate`, fraction of the width.
    pub cut: f64,
    pub ai: Option<crate::layout_ai::AiLayout>,
    /// Transcribed or queued: shown, but never turned or cut here.
    pub has_work: bool,
    /// Already cut from a scan: left | right | front.
    pub origin_part: Option<String>,
}

/// The page image as stored, turned `rotate` degrees clockwise.
fn turned(st: &Storage, image_file: &str, rotate: u16) -> Result<image::DynamicImage> {
    let img = crate::prep::load_oriented(&st.image_path(image_file))?;
    Ok(crate::layout::rotate(&img, rotate))
}

/// The spine finder's guess for a page turned `rotate` degrees, cached.
pub fn layout_guess(
    db: &Db,
    st: &Storage,
    image_file: &str,
    rotate: u16,
) -> Result<crate::layout::Guess> {
    if let Some(g) = db.layout_guess(image_file, rotate)? {
        return Ok(g);
    }
    let g = crate::layout::guess(&turned(st, image_file, rotate)?);
    db.set_layout_guess(image_file, rotate, &g)?;
    Ok(g)
}

/// Every page with its proposed rotation and cut, computed on all cores.
/// `progress(done, total)` is called as pages finish.
/// `f` for every page, on a few threads, in page order;
/// `progress(done, total)` after each page.
fn per_page<T: Send>(
    pages: &[crate::db::Page],
    f: &(dyn Fn(&crate::db::Page) -> Result<T> + Sync),
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Vec<Result<T>> {
    let total = pages.len();
    let done = std::sync::atomic::AtomicUsize::new(0);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<std::sync::Mutex<Option<Result<T>>>> =
        pages.iter().map(|_| std::sync::Mutex::new(None)).collect();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 8));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(p) = pages.get(i) else { break };
                *out[i].lock().unwrap_or_else(|e| e.into_inner()) = Some(f(p));
                let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                progress(n, total);
            });
        }
    });
    out.into_iter()
        .map(|r| {
            r.into_inner()
                .unwrap_or_else(|e| e.into_inner())
                .unwrap_or_else(|| Err(msg("not checked")))
        })
        .collect()
}

pub fn layout_rows(
    db: &Db,
    st: &Storage,
    project_id: i64,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<Vec<LayoutRow>> {
    let pages = db.list_pages(project_id)?;
    let row = |p: &crate::db::Page| {
        let ai = db.layout_ai(&p.image_file)?;
        let proposed = ai.as_ref().map_or(p.prep.rotate, |a| a.rotate);
        let g = layout_guess(db, st, &p.image_file, proposed)?;
        Ok(LayoutRow {
            page_id: p.id,
            rotate: p.prep.rotate,
            proposed_rotate: proposed,
            kind: g.kind,
            cut: g.cut,
            ai,
            has_work: db.page_has_work(p.id)?,
            origin_part: p.origin_part.clone(),
        })
    };
    per_page(&pages, &row, progress).into_iter().collect()
}

/// The turn that straightens a page as it is now rotated (`None`: no lines
/// of text found). Its current straightening and crop are not used.
pub fn detect_deskew(st: &Storage, p: &crate::db::Page) -> Result<Option<f32>> {
    let img = crate::prep::apply(
        crate::prep::load_oriented(&st.image_path(&p.image_file))?,
        &crate::prep::PrepSettings {
            rotate: p.prep.rotate,
            ..crate::prep::PrepSettings::none()
        },
    );
    Ok(crate::deskew::detect(&img))
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct StraightenReport {
    pub checked: usize,
    /// Pages given a new straightening turn.
    pub turned: usize,
    /// Pages that already had a turn (set by hand or before): left alone.
    pub kept: usize,
    /// Pages without lines of text to go by (pictures, blank pages).
    pub no_lines: usize,
    /// The largest turn given, in degrees.
    pub largest: f32,
    pub errors: Vec<String>,
}

/// Straighten every page of the project that has no straightening turn yet.
/// Only the Prepare settings change: the stored images are not touched, and
/// a turn can be changed or reset on the page.
pub fn straighten(
    db: &Db,
    st: &Storage,
    project_id: i64,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<StraightenReport> {
    let pages = db.list_pages(project_id)?;
    let found = per_page(
        &pages,
        &|p| {
            if p.prep.deskew != 0.0 {
                return Ok(None);
            }
            detect_deskew(st, p).map(Some)
        },
        progress,
    );
    let mut r = StraightenReport {
        checked: pages.len(),
        ..Default::default()
    };
    for (p, f) in pages.iter().zip(found) {
        match f {
            Ok(None) => r.kept += 1,
            Ok(Some(None)) => r.no_lines += 1,
            Ok(Some(Some(turn))) if turn != 0.0 => {
                db.set_page_prep(
                    p.id,
                    &crate::prep::PrepSettings {
                        deskew: turn,
                        ..p.prep.clone()
                    },
                )?;
                r.turned += 1;
                r.largest = r.largest.max(turn.abs());
            }
            Ok(Some(Some(_))) => {}
            Err(e) => r.errors.push(format!("{}: {e}", p.source_name)),
        }
    }
    Ok(r)
}

/// What to do with one page: turn it to `rotate`, and cut it unless
/// `action` is None.
#[derive(Debug, Clone, Deserialize)]
pub struct LayoutItem {
    pub page_id: i64,
    pub rotate: u16,
    pub action: Option<crate::layout::Action>,
    pub cut: f64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct LayoutReport {
    /// Scans that were cut.
    pub split: usize,
    /// Pages added in their place.
    pub added: usize,
    /// Pages whose rotation changed (and were not cut).
    pub rotated: usize,
    pub errors: Vec<String>,
}

/// Turn and cut pages. A cut page's halves are stored upright (the turn is
/// in their pixels, rotation 0); an uncut page gets the rotation in Prepare.
/// Each page is done on its own, so one failure does not stop the rest.
pub fn apply_layout(db: &Db, st: &Storage, items: &[LayoutItem]) -> Result<LayoutReport> {
    let mut report = LayoutReport::default();
    for it in items {
        let r = (|| -> Result<Option<usize>> {
            if ![0, 90, 180, 270].contains(&it.rotate) {
                return Err(msg("rotation must be 0, 90, 180 or 270"));
            }
            let page = db.page(it.page_id)?;
            if db.page_has_work(page.id)? {
                return Err(msg(
                    "This page already has a transcription, so it is not changed.",
                ));
            }
            // The crop box was drawn on the page as it was; it does not
            // apply after turning or cutting.
            let Some(action) = it.action else {
                if it.rotate != page.prep.rotate {
                    db.set_page_prep(
                        page.id,
                        &crate::prep::PrepSettings {
                            rotate: it.rotate,
                            crop: None,
                            ..page.prep.clone()
                        },
                    )?;
                    return Ok(None);
                }
                return Ok(Some(0));
            };
            let img = turned(st, &page.image_file, it.rotate)?;
            let mut stored = Vec::new();
            for (part, half) in &crate::layout::cut(&img, it.cut, action) {
                let mut png = std::io::Cursor::new(Vec::new());
                half.write_to(&mut png, image::ImageFormat::Png)?;
                stored.push((*part, st.import_bytes(png.get_ref())?));
            }
            let parts: Vec<NewPart> = stored
                .iter()
                .map(|(part, img)| NewPart {
                    image: img,
                    part: part.as_str(),
                    name: format!("{} ({})", page.source_name, part.as_str()),
                })
                .collect();
            let prep = crate::prep::PrepSettings {
                rotate: 0,
                crop: None,
                ..page.prep.clone()
            };
            Ok(Some(db.split_page(page.id, &parts, &prep)?.len()))
        })();
        match r {
            Ok(None) => report.rotated += 1,
            Ok(Some(0)) => {}
            Ok(Some(n)) => {
                report.split += 1;
                report.added += n;
            }
            Err(e) => report.errors.push(format!("page {}: {e}", it.page_id)),
        }
    }
    Ok(report)
}

/// Put the pages cut from one scan back together as the scan.
pub fn unsplit(db: &Db, st: &Storage, page_id: i64) -> Result<i64> {
    let origin = db
        .split_origin(page_id)?
        .ok_or_else(|| msg("This page was not cut from a scan."))?;
    let (w, h) = crate::prep::load_oriented(&st.image_path(&origin))?.dimensions();
    db.merge_split(page_id, w, h)
}

/// Run the AI layout check on these pages, `BATCH` at a time, saving each
/// answer as it comes. `progress(done, total)` after every batch. Pages with
/// a transcription are skipped (they are not changed here anyway).
pub fn layout_ai_check(
    db: &Db,
    st: &Storage,
    req: &crate::layout_ai::CheckRequest,
    page_ids: &[i64],
    cancel: &std::sync::atomic::AtomicBool,
    progress: &dyn Fn(usize, usize),
) -> Result<(usize, Vec<String>)> {
    let mut pages = Vec::new();
    for &id in page_ids {
        if !db.page_has_work(id)? {
            pages.push(db.page(id)?);
        }
    }
    let total = pages.len();
    let (mut checked, mut errors) = (0, Vec::new());
    progress(0, total);
    for (bi, chunk) in pages.chunks(crate::layout_ai::BATCH).enumerate() {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        let imgs = chunk
            .iter()
            .map(|p| crate::prep::load_oriented(&st.image_path(&p.image_file)))
            .collect::<Result<Vec<_>>>()?;
        match crate::layout_ai::check_batch(req, &imgs, bi * crate::layout_ai::BATCH, cancel) {
            Ok(out) => {
                for (p, r) in chunk.iter().zip(out) {
                    match r {
                        Ok(a) => {
                            db.set_layout_ai(&p.image_file, &a)?;
                            checked += 1;
                        }
                        Err(e) => errors.push(format!("{}: {e}", p.source_name)),
                    }
                }
            }
            Err(crate::providers::RunError::Cancelled) => break,
            Err(e) => errors.push(format!(
                "pages {}–{}: {e}",
                chunk[0].ordinal,
                chunk[chunk.len() - 1].ordinal
            )),
        }
        progress(((bi + 1) * crate::layout_ai::BATCH).min(total), total);
    }
    Ok((checked, errors))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prep::PrepSettings;
    use crate::storage::StoredImage;
    use crate::transcript::{Block, Uncertain};

    fn setup() -> (Db, i64, i64, Version) {
        let db = Db::open_in_memory().unwrap();
        let project = db.create_project("t").unwrap();
        let img = StoredImage {
            hash: "h".into(),
            file: "h.png".into(),
            width: 1,
            height: 1,
        };
        let page = db
            .add_page(
                project,
                &img,
                Some("C:/nowhere/a.png"),
                "a.png",
                &PrepSettings::enhance(),
            )
            .unwrap();
        let mut b1 = Block::text_only("b1", "ဗုဒ္ဓံ သရဏံ");
        b1.uncertain.push(Uncertain {
            start: 0,
            end: 1,
            alternatives: vec![],
            utf16: None,
        });
        let b2 = Block::text_only("b2", "ဓမ္မံ သရဏံ");
        let v = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &[b1, b2],
                meta: &VersionMeta::default(),
                parent: None,
                current: Current::IfNotEdited,
            })
            .unwrap();
        (db, project, page, v)
    }

    #[test]
    fn edit_creates_new_current_version_and_keeps_base() {
        let (db, _, page, base) = setup();
        let v = save_edit(
            &db,
            page,
            base.id,
            &[BlockEdit {
                id: "b1".into(),
                text: "ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။".into(),
            }],
        )
        .unwrap();
        assert_eq!(v.stage, "edit");
        assert!(v.is_current);
        assert_eq!(v.parent_version_id, Some(base.id));
        assert!(v.blocks[0].uncertain.is_empty());
        assert_eq!(v.blocks[1].text, "ဓမ္မံ သရဏံ");
        assert_eq!(db.version(base.id).unwrap().blocks[0].text, "ဗုဒ္ဓံ သရဏံ");
    }

    #[test]
    fn edit_applies_only_invisible_normalization() {
        let (db, _, page, base) = setup();
        // Zero-width space removed; the look-alike "ဝ၉" and "းး" are kept as typed.
        let v = save_edit(
            &db,
            page,
            base.id,
            &[BlockEdit {
                id: "b2".into(),
                text: "ဝ၉\u{200B} စကားး".into(),
            }],
        )
        .unwrap();
        assert_eq!(v.blocks[1].text, "ဝ၉ စကားး");
        assert!(v.meta.changes.iter().all(|c| !c.visible));
    }

    #[test]
    fn unchanged_edit_creates_nothing() {
        let (db, _, page, base) = setup();
        let v = save_edit(
            &db,
            page,
            base.id,
            &[BlockEdit {
                id: "b1".into(),
                text: "ဗုဒ္ဓံ သရဏံ".into(),
            }],
        )
        .unwrap();
        assert_eq!(v.id, base.id);
        assert_eq!(db.list_versions(page).unwrap().len(), 1);
    }

    #[test]
    fn translation_content_and_edits() {
        let (db, project, page, base) = setup();
        assert!(Content::parse("translation", "xx-yy").is_err());
        let tr = |d| Content::parse("translation", d).unwrap();
        assert_eq!(
            project_text(&db, project, false, &tr("my-en")).unwrap(),
            "",
            "no translation yet"
        );
        let blocks = vec![
            crate::db::TBlock {
                id: "b1".into(),
                text: "I go for refuge to the Buddha.".into(),
            },
            crate::db::TBlock {
                id: "b2".into(),
                text: String::new(),
            },
        ];
        db.insert_translation(&crate::db::NewTranslation {
            page_id: page,
            run_id: None,
            direction: "my-en",
            register: "plain",
            source_version_id: Some(base.id),
            blocks: &blocks,
            missing: &["b2".to_string()],
            edited: false,
            notes: "",
        })
        .unwrap();
        assert_eq!(
            project_text(&db, project, false, &tr("my-en")).unwrap(),
            "I go for refuge to the Buddha.\n"
        );
        let both = project_text(
            &db,
            project,
            false,
            &Content::parse("both", "my-en").unwrap(),
        )
        .unwrap();
        assert_eq!(both, "ဗုဒ္ဓံ သရဏံ\nI go for refuge to the Buddha.\nဓမ္မံ သရဏံ");

        let t = save_translation(
            &db,
            page,
            "my-en",
            &[BlockEdit {
                id: "b2".into(),
                text: "I go for refuge to the Dhamma.".into(),
            }],
        )
        .unwrap();
        assert!(t.edited);
        assert!(t.missing.is_empty(), "filled by hand");
        assert_eq!(
            db.latest_translation(page, "my-en")
                .unwrap()
                .unwrap()
                .blocks[1]
                .text,
            "I go for refuge to the Dhamma."
        );
    }

    #[test]
    fn export_writes_utf8_and_refuses_originals() {
        let (db, project, _, _) = setup();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.txt");
        export_txt(&db, project, &out, false, false, &Content::Transcript).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "ဗုဒ္ဓံ သရဏံ\nဓမ္မံ သရဏံ\n");

        // Pretend the user imported this very file, then try to export over it.
        let orig = dir.path().join("orig.png");
        std::fs::write(&orig, b"img").unwrap();
        let img = StoredImage {
            hash: "o".into(),
            file: "o.png".into(),
            width: 1,
            height: 1,
        };
        db.add_page(
            project,
            &img,
            Some(orig.to_str().unwrap()),
            "orig.png",
            &PrepSettings::none(),
        )
        .unwrap();
        assert!(export_txt(&db, project, &orig, false, false, &Content::Transcript).is_err());
        assert!(export_docx(&db, project, &orig, false, "Padauk", &Content::Transcript).is_err());
        assert_eq!(std::fs::read(&orig).unwrap(), b"img");

        // Zawgyi copy round-trips back to the same Unicode text.
        let zg = dir.path().join("zg.txt");
        export_txt(&db, project, &zg, false, true, &Content::Transcript).unwrap();
        let back = crate::zawgyi::zawgyi_to_unicode(&std::fs::read_to_string(&zg).unwrap());
        assert_eq!(back, "ဗုဒ္ဓံ သရဏံ\nဓမ္မံ သရဏံ\n");
        let docx = dir.path().join("out.docx");
        export_docx(
            &db,
            project,
            &docx,
            true,
            "Noto Sans Myanmar",
            &Content::Transcript,
        )
        .unwrap();
        assert_eq!(&std::fs::read(&docx).unwrap()[..2], b"PK");
        assert_eq!(std::fs::read(&orig).unwrap(), b"img");
    }

    /// A project with pages: narrow, a 1000x600 spread with a fold at 45%, narrow.
    fn split_setup() -> (tempfile::TempDir, Db, Storage, i64, [i64; 3]) {
        let dir = tempfile::tempdir().unwrap();
        let st = Storage::new(dir.path()).unwrap();
        let db = Db::open_in_memory().unwrap();
        let project = db.create_project("ဗုဒ္ဓ").unwrap();
        let png = |w: u32, h: u32, fold: Option<u32>, shade: u8| {
            let mut img = image::GrayImage::from_pixel(w, h, image::Luma([230 - shade]));
            if let Some(fx) = fold {
                for y in 0..h {
                    img.put_pixel(fx, y, image::Luma([40]));
                }
            }
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::ImageLuma8(img)
                .write_to(&mut out, image::ImageFormat::Png)
                .unwrap();
            out.into_inner()
        };
        let mut ids = [0; 3];
        for (i, bytes) in [
            png(400, 600, None, 0),
            png(1000, 600, Some(450), 0),
            png(400, 600, None, 5),
        ]
        .iter()
        .enumerate()
        {
            let img = st.import_bytes(bytes).unwrap();
            ids[i] = db
                .add_page(
                    project,
                    &img,
                    None,
                    &format!("ဓမ္မ — p. {}", i + 1),
                    &PrepSettings::enhance(),
                )
                .unwrap();
        }
        (dir, db, st, project, ids)
    }

    #[test]
    fn layout_rows_propose_the_spread_and_its_fold() {
        let (_d, db, st, project, ids) = split_setup();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let rows = layout_rows(&db, &st, project, &|_, total| {
            assert_eq!(total, 3);
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        })
        .unwrap();
        assert_eq!(calls.into_inner(), 3);
        assert_eq!(rows.iter().map(|r| r.page_id).collect::<Vec<_>>(), ids);
        assert_eq!(rows[1].kind, crate::layout::Kind::Spread);
        assert!((rows[1].cut - 0.45).abs() < 0.005, "{}", rows[1].cut);
        assert_eq!(rows[0].kind, crate::layout::Kind::Single);
        // Second call is served from the cache.
        assert_eq!(
            db.layout_guess(&db.page(ids[1]).unwrap().image_file, 0)
                .unwrap()
                .unwrap()
                .kind,
            crate::layout::Kind::Spread
        );
    }

    #[test]
    fn split_keeps_page_order_and_can_be_undone() {
        let (_d, db, st, project, ids) = split_setup();
        let scan = db.page(ids[1]).unwrap().image_file;
        let r = apply_layout(
            &db,
            &st,
            &[LayoutItem {
                page_id: ids[1],
                rotate: 0,
                action: Some(crate::layout::Action::Split),
                cut: 0.45,
            }],
        )
        .unwrap();
        assert_eq!((r.split, r.added, r.errors.len()), (1, 2, 0));
        let pages = db.list_pages(project).unwrap();
        let view: Vec<_> = pages
            .iter()
            .map(|p| {
                (
                    p.ordinal,
                    p.source_name.as_str(),
                    p.width,
                    p.origin_part.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                (1, "ဓမ္မ — p. 1", 400, None),
                (2, "ဓမ္မ — p. 2 (left)", 450, Some("left")),
                (3, "ဓမ္မ — p. 2 (right)", 550, Some("right")),
                (4, "ဓမ္မ — p. 3", 400, None),
            ]
        );
        // Halves keep the page's prep (minus the crop) and are real stored images.
        assert_eq!(pages[1].prep, PrepSettings::enhance());
        assert!(st.image_path(&pages[2].image_file).exists());
        // The scan stays referenced, so garbage collection keeps it for undo.
        assert!(db.referenced_images().unwrap().contains(&scan));

        let back = unsplit(&db, &st, pages[2].id).unwrap();
        let pages = db.list_pages(project).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(
            (pages[1].id, pages[1].image_file.as_str()),
            (back, scan.as_str())
        );
        assert_eq!(
            (pages[1].ordinal, pages[1].width, pages[1].height),
            (2, 1000, 600)
        );
        assert_eq!(pages[1].source_name, "ဓမ္မ — p. 2");
        assert_eq!(pages[2].ordinal, 3);
    }

    #[test]
    fn front_cover_keeps_only_the_right_part() {
        let (_d, db, st, project, ids) = split_setup();
        apply_layout(
            &db,
            &st,
            &[LayoutItem {
                page_id: ids[1],
                rotate: 0,
                action: Some(crate::layout::Action::FrontCover),
                cut: 0.6,
            }],
        )
        .unwrap();
        let pages = db.list_pages(project).unwrap();
        assert_eq!(pages.len(), 3);
        assert_eq!(
            (pages[1].width, pages[1].origin_part.as_deref()),
            (400, Some("front"))
        );
        assert_eq!(pages[2].ordinal, 3);
    }

    #[test]
    fn pages_with_text_are_never_cut_or_merged() {
        let (_d, db, st, project, ids) = split_setup();
        db.insert_version(&NewVersion {
            page_id: ids[1],
            stage: "edit",
            run_id: None,
            blocks: &[Block::text_only("b1", "သဒ္ဓါ")],
            meta: &VersionMeta::default(),
            parent: None,
            current: Current::Always,
        })
        .unwrap();
        let item = |id| LayoutItem {
            page_id: id,
            rotate: 0,
            action: Some(crate::layout::Action::Split),
            cut: 0.5,
        };
        let r = apply_layout(&db, &st, &[item(ids[1]), item(ids[0])]).unwrap();
        // The page with text is skipped with a reason; the other one is split.
        assert_eq!((r.split, r.errors.len()), (1, 1));
        assert!(r.errors[0].contains("transcription"), "{:?}", r.errors);
        assert_eq!(
            db.current_version(ids[1]).unwrap().unwrap().blocks[0].text,
            "သဒ္ဓါ"
        );

        // A half that gets text keeps the split in place.
        let half = db.list_pages(project).unwrap()[0].id;
        db.insert_version(&NewVersion {
            page_id: half,
            stage: "edit",
            run_id: None,
            blocks: &[Block::text_only("b1", "ကျွန်ုပ်")],
            meta: &VersionMeta::default(),
            parent: None,
            current: Current::Always,
        })
        .unwrap();
        assert!(unsplit(&db, &st, half).is_err());
        assert_eq!(db.list_pages(project).unwrap().len(), 4);
        // Turning a page with text is refused too.
        let r = apply_layout(
            &db,
            &st,
            &[LayoutItem {
                page_id: half,
                rotate: 90,
                action: None,
                cut: 0.5,
            }],
        )
        .unwrap();
        assert_eq!((r.rotated, r.errors.len()), (0, 1));
        assert_eq!(db.page(half).unwrap().prep.rotate, 0);
    }

    #[test]
    fn straighten_sets_a_turn_on_tilted_pages_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let st = Storage::new(dir.path()).unwrap();
        let db = Db::open_in_memory().unwrap();
        let project = db.create_project("ဗုဒ္ဓ").unwrap();
        let png = |img: image::DynamicImage| {
            let mut out = std::io::Cursor::new(Vec::new());
            img.write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let tilted = crate::deskew::rotate(crate::deskew::lined_page(600, 800), 2.0);
        let pages = [
            (png(tilted.clone()), 0),
            // Stored sideways, turned upright in Prepare.
            (png(tilted.rotate90()), 270),
            (
                png(image::DynamicImage::ImageLuma8(
                    image::GrayImage::from_pixel(600, 800, image::Luma([240])),
                )),
                0,
            ),
        ];
        let mut ids = Vec::new();
        for (i, (bytes, rotate)) in pages.iter().enumerate() {
            let img = st.import_bytes(bytes).unwrap();
            let prep = PrepSettings {
                rotate: *rotate,
                ..PrepSettings::enhance()
            };
            ids.push(
                db.add_page(project, &img, None, &format!("ဓမ္မ {i}"), &prep)
                    .unwrap(),
            );
        }
        let r = straighten(&db, &st, project, &|_, _| {}).unwrap();
        assert_eq!((r.checked, r.turned, r.no_lines, r.kept), (3, 2, 1, 0));
        for id in &ids[..2] {
            let p = db.page(*id).unwrap();
            assert!((p.prep.deskew + 2.0).abs() < 0.15, "{}", p.prep.deskew);
            assert!(p.prep.grayscale, "other prep settings are kept");
        }
        assert_eq!(db.page(ids[2]).unwrap().prep.deskew, 0.0);
        // A turn set by hand (or before) is kept.
        let p = db.page(ids[0]).unwrap();
        db.set_page_prep(
            p.id,
            &PrepSettings {
                deskew: -1.0,
                ..p.prep
            },
        )
        .unwrap();
        let r = straighten(&db, &st, project, &|_, _| {}).unwrap();
        assert_eq!((r.turned, r.kept, r.no_lines), (0, 2, 1));
        assert_eq!(db.page(ids[0]).unwrap().prep.deskew, -1.0);
        // The exported page is straightened, and cleaned to grayscale.
        let (page, _) = export_page(&db, &st, &db.page(ids[1]).unwrap(), true).unwrap();
        assert!(page.image.as_luma8().is_some());
        assert_eq!(
            crate::deskew::detect(&page.image),
            Some(0.0),
            "straight once exported"
        );
    }

    #[test]
    fn rotation_alone_goes_to_prepare_and_drops_the_crop() {
        let (_d, db, st, _project, ids) = split_setup();
        let crop = crate::prep::Crop {
            x: 0.1,
            y: 0.1,
            w: 0.5,
            h: 0.5,
        };
        db.set_page_prep(
            ids[0],
            &PrepSettings {
                crop: Some(crop),
                ..PrepSettings::enhance()
            },
        )
        .unwrap();
        let r = apply_layout(
            &db,
            &st,
            &[
                LayoutItem {
                    page_id: ids[0],
                    rotate: 270,
                    action: None,
                    cut: 0.5,
                },
                // Same rotation as now and no cut: nothing to do.
                LayoutItem {
                    page_id: ids[2],
                    rotate: 0,
                    action: None,
                    cut: 0.5,
                },
            ],
        )
        .unwrap();
        assert_eq!((r.rotated, r.split, r.errors.len()), (1, 0, 0));
        let p = db.page(ids[0]).unwrap();
        assert_eq!((p.prep.rotate, p.prep.crop), (270, None));
        assert!(p.prep.grayscale, "other prep settings are kept");
        assert!(apply_layout(
            &db,
            &st,
            &[LayoutItem {
                page_id: ids[0],
                rotate: 45,
                action: None,
                cut: 0.5
            }]
        )
        .unwrap()
        .errors[0]
            .contains("rotation"));
    }

    #[test]
    fn a_sideways_spread_is_turned_then_cut_into_upright_halves() {
        let (_d, db, st, project, ids) = split_setup();
        // Stored sideways: 600 wide, 1000 tall; turned 90 it is the 1000x600 spread.
        let scan = db.page(ids[1]).unwrap().image_file;
        let side = crate::layout::rotate(
            &crate::prep::load_oriented(&st.image_path(&scan)).unwrap(),
            270,
        );
        let mut png = std::io::Cursor::new(Vec::new());
        side.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let img = st.import_bytes(png.get_ref()).unwrap();
        let sideways = db
            .add_page(project, &img, None, "sideways", &PrepSettings::enhance())
            .unwrap();
        // Rows: the proposal follows the page's rotation; turned, it is a spread.
        let g = layout_guess(&db, &st, &img.file, 90).unwrap();
        assert_eq!(g.kind, crate::layout::Kind::Spread);
        assert!((g.cut - 0.45).abs() < 0.005, "{}", g.cut);
        let r = apply_layout(
            &db,
            &st,
            &[LayoutItem {
                page_id: sideways,
                rotate: 90,
                action: Some(crate::layout::Action::Split),
                cut: g.cut,
            }],
        )
        .unwrap();
        assert_eq!((r.split, r.added), (1, 2));
        let pages = db.list_pages(project).unwrap();
        let halves: Vec<_> = pages
            .iter()
            .filter(|p| p.source_name.starts_with("sideways"))
            .collect();
        assert_eq!(halves.len(), 2);
        for h in &halves {
            assert_eq!(h.height, 600, "upright halves");
            assert_eq!(h.prep.rotate, 0, "the turn is in the pixels");
        }
        assert_eq!(halves[0].width + halves[1].width, 1000);
    }

    #[test]
    fn rows_start_from_the_ai_rotation() {
        let (_d, db, st, project, ids) = split_setup();
        let file = db.page(ids[0]).unwrap().image_file;
        db.set_layout_ai(
            &file,
            &crate::layout_ai::AiLayout {
                kind: "single".into(),
                rotate: 180,
                confident: false,
                note: "faint".into(),
                provider: "claude".into(),
                model: Some("sonnet".into()),
                prompts: "layout/v1+layout/pair-v1".into(),
            },
        )
        .unwrap();
        let rows = layout_rows(&db, &st, project, &|_, _| {}).unwrap();
        assert_eq!((rows[0].rotate, rows[0].proposed_rotate), (0, 180));
        assert_eq!(rows[0].ai.as_ref().unwrap().note, "faint");
        assert_eq!((rows[1].proposed_rotate, rows[1].ai.is_none()), (0, true));
    }
}
