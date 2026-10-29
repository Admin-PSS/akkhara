# Step 3: straighten pages and clean page images for export (2026-10-29)

Third of the agreed order (split → rotate via AI → deskew + clean export).
Both parts are local, with no AI.

## What was done

- **Straighten (deskew)**, `src-tauri/src/deskew.rs`.
  - Detector: downscale to 1000 px, Otsu threshold, then take the ink inside
    a central ellipse. Score each tilt by the sum of squared steps between
    rows of the projected ink. Search ±8° at 0.25°, then refine to 0.025°.
  - `None` when there are no clear lines: best/median score < 1.4, too
    little or too much ink, or the best tilt is at the edge of the range.
  - Turns under 0.3° are left alone (`detect`). `measure` gives the
    unrounded angle.
  - Rotation: bilinear, same canvas, corners filled with the paper colour.
- **`PrepSettings.deskew`**: a clockwise turn in degrees.
  - Applied after `rotate` and before `crop`, for OCR, the views and both
    exports.
  - Left out of the JSON when 0, so pages without it keep their cache keys.
  - `with_geometry_of` / `geometry()` replace the hand-copied rotate+crop in
    the cross-check prep and the exports.
  - The turn stays valid across 90° rotations, since a tilt's direction does
    not change when the page is turned. Split halves inherit the page's turn.
  - When settings are applied to several selected pages, each page keeps its
    own turn.
- **Straighten pages** (workspace header).
  - Detects every page that has no turn yet, on up to 8 threads (shared
    `per_page` helper, also used by `layout_rows`), with progress on the
    button.
  - Pages that already have a turn are kept. The report counts turned, kept
    and no-lines pages.
- **Prepare panel**: Straighten ↶ / ↷ (0.1°), the angle, Auto and Reset.
- **Cleaned pages**, `src-tauri/src/clean.rs`.
  - Paper estimate: the 90th percentile per block (1/48 of the page).
    Blocks darker than 60% of the paper are pictures or edges; they are
    filled from their neighbours, then smoothed.
  - Divide the page by the paper estimate. White point at 92% of paper,
    black point at the 1st percentile (capped at 110), gamma 1.8, grayscale.
  - Colour pages stay as scanned. Colour is measured after the paper's tint
    is taken out: more than 3% of pixels with colour strength over 60, or
    more than 6% cool-hued (blue, green, purple) over 25.
  - No speck removal: it would delete ံ and ့.
  - Cached as `Storage::cleaned`, and shown in the image pane's **Cleaned**
    view, so the preview is exactly what is exported.
- **Export dialog**: "Page images: As scanned / Cleaned" for PDF and EPUB,
  remembered as `export.clean`. Grayscale pages are stored as 1-channel JPEG.

## How it was verified

- **Spike**: `cargo run --release --example deskew_spike` on both sample
  books. It cuts each spread at the spine, giving 549 pages, then tilts each
  page by a known amount (−3°…+4°) and measures again.
  - Error (unrounded) median 0.05°, p90 0.125°, p99 0.25°; 15 pages are
    over 0.2° and the worst is 1.1°.
  - 3 pages had no lines found (near-blank); for 2 more the tilted copy was
    missed.
  - Detection takes about 16–30 ms per page at 150 dpi.
  - First version: box-shaped sampling made specks on blank pages vote for
    0°, giving a max error of 3°. Switching to an ellipse fixed it.
  - Real tilt as scanned: 338 of 549 pages ≥ 0.3°, 56 ≥ 1°, max 2.08°
    (book 1, photographed pages).
  - Checked by eye on the 2.08° page, zoomed with guide lines: before, the
    lines drift down to the right; after, they sit level.
- **Colour rule**: measured on every page of both books
  (`deskew_spike colour`).
  - The colour pages are exactly the covers and colour plates: 9 of 549.
  - Text pages carry a blue scanner watermark, a purple library stamp and
    brown foxing, and stay cleanable.
  - Plain colour strength alone could not separate them: at 30 it flagged
    almost every page of book 1, at 60 it missed a faded teal print, which
    the clean step then erased.
- **Clean look**: before/after sheets in `spike/deskew/clean/` (not
  committed: book images).
  - The first white point (86%) broke thin strokes. At 92% with gamma 1.8
    the strokes are whole.
- **Real app** ("Layout test – ဗုဒ္ဓ", 17 pages from both books):
  - Straighten pages: 8 of 17 turned, largest 1.8°, 2 without lines, in
    about 1 s.
  - Nudge then Auto restores −1.78°.
  - Prepared, Original and Cleaned views and the export dialog checked in
    light and dark, and in Burmese.
  - EPUB and PDF exported both ways. Cleaned: 15 grayscale pages and the
    2 covers in colour.
  - Found a bug this way: `JpegEncoder::encode_image(&DynamicImage)` sees
    RGBA pixels, so grayscale pages were stored as RGB. Fixed by encoding the
    buffer; tests now cover the JPEG colour type and a grayscale page
    rendered through pdfium.
- `cargo fmt --check`, `cargo test` (165), `cargo clippy --all-targets -D
  warnings`, `bun run check`, `bun test` (24).

## Still open

- Cleaned files are only about 7% smaller: paper grain still costs JPEG
  bytes.
- A pale coloured watermark lighter than the white point disappears (seen
  with the yellow "burmeseclassic.com" mark). This is not targeted; a dark
  one stays.
- Very dark spine edges (book 2) are not paper and stay dark.
- A gray-tint box in a black-and-white page would be flattened like paper.
- Changing a page's turn after transcription shifts its text regions a
  little: under 2% at the corners for 2°. Regions are approximate anyway.
- No measure on genuinely tilted flatbed scans of other books yet.
