//! Background job queue for transcription runs. Workers are plain threads;
//! each run is a row in `runs`, and results are written only on success, in
//! one transaction, so a cancel or crash never leaves a half-written version.

use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use crate::correction;
use crate::db::{Db, Run, VersionMeta};
use crate::normalize::{normalize_blocks, Level};
use crate::providers::{self, OcrProvider, ProviderId, RunError, StageRequest};
use crate::storage::Storage;
use crate::tiling;
use crate::transcript::Block;
use crate::{analyze, translate};

pub const WORKERS: usize = 2;
pub const RUN_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    RunUpdated {
        run: Box<Run>,
    },
    PageUpdated {
        page_id: i64,
    },
    ImportProgress {
        project_id: i64,
        done: usize,
        total: usize,
    },
    /// Split review: `done` pages of `total` checked for a spine.
    LayoutProgress {
        project_id: i64,
        done: usize,
        total: usize,
    },
    /// AI layout check: `done` pages of `total` checked.
    LayoutAiProgress {
        project_id: i64,
        done: usize,
        total: usize,
    },
    LayoutAiDone {
        project_id: i64,
        checked: usize,
        errors: Vec<String>,
        cancelled: bool,
    },
    /// PDF or EPUB export: `done` pages of `total` written.
    ExportProgress {
        project_id: i64,
        done: usize,
        total: usize,
    },
    /// Test-set evaluation progress (dev tools).
    EvalProgress {
        done: usize,
        total: usize,
        page: Box<crate::eval::PageScore>,
    },
    EvalDone {
        report: Box<crate::eval::Report>,
        path: String,
    },
}

pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;
pub type ProviderFor = Arc<dyn Fn(ProviderId) -> Box<dyn OcrProvider> + Send + Sync>;

struct Inner {
    queue: Mutex<VecDeque<i64>>,
    ready: Condvar,
    cancels: Mutex<HashMap<i64, Arc<AtomicBool>>>,
}

pub struct Jobs {
    inner: Arc<Inner>,
    db: Arc<Db>,
    emit: Emit,
}

impl Jobs {
    pub fn start(
        db: Arc<Db>,
        storage: Arc<Storage>,
        provider_for: ProviderFor,
        emit: Emit,
    ) -> Self {
        let inner = Arc::new(Inner {
            queue: Mutex::default(),
            ready: Condvar::new(),
            cancels: Mutex::default(),
        });
        for _ in 0..WORKERS {
            let (inner, db, storage, pf, emit) = (
                inner.clone(),
                db.clone(),
                storage.clone(),
                provider_for.clone(),
                emit.clone(),
            );
            std::thread::spawn(move || loop {
                let id = {
                    let mut q = inner.queue.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if let Some(id) = q.pop_front() {
                            break id;
                        }
                        q = inner.ready.wait(q).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let flag = inner
                    .cancels
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&id)
                    .cloned()
                    .unwrap_or_default();
                process(&db, &storage, &*pf, &emit, id, &flag);
                inner
                    .cancels
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
            });
        }
        Jobs { inner, db, emit }
    }

    pub fn enqueue(&self, run_id: i64) {
        self.inner
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(run_id, Arc::new(AtomicBool::new(false)));
        self.inner
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(run_id);
        self.inner.ready.notify_one();
    }

    /// Cancel a queued or running run. Running ones are killed by the worker.
    pub fn cancel(&self, run_id: i64) -> crate::error::Result<()> {
        let was_queued = {
            let mut q = self.inner.queue.lock().unwrap_or_else(|e| e.into_inner());
            let before = q.len();
            q.retain(|&x| x != run_id);
            q.len() != before
        };
        if was_queued {
            let run = self.db.finish_run(run_id, "cancelled", None, None)?;
            self.inner
                .cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&run_id);
            (self.emit)(Event::PageUpdated {
                page_id: run.page_id,
            });
            (self.emit)(Event::RunUpdated { run: Box::new(run) });
        } else if let Some(f) = self
            .inner
            .cancels
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&run_id)
        {
            f.store(true, Ordering::SeqCst);
        }
        Ok(())
    }
}

/// Transcribe strip by strip (checking for cancel between strips) and merge.
/// If any strip cannot be parsed, keep all raw text for review instead.
fn transcribe_tiled(
    provider: &dyn OcrProvider,
    req: &StageRequest,
    strips: &[(std::path::PathBuf, f64, f64)],
    cancel: &AtomicBool,
) -> Result<providers::StageResult, RunError> {
    let mut parts = Vec::new();
    let mut raws = Vec::new();
    let mut notes = vec![format!(
        "Transcribed in {} overlapping strips.",
        strips.len()
    )];
    let mut usage = Vec::new();
    for (i, (path, y0, y1)) in strips.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err(RunError::Cancelled);
        }
        let r = providers::transcribe(
            provider,
            &StageRequest {
                image: path,
                ..*req
            },
            cancel,
        )?;
        notes.extend(
            r.parse_notes
                .iter()
                .map(|n| format!("strip {}: {n}", i + 1)),
        );
        usage.push(r.usage);
        raws.push(r.raw_text);
        if let Some(t) = r.transcription {
            parts.push(((*y0, *y1), t));
        }
    }
    let transcription = (parts.len() == strips.len()).then(|| tiling::merge(parts));
    Ok(providers::StageResult {
        transcription,
        parse_notes: notes,
        raw_text: raws.join(
            "
",
        ),
        usage: serde_json::Value::Array(usage),
    })
}

fn opt<'a>(run: &'a Run, key: &str, default: &'a str) -> &'a str {
    run.options
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or(default)
}

/// Stage E: translate one page. Partial results are kept (checkpoint) and the
/// run is marked failed so the user can retry just the missing blocks.
fn translate_run(
    db: &Db,
    provider: &dyn OcrProvider,
    req: &StageRequest,
    run: &Run,
    cancel: &AtomicBool,
    finish: impl Fn(&str, Option<String>, Option<serde_json::Value>),
) {
    let opts = translate::Options {
        direction: opt(run, "direction", "my-en").into(),
        register: opt(run, "register", "formal").into(),
        pali: opt(run, "pali", "keep_with_gloss").into(),
    };
    let Ok(Some(source)) = db.current_version(run.page_id) else {
        return finish("failed", Some("Transcribe this page first.".into()), None);
    };
    let glossary = db
        .project_of_page(run.page_id)
        .and_then(|p| db.glossary(p))
        .unwrap_or_default();
    let previous = db
        .latest_translation(run.page_id, &opts.direction)
        .ok()
        .flatten();
    match translate::translate_page(
        provider,
        req,
        &opts,
        &glossary,
        &source,
        previous.as_ref(),
        cancel,
    ) {
        Err(RunError::Cancelled) => finish("cancelled", None, None),
        Err(e) => finish("failed", Some(e.to_string()), None),
        Ok(r) => {
            let saved = db.insert_translation(&crate::db::NewTranslation {
                page_id: run.page_id,
                run_id: Some(run.id),
                direction: &opts.direction,
                register: &opts.register,
                source_version_id: Some(source.id),
                blocks: &r.blocks,
                missing: &r.missing,
                edited: false,
                notes: &r.notes.join(" "),
            });
            match saved {
                Err(e) => finish("failed", Some(format!("Could not save the translation: {e}")), None),
                Ok(_) if r.missing.is_empty() => finish("succeeded", None, Some(r.usage)),
                Ok(_) => finish(
                    "failed",
                    Some(format!(
                        "Partly translated: {} of {} blocks are missing ({}). Press Retry to translate only those.",
                        r.missing.len(),
                        r.blocks.len(),
                        r.notes.last().cloned().unwrap_or_default()
                    )),
                    Some(r.usage),
                ),
            }
        }
    }
}

/// Stage F: answer one analysis request and post it to the project's chat.
fn analyze_run(
    db: &Db,
    provider: &dyn OcrProvider,
    req: &StageRequest,
    run: &Run,
    cancel: &AtomicBool,
    finish: impl Fn(&str, Option<String>, Option<serde_json::Value>),
) {
    let chat = run
        .options
        .get("chat_id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let fail = |m: String| {
        let _ = db.add_message(chat, "error", &m, &serde_json::json!({}), Some(run.id));
        finish("failed", Some(m), None)
    };
    let ids = |key: &str| -> Vec<serde_json::Value> {
        run.options
            .get(key)
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
    };
    let page_ids: Vec<i64> = ids("page_ids").iter().filter_map(|v| v.as_i64()).collect();
    let focus: Vec<String> = ids("focus")
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let task = opt(run, "task", "summarize");
    let doc = match analyze::document(db, &page_ids) {
        Ok(d) => d,
        Err(e) => return fail(e.to_string()),
    };
    // History: everything before this request's own question.
    let mut history = db.messages(chat).unwrap_or_default();
    if history.last().is_some_and(|m| m.role == "user") {
        history.pop();
    }
    let glossary = db
        .project_of_page(run.page_id)
        .and_then(|p| db.glossary(p))
        .unwrap_or_default();
    let request = analyze::Request {
        task,
        question: opt(run, "question", ""),
        focus: &focus,
        lang: opt(run, "lang", "en"),
    };
    let prompt = match analyze::build_prompt(&request, &glossary, &history, &doc) {
        Ok(p) => p,
        Err(e) => return fail(e),
    };
    match providers::text_call(provider, req, &prompt, cancel) {
        _ if cancel.load(Ordering::SeqCst) => finish("cancelled", None, None),
        Err(RunError::Cancelled) => finish("cancelled", None, None),
        Err(e) => fail(e.to_string()),
        Ok(out) => match analyze::parse(&out.text, &doc) {
            Err(e) => fail(format!("The provider's answer was not valid ({e}).")),
            Ok(a) => {
                let data = serde_json::json!({"task": task, "citations": a.citations, "terms": a.terms, "dropped_refs": a.dropped_refs});
                match db.add_message(chat, "assistant", &a.answer, &data, Some(run.id)) {
                    Ok(_) => finish("succeeded", None, Some(out.usage)),
                    Err(e) => finish(
                        "failed",
                        Some(format!("Could not save the answer: {e}")),
                        None,
                    ),
                }
            }
        },
    }
}

/// Stage D: ask for proposals against the version recorded at queue time.
/// Proposals are stored for review; the text itself is not touched.
fn correct_run(
    db: &Db,
    provider: &dyn OcrProvider,
    req: &StageRequest,
    run: &Run,
    cancel: &AtomicBool,
    finish: impl Fn(&str, Option<String>, Option<serde_json::Value>),
) {
    let base = run
        .options
        .get("base_version_id")
        .and_then(|v| v.as_i64())
        .map(|id| db.version(id));
    let Some(Ok(base)) = base else {
        return finish("failed", Some("Transcribe this page first.".into()), None);
    };
    let standard = run
        .options
        .get("standard")
        .and_then(|v| v.as_str())
        .unwrap_or("mlc");
    let lang = run
        .options
        .get("reason_lang")
        .and_then(|v| v.as_str())
        .unwrap_or("en");
    let prompt = match providers::build_correct_prompt(
        standard,
        lang,
        &correction::blocks_for_prompt(&base.blocks),
    ) {
        Ok(p) => p,
        Err(e) => return finish("failed", Some(e), None),
    };
    let result = providers::correct(provider, req, &prompt, cancel);
    if cancel.load(Ordering::SeqCst) {
        return finish("cancelled", None, None);
    }
    match result {
        Err(RunError::Cancelled) => finish("cancelled", None, None),
        Err(e) => finish("failed", Some(e.to_string()), None),
        Ok(out) => match correction::parse(&out.text, &base.blocks) {
            Err(e) => finish(
                "failed",
                Some(format!("The provider's answer was not valid ({e}).")),
                Some(out.usage),
            ),
            Ok((proposals, notes)) => match db.insert_proposals(run.id, base.id, &proposals) {
                Ok(()) => {
                    let usage = serde_json::json!({"usage": out.usage, "dropped": notes});
                    finish("succeeded", None, Some(usage))
                }
                Err(e) => finish(
                    "failed",
                    Some(format!("Could not save the proposals: {e}")),
                    None,
                ),
            },
        },
    }
}

/// Stage G: two readings of the page, disagreements marked as uncertain on
/// the first. Both must succeed; cancel or failure stores nothing.
#[allow(clippy::too_many_arguments)]
fn crosscheck_run(
    db: &Db,
    storage: &Storage,
    provider: &dyn OcrProvider,
    provider_for: &dyn Fn(ProviderId) -> Box<dyn OcrProvider>,
    req: &StageRequest,
    run: &Run,
    cancel: &AtomicBool,
    finish: impl Fn(&str, Option<String>, Option<serde_json::Value>),
) {
    use crate::prep::PrepSettings;
    let Some(pid_b) = ProviderId::parse(opt(run, "provider_b", "")) else {
        return finish(
            "failed",
            Some("Choose a second provider for the cross-check.".into()),
            None,
        );
    };
    let prep_b = match opt(run, "prep_b", "same") {
        // The preparation this page is not using: raw if enhanced, else enhanced.
        "other"
            if run.prep.grayscale
                || run.prep.auto_levels
                || run.prep.upscale
                || run.prep.sharpen =>
        {
            PrepSettings {
                rotate: run.prep.rotate,
                crop: run.prep.crop,
                ..PrepSettings::none()
            }
        }
        "other" => PrepSettings {
            rotate: run.prep.rotate,
            crop: run.prep.crop,
            ..PrepSettings::enhance()
        },
        "none" => PrepSettings {
            rotate: run.prep.rotate,
            crop: run.prep.crop,
            ..PrepSettings::none()
        },
        "enhance" => PrepSettings {
            rotate: run.prep.rotate,
            crop: run.prep.crop,
            ..PrepSettings::enhance()
        },
        _ => run.prep.clone(),
    };
    let image_b = match db
        .page(run.page_id)
        .and_then(|p| storage.prepared(&p.image_file, &prep_b))
    {
        Ok(p) => p,
        Err(e) => {
            return finish(
                "failed",
                Some(format!("Could not prepare the image: {e}")),
                None,
            )
        }
    };
    let model_b = run
        .options
        .get("model_b")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let req_b = StageRequest {
        image: &image_b,
        model: model_b.as_deref(),
        ..*req
    };
    let first = providers::transcribe(provider, req, cancel);
    let second = match &first {
        Ok(_) if !cancel.load(Ordering::SeqCst) => {
            providers::transcribe(&*provider_for(pid_b), &req_b, cancel)
        }
        _ => Err(RunError::Cancelled),
    };
    if cancel.load(Ordering::SeqCst) {
        return finish("cancelled", None, None);
    }
    let (a, b) = match (first, second) {
        (Err(e), _) => return finish("failed", Some(format!("First reading: {e}")), None),
        (_, Err(e)) => return finish("failed", Some(format!("Second reading: {e}")), None),
        (Ok(a), Ok(b)) => (a, b),
    };
    let (Some(ta), Some(tb)) = (&a.transcription, &b.transcription) else {
        return finish(
            "failed",
            Some(
                "A reading was not in the expected format; try a plain transcription first.".into(),
            ),
            None,
        );
    };
    let na = normalize_blocks(&ta.blocks, Level::Full);
    let b_text =
        crate::transcript::blocks_to_text(&normalize_blocks(&tb.blocks, Level::Full).blocks);
    let (marked, stats) = crate::crosscheck::mark(&na.blocks, &b_text);
    let meta = VersionMeta {
        page_language: ta.page_language.clone(),
        script_encoding_seen: Some(format!("{:?}", ta.script_encoding_seen).to_lowercase()),
        notes: ta.notes.clone(),
        parse_notes: a
            .parse_notes
            .iter()
            .chain(&b.parse_notes)
            .cloned()
            .collect(),
        ..Default::default()
    };
    let norm_meta = VersionMeta {
        changes: na.changes,
        warnings: na.warnings,
        crosscheck: Some(serde_json::json!({
            "provider_b": pid_b.as_str(),
            "model_b": model_b,
            "prep_b": opt(run, "prep_b", "same"),
            "agreement": stats.agreement(),
            "disagreements": stats.disagreements,
            "other_text": b_text,
        })),
        ..meta.clone()
    };
    match db.insert_transcription(
        run.page_id,
        run.id,
        (&ta.blocks, &meta),
        (&marked, &norm_meta),
    ) {
        Ok(_) => finish(
            "succeeded",
            None,
            Some(serde_json::json!([a.usage, b.usage])),
        ),
        Err(e) => finish(
            "failed",
            Some(format!("Could not save the result: {e}")),
            None,
        ),
    }
}

fn process(
    db: &Db,
    storage: &Storage,
    provider_for: &dyn Fn(ProviderId) -> Box<dyn OcrProvider>,
    emit: &Emit,
    run_id: i64,
    cancel: &AtomicBool,
) {
    let finish = |status: &str, error: Option<String>, usage: Option<serde_json::Value>| {
        if let Ok(run) = db.finish_run(run_id, status, error.as_deref(), usage.as_ref()) {
            emit(Event::PageUpdated {
                page_id: run.page_id,
            });
            emit(Event::RunUpdated { run: Box::new(run) });
        }
    };
    let run = match db.mark_run_started(run_id) {
        Ok(r) if r.status == "running" => r,
        _ => return, // cancelled before it started
    };
    emit(Event::PageUpdated {
        page_id: run.page_id,
    });
    emit(Event::RunUpdated {
        run: Box::new(run.clone()),
    });

    let Some(pid) = ProviderId::parse(&run.provider) else {
        return finish(
            "failed",
            Some(format!("Unknown provider {}", run.provider)),
            None,
        );
    };
    let image = match db
        .page(run.page_id)
        .and_then(|p| storage.prepared(&p.image_file, &run.prep))
    {
        Ok(p) => p,
        Err(e) => {
            return finish(
                "failed",
                Some(format!("Could not prepare the image: {e}")),
                None,
            )
        }
    };
    let provider = provider_for(pid);
    let mut req = StageRequest {
        image: &image,
        mode: &run.mode,
        model: run.model.as_deref(),
        effort: run.effort.as_deref(),
        timeout: RUN_TIMEOUT,
        schema: providers::SCHEMA,
    };
    match run.stage.as_str() {
        "correct" => {
            req.schema = providers::CORRECT_SCHEMA;
            return correct_run(db, &*provider, &req, &run, cancel, finish);
        }
        "translate" => {
            req.schema = translate::SCHEMA;
            return translate_run(db, &*provider, &req, &run, cancel, finish);
        }
        "analyze" => {
            req.schema = analyze::SCHEMA;
            return analyze_run(db, &*provider, &req, &run, cancel, finish);
        }
        "crosscheck" => {
            return crosscheck_run(
                db,
                storage,
                &*provider,
                provider_for,
                &req,
                &run,
                cancel,
                finish,
            );
        }
        _ => {}
    }
    let tiles = image::image_dimensions(&image)
        .map(|(w, h)| tiling::tile_count(run.prep.tiles, w, h))
        .unwrap_or(1);
    let result = if tiles > 1 {
        match storage.strips(&image, tiles) {
            Ok(strips) => transcribe_tiled(&*provider, &req, &strips, cancel),
            Err(e) => Err(RunError::Failed(format!(
                "Could not cut the page into strips: {e}"
            ))),
        }
    } else {
        providers::transcribe(&*provider, &req, cancel)
    };
    if cancel.load(Ordering::SeqCst) {
        return finish("cancelled", None, None);
    }
    match result {
        Err(RunError::Cancelled) => finish("cancelled", None, None),
        Err(e) => finish("failed", Some(e.to_string()), None),
        Ok(r) => {
            let (blocks, mut meta) = match &r.transcription {
                Some(t) => (
                    t.blocks.clone(),
                    VersionMeta {
                        page_language: t.page_language.clone(),
                        script_encoding_seen: Some(
                            format!("{:?}", t.script_encoding_seen).to_lowercase(),
                        ),
                        notes: t.notes.clone(),
                        ..Default::default()
                    },
                ),
                None => (
                    vec![Block::text_only("b1", &r.raw_text)],
                    VersionMeta {
                        needs_review: true,
                        raw_text: Some(r.raw_text.clone()),
                        ..Default::default()
                    },
                ),
            };
            meta.parse_notes = r.parse_notes.clone();
            let n = normalize_blocks(&blocks, Level::Full);
            let norm_meta = VersionMeta {
                changes: n.changes,
                warnings: n.warnings,
                ..meta.clone()
            };
            match db.insert_transcription(
                run.page_id,
                run.id,
                (&blocks, &meta),
                (&n.blocks, &norm_meta),
            ) {
                Ok(_) => finish("succeeded", None, Some(r.usage)),
                Err(e) => finish(
                    "failed",
                    Some(format!("Could not save the result: {e}")),
                    None,
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::NewRun;
    use crate::prep::PrepSettings;
    use crate::providers::{CallOutput, ModelInfo, ProviderStatus};
    use std::path::Path;
    use std::sync::mpsc;

    struct Scripted {
        answer: &'static str,
        delay: Duration,
    }

    impl OcrProvider for Scripted {
        fn id(&self) -> ProviderId {
            ProviderId::Claude
        }
        fn check(&self) -> ProviderStatus {
            unimplemented!()
        }
        fn list_models(&self) -> Vec<ModelInfo> {
            vec![]
        }
        fn call(
            &self,
            _: &Path,
            _: &str,
            _: &[&Path],
            _: &StageRequest,
            cancel: &AtomicBool,
        ) -> Result<CallOutput, RunError> {
            let t = std::time::Instant::now();
            while t.elapsed() < self.delay {
                if cancel.load(Ordering::SeqCst) {
                    return Err(RunError::Cancelled);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(CallOutput {
                text: self.answer.into(),
                usage: serde_json::Value::Null,
            })
        }
    }

    const ANSWER: &str = r#"{"page_language":["my"],"script_encoding_seen":"unicode","blocks":[{"id":"b1","kind":"paragraph","text":"ရာသီဉတု စကားး","region":null,"uncertain":[],"illegible":false}],"notes":""}"#;

    fn setup(
        answer: &'static str,
        delay_ms: u64,
    ) -> (Arc<Db>, Jobs, mpsc::Receiver<Event>, i64, tempfile::TempDir) {
        setup_two(answer, answer, delay_ms)
    }

    /// Claude answers `a`, Codex answers `b`.
    fn setup_two(
        a: &'static str,
        b: &'static str,
        delay_ms: u64,
    ) -> (Arc<Db>, Jobs, mpsc::Receiver<Event>, i64, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(Db::open_in_memory().unwrap());
        let storage = Arc::new(Storage::new(dir.path()).unwrap());
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(20, 10)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let img = storage.import_bytes(png.get_ref()).unwrap();
        let project = db.create_project("t").unwrap();
        let page = db
            .add_page(project, &img, None, "p.png", &PrepSettings::enhance())
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let emit: Emit = Arc::new(move |e| {
            let _ = tx.lock().unwrap().send(e);
        });
        let pf: ProviderFor = Arc::new(move |id| {
            Box::new(Scripted {
                answer: if id == ProviderId::Codex { b } else { a },
                delay: Duration::from_millis(delay_ms),
            })
        });
        let jobs = Jobs::start(db.clone(), storage, pf, emit);
        (db, jobs, rx, page, dir)
    }

    fn new_run(db: &Db, page: i64) -> Run {
        db.create_run(&NewRun {
            stage: "transcribe",
            options: serde_json::Value::Null,
            page_id: page,
            provider: "claude",
            model: None,
            effort: None,
            mode: "print",
            prompt_version: providers::PROMPT_VERSION,
            prep: &PrepSettings::enhance(),
        })
        .unwrap()
    }

    fn wait_status(rx: &mpsc::Receiver<Event>, id: i64, want: &str) -> Run {
        loop {
            if let Event::RunUpdated { run } =
                rx.recv_timeout(Duration::from_secs(20)).expect("event")
            {
                if run.id == id && run.status == want {
                    return *run;
                }
            }
        }
    }

    #[test]
    fn successful_run_stores_raw_and_normalized_versions() {
        let (db, jobs, rx, page, _d) = setup(ANSWER, 0);
        let run = new_run(&db, page);
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "succeeded");
        let versions = db.list_versions(page).unwrap();
        assert_eq!(versions.len(), 2);
        let cur = db.current_version(page).unwrap().unwrap();
        assert_eq!(cur.stage, "normalize");
        assert_eq!(cur.blocks[0].text, "ရာသီဥတု စကား");
        assert_eq!(cur.meta.changes.len(), 2);
        let raw = db.version(cur.parent_version_id.unwrap()).unwrap();
        assert_eq!(
            raw.blocks[0].text, "ရာသီဉတု စကားး",
            "raw transcription is kept as returned"
        );
        assert_eq!(db.page(page).unwrap().status, "done");
    }

    #[test]
    fn cancel_while_running_writes_nothing() {
        let (db, jobs, rx, page, _d) = setup(ANSWER, 3000);
        let run = new_run(&db, page);
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "running");
        jobs.cancel(run.id).unwrap();
        wait_status(&rx, run.id, "cancelled");
        assert!(db.list_versions(page).unwrap().is_empty());
    }

    #[test]
    fn cancel_while_queued() {
        let (db, jobs, rx, page, _d) = setup(ANSWER, 1500);
        let runs: Vec<Run> = (0..3).map(|_| new_run(&db, page)).collect();
        for r in &runs {
            jobs.enqueue(r.id);
        }
        // Two workers take the first two; the third waits in the queue.
        jobs.cancel(runs[2].id).unwrap();
        wait_status(&rx, runs[2].id, "cancelled");
        assert_eq!(db.run(runs[2].id).unwrap().started_at, None);
        // Let the two running jobs finish so their temp dirs are removed
        // before the test process exits.
        for r in &runs[..2] {
            jobs.cancel(r.id).unwrap();
            wait_status(&rx, r.id, "cancelled");
        }
    }

    fn give_text(db: &Db, page: i64, texts: &[&str]) -> crate::db::Version {
        let b: Vec<Block> = texts
            .iter()
            .enumerate()
            .map(|(i, t)| Block::text_only(&format!("b{}", i + 1), t))
            .collect();
        db.insert_version(&crate::db::NewVersion {
            page_id: page,
            stage: "normalize",
            run_id: None,
            blocks: &b,
            meta: &VersionMeta::default(),
            parent: None,
            current: crate::db::Current::Always,
        })
        .unwrap()
    }

    fn stage_run(db: &Db, page: i64, stage: &str, options: serde_json::Value) -> Run {
        db.create_run(&NewRun {
            page_id: page,
            stage,
            options,
            provider: "claude",
            model: None,
            effort: None,
            mode: "print",
            prompt_version: "x",
            prep: &PrepSettings::enhance(),
        })
        .unwrap()
    }

    #[test]
    fn crosscheck_marks_disagreements_on_the_first_reading() {
        const B: &str = r#"{"page_language":["my"],"script_encoding_seen":"unicode","blocks":[{"id":"b1","kind":"paragraph","text":"ရာသီဥတု စကား","region":null,"uncertain":[],"illegible":false},{"id":"b2","kind":"paragraph","text":"မြင့်တင်","region":null,"uncertain":[],"illegible":false}],"notes":""}"#;
        const A2: &str = r#"{"page_language":["my"],"script_encoding_seen":"unicode","blocks":[{"id":"b1","kind":"paragraph","text":"ရာသီဥတု စကား","region":null,"uncertain":[],"illegible":false},{"id":"b2","kind":"paragraph","text":"မြှင့်တင်","region":null,"uncertain":[],"illegible":false}],"notes":""}"#;
        let (db, jobs, rx, page, _d) = setup_two(A2, B, 0);
        let run = stage_run(
            &db,
            page,
            "crosscheck",
            serde_json::json!({"provider_b": "codex", "model_b": "gpt-6-luna", "prep_b": "none"}),
        );
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "succeeded");
        let v = db.current_version(page).unwrap().unwrap();
        assert_eq!(v.blocks[1].text, "မြှင့်တင်", "first reading's text is kept");
        assert_eq!(v.blocks[1].uncertain.len(), 1);
        assert_eq!(v.blocks[1].uncertain[0].alternatives, ["မြ"]);
        let cc = v.meta.crosscheck.unwrap();
        assert_eq!(cc["disagreements"], 1);
        assert_eq!(cc["provider_b"], "codex");
        assert!(cc["agreement"].as_f64().unwrap() > 0.8);
    }

    #[test]
    fn translation_run_stores_an_aligned_translation() {
        const ANSWER: &str =
            r#"{"translations":[{"id":"b1","text":"I go for refuge to the Buddha."}],"notes":""}"#;
        let (db, jobs, rx, page, _d) = setup(ANSWER, 0);
        let v = give_text(&db, page, &["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        let run = stage_run(
            &db,
            page,
            "translate",
            serde_json::json!({"direction": "my-en", "register": "plain", "pali": "keep_with_gloss"}),
        );
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "succeeded");
        let t = db.latest_translation(page, "my-en").unwrap().unwrap();
        assert_eq!(t.blocks[0].text, "I go for refuge to the Buddha.");
        assert_eq!(t.source_version_id, Some(v.id));
        assert_eq!(
            db.current_version(page).unwrap().unwrap().id,
            v.id,
            "transcript untouched"
        );
    }

    #[test]
    fn analysis_run_posts_a_cited_answer_to_the_chat() {
        const ANSWER: &str =
            r#"{"answer":"A refuge formula [p1:b1].","citations":["p1:b1","p4:b4"],"terms":[]}"#;
        let (db, jobs, rx, page, _d) = setup(ANSWER, 0);
        give_text(&db, page, &["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        let project = db.project_of_page(page).unwrap();
        let chat = db.current_chat(project).unwrap();
        db.add_message(
            chat,
            "user",
            "",
            &serde_json::json!({"task": "summarize"}),
            None,
        )
        .unwrap();
        let run = stage_run(
            &db,
            page,
            "analyze",
            serde_json::json!({"task": "summarize", "page_ids": [page], "lang": "en", "chat_id": chat}),
        );
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "succeeded");
        let m = db.messages(chat).unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].role, "assistant");
        assert_eq!(m[1].data["citations"][0]["ref"], "p1:b1");
        assert_eq!(m[1].data["citations"][0]["page_id"], page);
        assert_eq!(m[1].data["dropped_refs"][0], "p4:b4");
    }

    #[test]
    fn correction_run_stores_proposals_and_leaves_text_alone() {
        const PROPOSALS: &str = r#"{"edits":[{"block_id":"b1","before":"ဉတု","after":"ဥတု","occurrence":1,"kind":"ocr_error","reason":"image shows ဥ"}],"notes":""}"#;
        let (db, jobs, rx, page, _d) = setup(PROPOSALS, 0);
        let b = vec![Block::text_only("b1", "ရာသီဉတု သာယာသည်။")];
        let v = db
            .insert_version(&crate::db::NewVersion {
                page_id: page,
                stage: "normalize",
                run_id: None,
                blocks: &b,
                meta: &VersionMeta::default(),
                parent: None,
                current: crate::db::Current::Always,
            })
            .unwrap();
        let run = db
            .create_run(&NewRun {
                page_id: page,
                stage: "correct",
                options: serde_json::json!({"standard": "mlc", "base_version_id": v.id}),
                provider: "claude",
                model: None,
                effort: None,
                mode: "print",
                prompt_version: providers::CORRECT_PROMPT_VERSION,
                prep: &PrepSettings::enhance(),
            })
            .unwrap();
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "succeeded");
        let ps = db.proposals(run.id).unwrap();
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].after, "ဥတု");
        assert_eq!(
            db.current_version(page).unwrap().unwrap().id,
            v.id,
            "text untouched until the user applies"
        );
    }

    #[test]
    fn unparseable_output_is_kept_for_review() {
        let (db, jobs, rx, page, _d) = setup("I cannot help with that.", 0);
        let run = new_run(&db, page);
        jobs.enqueue(run.id);
        wait_status(&rx, run.id, "succeeded");
        let cur = db.current_version(page).unwrap().unwrap();
        assert!(cur.meta.needs_review);
        assert_eq!(
            cur.meta.raw_text.as_deref(),
            Some("I cannot help with that.")
        );
        assert_eq!(db.page(page).unwrap().status, "needs_review");
    }
}
