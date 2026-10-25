//! Test-set evaluation (SPEC §11: grapheme CER reported in the dev build).
//! Reads a folder in the Phase 0 layout (`pages/*.png|jpg` + `gt/*.txt`,
//! optional `manifest.json` with categories) or a flat folder of image + .txt
//! pairs, transcribes every page, and scores grapheme CER before and after
//! normalization. Images are only read; work happens in temp dirs.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::error::{msg, Result};
use crate::grapheme;
use crate::normalize::{normalize_blocks, Level};
use crate::prep::{self, PrepSettings};
use crate::providers::{self, OcrProvider, StageRequest};
use crate::transcript::blocks_to_text;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub id: String,
    pub image: PathBuf,
    pub truth: PathBuf,
    pub category: String,
}

const IMAGE_EXTS: [&str; 5] = ["png", "jpg", "jpeg", "webp", "tiff"];

fn image_in(dir: &Path, stem: &str) -> Option<PathBuf> {
    IMAGE_EXTS
        .iter()
        .map(|e| dir.join(format!("{stem}.{e}")))
        .find(|p| p.is_file())
}

/// Find evaluable pages in `folder`.
pub fn discover(folder: &Path) -> Result<Vec<Item>> {
    let (img_dir, gt_dir) = if folder.join("pages").is_dir() && folder.join("gt").is_dir() {
        (folder.join("pages"), folder.join("gt"))
    } else {
        (folder.to_path_buf(), folder.to_path_buf())
    };
    let categories: BTreeMap<String, String> =
        std::fs::read_to_string(folder.join("manifest.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|m| m.get("pages").and_then(|p| p.as_array()).cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|p| {
                Some((
                    p.get("id")?.as_str()?.to_string(),
                    p.get("category")?.as_str()?.to_string(),
                ))
            })
            .collect();
    let mut items = Vec::new();
    for e in std::fs::read_dir(&gt_dir)?.flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("txt") {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        if let Some(image) = image_in(&img_dir, &stem) {
            let category = categories
                .get(&stem)
                .cloned()
                .unwrap_or_else(|| "uncategorized".into());
            items.push(Item {
                id: stem,
                image,
                truth: path,
                category,
            });
        }
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    if items.is_empty() {
        return Err(msg(
            "No pages found. Expected image + .txt pairs, or pages/ and gt/ folders.",
        ));
    }
    Ok(items)
}

/// Prompt mode for a test-set category (same mapping as the Phase 0 runner).
pub fn mode_for(category: &str) -> &'static str {
    match category {
        "screenshot" => "screenshot",
        "sign" => "sign",
        "old_print_sim" | "old_print" | "zawgyi_era_scan" => "old_print",
        "handwriting" => "handwriting",
        _ => "print",
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub provider: String,
    pub model: Option<String>,
    /// "enhance" or "none".
    pub prep: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageScore {
    pub id: String,
    pub category: String,
    pub mode: String,
    pub graphemes: usize,
    /// Grapheme CER of the raw answer and after Stage C normalization.
    pub cer_raw: Option<f64>,
    pub cer: Option<f64>,
    pub seconds: f64,
    pub error: Option<String>,
    /// The normalized transcription, kept so errors can be inspected later.
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub config: Config,
    pub prompt_version: String,
    pub app_version: String,
    pub started_at: String,
    pub folder: String,
    pub pages: Vec<PageScore>,
    /// Micro-averaged (total edits / total graphemes), failures count as 100%.
    pub overall: f64,
    pub overall_raw: f64,
    pub by_category: BTreeMap<String, f64>,
    pub cancelled: bool,
}

fn ref_len(truth: &str) -> usize {
    grapheme::count(
        &truth
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>(),
    )
}

pub fn summarize(
    config: Config,
    folder: &Path,
    started_at: String,
    pages: Vec<PageScore>,
    cancelled: bool,
) -> Report {
    let weighted = |f: &dyn Fn(&PageScore) -> Option<f64>, filter: &dyn Fn(&PageScore) -> bool| {
        let (mut e, mut n) = (0.0, 0usize);
        for p in pages.iter().filter(|p| filter(p)) {
            e += f(p).unwrap_or(1.0) * p.graphemes as f64;
            n += p.graphemes;
        }
        if n == 0 {
            0.0
        } else {
            e / n as f64
        }
    };
    let mut by_category = BTreeMap::new();
    for c in pages
        .iter()
        .map(|p| p.category.clone())
        .collect::<std::collections::BTreeSet<_>>()
    {
        by_category.insert(c.clone(), weighted(&|p| p.cer, &|p| p.category == c));
    }
    Report {
        overall: weighted(&|p| p.cer, &|_| true),
        overall_raw: weighted(&|p| p.cer_raw, &|_| true),
        by_category,
        config,
        prompt_version: providers::PROMPT_VERSION.into(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        started_at,
        folder: folder.display().to_string(),
        pages,
        cancelled,
    }
}

/// Score one page. The image is prepared into a temp file, never modified.
pub fn score_page(
    p: &dyn OcrProvider,
    item: &Item,
    cfg: &Config,
    cancel: &AtomicBool,
) -> PageScore {
    let t0 = Instant::now();
    let mode = mode_for(&item.category);
    let truth = std::fs::read_to_string(&item.truth)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    let mut score = PageScore {
        id: item.id.clone(),
        category: item.category.clone(),
        mode: mode.into(),
        graphemes: ref_len(&truth),
        cer_raw: None,
        cer: None,
        seconds: 0.0,
        error: None,
        text: None,
    };
    let result = (|| -> std::result::Result<(f64, f64, String), String> {
        let settings = if cfg.prep == "none" {
            PrepSettings::none()
        } else {
            PrepSettings::enhance()
        };
        let img = prep::apply(
            prep::load_oriented(&item.image).map_err(|e| e.to_string())?,
            &settings,
        );
        let tmp = tempfile::Builder::new()
            .prefix("akkhara-eval-")
            .suffix(".png")
            .tempfile()
            .map_err(|e| e.to_string())?;
        img.save_with_format(tmp.path(), image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        let req = StageRequest {
            image: tmp.path(),
            mode,
            model: cfg.model.as_deref(),
            effort: None,
            timeout: Duration::from_secs(600),
            schema: providers::SCHEMA,
        };
        let r = providers::transcribe(p, &req, cancel).map_err(|e| e.to_string())?;
        let t = r.transcription.ok_or("answer was not valid JSON")?;
        let raw = blocks_to_text(&t.blocks);
        let norm = blocks_to_text(&normalize_blocks(&t.blocks, Level::Full).blocks);
        Ok((
            grapheme::cer(&truth, &raw),
            grapheme::cer(&truth, &norm),
            norm,
        ))
    })();
    match result {
        Ok((raw, norm, text)) => {
            score.cer_raw = Some(raw);
            score.cer = Some(norm);
            score.text = Some(text);
        }
        Err(e) if cancel.load(Ordering::SeqCst) => score.error = Some(format!("cancelled ({e})")),
        Err(e) => score.error = Some(e),
    }
    score.seconds = t0.elapsed().as_secs_f64();
    score
}

/// Markdown table for the dev log / clipboard.
pub fn markdown(r: &Report) -> String {
    let pct = |x: f64| format!("{:.2}%", 100.0 * x);
    let mut s = format!(
        "Config: {} {} prep={} · prompt {} · app {} · {}\n\n| Overall CER | raw |\n|---|---|\n| **{}** | {} |\n\n| Category | CER |\n|---|---|\n",
        r.config.provider,
        r.config.model.as_deref().unwrap_or("default"),
        r.config.prep,
        r.prompt_version,
        r.app_version,
        r.started_at,
        pct(r.overall),
        pct(r.overall_raw)
    );
    for (c, v) in &r.by_category {
        s.push_str(&format!("| {c} | {} |\n", pct(*v)));
    }
    s.push_str("\n| Page | Mode | CER | raw | s |\n|---|---|---|---|---|\n");
    for p in &r.pages {
        let cell = |x: Option<f64>| x.map(pct).unwrap_or_else(|| "fail".into());
        s.push_str(&format!(
            "| {} | {} | {} | {} | {:.0} |\n",
            p.id,
            p.mode,
            cell(p.cer),
            cell(p.cer_raw),
            p.seconds
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{CallOutput, ModelInfo, ProviderId, ProviderStatus, RunError};

    /// Answers with the ground truth, except one wrong character on "b".
    struct Oracle;
    impl OcrProvider for Oracle {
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
            prompt: &str,
            _: Option<&Path>,
            _: &StageRequest,
            _: &AtomicBool,
        ) -> std::result::Result<CallOutput, RunError> {
            let text = if prompt.contains("Mode: handwriting") {
                "ကခဂ"
            } else {
                "ကခဃ"
            };
            Ok(CallOutput {
                text: serde_json::json!({"page_language": ["my"], "script_encoding_seen": "unicode", "blocks": [{"id": "b1", "kind": "paragraph", "text": text, "region": null, "uncertain": [], "illegible": false}], "notes": ""}).to_string(),
                usage: serde_json::Value::Null,
            })
        }
    }

    fn folder() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for sub in ["pages", "gt"] {
            std::fs::create_dir(d.path().join(sub)).unwrap();
        }
        for id in ["a", "b"] {
            image::DynamicImage::new_rgb8(20, 10)
                .save(d.path().join(format!("pages/{id}.png")))
                .unwrap();
            std::fs::write(d.path().join(format!("gt/{id}.txt")), "ကခဂ\n").unwrap();
        }
        std::fs::write(d.path().join("gt/orphan.txt"), "no image").unwrap();
        std::fs::write(d.path().join("manifest.json"), r#"{"pages":[{"id":"a","category":"handwriting"},{"id":"b","category":"clean_print"}]}"#).unwrap();
        d
    }

    #[test]
    fn discovers_pairs_and_categories() {
        let d = folder();
        let items = discover(d.path()).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| (i.id.as_str(), i.category.as_str()))
                .collect::<Vec<_>>(),
            [("a", "handwriting"), ("b", "clean_print")]
        );
        assert!(discover(tempfile::tempdir().unwrap().path()).is_err());
    }

    #[test]
    fn scores_pages_by_category_mode_without_touching_images() {
        let d = folder();
        let before = std::fs::read(d.path().join("pages/a.png")).unwrap();
        let cfg = Config {
            provider: "claude".into(),
            model: None,
            prep: "enhance".into(),
        };
        let items = discover(d.path()).unwrap();
        let pages: Vec<PageScore> = items
            .iter()
            .map(|i| score_page(&Oracle, i, &cfg, &AtomicBool::new(false)))
            .collect();
        assert_eq!(pages[0].mode, "handwriting");
        assert_eq!(pages[0].cer, Some(0.0));
        assert!((pages[1].cer.unwrap() - 1.0 / 3.0).abs() < 1e-9);
        let r = summarize(cfg, d.path(), "now".into(), pages, false);
        assert!(
            (r.overall - 1.0 / 6.0).abs() < 1e-9,
            "micro average over 6 graphemes"
        );
        assert_eq!(r.by_category["handwriting"], 0.0);
        assert!(markdown(&r).contains("| b | print | 33.33% |"));
        assert_eq!(std::fs::read(d.path().join("pages/a.png")).unwrap(), before);
    }
}
