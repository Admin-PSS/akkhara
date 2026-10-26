//! Zawgyi detection and conversion: a Rust port of Google's myanmar-tools
//! (Apache-2.0, see resources/zawgyi/NOTICE.txt). Unicode is the source of
//! truth; Zawgyi only exists at import (detect + convert) and export.

use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

// ---------------------------------------------------------------- detector

const MODEL: &[u8] = include_bytes!("../resources/zawgyi/model.dat");
const UZ_TAG: i64 = 0x555A_4D4F_4445_4C20; // "UZMODEL "
const BM_TAG: i64 = 0x424D_4152_4B4F_5620; // "BMARKOV "

// Code-point ranges that get their own Markov state (everything else is 0).
const STD: (u32, u32) = (0x1000, 0x103F);
const AFT: (u32, u32) = (0x104A, 0x109F);
const EXA: (u32, u32) = (0xAA60, 0xAA7F);
const EXB: (u32, u32) = (0xA9E0, 0xA9FF);
const SPC: (u32, u32) = (0x2000, 0x200B);

struct Model {
    size: usize,
    matrix: Vec<f32>,
    /// Version 2 models may include the space range as states.
    with_spaces: bool,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.0.split_at(N);
        self.0 = rest;
        head.try_into().expect("model truncated")
    }
    fn i64(&mut self) -> i64 {
        i64::from_be_bytes(self.take())
    }
    fn i32(&mut self) -> i32 {
        i32::from_be_bytes(self.take())
    }
    fn i16(&mut self) -> i16 {
        i16::from_be_bytes(self.take())
    }
    fn f32(&mut self) -> f32 {
        f32::from_be_bytes(self.take())
    }
}

static DETECTOR: LazyLock<Model> = LazyLock::new(|| {
    let mut r = Reader(MODEL);
    assert_eq!(r.i64(), UZ_TAG, "bad Zawgyi model");
    let ssv = match r.i32() {
        1 => 0,
        2 => r.i32(),
        v => panic!("unsupported Zawgyi model version {v}"),
    };
    assert_eq!(r.i64(), BM_TAG, "bad Markov model");
    assert_eq!(r.i32(), 0, "bad Markov version");
    let size = r.i16() as usize;
    let mut matrix = vec![0f32; size * size];
    for row in 0..size {
        let entries = r.i16();
        let default = if entries != 0 { r.f32() } else { 0.0 };
        matrix[row * size..(row + 1) * size].fill(default);
        for _ in 0..entries {
            let col = r.i16() as usize;
            matrix[row * size + col] = r.f32();
        }
    }
    Model {
        size,
        matrix,
        with_spaces: ssv == 0,
    }
});

fn state(m: &Model, c: char) -> usize {
    let cp = c as u32;
    let mut offset = 1;
    for (i, (lo, hi)) in [STD, AFT, EXA, EXB, SPC].iter().enumerate() {
        if i == 4 && !m.with_spaces {
            break;
        }
        if (*lo..=*hi).contains(&cp) {
            return (cp - lo) as usize + offset;
        }
        offset += (hi - lo + 1) as usize;
    }
    0
}

/// Probability that `text` is Zawgyi (0–1). Negative infinity when the text
/// has no Myanmar characters at all, as in myanmar-tools.
pub fn zawgyi_probability(text: &str) -> f64 {
    let m = &*DETECTOR;
    let mut prev = 0;
    let mut total = 0f64;
    let mut seen = false;
    for cur in text.chars().map(|c| state(m, c)).chain(std::iter::once(0)) {
        if prev != 0 || cur != 0 {
            total += m.matrix[prev * m.size + cur] as f64;
            seen = true;
        }
        prev = cur;
    }
    if seen {
        1.0 / (1.0 + total.exp())
    } else {
        f64::NEG_INFINITY
    }
}

/// Threshold recommended by myanmar-tools for "this is Zawgyi".
pub const THRESHOLD: f64 = 0.95;

/// Below this many Myanmar characters the detector is not trusted alone:
/// short words are often spelled the same in both encodings.
pub const MIN_CHARS: usize = 10;

fn myanmar_chars(text: &str) -> usize {
    text.chars()
        .filter(|c| ('\u{1000}'..='\u{109F}').contains(c))
        .count()
}

/// Confident decision for one piece of text: high probability, enough
/// evidence, and conversion would actually change something (if it would
/// not, the encoding does not matter) without breaking it.
pub fn is_zawgyi(text: &str) -> bool {
    myanmar_chars(text) >= MIN_CHARS
        && zawgyi_probability(text) > THRESHOLD
        && converts_cleanly(text)
}

/// Can U+1031 (ေ) follow this character in well-formed Unicode? It sits
/// after its consonant (stacked or with medials), never after an asat, a
/// vowel sign, a space or the start of the text.
fn e_may_follow(c: char) -> bool {
    matches!(c as u32,
        0x1000..=0x102A | 0x103B..=0x103F | 0x104E | 0x1050..=0x1055 | 0x105A..=0x105D
        | 0x1061 | 0x1065..=0x1066 | 0x106E..=0x1070 | 0x1075..=0x1081 | 0x108E)
}

fn misplaced_e(text: &str) -> usize {
    let mut prev = None;
    let mut n = 0;
    for c in text.chars() {
        if c == '\u{1031}' && !prev.is_some_and(e_may_follow) {
            n += 1;
        }
        prev = Some(c);
    }
    n
}

/// Conversion changes something and does not leave the text less
/// well-formed. Real Zawgyi read as Unicode has ေ before its consonant, so
/// converting fixes it; valid Unicode such as မေတ္တာ, which the detector can
/// take for Zawgyi (္ is Zawgyi's asat), would come out broken (မတ်ေတာ).
fn converts_cleanly(text: &str) -> bool {
    let out = zawgyi_to_unicode(text);
    out != text && misplaced_e(&out) <= misplaced_e(text)
}

/// Per-block decisions using page context: a block converts if it is
/// confidently Zawgyi on its own, or if the whole page is Zawgyi and the
/// block leans that way (short headings, labels).
pub fn zawgyi_blocks(texts: &[&str]) -> Vec<bool> {
    let page_is_zawgyi = is_zawgyi(&texts.join("\n"));
    texts
        .iter()
        .map(|t| {
            is_zawgyi(t) || (page_is_zawgyi && zawgyi_probability(t) > 0.5 && converts_cleanly(t))
        })
        .collect()
}

// --------------------------------------------------------------- converter

#[derive(Deserialize)]
struct RawRule {
    p: String,
    s: String,
    #[serde(default)]
    match_on_start: bool,
    #[serde(default)]
    revisit: bool,
}

struct Rule {
    re: Regex,
    sub: String,
    match_on_start: bool,
    revisit: bool,
}

fn load(json: &str) -> Vec<Vec<Rule>> {
    let raw: Vec<Vec<RawRule>> = serde_json::from_str(json).expect("rules json");
    // `$1` in Java/JS replacements; Rust needs `${1}` so `$1a` is not a name.
    let group = Regex::new(r"\$(\d)").expect("static");
    raw.into_iter()
        .map(|phase| {
            phase
                .into_iter()
                .map(|r| Rule {
                    re: Regex::new(&format!("^{}", r.p)).expect("rule regex"),
                    sub: group.replace_all(&r.s, "$${$1}").into_owned(),
                    match_on_start: r.match_on_start,
                    revisit: r.revisit,
                })
                .collect()
        })
        .collect()
}

static Z2U: LazyLock<Vec<Vec<Rule>>> =
    LazyLock::new(|| load(include_str!("../resources/zawgyi/z2u.json")));
static U2Z: LazyLock<Vec<Vec<Rule>>> =
    LazyLock::new(|| load(include_str!("../resources/zawgyi/u2z.json")));
static ZNORM: LazyLock<Vec<Vec<Rule>>> =
    LazyLock::new(|| load(include_str!("../resources/zawgyi/znorm.json")));

/// One transliteration phase, exactly as myanmar-tools runs it: at each
/// position every rule is tried in order against the remaining text (no
/// early exit), then the cursor moves past the replacement or by one char.
fn run_phase(rules: &[Rule], input: &str) -> String {
    let mut out = String::with_capacity(input.len() + input.len() / 4);
    let mut mid = input.to_string();
    let mut at_start = true;
    while !mid.is_empty() {
        let mut found = false;
        for rule in rules {
            if rule.match_on_start && !at_start {
                continue;
            }
            let Some(m) = rule.re.find(&mid) else {
                continue;
            };
            if m.is_empty() {
                continue; // guard: an empty match would never advance
            }
            found = true;
            let right = mid.len() - m.len();
            mid = rule.re.replacen(&mid, 1, rule.sub.as_str()).into_owned();
            if !rule.revisit {
                let split = mid.len() - right;
                out.push_str(&mid[..split]);
                mid.drain(..split);
            }
            if mid.is_empty() {
                break;
            }
        }
        if !found {
            let c = mid.chars().next().expect("non-empty");
            out.push(c);
            mid.drain(..c.len_utf8());
        }
        at_start = false;
    }
    out
}

fn run_all(phases: &[Vec<Rule>], input: &str) -> String {
    phases
        .iter()
        .fold(input.to_string(), |s, p| run_phase(p, &s))
}

pub fn zawgyi_to_unicode(text: &str) -> String {
    run_all(&Z2U, text)
}

pub fn unicode_to_zawgyi(text: &str) -> String {
    run_all(&U2Z, text)
}

pub fn normalize_zawgyi(text: &str) -> String {
    run_all(&ZNORM, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(name: &str) -> String {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/zawgyi")
            .join(name);
        std::fs::read_to_string(p).unwrap().replace("\r\n", "\n")
    }

    #[test]
    fn detector_matches_myanmar_tools_compatibility_vectors() {
        let mut n = 0;
        for line in data("compatibility.tsv").lines().filter(|l| !l.is_empty()) {
            let (want, text) = line.split_once('\t').unwrap();
            let got = zawgyi_probability(text);
            if want == "-Infinity" {
                assert_eq!(got, f64::NEG_INFINITY, "{text}");
            } else {
                let want: f64 = want.parse().unwrap();
                assert!((got - want).abs() < 1e-5, "{text}: got {got}, want {want}");
            }
            n += 1;
        }
        assert!(n >= 40);
    }

    #[test]
    fn detects_zawgyi_and_unicode_pages() {
        // Skip the '#' header lines of the corpus files.
        let body = |s: String| {
            s.lines()
                .filter(|l| !l.starts_with('#'))
                .collect::<Vec<_>>()
                .join("\n")
        };
        let zg = body(data("mmgov_zawgyi_src.txt"));
        let uni = body(data("mmgov_unicode_out.txt"));
        assert!(is_zawgyi(&zg));
        assert!(!is_zawgyi(&uni));
        for s in ["ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။", "မြန်မာဘာသာစကား", "ကျွန်ုပ် မြှင့်တင် သင်္ချာ"]
        {
            assert!(zawgyi_probability(s) < 0.05, "{s}");
        }
        assert_eq!(zawgyi_probability("No Smoking"), f64::NEG_INFINITY);
        // A short Unicode word the detector leans Zawgyi on is not flagged.
        assert!(zawgyi_probability("ဘာသာစကား") > THRESHOLD);
        assert!(!is_zawgyi("ဘာသာစကား"));
    }

    #[test]
    fn unicode_that_conversion_would_break_is_not_zawgyi() {
        // Found on a handwriting page: ္ reads as Zawgyi's asat.
        assert!(zawgyi_probability("မေတ္တာပို၍") > THRESHOLD);
        assert!(!is_zawgyi("မေတ္တာပို၍"));
        assert_eq!(zawgyi_blocks(&["မေတ္တာပို၍"]), vec![false]);
        // Real Zawgyi still converts.
        let zg = unicode_to_zawgyi("မေတ္တာ ကရုဏာ မုဒိတာ ဥပေက္ခာ တရားလေးပါး");
        assert!(is_zawgyi(&zg));
    }

    #[test]
    fn page_context_converts_short_zawgyi_blocks() {
        let heading = unicode_to_zawgyi("မြို့နယ်");
        let body = unicode_to_zawgyi("ကျွန်ုပ်တို့သည် မြန်မာနိုင်ငံသားများ ဖြစ်ကြသည်။ ရန်ကုန်မြို့တွင် နေထိုင်ကြသည်။");
        assert!(!is_zawgyi(&heading), "too short to decide alone");
        assert_eq!(zawgyi_blocks(&[&heading, &body]), vec![true, true]);
        assert_eq!(zawgyi_blocks(&["ဘာသာစကား", "မြန်မာ"]), vec![false, false]);
    }

    #[test]
    fn converts_government_corpus_zawgyi_to_unicode_exactly() {
        let src = data("mmgov_zawgyi_src.txt");
        let want = data("mmgov_unicode_out.txt");
        let (s, w): (Vec<&str>, Vec<&str>) = (src.lines().collect(), want.lines().collect());
        assert_eq!(s.len(), w.len());
        for (a, b) in s.iter().zip(&w) {
            if a.starts_with('#') {
                continue;
            }
            assert_eq!(zawgyi_to_unicode(a), *b, "line: {a}");
        }
    }

    #[test]
    fn converts_udhr_unicode_to_zawgyi() {
        // As upstream does: compare after Zawgyi normalization, because
        // Zawgyi has several glyph variants for one sound (e.g. ျ / ၿ).
        let src = data("udhr_mya_unicode_src.txt");
        let want = data("udhr_mya_zawgyi_out.txt");
        let mut n = 0;
        for (a, b) in src.lines().zip(want.lines()) {
            assert_eq!(
                normalize_zawgyi(&unicode_to_zawgyi(a)),
                normalize_zawgyi(b),
                "line: {a}"
            );
            n += 1;
        }
        assert!(n > 50);
    }

    #[test]
    fn round_trip_on_our_test_strings() {
        for s in ["ဗုဒ္ဓ ဓမ္မ သဒ္ဓါ", "ကျွန်ုပ် မြှင့်တင်", "သင်္ချာ မင်္ဂလာ", "၀၁၂၃၄၅၆၇၈၉"]
        {
            assert_eq!(zawgyi_to_unicode(&unicode_to_zawgyi(s)), s);
        }
        // Text without Myanmar passes through untouched.
        assert_eq!(zawgyi_to_unicode("Wi-Fi > Settings"), "Wi-Fi > Settings");
        assert_eq!(normalize_zawgyi(""), "");
    }
}
