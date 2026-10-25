//! Tiling for tall or dense pages (SPEC §6, Stage A): horizontal strips with
//! ~10% overlap, transcribed separately, merged by matching the lines that
//! appear in both neighbours.

use crate::grapheme;
use crate::transcript::{Block, Encoding, Region, Transcription};

pub const OVERLAP: f64 = 0.10;
pub const MAX_TILES: usize = 6;

/// Setting: 0 = off (default), 1 = auto (tall pages only), 2..=6 strips.
/// Off by default: in Phase 2 tests whole pages did as well or better, and
/// the seam merge relies on approximate regions (dev/phase-2-*.md).
pub const AUTO: u8 = 1;

pub fn tile_count(setting: u8, width: u32, height: u32) -> usize {
    match setting {
        0 => 1,
        n @ 2..=6 => n as usize,
        _ => {
            let ratio = height as f64 / width.max(1) as f64;
            if ratio <= 2.2 {
                1
            } else {
                ((ratio / 1.5).ceil() as usize).clamp(2, MAX_TILES)
            }
        }
    }
}

/// Pixel rows [y0, y1) of each strip, overlapping by OVERLAP of a strip.
pub fn strips(height: u32, n: usize) -> Vec<(u32, u32)> {
    let n = n.max(1);
    let step = height as f64 / n as f64;
    let pad = step * OVERLAP;
    (0..n)
        .map(|i| {
            let y0 = (i as f64 * step - pad).max(0.0).round() as u32;
            let y1 = ((i + 1) as f64 * step + pad).min(height as f64).round() as u32;
            (y0, y1.max(y0 + 1))
        })
        .collect()
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Same line read twice (once per strip). `may_be_cut`: this line sits at a
/// strip edge, so one reading can be a prefix or suffix of the other.
/// Otherwise kept strict: liturgical text repeats near-identical lines.
fn same_line(a: &str, b: &str, may_be_cut: bool) -> bool {
    let (a, b) = (squash(a), squash(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let (short, long) = if grapheme::count(&a) <= grapheme::count(&b) {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let fragment = may_be_cut
        && grapheme::count(short) >= 4
        && (long.starts_with(short.as_str()) || long.ends_with(short.as_str()));
    let near = grapheme::count(short) * 20 >= grapheme::count(long) * 19
        && grapheme::cer(long, short) <= 0.05;
    fragment || near
}

/// Whether a (page-mapped) region touches the overlap band; true if unknown.
fn in_band(r: Option<&Region>, band: (f64, f64)) -> bool {
    const SLACK: f64 = 0.02;
    r.is_none_or(|r| r.y < band.1 + SLACK && r.y + r.h > band.0 - SLACK)
}

/// How many blocks at each seam to compare.
const SEAM: usize = 4;

/// Merge per-strip transcriptions (in top-to-bottom order) into one page.
/// `spans` are the strips' [y0, y1) as fractions of the page height.
pub fn merge(parts: Vec<((f64, f64), Transcription)>) -> Transcription {
    let mut blocks: Vec<Block> = Vec::new();
    let mut langs: Vec<String> = Vec::new();
    let mut encoding = Encoding::Unknown;
    let mut notes: Vec<String> = Vec::new();
    let mut prev_end = 0.0;
    let mut prev_start = 0;
    for (k, ((y0, y1), t)) in parts.into_iter().enumerate() {
        let band = (y0, prev_end);
        prev_end = y1;
        for l in t.page_language {
            if !langs.contains(&l) {
                langs.push(l);
            }
        }
        if encoding == Encoding::Unknown {
            encoding = t.script_encoding_seen;
        }
        if !t.notes.trim().is_empty() {
            notes.push(t.notes);
        }
        let mut incoming: Vec<Block> = t.blocks;
        for b in &mut incoming {
            b.region = b.region.take().map(|r| Region {
                x: r.x,
                w: r.w,
                y: y0 + r.y * (y1 - y0),
                h: r.h * (y1 - y0),
            });
        }
        let prev_strip = std::mem::replace(&mut prev_start, blocks.len());
        if k > 0
            && blocks[prev_strip..]
                .iter()
                .chain(&incoming)
                .all(|b| b.region.is_some())
        {
            // With regions: cut at the middle of the overlap band. Lines cut
            // off at a strip edge lie beyond the midpoint and are dropped;
            // lines near the midpoint are whole in both strips.
            let mid = (band.0 + band.1) / 2.0;
            let center = |b: &Block| b.region.as_ref().map_or(0.0, |r| r.y + r.h / 2.0);
            let tail = blocks.split_off(prev_strip);
            blocks.extend(tail.into_iter().filter(|b| center(b) < mid));
            incoming.retain(|b| center(b) >= mid);
            // Safety net: the same line on both sides of the cut.
            if let (Some(p), Some(q)) = (blocks.last(), incoming.first()) {
                if squash(&p.text) == squash(&q.text)
                    && in_band(p.region.as_ref(), band)
                    && in_band(q.region.as_ref(), band)
                {
                    incoming.remove(0);
                }
            }
            prev_start = blocks.len();
            blocks.extend(incoming);
            continue;
        }
        // Without regions: align the end of what we have with the start of this strip: the
        // longest run of pairwise-equal lines (cut lines only at the edges).
        let overlap = if k == 0 {
            0
        } else {
            (1..=SEAM.min(blocks.len()).min(incoming.len()))
                .rev()
                .find(|&m| {
                    let tail = &blocks[blocks.len() - m..];
                    (0..m).all(|j| {
                        let (p, q) = (&tail[j], &incoming[j]);
                        in_band(p.region.as_ref(), band)
                            && in_band(q.region.as_ref(), band)
                            && same_line(&p.text, &q.text, j == 0 || j == m - 1)
                    })
                })
                .unwrap_or(0)
        };
        let base = blocks.len() - overlap;
        for (j, q) in incoming.into_iter().enumerate() {
            if j < overlap {
                // Keep the fuller reading of a duplicated line.
                let p = &mut blocks[base + j];
                if grapheme::count(&squash(&q.text)) > grapheme::count(&squash(&p.text)) {
                    p.text = q.text;
                    p.uncertain = q.uncertain;
                    p.illegible = q.illegible;
                }
            } else {
                blocks.push(q);
            }
        }
    }
    for (i, b) in blocks.iter_mut().enumerate() {
        b.id = format!("b{}", i + 1);
    }
    Transcription {
        page_language: langs,
        script_encoding_seen: encoding,
        blocks,
        notes: notes.join(" "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_tiles_only_tall_pages() {
        assert_eq!(tile_count(AUTO, 1100, 1500), 1);
        assert_eq!(tile_count(AUTO, 720, 3000), 3);
        assert_eq!(tile_count(AUTO, 100, 5000), MAX_TILES);
        assert_eq!(tile_count(0, 100, 5000), 1, "off by default");
        assert_eq!(tile_count(3, 1000, 1000), 3);
    }

    #[test]
    fn strips_cover_the_page_with_overlap() {
        let s = strips(1000, 3);
        assert_eq!(s.first().unwrap().0, 0);
        assert_eq!(s.last().unwrap().1, 1000);
        for w in s.windows(2) {
            assert!(w[1].0 < w[0].1, "neighbours overlap: {s:?}");
        }
        assert_eq!(strips(500, 1), vec![(0, 500)]);
    }

    fn t(lines: &[&str]) -> Transcription {
        Transcription {
            page_language: vec!["my".into()],
            script_encoding_seen: Encoding::Unicode,
            blocks: lines
                .iter()
                .enumerate()
                .map(|(i, l)| Block::text_only(&format!("b{i}"), l))
                .collect(),
            notes: String::new(),
        }
    }

    #[test]
    fn merges_duplicate_lines_at_the_seam() {
        let a = t(&[
            "မင်္ဂလာပါ ဒီနေ့ ဘယ်အချိန် တွေ့မလဲ",
            "ညနေ ၅ နာရီခွဲ အဆင်ပြေလား",
            "ရပါတယ်။ ကော်ဖီဆိုင်",
        ]);
        // Strip 2 repeats the cut line in full, then continues.
        let b = t(&["ရပါတယ်။ ကော်ဖီဆိုင်မှာ စောင့်နေမယ်နော်", "ဟုတ်ကဲ့ ခဏနေ တွေ့မယ်"]);
        let m = merge(vec![((0.0, 0.55), a), ((0.45, 1.0), b)]);
        let texts: Vec<&str> = m.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "မင်္ဂလာပါ ဒီနေ့ ဘယ်အချိန် တွေ့မလဲ",
                "ညနေ ၅ နာရီခွဲ အဆင်ပြေလား",
                "ရပါတယ်။ ကော်ဖီဆိုင်မှာ စောင့်နေမယ်နော်",
                "ဟုတ်ကဲ့ ခဏနေ တွေ့မယ်"
            ]
        );
        assert_eq!(
            m.blocks.iter().map(|b| b.id.as_str()).collect::<Vec<_>>(),
            ["b1", "b2", "b3", "b4"]
        );
    }

    #[test]
    fn repeated_liturgical_lines_are_not_merged() {
        let a = t(&["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။", "ဒုတိယမ္ပိ ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        let b = t(&["ဒုတိယမ္ပိ ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။", "တတိယမ္ပိ ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        let m = merge(vec![((0.0, 0.55), a), ((0.45, 1.0), b)]);
        let texts: Vec<&str> = m.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။",
                "ဒုတိယမ္ပိ ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။",
                "တတိယမ္ပိ ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"
            ]
        );
    }

    #[test]
    fn regions_outside_the_overlap_band_are_never_merged() {
        let mut a = t(&["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        a.blocks[0].region = Some(Region {
            x: 0.1,
            y: 0.05,
            w: 0.8,
            h: 0.1,
        }); // top of strip 1
        let mut b = t(&["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        b.blocks[0].region = Some(Region {
            x: 0.1,
            y: 0.8,
            w: 0.8,
            h: 0.1,
        }); // bottom of strip 2
        assert_eq!(
            merge(vec![((0.0, 0.55), a), ((0.45, 1.0), b)]).blocks.len(),
            2
        );
    }

    fn with_regions(mut t: Transcription, ys: &[f64]) -> Transcription {
        for (b, y) in t.blocks.iter_mut().zip(ys) {
            b.region = Some(Region {
                x: 0.05,
                y: *y,
                w: 0.9,
                h: 0.04,
            });
        }
        t
    }

    #[test]
    fn regions_cut_at_the_band_midpoint_dropping_edge_guesses() {
        // Live failure case: strip 1 guessed a half-visible line at its bottom
        // edge; strip 2 marked its top-edge line "…".
        let a = with_regions(
            t(&["ပညာရေး", "ရွှေရောင်ငါးလေး", "ရေအောက်ကမ္ဘာ တောအုပ်ကြီး"]),
            &[0.70, 0.88, 0.97],
        );
        let b = with_regions(
            t(&["…", "ရွှေရောင်ငါးလေး", "ရှေးအခါက တောအုပ်ကြီးတစ်ခုအနီးတွင်", "ငါးလေး"]),
            &[0.0, 0.08, 0.16, 0.5],
        );
        // Strip spans: [0, 0.55) and [0.45, 1.0): band 0.45–0.55, mid 0.50.
        let m = merge(vec![((0.0, 0.55), a), ((0.45, 1.0), b)]);
        let texts: Vec<&str> = m.blocks.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "ပညာရေး",
                "ရွှေရောင်ငါးလေး",
                "ရှေးအခါက တောအုပ်ကြီးတစ်ခုအနီးတွင်",
                "ငါးလေး"
            ]
        );
    }

    #[test]
    fn keeps_distinct_lines_and_maps_regions() {
        let mut a = t(&["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။"]);
        a.blocks[0].region = Some(Region {
            x: 0.1,
            y: 0.5,
            w: 0.8,
            h: 0.2,
        });
        let b = t(&["ဓမ္မံ သရဏံ ဂစ္ဆာမိ။"]);
        let m = merge(vec![((0.0, 0.5), a), ((0.5, 1.0), b)]);
        assert_eq!(
            m.blocks.len(),
            2,
            "similar but different lines are both kept"
        );
        let r = m.blocks[0].region.as_ref().unwrap();
        assert!((r.y - 0.25).abs() < 1e-9 && (r.h - 0.1).abs() < 1e-9);
    }
}
