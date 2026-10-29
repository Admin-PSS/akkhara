# Layout check spike: results

Generated 2026-10-29 by `bun spike/scripts/layout-score.ts`. 353 test images: 275 pages as scanned, 39 spreads and 39 half pages turned 90/180/270 degrees. Truth: `spike/layout/labels.json`; spine error is measured against the local detector's cut, which was checked by eye (see `dev/spike-layout.md`).

| Run | Answered | Kind correct | Upright pages wrongly rotated | Turned images: rotation correct | Spine error, % width (median / 90th / max) | Spine within 2% | Mistakes marked confident | Cost | Time | Tools used |
|---|---|---|---|---|---|---|---|---|---|---|
| claude-sonnet | 353/353 | 99.2% | 0.0% | 46/78 (59.0%) | 0.3 / 1.6 / 16.8 | 92.9% | 16 of 35 | $1.51 | 11.1 min, 45 calls | none |
| codex-luna | 353/353 | 98.6% | 0.0% | 37/78 (47.4%) | 0.3 / 1.2 / 4.3 | 96.1% | 45 of 45 | subscription | 11.9 min, 45 calls | none |
| copilot-sonnet55 | 289/353 | 96.5% | 0.0% | 25/59 (42.4%) | 0.3 / 1.5 / 4.8 | 93.3% | 21 of 38 | subscription | 14.0 min, 45 calls, 8 failed | none |

## claude-sonnet

Rotation by case: half 180: 7/13, half 270: 6/13, half 90: 8/13, spread 180: 7/13, spread 270: 6/13, spread 90: 12/13. Wrong answers flagged "not confident": 19 of 35.

Covers: b1/p001 → wrap_cover ("PDF creator text on spine and cover"); b1/p189 → wrap_cover ("PDF creator text on spine and cover"); b2/p001 → single ("Front cover only, watermark text").

Mistakes:

- b1-p002.jpg: kind wrap_cover (truth spread) [not confident]
- b1-p003.jpg: kind wrap_cover (truth spread)
- b1-p004-r90.jpg: kind wrap_cover (truth spread) [not confident]
- b1-p011-r180.jpg: rotation 0 (truth 180)
- b1-p013-R-r180.jpg: rotation 0 (truth 180) [not confident]
- b1-p018-r270.jpg: rotation 90 (truth 270)
- b1-p020-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p027-R-r90.jpg: rotation 270 (truth 90) [not confident]
- b1-p041-R-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p055-R-r180.jpg: rotation 0 (truth 180)
- b1-p060-r270.jpg: rotation 90 (truth 270)
- b1-p062-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p074-r180.jpg: rotation 0 (truth 180)
- b1-p083-R-r270.jpg: rotation 90 (truth 270)
- b1-p090-L-r90.jpg: rotation 180 (truth 90) [not confident]
- b1-p097-R-r180.jpg: rotation 0 (truth 180)
- b1-p102-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p104-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p116-r180.jpg: rotation 0 (truth 180) [not confident]
- b1-p118-L-r180.jpg: rotation 0 (truth 180)
- b1-p137-r180.jpg: rotation 0 (truth 180)
- b1-p139-R-r180.jpg: rotation 0 (truth 180)
- b1-p146-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p158-r180.jpg: rotation 0 (truth 180)
- b1-p165-r270.jpg: rotation 90 (truth 270)
- b1-p167-R-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p172-r90.jpg: rotation 270 (truth 90)
- b1-p179-r180.jpg: rotation 0 (truth 180)
- b1-p181-R-r180.jpg: rotation 0 (truth 180) [not confident]
- b1-p186-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p006-R-r90.jpg: rotation 270 (truth 90) [not confident]
- b2-p039-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p048-R-r90.jpg: rotation 270 (truth 90) [not confident]
- b2-p060-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p069-L-r90.jpg: rotation 270 (truth 90)

## codex-luna

Rotation by case: half 180: 7/13, half 270: 4/13, half 90: 9/13, spread 180: 5/13, spread 270: 2/13, spread 90: 10/13. Wrong answers flagged "not confident": 0 of 45.

Covers: b1/p001 → wrap_cover; b1/p189 → wrap_cover; b2/p001 → single.

Mistakes:

- b1-p002.jpg: kind wrap_cover (truth spread)
- b1-p003.jpg: kind wrap_cover (truth spread)
- b1-p004.jpg: kind wrap_cover (truth spread)
- b1-p004-r90.jpg: kind wrap_cover (truth spread)
- b1-p004-r90.jpg: rotation 270 (truth 90)
- b1-p006-L-r90.jpg: rotation 270 (truth 90)
- b1-p011-r180.jpg: rotation 0 (truth 180)
- b1-p013-R-r180.jpg: rotation 0 (truth 180)
- b1-p018-r270.jpg: rotation 90 (truth 270)
- b1-p027-R-r90.jpg: rotation 270 (truth 90)
- b1-p032-r180.jpg: rotation 0 (truth 180)
- b1-p039-r270.jpg: rotation 90 (truth 270)
- b1-p041-R-r270.jpg: rotation 90 (truth 270)
- b1-p048-L-r90.jpg: rotation 270 (truth 90)
- b1-p053-r180.jpg: rotation 0 (truth 180)
- b1-p055-R-r180.jpg: rotation 0 (truth 180)
- b1-p062-L-r270.jpg: rotation 90 (truth 270)
- b1-p069-R-r90.jpg: rotation 270 (truth 90)
- b1-p074-r180.jpg: rotation 0 (truth 180)
- b1-p081-r270.jpg: rotation 90 (truth 270)
- b1-p095-r180.jpg: rotation 0 (truth 180)
- b1-p097-R-r180.jpg: rotation 0 (truth 180)
- b1-p102-r270.jpg: rotation 90 (truth 270)
- b1-p104-L-r270.jpg: rotation 90 (truth 270)
- b1-p118-L-r180.jpg: rotation 0 (truth 180)
- b1-p123-r270.jpg: rotation 90 (truth 270)
- b1-p137-r180.jpg: rotation 0 (truth 180)
- b1-p139-R-r180.jpg: rotation 0 (truth 180)
- b1-p146-L-r270.jpg: rotation 90 (truth 270)
- b1-p151-r90.jpg: rotation 270 (truth 90)
- b1-p158-r180.jpg: rotation 0 (truth 180)
- b1-p165-r270.jpg: rotation 90 (truth 270)
- b1-p167-R-r270.jpg: rotation 90 (truth 270)
- b1-p179-r180.jpg: rotation 0 (truth 180)
- b1-p181-R-r180.jpg: rotation 0 (truth 180)
- b1-p186-r270.jpg: rotation 90 (truth 270)
- b2-p006-R-r90.jpg: kind spread (truth single)
- b2-p018-r270.jpg: rotation 90 (truth 270)
- b2-p020-R-r270.jpg: rotation 90 (truth 270)
- b2-p039-r270.jpg: rotation 90 (truth 270)
- b2-p041-L-r270.jpg: rotation 90 (truth 270)
- b2-p046-r90.jpg: rotation 270 (truth 90)
- b2-p060-r270.jpg: rotation 90 (truth 270)
- b2-p062-R-r270.jpg: rotation 90 (truth 270)
- b2-p081-r270.jpg: rotation 90 (truth 270)
- b2-p083-L-r270.jpg: rotation 90 (truth 270)

## copilot-sonnet55

Rotation by case: half 180: 6/12, half 270: 0/10, half 90: 6/8, spread 180: 4/10, spread 270: 0/9, spread 90: 9/10. Wrong answers flagged "not confident": 17 of 38.

Covers: b1/p001 → wrap_cover ("PDF creator watermark text on spine and front"); b1/p189 → wrap_cover ("PDF creator watermark text on spine and front"); b2/p001 → single ("Front cover with website watermark").

Mistakes:

- b1-p002.jpg: kind wrap_cover (truth spread) [not confident]
- b1-p003.jpg: kind wrap_cover (truth spread)
- b1-p011-r180.jpg: rotation 0 (truth 180)
- b1-p013-R-r180.jpg: rotation 0 (truth 180) [not confident]
- b1-p018-r270.jpg: rotation 90 (truth 270)
- b1-p020-L-r270.jpg: rotation 180 (truth 270)
- b1-p041-R-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p053-r180.jpg: rotation 0 (truth 180)
- b1-p055-R-r180.jpg: rotation 0 (truth 180)
- b1-p060-r270.jpg: rotation 90 (truth 270)
- b1-p062-L-r270.jpg: kind spread (truth single) [not confident]
- b1-p062-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p097-R-r180.jpg: rotation 0 (truth 180)
- b1-p102-r270.jpg: rotation 90 (truth 270)
- b1-p109-r90.jpg: rotation 270 (truth 90)
- b1-p116-r180.jpg: rotation 0 (truth 180) [not confident]
- b1-p118-L-r180.jpg: rotation 0 (truth 180)
- b1-p123-r270.jpg: rotation 90 (truth 270)
- b1-p125-R-r270.jpg: rotation 90 (truth 270)
- b1-p137-r180.jpg: rotation 0 (truth 180)
- b1-p139-R-r180.jpg: rotation 0 (truth 180)
- b1-p144-r270.jpg: rotation 90 (truth 270)
- b1-p146-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b1-p158-r180.jpg: rotation 0 (truth 180)
- b1-p167-R-r270.jpg: rotation 180 (truth 270) [not confident]
- b1-p179-r180.jpg: rotation 0 (truth 180)
- b1-p181-R-r180.jpg: rotation 0 (truth 180) [not confident]
- b1-p186-r270.jpg: rotation 90 (truth 270)
- b1-p188-L-r270.jpg: rotation 90 (truth 270)
- b2-p027-L-r90.jpg: kind spread (truth single) [not confident]
- b2-p027-L-r90.jpg: rotation 270 (truth 90) [not confident]
- b2-p034-R-r180.jpg: kind spread (truth single) [not confident]
- b2-p039-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p041-L-r270.jpg: kind spread (truth single) [not confident]
- b2-p041-L-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p048-R-r90.jpg: kind other (truth single) [not confident]
- b2-p060-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p062-R-r270.jpg: kind spread (truth single) [not confident]
- b2-p062-R-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p069-L-r90.jpg: kind spread (truth single) [not confident]
- b2-p069-L-r90.jpg: rotation 270 (truth 90) [not confident]
- b2-p081-r270.jpg: rotation 90 (truth 270) [not confident]
- b2-p083-L-r270.jpg: kind spread (truth single)
- b2-p083-L-r270.jpg: rotation 90 (truth 270)

