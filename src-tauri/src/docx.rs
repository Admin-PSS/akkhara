//! Minimal .docx writer (Office Open XML). Burmese runs name the Myanmar font
//! in every font slot so Word cannot fall back to a font without Myanmar
//! glyphs; Latin runs keep the default font.

use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

use crate::error::{msg, Result};
use crate::transcript::{Block, BlockKind};

/// The reader needs the font installed. Myanmar Text ships with Windows 8+,
/// so it is the default; Noto Sans Myanmar, Padauk and Pyidaungsu are free to
/// install.
pub const FONTS: [&str; 4] = ["Myanmar Text", "Noto Sans Myanmar", "Padauk", "Pyidaungsu"];

pub(crate) fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            // Characters XML 1.0 cannot carry (form feed, other C0 controls).
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => o.push(c),
        }
    }
    o
}

fn is_myanmar(c: char) -> bool {
    matches!(c as u32, 0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F)
}

/// Split into (is_myanmar, text) runs; whitespace stays with the run it is in.
fn script_runs(text: &str) -> Vec<(bool, String)> {
    let mut runs: Vec<(bool, String)> = Vec::new();
    for c in text.chars() {
        let my = if c.is_whitespace() || c.is_ascii_punctuation() {
            runs.last().is_some_and(|r| r.0)
        } else {
            is_myanmar(c)
        };
        match runs.last_mut() {
            Some(r) if r.0 == my => r.1.push(c),
            _ => runs.push((my, c.to_string())),
        }
    }
    runs
}

fn run_xml(my: bool, text: &str, font: &str) -> String {
    let rpr = if my {
        format!(
            r#"<w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:cs="{f}" w:eastAsia="{f}"/><w:sz w:val="26"/><w:szCs w:val="26"/></w:rPr>"#,
            f = esc(font)
        )
    } else {
        String::new()
    };
    // Line breaks inside a block become <w:br/>.
    let body: Vec<String> = text
        .split('\n')
        .map(|l| format!(r#"<w:t xml:space="preserve">{}</w:t>"#, esc(l)))
        .collect();
    format!("<w:r>{rpr}{}</w:r>", body.join("<w:br/>"))
}

fn paragraph(b: &Block, font: &str) -> String {
    let style = match b.kind {
        BlockKind::Heading => Some("Heading1"),
        BlockKind::ListItem => Some("ListParagraph"),
        BlockKind::Caption => Some("Caption"),
        _ => None,
    };
    let ppr = style
        .map(|s| format!(r#"<w:pPr><w:pStyle w:val="{s}"/></w:pPr>"#))
        .unwrap_or_default();
    let runs: String = script_runs(&b.text)
        .iter()
        .map(|(my, t)| run_xml(*my, t, font))
        .collect();
    format!("<w:p>{ppr}{runs}</w:p>")
}

const PAGE_BREAK: &str = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;

fn document_xml(pages: &[Vec<Block>], font: &str, page_breaks: bool) -> String {
    let mut body = String::new();
    for (i, blocks) in pages.iter().enumerate() {
        if i > 0 && page_breaks {
            body.push_str(PAGE_BREAK);
        }
        for b in blocks {
            body.push_str(&paragraph(b, font));
        }
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

fn styles_xml(font: &str) -> String {
    let f = esc(font);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="{f}" w:eastAsia="{f}"/><w:sz w:val="24"/><w:szCs w:val="26"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault>
<w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="360" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:ind w:left="720"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:rPr><w:i/><w:iCs/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>
</w:styles>"#
    )
}

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#;

const ROOT_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#;

const DOC_RELS: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#;

fn core_xml(title: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>{}</dc:title><dc:creator>Akkhara</dc:creator><dc:language>my-MM</dc:language></cp:coreProperties>"#,
        esc(title)
    )
}

/// Build the .docx bytes for these pages (each a list of blocks).
pub fn build(title: &str, pages: &[Vec<Block>], font: &str, page_breaks: bool) -> Result<Vec<u8>> {
    if !FONTS.contains(&font) {
        return Err(msg(format!("unknown font {font}")));
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let parts: [(&str, String); 6] = [
        ("[Content_Types].xml", CONTENT_TYPES.into()),
        ("_rels/.rels", ROOT_RELS.into()),
        ("word/_rels/document.xml.rels", DOC_RELS.into()),
        ("word/document.xml", document_xml(pages, font, page_breaks)),
        ("word/styles.xml", styles_xml(font)),
        ("docProps/core.xml", core_xml(title)),
    ];
    for (name, body) in parts {
        zip.start_file(name, opts).map_err(|e| msg(e.to_string()))?;
        zip.write_all(body.as_bytes())?;
    }
    Ok(zip.finish().map_err(|e| msg(e.to_string()))?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn splits_runs_by_script() {
        let r = script_runs("Wi-Fi ချိတ်ဆက်ရန် Settings > Network သို့");
        let kinds: Vec<bool> = r.iter().map(|x| x.0).collect();
        assert_eq!(kinds, [false, true, false, true]);
        assert_eq!(
            r.iter().map(|x| x.1.as_str()).collect::<String>(),
            "Wi-Fi ချိတ်ဆက်ရန် Settings > Network သို့"
        );
    }

    #[test]
    fn builds_a_valid_package() {
        let mut h = Block::text_only("b1", "မင်္ဂလသုတ်");
        h.kind = BlockKind::Heading;
        let pages = vec![
            vec![
                h,
                Block::text_only("b2", "ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။ <&> \"x\"\nနောက်တစ်ကြောင်း"),
            ],
            vec![Block::text_only("b1", "apple – ပန်းသီး\u{000C}")],
        ];
        let bytes = build("ဓမ္မ", &pages, "Padauk", true).unwrap();
        let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut doc = String::new();
        z.by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc)
            .unwrap();
        assert!(doc.contains(r#"<w:pStyle w:val="Heading1"/>"#));
        assert!(
            doc.contains("ဗုဒ္ဓံ သရဏံ ဂစ္ဆာမိ။ &lt;&amp;&gt; &quot;"),
            "escaped, in the Myanmar run"
        );
        assert!(
            doc.contains(">x&quot;</w:t>"),
            "Latin letter starts its own run"
        );
        assert!(doc.contains("<w:br/>"));
        assert!(doc.contains(r#"<w:br w:type="page"/>"#));
        assert!(doc.contains(r#"w:cs="Padauk""#));
        assert!(!doc.contains('\u{000C}'), "form feed is not valid XML");
        for name in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/styles.xml",
            "docProps/core.xml",
        ] {
            z.by_name(name).unwrap();
        }
        assert!(build("x", &pages, "Comic Sans", false).is_err());
    }
}
