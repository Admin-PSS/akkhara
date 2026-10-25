# Phase 1 — Images → text

Date: 2026-10-25. Status: **done**, with the open items listed below.

## What was done

- **App:** Tauri 2 + React/TS (Vite, Bun) + Rust. Capabilities: core IPC
  plus native open/save dialogs only (no fs, shell or http plugins). The
  frontend reaches data only through typed commands (`src/lib/api.ts` ↔
  `src-tauri/src/commands.rs`).
- **Import** (`storage.rs`): PNG, JPG, WEBP, TIFF, GIF and BMP files, plus
  clipboard paste. Originals are opened read-only and copied once to
  `storage/images/<sha256>.<ext>`. HEIC/AVIF and PDF are rejected with a
  clear message (PDF is Phase 2). Deleting a project or page garbage-collects
  only the app's own copies.
- **Prepare** (`prep.rs`): EXIF orientation, rotate, crop (drawn on the
  rotated page), grayscale, auto-levels, contrast, 2× upscale below 1600 px
  (output capped at 3000 px), sharpen. The default is "enhance", per Phase 0.
  Results are cached by (image, settings). Before/after toggle in the UI.
- **Transcribe** (`providers/`, `jobs.rs`): Claude Code and Codex adapters
  using the Phase 0 flags.
  - Each run gets a fresh temp dir, removed on success, failure and cancel.
  - On Windows the whole process tree is killed (`taskkill /T`), and the
    child gets `CREATE_NO_WINDOW`.
  - Timeout of 10 min and an 8 MB output cap; stdout is decoded as UTF-8
    bytes.
  - Strict JSON parsing (`deny_unknown_fields`) with one repair retry, which
    is text-only and sends no image. If the repair fails, the raw text is
    stored as "needs review".
  - Unexpected tool use discards the result.
  - Friendly messages for credits, sign-in, rate limits, old Codex, and a
    model not on the plan.
  - Two background workers. Each run records its provider, model, mode,
    prep and `prompt_version`.
- **Normalize** (`normalize.rs`, Stage C), at two levels:
  - *Full*, for provider output: duplicate marks, ဿ / ဩ / ဪ equivalents, and
    context look-alikes ၀/ဝ, ၇/ရ, ဥ/ဉ.
  - *Canonical*, for user edits: NFC, zero-width characters and mark order
    only, never a visible change.

  Every change is recorded. Latin letters glued inside a Myanmar word are
  flagged, not changed.
- **Versions** (`db.rs`): raw transcription and normalized version are
  written in one transaction. AI output never replaces a page whose current
  text descends from a user edit. The user sees "a newer transcription
  exists" and can switch via History. Edits are new `edit` versions.
- **Review UI:**
  - Page strip with status dots and multi-select; image pane with zoom and
    region highlight for the active block.
  - Text pane: Transcript and Notes tabs; Corrected and Translation shown
    disabled until later phases.
  - Uncertain spans get a wavy underline with alternatives on hover.
    F8 / Shift+F8 step through them.
  - Illegible chip; normalization change list; raw output for needs-review
    pages.
  - Click to edit; Ctrl+S saves; pending edits auto-save when leaving the
    page.
- **Export:** copy page, copy all, and `.txt` (UTF-8, optional form-feed
  page breaks). Export refuses to write over an imported original.
- **Run bar:** provider, model (`codex debug models` / built-in Claude list),
  mode, scope (page / selected / all), job list with elapsed time, cancel and
  retry.
- **Setup:** provider dialog with detected path and version, a warning for an
  old Codex, a manual path override, and install help when neither CLI is
  found.
- **i18n:** English and Burmese catalogs, with a compile-time key check and a
  test that placeholders match. Noto Sans Myanmar and Padauk are bundled with
  `unicode-range`; Burmese text gets `lang="my"`.

## Grapheme contract changed to Unicode 17

`unicode-segmentation` 1.13 implements Unicode 17, where GB9c joins a Myanmar
stack or kinzi with the following consonant (ဒ္ဓ is **one** cluster). Phase
0's TS harness used Bun's ICU 73 (Unicode 15), which splits stacks. The app
(Rust) is now the contract. The UI never segments text: Rust sends UTF-16
offsets for every highlight, because WebView2's ICU version may differ.
`examples/rescore.rs` re-scores Phase 0 with the app rules: every
configuration moved by ≤ 0.4 points, so the Phase 0 decisions stand.

## OCR quality: normalizer before/after (Phase 0 outputs, Unicode 17 CER)

`cd src-tauri && cargo run --example rescore`

| Config | CER raw | CER after normalize |
|---|---|---|
| claude-opus | 0.03% | 0.00% |
| claude-sonnet | 0.63% | 0.45% |
| claude-sonnet-enhance | 0.24% | 0.21% |
| codex-luna | 27.07% | 27.07% |
| codex-luna-enhance | 17.63% | 17.59% |
| codex-luna-high | 22.46% | 22.46% |
| tesseract | 44.77% | 44.70% |

No configuration got worse. The normalizer leaves all 27 ground-truth files
unchanged (test `phase0_ground_truth_is_a_fixed_point`).

## How it was verified

- `cargo fmt --check`, `cargo clippy --all-targets -D warnings`, and
  `cargo test`: 57 tests. They cover:
  - an import that never modifies the original (bytes and mtime);
  - cancel and timeout killing the process tree;
  - cancel writing no version, and the temp dir being removed on every
    path;
  - AI output never replacing user edits;
  - rejection of unknown fields and injected output;
  - concurrent cache builds;
  - schema-version refusal.
- `bun run check` (Biome + tsc + Vite build) and `bun test`: 24 tests.
- Live CLIs (`cargo test --test live -- --ignored`):
  - Claude Sonnet: 0.00% CER on the Pali and chat pages.
  - Codex 0.164 gpt-6-luna: 2.47% CER on the mixed page.
  - No `akkhara-run-*` dirs were left behind.
  - Global Codex 0.125 is detected, with the update warning.
- Real app (`bun run tauri dev`), driven over WebView2's debug port:
  - Created a project with a Burmese name and imported 5 test pages.
  - All 5 transcribed with Claude Sonnet: 5/5 succeeded. Each run used the
    right mode (screenshot, old print, print).
  - Screenshots checked in light and dark themes, with the English and
    Burmese UI. Stacks, kinzi and medials render correctly in the image,
    transcript and UI chrome.
  - The 5 source files were byte-identical afterwards (`sha256sum -c`).
- Bug found and fixed during that run: concurrent requests for the same
  thumbnail made the second rename fail on Windows. Cache writes now treat
  "already exists" as success, with a regression test. Dependencies are also
  built with `opt-level = 2` in dev; the unoptimized image pipeline was too
  slow.

## Open

- Real pages (handwriting, Zawgyi-era scan, phone photos) are still needed,
  as in Phase 0.
- Deskew is not implemented (rotate is manual). Tiling is Phase 2.
- Zawgyi detection and conversion are Phase 2 (SPEC §10). Until then, the
  normalizer does not detect Zawgyi.
- Grapheme CER is not yet shown in the dev build (SPEC §11). The
  `rescore` example produces the numbers; a dev-only view is a small follow-up.
- Global Codex is 0.125 on this machine. The app shows the update warning;
  run `npm i -g @openai/codex@latest`.
- No signed installer yet (Phase 4). `bun run tauri build` has not been
  tried.
