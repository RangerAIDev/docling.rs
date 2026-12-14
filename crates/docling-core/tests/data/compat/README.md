# `docling_core::compat` fixtures

What Python docling-core's `compat.py` makes of documents docling.rs wrote,
for the tests in `crates/docling-core/src/compat.rs`. Every source is
synthetic.

Generated with **docling-core 2.110.0** (its `docling_core/compat.py` is the
file the Rust module ports) from the JSON of **docling.rs v2.103.0**. The
script refuses any other docling-core version. To regenerate, from the
repository root:

```sh
cargo build -p docling-cli --no-default-features --locked
uv venv --no-project /tmp/compat-venv
uv pip install --python /tmp/compat-venv/bin/python docling-core==2.110.0
/tmp/compat-venv/bin/python -I scripts/dev/compat_fixtures.py target/debug/docling-rs
```

CI does not run this: the tests only read the files below.

| File | What it is |
|---|---|
| `inline.md`, `inline.html`, `cues.vtt` | Sources, written by hand. |
| `inline.docx` | Source, built by the script. |
| `<source>.json` | Schema 1.12.0 JSON from `docling-rs <source> --to json`. `slide_media.pptx.json` comes from `crates/docling/tests/data/pptx/sources/slide_media.pptx`. |
| `nested_tracks.json` | Schema 1.12.0 JSON written by hand in the script: a track inside a track, an instant cue and an instant frame. No backend writes that shape. |
| `inline.*.expected.json` | The whole document after `_project_1_11_to_1_10(_project_1_12_to_1_11(...))` on the raw dict. `project_to(doc, "1.10.0")` must equal it. |
| `cues.vtt.expected.json`, `slide_media.pptx.expected.json`, `nested_tracks.expected.json` | A summary of `project_to(DoclingDocument.model_validate(...), "1.10.0").export_to_dict()`. |

The documents without tracks are compared whole. The three with tracks are
not: Python's 1.12 step reads `cref`, the key of a loaded document, so its
result has been through pydantic and differs from the wire form in ways the
step has no part in. Their expected file holds only what the step touches,
and the Rust test builds the same summary from its own result:

- `version`, and `has_tracks` (whether a `tracks` key is left);
- `pictures`: `self_ref`, `parent`, `children`, `captions` and `prov` of each
  picture appended to the document's own;
- `children`: the `children` list of every item, by `self_ref`;
- `refs`: every `$ref` string in the document, sorted.

What the sources hold: each inline source has a bold run with whitespace at
an edge and a tight boundary (`H2O`). `inline.md` and the `<pre>` of
`inline.html` also keep a whitespace-only run; the DOCX backend folds the one
in `inline.docx` into the run before it (`one `), so that input has none.
`cues.vtt` gives a track with nothing a picture keeps, the slide deck five
tracks with a cover each.
