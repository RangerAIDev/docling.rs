//! Scanned-page assembly facade for the browser build (#157 stage 2).
//!
//! The native `Worker::process` chain, re-exposed without the `ml` feature so
//! `docling-wasm` can run it around JS-delegated inference: refine the raw
//! layout detections exactly like the native pipeline, then assemble the page
//! with the geometric table fallback (the lite profile — TableFormer is
//! stage 3) and no enrichments. One shared implementation, one behavior.

use docling_core::{DoclingDocument, Node};

/// One assembled page: its nodes and `(anchor, href)` hyperlink pairs.
pub type AssembledPage = (Vec<Node>, Vec<(String, String)>);

use crate::layout::{label_threshold, Region};
use crate::pdfium_backend::{PdfPage, TextCell};

/// docling's `LayoutPostprocessor` steps, in its order (regular regions skip
/// the score-greedy overlap pass; see RANGER_FORK.md 10-11): per-label score
/// thresholds → picture and wrapper overlap resolution → orphan text regions
/// for detector-missed cells → fit to cells → contained-regular drops (a
/// regular is a table's child only by its fitted box, as in
/// `_process_special_clusters`). `cells` is every cell of the page (text
/// layer, OCR, marks): call this after OCR, as docling runs its postprocessor
/// after the OCR model.
pub fn refine_regions(
    regions: Vec<Region>,
    cells: &[TextCell],
    page_w: f32,
    page_h: f32,
) -> Vec<Region> {
    let mut regions = regions;
    regions.retain(|r| r.score >= label_threshold(r.label));
    crate::assemble::drop_full_page_pictures(&mut regions, page_w, page_h);
    // docling has no score-greedy pass over the regular clusters: a cell goes
    // to the one cluster it overlaps most and `fit_regions_to_cells` drops the
    // clusters left without cells. Only pictures and wrappers are resolved here.
    let (regulars, specials): (Vec<Region>, Vec<Region>) =
        regions.into_iter().partition(crate::assemble::claims_cells);
    let mut regions = regulars;
    regions.extend(crate::assemble::resolve(specials));
    crate::assemble::add_orphan_regions(&mut regions, cells);
    // Fit the regular regions to their cells (#419) — a no-op while there are
    // none, so call this once every cell (text layer, OCR, marks) exists.
    crate::assemble::fit_regions_to_cells(&mut regions, cells);
    crate::assemble::drop_contained_regulars(&mut regions);
    regions
}

/// Drop text regions that would read the same cells twice.
///
/// The layout model can emit overlapping detections — typically one region
/// covering a whole block *and* smaller ones covering its parts, when the
/// raster is noisier than the model likes (the browser's pdf.js render, where
/// this was observed as a paragraph printed twice; pdfium's render of the same
/// page did not trigger it). Assembly assigns each region the cells >50%
/// inside it without consuming them, so every such overlap duplicates text.
///
/// The rule is deliberately narrow: a *text-like* region is dropped only when
/// every cell it claims is also claimed by one *single* other region — i.e. it
/// is a strict re-reader of part of a larger region. The larger region
/// survives, which is also what the native raster produces on the observed
/// page (one merged paragraph). Ties (two regions claiming identical sets)
/// keep the higher-scoring one.
pub fn drop_duplicate_text_claims(regions: Vec<Region>, cells: &[TextCell]) -> Vec<Region> {
    let claimed: Vec<Vec<usize>> = regions
        .iter()
        .map(|r| {
            cells
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    let ca = ((c.r - c.l) * (c.b - c.t)).max(1.0);
                    let iw = (c.r.min(r.r) - c.l.max(r.l)).max(0.0);
                    let ih = (c.b.min(r.b) - c.t.max(r.t)).max(0.0);
                    iw * ih / ca > 0.5
                })
                .map(|(i, _)| i)
                .collect()
        })
        .collect();
    let text_like = |label: &str| matches!(label, "text" | "list_item" | "section_header");
    let mut drop = vec![false; regions.len()];
    for a in 0..regions.len() {
        if !text_like(regions[a].label) || claimed[a].is_empty() {
            continue;
        }
        for b in 0..regions.len() {
            if a == b || drop[b] || !text_like(regions[b].label) {
                continue;
            }
            let subset = claimed[a].iter().all(|i| claimed[b].contains(i));
            if !subset {
                continue;
            }
            // Identical sets: keep the higher score (stable on ties by index).
            let identical = claimed[a].len() == claimed[b].len();
            if identical && (regions[a].score, b) > (regions[b].score, a) {
                continue;
            }
            drop[a] = true;
            break;
        }
    }
    regions
        .into_iter()
        .zip(drop)
        .filter(|(_, d)| !d)
        .map(|(r, _)| r)
        .collect()
}

/// Assemble one refined page — geometric tables (no TableFormer), no
/// enrichments — into its nodes and hyperlink pairs.
pub fn assemble_page(page: &PdfPage, regions: Vec<Region>) -> AssembledPage {
    assemble_page_with_tables(page, regions, vec![None; 0].into_iter().collect())
}

/// Like [`assemble_page`] but with pre-computed table rows per region:
/// `table_rows[i] = Some(rows)` for a table region whose structure the browser
/// TableFormer path (#157 stage 3) resolved, `None` for the geometric fallback.
/// An empty `table_rows` means "all geometric" (what [`assemble_page`] passes).
/// Same assembly as the native pipeline.
pub fn assemble_page_with_tables(
    page: &PdfPage,
    regions: Vec<Region>,
    mut table_rows: Vec<Option<crate::tf_core::TableGrid>>,
) -> AssembledPage {
    table_rows.resize(regions.len(), None);
    let enrich = vec![None; regions.len()];
    crate::assemble::assemble_page(page, regions, &table_rows, &enrich, None)
}

/// Stitch per-page results into a document: cross-page paragraph
/// continuations merge exactly like the native pipeline's final pass.
pub fn finish_document(name: &str, pages: Vec<AssembledPage>) -> DoclingDocument {
    let mut doc = DoclingDocument::new(name);
    for (i, (mut nodes, links)) in pages.into_iter().enumerate() {
        crate::assemble::stamp_page_no(&mut nodes, i + 1);
        doc.nodes.extend(nodes);
        doc.links.extend(links);
    }
    crate::assemble::merge_continuations(
        &mut doc.nodes,
        crate::assemble::Continuations::AcrossPages,
    );
    doc
}

#[cfg(test)]
mod duplicate_claims {
    use crate::layout::Region;
    use crate::pdfium_backend::TextCell;

    fn cell(l: f32, t: f32, r: f32, b: f32) -> TextCell {
        TextCell {
            text: "x".into(),
            l,
            t,
            r,
            b,
        }
    }
    fn region(label: &'static str, score: f32, l: f32, t: f32, r: f32, b: f32) -> Region {
        Region {
            label,
            score,
            l,
            t,
            r,
            b,
        }
    }

    /// The observed browser failure: the model detects a block *and* its two
    /// halves, so both halves re-read cells the block already claims and a
    /// paragraph prints twice. The parts must go, the block must stay — that
    /// matches what the native raster produced (one merged paragraph).
    #[test]
    fn part_regions_of_a_block_are_dropped() {
        let cells = vec![cell(10.0, 10.0, 90.0, 20.0), cell(10.0, 30.0, 90.0, 40.0)];
        let regions = vec![
            region("text", 0.9, 5.0, 5.0, 95.0, 45.0),  // the block
            region("text", 0.8, 5.0, 5.0, 95.0, 25.0),  // its top half
            region("text", 0.8, 5.0, 25.0, 95.0, 45.0), // its bottom half
        ];
        let kept = super::drop_duplicate_text_claims(regions, &cells);
        assert_eq!(kept.len(), 1, "kept: {kept:?}");
        assert_eq!((kept[0].t, kept[0].b), (5.0, 45.0), "the block survives");
    }

    /// Disjoint regions — the normal page shape — are untouched, and so are
    /// non-text labels even when they overlap text (a table region legitimately
    /// contains the same cells its caption/text neighbours touch).
    #[test]
    fn disjoint_and_non_text_regions_are_kept() {
        let cells = vec![cell(10.0, 10.0, 90.0, 20.0), cell(10.0, 50.0, 90.0, 60.0)];
        let regions = vec![
            region("text", 0.9, 5.0, 5.0, 95.0, 25.0),
            region("text", 0.9, 5.0, 45.0, 95.0, 65.0),
            region("table", 0.9, 5.0, 5.0, 95.0, 65.0), // overlaps both, not text
        ];
        assert_eq!(super::drop_duplicate_text_claims(regions, &cells).len(), 3);
    }

    /// Two identical claims keep exactly one — the higher score.
    #[test]
    fn identical_claims_keep_the_higher_score() {
        let cells = vec![cell(10.0, 10.0, 90.0, 20.0)];
        let regions = vec![
            region("text", 0.7, 5.0, 5.0, 95.0, 25.0),
            region("text", 0.9, 6.0, 6.0, 94.0, 24.0),
        ];
        let kept = super::drop_duplicate_text_claims(regions, &cells);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].score, 0.9);
    }
}

#[cfg(test)]
mod regular_overlap {
    use crate::layout::Region;
    use crate::pdfium_backend::TextCell;

    fn cell(l: f32, t: f32, r: f32, b: f32) -> TextCell {
        TextCell {
            text: "x".into(),
            l,
            t,
            r,
            b,
        }
    }
    fn text(score: f32, l: f32, t: f32, r: f32, b: f32) -> Region {
        Region {
            label: "text",
            score,
            l,
            t,
            r,
            b,
        }
    }

    /// docling resolves overlapping text clusters by cell ownership, not by
    /// score: a cell goes to the cluster it overlaps most, and a cluster that
    /// is 80 % inside a better-scored one still keeps the cell that sits
    /// mostly in it. The lower box here is 80 % inside the upper one, but its
    /// line is half outside the upper box, so it owns that line and both
    /// clusters survive.
    #[test]
    fn a_cluster_mostly_inside_a_better_one_keeps_its_own_cell() {
        let cells = vec![cell(0.0, 10.0, 100.0, 20.0), cell(0.0, 95.0, 100.0, 105.0)];
        let regions = vec![
            text(0.9, 0.0, 0.0, 100.0, 100.0),
            text(0.6, 0.0, 60.0, 100.0, 110.0),
        ];
        let kept = super::refine_regions(regions, &cells, 200.0, 200.0);
        assert_eq!(kept.len(), 2, "kept: {kept:?}");
    }

    /// docling's regular-cluster loop removes clusters whose boxes, fitted to
    /// their cells, overlap (IoU or containment above 0.8) and keeps the
    /// better one with both clusters' cells. One line drawn twice, slightly
    /// offset, is split between two boxes that way and must read once.
    #[test]
    fn clusters_fitted_to_nearly_the_same_box_become_one() {
        let cells = vec![cell(0.0, 10.0, 100.0, 30.0), cell(0.0, 12.0, 100.0, 32.0)];
        let regions = vec![
            text(0.9, 0.0, 0.0, 100.0, 25.0),
            text(0.6, 0.0, 15.0, 100.0, 40.0),
        ];
        let kept = super::refine_regions(regions, &cells, 200.0, 200.0);
        assert_eq!(kept.len(), 1, "kept: {kept:?}");
        assert_eq!((kept[0].t, kept[0].b), (10.0, 32.0), "the cells' union");
    }

    /// docling's `regular_index` holds the model's clusters only, so two orphan
    /// clusters (cells the model missed) never meet in
    /// `_remove_overlapping_clusters`: a line drawn twice, offset, stays two.
    #[test]
    fn two_overlapping_orphans_stay_two_regions() {
        let cells = vec![cell(0.0, 10.0, 100.0, 30.0), cell(0.0, 12.0, 100.0, 32.0)];
        let kept = super::refine_regions(Vec::new(), &cells, 200.0, 200.0);
        assert_eq!(kept.len(), 2, "kept: {kept:?}");
    }

    /// docling makes a regular cluster a child of a table only when its box,
    /// fitted to its cells, is more than 80 % inside the table
    /// (`_process_special_clusters` runs after the fitting loop). This text
    /// region's detector box is only half inside the table, but its one line
    /// sits wholly in it, so the fitted box is inside and the region is
    /// dropped.
    #[test]
    fn a_region_whose_fitted_box_falls_inside_a_table_is_dropped() {
        let cells = vec![cell(10.0, 60.0, 90.0, 70.0)];
        let regions = vec![
            region("table", 0.9, 0.0, 50.0, 100.0, 100.0),
            text(0.8, 0.0, 0.0, 100.0, 100.0),
        ];
        let kept = super::refine_regions(regions, &cells, 200.0, 200.0);
        let labels: Vec<_> = kept.iter().map(|r| r.label).collect();
        assert_eq!(labels, ["table"], "kept: {kept:?}");
    }

    fn region(label: &'static str, score: f32, l: f32, t: f32, r: f32, b: f32) -> Region {
        Region {
            label,
            score,
            l,
            t,
            r,
            b,
        }
    }
    fn words(text: &str, l: f32, t: f32, r: f32, b: f32) -> TextCell {
        TextCell {
            text: text.into(),
            l,
            t,
            r,
            b,
        }
    }

    /// docling's postprocessor has no step that relabels a footer. A one-line
    /// paragraph in the bottom margin under a heading with no body is a
    /// `page_footer` to the model and stays one here (the native pipeline's
    /// `reclaim_heading_body_footers` turns it into text; docling does not).
    #[test]
    fn a_footer_line_under_a_body_less_heading_stays_a_footer() {
        let cells = vec![
            words("Languages", 43.0, 773.7, 89.5, 783.4),
            words(
                "English, German and a little French",
                43.0,
                798.5,
                300.0,
                808.7,
            ),
        ];
        let regions = vec![
            region("section_header", 0.94, 43.0, 773.7, 89.5, 783.4),
            region("page_footer", 0.88, 43.0, 798.5, 527.8, 808.7),
        ];
        let kept = super::refine_regions(regions, &cells, 595.28, 841.89);
        let labels: Vec<_> = kept.iter().map(|r| r.label).collect();
        assert_eq!(labels, ["section_header", "page_footer"], "kept: {kept:?}");
    }

    /// docling serialises a picture's cells as its children, never as
    /// paragraphs. An uncaptioned picture whose boxed text is dense, wide and
    /// evenly spaced stays a picture here (the native pipeline's
    /// `recover_text_panels` turns it into text; docling does not).
    #[test]
    fn a_picture_holding_text_stays_a_picture() {
        let cells = vec![
            words(
                "C.7. Wenn Sie diesen Vertrag widerrufen,",
                5.0,
                10.0,
                95.0,
                18.0,
            ),
            words(
                "haben wir Ihnen alle Zahlungen, die wir",
                5.0,
                20.0,
                95.0,
                28.0,
            ),
            words(
                "von Ihnen erhalten haben, zurückzuzahlen.",
                5.0,
                30.0,
                90.0,
                38.0,
            ),
            words(
                "C.8. Wir können die Rückzahlung verweigern,",
                5.0,
                40.0,
                95.0,
                48.0,
            ),
        ];
        let regions = vec![region("picture", 0.9, 0.0, 0.0, 100.0, 100.0)];
        let kept = super::refine_regions(regions, &cells, 200.0, 200.0);
        // The four lines stay the cells' own orphan regions (picture children
        // once assembled), not paragraphs rebuilt from the picture's box.
        assert_eq!(kept[0].label, "picture", "kept: {kept:?}");
        assert!(
            kept[1..]
                .iter()
                .all(|r| r.label == "text" && r.score == 0.0),
            "kept: {kept:?}"
        );
        assert_eq!(kept.len(), 5, "kept: {kept:?}");
    }
}
