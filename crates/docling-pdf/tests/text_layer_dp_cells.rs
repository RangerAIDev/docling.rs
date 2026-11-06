//! The text layer's cells where docling-parse 7.24.2 reads a page differently
//! from docling.rs (Ranger fork patches, `RANGER_FORK.md`): synthetic one-page
//! PDFs, Helvetica `/F1` with WinAnsi, uncompressed. Pure Rust, no models.

#[path = "support/one_page_pdf.rs"]
mod one_page_pdf;

use docling_pdf::textparse::{debug_glyphs, pdf_textlines};

/// A one-page PDF like [`one_page_pdf::pdf_bytes`] with a second font, `/F2`,
/// the given font dictionary.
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

fn lines(content: &[u8]) -> Vec<String> {
    pdf_textlines(&one_page_pdf::pdf_bytes(content))
        .into_iter()
        .flat_map(|(_, _, cells)| cells.into_iter().map(|c| c.text))
        .collect()
}

/// WinAnsi leaves codes 0x7F and 0x81 unused; PDF 32000 Annex D maps unused
/// codes to the bullet, and docling-parse reads both as `U+2022` with the
/// bullet's advance (Helvetica: 350). The glyph was dropped and the
/// following letters were placed a default 500 away.
#[test]
fn unused_winansi_codes_7f_and_81_are_bullets() {
    let pdf = one_page_pdf::pdf_bytes(b"BT /F1 12 Tf 72 700 Td (A\x7fB\x81C) Tj ET");
    assert_eq!(
        lines(b"BT /F1 12 Tf 72 700 Td (A\x7fB\x81C) Tj ET"),
        ["A\u{2022}B\u{2022}C"]
    );
    // `B` follows `A` (8.0) and the bullet (4.2) at 12 pt.
    let b = debug_glyphs(&pdf, 0)
        .into_iter()
        .find(|g| g.0 == 'B')
        .expect("B");
    assert!((b.1 - 84.2).abs() < 0.1, "B starts at {}", b.1);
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
