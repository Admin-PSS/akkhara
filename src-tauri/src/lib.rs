pub mod analyze;
pub mod clean;
pub mod commands;
pub mod correction;
pub mod crosscheck;
pub mod db;
pub mod deskew;
pub mod docx;
pub mod epub;
pub mod error;
pub mod eval;
pub mod grapheme;
pub mod jobs;
pub mod layout;
pub mod layout_ai;
pub mod normalize;
pub mod pdf;
pub mod prep;
pub mod providers;
pub mod searchable;
pub mod service;
pub mod storage;
pub mod tiling;
pub mod transcript;
pub mod translate;
pub mod zawgyi;

use std::sync::Arc;
use tauri::{Emitter, Manager};

use commands::AppState;

pub const EVENT: &str = "akkhara:event";

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Dev builds only: a separate library for demos and screenshots.
            let dir = match std::env::var_os("AKKHARA_DATA_DIR") {
                Some(d) if cfg!(debug_assertions) => std::path::PathBuf::from(d),
                _ => app.path().app_data_dir()?,
            };
            std::fs::create_dir_all(&dir)?;
            let db = Arc::new(db::Db::open(&dir.join("library.db"))?);
            // Temp dirs left by a run that was interrupted by quitting the app.
            providers::sweep_stale_run_dirs(std::time::Duration::from_secs(3600));
            db.fail_interrupted_runs()?;
            let storage = Arc::new(storage::Storage::new(dir.join("storage"))?);
            let handle = app.handle().clone();
            let emit: jobs::Emit = Arc::new(move |e| {
                let _ = handle.emit(EVENT, e);
            });
            let pdb = db.clone();
            let provider_for: jobs::ProviderFor = Arc::new(move |id| commands::provider(&pdb, id));
            let jobs = jobs::Jobs::start(db.clone(), storage.clone(), provider_for, emit.clone());
            app.manage(AppState {
                data_dir: dir.clone(),
                eval_cancel: Arc::new(std::sync::Mutex::new(None)),
                layout_cancel: Arc::new(std::sync::Mutex::new(None)),
                db,
                storage,
                jobs,
                emit,
                pdfium_dirs: pdf::search_dirs(app.path().resource_dir().ok()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::list_projects,
            commands::create_project,
            commands::rename_project,
            commands::delete_project,
            commands::list_pages,
            commands::import_files,
            commands::import_pdf,
            commands::import_image_data,
            commands::delete_page,
            commands::layout_rows,
            commands::apply_layout,
            commands::layout_cut,
            commands::page_thumb,
            commands::layout_ai_start,
            commands::layout_ai_cancel,
            commands::unsplit_page,
            commands::straighten_pages,
            commands::detect_deskew,
            commands::page_image,
            commands::set_prep,
            commands::provider_status,
            commands::list_models,
            commands::set_provider_path,
            commands::transcribe,
            commands::crosscheck,
            commands::cancel_run,
            commands::retry_run,
            commands::correct,
            commands::list_corrections,
            commands::apply_corrections,
            commands::recent_runs,
            commands::current_version,
            commands::list_versions,
            commands::set_current_version,
            commands::save_edit,
            commands::page_text,
            commands::project_text,
            commands::export_txt,
            commands::export_docx,
            commands::export_pdf,
            commands::export_epub,
            commands::eval_start,
            commands::eval_cancel,
            commands::eval_reports,
            commands::eval_markdown,
            commands::translate,
            commands::translation,
            commands::save_translation,
            commands::glossary,
            commands::glossary_upsert,
            commands::glossary_update,
            commands::glossary_delete,
            commands::analyze,
            commands::chat,
            commands::new_chat,
            commands::to_zawgyi,
            commands::from_zawgyi,
            commands::get_settings,
            commands::set_setting,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Akkhara");
}
