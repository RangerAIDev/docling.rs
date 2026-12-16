//! ENG-5148: `docling_core::para_map`, the paraId side channel. The .docx
//! files are built here from made-up content.

use std::io::Write;

use docling::{DocumentConverter, InputFormat, SourceDocument};
use docling_core::{DoclingDocument, ParaId};

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" mc:Ignorable="w14""#;

const NUMBERING: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
</w:numbering>"#;

fn docx(body: &str) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    let opts =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let parts: [(&str, String); 4] = [
        ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#.to_string()),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_string()),
        ("word/_rels/document.xml.rels", r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/></Relationships>"#.to_string()),
        ("word/document.xml", format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W}><w:body>{body}</w:body></w:document>"#)),
    ];
    for (name, data) in parts {
        zip.start_file(name, opts).unwrap();
        zip.write_all(data.as_bytes()).unwrap();
    }
    zip.start_file("word/numbering.xml", opts).unwrap();
    zip.write_all(NUMBERING.as_bytes()).unwrap();
    zip.finish().unwrap();
    out.into_inner()
}

fn convert(body: &str) -> DoclingDocument {
    let source = SourceDocument::from_bytes("t.docx", InputFormat::Docx, docx(body));
    DocumentConverter::new().convert(source).unwrap().document
}

/// The map's key for an id as the .docx writes it.
fn id(text: &str) -> ParaId {
    ParaId::parse(text).unwrap()
}

fn li(pid: &str, text: &str) -> String {
    format!(
        r#"<w:p w14:paraId="{pid}"><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#
    )
}

fn cell(span: usize, pid: &str, text: &str) -> String {
    let grid = if span > 1 {
        format!(r#"<w:gridSpan w:val="{span}"/>"#)
    } else {
        String::new()
    };
    format!(
        r#"<w:tc><w:tcPr>{grid}</w:tcPr><w:p w14:paraId="{pid}"><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#
    )
}

#[test]
fn list_items_are_mapped() {
    let doc = convert(&format!(
        "{}{}{}",
        li("10000001", "Alpha"),
        li("10000002", "Beta"),
        li("10000003", "Gamma")
    ));
    let map = docling_core::para_map(&doc);
    let texts = doc.export_to_json_value()["texts"].clone();
    for (pid, want) in [
        ("10000001", "Alpha"),
        ("10000002", "Beta"),
        ("10000003", "Gamma"),
    ] {
        let refs = &map[&id(pid)];
        assert_eq!(refs.len(), 1, "{pid}: {map:?}");
        let r = refs[0]["ref"].as_str().unwrap();
        assert!(r.starts_with("#/texts/"), "{r}");
        let idx: usize = r.trim_start_matches("#/texts/").parse().unwrap();
        assert_eq!(texts[idx]["text"], want);
    }
    let all: Vec<_> = map.values().map(|v| v[0]["ref"].clone()).collect();
    assert_eq!(all.len(), 3);
    assert!(all[0] != all[1] && all[1] != all[2]);
}

#[test]
fn inner_paragraph_not_claimed_twice() {
    let body = r#"<w:p w14:paraId="20000001"><w:r><w:t>Outer</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:docPr id="1" name="box"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p w14:paraId="20000002"><w:r><w:t>Inner box text</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r></w:p>"#;
    let doc = convert(body);
    let map = docling_core::para_map(&doc);
    let json = doc.export_to_json_value();
    let inner_idx = json["texts"]
        .as_array()
        .unwrap()
        .iter()
        .position(|t| t["text"].as_str().is_some_and(|s| s.contains("Inner box")))
        .expect("text box content should be an item");
    let inner_ref = format!("#/texts/{inner_idx}");
    let under_inner: Vec<_> = map[&id("20000002")]
        .iter()
        .map(|v| v["ref"].as_str().unwrap().to_string())
        .collect();
    assert!(under_inner.contains(&inner_ref), "{map:?}");
    let under_outer: Vec<_> = map
        .get(&id("20000001"))
        .map(|v| {
            v.iter()
                .map(|x| x["ref"].as_str().unwrap().to_string())
                .collect()
        })
        .unwrap_or_default();
    assert!(
        !under_outer.contains(&inner_ref),
        "inner item claimed by outer: {map:?}"
    );
    // The anchor paragraph still claims its own text.
    let outer_idx = json["texts"]
        .as_array()
        .unwrap()
        .iter()
        .position(|t| t["text"] == "Outer")
        .expect("the anchor's text should be an item");
    assert!(
        under_outer.contains(&format!("#/texts/{outer_idx}")),
        "{map:?}"
    );
}

#[test]
fn cell_maps_to_row_and_grid_col() {
    let body = format!(
        "<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr>{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        cell(2, "30000001", "Top"),
        cell(1, "30000002", "L"),
        cell(1, "30000003", "R"),
    );
    let doc = convert(&body);
    let map = docling_core::para_map(&doc);
    assert_eq!(
        map[&id("30000003")],
        vec![serde_json::json!({"ref": "#/tables/0", "row": 1, "col": 1})],
        "{map:?}"
    );
    assert_eq!(
        map[&id("30000002")],
        vec![serde_json::json!({"ref": "#/tables/0", "row": 1, "col": 0})]
    );
    assert_eq!(
        map[&id("30000001")],
        vec![serde_json::json!({"ref": "#/tables/0", "row": 0, "col": 0})]
    );
}

/// The paraIds feed only the side channel: the same body without them
/// exports byte-for-byte the same JSON.
#[test]
fn json_is_the_same_with_or_without_para_ids() {
    let table = format!(
        "<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>",
        cell(1, "40000003", "Left"),
        cell(1, "40000004", "Right"),
    );
    let with = format!(
        "{}{}{}{}{}",
        li("40000001", "One"),
        li("40000002", "Two"),
        table,
        code("40000005", "let a = 1;"),
        code("40000006", "let b = 2;"),
    );
    let without = (1..=6).fold(with.clone(), |body, n| {
        body.replace(&format!(r#" w14:paraId="4000000{n}""#), "")
    });
    assert!(!without.contains("paraId"));
    let doc = convert(&with);
    let before = doc.export_to_json();
    let _ = docling_core::para_map(&doc);
    assert_eq!(before, doc.export_to_json());
    assert_eq!(before, convert(&without).export_to_json());
}

fn code(pid: &str, text: &str) -> String {
    format!(
        r#"<w:p w14:paraId="{pid}"><w:pPr><w:pStyle w:val="Code"/></w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
    )
}

/// Adjacent Code paragraphs become one code item; each of them maps to it.
#[test]
fn every_paragraph_merged_into_a_code_block_maps_to_it() {
    let doc = convert(&format!(
        "{}{}{}",
        code("50000001", "let a = 1;"),
        code("50000002", "let b = 2;"),
        code("50000003", "let c = a + b;"),
    ));
    let map = docling_core::para_map(&doc);
    let texts = doc.export_to_json_value()["texts"].clone();
    let code_items: Vec<_> = texts
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["label"] == "code")
        .collect();
    assert_eq!(code_items.len(), 1, "{texts:?}");
    let first = map[&id("50000001")].clone();
    assert_eq!(first.len(), 1, "{map:?}");
    assert_eq!(map[&id("50000002")], first, "{map:?}");
    assert_eq!(map[&id("50000003")], first, "{map:?}");
}

/// Plain paragraphs and list items interleaved: every paraId points at the
/// item holding its own text, in the export's numbering.
#[test]
fn interleaved_paragraphs_and_list_items_point_at_their_own_text() {
    let para = |pid: &str, text: &str| {
        format!(r#"<w:p w14:paraId="{pid}"><w:r><w:t>{text}</w:t></w:r></w:p>"#)
    };
    let doc = convert(&format!(
        "{}{}{}{}{}",
        para("60000001", "Intro"),
        li("60000002", "First"),
        li("60000003", "Second"),
        para("60000004", "Middle"),
        li("60000005", "Third"),
    ));
    let map = docling_core::para_map(&doc);
    let texts = doc.export_to_json_value()["texts"].clone();
    for (pid, want) in [
        ("60000001", "Intro"),
        ("60000002", "First"),
        ("60000003", "Second"),
        ("60000004", "Middle"),
        ("60000005", "Third"),
    ] {
        let refs = &map[&id(pid)];
        assert_eq!(refs.len(), 1, "{pid}: {map:?}");
        let r = refs[0]["ref"].as_str().unwrap();
        let idx: usize = r.trim_start_matches("#/texts/").parse().unwrap();
        assert_eq!(texts[idx]["text"], want, "{pid} -> {r}");
    }
}

/// A paragraph holding only a drawing (a shape) maps to the picture it
/// became, which no text item stands for.
#[test]
fn a_paragraph_holding_only_a_drawing_maps_to_its_picture() {
    let body = r#"<w:p w14:paraId="70000001"><w:r><w:drawing><wp:inline><wp:docPr id="1" name="shape"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let doc = convert(body);
    let map = docling_core::para_map(&doc);
    let pictures = doc.export_to_json_value()["pictures"].clone();
    assert_eq!(pictures.as_array().map(Vec::len), Some(1), "{pictures:?}");
    assert_eq!(
        map[&id("70000001")],
        vec![serde_json::json!({"ref": "#/pictures/0"})],
        "{map:?}"
    );
}

/// A blank Code paragraph after a code block adds nothing to it, so it maps
/// to nothing; the code paragraphs around it keep their block.
#[test]
fn a_blank_code_paragraph_maps_to_nothing() {
    let doc = convert(&format!(
        "{}{}{}",
        code("18000001", "let a = 1;"),
        r#"<w:p w14:paraId="18000002"><w:pPr><w:pStyle w:val="Code"/></w:pPr></w:p>"#,
        code("18000003", "let b = 2;"),
    ));
    let map = docling_core::para_map(&doc);
    assert!(!map.contains_key(&id("18000002")), "{map:?}");
    assert_eq!(map[&id("18000003")], map[&id("18000001")], "{map:?}");
}

/// A paragraph in a table nested in a cell maps to the inner table's cell
/// only, never to the outer table's.
#[test]
fn a_nested_table_paragraph_maps_to_the_inner_table_only() {
    // 1x1 tables are flattened into their content, so both are 1x2.
    let inner = format!(
        "<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr>{}{}</w:tr></w:tbl>",
        cell(1, "19000002", "Inner"),
        cell(1, "19000004", "Inner right"),
    );
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p w14:paraId="19000001"><w:r><w:t>Outer</w:t></w:r></w:p>{inner}<w:p/></w:tc>{}</w:tr></w:tbl>"#,
        cell(1, "19000003", "Outer right"),
    );
    let doc = convert(&body);
    let map = docling_core::para_map(&doc);
    let outer_tables: Vec<_> = map[&id("19000001")]
        .iter()
        .filter(|v| v.get("row").is_some())
        .map(|v| v["ref"].clone())
        .collect();
    let inner_tables: Vec<_> = map[&id("19000002")]
        .iter()
        .filter(|v| v.get("row").is_some())
        .map(|v| v["ref"].clone())
        .collect();
    assert_eq!(outer_tables.len(), 1, "{map:?}");
    assert_eq!(inner_tables.len(), 1, "{map:?}");
    assert_ne!(outer_tables[0], inner_tables[0], "{map:?}");
    // The outer cell is rich (it holds a table), so its paragraph is also
    // the text item docling keeps for it.
    let texts = doc.export_to_json_value()["texts"].clone();
    let outer_texts: Vec<_> = map[&id("19000001")]
        .iter()
        .filter(|v| v.get("row").is_none())
        .map(|v| v["ref"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(outer_texts.len(), 1, "{map:?}");
    let idx: usize = outer_texts[0]
        .trim_start_matches("#/texts/")
        .parse()
        .unwrap();
    assert_eq!(texts[idx]["text"], "Outer", "{map:?}");
}

/// A shape inside a text-box paragraph is that paragraph's, not the anchor
/// paragraph's that holds the box.
#[test]
fn a_shape_in_a_text_box_paragraph_maps_to_that_paragraph() {
    let shape = r#"<w:r><w:drawing><wp:inline><wp:docPr id="2" name="inner shape"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#;
    let body = format!(
        r#"<w:p w14:paraId="1A000001"><w:r><w:t>Outer</w:t></w:r><w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:docPr id="1" name="box"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p w14:paraId="1A000002"><w:r><w:t>Inner</w:t></w:r>{shape}</w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r></w:p>"#
    );
    let doc = convert(&body);
    let map = docling_core::para_map(&doc);
    let refs = |pid: &str| -> Vec<String> {
        map.get(&id(pid))
            .map(|v| {
                v.iter()
                    .map(|x| x["ref"].as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    };
    let pictures: Vec<_> = refs("1A000002")
        .into_iter()
        .filter(|r| r.starts_with("#/pictures/"))
        .collect();
    assert_eq!(pictures.len(), 1, "{map:?}");
    assert!(!refs("1A000001").contains(&pictures[0]), "{map:?}");
}

/// A cell after a horizontal span and a `w:gridBefore` maps to its grid
/// column, not its position in the row.
#[test]
fn a_cell_maps_to_its_grid_column() {
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/><w:gridCol/></w:tblGrid><w:tr>{}{}{}</w:tr><w:tr>{}{}</w:tr><w:tr><w:trPr><w:gridBefore w:val="2"/></w:trPr>{}</w:tr></w:tbl>"#,
        cell(1, "1B000001", "A"),
        cell(1, "1B000002", "B"),
        cell(1, "1B000003", "C"),
        cell(2, "1B000004", "Span"),
        cell(1, "1B000005", "After span"),
        cell(1, "1B000006", "After gap"),
    );
    let doc = convert(&body);
    let map = docling_core::para_map(&doc);
    let col = |pid: &str| {
        map[&id(pid)]
            .iter()
            .find_map(|v| v.get("col").and_then(serde_json::Value::as_u64))
            .unwrap_or_else(|| panic!("{pid}: {map:?}"))
    };
    assert_eq!(col("1B000005"), 2, "{map:?}");
    assert_eq!(col("1B000006"), 2, "{map:?}");
}

/// A text box in a table cell: its paragraph is its own item, never one of
/// the cell's paragraphs.
#[test]
fn a_text_box_paragraph_in_a_cell_is_not_the_cells() {
    let boxed = r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:docPr id="3" name="box"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData><wps:wsp><wps:txbx><w:txbxContent><w:p w14:paraId="1C000002"><w:r><w:t>Boxed</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#;
    let body = format!(
        r#"<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:tcPr/><w:p w14:paraId="1C000001"><w:r><w:t>Anchor</w:t></w:r>{boxed}</w:p></w:tc>{}</w:tr></w:tbl>"#,
        cell(1, "1C000003", "Right"),
    );
    let doc = convert(&body);
    let map = docling_core::para_map(&doc);
    let texts = doc.export_to_json_value()["texts"].clone();
    // The text a ref points at; "" for a ref that is no text item.
    let text_of = |r: &serde_json::Value| {
        r["ref"]
            .as_str()
            .and_then(|r| r.strip_prefix("#/texts/"))
            .and_then(|i| i.parse::<usize>().ok())
            .and_then(|i| texts[i]["text"].as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let boxed = &map[&id("1C000002")];
    assert!(boxed.iter().all(|x| x.get("row").is_none()), "{map:?}");
    assert!(boxed.iter().any(|x| text_of(x) == "Boxed"), "{map:?}");
    assert!(
        map.get(&id("1C000001")).is_none_or(|v| v
            .iter()
            .filter(|x| x.get("row").is_none())
            .all(|x| text_of(x) != "Boxed")),
        "{map:?}"
    );
}

/// A vertically merged cell's continuation adds no cell: its empty paragraph
/// maps to nothing, and the restart cell keeps its own.
#[test]
fn a_merged_cells_continuation_maps_to_nothing() {
    let restart = r#"<w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p w14:paraId="1D000001"><w:r><w:t>Merged</w:t></w:r></w:p></w:tc>"#;
    let cont = r#"<w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p w14:paraId="1D000002"/></w:tc>"#;
    let body = format!(
        "<w:tbl><w:tblGrid><w:gridCol/><w:gridCol/></w:tblGrid><w:tr>{restart}{}</w:tr><w:tr>{cont}{}</w:tr></w:tbl>",
        cell(1, "1D000003", "Top right"),
        cell(1, "1D000004", "Bottom right"),
    );
    let doc = convert(&body);
    let map = docling_core::para_map(&doc);
    assert!(!map.contains_key(&id("1D000002")), "{map:?}");
    assert!(
        map[&id("1D000001")]
            .iter()
            .any(|v| v["row"] == 0 && v["col"] == 0),
        "{map:?}"
    );
}

/// A paragraph whose text is all hidden is its own (invisible) item, and
/// maps to it.
#[test]
fn a_hidden_paragraph_maps_to_its_own_item() {
    let doc = convert(concat!(
        r#"<w:p w14:paraId="1E000001"><w:r><w:t>Shown</w:t></w:r></w:p>"#,
        r#"<w:p w14:paraId="1E000002"><w:r><w:rPr><w:vanish/></w:rPr><w:t>Hidden</w:t></w:r></w:p>"#,
    ));
    let map = docling_core::para_map(&doc);
    let texts = doc.export_to_json_value()["texts"].clone();
    let r = map[&id("1E000002")][0]["ref"].as_str().unwrap();
    let idx: usize = r.trim_start_matches("#/texts/").parse().unwrap();
    assert_eq!(texts[idx]["text"], "Hidden", "{map:?}");
    assert_ne!(map[&id("1E000001")], map[&id("1E000002")], "{map:?}");
}

/// A paragraph with mixed formatting becomes one text item per run under an
/// `inline` group: it maps to every run, not to the group. The id, read back
/// from the map, is the text the .docx has, leading zero included.
#[test]
fn a_mixed_format_paragraph_maps_to_each_of_its_runs() {
    let doc = convert(
        r#"<w:p w14:paraId="0A2B3C4D"><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r></w:p>"#,
    );
    let map = docling_core::para_map(&doc);
    let ids: Vec<_> = map.keys().map(ToString::to_string).collect();
    assert_eq!(ids, ["0A2B3C4D"]);
    let json = doc.export_to_json_value();
    assert_eq!(json["groups"][0]["label"], "inline", "{json}");
    let texts: Vec<_> = map[&id("0A2B3C4D")]
        .iter()
        .map(|v| {
            let r = v["ref"].as_str().unwrap();
            let idx: usize = r.strip_prefix("#/texts/").unwrap().parse().unwrap();
            json["texts"][idx]["text"].as_str().unwrap().trim()
        })
        .collect();
    assert_eq!(texts, ["Plain", "bold"], "{map:?}");
}
