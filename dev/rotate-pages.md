# Rotate pages with AI, in the page layout review (2026-10-29)

Step 2 of the plan in `dev/spike-layout.md`. The split review grid from step 1
became "Rotate and split pages": each page is shown turned and cut as it
will be.

## Done

- Provider calls take a list of images (`OcrProvider::call(…, images: &[&Path], …)`;
  empty = text-only). Claude Code and the Anthropic API label several images
  "Image 1:", "Image 2:" …; Codex gets one `-i` per file and refuses files
  outside the run's temp folder; Copilot one `--attachment` per file; OpenAI
  and Gemini a list of image parts. Media type from the file's first bytes.
- `layout_ai.rs`: per batch of 8 pages, call 1 (`layout/v1`, 768 px
  thumbnails) for kind and rotation axis, call 2 (`layout/pair-v1`, a
  full-resolution crop of the page's text shown upright and upside down,
  panels labelled A/B) for which way up. Which side shows the axis answer
  alternates, so always picking one side cannot score. Each call in a fresh
  temp folder holding only its images; one text-only repair call if an answer
  is not JSON (`layout/repair-v1`). Results store provider, model and both
  prompt versions.
- Schema 5: spine guess cached per (image, rotation); `layout_ai` table.
  Kept out of `runs` on purpose: a run marks a page as having work, which
  blocks splitting.
- `apply_layout`: per page a rotation and an optional cut. A cut page is
  turned first; its halves are stored upright (rotation in the pixels,
  Prepare rotation 0). An uncut page gets the rotation in Prepare; the crop
  box is dropped when the rotation or the page changes. Pages with runs or
  versions are never turned or cut here.
- UI: ↻ per page (the cut is recomputed for the new rotation), "Check with AI
  (N pages)" with the provider picker, progress and Cancel, "AI not sure:
  please look" with the model's note, "Only pages to look at". Choices made
  by hand survive the AI results arriving. English and Burmese.
- Test isolation fix: `sweep_removes_only_stale_run_dirs` swept the real temp
  folder with a 10 ms age, deleting other tests' live run folders; it now
  sweeps a private folder.

## Verified

- `cargo test` 154 pass (new: layout_ai parse/validation, pair image,
  text crop, direction pair corrects a wrong-way axis answer for both A/B
  sides, prose answer repaired once; service: rotation alone, sideways spread
  turned then cut into upright halves, rows start from the AI rotation, pages
  with text refused; Claude multi-image message), three runs in a row;
  clippy, fmt; `bun run check`, `bun test` 24.
- The app's check with real Claude Code Sonnet on the spike images
  (`examples/layout_ai_check.rs`): turned pages right 61/62, upright kept
  93/94, kind 154/156, no failed calls. Both rotation misses were marked not
  confident (b1/p090 left half; b1/p188, nearly blank).
- Real app, new project of 10 test pages made from the two books with known
  answers (sideways 90/270, upside-down spread and half page, wrap cover,
  single cover, upright spreads): AI check 67 s, rotation 10/10, kind 10/10,
  4 marked "not sure". Apply: 17 pages, every one upright and in reading
  order (checked on a sheet of all pages). Light and dark.
- "Split test" project deleted through the app (`delete_project`, storage
  garbage-collected).

## Open

- Codex was not re-measured through the app path (spike: 76% on direction).
- The "Layout test – ဗုဒ္ဓ" project is in the library.
- No real rotated scans yet; still turned copies of real pages.
- Step 3: deskew and the clean-page export for EPUB / searchable PDF.
