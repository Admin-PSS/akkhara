# Akkhara (အက္ခရာ) — Burmese OCR Studio

**English** · [မြန်မာ](README.my.md)

An offline-first desktop app that turns images and scanned PDFs containing
Burmese (and mixed Burmese/English) text into clean, editable **Myanmar
Unicode** text, then helps you correct, translate and analyze it.

Akkhara ships no model and runs no server. The AI work is done by an AI
command-line tool you already use: **Claude Code**, **Codex** or **GitHub
Copilot CLI**. There is no account, no sign-in and no telemetry. Page images
leave your computer only when you run an AI step, and only to the provider
you picked.

![Akkhara: a Pali page next to its Myanmar Unicode transcript](docs/screenshots/workspace-pali.png)

## Download

Get the Windows installer from the
[Releases](https://github.com/Admin-PSS/akkhara/releases/latest) page.
`Akkhara_…_x64-setup.exe` is recommended (no admin rights needed).

The installers are not code-signed yet, so Windows may show "Windows
protected your PC". Click **More info → Run anyway**.

## Features

- **Import** images (PNG, JPG, WEBP, TIFF), PDFs or a clipboard paste.
  Your original files are never changed; the app works on copies.
- **Prepare** scans: split two-page spreads at the spine, rotate (with an AI
  layout check), straighten tilted pages, and boost contrast.
- **Transcribe** to Myanmar Unicode, keeping the reading order (paragraphs,
  headings, lists, tables). Handles stacked Pali consonants, kinzi and
  medials.
- **Correct** spelling and punctuation as a reviewable diff, never applied
  silently.
- **Translate** Burmese ⇄ English, and **analyze** (summaries, questions,
  Pali glosses).
- **Export** to `.txt`, `.md`, `.docx`, searchable PDF and fixed-layout EPUB,
  with a Zawgyi copy when needed.
- Every stage is stored as its own version, so the raw transcription is
  always kept.

## Screenshots

| | |
|---|---|
| ![Burmese to English translation, paragraph by paragraph](docs/screenshots/translation.png) | ![Dark theme with an old-print page](docs/screenshots/dark-oldprint.png) |
| Translate Burmese → English, paragraph by paragraph | Dark theme, old letterpress-style page |
| ![The app in Burmese](docs/screenshots/burmese-ui.png) | |
| The whole interface is also in Burmese | |

The demo pages come from the synthetic test set in `spike/testset/`.

## Requirements

- Windows 10/11 (macOS and Linux builds are not tested yet).
- [Bun](https://bun.sh), [Rust](https://rustup.rs) and the
  [Tauri 2 prerequisites](https://tauri.app/start/prerequisites/).
- At least one AI CLI installed and signed in: Claude Code, Codex CLI or
  GitHub Copilot CLI.

## Getting started

```sh
bun install
bun run tauri dev      # downloads PDFium on first run, then starts the app
```

In dev builds, set `AKKHARA_DATA_DIR` to a folder to use a separate, empty
library (handy for demos and screenshots). Release builds ignore it.

Build an installer:

```sh
bun run tauri build
```

## Checks

```sh
bun run check          # Biome + TypeScript + build
bun test
cd src-tauri && cargo fmt --check && cargo test && cargo clippy --all-targets -- -D warnings
```

## Project layout

| Path | What it holds |
|------|---------------|
| `src/` | React + TypeScript frontend |
| `src-tauri/` | Rust backend, SQLite library, CLI runners |
| `src-tauri/prompts/` | Versioned prompt templates |
| `spike/` | Phase 0 test set (30 pages with ground truth) and accuracy scripts |
| `dev/` | Development logs, one per phase or feature |
| `SPEC.md` | Product and architecture specification |

## Accuracy

The `spike/` test set measures grapheme-level character error rate (CER).
With Claude Code (Sonnet, enhanced images) the error rate on the synthetic
pages is about 0.2%. See `dev/phase-0-spike.md` for every provider's numbers.

## Licence

MIT, see [LICENSE](LICENSE). The bundled fonts are under the SIL Open Font
License, and the Zawgyi detector is ported from Google's myanmar-tools
(Apache-2.0).
