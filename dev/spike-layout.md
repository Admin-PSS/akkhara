# Spike: layout check for book scans (2026-10-29)

Question: can Akkhara split two-page spread scans and fix rotation
automatically, with the user's own Claude Code / Codex / Copilot doing the
judgement and local code doing the precise work? No app code changed; this
is measurement only.

## Test set

Two of the user's Burmese book PDFs in `spike/layout/samples/` (not
committed: large, possibly copyrighted). Rendered at 150 DPI with the app's
own `pdf::render_pages` (`cargo run --release --example layout_spike -- render`).

| | b1: ငြိမ်းကျော် – အစဉ်သဖြင့် | b2: အလယ်တန်းကဗျာ |
|---|---|---|
| Pages | 189 (Word 2019 PDF, every page the same 720×468 pt box) | 86 (Acrobat 2013, owner-password, opens without one) |
| Spreads | 187 | 85 |
| Other | p1, p189: wrap-around covers | p1: single front cover |
| Spine | thin fold line, sewing holes and rust stains along it | wide black gutter shadow, position moves 48–56% |
| Paper | yellowed, faded print, purple stamps, "PDF CREATOR" watermark | black and white, grain noise, watermark over the gutter |
| Rotation | none | none (slight tilt on some) |

Labels: `spike/layout/labels.json` (kind for every page, verdict on the
detector's cut). Rotation was tested with turned copies: 39 spreads and 39
half pages, turned 90/180/270 in turn (`-- thumbs`).

## 1. Local spine finder (`examples/layout_spike.rs`)

The rule that worked on both books: **cut at the column whose median
brightness is lowest in the middle 35–65%, with a mild pull towards 50%.**
A fold line, sewing line or gutter shadow runs the full page height and
darkens the median; text, holes and stains cover part of a column and do
not.

Failed first: "darkest column" (b1 paper next to text is as dark as the
crease), "widest text-free strip" (b2 is poetry; short lines leave white
strips inside a page), and a fine text mask (sewing holes split the gutter).

Result, by eye (review sheets `-- spine`, 60 pages also zoomed):

- b1: on the fold on 182 spreads. On 5 (p003, p012, p044, p047, p079) it
  took a second crease about 1.2% of the width from the fold: no text cut,
  but uneven margins. The sewing holes (symmetric pairs) show the true fold.
- b2: inside the gutter shadow on all 85; no text touched (p036 closest).
- Plain centre cut (the pdf_toolkit method), on the 52 zoomed off-centre
  spreads: clips line ends on **6 b2 pages** (p024, p073, p082, p083, p085,
  p086).

An automatic "text rows cut" score was tried and dropped: watermarks on the
fold, the b1 crease and b2 grain register as print. Only 60 of 272 spreads
were checked zoomed; a 1% error is not visible on the other 212.

## 2. AI layout check (`spike/scripts/layout-ai.ts`, prompt `layout/v1`)

353 images (768 px), 8 per call, shuffled. Same least-privilege flags as
Phase 0, fresh temp folder per call, no tool calls seen in any run. Full
table: `spike/layout/results/REPORT.md`.

| | Claude Code Sonnet | Codex gpt-6-luna | Copilot claude-sonnet-5.5 |
|---|---|---|---|
| Kind correct | 99.2% | 98.6% | 96.5% |
| Covers | all 3 right | all 3 right | all 3 right |
| Upright pages wrongly turned | 0 / 275 | 0 / 275 | 0 / 230 |
| Turned images: rotation right | 46/78 (59%) | 37/78 (47%) | 25/59 (42%) |
| Axis right (upright vs sideways) | 77/78 | 78/78 | 57/59 |
| Spine within 2% of the local cut | 92.9% | 96.1% | 93.3% |
| Mistakes it marked "not confident" | 19 of 35 | 0 of 45 | 17 of 38 |
| Failed calls | 0/45 | 0/45 | 8/45 (prose instead of JSON) |
| Cost / time | $1.51, 11 min | subscription, 12 min | subscription, 14 min |

The "kind" misses are b1 p002–p004 (inside cover with coloured paper +
title page) called `wrap_cover`; harmless if covers go to review anyway.

**Rotation misses are all direction, not axis**: 180 read as 0, 270 as 90.
Mostly b1 (faded). Copilot's prose answers also quoted page headers that are
not on the page.

## 3. Direction: yes/no vs comparison

Full-resolution text crops (about 520×500 px) from the same 78 pages, half
turned 180.

- `layout/flip-v1` ("upright or upside down?"): Claude 73%, Codex 62%.
  Strong "upright" bias: Claude caught 18 of 39 upside-down crops, Codex 11.
  Copilot 46/48 but 4 of 10 calls failed on format.
- `layout/pair-v1` (the same crop shown both ways, "which panel, A or B, is
  upright?"): **Claude 78/78 (100%), $0.35**; Copilot 77/78 (no failures);
  Codex 59/78 (76%).

## Design this points to

1. **Local first, per scan:** spine by column median; wide pages are
   spread candidates.
2. **AI layout check** (`layout/v1`, small thumbnails, 8 per call): kind
   (spread / single / wrap_cover / blank / other) and rotation **axis** only.
   Covers and anything not "spread" or not confident go to review.
3. **AI direction check** (`layout/pair-v1`) on a full-resolution text crop
   of each page after the axis is fixed. Claude: about $0.0045 a page.
4. **Review grid** with the proposed cut and rotation before anything is
   applied; originals are never touched.
5. Prefer Claude Code (or Copilot with a repair retry). Codex is fine for
   kind and spine but not for direction.

## Open

- No real rotated scans: rotation was tested on turned copies only.
- Labels for the spine come from checking the detector's own output by eye,
  not from independent measurement; 212 spreads only on small sheets.
- The local cut on b1 can sit on a second crease (5 pages); the hole
  symmetry could fix it, not tried.
- Deskew and the "clean page" export look are not tested yet.
- Only Sonnet-class models tried; Opus, and Copilot with a repair retry,
  not measured.
- Tuning and scoring used the same two books (no held-out set).
