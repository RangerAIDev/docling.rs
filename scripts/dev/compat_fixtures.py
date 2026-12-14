#!/usr/bin/env python3
"""Generate the fixtures of `docling_core::compat` (crates/docling-core/src/compat.rs)
under crates/docling-core/tests/data/compat/: what Python docling-core's own
`compat.py` projectors make of documents docling.rs wrote.

Three kinds of file are written, all from synthetic sources:

- `<source>.json`: the schema 1.12.0 JSON the given `docling-rs` binary writes
  for each source (`--to json`) — `inline.md`, `inline.html`, `inline.docx`
  (the .docx is built here), `cues.vtt`, and the slide-media deck the pptx
  tests already use. `nested_tracks.json` is the one input written by hand
  (below): no backend nests a track in a track.
- `<source>.expected.json`, for the documents without tracks: the raw dict
  after `_project_1_11_to_1_10(_project_1_12_to_1_11(...))`, which the Rust
  port must equal value for value.
- `<source>.expected.json`, for the documents with tracks: Python's 1.12 step
  reads `cref`, so it only works on a loaded document, and what
  `project_to(...).export_to_dict()` returns is pydantic-normalised. The file
  therefore holds a summary of what the step touches (`track_summary`), and
  the Rust test builds the same summary from its own output.

Usage (from the repository root, in an environment that has docling-core
at exactly DOCLING_CORE; see the fixture directory's README.md):

    python -I scripts/dev/compat_fixtures.py target/debug/docling-rs

Not part of CI: the Rust tests only read the committed files.
"""

import json
import subprocess
import sys
import zipfile
from importlib.metadata import version
from pathlib import Path

DOCLING_CORE = "2.110.0"

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "crates/docling-core/tests/data/compat"
SLIDE_MEDIA = ROOT / "crates/docling/tests/data/pptx/sources/slide_media.pptx"

TRACKLESS = ["inline.md", "inline.html", "inline.docx"]
TRACKS = ["cues.vtt", "slide_media.pptx", "nested_tracks"]
# The picture fields the 1.12 step sets or carries over from the track.
PICTURE_FIELDS = ["self_ref", "parent", "children", "captions", "prov"]

W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
DOCX_PARTS = {
    "[Content_Types].xml": (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
        '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/>'
        '<Override PartName="/word/document.xml" ContentType='
        '"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
        "</Types>"
    ),
    "_rels/.rels": (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
        '<Relationship Id="rId1" Type='
        '"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"'
        ' Target="word/document.xml"/>'
        "</Relationships>"
    ),
    # A bold run with a space at each edge, a space-only run between two
    # formatted runs (the DOCX backend folds it into the run before it, which
    # reads `one `; the Markdown and HTML sources keep theirs), and a tight
    # boundary (H, subscript 2, O).
    "word/document.xml": (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        f'<w:document xmlns:w="{W}"><w:body><w:p>'
        '<w:r><w:t xml:space="preserve">Water is</w:t></w:r>'
        '<w:r><w:rPr><w:b/></w:rPr><w:t xml:space="preserve"> bold </w:t></w:r>'
        '<w:r><w:t xml:space="preserve">and </w:t></w:r>'
        "<w:r><w:rPr><w:b/></w:rPr><w:t>one</w:t></w:r>"
        '<w:r><w:t xml:space="preserve"> </w:t></w:r>'
        "<w:r><w:rPr><w:i/></w:rPr><w:t>two</w:t></w:r>"
        '<w:r><w:t xml:space="preserve"> then H</w:t></w:r>'
        '<w:r><w:rPr><w:vertAlign w:val="subscript"/></w:rPr><w:t>2</w:t></w:r>'
        "<w:r><w:t>O.</w:t></w:r>"
        "</w:p></w:body></w:document>"
    ),
}


def node(self_ref, parent, children=(), **fields):
    """A wire-form item: its tree fields, then `fields`."""
    return {
        "self_ref": self_ref,
        "parent": {"$ref": parent},
        "children": [{"$ref": child} for child in children],
        "content_layer": "body",
        **fields,
    }


def cue(self_ref, parent, start, end, text):
    """A text item timed by a `TrackSource`."""
    source = [{"kind": "track", "start_time": start, "end_time": end}]
    return node(self_ref, parent, label="text", prov=[], source=source, orig=text, text=text)


def floating(self_ref, parent, children=(), **fields):
    """A track or a picture without captions, references or footnotes."""
    return node(self_ref, parent, children, captions=[], references=[], footnotes=[], **fields)


# A track with a caption (so it leaves a picture), one cue and a nested track
# that has nothing a picture keeps; the nested track holds an instant cue and
# an instant frame. The cues of both end up under the body.
NESTED_TRACKS = {
    "schema_name": "DoclingDocument",
    "version": "1.12.0",
    "name": "nested_tracks",
    "furniture": {
        "self_ref": "#/furniture",
        "children": [],
        "content_layer": "furniture",
        "name": "_root_",
        "label": "unspecified",
    },
    "body": {
        "self_ref": "#/body",
        "children": [{"$ref": "#/texts/0"}, {"$ref": "#/tracks/0"}, {"$ref": "#/texts/4"}],
        "content_layer": "body",
        "name": "_root_",
        "label": "unspecified",
    },
    "groups": [],
    "texts": [
        node("#/texts/0", "#/body", label="text", prov=[], orig="Before the track.", text="Before the track."),
        node("#/texts/1", "#/tracks/0", label="caption", prov=[], orig="A captioned track.", text="A captioned track."),
        cue("#/texts/2", "#/tracks/0", 1.0, 2.5, "A cue of the outer track."),
        cue("#/texts/3", "#/tracks/1", 3.0, 3.0, "An instant cue of the nested track."),
        node("#/texts/4", "#/body", label="text", prov=[], orig="After the track.", text="After the track."),
    ],
    "pictures": [
        floating(
            "#/pictures/0",
            "#/tracks/1",
            label="picture",
            prov=[],
            source=[{"kind": "track", "start_time": 4.0, "end_time": 4.0}],
            annotations=[],
        ),
    ],
    "tables": [],
    "key_value_items": [],
    "form_items": [],
    "tracks": [
        floating("#/tracks/0", "#/body", ["#/texts/1", "#/texts/2", "#/tracks/1"], label="track", prov=[])
        | {"captions": [{"$ref": "#/texts/1"}]},
        floating("#/tracks/1", "#/tracks/0", ["#/texts/3", "#/pictures/0"], label="track", prov=[]),
    ],
    "pages": {},
}


def write_docx(path: Path) -> None:
    """The synthetic .docx, byte for byte the same on every run."""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, xml in DOCX_PARTS.items():
            archive.writestr(zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0)), xml)


def write_json(path: Path, data) -> None:
    path.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def convert(docling_rs: str, source: Path, name: str) -> dict:
    """docling.rs's own JSON for `source`, kept as `<name>.json`."""
    out = subprocess.run([docling_rs, str(source), "--to", "json"], check=True, capture_output=True)
    (OUT / f"{name}.json").write_bytes(out.stdout)
    data = json.loads(out.stdout)
    assert data["version"] == "1.12.0", (name, data["version"])
    return data


def refs(value, found: set) -> set:
    """Every `$ref` string in `value`."""
    if isinstance(value, dict):
        for key, item in value.items():
            if key == "$ref" and isinstance(item, str):
                found.add(item)
            else:
                refs(item, found)
    elif isinstance(value, list):
        for item in value:
            refs(item, found)
    return found


def children(value, found: dict) -> dict:
    """The `children` of every item (an object with a `self_ref`), by `self_ref`."""
    if isinstance(value, dict):
        if isinstance(value.get("self_ref"), str) and isinstance(value.get("children"), list):
            found[value["self_ref"]] = value["children"]
        for item in value.values():
            children(item, found)
    elif isinstance(value, list):
        for item in value:
            children(item, found)
    return found


def track_summary(projected: dict, pictures_before: int) -> dict:
    """What the 1.12 step touches. `tests::track_summary` in compat.rs builds the same."""
    return {
        "version": projected["version"],
        "has_tracks": "tracks" in projected,
        "pictures": [
            {field: picture.get(field) for field in PICTURE_FIELDS}
            for picture in projected.get("pictures", [])[pictures_before:]
        ],
        "children": children(projected, {}),
        "refs": sorted(refs(projected, set())),
    }


def main(docling_rs: str) -> None:
    installed = version("docling-core")
    if installed != DOCLING_CORE:
        sys.exit(f"docling-core {installed} is installed; the fixtures are pinned to {DOCLING_CORE}")
    from docling_core.compat import _project_1_11_to_1_10, _project_1_12_to_1_11, project_to
    from docling_core.types.doc.document import DoclingDocument

    write_docx(OUT / "inline.docx")
    for name in TRACKLESS:
        data = convert(docling_rs, OUT / name, name)
        assert "tracks" not in data, name
        write_json(OUT / f"{name}.expected.json", _project_1_11_to_1_10(_project_1_12_to_1_11(data)))

    write_json(OUT / "nested_tracks.json", NESTED_TRACKS)
    inputs = {
        "cues.vtt": convert(docling_rs, OUT / "cues.vtt", "cues.vtt"),
        "slide_media.pptx": convert(docling_rs, SLIDE_MEDIA, "slide_media.pptx"),
        "nested_tracks": NESTED_TRACKS,
    }
    for name in TRACKS:
        data = inputs[name]
        assert data["tracks"], name
        projected = project_to(DoclingDocument.model_validate(data), "1.10.0").export_to_dict()
        write_json(OUT / f"{name}.expected.json", track_summary(projected, len(data["pictures"])))


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
