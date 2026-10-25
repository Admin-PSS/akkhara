# Phase 2 — PDF and correction

Date: 2026-10-25. Status: **done**, with the open items listed below.

SPEC §10 scope: PDF import (pdfium-render, chosen DPI), tiling, Stage D
correction with diff review, `.docx` export, Zawgyi handling.

## What was done

### Zawgyi (`zawgyi.rs`, Stage C)

- A Rust port of Google's myanmar-tools (Apache-2.0; `resources/zawgyi/NOTICE.txt`):
  - the Markov detector reads the upstream `zawgyiUnicodeModel.dat` unchanged;
  - the Z2U, U2Z and ZNorm rule tables are extracted from the upstream
    generated JS by a parser that never executes it;
  - the engine follows the upstream semantics exactly: anchored rules, every
    rule tried in order with no early exit, and `revisit`.
- Verified against upstream data:
  - all `compatibility.tsv` probabilities match within 1e-5;
  - Z2U reproduces the government corpus **exactly**, line by line;
  - U2Z matches the UDHR corpus after Zawgyi normalization, which is how
    upstream tests it, since Zawgyi has glyph variants such as ျ/ၿ.
- Decision rule (`is_zawgyi`): probability > 0.95, **and** at least 10 Myanmar
  characters, **and** conversion actually changes the text. Shorter blocks
  convert only when the whole page is confidently Zawgyi.
  - Why: the ground-truth guard caught a false positive. The Unicode label
    ဘာသာစကား scores 0.955 Zawgyi because it is spelled the same in both
    encodings.
  - The test `phase0_ground_truth_is_a_fixed_point` now also asserts no
    detector false positive on any of the 27 ground-truth files.
- Provider output: confident Zawgyi is converted and recorded as a visible
  change, and the raw version keeps the original. Anything still detected
  afterwards is flagged (`zawgyi_remaining`).
- User edits are never converted silently. The UI shows "This text looks like
  Zawgyi" with a **Convert from Zawgyi** button that fills drafts for the user
  to review and save.
- Export: a `.txt` Zawgyi copy and "Copy all as Zawgyi". Unicode stays the
  stored form; the app's Zawgyi export converts back to identical Unicode.

### Stage D correction (`correction.rs`, `prompts/correct/v1*`)

- The prompt gets the page image plus the transcription as data, under the
  untrusted-content rule. There are two spelling standards: Myanmar Language
  Commission (default) or keep original spelling, for historical text.
- The model returns `{block_id, before, after, occurrence, kind, reason}`.
  Provider offsets are never trusted:
  - each edit is located by exact text and occurrence;
  - it must cover whole grapheme clusters, so an edit that would split ကွ to
    change ွ is dropped;
  - overlapping and no-op edits are dropped;
  - every drop is reported to the user.
- Proposals are stored in `edits` (schema v2), and nothing changes until the
  user accepts them. Apply creates a `correct` version from the current text.
  If the user edited the text after the proposal, an edit applies only where
  its `before` text is still found unambiguously; otherwise it is skipped and
  counted, never forced.
- Schema v2 comes with a stepwise migrator; a real v1 library from Phase 1
  migrated in place.

### Tiling (`tiling.rs`) — opt-in

- Pages are cut into strips with 10% overlap. The merge cuts at the middle of
  the overlap band using provider regions, so lines cut off at a strip edge
  are dropped. Without regions it falls back to aligning contiguous text runs.
  Repeated liturgical lines (ဒုတိယမ္ပိ / တတိယမ္ပိ …) are never merged.
- Tiled pages keep their resolution: the cap grows with the number of strips,
  up to 8000 px. Before this fix, strips were cut from an image already
  shrunk to 3000 px.
- **Off by default — the numbers did not support "auto"** (Sonnet,
  screenshot/print mode):

  | Tall page | Whole page | Strips |
  |---|---|---|
  | 6 stacked test pages (1252×3000, 2 strips) | 0.10–0.93% (3 runs) | 7.47% → 0.21% after the seam fix |
  | Long chat (840×6160, 5 strips) | 0.00% (409×3000) | 1.19% (one line lost at a seam: its region was off) |

  The settings are Off (default), Auto for tall pages, or 2–6 strips per page.

### PDF import (`pdf.rs`)

- PDFium comes from bblanchon/pdfium-binaries **chromium/8066**, the build
  **without V8/XFA**, so PDF JavaScript cannot run (`args.gn` checked).
  - `bun run fetch:pdfium` downloads it, verifies its SHA-256 and puts it in
    `src-tauri/resources/pdfium/` (gitignored); `tauri.conf.json` bundles it.
  - `bun run tauri …` fetches it first.
- Pages are rendered at 150, 200 (default) or 300 DPI, with a 7000 px cap and
  progress events. Password-protected PDFs are refused with a clear message
  (removing protection is out of scope), and damaged files are rejected.
- The PDF is only read: a byte-identical check passed.

### .docx export (`docx.rs`)

- Written directly as Office Open XML, with Heading 1, List Paragraph and
  Caption styles and optional page breaks.
- Runs are split by script. Burmese runs name the chosen font in every Word
  font slot; Latin runs stay in Calibri.
- Fonts offered: **Myanmar Text** (default, ships with Windows 8+), Noto Sans
  Myanmar and Padauk.
- Verified in Word 2016+ via COM: it opens, reports 3 pages, 20 paragraphs
  and a Heading 1 style, and exports to PDF. The rendered PDF shows correct
  stacks and kinzi, and the per-run fonts (Calibri / Myanmar font) are
  confirmed.

### UI

- Import accepts images and PDFs (DPI dialog plus progress bar).
- Export dialog: `.txt`, a `.txt` Zawgyi copy, or `.docx` with a font
  choice. There is also "Copy all as Zawgyi".
- Prep panel: a "Strips" setting.
- Corrected tab: a spelling standard and **Propose corrections**, using the
  run bar's provider and model.
  - Each proposal is shown in context, with ~~before~~ and **after**, a kind
    chip and the reason.
  - Accept all, Reject all, or tick proposals individually, then Apply.
  - Applied proposals show ✓ Applied.
- Job list shows the stage. English and Burmese strings are in both
  catalogs, and the catalog test passes.

## How it was verified

- `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, and
  `cargo test`: **88** unit tests.
- `bun run check` and `bun test`: 24 tests.
- Live CLI tests (`cargo test --test live -- --ignored`):
  - **Correction:** three test pages with planted errors. Sonnet fixed ဉ→ဥ
    (both places) and ကွဲ→ကျွဲ, and gave correct reasons. It **missed** a
    dropped ှ (မြှင့်တင်) and proposed no false edits.
  - **Tiling:** the table above.
- Real app, driven over WebView2's debug port:
  - the v1 library migrated to v2;
  - the 2-page PDF imported at 200 DPI as 1653×2339 pages and was
    transcribed with **exact match** on both pages; the PDF was unchanged;
  - correction from the UI: two planted errors in the Pali page; Sonnet
    proposed the ူ fix, which was accepted and applied as a new `correct`
    version, and it missed the stacked ဒ/ဓ;
  - `.docx` and Zawgyi `.txt` exported, and the Zawgyi copy converts back to
    identical Unicode;
  - exporting over an imported original was refused, and the originals were
    byte-identical afterwards;
  - screenshots checked in light and dark themes, in English and Burmese.
- No `akkhara-run-*` temp dirs were left after any run.

## OCR quality numbers (Phase 0 outputs, Unicode 17 CER)

`cd src-tauri && cargo run --example rescore` (normalizer now includes
Zawgyi):

| Config | raw | after normalize (Phase 1) | after normalize (Phase 2) |
|---|---|---|---|
| claude-opus | 0.03% | 0.00% | 0.00% |
| claude-sonnet | 0.63% | 0.45% | 0.45% |
| claude-sonnet-enhance | 0.24% | 0.21% | 0.21% |
| codex-luna-enhance | 17.63% | 17.59% | 17.59% |
| tesseract | 44.77% | 44.70% | **44.88%** |

Tesseract got slightly worse. Its garbled output sometimes looks like Zawgyi
and gets converted. Tesseract is not an app provider, every conversion is
recorded and visible, and the raw text is kept.

## Findings worth remembering

- Sonnet's correction weak spot is **stacked consonants** (ဒ vs ဓ under
  ္) and dropped medials. Stage D is a review aid, not a guarantee.
- Provider regions are good enough to cut strips at the midpoint *most* of
  the time, but one line in four seams was lost. That is not reliable enough
  for automatic use, and relevant to SPEC §12's searchable-PDF question.

## Open

- Real long scans and phone screenshots are needed to revisit the tiling
  default. The same applies to handwriting and Zawgyi-era scans (still
  missing from the test set).
- PDFium is pinned for win-x64 only. macOS and Linux hashes are not added
  yet (Windows first, per SPEC).
- `.docx` does not embed the font file, so the reader needs the font
  installed (the default Myanmar Text ships with Windows).
- A repair retry exists for transcription only. A correction answer that is
  not valid JSON fails the run, which loses nothing, and can be retried.
- Grapheme CER is still not shown inside the dev build (SPEC §11). The
  `rescore` example and the live tests produce it.
