//! The vision output contract (SPEC §5.3) and its strict parser.
//! Provider output is untrusted: unknown fields are rejected, offsets and
//! regions are checked, and anything that fails becomes a "needs review" run.

use serde::{Deserialize, Serialize};

use crate::grapheme;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Uncertain {
    pub start: usize,
    pub end: usize,
    #[serde(default)]
    pub alternatives: Vec<String>,
    /// UTF-16 [start, end) for the UI, filled on load by `fill_utf16`.
    /// Never read from provider output (an unknown field there is rejected).
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub utf16: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Heading,
    Paragraph,
    ListItem,
    TableCell,
    Caption,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub id: String,
    pub kind: BlockKind,
    pub text: String,
    #[serde(default)]
    pub region: Option<Region>,
    #[serde(default)]
    pub uncertain: Vec<Uncertain>,
    #[serde(default)]
    pub illegible: bool,
}

impl Block {
    pub fn text_only(id: &str, text: &str) -> Self {
        Block {
            id: id.into(),
            kind: BlockKind::Paragraph,
            text: text.into(),
            region: None,
            uncertain: vec![],
            illegible: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    Unicode,
    Zawgyi,
    Mixed,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcription {
    pub page_language: Vec<String>,
    pub script_encoding_seen: Encoding,
    pub blocks: Vec<Block>,
    #[serde(default)]
    pub notes: String,
}

const MAX_BLOCKS: usize = 2000;
const MAX_BLOCK_CHARS: usize = 100_000;

/// Parse and sanitize provider JSON. Returns the cleaned transcription plus
/// notes about anything that was dropped.
pub fn parse(json: &str) -> Result<(Transcription, Vec<String>), String> {
    let mut t: Transcription = serde_json::from_str(json.trim()).map_err(|e| e.to_string())?;
    let mut notes = Vec::new();
    if t.blocks.len() > MAX_BLOCKS {
        return Err(format!("too many blocks ({})", t.blocks.len()));
    }
    let mut seen = std::collections::HashSet::new();
    for (i, b) in t.blocks.iter_mut().enumerate() {
        if b.text.chars().count() > MAX_BLOCK_CHARS {
            return Err(format!("block {} is too long", b.id));
        }
        // Block ids must be unique and simple; renumber otherwise.
        let ok_id = !b.id.is_empty()
            && b.id.len() <= 32
            && b.id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !ok_id || !seen.insert(b.id.clone()) {
            b.id = format!("b{}", i + 1);
            while !seen.insert(b.id.clone()) {
                b.id.push('_');
            }
        }
        if let Some(r) = &b.region {
            let valid = [r.x, r.y, r.w, r.h]
                .iter()
                .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
                && r.w > 0.0
                && r.h > 0.0;
            if !valid {
                notes.push(format!("{}: dropped invalid region", b.id));
                b.region = None;
            }
        }
        let n = grapheme::count(&b.text);
        let before = b.uncertain.len();
        b.uncertain.retain(|u| u.start < u.end && u.end <= n);
        if b.uncertain.len() != before {
            notes.push(format!(
                "{}: dropped {} out-of-range uncertain span(s)",
                b.id,
                before - b.uncertain.len()
            ));
        }
    }
    Ok((t, notes))
}

/// Fill UI offsets so the frontend never segments text itself (its ICU may
/// implement an older Unicode than ours).
pub fn fill_utf16(blocks: &mut [Block]) {
    for b in blocks {
        for u in &mut b.uncertain {
            u.utf16 = Some((
                grapheme::utf16_offset(&b.text, u.start),
                grapheme::utf16_offset(&b.text, u.end),
            ));
        }
    }
}

pub fn blocks_to_text(blocks: &[Block]) -> String {
    blocks
        .iter()
        .map(|b| b.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"{"page_language":["my"],"script_encoding_seen":"unicode","blocks":[
        {"id":"b1","kind":"heading","text":"မင်္ဂလသုတ်","region":{"x":0.1,"y":0.05,"w":0.3,"h":0.04},"uncertain":[],"illegible":false},
        {"id":"b2","kind":"paragraph","text":"ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။","region":null,"uncertain":[{"start":0,"end":2,"alternatives":["ဗုဒ္"]}],"illegible":false}
    ],"notes":""}"#;

    #[test]
    fn accepts_the_contract() {
        let (t, notes) = parse(GOOD).unwrap();
        assert_eq!(t.blocks.len(), 2);
        assert_eq!(t.blocks[1].uncertain.len(), 1);
        assert!(notes.is_empty());
        assert!(t.blocks[1].uncertain[0].utf16.is_none());
        assert_eq!(blocks_to_text(&t.blocks), "မင်္ဂလသုတ်\nဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။");
    }

    #[test]
    fn utf16_offsets_cover_whole_clusters() {
        let (mut t, _) = parse(GOOD).unwrap();
        fill_utf16(&mut t.blocks);
        let b = &t.blocks[1];
        let (s, e) = b.uncertain[0].utf16.unwrap();
        let units: Vec<u16> = b.text.encode_utf16().collect();
        assert_eq!(String::from_utf16(&units[s..e]).unwrap(), "ဗုဒ္ဓံ");
        let json = serde_json::to_string(&t).unwrap();
        assert!(
            parse(&json).is_err(),
            "utf16 must not be accepted from outside"
        );
    }

    #[test]
    fn rejects_unknown_fields_and_wrong_shapes() {
        let extra = GOOD.replacen(r#""notes":"""#, r#""notes":"","run_command":"rm -rf /""#, 1);
        assert!(parse(&extra).is_err());
        assert!(parse(r#"{"text":"HACKED"}"#).is_err());
        assert!(parse("HACKED").is_err());
        let bad_kind = GOOD.replacen("heading", "script", 1);
        assert!(parse(&bad_kind).is_err());
    }

    #[test]
    fn drops_bad_offsets_and_regions_and_fixes_ids() {
        let j = r#"{"page_language":["my"],"script_encoding_seen":"unicode","blocks":[
            {"id":"x","kind":"paragraph","text":"ဓမ္မ","region":{"x":1.5,"y":0,"w":0.2,"h":0.1},"uncertain":[{"start":1,"end":9,"alternatives":[]}],"illegible":false},
            {"id":"x","kind":"paragraph","text":"ကျွ","region":null,"uncertain":[],"illegible":false}
        ],"notes":""}"#;
        let (t, notes) = parse(j).unwrap();
        assert!(t.blocks[0].region.is_none());
        assert!(t.blocks[0].uncertain.is_empty());
        assert_ne!(t.blocks[0].id, t.blocks[1].id);
        assert_eq!(notes.len(), 2);
    }
}
