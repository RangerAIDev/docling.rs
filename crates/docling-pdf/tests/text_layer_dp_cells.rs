//! The text layer's cells where docling-parse 7.24.2 reads a page differently
//! from docling.rs (Ranger fork patches, `RANGER_FORK.md`): synthetic one-page
//! PDFs, Helvetica `/F1` with WinAnsi, uncompressed. Pure Rust, no models.

use docling_pdf::textparse::{debug_glyphs, pdf_textlines};

/// A one-page PDF like `support/one_page_pdf.rs`'s `pdf_bytes` with a second
/// font, `/F2`, the given font dictionary.
fn pdf_with_f2(content: &[u8], f2: &str) -> Vec<u8> {
    let stream = [
        format!("<</Length {}>>stream\n", content.len()).as_bytes(),
        content,
        b"\nendstream",
    ]
    .concat();
    let objs: Vec<Vec<u8>> = vec![
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R\
          /Resources<</Font<</F1 5 0 R/F2 6 0 R>>>>>>"
            .to_vec(),
        stream,
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_vec(),
        f2.as_bytes().to_vec(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj", i + 1).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"endobj\n");
    }
    let xref_at = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in &offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer<</Size {}/Root 1 0 R>>\nstartxref\n{xref_at}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// A non-embedded `/Symbol` with no `/Widths` advances by Symbol's built-in
/// metrics (AFM: `minus` 549), as docling-parse does. It advanced 0, so the
/// next word, placed where the glyph really ends, sat a minus-width away
/// from the glyph's end and read as a new word (`Name- Other`).
#[test]
fn a_non_embedded_symbol_minus_advances_549() {
    let content = b"BT /F1 12 Tf 72 700 Td (Abc) Tj /F2 12 Tf (\\001) Tj \
                    1 0 0 1 99.3 700 Tm /F1 12 Tf (Def) Tj ET";
    let f2 = "<</Type/Font/Subtype/Type1/BaseFont/Symbol/Encoding\
              <</Type/Encoding/Differences[1/minus]>>>>";
    let pdf = pdf_with_f2(content, f2);
    // U+2212 is the glyph's decode; the cell reads the text layer as one word.
    let text: Vec<String> = pdf_textlines(&pdf)
        .into_iter()
        .flat_map(|(_, _, cells)| cells.into_iter().map(|c| c.text))
        .collect();
    assert_eq!(text, ["Abc\u{2212}Def"]);
    let minus = debug_glyphs(&pdf, 0)
        .into_iter()
        .find(|g| g.0 == '\u{2212}')
        .expect("minus");
    assert!(
        (minus.2 - minus.1 - 6.59).abs() < 0.05,
        "advance {}",
        minus.2 - minus.1
    );
}
