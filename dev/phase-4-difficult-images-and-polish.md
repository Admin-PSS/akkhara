# Phase 4 — Difficult images and polish

Date: 2026-10-26. Status: **done**, except items that need the user (real
handwriting samples, a code-signing certificate, API keys), listed under
Open.

SPEC §10 scope: cross-check, handwriting tuning, searchable PDF, API-key
providers, signed installers.

## What was done

### Stage G — cross-check (`crosscheck.rs`)

- The page is read twice: with a second provider or model, or with the same
  one on the other preparation (`prep_b: other`). The readings are aligned
  grapheme by grapheme with a Myers diff (`similar`), ignoring whitespace.
- Every disagreement becomes an uncertain span on the first reading, with
  the second reading as the alternative. Spans cross block boundaries
  correctly, insertions attach to a neighbour, and touching differences
  merge. F8 stepping and hover alternatives work unchanged.
- The first reading's text is kept as is: with two readings there is no
  majority to vote with. The agreement and the other reading are stored in
  the version (`meta.crosscheck`), and the transcript shows a banner.
- Both readings must succeed. A failure or cancel stores nothing.

**Which partner? Offline evaluation on the Phase 0 outputs, no API calls**
(`cargo run --example crosscheck_eval`). Sonnet made 13 errors across 27
pages, counted in graphemes:

| Second reading | Recall (errors flagged) | Precision (flags that are errors) | Text flagged |
|---|---|---|---|
| Claude Opus | **100%** | **100%** | 0.1% |
| Same model, other preparation | 92% | 80% | 1% |
| Codex (enhanced) | 92% | 3% | 16% |

The UI therefore lists Claude models and "other preparation" first, and
labels Codex "many false alarms for Burmese".

**Live (release build):** Sonnet with an Opus cross-check on the farming
page reproduced Sonnet's Phase 0 errors (ကြီ for ကြံ, ကွဲ for ကျွဲ), and the
cross-check flagged **both** with Opus's correct readings, at 98.8%
agreement and no false flags. On the old-print and Namo tassa pages Sonnet
was right, and nothing was flagged.

### Searchable PDF (`searchable.rs`)

- Each page image (rotation and crop applied, no enhancement, JPEG q85)
  carries an invisible Unicode text layer. Text is placed per block from
  the provider's regions; blocks without regions are stacked down the page.
- Padauk is embedded as a CID font, so Myanmar and Latin both extract.
- Lines wider than their box are squeezed horizontally. A real export
  showed long paragraphs cut off at the page edge, because text outside the
  page is not extracted. A regression test failed without the fix and
  passes with it.
- Verified: text extracted from a generated PDF equals the transcript
  (stacks, kinzi, medials, mixed English); the rendered page shows only the
  image; a release-build export of 4 pages extracted correctly.
- Limit (SPEC §12): placement is per block, from approximate regions, so a
  search hit lands on the right paragraph, not always on the exact word.

### Test-set evaluation in the dev build (`eval.rs`) — SPEC §11

- Input: a folder in the Phase 0 layout (`pages/` + `gt/` + `manifest.json`
  categories), or a flat folder of image + `.txt` pairs.
- The mode follows each page's category, so handwriting pages use the
  handwriting prompt. The run reports grapheme CER raw and after
  normalization, per page and category, with progress events and cancel.
- Reports are saved under app data `evals/` for before/after comparison,
  with Markdown export. Test images are only read.
- The panel appears in dev builds only (Library → "Developer: evaluate test
  set").
- **This is the handwriting-tuning tool.** There are still no real
  handwriting samples, so no handwriting prompt or preparation changes were
  made, as no improvement could be measured (CLAUDE.md). With samples in
  the test set, compare preparations and prompt versions here.

### API-key providers (`providers/api.rs`)

- **Anthropic API**, per the Messages API reference:
  - `anthropic-version: 2026-10-21`, base64 image block, structured output
    via `output_config.format` (`json_schema`);
  - default model `claude-opus-5-5`, with `claude-sonnet-5-5` and
    `claude-haiku-5-5`, or a live list from `GET /v1/models`;
  - effort `medium`;
  - the server-side refusal fallback (`fallbacks: "default"`) on Opus and
    Sonnet 5.5;
  - a `refusal` stop reason is reported with its category;
  - no sampling parameters (rejected on this API version).
- **OpenAI** (Responses API, `json_schema` strict) and **Gemini**
  (`generateContent`, `responseJsonSchema`) are built from their public REST
  docs. They are **fixture-tested only and labelled experimental**.
- **Keys come only from environment variables** (`ANTHROPIC_API_KEY`,
  `OPENAI_API_KEY`, `GEMINI_API_KEY`/`GOOGLE_API_KEY`). They are never
  stored, logged or shown, consistent with "no credentials stored"; the
  status shows only which variable is used.
- Retries on 429, 5xx and 529 honour `retry-after` (up to 2). The call runs
  on a worker thread, so cancel returns at once. Images over 4.5 MB are
  re-encoded as JPEG.
- **Not tested live:** no API key was available on this machine. All
  request and response shapes are covered by fixture tests (success,
  errors, refusals, model lists).

### Installers

- `bun run tauri build` builds the NSIS installer (8.4 MB, per-user) and the
  MSI (11.5 MB). The MSI contains `akkhara.exe`, `pdfium.dll` and the
  PDFium license. The release build found the bundled PDFium (the dev-tree
  fallback is compiled out) and imported a PDF.
- **Unsigned.** Signing needs a code-signing certificate. To sign, set
  `bundle.windows.certificateThumbprint` in `tauri.conf.json` to the
  certificate's thumbprint (installed in the Windows certificate store), or
  use a `signCommand` for cloud HSM / Azure Trusted Signing. The timestamp
  URL and SHA-256 digest are already set. macOS notarization needs a Mac
  and an Apple Developer ID.
- Publisher is set to the neutral "Akkhara" because licensing and
  distribution are still open (SPEC §12). The bundle identifier
  `com.pssolutions.akkhara` from Phase 1 is unchanged, since changing it
  moves the app's data folder; decide before the first public release.

### Also fixed

- **Temp folders after quitting mid-run.** A run removes its temp folder on
  success, failure and cancel. Closing the app during a run left one behind,
  which showed up as leftovers from a unit test that ended mid-run. The app
  now sweeps `akkhara-run-*` folders older than an hour at startup, and the
  test waits for its jobs. A full `cargo test` run leaves 0 temp folders.

- `PDFium` is bound once per process (Phase 3).
- No `unsafe` in the evaluation runner: its cancel slot is shared through
  an `Arc`.

## How it was verified

- `cargo fmt --check`, `cargo clippy --all-targets -D warnings` and
  `cargo test`: **120** unit tests. New ones cover:
  - cross-check alignment, plus a job with two scripted providers;
  - the searchable PDF round-trip, long paragraphs and invisibility;
  - eval discovery, scoring and summary;
  - API request shapes, response parsing, error/retry mapping, refusals,
    model lists and image re-encoding.
- `bun run check` and `bun test`: 24 tests, with catalog parity.
- Real app (release build): provider status for all 5 providers, PDF
  import from the bundled PDFium, live cross-checks, searchable PDF export
  with text extraction.
- Real app (dev build): the evaluation panel ran the full test set (below).

## Test-set evaluation (dev build, the app's own pipeline)

Run from the dev build's evaluation panel: Claude Code Sonnet, prep enhance,
`transcribe/v1`, 27 synthetic pages, 0 failures, median 7.5 s per page.

| | CER |
|---|---|
| **Overall (after normalization)** | **0.80%** |
| Overall raw | 0.84% |
| clean_print | 0.69% |
| pali | 3.53% |
| sign | 1.43% |
| old_print_sim | 0.30% |
| mixed, screenshot, form | 0.00% |

Non-zero pages: 04-farming 3.01%, 07-namo 6.82%, 08-mangala 4.44%,
09-itipiso 2.91%, 27-sign-shop 4.35%, and four pages under 1%.

**This is worse than Phase 0's 0.24%** for the same model and preparation
(Phase 0 script, re-scored with the app's grapheme rules). The gap is almost
entirely on the Pali pages. Two causes cannot be separated from one run:

- run-to-run variance (0.1–0.9% seen on single pages before);
- the preparation implementation (Phase 0 used `sharp`; the app's Rust
  "enhance" upscales and sharpens differently).

No claim is made either way. From now on, reports store each page's
normalized transcription, so errors can be inspected. The next step is to
run the panel 2–3 times with `enhance` and `none`, and inspect the Pali
pages, before changing defaults.

## Open

- **Handwriting:** real samples in `spike/testset` (pages + gt +
  `"category": "handwriting"`), then compare preparations in the
  evaluation panel.
- **Code signing:** a certificate (or Azure Trusted Signing); macOS build
  and notarization on a Mac.
- **API keys** to test the Anthropic, OpenAI and Gemini providers live; the
  OpenAI/Gemini shapes in particular are unverified.
- **Licensing:** publisher and bundle identifier (SPEC §12).
- Searchable PDF placement is block-level; word-level needs a layout
  detector (SPEC §12 question, still open).

## Addendum 2026-10-26: fixed-layout EPUB export

- Done: `src-tauri/src/epub.rs`, `export_epub` command, new option in the export
  dialog (en/my strings). TXT, DOCX and PDF exports are unchanged.
- Fixed with it: Zawgyi detection took valid Unicode `မေတ္တာပို၍` for Zawgyi
  (found by the new handwriting ground truth). Conversion is now refused when
  it would leave `ေ` in an impossible position (`zawgyi::converts_cleanly`).
- Verified: 5 unit tests (mimetype, page sizes, spread none, Burmese text and
  escaping, contents); all Rust tests and clippy, `bun run check`, bun tests.
  A sample from the two handwriting photos opens in calibre 8.11 (`ebook-meta`,
  `ebook-convert` to text: page text intact) and renders in Chromium with
  invisible, selectable text.
- Language: each page is tagged with the language the transcription saw
  (`page_language`), the book with the most common one; Burmese by default.
- Export progress: PDF and EPUB load, write and drop one page at a time
  (memory stays flat) and emit `export_progress`; the dialog shows
  "Page N of M". Output is unchanged.
- Open: `epubcheck` not run (no Java on this machine); not yet tried on a real
  project export or in calibre's viewer by hand.
