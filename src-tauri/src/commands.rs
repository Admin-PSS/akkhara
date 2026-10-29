//! Typed Tauri commands: the frontend's only way to reach data and files.
//! All work runs on blocking threads so the UI never stalls.

use base64::Engine;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::ipc::Response;
use tauri::State;

use crate::correction;
use crate::db::{Db, NewRun, Page, ProjectSummary, Run, Version};
use crate::error::{msg, AppError, Result};
use crate::jobs::Jobs;
use crate::prep::PrepSettings;
use crate::providers::{
    self, claude::Claude, codex::Codex, copilot::Copilot, ModelInfo, OcrProvider, ProviderId,
    ProviderStatus,
};
use crate::service::{self, BlockEdit};
use crate::storage::Storage;

pub struct AppState {
    pub db: Arc<Db>,
    pub storage: Arc<Storage>,
    pub jobs: Jobs,
    pub emit: crate::jobs::Emit,
    /// Folders to look for the bundled PDFium library.
    pub pdfium_dirs: Vec<PathBuf>,
    /// App data folder (evaluation reports live in `evals/`).
    pub data_dir: PathBuf,
    /// Cancel flag of the running evaluation, if any.
    pub eval_cancel: Arc<std::sync::Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>>,
    /// Cancel flag of the running AI layout check, if any.
    pub layout_cancel: Arc<std::sync::Mutex<Option<Arc<std::sync::atomic::AtomicBool>>>>,
}

pub fn provider(db: &Db, id: ProviderId) -> Box<dyn OcrProvider> {
    let override_path = db
        .get_setting(&format!("provider_path.{}", id.as_str()))
        .ok()
        .flatten();
    match id {
        ProviderId::Claude => Box::new(Claude { override_path }),
        ProviderId::Codex => Box::new(Codex { override_path }),
        ProviderId::Copilot => Box::new(Copilot { override_path }),
        ProviderId::Anthropic => Box::new(providers::api::ApiProvider {
            api: providers::api::Api::Anthropic,
        }),
        ProviderId::OpenAi => Box::new(providers::api::ApiProvider {
            api: providers::api::Api::OpenAi,
        }),
        ProviderId::Gemini => Box::new(providers::api::ApiProvider {
            api: providers::api::Api::Gemini,
        }),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| msg(format!("task failed: {e}")))?
}

fn parse_provider(s: &str) -> Result<ProviderId> {
    ProviderId::parse(s).ok_or_else(|| msg(format!("unknown provider {s}")))
}

#[derive(Serialize)]
pub struct AppInfo {
    version: String,
    data_dir: String,
    prompt_version: String,
}

#[tauri::command]
pub async fn app_info(state: State<'_, AppState>) -> Result<AppInfo> {
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        data_dir: state.storage.root().display().to_string(),
        prompt_version: providers::PROMPT_VERSION.into(),
    })
}

// ---- projects

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<ProjectSummary>> {
    let db = state.db.clone();
    blocking(move || db.list_projects()).await
}

#[tauri::command]
pub async fn create_project(state: State<'_, AppState>, name: String) -> Result<i64> {
    if name.trim().is_empty() {
        return Err(msg("Name is empty."));
    }
    let db = state.db.clone();
    blocking(move || db.create_project(&name)).await
}

#[tauri::command]
pub async fn rename_project(state: State<'_, AppState>, id: i64, name: String) -> Result<()> {
    if name.trim().is_empty() {
        return Err(msg("Name is empty."));
    }
    let db = state.db.clone();
    blocking(move || db.rename_project(id, &name)).await
}

/// Deletes the project and the app's copies of its images. Original files
/// elsewhere on disk are never touched.
#[tauri::command]
pub async fn delete_project(state: State<'_, AppState>, id: i64) -> Result<()> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        db.delete_project(id)?;
        st.collect_garbage(&db.referenced_images()?)?;
        Ok(())
    })
    .await
}

// ---- pages

#[tauri::command]
pub async fn list_pages(state: State<'_, AppState>, project_id: i64) -> Result<Vec<Page>> {
    let db = state.db.clone();
    blocking(move || db.list_pages(project_id)).await
}

#[derive(Serialize)]
pub struct ImportReport {
    added: Vec<i64>,
    errors: Vec<ImportError>,
}

#[derive(Serialize)]
pub struct ImportError {
    name: String,
    error: String,
}

fn default_prep(db: &Db) -> PrepSettings {
    match db.get_setting("run.prep").ok().flatten().as_deref() {
        Some("none") => PrepSettings::none(),
        _ => PrepSettings::enhance(),
    }
}

#[tauri::command]
pub async fn import_files(
    state: State<'_, AppState>,
    project_id: i64,
    paths: Vec<String>,
) -> Result<ImportReport> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        let prep = default_prep(&db);
        let mut report = ImportReport {
            added: vec![],
            errors: vec![],
        };
        for p in paths {
            let path = PathBuf::from(&p);
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.clone());
            match st
                .import_file(&path)
                .and_then(|img| db.add_page(project_id, &img, Some(&p), &name, &prep))
            {
                Ok(id) => report.added.push(id),
                Err(e) => report.errors.push(ImportError {
                    name,
                    error: e.to_string(),
                }),
            }
        }
        Ok(report)
    })
    .await
}

/// Import a PDF: one page per PDF page, rendered at `dpi`. Progress is
/// reported with `import_progress` events. The PDF itself is only read.
#[tauri::command]
pub async fn import_pdf(
    state: State<'_, AppState>,
    project_id: i64,
    path: String,
    dpi: u32,
) -> Result<ImportReport> {
    let (db, st, emit, dirs) = (
        state.db.clone(),
        state.storage.clone(),
        state.emit.clone(),
        state.pdfium_dirs.clone(),
    );
    blocking(move || {
        let pdfium = crate::pdf::load(&dirs)?;
        let src = PathBuf::from(&path);
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        let prep = default_prep(&db);
        let mut report = ImportReport {
            added: vec![],
            errors: vec![],
        };
        crate::pdf::render_pages(pdfium, &src, dpi, |i, total, img| {
            let mut png = std::io::Cursor::new(Vec::new());
            img.write_to(&mut png, image::ImageFormat::Png)?;
            let label = format!("{name} — p. {}", i + 1);
            match st
                .import_bytes(png.get_ref())
                .and_then(|s| db.add_page(project_id, &s, Some(&path), &label, &prep))
            {
                Ok(id) => report.added.push(id),
                Err(e) => report.errors.push(ImportError {
                    name: label,
                    error: e.to_string(),
                }),
            }
            emit(crate::jobs::Event::ImportProgress {
                project_id,
                done: i + 1,
                total,
            });
            Ok(())
        })?;
        Ok(report)
    })
    .await
}

/// Pasted image (clipboard), sent as base64.
#[tauri::command]
pub async fn import_image_data(
    state: State<'_, AppState>,
    project_id: i64,
    name: String,
    data_base64: String,
) -> Result<i64> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data_base64.as_bytes())
            .map_err(|_| msg("Pasted data is not an image."))?;
        let img = st.import_bytes(&bytes)?;
        db.add_page(project_id, &img, None, &name, &default_prep(&db))
    })
    .await
}

#[tauri::command]
pub async fn delete_page(state: State<'_, AppState>, page_id: i64) -> Result<()> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        db.delete_page(page_id)?;
        st.collect_garbage(&db.referenced_images()?)?;
        Ok(())
    })
    .await
}

/// Split review grid: the proposed cut for every page of the project.
#[tauri::command]
pub async fn layout_rows(
    state: State<'_, AppState>,
    project_id: i64,
) -> Result<Vec<crate::service::LayoutRow>> {
    let (db, st, emit) = (state.db.clone(), state.storage.clone(), state.emit.clone());
    blocking(move || {
        crate::service::layout_rows(&db, &st, project_id, &|done, total| {
            emit(crate::jobs::Event::LayoutProgress {
                project_id,
                done,
                total,
            })
        })
    })
    .await
}

/// Turn and cut pages. Cut scans are kept so a split can be undone.
#[tauri::command]
pub async fn apply_layout(
    state: State<'_, AppState>,
    items: Vec<crate::service::LayoutItem>,
) -> Result<crate::service::LayoutReport> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || crate::service::apply_layout(&db, &st, &items)).await
}

/// The proposed cut for a page turned `rotate` degrees (after the user turns it).
#[tauri::command]
pub async fn layout_cut(
    state: State<'_, AppState>,
    page_id: i64,
    rotate: u16,
) -> Result<crate::layout::Guess> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        let page = db.page(page_id)?;
        crate::service::layout_guess(&db, &st, &page.image_file, rotate % 360)
    })
    .await
}

/// Page image at most `max` px, turned `rotate` degrees (layout review grid).
#[tauri::command]
pub async fn page_thumb(
    state: State<'_, AppState>,
    page_id: i64,
    rotate: u16,
    max: u32,
) -> Result<Response> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        let page = db.page(page_id)?;
        let path = st.thumbnail(&page.image_file, max.clamp(120, 2400))?;
        let img = image::open(&path)?;
        let mut out = std::io::Cursor::new(Vec::new());
        crate::layout::rotate(&img, rotate % 360).write_to(&mut out, image::ImageFormat::Jpeg)?;
        Ok(Response::new(out.into_inner()))
    })
    .await
}

/// Start the AI layout check (rotation, spreads, covers) on these pages in the
/// background. Progress and the end arrive as events.
#[tauri::command]
pub async fn layout_ai_start(
    state: State<'_, AppState>,
    project_id: i64,
    page_ids: Vec<i64>,
    provider_id: String,
    model: Option<String>,
) -> Result<()> {
    use std::sync::atomic::AtomicBool;
    let id = parse_provider(&provider_id)?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = state
            .layout_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(msg("A layout check is already running."));
        }
        *slot = Some(cancel.clone());
    }
    let (db, st, emit, slot) = (
        state.db.clone(),
        state.storage.clone(),
        state.emit.clone(),
        state.layout_cancel.clone(),
    );
    std::thread::spawn(move || {
        let p = provider(&db, id);
        let req = crate::layout_ai::CheckRequest {
            provider: &*p,
            model: model.as_deref(),
            effort: None,
        };
        let r =
            crate::service::layout_ai_check(&db, &st, &req, &page_ids, &cancel, &|done, total| {
                emit(crate::jobs::Event::LayoutAiProgress {
                    project_id,
                    done,
                    total,
                })
            });
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let (checked, errors) = match r {
            Ok(v) => v,
            Err(e) => (0, vec![e.to_string()]),
        };
        emit(crate::jobs::Event::LayoutAiDone {
            project_id,
            checked,
            errors,
            cancelled: cancel.load(std::sync::atomic::Ordering::SeqCst),
        });
    });
    Ok(())
}

#[tauri::command]
pub async fn layout_ai_cancel(state: State<'_, AppState>) -> Result<()> {
    if let Some(c) = state
        .layout_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        c.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    Ok(())
}

/// Straighten every page that has no straightening turn yet.
#[tauri::command]
pub async fn straighten_pages(
    state: State<'_, AppState>,
    project_id: i64,
) -> Result<crate::service::StraightenReport> {
    let (db, st, emit) = (state.db.clone(), state.storage.clone(), state.emit.clone());
    blocking(move || {
        crate::service::straighten(&db, &st, project_id, &|done, total| {
            emit(crate::jobs::Event::StraightenProgress {
                project_id,
                done,
                total,
            })
        })
    })
    .await
}

/// The turn that would straighten one page (null: no lines of text found).
#[tauri::command]
pub async fn detect_deskew(state: State<'_, AppState>, page_id: i64) -> Result<Option<f32>> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || crate::service::detect_deskew(&st, &db.page(page_id)?)).await
}

/// Undo a split: the pages cut from one scan become the scan again.
#[tauri::command]
pub async fn unsplit_page(state: State<'_, AppState>, page_id: i64) -> Result<i64> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        let id = crate::service::unsplit(&db, &st, page_id)?;
        st.collect_garbage(&db.referenced_images()?)?;
        Ok(id)
    })
    .await
}

/// Image bytes for display: "original", "prepared", "rotated", "clean" or
/// "thumb".
#[tauri::command]
pub async fn page_image(
    state: State<'_, AppState>,
    page_id: i64,
    kind: String,
) -> Result<Response> {
    let (db, st) = (state.db.clone(), state.storage.clone());
    blocking(move || {
        let page = db.page(page_id)?;
        let path = match kind.as_str() {
            "original" => st.prepared(&page.image_file, &PrepSettings::none())?,
            "prepared" => st.prepared(&page.image_file, &page.prep)?,
            // Crop boxes are drawn on this: rotation and straightening
            // applied, nothing else.
            "rotated" => st.prepared(
                &page.image_file,
                &PrepSettings {
                    crop: None,
                    ..page.prep.geometry()
                },
            )?,
            // What a book export with cleaned pages uses.
            "clean" => st.cleaned(&page.image_file, &page.prep)?,
            "thumb" => st.thumbnail(&page.image_file, 240)?,
            _ => return Err(msg("bad image kind")),
        };
        Ok(Response::new(std::fs::read(path)?))
    })
    .await
}

#[tauri::command]
pub async fn set_prep(
    state: State<'_, AppState>,
    page_ids: Vec<i64>,
    prep: PrepSettings,
) -> Result<()> {
    if ![0, 90, 180, 270].contains(&prep.rotate) {
        return Err(msg("Rotation must be 0, 90, 180 or 270."));
    }
    if !prep.deskew.is_finite() || prep.deskew.abs() > crate::deskew::MAX_ANGLE {
        return Err(msg(format!(
            "Straightening must be between -{0}° and {0}°.",
            crate::deskew::MAX_ANGLE
        )));
    }
    let db = state.db.clone();
    blocking(move || {
        page_ids
            .iter()
            .try_for_each(|id| db.set_page_prep(*id, &prep))
    })
    .await
}

// ---- providers

#[tauri::command]
pub async fn provider_status(state: State<'_, AppState>) -> Result<Vec<ProviderStatus>> {
    let db = state.db.clone();
    blocking(move || {
        Ok([
            ProviderId::Claude,
            ProviderId::Codex,
            ProviderId::Copilot,
            ProviderId::Anthropic,
            ProviderId::OpenAi,
            ProviderId::Gemini,
        ]
        .iter()
        .map(|id| provider(&db, *id).check())
        .collect())
    })
    .await
}

#[tauri::command]
pub async fn list_models(
    state: State<'_, AppState>,
    provider_id: String,
) -> Result<Vec<ModelInfo>> {
    let db = state.db.clone();
    let id = parse_provider(&provider_id)?;
    blocking(move || Ok(provider(&db, id).list_models())).await
}

#[tauri::command]
pub async fn set_provider_path(
    state: State<'_, AppState>,
    provider_id: String,
    path: Option<String>,
) -> Result<()> {
    let id = parse_provider(&provider_id)?;
    if let Some(p) = &path {
        if !Path::new(p).is_file() {
            return Err(msg("That file does not exist."));
        }
    }
    let db = state.db.clone();
    blocking(move || {
        db.set_setting(
            &format!("provider_path.{}", id.as_str()),
            path.as_deref().unwrap_or(""),
        )
    })
    .await
}

// ---- runs

#[tauri::command]
pub async fn transcribe(
    state: State<'_, AppState>,
    page_ids: Vec<i64>,
    provider_id: String,
    model: Option<String>,
    effort: Option<String>,
    mode: String,
) -> Result<Vec<Run>> {
    let id = parse_provider(&provider_id)?;
    if !providers::MODE_IDS.contains(&mode.as_str()) {
        return Err(msg(format!("unknown mode {mode}")));
    }
    let db = state.db.clone();
    let runs = blocking(move || {
        let mut runs = Vec::new();
        for pid in page_ids {
            let page = db.page(pid)?;
            runs.push(db.create_run(&NewRun {
                stage: "transcribe",
                options: serde_json::Value::Null,
                page_id: pid,
                provider: id.as_str(),
                model: model.as_deref(),
                effort: effort.as_deref(),
                mode: &mode,
                prompt_version: providers::PROMPT_VERSION,
                prep: &page.prep,
            })?);
        }
        Ok(runs)
    })
    .await?;
    for r in &runs {
        state.jobs.enqueue(r.id);
    }
    Ok(runs)
}

/// Stage G: transcribe with a second provider (or the same one on the other
/// preparation) and mark where the two readings disagree.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn crosscheck(
    state: State<'_, AppState>,
    page_ids: Vec<i64>,
    provider_id: String,
    model: Option<String>,
    mode: String,
    provider_b: String,
    model_b: Option<String>,
    prep_b: String,
) -> Result<Vec<Run>> {
    let id = parse_provider(&provider_id)?;
    parse_provider(&provider_b)?;
    if !providers::MODE_IDS.contains(&mode.as_str()) {
        return Err(msg(format!("unknown mode {mode}")));
    }
    if !["same", "none", "enhance", "other"].contains(&prep_b.as_str()) {
        return Err(msg(format!("unknown preparation {prep_b}")));
    }
    let db = state.db.clone();
    let runs = blocking(move || {
        let mut runs = Vec::new();
        for pid in page_ids {
            let page = db.page(pid)?;
            runs.push(db.create_run(&NewRun {
                page_id: pid,
                stage: "crosscheck",
                options: serde_json::json!({"provider_b": provider_b, "model_b": model_b, "prep_b": prep_b}),
                provider: id.as_str(),
                model: model.as_deref(),
                effort: None,
                mode: &mode,
                prompt_version: providers::PROMPT_VERSION,
                prep: &page.prep,
            })?);
        }
        Ok(runs)
    })
    .await?;
    for r in &runs {
        state.jobs.enqueue(r.id);
    }
    Ok(runs)
}

#[tauri::command]
pub async fn cancel_run(state: State<'_, AppState>, run_id: i64) -> Result<()> {
    state.jobs.cancel(run_id)
}

/// Run again with the same settings (and the page's current preparation).
#[tauri::command]
pub async fn retry_run(state: State<'_, AppState>, run_id: i64) -> Result<Run> {
    let db = state.db.clone();
    let run = blocking(move || {
        let old = db.run(run_id)?;
        let page = db.page(old.page_id)?;
        let mut options = old.options.clone();
        let prompt_version = match old.stage.as_str() {
            "correct" => {
                // Propose against today's text, not the text of the failed run.
                let cur = db
                    .current_version(old.page_id)?
                    .ok_or_else(|| msg("Transcribe this page first."))?;
                options["base_version_id"] = cur.id.into();
                providers::CORRECT_PROMPT_VERSION
            }
            "translate" => crate::translate::PROMPT_VERSION,
            "analyze" => crate::analyze::PROMPT_VERSION,
            _ => providers::PROMPT_VERSION,
        };
        db.create_run(&NewRun {
            stage: &old.stage,
            options,
            page_id: old.page_id,
            provider: &old.provider,
            model: old.model.as_deref(),
            effort: old.effort.as_deref(),
            mode: &old.mode,
            prompt_version,
            prep: &page.prep,
        })
    })
    .await?;
    state.jobs.enqueue(run.id);
    Ok(run)
}

// ---- correction (Stage D)

/// Queue correction runs. Pages without text are reported, not queued.
#[tauri::command]
pub async fn correct(
    state: State<'_, AppState>,
    page_ids: Vec<i64>,
    provider_id: String,
    model: Option<String>,
    standard: String,
    reason_lang: String,
) -> Result<Vec<Run>> {
    let id = parse_provider(&provider_id)?;
    if !providers::STANDARD_IDS.contains(&standard.as_str()) {
        return Err(msg(format!("unknown spelling standard {standard}")));
    }
    let db = state.db.clone();
    let runs = blocking(move || {
        let mut runs = Vec::new();
        for pid in page_ids {
            let page = db.page(pid)?;
            let Some(cur) = db.current_version(pid)? else { continue };
            runs.push(db.create_run(&NewRun {
                page_id: pid,
                stage: "correct",
                options: serde_json::json!({"standard": standard, "reason_lang": reason_lang, "base_version_id": cur.id}),
                provider: id.as_str(),
                model: model.as_deref(),
                effort: None,
                mode: "print",
                prompt_version: providers::CORRECT_PROMPT_VERSION,
                prep: &page.prep,
            })?);
        }
        Ok(runs)
    })
    .await?;
    for r in &runs {
        state.jobs.enqueue(r.id);
    }
    Ok(runs)
}

#[derive(Serialize)]
pub struct Corrections {
    run: Run,
    proposals: Vec<correction::ProposalView>,
    /// Proposals refer to this version; the page may have moved on since.
    base_version_id: i64,
    current_version_id: Option<i64>,
    dropped: Vec<String>,
}

/// The latest finished correction run for a page, with its proposals.
#[tauri::command]
pub async fn list_corrections(
    state: State<'_, AppState>,
    page_id: i64,
) -> Result<Option<Corrections>> {
    let db = state.db.clone();
    blocking(move || {
        let Some(run) = db.latest_correction_run(page_id)? else {
            return Ok(None);
        };
        let base_version_id = run
            .options
            .get("base_version_id")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let current = db.current_version(page_id)?;
        let proposals = match &current {
            Some(cur) => db
                .proposals(run.id)?
                .into_iter()
                .map(|p| correction::view(p, cur))
                .collect(),
            None => vec![],
        };
        let dropped = db
            .run_usage(run.id)?
            .and_then(|u| u.get("dropped").cloned())
            .and_then(|d| serde_json::from_value(d).ok())
            .unwrap_or_default();
        Ok(Some(Corrections {
            base_version_id,
            current_version_id: current.map(|c| c.id),
            proposals,
            run,
            dropped,
        }))
    })
    .await
}

#[tauri::command]
pub async fn apply_corrections(
    state: State<'_, AppState>,
    page_id: i64,
    run_id: i64,
    accepted: Vec<i64>,
) -> Result<correction::ApplyReport> {
    let db = state.db.clone();
    blocking(move || correction::apply(&db, page_id, run_id, &accepted)).await
}

#[tauri::command]
pub async fn recent_runs(state: State<'_, AppState>) -> Result<Vec<Run>> {
    let db = state.db.clone();
    blocking(move || db.recent_runs()).await
}

// ---- versions and text

#[tauri::command]
pub async fn current_version(state: State<'_, AppState>, page_id: i64) -> Result<Option<Version>> {
    let db = state.db.clone();
    blocking(move || db.current_version(page_id)).await
}

#[tauri::command]
pub async fn list_versions(state: State<'_, AppState>, page_id: i64) -> Result<Vec<Version>> {
    let db = state.db.clone();
    blocking(move || db.list_versions(page_id)).await
}

#[tauri::command]
pub async fn set_current_version(state: State<'_, AppState>, version_id: i64) -> Result<()> {
    let db = state.db.clone();
    blocking(move || db.set_current_version(version_id)).await
}

#[tauri::command]
pub async fn save_edit(
    state: State<'_, AppState>,
    page_id: i64,
    base_version_id: i64,
    edits: Vec<BlockEdit>,
) -> Result<Version> {
    let db = state.db.clone();
    blocking(move || service::save_edit(&db, page_id, base_version_id, &edits)).await
}

#[tauri::command]
pub async fn page_text(state: State<'_, AppState>, page_id: i64) -> Result<String> {
    let db = state.db.clone();
    blocking(move || service::page_text(&db, page_id)).await
}

#[tauri::command]
pub async fn project_text(
    state: State<'_, AppState>,
    project_id: i64,
    page_breaks: bool,
    content: String,
    direction: String,
) -> Result<String> {
    let db = state.db.clone();
    blocking(move || {
        service::project_text(
            &db,
            project_id,
            page_breaks,
            &service::Content::parse(&content, &direction)?,
        )
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_txt(
    state: State<'_, AppState>,
    project_id: i64,
    path: String,
    page_breaks: bool,
    zawgyi: bool,
    content: String,
    direction: String,
) -> Result<()> {
    let db = state.db.clone();
    blocking(move || {
        let c = service::Content::parse(&content, &direction)?;
        service::export_txt(&db, project_id, Path::new(&path), page_breaks, zawgyi, &c)
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_docx(
    state: State<'_, AppState>,
    project_id: i64,
    path: String,
    page_breaks: bool,
    font: String,
    content: String,
    direction: String,
) -> Result<()> {
    let db = state.db.clone();
    blocking(move || {
        let c = service::Content::parse(&content, &direction)?;
        service::export_docx(&db, project_id, Path::new(&path), page_breaks, &font, &c)
    })
    .await
}

/// Searchable PDF: page images with the transcript as an invisible text layer.
/// `clean`: cleaned page images instead of the pages as scanned.
#[tauri::command]
pub async fn export_pdf(
    state: State<'_, AppState>,
    project_id: i64,
    path: String,
    clean: bool,
) -> Result<()> {
    let (db, st, dirs, emit) = (
        state.db.clone(),
        state.storage.clone(),
        state.pdfium_dirs.clone(),
        state.emit.clone(),
    );
    blocking(move || {
        let pdfium = crate::pdf::load(&dirs)?;
        let progress = export_progress(emit, project_id);
        service::export_pdf(
            &db,
            &st,
            pdfium,
            project_id,
            Path::new(&path),
            clean,
            &progress,
        )
    })
    .await
}

/// Fixed-layout EPUB: page images with selectable transparent text.
/// `clean`: cleaned page images instead of the pages as scanned.
#[tauri::command]
pub async fn export_epub(
    state: State<'_, AppState>,
    project_id: i64,
    path: String,
    clean: bool,
) -> Result<()> {
    let (db, st, emit) = (state.db.clone(), state.storage.clone(), state.emit.clone());
    blocking(move || {
        let progress = export_progress(emit, project_id);
        service::export_epub(&db, &st, project_id, Path::new(&path), clean, &progress)
    })
    .await
}

/// Page counter for the export dialog.
fn export_progress(emit: crate::jobs::Emit, project_id: i64) -> impl Fn(usize, usize) {
    move |done, total| {
        emit(crate::jobs::Event::ExportProgress {
            project_id,
            done,
            total,
        })
    }
}

// ---- test-set evaluation (dev tools, SPEC §11)

/// Start evaluating a test-set folder in the background. Progress and the
/// final report arrive as events; the report is also saved under evals/.
#[tauri::command]
pub async fn eval_start(
    state: State<'_, AppState>,
    folder: String,
    provider_id: String,
    model: Option<String>,
    prep: String,
) -> Result<usize> {
    use std::sync::atomic::AtomicBool;
    let id = parse_provider(&provider_id)?;
    if !["enhance", "none"].contains(&prep.as_str()) {
        return Err(msg("prep must be enhance or none"));
    }
    let items = crate::eval::discover(Path::new(&folder))?;
    let total = items.len();
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = state.eval_cancel.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(msg("An evaluation is already running."));
        }
        *slot = Some(cancel.clone());
    }
    let (db, emit, dir) = (
        state.db.clone(),
        state.emit.clone(),
        state.data_dir.join("evals"),
    );
    let slot = state.eval_cancel.clone();
    std::thread::spawn(move || {
        let cfg = crate::eval::Config {
            provider: id.as_str().into(),
            model,
            prep,
        };
        let p = provider(&db, id);
        let started = crate::db::now();
        let mut pages = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let score = crate::eval::score_page(&*p, item, &cfg, &cancel);
            emit(crate::jobs::Event::EvalProgress {
                done: i + 1,
                total: items.len(),
                page: Box::new(score.clone()),
            });
            pages.push(score);
        }
        let cancelled = cancel.load(std::sync::atomic::Ordering::SeqCst);
        let report =
            crate::eval::summarize(cfg, Path::new(&folder), started.clone(), pages, cancelled);
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{}.json", started.replace([':', '.'], "-")));
        let _ = std::fs::write(
            &path,
            serde_json::to_string_pretty(&report).unwrap_or_default(),
        );
        emit(crate::jobs::Event::EvalDone {
            report: Box::new(report),
            path: path.display().to_string(),
        });
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    });
    Ok(total)
}

#[tauri::command]
pub async fn eval_cancel(state: State<'_, AppState>) -> Result<()> {
    if let Some(c) = state
        .eval_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        c.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    Ok(())
}

/// Saved reports, newest first (at most 30).
#[tauri::command]
pub async fn eval_reports(state: State<'_, AppState>) -> Result<Vec<crate::eval::Report>> {
    let dir = state.data_dir.join("evals");
    blocking(move || {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files.sort();
        files.reverse();
        Ok(files
            .iter()
            .take(30)
            .filter_map(|f| serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok())
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn eval_markdown(report: crate::eval::Report) -> Result<String> {
    Ok(crate::eval::markdown(&report))
}

// ---- translation (Stage E)

#[tauri::command]
pub async fn translate(
    state: State<'_, AppState>,
    page_ids: Vec<i64>,
    provider_id: String,
    model: Option<String>,
    direction: String,
    register: String,
    pali: String,
) -> Result<Vec<Run>> {
    let id = parse_provider(&provider_id)?;
    let opts = crate::translate::Options {
        direction,
        register,
        pali,
    };
    opts.validate().map_err(msg)?;
    let db = state.db.clone();
    let runs = blocking(move || {
        let mut runs = Vec::new();
        for pid in page_ids {
            let page = db.page(pid)?;
            if db.current_version(pid)?.is_none() {
                continue;
            }
            runs.push(db.create_run(&NewRun {
                page_id: pid,
                stage: "translate",
                options: serde_json::json!({"direction": opts.direction, "register": opts.register, "pali": opts.pali}),
                provider: id.as_str(),
                model: model.as_deref(),
                effort: None,
                mode: "print",
                prompt_version: crate::translate::PROMPT_VERSION,
                prep: &page.prep,
            })?);
        }
        Ok(runs)
    })
    .await?;
    for r in &runs {
        state.jobs.enqueue(r.id);
    }
    Ok(runs)
}

#[derive(Serialize)]
pub struct TranslationView {
    translation: crate::db::Translation,
    /// The page text changed since this translation was made.
    stale: bool,
}

#[tauri::command]
pub async fn translation(
    state: State<'_, AppState>,
    page_id: i64,
    direction: String,
) -> Result<Option<TranslationView>> {
    let db = state.db.clone();
    blocking(move || {
        let Some(t) = db.latest_translation(page_id, &direction)? else {
            return Ok(None);
        };
        let current = db.current_version(page_id)?.map(|v| v.id);
        Ok(Some(TranslationView {
            stale: current != t.source_version_id,
            translation: t,
        }))
    })
    .await
}

#[tauri::command]
pub async fn save_translation(
    state: State<'_, AppState>,
    page_id: i64,
    direction: String,
    edits: Vec<BlockEdit>,
) -> Result<crate::db::Translation> {
    let db = state.db.clone();
    blocking(move || service::save_translation(&db, page_id, &direction, &edits)).await
}

// ---- glossary

#[tauri::command]
pub async fn glossary(
    state: State<'_, AppState>,
    project_id: i64,
) -> Result<Vec<crate::db::GlossaryEntry>> {
    let db = state.db.clone();
    blocking(move || db.glossary(project_id)).await
}

#[tauri::command]
pub async fn glossary_upsert(
    state: State<'_, AppState>,
    project_id: i64,
    term: String,
    translation: String,
    note: String,
) -> Result<i64> {
    if term.trim().is_empty() {
        return Err(msg("The term is empty."));
    }
    let db = state.db.clone();
    blocking(move || db.upsert_glossary(project_id, &term, &translation, &note)).await
}

#[tauri::command]
pub async fn glossary_update(
    state: State<'_, AppState>,
    id: i64,
    term: String,
    translation: String,
    note: String,
) -> Result<()> {
    if term.trim().is_empty() {
        return Err(msg("The term is empty."));
    }
    let db = state.db.clone();
    blocking(move || db.update_glossary(id, &term, &translation, &note)).await
}

#[tauri::command]
pub async fn glossary_delete(state: State<'_, AppState>, id: i64) -> Result<()> {
    let db = state.db.clone();
    blocking(move || db.delete_glossary(id)).await
}

// ---- analysis (Stage F)

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn analyze(
    state: State<'_, AppState>,
    project_id: i64,
    page_ids: Vec<i64>,
    task: String,
    question: String,
    focus: Vec<String>,
    provider_id: String,
    model: Option<String>,
    lang: String,
) -> Result<Run> {
    let id = parse_provider(&provider_id)?;
    if !crate::analyze::TASK_IDS.contains(&task.as_str()) {
        return Err(msg(format!("unknown task {task}")));
    }
    if task == "ask" && question.trim().is_empty() {
        return Err(msg("The question is empty."));
    }
    let db = state.db.clone();
    let run = blocking(move || {
        let first = *page_ids.first().ok_or_else(|| msg("No pages selected."))?;
        let page = db.page(first)?;
        if page.project_id != project_id {
            return Err(msg("Those pages belong to another project."));
        }
        let chat = db.current_chat(project_id)?;
        let shown = if task == "ask" { question.trim().to_string() } else { String::new() };
        db.add_message(chat, "user", &shown, &serde_json::json!({"task": task, "focus": focus, "pages": page_ids.len()}), None)?;
        db.create_run(&NewRun {
            page_id: first,
            stage: "analyze",
            options: serde_json::json!({"task": task, "question": question, "focus": focus, "page_ids": page_ids, "lang": lang, "chat_id": chat}),
            provider: id.as_str(),
            model: model.as_deref(),
            effort: None,
            mode: "print",
            prompt_version: crate::analyze::PROMPT_VERSION,
            prep: &page.prep,
        })
    })
    .await?;
    state.jobs.enqueue(run.id);
    Ok(run)
}

#[derive(Serialize)]
pub struct Chat {
    chat_id: i64,
    messages: Vec<crate::db::ChatMessage>,
}

#[tauri::command]
pub async fn chat(state: State<'_, AppState>, project_id: i64) -> Result<Chat> {
    let db = state.db.clone();
    blocking(move || {
        let chat_id = db.current_chat(project_id)?;
        Ok(Chat {
            chat_id,
            messages: db.messages(chat_id)?,
        })
    })
    .await
}

#[tauri::command]
pub async fn new_chat(state: State<'_, AppState>, project_id: i64) -> Result<i64> {
    let db = state.db.clone();
    blocking(move || db.new_chat(project_id)).await
}

/// Unicode → Zawgyi (for "copy as Zawgyi"). Unicode stays the stored form.
#[tauri::command]
pub async fn to_zawgyi(text: String) -> Result<String> {
    blocking(move || Ok(crate::zawgyi::unicode_to_zawgyi(&text))).await
}

/// Zawgyi → Unicode, only when the user asks (e.g. text they pasted).
#[tauri::command]
pub async fn from_zawgyi(text: String) -> Result<String> {
    blocking(move || Ok(crate::zawgyi::zawgyi_to_unicode(&text))).await
}

// ---- settings

const SETTING_KEYS: [&str; 16] = [
    "ui.lang",
    "ui.theme",
    "ui.myfont",
    "run.provider",
    "run.model",
    "run.mode",
    "run.effort",
    "run.prep",
    "export.font",
    "correct.standard",
    "import.dpi",
    "translate.direction",
    "translate.register",
    "translate.pali",
    "export.content",
    "run.crosscheck",
];

#[tauri::command]
pub async fn get_settings(
    state: State<'_, AppState>,
) -> Result<std::collections::HashMap<String, String>> {
    let db = state.db.clone();
    blocking(move || {
        let mut m = std::collections::HashMap::new();
        for k in SETTING_KEYS
            .iter()
            .copied()
            .chain(["provider_path.claude", "provider_path.codex"])
        {
            if let Some(v) = db.get_setting(k)? {
                m.insert(k.to_string(), v);
            }
        }
        Ok(m)
    })
    .await
}

#[tauri::command]
pub async fn set_setting(state: State<'_, AppState>, key: String, value: String) -> Result<()> {
    if !SETTING_KEYS.contains(&key.as_str()) {
        return Err(AppError::Msg(format!("unknown setting {key}")));
    }
    let db = state.db.clone();
    blocking(move || db.set_setting(&key, &value)).await
}
