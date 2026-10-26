//! Fixed-layout EPUB 3 export: every page keeps its original image and
//! proportions (one EPUB page per project page, never split or paired), with
//! the transcript as transparent text over it so it can be searched,
//! selected and copied. No font is embedded: the text is never seen, and
//! search and copy work on the Unicode itself.

use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

use image::GenericImageView;

use crate::docx::esc;
use crate::error::{msg, Result};
use crate::searchable::{jpeg, PageInput};
use crate::transcript::{Block, BlockKind};

fn page_name(i: usize) -> String {
    format!("page-{:04}", i + 1)
}

/// Burmese digits for the "page N" fallback entries in the contents.
fn my_digits(n: usize) -> String {
    n.to_string()
        .chars()
        .map(|c| char::from_u32(0x1040 + c.to_digit(10).unwrap_or(0)).unwrap_or(c))
        .collect()
}

/// A stable urn:uuid from the title and time, formatted as a UUID.
fn identifier(title: &str, modified: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = hex::encode(Sha256::digest(format!("{title}\n{modified}").as_bytes()));
    format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

const CSS: &str = "html, body { margin: 0; padding: 0; }
body { position: relative; overflow: hidden; }
img.page { position: absolute; left: 0; top: 0; }
div.t { position: absolute; color: transparent; line-height: 1.15;
  overflow-wrap: anywhere; margin: 0; }
::selection { background: rgba(30, 110, 230, 0.35); color: transparent; }
";

fn page_xhtml(title: &str, lang: &str, img: &str, w: u32, h: u32, blocks: &[Block]) -> String {
    let (wf, hf) = (w as f64, h as f64);
    let mut body = String::new();
    // Blocks without a region go one under another from the top.
    let mut cursor = hf * 0.04;
    for b in blocks.iter().filter(|b| !b.text.trim().is_empty()) {
        let lines: Vec<&str> = b.text.lines().filter(|l| !l.trim().is_empty()).collect();
        let (x, y, bw, size) = match &b.region {
            Some(r) => {
                let box_h = (r.h * hf).max(1.0);
                let size = (box_h / lines.len() as f64 * 0.8).clamp(8.0, hf / 10.0);
                let x = (r.x * wf).clamp(0.0, wf - 8.0);
                (
                    x,
                    (r.y * hf).clamp(0.0, hf),
                    (r.w * wf).min(wf - x).max(8.0),
                    size,
                )
            }
            None => {
                let size = (hf / 60.0).max(8.0);
                let top = cursor;
                cursor += size * 1.15 * lines.len() as f64 + size * 0.5;
                (wf * 0.05, top, wf * 0.9, size)
            }
        };
        let text: Vec<String> = lines.iter().map(|l| esc(l)).collect();
        body.push_str(&format!(
            "<div class=\"t\" style=\"left:{x:.0}px;top:{y:.0}px;width:{bw:.0}px;font-size:{size:.1}px\">{}</div>\n",
            text.join("<br/>")
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE html>
<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{lang}\" xml:lang=\"{lang}\">
<head>
<meta charset=\"UTF-8\"/>
<meta name=\"viewport\" content=\"width={w}, height={h}\"/>
<title>{}</title>
<link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/>
</head>
<body style=\"width:{w}px;height:{h}px\">
<img class=\"page\" src=\"{img}\" width=\"{w}\" height=\"{h}\" style=\"width:{w}px;height:{h}px\" alt=\"\"/>
{body}</body>
</html>
",
        esc(title)
    )
}

/// One contents entry per heading; a page without headings gets none, and a
/// book without any headings lists every page.
fn nav_xhtml(title: &str, lang: &str, pages: &[Kept]) -> String {
    let number = |n: usize| {
        if lang == "my" {
            my_digits(n)
        } else {
            n.to_string()
        }
    };
    let page_word = if lang == "my" {
        "စာမျက်နှာ"
    } else {
        "Page"
    };
    let mut toc = String::new();
    for (i, p) in pages.iter().enumerate() {
        for b in p.blocks.iter().filter(|b| b.kind == BlockKind::Heading) {
            let label: String = b.text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !label.is_empty() {
                toc.push_str(&format!(
                    "<li><a href=\"{}.xhtml\">{}</a></li>\n",
                    page_name(i),
                    esc(&label)
                ));
            }
        }
    }
    let page_list: String = (0..pages.len())
        .map(|i| {
            format!(
                "<li><a href=\"{}.xhtml\">{}</a></li>\n",
                page_name(i),
                number(i + 1)
            )
        })
        .collect();
    if toc.is_empty() {
        toc = (0..pages.len())
            .map(|i| {
                format!(
                    "<li><a href=\"{}.xhtml\">{page_word} {}</a></li>\n",
                    page_name(i),
                    number(i + 1)
                )
            })
            .collect();
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE html>
<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\" lang=\"{lang}\" xml:lang=\"{lang}\">
<head>
<meta charset=\"UTF-8\"/>
<title>{t}</title>
</head>
<body>
<nav epub:type=\"toc\" id=\"toc\">
<h1>{t}</h1>
<ol>
{toc}</ol>
</nav>
<nav epub:type=\"page-list\" hidden=\"hidden\">
<ol>
{page_list}</ol>
</nav>
</body>
</html>
",
        t = esc(title)
    )
}

fn opf(title: &str, lang: &str, modified: &str, sizes: &[(u32, u32)]) -> String {
    let mut manifest = String::new();
    let mut spine = String::new();
    for i in 0..sizes.len() {
        let n = page_name(i);
        let cover = if i == 0 {
            " properties=\"cover-image\""
        } else {
            ""
        };
        manifest.push_str(&format!(
            "<item id=\"{n}\" href=\"{n}.xhtml\" media-type=\"application/xhtml+xml\"/>
<item id=\"{n}-img\" href=\"images/{n}.jpg\" media-type=\"image/jpeg\"{cover}/>
"
        ));
        spine.push_str(&format!("<itemref idref=\"{n}\"/>\n"));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\" unique-identifier=\"bookid\" xml:lang=\"{lang}\">
<metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\">
<dc:identifier id=\"bookid\">{id}</dc:identifier>
<dc:title>{t}</dc:title>
<dc:language>{lang}</dc:language>
<meta property=\"dcterms:modified\">{modified}</meta>
<meta property=\"rendition:layout\">pre-paginated</meta>
<meta property=\"rendition:spread\">none</meta>
<meta property=\"rendition:orientation\">auto</meta>
</metadata>
<manifest>
<item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>
<item id=\"css\" href=\"style.css\" media-type=\"text/css\"/>
{manifest}</manifest>
<spine page-progression-direction=\"ltr\">
{spine}</spine>
</package>
",
        id = identifier(title, modified),
        t = esc(title)
    )
}

const CONTAINER: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<container version=\"1.0\" xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\">
<rootfiles>
<rootfile full-path=\"OEBPS/content.opf\" media-type=\"application/oebps-package+xml\"/>
</rootfiles>
</container>
";

/// A page's language tag from what the transcription saw (first listed);
/// anything that is not a plain BCP 47 tag is ignored.
fn lang_tag(seen: &[String]) -> Option<String> {
    let t = seen.first()?.trim().to_ascii_lowercase();
    let ok = (2..=12).contains(&t.len())
        && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && t.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
    ok.then_some(t)
}

/// What is kept of a page once its image is written: everything but pixels.
struct Kept {
    w: u32,
    h: u32,
    lang: Option<String>,
    blocks: Vec<Block>,
}

/// Build the book one page at a time: each image is encoded, written and
/// dropped before the next is loaded, so memory stays flat for long books.
/// `pages` yields each page with its detected languages; `progress(n)` runs
/// after page n is written. `modified` is the EPUB's dcterms:modified, e.g.
/// 2026-10-26T09:00:00Z. The book's language is the most common page
/// language (the first seen on a tie), Burmese when nothing was detected.
pub fn build(
    title: &str,
    modified: &str,
    pages: impl IntoIterator<Item = Result<(PageInput, Vec<String>)>>,
    mut progress: impl FnMut(usize),
) -> Result<Vec<u8>> {
    let z = |e: zip::result::ZipError| msg(e.to_string());
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflated =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    // The mimetype entry must come first and be stored uncompressed.
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("mimetype", stored).map_err(z)?;
    zip.write_all(b"application/epub+zip")?;

    let mut put = |name: &str, bytes: &[u8], opts| -> Result<()> {
        zip.start_file(name, opts).map_err(z)?;
        zip.write_all(bytes)?;
        Ok(())
    };
    put("META-INF/container.xml", CONTAINER.as_bytes(), deflated)?;
    put("OEBPS/style.css", CSS.as_bytes(), deflated)?;

    let mut kept = Vec::new();
    for (i, page) in pages.into_iter().enumerate() {
        let (input, langs) = page?;
        let (w, h) = input.image.dimensions();
        // JPEG is already compressed; deflating it again only costs time.
        let img = format!("OEBPS/images/{}.jpg", page_name(i));
        put(&img, &jpeg(&input.image)?, stored)?;
        kept.push(Kept {
            w,
            h,
            lang: lang_tag(&langs),
            blocks: input.blocks,
        });
        progress(i + 1);
    }
    if kept.is_empty() {
        return Err(msg("This project has no pages."));
    }

    let mut counts: Vec<(&str, usize)> = Vec::new();
    for l in kept.iter().filter_map(|k| k.lang.as_deref()) {
        match counts.iter_mut().find(|(k, _)| *k == l) {
            Some(c) => c.1 += 1,
            None => counts.push((l, 1)),
        }
    }
    let mut book_lang = "my";
    let mut best = 0;
    for (k, n) in counts {
        if n > best {
            (book_lang, best) = (k, n);
        }
    }
    let book_lang = book_lang.to_string();

    for (i, k) in kept.iter().enumerate() {
        let n = page_name(i);
        let lang = k.lang.as_deref().unwrap_or(&book_lang);
        let xhtml = page_xhtml(title, lang, &format!("images/{n}.jpg"), k.w, k.h, &k.blocks);
        put(&format!("OEBPS/{n}.xhtml"), xhtml.as_bytes(), deflated)?;
    }
    let sizes: Vec<(u32, u32)> = kept.iter().map(|k| (k.w, k.h)).collect();
    put(
        "OEBPS/nav.xhtml",
        nav_xhtml(title, &book_lang, &kept).as_bytes(),
        deflated,
    )?;
    put(
        "OEBPS/content.opf",
        opf(title, &book_lang, modified, &sizes).as_bytes(),
        deflated,
    )?;
    Ok(zip.finish().map_err(z)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Region;
    use image::{DynamicImage, Rgb, RgbImage};
    use std::io::Read;

    fn page(w: u32, h: u32, blocks: Vec<Block>) -> PageInput {
        PageInput {
            image: DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb([255, 255, 255]))),
            blocks,
        }
    }

    /// Pages paired with languages; missing languages count as none seen.
    fn make(pages: Vec<PageInput>, langs: &[Vec<String>]) -> Result<Vec<u8>> {
        let items = pages
            .into_iter()
            .enumerate()
            .map(|(i, p)| Ok((p, langs.get(i).cloned().unwrap_or_default())));
        build("x", "2026-10-26T09:00:00Z", items, |_| {})
    }

    fn entry(bytes: &[u8], name: &str) -> String {
        let mut a = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut s = String::new();
        a.by_name(name).unwrap().read_to_string(&mut s).unwrap();
        s
    }

    fn book() -> Vec<u8> {
        let mut heading = Block::text_only("h1", "ဗုဒ္ဓ ဓမ္မ သံဃ");
        heading.kind = BlockKind::Heading;
        heading.region = Some(Region {
            x: 0.1,
            y: 0.05,
            w: 0.8,
            h: 0.05,
        });
        let body = Block::text_only("b1", "သဒ္ဓါ ကျွန်ုပ် မြှင့် အင်္ဂလိပ် ၁၂၃\nx < y & z");
        // A portrait page and a wide two-page scan stay as they are.
        let langs = [vec!["my".to_string(), "en".to_string()], vec![]];
        let pages = [page(600, 800, vec![heading, body]), page(1600, 800, vec![])];
        let items = pages.into_iter().zip(langs).map(Ok);
        build("စမ်းသပ် <စာအုပ်>", "2026-10-26T09:00:00Z", items, |_| {}).unwrap()
    }

    #[test]
    fn mimetype_comes_first_and_is_stored() {
        let bytes = book();
        let mut a = zip::ZipArchive::new(Cursor::new(&bytes[..])).unwrap();
        let first = a.by_index(0).unwrap();
        assert_eq!(first.name().unwrap(), "mimetype");
        assert_eq!(first.compression(), zip::CompressionMethod::Stored);
        assert_eq!(&bytes[30..38], b"mimetype");
    }

    #[test]
    fn pages_keep_their_own_size_and_are_never_paired() {
        let bytes = book();
        let opf = entry(&bytes, "OEBPS/content.opf");
        assert!(opf.contains("<meta property=\"rendition:layout\">pre-paginated</meta>"));
        assert!(opf.contains("<meta property=\"rendition:spread\">none</meta>"));
        assert!(opf.contains("<dc:language>my</dc:language>"));
        assert!(opf.contains("&lt;စာအုပ်&gt;"));
        assert!(entry(&bytes, "OEBPS/page-0001.xhtml").contains("width=600, height=800"));
        assert!(entry(&bytes, "OEBPS/page-0002.xhtml").contains("width=1600, height=800"));
    }

    #[test]
    fn burmese_text_is_kept_exactly_and_escaped() {
        let p1 = entry(&book(), "OEBPS/page-0001.xhtml");
        assert!(p1.contains("lang=\"my\""));
        assert!(p1.contains(">ဗုဒ္ဓ ဓမ္မ သံဃ</div>"));
        assert!(p1.contains("သဒ္ဓါ ကျွန်ုပ် မြှင့် အင်္ဂလိပ် ၁၂၃<br/>x &lt; y &amp; z"));
    }

    #[test]
    fn contents_list_headings_or_else_every_page() {
        let nav = entry(&book(), "OEBPS/nav.xhtml");
        assert!(nav.contains("<a href=\"page-0001.xhtml\">ဗုဒ္ဓ ဓမ္မ သံဃ</a>"));
        let plain = make(vec![page(10, 10, vec![])], &[]).unwrap();
        assert!(entry(&plain, "OEBPS/nav.xhtml").contains("စာမျက်နှာ ၁"));
    }

    #[test]
    fn empty_project_is_an_error() {
        assert!(make(vec![], &[]).is_err());
    }

    #[test]
    fn progress_counts_every_page_and_a_failed_page_stops_the_export() {
        let mut seen = Vec::new();
        let items = (0..3).map(|_| Ok((page(10, 10, vec![]), vec![])));
        build("x", "2026-10-26T09:00:00Z", items, |n| seen.push(n)).unwrap();
        assert_eq!(seen, vec![1, 2, 3]);
        let items = [Ok((page(10, 10, vec![]), vec![])), Err(msg("unreadable"))];
        assert!(build("x", "2026-10-26T09:00:00Z", items, |_| {}).is_err());
    }

    #[test]
    fn english_book_is_tagged_english_page_by_page() {
        let en = || vec!["en".to_string()];
        let bytes = make(
            vec![
                page(10, 10, vec![]),
                page(10, 10, vec![]),
                page(10, 10, vec![]),
            ],
            &[en(), vec!["my".into()], en()],
        )
        .unwrap();
        assert!(entry(&bytes, "OEBPS/content.opf").contains("<dc:language>en</dc:language>"));
        assert!(entry(&bytes, "OEBPS/page-0001.xhtml").contains("lang=\"en\""));
        assert!(entry(&bytes, "OEBPS/page-0002.xhtml").contains("lang=\"my\""));
        assert!(entry(&bytes, "OEBPS/nav.xhtml").contains(">Page 3</a>"));
        // Junk from a provider never reaches the markup.
        assert_eq!(lang_tag(&["en\" onload=\"x".into()]), None);
    }
}
