//! Stage C: deterministic Myanmar Unicode normalization.
//!
//! Two levels:
//! - `Canonical` changes only how text is stored, never how it looks: NFC,
//!   stray zero-width characters, and the storage order of combining marks.
//!   This is all we apply to text the user typed.
//! - `Full` adds fixes that change characters: duplicated marks, visual
//!   equivalents (သ္သ → ဿ, သြ → ဩ) and context fixes for look-alikes
//!   (၀/ဝ, ၇/ရ, ဥ/ဉ). Applied to provider output only.
//!
//! Every change is recorded with the rule that made it. Latin letters glued
//! inside Myanmar words are reported as warnings, never changed.

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::grapheme;
use crate::transcript::Block;
use crate::zawgyi;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Canonical,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub block_id: String,
    pub rule: String,
    pub before: String,
    pub after: String,
    /// Grapheme index in the normalized block text where the change ends up.
    pub at: usize,
    /// False when the change cannot be seen on screen (storage only).
    pub visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Warning {
    pub block_id: String,
    pub kind: String,
    pub text: String,
    pub start: usize,
    pub end: usize,
    /// UTF-16 [start, end) for the UI.
    #[serde(default)]
    pub utf16: (usize, usize),
}

pub fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
    )
}

fn is_mark(c: char) -> bool {
    ('\u{102B}'..='\u{103E}').contains(&c)
        || ('\u{1056}'..='\u{1059}').contains(&c)
        || ('\u{105E}'..='\u{1060}').contains(&c)
        || ('\u{1062}'..='\u{1064}').contains(&c)
        || ('\u{1067}'..='\u{106D}').contains(&c)
        || ('\u{1071}'..='\u{1074}').contains(&c)
        || ('\u{1082}'..='\u{108D}').contains(&c)
        || c == '\u{108F}'
        || ('\u{109A}'..='\u{109D}').contains(&c)
}

fn is_my_letter(c: char) -> bool {
    ('\u{1000}'..='\u{102A}').contains(&c) || c == '\u{103F}'
}

fn is_digit(c: char) -> bool {
    ('\u{1040}'..='\u{1049}').contains(&c) || c.is_ascii_digit()
}

fn is_myanmar(c: char) -> bool {
    ('\u{1000}'..='\u{109F}').contains(&c)
}

fn medial_rank(c: char) -> Option<u8> {
    match c {
        '\u{103B}' => Some(1), // ျ
        '\u{103C}' => Some(2), // ြ
        '\u{103D}' => Some(3), // ွ
        '\u{103E}' => Some(4), // ှ
        _ => None,
    }
}

/// True when the adjacent pair (a, b) is in the wrong storage order.
fn out_of_order(a: char, b: char) -> bool {
    if let (Some(x), Some(y)) = (medial_rank(a), medial_rank(b)) {
        return x > y;
    }
    let upper = |c| matches!(c, '\u{102D}' | '\u{102E}' | '\u{1032}');
    let lower = |c| matches!(c, '\u{102F}' | '\u{1030}');
    (a == '\u{1031}' && medial_rank(b).is_some()) // ေ typed before a medial
        || (lower(a) && upper(b)) // ု before ိ
        || (a == '\u{1036}' && lower(b)) // ံ before ု
        || (a == '\u{103A}' && b == '\u{1037}') // ် before ့
}

struct Edit {
    start: usize,
    end: usize,
    with: String,
    rule: &'static str,
    visible: bool,
}

/// Apply non-overlapping, sorted edits to `chars`, recording each change.
fn apply(chars: &[char], edits: Vec<Edit>, block_id: &str, log: &mut Vec<Change>) -> Vec<char> {
    let mut out = String::with_capacity(chars.len() * 3);
    let mut pos = 0;
    for e in edits {
        out.extend(&chars[pos..e.start]);
        let at = grapheme::count(&out);
        out.push_str(&e.with);
        log.push(Change {
            block_id: block_id.to_string(),
            rule: e.rule.to_string(),
            before: chars[e.start..e.end].iter().collect(),
            after: e.with,
            at,
            visible: e.visible,
        });
        pos = e.end;
    }
    out.extend(&chars[pos..]);
    out.chars().collect()
}

fn pass_invisible(c: &[char]) -> Vec<Edit> {
    (0..c.len())
        .filter(|&i| is_invisible(c[i]))
        .map(|i| Edit {
            start: i,
            end: i + 1,
            with: String::new(),
            rule: "remove_invisible",
            visible: false,
        })
        .collect()
}

fn pass_reorder(c: &[char]) -> Vec<Edit> {
    // Find each run of marks, bubble-sort it with the pairwise rules, and emit
    // one edit per run that changed.
    let mut edits = Vec::new();
    let mut i = 0;
    while i < c.len() {
        if !is_mark(c[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < c.len() && is_mark(c[i]) {
            i += 1;
        }
        let mut run: Vec<char> = c[start..i].to_vec();
        let mut changed = false;
        for _ in 0..run.len() {
            for k in 0..run.len().saturating_sub(1) {
                if out_of_order(run[k], run[k + 1]) {
                    run.swap(k, k + 1);
                    changed = true;
                }
            }
        }
        if changed {
            edits.push(Edit {
                start,
                end: i,
                with: run.into_iter().collect(),
                rule: "mark_order",
                visible: false,
            });
        }
    }
    edits
}

fn pass_duplicates(c: &[char]) -> Vec<Edit> {
    (1..c.len())
        .filter(|&i| is_mark(c[i]) && c[i] == c[i - 1])
        .map(|i| Edit {
            start: i,
            end: i + 1,
            with: String::new(),
            rule: "duplicate_mark",
            visible: true,
        })
        .collect()
}

fn pass_equivalents(c: &[char]) -> Vec<Edit> {
    let mut edits = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let next = |k: usize| c.get(i + k).copied();
        if c[i] == 'သ' && next(1) == Some('\u{1039}') && next(2) == Some('သ') {
            edits.push(Edit {
                start: i,
                end: i + 3,
                with: "ဿ".into(),
                rule: "great_sa",
                visible: false,
            });
            i += 3;
            continue;
        }
        if c[i] == 'သ' && next(1) == Some('\u{103C}') {
            // သြော် → ဪ, bare သြ → ဩ; leave anything else alone.
            if next(2) == Some('\u{1031}')
                && next(3) == Some('\u{102C}')
                && next(4) == Some('\u{103A}')
            {
                edits.push(Edit {
                    start: i,
                    end: i + 5,
                    with: "ဪ".into(),
                    rule: "vowel_aw",
                    visible: false,
                });
                i += 5;
                continue;
            }
            if !next(2).is_some_and(is_mark) {
                edits.push(Edit {
                    start: i,
                    end: i + 2,
                    with: "ဩ".into(),
                    rule: "vowel_aw",
                    visible: false,
                });
                i += 2;
                continue;
            }
        }
        i += 1;
    }
    edits
}

fn pass_lookalikes(c: &[char]) -> Vec<Edit> {
    let mut edits = Vec::new();
    for i in 0..c.len() {
        let prev = i.checked_sub(1).map(|k| c[k]);
        let next = c.get(i + 1).copied();
        let next_is_mark = next.is_some_and(is_mark);
        let digit_side = prev.is_some_and(is_digit) || next.is_some_and(is_digit);
        let letter_side = prev.is_some_and(is_my_letter) || next.is_some_and(is_my_letter);
        let fix = |to: &str, rule: &'static str| Edit {
            start: i,
            end: i + 1,
            with: to.into(),
            rule,
            visible: true,
        };
        match c[i] {
            // Digits never carry vowel signs or medials; a digit among letters is a letter.
            '၀' if next_is_mark || (letter_side && !digit_side) => {
                edits.push(fix("ဝ", "digit_zero_to_wa"))
            }
            '၇' if next_is_mark || (letter_side && !digit_side) => {
                edits.push(fix("ရ", "digit_seven_to_ra"))
            }
            'ဝ' if !next_is_mark && digit_side && !letter_side => {
                edits.push(fix("၀", "wa_to_digit_zero"))
            }
            'ရ' if !next_is_mark && digit_side && !letter_side => {
                edits.push(fix("၇", "ra_to_digit_seven"))
            }
            // ဉ (nya) always carries ် ္ ့ or a vowel; bare, it is the vowel ဥ.
            'ဉ' if !next_is_mark && next != Some('\u{1039}') => edits.push(fix("ဥ", "nya_to_u")),
            // The vowel ဥ never takes asat or a stack: that shape is ဉ.
            'ဥ' if matches!(next, Some('\u{103A}' | '\u{1039}')) => {
                edits.push(fix("ဉ", "u_to_nya"))
            }
            _ => {}
        }
    }
    edits
}

fn latin_warnings(text: &str, block_id: &str) -> Vec<Warning> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].1.is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && chars[i].1.is_ascii_alphabetic() {
            i += 1;
        }
        let prev = start.checked_sub(1).map(|k| chars[k].1);
        let next = chars.get(i).map(|x| x.1);
        let glued = next.is_some_and(is_mark)
            || (prev.is_some_and(is_myanmar)
                && next.is_some_and(is_myanmar)
                && !next.is_some_and(|c| matches!(c, '၊' | '။')));
        if glued {
            let b0 = chars[start].0;
            let b1 = chars.get(i).map_or(text.len(), |x| x.0);
            out.push(Warning {
                block_id: block_id.to_string(),
                kind: "latin_in_myanmar_word".into(),
                text: text[b0..b1].to_string(),
                start: grapheme::grapheme_index(text, b0),
                end: grapheme::grapheme_index(text, b1),
                utf16: (
                    text[..b0].encode_utf16().count(),
                    text[..b1].encode_utf16().count(),
                ),
            });
        }
    }
    out
}

pub fn normalize_text(text: &str, level: Level, block_id: &str, log: &mut Vec<Change>) -> String {
    let zg = level == Level::Full && zawgyi::is_zawgyi(text);
    normalize_one(text, level, zg, block_id, log)
}

fn normalize_one(
    text: &str,
    level: Level,
    convert_zawgyi: bool,
    block_id: &str,
    log: &mut Vec<Change>,
) -> String {
    // Zawgyi first: the other passes assume Unicode. Only for provider output;
    // typed text is flagged instead (see `normalize_blocks`).
    let converted;
    let text = if convert_zawgyi {
        converted = zawgyi::zawgyi_to_unicode(text);
        log.push(Change {
            block_id: block_id.into(),
            rule: "zawgyi_to_unicode".into(),
            before: text.into(),
            after: converted.clone(),
            at: 0,
            visible: true,
        });
        converted.as_str()
    } else {
        text
    };
    let nfc: String = text.nfc().collect();
    if nfc != text {
        log.push(Change {
            block_id: block_id.into(),
            rule: "unicode_nfc".into(),
            before: String::new(),
            after: String::new(),
            at: 0,
            visible: false,
        });
    }
    let mut c: Vec<char> = nfc.chars().collect();
    c = apply(&c, pass_invisible(&c), block_id, log);
    c = apply(&c, pass_reorder(&c), block_id, log);
    if level == Level::Full {
        c = apply(&c, pass_duplicates(&c), block_id, log);
        c = apply(&c, pass_equivalents(&c), block_id, log);
        c = apply(&c, pass_lookalikes(&c), block_id, log);
    }
    c.into_iter().collect()
}

pub struct Normalized {
    pub blocks: Vec<Block>,
    pub changes: Vec<Change>,
    pub warnings: Vec<Warning>,
}

pub fn normalize_blocks(blocks: &[Block], level: Level) -> Normalized {
    let mut changes = Vec::new();
    let mut warnings = Vec::new();
    let texts: Vec<&str> = blocks.iter().map(|b| b.text.as_str()).collect();
    let zg = zawgyi::zawgyi_blocks(&texts);
    let blocks = blocks
        .iter()
        .zip(zg)
        .map(|(b, is_zg)| {
            let mut nb = b.clone();
            let before = changes.len();
            nb.text = normalize_one(
                &b.text,
                level,
                level == Level::Full && is_zg,
                &b.id,
                &mut changes,
            );
            // Uncertain spans point at graphemes; drop them if the count moved.
            if changes.len() != before && grapheme::count(&nb.text) != grapheme::count(&b.text) {
                nb.uncertain.retain(|u| u.end <= grapheme::count(&nb.text));
            }
            warnings.extend(latin_warnings(&nb.text, &b.id));
            let suspect = match level {
                Level::Full => zawgyi::is_zawgyi(&nb.text),
                Level::Canonical => is_zg,
            };
            if suspect {
                // Full level: conversion did not clear it. Canonical: the user
                // typed or pasted Zawgyi. Either way, ask; never guess.
                let kind = if level == Level::Full {
                    "zawgyi_remaining"
                } else {
                    "zawgyi_suspected"
                };
                warnings.push(Warning {
                    block_id: b.id.clone(),
                    kind: kind.into(),
                    text: String::new(),
                    start: 0,
                    end: grapheme::count(&nb.text),
                    utf16: (0, 0),
                });
            }
            nb
        })
        .collect();
    Normalized {
        blocks,
        changes,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(s: &str) -> (String, Vec<Change>) {
        let mut log = Vec::new();
        let out = normalize_text(s, Level::Full, "b1", &mut log);
        (out, log)
    }

    fn canonical(s: &str) -> String {
        normalize_text(s, Level::Canonical, "b1", &mut Vec::new())
    }

    #[test]
    fn clean_text_is_untouched() {
        for s in [
            "ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။",
            "ဓမ္မ သဒ္ဓါ ကျွန်ုပ် မြှင့်တင် သင်္ချာ မင်္ဂလာ",
            "ပဏ္ဍိတာနဉ္စ သေဝနာ။ ဉာဏ် ညဉ့်",
            "ဖုန်း – ၀၉-၄၂၀ ၁၂၃ ၄၅၆၊ ၇ ရပ်ကွက်၊ ဝါးတန်းမြို့နယ်",
            "ရာသီဥတု ဥပမာ ဦးဝင်းနိုင်",
            "Myanmar Unicode (မြန်မာယူနီကုဒ်) သည် Facebook၊ Viber",
            "ဒေဝမနုဿာနံ ဩဂုတ်",
        ] {
            let (out, log) = full(s);
            assert_eq!(out, s, "changed: {log:?}");
            assert!(log.is_empty());
        }
    }

    #[test]
    fn removes_zero_width_and_reports_it_as_invisible() {
        let (out, log) = full("မြန်\u{200B}မာ");
        assert_eq!(out, "မြန်မာ");
        assert_eq!(log[0].rule, "remove_invisible");
        assert!(!log[0].visible);
    }

    #[test]
    fn reorders_medials_and_marks() {
        // ှ typed before ွ, ် before ့, ေ before ျ, ု before ိ
        assert_eq!(canonical("မ\u{103E}\u{103D}"), "မွှ");
        assert_eq!(canonical("မြင\u{103A}\u{1037}"), "မြင့်");
        assert_eq!(canonical("က\u{1031}\u{103B}ာ"), "ကျော");
        assert_eq!(canonical("က\u{102F}\u{102D}"), "ကို");
        // ကျွန်ုပ် keeps its conventional ် before ု
        assert_eq!(canonical("ကျွန်ုပ်"), "ကျွန်ုပ်");
    }

    #[test]
    fn nfc_composes_u_ii() {
        assert_eq!(canonical("\u{1025}\u{102E}"), "ဦ");
    }

    #[test]
    fn phase0_errors_are_fixed() {
        // Sonnet: doubled visarga, ဉ for ဥ, သ္သ for ဿ; Opus: သြ for ဩ
        assert_eq!(full("စကားး").0, "စကား");
        assert_eq!(full("ရာသီဉတု").0, "ရာသီဥတု");
        assert_eq!(full("တသ္သ ဘဂဝတော").0, "တဿ ဘဂဝတော");
        assert_eq!(full("အံ့သြသွား").0, "အံ့ဩသွား");
        assert_eq!(full("သြော်").0, "ဪ");
    }

    #[test]
    fn digit_letter_lookalikes_by_context() {
        assert_eq!(full("ဝ၉-၄၂ဝ").0, "၀၉-၄၂၀");
        assert_eq!(full("၁ရ၅").0, "၁၇၅");
        assert_eq!(full("၀ါး").0, "ဝါး");
        assert_eq!(full("၇ပ်ကွက်").0, "ရပ်ကွက်");
        assert_eq!(full("ဧရာ၀တီ").0, "ဧရာဝတီ");
        // A lone ၇ between spaces stays a digit; ဝ in a word stays a letter.
        assert_eq!(full("၇ ရပ်ကွက်").0, "၇ ရပ်ကွက်");
        assert_eq!(full("ဥ်").0, "ဉ်");
    }

    #[test]
    fn canonical_level_never_changes_visible_text() {
        let s = "စကားး ရာသီဉတု ဝ၉";
        assert_eq!(canonical(s), s);
    }

    #[test]
    fn change_positions_are_graphemes_in_output() {
        let (out, log) = full("မြန်မာ ဝ၉");
        let ch = log.iter().find(|c| c.rule == "wa_to_digit_zero").unwrap();
        assert_eq!(grapheme::graphemes(&out)[ch.at], "၀");
    }

    #[test]
    fn warns_on_latin_inside_myanmar_word() {
        let blocks = vec![Block::text_only(
            "b1",
            "သမ္မာသမ္buddhော ဗုဒ္ဓေါ Facebook၊ Viber",
        )];
        let n = normalize_blocks(&blocks, Level::Full);
        assert_eq!(n.warnings.len(), 1);
        assert_eq!(n.warnings[0].text, "buddh");
    }

    #[test]
    fn zawgyi_provider_output_is_converted_and_recorded() {
        // "ကျွန်ုပ် မြှင့်တင်" typed in Zawgyi.
        let zg = crate::zawgyi::unicode_to_zawgyi("ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံသားများ ဖြစ်ကြသည်။");
        let blocks = vec![Block::text_only("b1", &zg)];
        let n = normalize_blocks(&blocks, Level::Full);
        assert_eq!(n.blocks[0].text, "ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံသားများ ဖြစ်ကြသည်။");
        assert_eq!(n.changes[0].rule, "zawgyi_to_unicode");
        assert_eq!(n.changes[0].before, zg);
        assert!(
            n.warnings.is_empty(),
            "no Zawgyi may remain: {:?}",
            n.warnings
        );
    }

    #[test]
    fn zawgyi_in_user_edits_is_flagged_not_converted() {
        let zg = crate::zawgyi::unicode_to_zawgyi("ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံသားများ ဖြစ်ကြသည်။");
        let n = normalize_blocks(&[Block::text_only("b1", &zg)], Level::Canonical);
        assert_eq!(n.blocks[0].text, zg);
        assert_eq!(n.warnings[0].kind, "zawgyi_suspected");
    }

    #[test]
    fn phase0_ground_truth_is_a_fixed_point() {
        // Correct text must pass through untouched: no false "fixes".
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike/testset/gt");
        let mut n = 0;
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap();
            for line in text.lines() {
                let (out, log) = full(line);
                assert_eq!(out, line, "{:?}: {log:?}", f.file_name());
                assert!(
                    !crate::zawgyi::is_zawgyi(line),
                    "detector false positive: {line}"
                );
            }
            n += 1;
        }
        assert!(n >= 27);
    }
}
