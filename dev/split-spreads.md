# Split two-page scans (2026-10-29)

Step 1 of the plan agreed after `dev/spike-layout.md`: split first, then
rotation (AI), then deskew and the clean-page export. The user chose: a
wrap-around cover keeps only the front cover.

## Done

- `layout.rs`: the spike's spine finder (lowest column-median brightness in
  35–65% of the width, mild pull to 50%) and the cut. Wider than 1.1 ×
  height is proposed as a spread. "Front cover only" keeps the part right of
  the cut (Burmese books open left to right, so the front cover is on the
  right of an unfolded cover).
- Schema 4: `pages.origin_image / origin_part / origin_name`, and a
  `layout_guesses` cache keyed by image. `split_page` replaces a page by its
  parts in place (later pages move down) in one transaction; `merge_split`
  undoes it. The scan stays referenced, so garbage collection keeps it.
- Never on a page with runs or versions (split and undo both refuse), and not
  on a page rotated in Prepare (cut lines would not match; rotation is step
  2). Halves keep the page's prep settings without the crop box.
- Commands `layout_rows` (all cores, progress event), `split_pages`,
  `unsplit_page`. UI: Workspace → "Split two-page scans…": review grid with
  the red cut on each page; click to move it; Zoom for the full image with
  ‹ › nudges of 0.25%; per page Split / Keep as one page / Front cover only;
  "Split all wide pages" / "Keep all"; "Undo split" on parts. English and
  Burmese strings.

## Verified

- `cargo test` 145 pass (6 new in `layout`, 4 new in `service`: guess,
  order and undo, front cover, pages with text are never cut or merged),
  clippy and fmt clean; `bun run check`, `bun test` 24 pass.
- The app's `layout::find_spine` against the spike's cuts on all 275 real
  pages: largest difference 0.0005 of the width (`layout_spike -- check-lib`).
- Real app, book 2 (86 pages, 150 DPI) in a new project "Split test –
  အလယ်တန်းကဗျာ": grid proposed 85 splits and kept the cover; Apply gave
  171 pages in order, named "… p. 2 (left)" / "(right)", in 32 s; Undo split
  restored p. 2 as the 1154 px scan in place (170 pages). Light and dark,
  English and Burmese, at 800×600.
- Bug found and fixed in that run: the grid reloaded when the Workspace
  re-rendered (its `onClose` changed identity), throwing away the user's
  cuts; a nudged cut to 49.2% was applied as the original 48.7%. Retested:
  49.2% applied.
- The library was backed up before the first run on schema 4.

## Open

- The AI layout check (covers, singles, rotation) needs several images per
  provider call; providers take one image today. Planned with step 2.
- On b1-style books the cut can sit on a second crease (~1% off, 5 of 187
  spreads in the spike); check with Zoom.
- Splitting PNG-encodes each half; 85 spreads took 32 s with no progress
  bar (the button shows a spinner).
- The "Split test" project is still in the library.
