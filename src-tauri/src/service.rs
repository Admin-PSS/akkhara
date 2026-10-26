//! Operations used by the Tauri commands, kept free of Tauri so they can be
//! tested directly.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

use crate::db::{Current, Db, NewVersion, Version, VersionMeta};
use crate::error::{msg, Result};
use crate::normalize::{normalize_blocks, Level};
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

/// One page for the PDF and EPUB exports: its image as imported (rotation
/// and crop applied, no enhancement), the current transcript, and the
/// languages the transcription saw.
fn export_page(
    db: &Db,
    storage: &crate::storage::Storage,
    p: &crate::db::Page,
) -> Result<(crate::searchable::PageInput, Vec<String>)> {
    let geometry = crate::prep::PrepSettings {
        rotate: p.prep.rotate,
        crop: p.prep.crop,
        ..crate::prep::PrepSettings::none()
    };
    let image = crate::prep::apply(
        crate::prep::load_oriented(&storage.image_path(&p.image_file))?,
        &geometry,
    );
    let (blocks, seen) = db
        .current_version(p.id)?
        .map(|v| (v.blocks, v.meta.page_language))
        .unwrap_or_default();
    Ok((crate::searchable::PageInput { image, blocks }, seen))
}

/// Searchable PDF of the whole project: each page image (rotation and crop
/// applied, no enhancement) with the current transcript as invisible text.
/// Pages are loaded one at a time; `progress(done, total)` after each.
pub fn export_pdf(
    db: &Db,
    storage: &crate::storage::Storage,
    pdfium: &pdfium_render::prelude::Pdfium,
    project_id: i64,
    path: &Path,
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
        .map(|p| export_page(db, storage, p).map(|(input, _)| input));
    let bytes = crate::searchable::build(pdfium, inputs, |n| progress(n, total))?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Fixed-layout EPUB of the whole project: each page image as it was
/// imported (rotation and crop applied, no enhancement), at its own size,
/// with the current transcript as transparent, selectable text. Pages are
/// loaded one at a time; `progress(done, total)` after each.
pub fn export_epub(
    db: &Db,
    storage: &crate::storage::Storage,
    project_id: i64,
    path: &Path,
    progress: &dyn Fn(usize, usize),
) -> Result<()> {
    guard_target(db, path)?;
    let pages = db.list_pages(project_id)?;
    let total = pages.len();
    let modified = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let bytes = crate::epub::build(
        &db.project_name(project_id)?,
        &modified,
        pages.iter().map(|p| export_page(db, storage, p)),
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
}
