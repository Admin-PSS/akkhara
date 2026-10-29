//! SQLite repository. The only place that issues SQL.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use crate::error::{AppError, Result};
use crate::normalize::{Change, Warning};
use crate::prep::PrepSettings;
use crate::storage::StoredImage;
use crate::transcript::Block;

const SCHEMA_VERSION: i64 = 5;

const MIGRATION_1: &str = r#"
CREATE TABLE projects (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    source_kind TEXT NOT NULL DEFAULT 'images',
    settings_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE pages (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL,
    source_path TEXT,
    source_name TEXT NOT NULL,
    image_hash TEXT NOT NULL,
    image_file TEXT NOT NULL,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    prepared_image_path TEXT,
    prep_settings_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX pages_project ON pages(project_id, ordinal);
CREATE TABLE runs (
    id INTEGER PRIMARY KEY,
    page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    stage TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT,
    effort TEXT,
    mode TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    prep_settings_json TEXT NOT NULL,
    status TEXT NOT NULL,
    queued_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    error TEXT,
    usage_json TEXT
);
CREATE INDEX runs_page ON runs(page_id);
CREATE INDEX runs_status ON runs(status);
CREATE TABLE versions (
    id INTEGER PRIMARY KEY,
    page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    stage TEXT NOT NULL,
    run_id INTEGER REFERENCES runs(id) ON DELETE SET NULL,
    blocks_json TEXT NOT NULL,
    meta_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    is_current INTEGER NOT NULL DEFAULT 0,
    parent_version_id INTEGER REFERENCES versions(id) ON DELETE SET NULL
);
CREATE INDEX versions_page ON versions(page_id);
CREATE UNIQUE INDEX versions_one_current ON versions(page_id) WHERE is_current = 1;
CREATE TABLE edits (
    id INTEGER PRIMARY KEY,
    version_id INTEGER NOT NULL REFERENCES versions(id) ON DELETE CASCADE,
    block_id TEXT NOT NULL,
    before TEXT NOT NULL,
    after TEXT NOT NULL,
    accepted INTEGER,
    source TEXT NOT NULL
);
CREATE TABLE glossary (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    term TEXT NOT NULL,
    translation TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT ''
);
CREATE TABLE app_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
"#;

/// v2: run options (e.g. spelling standard) and correction proposals.
const MIGRATION_2: &str = r#"
ALTER TABLE runs ADD COLUMN options_json TEXT NOT NULL DEFAULT '{}';
ALTER TABLE edits ADD COLUMN run_id INTEGER REFERENCES runs(id) ON DELETE CASCADE;
ALTER TABLE edits ADD COLUMN start_g INTEGER NOT NULL DEFAULT 0;
ALTER TABLE edits ADD COLUMN end_g INTEGER NOT NULL DEFAULT 0;
ALTER TABLE edits ADD COLUMN reason TEXT NOT NULL DEFAULT '';
ALTER TABLE edits ADD COLUMN kind TEXT NOT NULL DEFAULT 'other';
CREATE INDEX edits_version ON edits(version_id);
CREATE INDEX edits_run ON edits(run_id);
"#;

/// v3: translations (Stage E), chats (Stage F), glossary index.
const MIGRATION_3: &str = r#"
CREATE TABLE translations (
    id INTEGER PRIMARY KEY,
    page_id INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE,
    run_id INTEGER REFERENCES runs(id) ON DELETE SET NULL,
    direction TEXT NOT NULL,
    register TEXT NOT NULL,
    source_version_id INTEGER REFERENCES versions(id) ON DELETE SET NULL,
    blocks_json TEXT NOT NULL,
    missing_json TEXT NOT NULL DEFAULT '[]',
    edited INTEGER NOT NULL DEFAULT 0,
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);
CREATE INDEX translations_page ON translations(page_id, direction, id);
CREATE INDEX glossary_project ON glossary(project_id);
CREATE TABLE chats (
    id INTEGER PRIMARY KEY,
    project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    created_at TEXT NOT NULL
);
CREATE TABLE chat_messages (
    id INTEGER PRIMARY KEY,
    chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    data_json TEXT NOT NULL DEFAULT '{}',
    run_id INTEGER REFERENCES runs(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX chat_messages_chat ON chat_messages(chat_id, id);
"#;

/// v4: pages cut from a two-page scan remember the scan (for undo), and the
/// local spine finder's guess is cached per image.
const MIGRATION_4: &str = r#"
ALTER TABLE pages ADD COLUMN origin_image TEXT;
ALTER TABLE pages ADD COLUMN origin_part TEXT;
ALTER TABLE pages ADD COLUMN origin_name TEXT;
CREATE TABLE layout_guesses (
    image_file TEXT PRIMARY KEY,
    guess_json TEXT NOT NULL
);
"#;

/// v5: spine guesses per image and rotation (a cache, so it is rebuilt), and
/// the AI layout check's proposal per image.
const MIGRATION_5: &str = r#"
DROP TABLE layout_guesses;
CREATE TABLE layout_guesses (
    image_file TEXT NOT NULL,
    rotate INTEGER NOT NULL,
    guess_json TEXT NOT NULL,
    PRIMARY KEY (image_file, rotate)
);
CREATE TABLE layout_ai (
    image_file TEXT PRIMARY KEY,
    result_json TEXT NOT NULL,
    created_at TEXT NOT NULL
);
"#;

const MIGRATIONS: [&str; 5] = [
    MIGRATION_1,
    MIGRATION_2,
    MIGRATION_3,
    MIGRATION_4,
    MIGRATION_5,
];

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Debug, Clone, Serialize)]
pub struct ProjectSummary {
    pub id: i64,
    pub name: String,
    pub created_at: String,
    pub page_count: i64,
    pub transcribed_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub id: i64,
    pub project_id: i64,
    pub ordinal: i64,
    pub source_name: String,
    pub image_file: String,
    pub width: i64,
    pub height: i64,
    pub prep: PrepSettings,
    /// none | queued | running | done | failed | needs_review
    pub status: String,
    /// The current version is (or descends from) a user edit.
    pub edited: bool,
    /// Set when this page was cut from a two-page scan: left | right | front.
    pub origin_part: Option<String>,
}

/// One page cut from a scan, ready to be stored.
pub struct NewPart<'a> {
    pub image: &'a StoredImage,
    pub part: &'a str,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Run {
    pub id: i64,
    pub page_id: i64,
    pub stage: String,
    pub provider: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    pub prompt_version: String,
    pub prep: PrepSettings,
    pub status: String,
    pub queued_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    pub options: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VersionMeta {
    pub page_language: Vec<String>,
    pub script_encoding_seen: Option<String>,
    pub notes: String,
    pub needs_review: bool,
    /// Raw provider text kept when it could not be parsed.
    pub raw_text: Option<String>,
    pub parse_notes: Vec<String>,
    pub changes: Vec<Change>,
    pub warnings: Vec<Warning>,
    /// Stage G: the second reading and how well it agreed.
    pub crosscheck: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Version {
    pub id: i64,
    pub page_id: i64,
    pub stage: String,
    pub run_id: Option<i64>,
    pub blocks: Vec<Block>,
    pub meta: VersionMeta,
    pub created_at: String,
    pub is_current: bool,
    pub parent_version_id: Option<i64>,
}

pub struct NewRun<'a> {
    pub page_id: i64,
    /// "transcribe" or "correct".
    pub stage: &'a str,
    pub options: serde_json::Value,
    pub provider: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub mode: &'a str,
    pub prompt_version: &'a str,
    pub prep: &'a PrepSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Current {
    No,
    IfNotEdited,
    Always,
}

#[derive(Clone, Copy)]
pub struct NewVersion<'a> {
    pub page_id: i64,
    pub stage: &'a str,
    pub run_id: Option<i64>,
    pub blocks: &'a [Block],
    pub meta: &'a VersionMeta,
    pub parent: Option<i64>,
    pub current: Current,
}

/// One AI-proposed correction (Stage D). Offsets are graphemes in the block
/// text of `version_id` (the version it was proposed against).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    pub id: i64,
    pub version_id: i64,
    pub run_id: i64,
    pub block_id: String,
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub reason: String,
    pub kind: String,
    /// None = not decided yet.
    pub accepted: Option<bool>,
}

pub struct NewProposal {
    pub block_id: String,
    pub start: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub reason: String,
    pub kind: String,
}

/// One translated block, aligned with the source block of the same id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TBlock {
    pub id: String,
    pub text: String,
}

/// A stored translation of one page (each run or edit is a new row).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Translation {
    pub id: i64,
    pub page_id: i64,
    pub run_id: Option<i64>,
    /// "my-en" or "en-my".
    pub direction: String,
    pub register: String,
    pub source_version_id: Option<i64>,
    pub blocks: Vec<TBlock>,
    /// Source blocks not translated yet (a failed chunk); retry fills them.
    pub missing: Vec<String>,
    pub edited: bool,
    pub notes: String,
    pub created_at: String,
}

pub struct NewTranslation<'a> {
    pub page_id: i64,
    pub run_id: Option<i64>,
    pub direction: &'a str,
    pub register: &'a str,
    pub source_version_id: Option<i64>,
    pub blocks: &'a [TBlock],
    pub missing: &'a [String],
    pub edited: bool,
    pub notes: &'a str,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GlossaryEntry {
    pub id: i64,
    pub project_id: i64,
    pub term: String,
    pub translation: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ChatMessage {
    pub id: i64,
    pub chat_id: i64,
    /// "user" or "assistant".
    pub role: String,
    pub content: String,
    pub data: serde_json::Value,
    pub run_id: Option<i64>,
    pub created_at: String,
}

fn translation_from_row(r: &Row) -> rusqlite::Result<Translation> {
    Ok(Translation {
        id: r.get("id")?,
        page_id: r.get("page_id")?,
        run_id: r.get("run_id")?,
        direction: r.get("direction")?,
        register: r.get("register")?,
        source_version_id: r.get("source_version_id")?,
        blocks: serde_json::from_str(&r.get::<_, String>("blocks_json")?).unwrap_or_default(),
        missing: serde_json::from_str(&r.get::<_, String>("missing_json")?).unwrap_or_default(),
        edited: r.get::<_, i64>("edited")? != 0,
        notes: r.get("notes")?,
        created_at: r.get("created_at")?,
    })
}

fn message_from_row(r: &Row) -> rusqlite::Result<ChatMessage> {
    Ok(ChatMessage {
        id: r.get("id")?,
        chat_id: r.get("chat_id")?,
        role: r.get("role")?,
        content: r.get("content")?,
        data: serde_json::from_str(&r.get::<_, String>("data_json")?).unwrap_or_default(),
        run_id: r.get("run_id")?,
        created_at: r.get("created_at")?,
    })
}

pub struct Db {
    conn: Mutex<Connection>,
}

fn json<T: Serialize>(v: &T) -> Result<String> {
    Ok(serde_json::to_string(v)?)
}

/// Blocks as stored: UI-only offsets are dropped (they are recomputed on load).
fn blocks_json(blocks: &[Block]) -> Result<String> {
    let mut b = blocks.to_vec();
    b.iter_mut()
        .flat_map(|b| b.uncertain.iter_mut())
        .for_each(|u| u.utf16 = None);
    json(&b)
}

fn run_from_row(r: &Row) -> rusqlite::Result<Run> {
    let prep: String = r.get("prep_settings_json")?;
    Ok(Run {
        id: r.get("id")?,
        page_id: r.get("page_id")?,
        stage: r.get("stage")?,
        provider: r.get("provider")?,
        model: r.get("model")?,
        effort: r.get("effort")?,
        mode: r.get("mode")?,
        prompt_version: r.get("prompt_version")?,
        prep: serde_json::from_str(&prep).unwrap_or_default(),
        status: r.get("status")?,
        queued_at: r.get("queued_at")?,
        started_at: r.get("started_at")?,
        finished_at: r.get("finished_at")?,
        error: r.get("error")?,
        options: serde_json::from_str(&r.get::<_, String>("options_json")?).unwrap_or_default(),
    })
}

fn version_from_row(r: &Row) -> rusqlite::Result<Version> {
    let blocks: String = r.get("blocks_json")?;
    let meta: String = r.get("meta_json")?;
    let mut blocks: Vec<Block> = serde_json::from_str(&blocks).unwrap_or_default();
    crate::transcript::fill_utf16(&mut blocks);
    Ok(Version {
        id: r.get("id")?,
        page_id: r.get("page_id")?,
        stage: r.get("stage")?,
        run_id: r.get("run_id")?,
        blocks,
        meta: serde_json::from_str(&meta).unwrap_or_default(),
        created_at: r.get("created_at")?,
        is_current: r.get::<_, i64>("is_current")? != 0,
        parent_version_id: r.get("parent_version_id")?,
    })
}

const PAGE_SELECT: &str = r#"
SELECT p.id, p.project_id, p.ordinal, p.source_name, p.image_file, p.width, p.height, p.prep_settings_json, p.origin_part,
  (SELECT r.status FROM runs r WHERE r.page_id = p.id ORDER BY r.id DESC LIMIT 1) AS last_run,
  (SELECT v.meta_json FROM versions v WHERE v.page_id = p.id AND v.is_current = 1) AS cur_meta,
  EXISTS (SELECT 1 FROM versions v WHERE v.page_id = p.id AND v.is_current = 1) AS has_version,
  EXISTS (WITH RECURSIVE chain(id, parent, stage) AS (
      SELECT id, parent_version_id, stage FROM versions WHERE page_id = p.id AND is_current = 1
      UNION ALL SELECT v.id, v.parent_version_id, v.stage FROM versions v JOIN chain c ON v.id = c.parent)
    SELECT 1 FROM chain WHERE stage = 'edit') AS edited
FROM pages p
"#;

fn page_from_row(r: &Row) -> rusqlite::Result<Page> {
    let prep: String = r.get("prep_settings_json")?;
    let last_run: Option<String> = r.get("last_run")?;
    let has_version: bool = r.get("has_version")?;
    let needs_review = r
        .get::<_, Option<String>>("cur_meta")?
        .and_then(|m| serde_json::from_str::<VersionMeta>(&m).ok())
        .is_some_and(|m| m.needs_review);
    let status = match last_run.as_deref() {
        Some("queued") => "queued",
        Some("running") => "running",
        _ if needs_review => "needs_review",
        _ if has_version => "done",
        Some("failed") => "failed",
        _ => "none",
    };
    Ok(Page {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        ordinal: r.get("ordinal")?,
        source_name: r.get("source_name")?,
        image_file: r.get("image_file")?,
        width: r.get("width")?,
        height: r.get("height")?,
        prep: serde_json::from_str(&prep).unwrap_or_default(),
        status: status.into(),
        edited: r.get("edited")?,
        origin_part: r.get("origin_part")?,
    })
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;",
        )?;
        conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_meta (version INTEGER NOT NULL);")?;
        let v: Option<i64> = conn
            .query_row("SELECT version FROM schema_meta", [], |r| r.get(0))
            .optional()?;
        let current = v.unwrap_or(0);
        if current > SCHEMA_VERSION {
            return Err(AppError::Msg(format!(
                "This library was created by a newer version of Akkhara (schema {current}). Please update the app."
            )));
        }
        // Each step runs in its own transaction together with its version bump.
        for (i, m) in MIGRATIONS.iter().enumerate().skip(current as usize) {
            let bump = if i == 0 {
                "INSERT INTO schema_meta (version) VALUES (1);".to_string()
            } else {
                format!("UPDATE schema_meta SET version = {};", i + 1)
            };
            conn.execute_batch(&format!("BEGIN; {m} {bump} COMMIT;"))?;
        }
        Ok(Db {
            conn: Mutex::new(conn),
        })
    }

    fn c(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ---- projects

    pub fn create_project(&self, name: &str) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO projects (name, created_at) VALUES (?1, ?2)",
            params![name.trim(), now()],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn list_projects(&self) -> Result<Vec<ProjectSummary>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT p.id, p.name, p.created_at,
               (SELECT COUNT(*) FROM pages g WHERE g.project_id = p.id),
               (SELECT COUNT(DISTINCT v.page_id) FROM versions v JOIN pages g ON g.id = v.page_id WHERE g.project_id = p.id)
             FROM projects p ORDER BY p.id DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok(ProjectSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                created_at: r.get(2)?,
                page_count: r.get(3)?,
                transcribed_count: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_project(&self, id: i64, name: &str) -> Result<()> {
        self.c().execute(
            "UPDATE projects SET name = ?1 WHERE id = ?2",
            params![name.trim(), id],
        )?;
        Ok(())
    }

    pub fn delete_project(&self, id: i64) -> Result<()> {
        self.c()
            .execute("DELETE FROM projects WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn project_name(&self, id: i64) -> Result<String> {
        self.c()
            .query_row("SELECT name FROM projects WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("project {id}")))
    }

    // ---- pages

    pub fn add_page(
        &self,
        project_id: i64,
        img: &StoredImage,
        source_path: Option<&str>,
        source_name: &str,
        prep: &PrepSettings,
    ) -> Result<i64> {
        let c = self.c();
        let ordinal: i64 = c.query_row(
            "SELECT COALESCE(MAX(ordinal), 0) + 1 FROM pages WHERE project_id = ?1",
            [project_id],
            |r| r.get(0),
        )?;
        c.execute(
            "INSERT INTO pages (project_id, ordinal, source_path, source_name, image_hash, image_file, width, height, prep_settings_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![project_id, ordinal, source_path, source_name, img.hash, img.file, img.width, img.height, json(prep)?, now()],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn list_pages(&self, project_id: i64) -> Result<Vec<Page>> {
        let c = self.c();
        let mut st = c.prepare(&format!(
            "{PAGE_SELECT} WHERE p.project_id = ?1 ORDER BY p.ordinal"
        ))?;
        let rows = st.query_map([project_id], page_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn page(&self, id: i64) -> Result<Page> {
        self.c()
            .query_row(
                &format!("{PAGE_SELECT} WHERE p.id = ?1"),
                [id],
                page_from_row,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("page {id}")))
    }

    pub fn set_page_prep(&self, id: i64, prep: &PrepSettings) -> Result<()> {
        self.c().execute(
            "UPDATE pages SET prep_settings_json = ?1 WHERE id = ?2",
            params![json(prep)?, id],
        )?;
        Ok(())
    }

    pub fn delete_page(&self, id: i64) -> Result<()> {
        self.c().execute("DELETE FROM pages WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn source_paths(&self) -> Result<Vec<String>> {
        let c = self.c();
        let mut st =
            c.prepare("SELECT DISTINCT source_path FROM pages WHERE source_path IS NOT NULL")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Images still in use, including scans kept so a split can be undone.
    pub fn referenced_images(&self) -> Result<std::collections::HashSet<String>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT image_file FROM pages UNION SELECT origin_image FROM pages WHERE origin_image IS NOT NULL",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- layout (two-page scans)

    /// A page that has been run or has text is never cut or merged, so no
    /// transcription or edit can be lost.
    pub fn page_has_work(&self, page_id: i64) -> Result<bool> {
        Ok(self.c().query_row(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE page_id = ?1) OR EXISTS (SELECT 1 FROM versions WHERE page_id = ?1)",
            [page_id],
            |r| r.get(0),
        )?)
    }

    /// The spine finder's guess for this image turned `rotate` degrees.
    pub fn layout_guess(
        &self,
        image_file: &str,
        rotate: u16,
    ) -> Result<Option<crate::layout::Guess>> {
        let g: Option<String> = self
            .c()
            .query_row(
                "SELECT guess_json FROM layout_guesses WHERE image_file = ?1 AND rotate = ?2",
                params![image_file, rotate],
                |r| r.get(0),
            )
            .optional()?;
        Ok(g.and_then(|g| serde_json::from_str(&g).ok()))
    }

    pub fn set_layout_guess(
        &self,
        image_file: &str,
        rotate: u16,
        g: &crate::layout::Guess,
    ) -> Result<()> {
        self.c().execute(
            "INSERT OR REPLACE INTO layout_guesses (image_file, rotate, guess_json) VALUES (?1, ?2, ?3)",
            params![image_file, rotate, json(g)?],
        )?;
        Ok(())
    }

    /// The AI layout check's proposal for this image, if it has been checked.
    pub fn layout_ai(&self, image_file: &str) -> Result<Option<crate::layout_ai::AiLayout>> {
        let g: Option<String> = self
            .c()
            .query_row(
                "SELECT result_json FROM layout_ai WHERE image_file = ?1",
                [image_file],
                |r| r.get(0),
            )
            .optional()?;
        Ok(g.and_then(|g| serde_json::from_str(&g).ok()))
    }

    pub fn set_layout_ai(&self, image_file: &str, a: &crate::layout_ai::AiLayout) -> Result<()> {
        self.c().execute(
            "INSERT OR REPLACE INTO layout_ai (image_file, result_json, created_at) VALUES (?1, ?2, ?3)",
            params![image_file, json(a)?, now()],
        )?;
        Ok(())
    }

    /// Replace a page by the pages cut from it, in its place in the order.
    /// The new pages remember the scan, so `merge_split` can undo this.
    pub fn split_page(
        &self,
        page_id: i64,
        parts: &[NewPart],
        prep: &PrepSettings,
    ) -> Result<Vec<i64>> {
        if parts.is_empty() {
            return Err(AppError::Msg("nothing to split into".into()));
        }
        if self.page_has_work(page_id)? {
            return Err(AppError::Msg(
                "This page already has a transcription, so it is not split.".into(),
            ));
        }
        let mut c = self.c();
        let tx = c.transaction()?;
        let prep = json(prep)?;
        let (project, ordinal, name, image, origin): (i64, i64, String, String, Option<String>) = tx
            .query_row(
                "SELECT project_id, ordinal, source_name, image_file, origin_image FROM pages WHERE id = ?1",
                [page_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("page {page_id}")))?;
        if origin.is_some() {
            return Err(AppError::Msg(
                "This page was already cut from a scan.".into(),
            ));
        }
        tx.execute(
            "UPDATE pages SET ordinal = ordinal + ?1 WHERE project_id = ?2 AND ordinal > ?3",
            params![parts.len() as i64 - 1, project, ordinal],
        )?;
        tx.execute("DELETE FROM pages WHERE id = ?1", [page_id])?;
        let mut ids = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            tx.execute(
                "INSERT INTO pages (project_id, ordinal, source_name, image_hash, image_file, width, height, prep_settings_json, created_at, origin_image, origin_part, origin_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![project, ordinal + i as i64, p.name, p.image.hash, p.image.file, p.image.width, p.image.height, prep, now(), image, p.part, name],
            )?;
            ids.push(tx.last_insert_rowid());
        }
        tx.commit()?;
        Ok(ids)
    }

    /// The scan a page was cut from, if it was.
    pub fn split_origin(&self, page_id: i64) -> Result<Option<String>> {
        Ok(self
            .c()
            .query_row(
                "SELECT origin_image FROM pages WHERE id = ?1",
                [page_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Undo a split: the pages cut from the same scan as `page_id` become the
    /// scan again (`width` x `height`), in the place of the first of them.
    pub fn merge_split(&self, page_id: i64, width: u32, height: u32) -> Result<i64> {
        let mut c = self.c();
        let tx = c.transaction()?;
        let (project, origin, origin_name): (i64, Option<String>, Option<String>) = tx
            .query_row(
                "SELECT project_id, origin_image, origin_name FROM pages WHERE id = ?1",
                [page_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("page {page_id}")))?;
        let origin =
            origin.ok_or_else(|| AppError::Msg("This page was not cut from a scan.".into()))?;
        let busy: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM runs r JOIN pages p ON p.id = r.page_id WHERE p.project_id = ?1 AND p.origin_image = ?2)
                 OR EXISTS (SELECT 1 FROM versions v JOIN pages p ON p.id = v.page_id WHERE p.project_id = ?1 AND p.origin_image = ?2)",
            params![project, origin],
            |r| r.get(0),
        )?;
        if busy {
            return Err(AppError::Msg(
                "A page cut from this scan already has a transcription, so the split is kept."
                    .into(),
            ));
        }
        let group: Vec<(i64, i64, String)> = {
            let mut st = tx.prepare(
                "SELECT id, ordinal, prep_settings_json FROM pages WHERE project_id = ?1 AND origin_image = ?2 ORDER BY ordinal",
            )?;
            let rows = st.query_map(params![project, origin], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let (first, prep) = (group[0].1, group[0].2.clone());
        for (id, _, _) in &group {
            tx.execute("DELETE FROM pages WHERE id = ?1", [id])?;
        }
        tx.execute(
            "UPDATE pages SET ordinal = ordinal - ?1 WHERE project_id = ?2 AND ordinal > ?3",
            params![group.len() as i64 - 1, project, first],
        )?;
        let hash = origin.split('.').next().unwrap_or_default().to_string();
        tx.execute(
            "INSERT INTO pages (project_id, ordinal, source_name, image_hash, image_file, width, height, prep_settings_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![project, first, origin_name.unwrap_or_else(|| origin.clone()), hash, origin, width, height, prep, now()],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    // ---- runs

    pub fn create_run(&self, n: &NewRun) -> Result<Run> {
        let id = {
            let c = self.c();
            c.execute(
                "INSERT INTO runs (page_id, stage, provider, model, effort, mode, prompt_version, prep_settings_json, status, queued_at, options_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'queued', ?9, ?10)",
                params![
                    n.page_id,
                    n.stage,
                    n.provider,
                    n.model,
                    n.effort,
                    n.mode,
                    n.prompt_version,
                    json(n.prep)?,
                    now(),
                    if n.options.is_null() { "{}".to_string() } else { json(&n.options)? }
                ],
            )?;
            c.last_insert_rowid()
        };
        self.run(id)
    }

    pub fn run(&self, id: i64) -> Result<Run> {
        self.c()
            .query_row("SELECT * FROM runs WHERE id = ?1", [id], run_from_row)
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("run {id}")))
    }

    pub fn mark_run_started(&self, id: i64) -> Result<Run> {
        self.c().execute("UPDATE runs SET status = 'running', started_at = ?1 WHERE id = ?2 AND status = 'queued'", params![now(), id])?;
        self.run(id)
    }

    pub fn finish_run(
        &self,
        id: i64,
        status: &str,
        error: Option<&str>,
        usage: Option<&serde_json::Value>,
    ) -> Result<Run> {
        let usage = usage.map(json).transpose()?;
        self.c().execute(
            "UPDATE runs SET status = ?1, error = ?2, usage_json = ?3, finished_at = ?4 WHERE id = ?5",
            params![status, error, usage, now(), id],
        )?;
        self.run(id)
    }

    /// Runs shown in the job list: everything active plus the latest 50.
    pub fn recent_runs(&self) -> Result<Vec<Run>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT * FROM runs WHERE status IN ('queued','running')
             UNION SELECT * FROM (SELECT * FROM runs ORDER BY id DESC LIMIT 50)
             ORDER BY id DESC",
        )?;
        let rows = st.query_map([], run_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// After a crash or quit, nothing is still running.
    pub fn fail_interrupted_runs(&self) -> Result<usize> {
        Ok(self.c().execute(
            "UPDATE runs SET status = 'failed', error = 'Interrupted: the app was closed during this run.', finished_at = ?1
             WHERE status IN ('queued','running')",
            [now()],
        )?)
    }

    // ---- versions

    /// Insert a version and, per `v.current`, make it the page's current one.
    /// `IfNotEdited` is for AI output: it never replaces the user's text.
    pub fn insert_version(&self, v: &NewVersion) -> Result<Version> {
        let NewVersion {
            page_id,
            stage,
            run_id,
            blocks,
            meta,
            parent,
            current,
        } = *v;
        let edited = self.page(page_id)?.edited;
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO versions (page_id, stage, run_id, blocks_json, meta_json, created_at, parent_version_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![page_id, stage, run_id, blocks_json(blocks)?, json(meta)?, now(), parent],
        )?;
        let id = tx.last_insert_rowid();
        if current == Current::Always || (current == Current::IfNotEdited && !edited) {
            tx.execute(
                "UPDATE versions SET is_current = 0 WHERE page_id = ?1 AND is_current = 1",
                [page_id],
            )?;
            tx.execute("UPDATE versions SET is_current = 1 WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        drop(c);
        self.version(id)
    }

    /// Store a finished transcription: the raw provider output and its
    /// normalized child, in one transaction. The normalized version becomes
    /// current unless the user has edited this page.
    pub fn insert_transcription(
        &self,
        page_id: i64,
        run_id: i64,
        raw: (&[Block], &VersionMeta),
        normalized: (&[Block], &VersionMeta),
    ) -> Result<Version> {
        let edited = self.page(page_id)?.edited;
        let mut c = self.c();
        let tx = c.transaction()?;
        let ins = "INSERT INTO versions (page_id, stage, run_id, blocks_json, meta_json, created_at, parent_version_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)";
        tx.execute(
            ins,
            params![
                page_id,
                "transcribe",
                run_id,
                blocks_json(raw.0)?,
                json(raw.1)?,
                now(),
                None::<i64>
            ],
        )?;
        let raw_id = tx.last_insert_rowid();
        tx.execute(
            ins,
            params![
                page_id,
                "normalize",
                run_id,
                blocks_json(normalized.0)?,
                json(normalized.1)?,
                now(),
                raw_id
            ],
        )?;
        let id = tx.last_insert_rowid();
        if !edited {
            tx.execute(
                "UPDATE versions SET is_current = 0 WHERE page_id = ?1 AND is_current = 1",
                [page_id],
            )?;
            tx.execute("UPDATE versions SET is_current = 1 WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        drop(c);
        self.version(id)
    }

    pub fn version(&self, id: i64) -> Result<Version> {
        self.c()
            .query_row(
                "SELECT * FROM versions WHERE id = ?1",
                [id],
                version_from_row,
            )
            .optional()?
            .ok_or_else(|| AppError::NotFound(format!("version {id}")))
    }

    pub fn current_version(&self, page_id: i64) -> Result<Option<Version>> {
        Ok(self
            .c()
            .query_row(
                "SELECT * FROM versions WHERE page_id = ?1 AND is_current = 1",
                [page_id],
                version_from_row,
            )
            .optional()?)
    }

    pub fn list_versions(&self, page_id: i64) -> Result<Vec<Version>> {
        let c = self.c();
        let mut st = c.prepare("SELECT * FROM versions WHERE page_id = ?1 ORDER BY id DESC")?;
        let rows = st.query_map([page_id], version_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The user explicitly picks a version to work on.
    pub fn set_current_version(&self, version_id: i64) -> Result<()> {
        let v = self.version(version_id)?;
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute(
            "UPDATE versions SET is_current = 0 WHERE page_id = ?1 AND is_current = 1",
            [v.page_id],
        )?;
        tx.execute(
            "UPDATE versions SET is_current = 1 WHERE id = ?1",
            [version_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    // ---- correction proposals

    pub fn insert_proposals(
        &self,
        run_id: i64,
        version_id: i64,
        items: &[NewProposal],
    ) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        for p in items {
            tx.execute(
                "INSERT INTO edits (version_id, run_id, block_id, start_g, end_g, before, after, reason, kind, accepted, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, 'ai')",
                params![version_id, run_id, p.block_id, p.start as i64, p.end as i64, p.before, p.after, p.reason, p.kind],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn proposals(&self, run_id: i64) -> Result<Vec<Proposal>> {
        let c = self.c();
        let mut st = c.prepare(
            "SELECT id, version_id, run_id, block_id, start_g, end_g, before, after, reason, kind, accepted
             FROM edits WHERE run_id = ?1 ORDER BY id",
        )?;
        let rows = st.query_map([run_id], |r| {
            Ok(Proposal {
                id: r.get(0)?,
                version_id: r.get(1)?,
                run_id: r.get(2)?,
                block_id: r.get(3)?,
                start: r.get::<_, i64>(4)? as usize,
                end: r.get::<_, i64>(5)? as usize,
                before: r.get(6)?,
                after: r.get(7)?,
                reason: r.get(8)?,
                kind: r.get(9)?,
                accepted: r.get::<_, Option<i64>>(10)?.map(|a| a != 0),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn run_usage(&self, id: i64) -> Result<Option<serde_json::Value>> {
        let u: Option<String> = self
            .c()
            .query_row("SELECT usage_json FROM runs WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        Ok(u.and_then(|u| serde_json::from_str(&u).ok()))
    }

    /// The newest finished correction run for a page.
    pub fn latest_correction_run(&self, page_id: i64) -> Result<Option<Run>> {
        Ok(self
            .c()
            .query_row(
                "SELECT * FROM runs WHERE page_id = ?1 AND stage = 'correct' AND status = 'succeeded' ORDER BY id DESC LIMIT 1",
                [page_id],
                run_from_row,
            )
            .optional()?)
    }

    /// Record the user's decisions: listed ids accepted, the rest rejected.
    pub fn set_decisions(&self, run_id: i64, accepted: &[i64]) -> Result<()> {
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute("UPDATE edits SET accepted = 0 WHERE run_id = ?1", [run_id])?;
        for id in accepted {
            tx.execute(
                "UPDATE edits SET accepted = 1 WHERE run_id = ?1 AND id = ?2",
                params![run_id, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ---- translations (Stage E)

    pub fn insert_translation(&self, t: &NewTranslation) -> Result<Translation> {
        let id = {
            let c = self.c();
            c.execute(
                "INSERT INTO translations (page_id, run_id, direction, register, source_version_id, blocks_json, missing_json, edited, notes, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![t.page_id, t.run_id, t.direction, t.register, t.source_version_id, json(&t.blocks)?, json(&t.missing)?, t.edited as i64, t.notes, now()],
            )?;
            c.last_insert_rowid()
        };
        Ok(self.c().query_row(
            "SELECT * FROM translations WHERE id = ?1",
            [id],
            translation_from_row,
        )?)
    }

    pub fn latest_translation(&self, page_id: i64, direction: &str) -> Result<Option<Translation>> {
        Ok(self
            .c()
            .query_row(
                "SELECT * FROM translations WHERE page_id = ?1 AND direction = ?2 ORDER BY id DESC LIMIT 1",
                params![page_id, direction],
                translation_from_row,
            )
            .optional()?)
    }

    pub fn project_of_page(&self, page_id: i64) -> Result<i64> {
        Ok(self.page(page_id)?.project_id)
    }

    // ---- glossary

    pub fn glossary(&self, project_id: i64) -> Result<Vec<GlossaryEntry>> {
        let c = self.c();
        let mut st = c.prepare("SELECT id, project_id, term, translation, note FROM glossary WHERE project_id = ?1 ORDER BY term COLLATE NOCASE")?;
        let rows = st.query_map([project_id], |r| {
            Ok(GlossaryEntry {
                id: r.get(0)?,
                project_id: r.get(1)?,
                term: r.get(2)?,
                translation: r.get(3)?,
                note: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Add or update (by term) a glossary entry.
    pub fn upsert_glossary(
        &self,
        project_id: i64,
        term: &str,
        translation: &str,
        note: &str,
    ) -> Result<i64> {
        let c = self.c();
        let existing: Option<i64> = c
            .query_row(
                "SELECT id FROM glossary WHERE project_id = ?1 AND term = ?2",
                params![project_id, term.trim()],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            Some(id) => {
                c.execute(
                    "UPDATE glossary SET translation = ?1, note = ?2 WHERE id = ?3",
                    params![translation.trim(), note.trim(), id],
                )?;
                Ok(id)
            }
            None => {
                c.execute(
                    "INSERT INTO glossary (project_id, term, translation, note) VALUES (?1, ?2, ?3, ?4)",
                    params![project_id, term.trim(), translation.trim(), note.trim()],
                )?;
                Ok(c.last_insert_rowid())
            }
        }
    }

    pub fn update_glossary(
        &self,
        id: i64,
        term: &str,
        translation: &str,
        note: &str,
    ) -> Result<()> {
        self.c().execute(
            "UPDATE glossary SET term = ?1, translation = ?2, note = ?3 WHERE id = ?4",
            params![term.trim(), translation.trim(), note.trim(), id],
        )?;
        Ok(())
    }

    pub fn delete_glossary(&self, id: i64) -> Result<()> {
        self.c()
            .execute("DELETE FROM glossary WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- chats (Stage F)

    /// The project's latest chat, created if there is none.
    pub fn current_chat(&self, project_id: i64) -> Result<i64> {
        let c = self.c();
        let id: Option<i64> = c
            .query_row(
                "SELECT id FROM chats WHERE project_id = ?1 ORDER BY id DESC LIMIT 1",
                [project_id],
                |r| r.get(0),
            )
            .optional()?;
        match id {
            Some(id) => Ok(id),
            None => {
                c.execute(
                    "INSERT INTO chats (project_id, created_at) VALUES (?1, ?2)",
                    params![project_id, now()],
                )?;
                Ok(c.last_insert_rowid())
            }
        }
    }

    pub fn new_chat(&self, project_id: i64) -> Result<i64> {
        let c = self.c();
        c.execute(
            "INSERT INTO chats (project_id, created_at) VALUES (?1, ?2)",
            params![project_id, now()],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn add_message(
        &self,
        chat_id: i64,
        role: &str,
        content: &str,
        data: &serde_json::Value,
        run_id: Option<i64>,
    ) -> Result<ChatMessage> {
        let id = {
            let c = self.c();
            c.execute(
                "INSERT INTO chat_messages (chat_id, role, content, data_json, run_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![chat_id, role, content, json(data)?, run_id, now()],
            )?;
            c.last_insert_rowid()
        };
        Ok(self.c().query_row(
            "SELECT * FROM chat_messages WHERE id = ?1",
            [id],
            message_from_row,
        )?)
    }

    pub fn messages(&self, chat_id: i64) -> Result<Vec<ChatMessage>> {
        let c = self.c();
        let mut st = c.prepare("SELECT * FROM chat_messages WHERE chat_id = ?1 ORDER BY id")?;
        let rows = st.query_map([chat_id], message_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- settings

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .c()
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.c().execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> StoredImage {
        StoredImage {
            hash: "abc".into(),
            file: "abc.png".into(),
            width: 100,
            height: 200,
        }
    }

    fn setup() -> (Db, i64) {
        let db = Db::open_in_memory().unwrap();
        let p = db.create_project("ဓမ္မ စာအုပ်").unwrap();
        let page = db
            .add_page(
                p,
                &img(),
                Some("C:/x/a.png"),
                "a.png",
                &PrepSettings::enhance(),
            )
            .unwrap();
        (db, page)
    }

    fn blocks(t: &str) -> Vec<Block> {
        vec![Block::text_only("b1", t)]
    }

    #[test]
    fn project_and_page_round_trip() {
        let (db, page) = setup();
        let projects = db.list_projects().unwrap();
        assert_eq!(projects[0].name, "ဓမ္မ စာအုပ်");
        assert_eq!(projects[0].page_count, 1);
        let p = db.page(page).unwrap();
        assert_eq!(p.status, "none");
        assert_eq!(p.prep, PrepSettings::enhance());
    }

    #[test]
    fn run_lifecycle_and_page_status() {
        let (db, page) = setup();
        let prep = PrepSettings::enhance();
        let run = db
            .create_run(&NewRun {
                stage: "transcribe",
                options: serde_json::Value::Null,
                page_id: page,
                provider: "claude",
                model: Some("sonnet"),
                effort: None,
                mode: "print",
                prompt_version: "transcribe/v1",
                prep: &prep,
            })
            .unwrap();
        assert_eq!(db.page(page).unwrap().status, "queued");
        db.mark_run_started(run.id).unwrap();
        assert_eq!(db.page(page).unwrap().status, "running");
        assert_eq!(db.fail_interrupted_runs().unwrap(), 1);
        let r = db.run(run.id).unwrap();
        assert_eq!(r.status, "failed");
        assert_eq!(r.prompt_version, "transcribe/v1");
        assert_eq!(db.page(page).unwrap().status, "failed");
    }

    #[test]
    fn ai_output_never_replaces_user_edits() {
        let (db, page) = setup();
        let meta = VersionMeta::default();
        let raw = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "transcribe",
                run_id: None,
                blocks: &blocks("ဗုဒ္ဓ"),
                meta: &meta,
                parent: None,
                current: Current::No,
            })
            .unwrap();
        let norm = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &blocks("ဗုဒ္ဓ"),
                meta: &meta,
                parent: Some(raw.id),
                current: Current::IfNotEdited,
            })
            .unwrap();
        assert_eq!(db.current_version(page).unwrap().unwrap().id, norm.id);

        let edit = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "edit",
                run_id: None,
                blocks: &blocks("ဗုဒ္ဓံ"),
                meta: &meta,
                parent: Some(norm.id),
                current: Current::Always,
            })
            .unwrap();
        assert!(db.page(page).unwrap().edited);

        // A later transcription is stored but does not become current.
        let again = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &blocks("ဗုဒ္ဓ"),
                meta: &meta,
                parent: None,
                current: Current::IfNotEdited,
            })
            .unwrap();
        assert!(!again.is_current);
        assert_eq!(db.current_version(page).unwrap().unwrap().id, edit.id);
        assert_eq!(db.list_versions(page).unwrap().len(), 4);

        // Raw transcription is kept and the user can switch explicitly.
        db.set_current_version(again.id).unwrap();
        assert_eq!(db.current_version(page).unwrap().unwrap().id, again.id);
        assert!(!db.page(page).unwrap().edited);
        assert_eq!(db.version(raw.id).unwrap().blocks[0].text, "ဗုဒ္ဓ");
    }

    #[test]
    fn versions_with_ui_offsets_round_trip() {
        let (db, page) = setup();
        let mut b = Block::text_only("b1", "ဗုဒ္ဓံ");
        b.uncertain.push(crate::transcript::Uncertain {
            start: 0,
            end: 1,
            alternatives: vec![],
            utf16: Some((0, 2)),
        });
        let v = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "edit",
                run_id: None,
                blocks: &[b],
                meta: &VersionMeta::default(),
                parent: None,
                current: Current::Always,
            })
            .unwrap();
        assert_eq!(v.blocks[0].text, "ဗုဒ္ဓံ");
        assert_eq!(v.blocks[0].uncertain[0].utf16, Some((0, 2)));
    }

    #[test]
    fn delete_project_cascades() {
        let (db, page) = setup();
        let pid = db.page(page).unwrap().project_id;
        db.insert_version(&NewVersion {
            page_id: page,
            stage: "transcribe",
            run_id: None,
            blocks: &blocks("က"),
            meta: &VersionMeta::default(),
            parent: None,
            current: Current::IfNotEdited,
        })
        .unwrap();
        db.delete_project(pid).unwrap();
        assert!(db.page(page).is_err());
        assert!(db.referenced_images().unwrap().is_empty());
    }

    #[test]
    fn migrates_a_v1_library_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(&format!(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL); {MIGRATION_1} INSERT INTO schema_meta VALUES (1);"
            ))
            .unwrap();
            c.execute(
                "INSERT INTO projects (name, created_at) VALUES ('old', 'x')",
                [],
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.list_projects().unwrap()[0].name, "old");
        let v: i64 = db
            .c()
            .query_row("SELECT version FROM schema_meta", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        drop(db);
        Db::open(&path).unwrap(); // reopening is a no-op
    }

    #[test]
    fn proposals_round_trip_with_decisions() {
        let (db, page) = setup();
        let prep = PrepSettings::enhance();
        let run = db
            .create_run(&NewRun {
                page_id: page,
                stage: "correct",
                options: serde_json::json!({"standard": "mlc"}),
                provider: "claude",
                model: None,
                effort: None,
                mode: "print",
                prompt_version: "correct/v1",
                prep: &prep,
            })
            .unwrap();
        assert_eq!(run.stage, "correct");
        assert_eq!(run.options["standard"], "mlc");
        let b = blocks("ရာသီဉတု");
        let v = db
            .insert_version(&NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &b,
                meta: &VersionMeta::default(),
                parent: None,
                current: Current::Always,
            })
            .unwrap();
        let p = |before: &str, after: &str, start| NewProposal {
            block_id: "b1".into(),
            start,
            end: start + 1,
            before: before.into(),
            after: after.into(),
            reason: "ocr".into(),
            kind: "ocr_error".into(),
        };
        db.insert_proposals(run.id, v.id, &[p("ဉ", "ဥ", 2), p("ရ", "ရ", 0)])
            .unwrap();
        let ps = db.proposals(run.id).unwrap();
        assert_eq!(ps.len(), 2);
        assert!(ps.iter().all(|x| x.accepted.is_none()));
        db.set_decisions(run.id, &[ps[0].id]).unwrap();
        let ps2 = db.proposals(run.id).unwrap();
        assert_eq!(ps2[0].accepted, Some(true));
        assert_eq!(ps2[1].accepted, Some(false));
        db.finish_run(run.id, "succeeded", None, None).unwrap();
        assert_eq!(db.latest_correction_run(page).unwrap().unwrap().id, run.id);
    }

    #[test]
    fn translations_glossary_and_chats_round_trip() {
        let (db, page) = setup();
        let project = db.project_of_page(page).unwrap();
        let blocks = vec![TBlock {
            id: "b1".into(),
            text: "The Teaching".into(),
        }];
        let missing = vec!["b2".to_string()];
        let t = db
            .insert_translation(&NewTranslation {
                page_id: page,
                run_id: None,
                direction: "my-en",
                register: "plain",
                source_version_id: None,
                blocks: &blocks,
                missing: &missing,
                edited: false,
                notes: "",
            })
            .unwrap();
        assert_eq!(t.missing, missing);
        assert_eq!(
            db.latest_translation(page, "my-en").unwrap().unwrap().id,
            t.id
        );
        assert!(db.latest_translation(page, "en-my").unwrap().is_none());

        let g = db
            .upsert_glossary(project, "ဓမ္မ", "dhamma", "the teaching")
            .unwrap();
        assert_eq!(
            db.upsert_glossary(project, "ဓမ္မ", "Dhamma", "").unwrap(),
            g,
            "same term updates"
        );
        assert_eq!(db.glossary(project).unwrap()[0].translation, "Dhamma");
        db.delete_glossary(g).unwrap();
        assert!(db.glossary(project).unwrap().is_empty());

        let chat = db.current_chat(project).unwrap();
        assert_eq!(db.current_chat(project).unwrap(), chat);
        db.add_message(chat, "user", "ဘာအကြောင်းလဲ", &serde_json::json!({}), None)
            .unwrap();
        db.add_message(
            chat,
            "assistant",
            "About the Buddha [p1:b1]",
            &serde_json::json!({"citations": ["p1:b1"]}),
            None,
        )
        .unwrap();
        let m = db.messages(chat).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].data["citations"][0], "p1:b1");
        assert_ne!(db.new_chat(project).unwrap(), chat);
    }

    #[test]
    fn refuses_newer_schema() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.db");
        drop(Db::open(&path).unwrap());
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE schema_meta SET version = 99", [])
            .unwrap();
        assert!(Db::open(&path).is_err());
    }
}
