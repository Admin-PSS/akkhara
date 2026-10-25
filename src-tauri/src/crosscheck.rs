//! Stage G: cross-check. Two independent readings of the same page (two
//! providers, or one provider on two preparations) are aligned grapheme by
//! grapheme; every disagreement becomes an uncertain span on the first
//! reading, with the second reading as the alternative. The first reading's
//! text is kept as is: with two readings there is no majority to vote with.

use serde::{Deserialize, Serialize};
use similar::{capture_diff_slices, Algorithm, DiffOp};

use crate::grapheme;
use crate::transcript::{Block, Uncertain};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    /// Non-whitespace graphemes of the first reading.
    pub graphemes: usize,
    /// Of those, how many the second reading disagrees with (edit distance).
    pub edits: usize,
    pub disagreements: usize,
}

impl Stats {
    pub fn agreement(&self) -> f64 {
        if self.graphemes == 0 {
            1.0
        } else {
            1.0 - self.edits.min(self.graphemes) as f64 / self.graphemes as f64
        }
    }
}

/// A grapheme of the first reading: which block, and its index in the block.
#[derive(Clone, Copy)]
struct Pos {
    block: usize,
    g: usize,
}

/// Mark disagreements between `a` (blocks) and `b` (the other reading as
/// plain text) as uncertain spans on `a`. Whitespace is ignored on both sides.
pub fn mark(a: &[Block], b: &str) -> (Vec<Block>, Stats) {
    let mut seq: Vec<&str> = Vec::new();
    let mut pos: Vec<Pos> = Vec::new();
    for (bi, block) in a.iter().enumerate() {
        for (gi, g) in grapheme::graphemes(&block.text).into_iter().enumerate() {
            if !g.trim().is_empty() {
                seq.push(g);
                pos.push(Pos { block: bi, g: gi });
            }
        }
    }
    let other: Vec<&str> = grapheme::graphemes(b)
        .into_iter()
        .filter(|g| !g.trim().is_empty())
        .collect();

    // Disagreements as [a_start, a_end) over `seq`, with the other reading.
    let mut spans: Vec<(usize, usize, String, usize)> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &seq, &other) {
        let (a0, alen, b0, blen) = match op {
            DiffOp::Equal { .. } => continue,
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => (old_index, old_len, new_index, 0),
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => (old_index, 0, new_index, new_len),
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => (old_index, old_len, new_index, new_len),
        };
        let alt: String = other[b0..b0 + blen].concat();
        let cost = alen.max(blen);
        // An insertion has no graphemes of its own on the first reading:
        // attach it to the grapheme before (or after, at the very start).
        let (s, e) = if alen > 0 {
            (a0, a0 + alen)
        } else if a0 > 0 {
            (a0 - 1, a0)
        } else {
            (0, 1.min(seq.len()))
        };
        if s >= e {
            continue;
        }
        let alt = if alen == 0 {
            // Show the neighbour too, so the alternative reads naturally.
            if a0 > 0 {
                format!("{}{alt}", seq[s])
            } else {
                format!("{alt}{}", seq[s])
            }
        } else {
            alt
        };
        match spans.last_mut() {
            // Merge touching disagreements into one span.
            Some(last) if last.1 >= s => {
                last.1 = last.1.max(e);
                last.2.push_str(&alt);
                last.3 += cost;
            }
            _ => spans.push((s, e, alt, cost)),
        }
    }

    let mut out = a.to_vec();
    let mut stats = Stats {
        graphemes: seq.len(),
        ..Default::default()
    };
    for (s, e, alt, cost) in spans {
        stats.edits += cost;
        stats.disagreements += 1;
        // A span may cross a block boundary: split it per block.
        let mut i = s;
        while i < e {
            let block = pos[i].block;
            let mut j = i;
            while j < e && pos[j].block == block {
                j += 1;
            }
            out[block].uncertain.push(Uncertain {
                start: pos[i].g,
                end: pos[j - 1].g + 1,
                alternatives: vec![if alt.is_empty() {
                    "∅".into()
                } else {
                    alt.clone()
                }],
                utf16: None,
            });
            i = j;
        }
    }
    for b in &mut out {
        b.uncertain.sort_by_key(|u| u.start);
    }
    (out, stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(texts: &[&str]) -> Vec<Block> {
        texts
            .iter()
            .enumerate()
            .map(|(i, t)| Block::text_only(&format!("b{}", i + 1), t))
            .collect()
    }

    fn spans(b: &Block) -> Vec<(String, String)> {
        let g = grapheme::graphemes(&b.text);
        b.uncertain
            .iter()
            .map(|u| (g[u.start..u.end].concat(), u.alternatives[0].clone()))
            .collect()
    }

    #[test]
    fn identical_readings_agree_fully() {
        let a = blocks(&["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။", "ဓမ္မံ သရဏံ ဂစ္ဆာမိ။"]);
        let (out, s) = mark(&a, "ဗုဒ္ဓံ သရဏံ\nဂစ္ဆာမိ။ ဓမ္မံ သရဏံ ဂစ္ဆာမိ။");
        assert_eq!(s.disagreements, 0);
        assert_eq!(s.agreement(), 1.0);
        assert!(
            out.iter().all(|b| b.uncertain.is_empty()),
            "whitespace differences ignored"
        );
    }

    #[test]
    fn substitutions_become_uncertain_spans_with_the_other_reading() {
        // Real Phase 0 confusions: ဥ/ဉ and a dropped medial ှ.
        let a = blocks(&["ရာသီဥတု သာယာသည်။", "မြှင့်တင်ရေး"]);
        let (out, s) = mark(&a, "ရာသီဉတု သာယာသည်။ မြင့်တင်ရေး");
        assert_eq!(spans(&out[0]), [("ဥ".to_string(), "ဉ".to_string())]);
        assert_eq!(
            spans(&out[1]),
            [("မြှ".to_string(), "မြ".to_string())],
            "a whole cluster is marked"
        );
        assert_eq!(s.disagreements, 2);
        assert!(s.agreement() > 0.8 && s.agreement() < 1.0);
    }

    #[test]
    fn insertions_and_deletions() {
        let a = blocks(&["ကခဂဃ"]);
        // The other reading drops ခ and adds င at the end.
        let (out, s) = mark(&a, "ကဂဃင");
        let sp = spans(&out[0]);
        assert_eq!(sp[0], ("ခ".to_string(), "∅".to_string()));
        assert_eq!(sp[1], ("ဃ".to_string(), "ဃင".to_string()));
        assert_eq!(s.disagreements, 2);
        assert_eq!(s.edits, 2);
    }

    #[test]
    fn spans_split_at_block_boundaries_and_keep_existing_marks() {
        let mut a = blocks(&["ကခ", "ဂဃ"]);
        a[0].uncertain.push(Uncertain {
            start: 0,
            end: 1,
            alternatives: vec!["ဂ".into()],
            utf16: None,
        });
        let (out, _) = mark(&a, "ကစဆဃ");
        assert_eq!(out[0].uncertain.len(), 2, "provider's own mark kept");
        assert_eq!(spans(&out[1])[0].0, "ဂ");
        assert_eq!(spans(&out[0]).last().unwrap().0, "ခ");
    }

    #[test]
    fn empty_other_reading_marks_everything() {
        let a = blocks(&["ကခ"]);
        let (out, s) = mark(&a, "");
        assert_eq!(s.agreement(), 0.0);
        assert_eq!(out[0].uncertain.len(), 1);
    }
}
