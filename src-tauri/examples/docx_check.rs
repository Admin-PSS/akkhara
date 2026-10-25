//! Dev check: write a sample .docx from test pages, or render a PDF page.
//! cargo run --example docx_check -- docx <out.docx> | render <in.pdf> <out-prefix>
use akkhara_lib::transcript::{Block, BlockKind};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../spike/testset/gt");
    match a[1].as_str() {
        "docx" => {
            let pages: Vec<Vec<Block>> = ["08-pali-mangala", "13-mixed-vocab", "19-form-personal"]
                .iter()
                .map(|id| {
                    let t = std::fs::read_to_string(root.join(format!("{id}.txt"))).unwrap();
                    t.lines()
                        .enumerate()
                        .map(|(i, l)| {
                            let mut b = Block::text_only(&format!("b{i}"), l);
                            if i == 0 {
                                b.kind = BlockKind::Heading;
                            }
                            b
                        })
                        .collect()
                })
                .collect();
            std::fs::write(
                &a[2],
                akkhara_lib::docx::build("ဓမ္မ test", &pages, "Noto Sans Myanmar", true).unwrap(),
            )
            .unwrap();
        }
        "render" => {
            let p = akkhara_lib::pdf::load(&akkhara_lib::pdf::search_dirs(None)).unwrap();
            akkhara_lib::pdf::render_pages(&p, std::path::Path::new(&a[2]), 150, |i, _, img| {
                img.save(format!("{}-{}.png", a[3], i + 1)).unwrap();
                Ok(())
            })
            .unwrap();
        }
        _ => panic!("usage"),
    }
}
