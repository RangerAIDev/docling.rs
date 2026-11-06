# Ranger's fork of docling.rs

This is **RangerAIDev's fork** of [docling-project/docling.rs](https://github.com/docling-project/docling.rs), not the upstream project. It exists only to carry small fixes our document ingestion needs before upstream has them.

## Branches

| Branch | What it is |
|---|---|
| `master` | Upstream's `master`, unchanged. Do not commit here. |
| `ranger/patches` | Upstream release **v2.66.0** (`de84818`) plus the patches below. This is what we build against. |

## Who uses it

`RangerAIDev/document-ingestion` (the browser wasm package and the docling Lambda) points its `docling-pdf`, `docling-core` and `docling-onnx` dependencies at a commit on `ranger/patches` through `[patch.crates-io]` in its root `Cargo.toml`.

## Patches on `ranger/patches`

| # | Crate / file | Fix | Why |
|---|---|---|---|
| 1 | `docling-pdf` / `src/textparse.rs` (`cid_widths`) | Dereference each `/W` entry before matching it. Test: `cid_width_refs::an_indirect_width_list_is_read`. | Acrobat's Paper Capture writes a CID font's widths as `/W [0 124 0 R]`, the width list being an indirect object. The parser only matched an inline array, so every glyph fell back to `/DW` (1000, a full em). Word boxes then overlapped and words were dropped as duplicates mid-line. Found on a customer flyer (ENG-4836). |

## Keeping it current

- **New upstream release:** branch from its tag (`ranger/<version>`, or rebase `ranger/patches` onto it), reapply the patches still needed, run `cargo test -p docling-pdf`, then move document-ingestion's `[patch]` revision.
- **A patch lands upstream:** drop it here. When none are left, point document-ingestion back at upstream and archive this fork.
- Keep every patch small, with a test, and listed in the table above.
