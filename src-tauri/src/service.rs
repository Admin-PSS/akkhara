//! Operations used by the Tauri commands, kept free of Tauri so they can be
//! tested directly.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;

use crate::db::{Current, Db, NewVersion, Version, VersionMeta};
use crate::error::{msg, Result};
use crate::normalize::{normalize_blocks, Level};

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

/// All transcribed pages in order. With `page_breaks`, pages are separated by
/// a form feed (Word and most editors treat it as a page break).
pub fn project_text(db: &Db, project_id: i64, page_breaks: bool) -> Result<String> {
    let mut parts = Vec::new();
    for p in db.list_pages(project_id)? {
        let t = page_text(db, p.id)?;
        if !t.is_empty() {
            parts.push(t);
        }
    }
    Ok(parts.join(if page_breaks { "\n\u{000C}\n" } else { "\n\n" }))
}

/// Write UTF-8 text to a path the user chose. Never overwrites an image the
/// user imported from.
pub fn export_txt(db: &Db, project_id: i64, path: &Path, page_breaks: bool) -> Result<()> {
    if path.exists() {
        let target = std::fs::canonicalize(path)?;
        for src in db.source_paths()? {
            if std::fs::canonicalize(&src).is_ok_and(|s| s == target) {
                return Err(msg(
                    "That file is one of your original images; choose another name.",
                ));
            }
        }
    }
    let mut text = project_text(db, project_id, page_breaks)?;
    if !text.ends_with('\n') {
        text.push('\n');
    }
    std::fs::write(path, text)?;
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
    fn export_writes_utf8_and_refuses_originals() {
        let (db, project, _, _) = setup();
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.txt");
        export_txt(&db, project, &out, false).unwrap();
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
        assert!(export_txt(&db, project, &orig, false).is_err());
        assert_eq!(std::fs::read(&orig).unwrap(), b"img");
    }
}
