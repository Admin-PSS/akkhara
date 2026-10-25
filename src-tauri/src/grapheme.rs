//! Grapheme-cluster helpers. Every text position shown to or selected by the
//! user is a grapheme index (UAX #29 extended clusters), never a byte offset.
//! Unicode 17 segmentation (see the test below); this is the app's contract.

use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

pub fn graphemes(s: &str) -> Vec<&str> {
    s.graphemes(true).collect()
}

pub fn count(s: &str) -> usize {
    s.graphemes(true).count()
}

/// Byte offset of grapheme index `g` (clamped to the end of the string).
pub fn byte_offset(s: &str, g: usize) -> usize {
    s.grapheme_indices(true)
        .nth(g)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

/// UTF-16 code-unit offset of grapheme index `g` (what JS strings use).
pub fn utf16_offset(s: &str, g: usize) -> usize {
    s[..byte_offset(s, g)].encode_utf16().count()
}

/// Grapheme index of byte offset `b` (the cluster containing it).
pub fn grapheme_index(s: &str, b: usize) -> usize {
    s.grapheme_indices(true).take_while(|(i, _)| *i < b).count()
}

fn edit_distance(a: &[&str], b: &[&str]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let sub = prev[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(sub);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// Grapheme CER ignoring whitespace (the Phase 0 headline metric).
pub fn cer(reference: &str, hypothesis: &str) -> f64 {
    let prep = |s: &str| -> String {
        s.nfc()
            .filter(|c| !c.is_whitespace() && !crate::normalize::is_invisible(*c))
            .collect()
    };
    let (r, h) = (prep(reference), prep(hypothesis));
    let (rg, hg) = (graphemes(&r), graphemes(&h));
    if rg.is_empty() {
        return if hg.is_empty() { 0.0 } else { 1.0 };
    }
    edit_distance(&rg, &hg) as f64 / rg.len() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    // Unicode 17 rules (unicode-segmentation 1.13): GB9c joins a consonant
    // stack or kinzi with the next consonant, so ဒ္ဓ is one cluster. ါ ာ း
    // are not SpacingMark and stand alone. Phase 0's TS harness ran on ICU 73
    // (Unicode 15) and split stacks; `examples/rescore.rs` re-scores with these.
    #[test]
    fn myanmar_clusters_follow_unicode_17() {
        let cases: &[(&str, &[&str])] = &[
            ("ဗုဒ္ဓ", &["ဗု", "ဒ္ဓ"]),
            ("ဓမ္မ", &["ဓ", "မ္မ"]),
            ("သဒ္ဓါ", &["သ", "ဒ္ဓ", "ါ"]),
            ("ကျွ", &["ကျွ"]),
            ("မြှ", &["မြှ"]),
            ("သင်္ချာ", &["သ", "င်္ချ", "ာ"]),
            ("ကျောင်း", &["ကျေ", "ာ", "င်", "း"]),
            (
                "၀၁၂၃၄၅၆၇၈၉",
                &["၀", "၁", "၂", "၃", "၄", "၅", "၆", "၇", "၈", "၉"],
            ),
            ("ကျွန်ုပ်", &["ကျွ", "န်ု", "ပ်"]),
            ("ပဏ္ဍိတာနဉ္စ", &["ပ", "ဏ္ဍိ", "တ", "ာ", "န", "ဉ္စ"]),
        ];
        for (s, want) in cases {
            assert_eq!(&graphemes(s), want, "{s}");
        }
    }

    #[test]
    fn offsets_round_trip() {
        let s = "ဗုဒ္ဓ ဓမ္မ";
        for g in 0..=count(s) {
            assert_eq!(grapheme_index(s, byte_offset(s, g)), g);
        }
        assert_eq!(byte_offset(s, 99), s.len());
    }

    #[test]
    fn cer_counts_graphemes_and_ignores_whitespace() {
        assert_eq!(cer("ဗုဒ္ဓံ သရဏံ", "ဗုဒ္ဓံသရဏံ"), 0.0);
        let r = "မြှင့်";
        let c = cer(r, "မြင့်");
        assert!((c - 1.0 / count(r) as f64).abs() < 1e-9);
        assert_eq!(cer("", ""), 0.0);
        assert_eq!(cer("", "က"), 1.0);
    }
}
