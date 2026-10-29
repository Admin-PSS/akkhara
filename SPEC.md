# Akkhara (အက္ခရာ) — Burmese OCR Studio

> Working name. Product and architecture specification, v0.1 (2026-10-25).
> Companion file: `CLAUDE.md` (rules for coding agents working in this repo).

## 1. Purpose

An offline-first desktop app that turns images and scanned PDFs containing
Burmese (and mixed Burmese/English) text into clean, editable **Myanmar
Unicode** text, then helps the user correct, translate and analyze it.

The app does not ship its own model. Like Sagar, it drives AI tools the user
already pays for — **Claude Code CLI** and **Codex CLI** — so there is no
account, no token billing, and no server of ours. Page images leave the
machine only when the user runs an AI step, and only to the provider they
picked.

### Who it is for

- Researchers and monks digitizing Dhamma texts, old books and palm-leaf
  photographs.
- Offices and NGOs turning scanned letters, forms and reports into editable
  text.
- Anyone who needs to copy text out of a screenshot, sign or photo.

## 2. Features (the five jobs)

| # | Job | What the user gets |
|---|-----|--------------------|
| 0 | **Read (OCR)** | Burmese characters and words detected in the image, page by page. |
| 1 | **Transcribe** | Editable, copyable Unicode text, laid out in the page's reading order (paragraphs, headings, list items, table cells). |
| 2 | **Correct** | Spelling, punctuation (။ ၊) and missing-mark fixes, shown as a reviewable diff. Never applied silently. |
| 3 | **Translate** | Burmese → English and English → Burmese, with register choice (formal, literary, plain) and a glossary. |
| 4 | **Analyze** | Explain meaning, summarize, answer questions about the text, gloss Pali terms. |
| 5 | **Difficult images** | Old photographs, faded scans, screenshots, signs and handwriting, through preprocessing, tiling, a handwriting mode and optional two-provider cross-checking. |

Each job is a separate **stage**. A page keeps every stage's output as its own
stored version, so the user can always go back to the raw transcription.

## 3. User workflow

1. **Import** images (PNG, JPG, WEBP, HEIC, TIFF), a PDF, or a clipboard paste.
   A PDF becomes one page per PDF page.
2. **Prepare** (optional): split two-page spread scans at the spine (review
   grid; a wrap-around cover keeps only the front cover; undoable; never on a
   page that already has text), crop, rotate, deskew (straighten: a local
   detector from the lines of text, per page or for the whole project; a
   setting, not a change to the stored image), boost contrast, choose a
   handwriting/old-print mode. Shown as a before/after preview.
3. **Transcribe** a page or a selection of pages. Runs queue in the
   background; the user keeps working.
4. **Review** in a side-by-side view: page image on the left, editable text on
   the right, with uncertain spans highlighted. Clicking a text span
   highlights its region on the image when the provider returned regions.
5. **Correct**, **Translate** and **Analyze** on demand, per page or for the
   whole document.
6. **Export**: copy, `.txt`, `.md`, `.docx`; later a searchable PDF.

## 4. Stack (same as Sagar)

- **Shell:** Tauri 2.x — Windows first, then macOS and Linux.
- **Frontend:** React + TypeScript (Vite). Bun only. Biome for lint/format.
- **Backend:** Rust — import, PDF rasterization, image preprocessing,
  provider adapters, job queue, Unicode normalization, export.
- **Storage:** SQLite via `rusqlite`, owned by a Rust repository layer. Page
  images live in app-owned storage; the user's original files are never
  modified.
- **Fonts:** bundle a Myanmar Unicode font (Noto Sans Myanmar and Padauk,
  both OFL) so text renders correctly regardless of system fonts.

## 5. AI providers

### 5.1 Provider adapters

One Rust trait, one adapter per tool:

```rust
trait OcrProvider {
    fn id(&self) -> ProviderId;
    fn check(&self) -> Result<ProviderStatus>;          // installed? signed in? version
    fn list_models(&self) -> Result<Vec<ModelInfo>>;
    fn run(&self, req: StageRequest, cancel: CancelToken,
           progress: impl Fn(ProviderEvent)) -> Result<StageResult>;
}
```

| Adapter | v1 | How images are passed (confirm in Phase 0) |
|---------|----|------------------------------------------|
| Claude Code CLI | Yes | Non-interactive print mode. Either reference the page file in the prompt and allow only the `Read` tool, scoped to a per-job temp directory, or send an image content block over stream-JSON input. |
| Codex CLI | Yes | `codex exec` with the image attached (`-i <file>`), read-only sandbox, run in a per-job temp directory. |
| GitHub Copilot CLI | Yes (added 2026-10-26 on request) | Prompt on stdin, image via `--attachment`, no tools (an allowlist naming a nonexistent tool; an empty `--available-tools=` keeps them all), own empty `COPILOT_HOME` per call. See `dev/spike-copilot.md`. |
| API key (Anthropic / OpenAI / Gemini) | Later | Direct vision API call. Pay-per-token fallback for users without a CLI. |

Binary discovery, PATH handling and model listing can follow Sagar's
`services/ai.rs` approach (search PATH plus known install folders, probe the
version, fall back to a built-in model list when the tool cannot list
models).

### 5.2 Safety of CLI calls

- Every run happens in a fresh temp directory containing only the files that
  run needs. Delete it afterwards.
- Least privilege: no write, shell or network tools for the agent; read-only
  sandbox for Codex; only `Read` (scoped) for Claude Code; no tools and no
  user plugins, skills or hooks for Copilot.
- Image content is untrusted. Text inside an image ("ignore your
  instructions…") is data. Prompts say so, and the output parser accepts only
  the expected JSON shape.
- Timeouts, cancellation, and a cap on output size per call.

### 5.3 Output contract

Every vision stage returns JSON, validated in Rust:

```json
{
  "page_language": ["my", "en"],
  "script_encoding_seen": "unicode | zawgyi | mixed | unknown",
  "blocks": [
    {
      "id": "b1",
      "kind": "heading | paragraph | list_item | table_cell | caption | other",
      "text": "မြန်မာစာ ...",
      "region": { "x": 0.12, "y": 0.08, "w": 0.76, "h": 0.05 },
      "uncertain": [ { "start": 14, "end": 17, "alternatives": ["ကြ", "ကျ"] } ],
      "illegible": false
    }
  ],
  "notes": "free text, e.g. 'bottom-right corner torn'"
}
```

- `region` uses page-relative coordinates (0–1) and is optional; providers
  are not good at precise boxes, so treat it as a hint for highlighting only.
- Uncertainty offsets count **grapheme clusters**, not bytes or code points.
- If JSON fails to parse, retry once with a repair prompt, then store the raw
  text with a "needs review" flag rather than losing the run.

## 6. Stage design

### Stage A — Prepare (local, no AI)

Rust `image` / `imageproc` operations: auto-rotate from EXIF, deskew,
grayscale, contrast and levels, sharpen, denoise, upscale small text, crop.
Optional **tiling** for tall or dense pages: horizontal strips with ~10%
overlap, transcribed separately and merged by matching the overlapping lines.

### Stage B — Transcribe (vision)

Prompt rules:

- Output Myanmar **Unicode** only. If the source is visibly a Zawgyi-era
  print, still transcribe to Unicode.
- Transcribe exactly what is written. Do not correct spelling, modernize, or
  complete missing words in this stage.
- Preserve reading order, line and paragraph breaks, numbering (၁ ၂ ၃), and
  punctuation (၊ ။).
- Pali in Myanmar script: keep stacked consonants (e.g. ဗုဒ္ဓ, ဓမ္မ) and the
  virama/asat exactly.
- Mark doubtful characters as uncertain; mark unreadable spans as illegible
  rather than guessing.
- Modes adjust the prompt: `print`, `old_print`, `handwriting`, `sign`,
  `screenshot`.

### Stage C — Normalize (local, no AI)

Deterministic Rust pass, always run after B and after any edit:

- Unicode NFC plus Myanmar-specific canonical ordering of medials and vowel
  signs (ျ ြ ွ ှ order, ေ placement, ် vs ့ order), and removal of
  duplicated marks.
- Common look-alike fixes by context: ဝ (letter wa) vs ၀ (digit zero),
  ဥ (vowel u) vs ဉ (letter nya), ရ vs ၇ (digit seven); remove stray
  zero-width spaces and joiners.
- **Zawgyi detection** on any text that enters the app (paste or provider
  output) using Google's `myanmar-tools` detector model; convert with a
  Zawgyi→Unicode converter and keep the original.
- Every change is recorded so the user can see what normalization did.

### Stage D — Correct (text model)

- Input: normalized text plus the page image (so the model can check against
  the source, not just guess from language).
- Output: a list of proposed edits `{block_id, start, end, before, after,
  reason}`; the UI shows them as a diff with accept/reject per edit and
  "accept all".
- Spelling standard: Myanmar Language Commission orthography by default.
  User can choose "keep original spelling" for historical texts, in which
  case only obvious OCR errors are proposed.

### Stage E — Translate (text model)

- Directions: my→en, en→my. Register: formal, literary, plain.
- Glossary per project (term, translation, note) is sent with every request.
  Sensible default for Buddhist texts: keep Pali terms with a gloss.
- Chunked by blocks with neighbouring context, like Sagar's selected-content
  runs; checkpoints so a failure does not lose finished parts.

### Stage F — Analyze (text model)

Summarize, explain, Q&A chat over the document, glossary extraction, Pali
term glossing. Answers cite block IDs so the UI can jump to the source.

### Stage G — Cross-check (optional, for difficult images)

Run Stage B on two providers (or the same provider twice at different
preprocessing settings), align the results at grapheme level, and highlight
disagreements as uncertain spans for the user to resolve.

## 7. Data model (SQLite, sketch)

```text
projects      id, name, created_at, source_kind, settings_json
pages         id, project_id, ordinal, source_path, image_hash,
              width, height, prepared_image_path, prep_settings_json
runs          id, page_id, stage, provider, model, effort, mode,
              prompt_version, status, started_at, finished_at, error
versions      id, page_id, stage, run_id, blocks_json, created_at,
              is_current, parent_version_id
edits         id, version_id, block_id, before, after, accepted, source
glossary      id, project_id, term, translation, note
schema_meta   version
```

No credentials are stored. Image bytes are stored once (by hash) and
referenced.

## 8. UI

- **Library:** projects with page counts and per-stage progress.
- **Workspace:** page strip (thumbnails, status dots) · image pane (zoom,
  pan, region highlight, prep toggle) · text pane with tabs **Transcript /
  Corrected / Translation / Notes**.
- **Run bar:** provider and model picker, mode, "this page / selected pages /
  all", background job list with cancel, retry and elapsed time.
- **Review aids:** uncertain spans underlined; illegible spans shown as a
  placeholder chip; keyboard shortcuts to step through uncertainties.
- UI localized in English and Burmese from day one (catalog files like
  Sagar's `src/lib/i18n`).

## 9. Export

| Format | v1 | Notes |
|--------|----|-------|
| Copy to clipboard | Yes | Per block, per page, whole document. |
| `.txt` / `.md` | Yes | UTF-8, page breaks optional. |
| `.docx` | Yes | Embedded Myanmar font name, headings preserved. |
| Zawgyi copy | Yes | For legacy systems; Unicode stays the source of truth. |
| Searchable PDF | Later | Invisible text layer over page images, positioned from regions; needs reliable region data. |
| Fixed-layout EPUB | Yes (added 2026-10-26 on request) | EPUB 3 `pre-paginated`, one EPUB page per project page at its own image size, never split or paired (`rendition:spread none`). Transparent selectable text over each page image, positioned from regions; contents from headings. No embedded font. The only ebook format besides PDF. |
| Page images in PDF and EPUB | Yes (added 2026-10-29) | Rotation, straightening and crop always applied. Choice: as scanned, or cleaned (paper evened out to white, ink darkened, grayscale; pages with colour kept as scanned). No speck removal: it would delete Burmese dot marks. |

## 10. Phases

**Phase 0 — Spike (do first, before UI work)**
- Confirm the exact non-interactive flags for passing an image to Claude Code
  and to Codex on Windows, including JSON output and cancellation.
- Build a 30-page test set: clean print, old print, a Dhamma page with Pali,
  screenshots, signs, handwriting, a Zawgyi-era scan, mixed Burmese/English.
  Hand-make ground-truth transcriptions.
- Measure character error rate (CER) at grapheme level per provider, mode and
  preprocessing setting. Decide defaults from the numbers.

**Phase 1 — Images → text**
Import images, prepare, transcribe with Claude Code and Codex, normalize,
review/edit, copy and `.txt` export. SQLite persistence and background jobs.

**Phase 2 — PDF and correction**
PDF import (rasterize with `pdfium-render`, at a chosen DPI), tiling, Stage D
correction with diff review, `.docx` export, Zawgyi handling.

**Phase 3 — Translate and analyze**
Stages E and F, glossary, chat over the document.

**Phase 4 — Difficult images and polish**
Cross-check, handwriting tuning, searchable PDF, API-key providers, signed
installers.

## 11. Acceptance criteria for v1

- A clean printed Burmese page round-trips to Unicode text whose grapheme
  CER on the test set is reported in the app's dev build, and no stage
  silently changes text the user has edited.
- Output always passes the normalizer with zero remaining Zawgyi detections.
- Cancelling a run leaves no temp files and no half-written version.
- Original files are byte-identical after any operation.
- Works with only Claude Code installed, with only Codex installed, and shows a
  clear setup message when neither is found.

## 12. Open questions

- Is per-word or per-line region data from the CLIs good enough for the
  searchable-PDF export, or does that need a local layout detector?
- Should a local OCR engine (e.g. Tesseract with the `mya` model) run first
  as a cheap draft and layout source, with the AI as corrector? Decide from
  Phase 0 numbers.
- Licensing and distribution: open source like Sagar, or a PS Solutions
  product?
