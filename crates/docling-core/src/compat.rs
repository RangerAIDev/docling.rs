//! Downgrade projectors for the `DoclingDocument` schema version — a port of
//! docling-core's `docling_core/compat.py` (as of docling-core 2.110.0) onto
//! the JSON wire form.
//!
//! A consumer on an older docling-core refuses a document stamped with a
//! newer schema minor. [`project_to`] rewrites the exported JSON in place,
//! one minor step at a time, until it is what a producer of the target
//! version would have written:
//!
//! * **1.12 → 1.11** (`_project_1_12_to_1_11`): schema 1.12 added `TrackItem`
//!   and the top-level `tracks` list. Each track gives way to its children
//!   (the cues), spliced into its parent's `children` where the track stood;
//!   a track with a cover (`image`), a location (`prov`) or captions also
//!   leaves a picture without children, appended to `pictures`, ahead of its
//!   cues, and its `audio` and `video` are dropped. Every `#/tracks/N`
//!   reference is rewritten or removed, `tracks` goes, and each instant
//!   `TrackSource` (`end_time` not after `start_time`) is made 1 ms long,
//!   since 1.11 requires an end after the start.
//! * **1.11 → 1.10** (`_project_1_11_to_1_10`): the two schemas have one
//!   structure; from 1.11 on the runs of an `inline` group carry their own
//!   boundary whitespace (see [`crate::inline`]), whereas a 1.10 consumer
//!   joins runs with `" "`. The `text` of every inline-group child is
//!   stripped as Python's `str.strip()` does; a whitespace-only run becomes
//!   `""` and stays, so no reference moves. `orig` is left alone. 1.10 cannot
//!   say that two runs touch, so `H₂O` reads `H 2 O` there, as it did before
//!   the contract.
//!
//! Where this differs from Python, on purpose:
//!
//! * It works on the wire form ([`crate::DoclingDocument::export_to_json_value`]),
//!   so a reference is `{"$ref": …}`; Python's 1.12 step reads the `cref` of
//!   pydantic's python-mode dump.
//! * The result is not validated against the target schema, and the document
//!   is changed in place rather than copied. A request that fails leaves it
//!   untouched.
//! * Only the two steps above are ported. Any other step, a target below
//!   1.10 included, is [`ProjectError::NoProjector`] (Python has projectors
//!   down to 1.5 and a separate error below that). The steps write a `1.x`
//!   version, so they exist for major version 1 only.
//! * A value Python would raise on (a track that is not an object, `tracks`
//!   or `children` that is not a list, a non-numeric track time) is left as
//!   it is or read as empty; nothing here panics on any JSON value.
//! * Python never returns from a track that is its own ancestor. Here the
//!   walk up the parents ends after as many steps as there are tracks, and
//!   a track is spliced where it is first referenced only, which also keeps
//!   the result no larger than the input.
//! * A document without `texts` is not given an empty one by the 1.11 step.

use std::collections::{HashMap, HashSet};
use std::fmt;

use serde_json::{json, Map, Number, Value};

use crate::inline::split_edges;

type Object = Map<String, Value>;

/// Why [`project_to`] left a document as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectError {
    /// The document is not an object with a `MAJOR.MINOR.PATCH` string
    /// `version`, or the target version is not of that form.
    Version,
    /// The document and the target differ in major version.
    Major,
    /// No projector exists for the step from schema minor `from_minor` down
    /// to `to_minor`.
    NoProjector {
        /// The schema minor version the missing step would read.
        from_minor: u32,
        /// The schema minor version it would write.
        to_minor: u32,
    },
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version => f.write_str("cannot parse the document or target schema version"),
            Self::Major => f.write_str("cannot project across schema major versions"),
            Self::NoProjector {
                from_minor,
                to_minor,
            } => write!(
                f,
                "no projector from schema minor version {from_minor} to {to_minor}"
            ),
        }
    }
}

impl std::error::Error for ProjectError {}

/// Rewrite the docling JSON document `doc` in place so that a consumer of
/// schema `target_version` (`"1.10.0"`) can read it — docling-core's
/// `project_to`.
///
/// A target at or above the document's own minor version leaves the document
/// alone. Otherwise every single-step projector from the document's minor
/// down to the target's is applied in turn, and `version` ends as the
/// target's `MAJOR.MINOR.0`, in the place it had. On an error nothing has
/// changed.
pub fn project_to(doc: &mut Value, target_version: &str) -> Result<(), ProjectError> {
    let data = doc.as_object_mut().ok_or(ProjectError::Version)?;
    let (major, minor) = data
        .get("version")
        .and_then(Value::as_str)
        .and_then(parse_version)
        .ok_or(ProjectError::Version)?;
    let (target_major, target_minor) =
        parse_version(target_version).ok_or(ProjectError::Version)?;
    if major != target_major {
        return Err(ProjectError::Major);
    }
    if target_minor >= minor {
        return Ok(());
    }
    // Checked before the first step runs: the document is changed in place.
    // The search ends at the first minor without a projector, so it is as
    // short as the projector list however far apart the versions are.
    let steps = (target_minor + 1..=minor).rev();
    if let Some(from_minor) = steps.clone().find(|&from| projector(major, from).is_none()) {
        return Err(ProjectError::NoProjector {
            from_minor,
            to_minor: from_minor - 1,
        });
    }
    steps
        .filter_map(|from| projector(major, from))
        .for_each(|project| project(data));
    Ok(())
}

/// The projector that reads schema `major.from_minor` and writes the minor
/// below it — Python's `_projectors` registry. Two steps are a `match`; a
/// third makes it a table.
fn projector(major: u32, from_minor: u32) -> Option<fn(&mut Object)> {
    match (major, from_minor) {
        (1, 12) => Some(project_1_12_to_1_11),
        (1, 11) => Some(project_1_11_to_1_10),
        _ => None,
    }
}

/// The major and minor of a `MAJOR.MINOR.PATCH` version of ASCII digits
/// (Python's `_VERSION_RE`).
fn parse_version(version: &str) -> Option<(u32, u32)> {
    let mut numbers = version.split('.').map(|part| {
        let digits = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        digits.then(|| part.parse::<u32>().ok()).flatten()
    });
    let (major, minor, _patch) = (numbers.next()??, numbers.next()??, numbers.next()??);
    numbers.next().is_none().then_some((major, minor))
}

/// Assign `version` where it stands, so the key keeps its position.
fn set_version(data: &mut Object, version: &str) {
    if let Some(slot) = data.get_mut("version") {
        *slot = json!(version);
    }
}

/// Python's truth value of a JSON value: `None`, `False`, zero and anything
/// empty are false.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

// --- 1.12 → 1.11 -----------------------------------------------------------

/// Schema 1.12 to 1.11: tracks become pictures and cues, `tracks` goes, and
/// instants get a duration (`_project_1_12_to_1_11`).
fn project_1_12_to_1_11(data: &mut Object) {
    pad_instants_in(data);
    let tracks = take_tracks(data);
    if !tracks.is_empty() {
        let mut pictures = match data.get_mut("pictures") {
            Some(Value::Array(items)) => std::mem::take(items),
            _ => Vec::new(),
        };
        let mut tracks = Tracks::convert(tracks, &mut pictures);
        // Assigned as Python's `data["pictures"] = pictures`: in place when
        // the key exists, at the end when it does not.
        data.insert("pictures".into(), Value::Array(pictures));
        tracks.splice_in(data);
        tracks.rewrite_in(data);
    }
    set_version(data, "1.11.0");
}

/// Remove the top-level `tracks` key and return its items (none unless it
/// was a list).
///
/// `Map::retain`, never `Map::remove`: under serde_json's `preserve_order`
/// a `remove` is a swap-remove, which would move the document's last key
/// into the slot `tracks` had.
fn take_tracks(data: &mut Object) -> Vec<Value> {
    let mut tracks = Vec::new();
    data.retain(|key, value| {
        if key != "tracks" {
            return true;
        }
        if let Value::Array(items) = value {
            tracks = std::mem::take(items);
        }
        false
    });
    tracks
}

/// Give every instant `TrackSource`, at any depth, a duration of 1 ms
/// (`_pad_track_instants`).
fn pad_instants(node: &mut Value) {
    match node {
        Value::Object(map) => pad_instants_in(map),
        Value::Array(items) => items.iter_mut().for_each(pad_instants),
        _ => {}
    }
}

/// [`pad_instants`] for an object: an instant is padded and not descended
/// into, as in Python.
fn pad_instants_in(map: &mut Object) {
    match padded_end(map) {
        Some(end) => {
            map.insert("end_time".into(), end);
        }
        None => map.values_mut().for_each(pad_instants),
    }
}

/// The `end_time` an instant `TrackSource` gets, or `None` when `map` is not
/// one: `kind` is `track` and the end (1 when absent, as in Python) is not
/// after the start.
fn padded_end(map: &Object) -> Option<Value> {
    if map.get("kind").and_then(Value::as_str) != Some("track") {
        return None;
    }
    let start = map.get("start_time")?.as_f64()?;
    let end = match map.get("end_time") {
        Some(end) => end.as_f64()?,
        None => 1.0,
    };
    (end <= start)
        .then(|| Number::from_f64(start + 0.001))
        .flatten()
        .map(Value::Number)
}

/// What the tracks of a 1.12 document turn into, each list indexed by the
/// track's position in `tracks`. One entry per track, so the whole is
/// bounded by the `tracks` list it replaces.
struct Tracks {
    /// `#/tracks/N` to `N`: the exact strings Python's mapping is keyed by.
    index: HashMap<String, usize>,
    /// Each track's `parent` reference, when it has one.
    parents: Vec<Option<Value>>,
    /// The reference of the picture a track with a cover, a location or
    /// captions became.
    pictures: Vec<Option<String>>,
    /// What stands in for the track in its parent's `children`: the
    /// picture's reference, if any, then the cues. Taken when spliced.
    cues: Vec<Option<Vec<Value>>>,
}

impl Tracks {
    /// Read `tracks`, appending to `pictures` the picture each track with a
    /// cover, a location or captions becomes.
    fn convert(tracks: Vec<Value>, pictures: &mut Vec<Value>) -> Self {
        let count = tracks.len();
        let mut converted = Self {
            index: (0..count).map(|i| (format!("#/tracks/{i}"), i)).collect(),
            parents: tracks.iter().map(parent_of).collect(),
            pictures: vec![None; count],
            cues: Vec::new(),
        };
        for (i, track) in tracks.into_iter().enumerate() {
            let cues = converted.convert_one(i, track, pictures);
            converted.cues.push(Some(cues));
        }
        converted
    }

    /// Track `i`'s stand-in for its parent's `children`; the track itself
    /// goes to `pictures` when it has something a picture can keep.
    fn convert_one(&mut self, i: usize, track: Value, pictures: &mut Vec<Value>) -> Vec<Value> {
        let Value::Object(mut track) = track else {
            return Vec::new();
        };
        let mut cues = match track.get_mut("children") {
            Some(Value::Array(children)) => std::mem::take(children),
            _ => Vec::new(),
        };
        let keeps_picture = ["image", "prov", "captions"]
            .iter()
            .any(|key| track.get(*key).is_some_and(truthy));
        if keeps_picture {
            let picture_ref = format!("#/pictures/{}", pictures.len());
            let parent = self.parents[i].as_ref().map(|parent| self.owner(parent));
            let parent = parent.cloned().unwrap_or(Value::Null);
            track.retain(|key, _| key != "audio" && key != "video");
            track.insert("label".into(), json!("picture"));
            track.insert("children".into(), json!([]));
            track.insert("parent".into(), parent);
            pictures.push(Value::Object(track));
            cues.insert(0, json!({ "$ref": picture_ref }));
            self.pictures[i] = Some(picture_ref);
        }
        cues
    }

    /// The track a reference object names, if it names one.
    fn track_of(&self, reference: &Value) -> Option<usize> {
        let name = reference.get("$ref")?.as_str()?;
        self.index.get(name).copied()
    }

    /// The first ancestor of `reference` that is not a track with a parent:
    /// where the cues of a track move to. Bounded by the number of tracks,
    /// so tracks that are each other's parents end the walk.
    fn owner<'a>(&'a self, mut reference: &'a Value) -> &'a Value {
        for _ in 0..self.parents.len() {
            let parent = self
                .track_of(reference)
                .and_then(|i| self.parents[i].as_ref());
            match parent {
                Some(parent) => reference = parent,
                None => break,
            }
        }
        reference
    }

    /// Replace every track by its stand-in, at any depth: in a `children`
    /// list the track's reference gives way to its picture and cues, and a
    /// `parent` that names a track names that track's owner instead.
    fn splice(&mut self, node: &mut Value) {
        match node {
            Value::Object(map) => self.splice_in(map),
            Value::Array(items) => items.iter_mut().for_each(|item| self.splice(item)),
            _ => {}
        }
    }

    /// [`Self::splice`] for an object, its values first as in Python.
    fn splice_in(&mut self, map: &mut Object) {
        map.values_mut().for_each(|value| self.splice(value));
        if let Some(parent) = map.get_mut("parent") {
            if self.track_of(parent).is_some() {
                let owner = self.owner(parent).clone();
                *parent = owner;
            }
        }
        if let Some(Value::Array(children)) = map.get_mut("children") {
            self.splice_children(children);
        }
    }

    /// Expand the track references of one `children` list, a nested track's
    /// stand-in being expanded in turn. Each track's stand-in is moved, not
    /// copied, so a second reference to the same track is dropped and the
    /// list never outgrows the document's own cues.
    fn splice_children(&mut self, children: &mut Vec<Value>) {
        if !children.iter().any(|child| self.track_of(child).is_some()) {
            return;
        }
        let mut pending = std::mem::take(children);
        pending.reverse();
        while let Some(child) = pending.pop() {
            match self.track_of(&child) {
                Some(i) => {
                    let mut cues = self.cues[i].take().unwrap_or_default();
                    cues.reverse();
                    pending.append(&mut cues);
                }
                None => children.push(child),
            }
        }
    }

    /// Point every `$ref` and `self_ref` that names a track with a picture
    /// at that picture, at any depth (`_rewrite_refs`).
    fn rewrite(&self, node: &mut Value) {
        match node {
            Value::Object(map) => self.rewrite_in(map),
            Value::Array(items) => items.iter_mut().for_each(|item| self.rewrite(item)),
            _ => {}
        }
    }

    /// [`Self::rewrite`] for an object.
    fn rewrite_in(&self, map: &mut Object) {
        for (key, value) in map.iter_mut() {
            match value {
                Value::String(name) if key == "$ref" || key == "self_ref" => {
                    let picture = self.index.get(name.as_str());
                    if let Some(picture) = picture.and_then(|&i| self.pictures[i].as_ref()) {
                        name.clone_from(picture);
                    }
                }
                _ => self.rewrite(value),
            }
        }
    }
}

/// A track's `parent` reference, unless it has none (absent, null or empty).
fn parent_of(track: &Value) -> Option<Value> {
    track.get("parent").filter(|parent| truthy(parent)).cloned()
}

// --- 1.11 → 1.10 -----------------------------------------------------------

/// Schema 1.11 to 1.10: the runs of an inline group lose their edge
/// whitespace (`_project_1_11_to_1_10`).
fn project_1_11_to_1_10(data: &mut Object) {
    set_version(data, "1.10.0");
    // `texts` is taken out of its slot (the key stays where it is) so the
    // run references can be borrowed from `groups` while the items change.
    let Some(mut texts) = data.get_mut("texts").map(Value::take) else {
        return;
    };
    let runs = inline_runs(data);
    if let Value::Array(items) = &mut texts {
        items.iter_mut().for_each(|item| strip_run(item, &runs));
    }
    if let Some(slot) = data.get_mut("texts") {
        *slot = texts;
    }
}

/// The references of every child of a group labelled `inline`. One borrowed
/// entry per run, so bounded by the document's own `children` lists.
fn inline_runs(data: &Object) -> HashSet<&str> {
    data.get("groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|group| group.get("label").and_then(Value::as_str) == Some("inline"))
        .filter_map(|group| group.get("children")?.as_array())
        .flatten()
        .filter_map(|child| child.get("$ref")?.as_str())
        .collect()
}

/// Strip `item`'s `text` when it is one of `runs` and its `text` is a
/// string. [`split_edges`] rather than `str::trim`: Python's `strip()` also
/// removes U+001C–U+001F.
fn strip_run(item: &mut Value, runs: &HashSet<&str>) {
    let is_run = item
        .get("self_ref")
        .and_then(Value::as_str)
        .is_some_and(|name| runs.contains(name));
    if !is_run {
        return;
    }
    if let Some(Value::String(text)) = item.get_mut("text") {
        let core = split_edges(text).1;
        if core.len() != text.len() {
            *text = core.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::inline::is_space;

    /// The projection of `doc` to `target`, which must succeed.
    fn projected(mut doc: Value, target: &str) -> Value {
        project_to(&mut doc, target).expect("a projector for every step");
        doc
    }

    /// Every `$ref` string in `value`.
    fn refs(value: &Value, found: &mut BTreeSet<String>) {
        match value {
            Value::Object(map) => map.iter().for_each(|(key, item)| match item {
                Value::String(name) if key == "$ref" => {
                    found.insert(name.clone());
                }
                _ => refs(item, found),
            }),
            Value::Array(items) => items.iter().for_each(|item| refs(item, found)),
            _ => {}
        }
    }

    /// The `children` of every item (an object with a `self_ref`), by `self_ref`.
    fn children(value: &Value, found: &mut Object) {
        match value {
            Value::Object(map) => {
                if let (Some(Value::String(name)), Some(list @ Value::Array(_))) =
                    (map.get("self_ref"), map.get("children"))
                {
                    found.insert(name.clone(), list.clone());
                }
                map.values().for_each(|item| children(item, found));
            }
            Value::Array(items) => items.iter().for_each(|item| children(item, found)),
            _ => {}
        }
    }

    /// No track is left: no `tracks` list, no string that names one, and
    /// every reference names an item the document has.
    fn assert_no_track_is_left(doc: &Value) {
        assert!(doc.get("tracks").is_none());
        let text = serde_json::to_string(doc).unwrap();
        assert!(!text.contains("#/tracks/"), "{text}");
        let mut found = BTreeSet::new();
        refs(doc, &mut found);
        for name in found {
            assert!(doc.pointer(&name[1..]).is_some(), "{name} is dangling");
        }
    }

    /// A text item under `parent`.
    fn text(self_ref: &str, parent: &str, text: &str) -> Value {
        json!({"self_ref": self_ref, "parent": {"$ref": parent}, "children": [],
               "label": "text", "orig": text, "text": text})
    }

    /// A 1.11 document with one inline group over `runs` and one paragraph
    /// outside it.
    fn inline_doc(runs: &[Value]) -> Value {
        let mut texts: Vec<Value> = runs
            .iter()
            .enumerate()
            .map(|(i, run)| {
                json!({"self_ref": format!("#/texts/{i}"), "parent": {"$ref": "#/groups/0"},
                       "children": [], "label": "text", "orig": run, "text": run})
            })
            .collect();
        let children: Vec<Value> = (0..runs.len())
            .map(|i| json!({"$ref": format!("#/texts/{i}")}))
            .collect();
        texts.push(text(
            &format!("#/texts/{}", runs.len()),
            "#/body",
            " apart ",
        ));
        json!({
            "schema_name": "DoclingDocument",
            "version": "1.11.0",
            "body": {"self_ref": "#/body", "children": [{"$ref": "#/groups/0"}]},
            "groups": [{"self_ref": "#/groups/0", "parent": {"$ref": "#/body"},
                        "children": children, "label": "inline"}],
            "texts": texts,
        })
    }

    /// A 1.12 document whose body holds `body` and whose other lists are
    /// as given.
    fn track_doc(body: &[&str], texts: Value, pictures: Value, tracks: Value) -> Value {
        let children: Vec<Value> = body.iter().map(|name| json!({"$ref": name})).collect();
        json!({
            "schema_name": "DoclingDocument",
            "version": "1.12.0",
            "body": {"self_ref": "#/body", "children": children},
            "groups": [],
            "texts": texts,
            "pictures": pictures,
            "tracks": tracks,
            "pages": {},
        })
    }

    /// A track under `parent` with `children` and the extra `fields`.
    fn track(self_ref: &str, parent: &str, children: &[&str], fields: Value) -> Value {
        let children: Vec<Value> = children.iter().map(|name| json!({"$ref": name})).collect();
        let mut track = json!({"self_ref": self_ref, "parent": {"$ref": parent},
                               "children": children, "label": "track",
                               "prov": [], "captions": []});
        if let (Some(track), Value::Object(fields)) = (track.as_object_mut(), fields) {
            track.extend(fields);
        }
        track
    }

    // --- 1.11 → 1.10 ---

    #[test]
    fn a_whitespace_only_run_becomes_empty_and_stays() {
        let doc = projected(
            inline_doc(&[json!("a"), json!(" \t\n"), json!("b")]),
            "1.10.0",
        );
        assert_eq!(doc["version"], "1.10.0");
        assert_eq!(doc["texts"][1]["text"], "");
        assert_eq!(doc["texts"][1]["orig"], " \t\n");
        assert_eq!(doc["texts"].as_array().unwrap().len(), 4);
        assert_eq!(
            doc["groups"][0]["children"],
            json!([{"$ref": "#/texts/0"}, {"$ref": "#/texts/1"}, {"$ref": "#/texts/2"}])
        );
    }

    #[test]
    fn a_run_is_stripped_at_both_edges_and_orig_is_untouched() {
        let doc = projected(
            inline_doc(&[json!(" bold "), json!("H"), json!("2")]),
            "1.10.0",
        );
        assert_eq!(doc["texts"][0]["text"], "bold");
        assert_eq!(doc["texts"][0]["orig"], " bold ");
        assert_eq!(doc["texts"][1]["text"], "H");
    }

    #[test]
    fn information_separators_and_no_break_spaces_at_the_edges_are_stripped() {
        let runs = [
            json!("\u{1c}\u{1d}a b\u{1e}\u{1f}"),
            json!("\u{a0}c\u{a0}d\u{a0}"),
        ];
        let doc = projected(inline_doc(&runs), "1.10.0");
        assert_eq!(doc["texts"][0]["text"], "a b");
        assert_eq!(doc["texts"][1]["text"], "c\u{a0}d");
    }

    #[test]
    fn a_text_that_is_not_an_inline_child_is_untouched() {
        let mut doc = inline_doc(&[json!(" a ")]);
        // A group that is not labelled `inline` strips nothing either.
        doc["groups"][0]["label"] = json!("list");
        let doc = projected(doc, "1.10.0");
        assert_eq!(doc["texts"][0]["text"], " a ");
        let doc = projected(inline_doc(&[json!(" a ")]), "1.10.0");
        assert_eq!(doc["texts"][0]["text"], "a");
        assert_eq!(doc["texts"][1]["text"], " apart ");
    }

    #[test]
    fn a_text_that_is_not_a_string_is_untouched() {
        let runs = [json!(7), Value::Null, json!([" a "])];
        let before = inline_doc(&runs);
        let doc = projected(before.clone(), "1.10.0");
        assert_eq!(doc["texts"], before["texts"]);
        assert_eq!(doc["version"], "1.10.0");
    }

    // --- 1.12 → 1.11 ---

    #[test]
    fn a_document_with_no_tracks_key_only_changes_its_version() {
        let mut before = track_doc(
            &["#/texts/0"],
            json!([text("#/texts/0", "#/body", " a ")]),
            json!([]),
            json!([]),
        );
        before
            .as_object_mut()
            .unwrap()
            .retain(|key, _| key != "tracks");
        let doc = projected(before.clone(), "1.11.0");
        assert_eq!(doc["version"], "1.11.0");
        before["version"] = json!("1.11.0");
        assert_eq!(doc, before);
    }

    #[test]
    fn an_empty_tracks_list_is_removed() {
        let doc = projected(track_doc(&[], json!([]), json!([]), json!([])), "1.11.0");
        assert!(doc.get("tracks").is_none());
        assert_eq!(doc["pictures"], json!([]));
    }

    #[test]
    fn a_track_with_no_cover_prov_or_captions_leaves_no_picture_and_its_cues_are_spliced() {
        let texts = json!([
            text("#/texts/0", "#/body", "before"),
            text("#/texts/1", "#/tracks/0", "cue one"),
            text("#/texts/2", "#/tracks/0", "cue two"),
            text("#/texts/3", "#/body", "after"),
        ]);
        let tracks = json!([track(
            "#/tracks/0",
            "#/body",
            &["#/texts/1", "#/texts/2"],
            json!({"audio": {"uri": "a.mp3"}})
        )]);
        let doc = projected(
            track_doc(
                &["#/texts/0", "#/tracks/0", "#/texts/3"],
                texts,
                json!([]),
                tracks,
            ),
            "1.11.0",
        );
        assert_eq!(doc["version"], "1.11.0");
        assert_eq!(doc["pictures"], json!([]));
        assert_eq!(
            doc["body"]["children"],
            json!([{"$ref": "#/texts/0"}, {"$ref": "#/texts/1"},
                   {"$ref": "#/texts/2"}, {"$ref": "#/texts/3"}])
        );
        assert_eq!(doc["texts"][1]["parent"], json!({"$ref": "#/body"}));
        assert_eq!(doc["texts"][2]["parent"], json!({"$ref": "#/body"}));
        assert_no_track_is_left(&doc);
    }

    #[test]
    fn a_track_with_a_cover_becomes_a_picture_ahead_of_its_cues() {
        let texts = json!([text("#/texts/0", "#/tracks/0", "cue")]);
        let pictures = json!([{"self_ref": "#/pictures/0", "parent": {"$ref": "#/body"},
                               "children": [], "label": "picture"}]);
        let cover = json!({"mimetype": "image/png", "uri": "data:image/png;base64,AA=="});
        let tracks = json!([track(
            "#/tracks/0",
            "#/body",
            &["#/texts/0"],
            json!({"image": cover, "video": {"uri": "v.mp4"}, "audio": {"uri": "a.mp3"}})
        )]);
        let doc = projected(
            track_doc(&["#/pictures/0", "#/tracks/0"], texts, pictures, tracks),
            "1.11.0",
        );
        assert_eq!(
            doc["body"]["children"],
            json!([{"$ref": "#/pictures/0"}, {"$ref": "#/pictures/1"}, {"$ref": "#/texts/0"}])
        );
        assert_eq!(
            doc["pictures"][1],
            json!({"self_ref": "#/pictures/1", "parent": {"$ref": "#/body"}, "children": [],
                   "label": "picture", "prov": [], "captions": [], "image": cover})
        );
        assert_eq!(doc["texts"][0]["parent"], json!({"$ref": "#/body"}));
        assert_no_track_is_left(&doc);
    }

    #[test]
    fn prov_or_captions_alone_also_leave_a_picture() {
        let prov = json!({"prov": [{"page_no": 1}]});
        let captions = json!({"captions": [{"$ref": "#/texts/0"}]});
        let texts = json!([text("#/texts/0", "#/tracks/1", "caption")]);
        let tracks = json!([
            track("#/tracks/0", "#/body", &[], prov),
            track("#/tracks/1", "#/body", &["#/texts/0"], captions),
        ]);
        let doc = projected(
            track_doc(&["#/tracks/0", "#/tracks/1"], texts, json!([]), tracks),
            "1.11.0",
        );
        assert_eq!(
            doc["body"]["children"],
            json!([{"$ref": "#/pictures/0"}, {"$ref": "#/pictures/1"}, {"$ref": "#/texts/0"}])
        );
        assert_eq!(doc["pictures"][0]["prov"], json!([{"page_no": 1}]));
        assert_eq!(
            doc["pictures"][1]["captions"],
            json!([{"$ref": "#/texts/0"}])
        );
        assert_no_track_is_left(&doc);
    }

    #[test]
    fn a_track_nested_under_a_track_hands_its_cues_to_the_first_owner_that_is_no_track() {
        let texts = json!([
            text("#/texts/0", "#/tracks/0", "outer cue"),
            text("#/texts/1", "#/tracks/1", "middle cue"),
            text("#/texts/2", "#/tracks/2", "inner cue"),
        ]);
        let tracks = json!([
            track(
                "#/tracks/0",
                "#/body",
                &["#/texts/0", "#/tracks/1"],
                json!({})
            ),
            track(
                "#/tracks/1",
                "#/tracks/0",
                &["#/texts/1", "#/tracks/2"],
                json!({"prov": [{"page_no": 1}]})
            ),
            track("#/tracks/2", "#/tracks/1", &["#/texts/2"], json!({})),
        ]);
        let doc = projected(
            track_doc(&["#/tracks/0"], texts, json!([]), tracks),
            "1.11.0",
        );
        assert_eq!(
            doc["body"]["children"],
            json!([{"$ref": "#/texts/0"}, {"$ref": "#/pictures/0"},
                   {"$ref": "#/texts/1"}, {"$ref": "#/texts/2"}])
        );
        // The picture of the nested track hangs off the body, as its cues do.
        assert_eq!(doc["pictures"][0]["self_ref"], "#/pictures/0");
        assert_eq!(doc["pictures"][0]["parent"], json!({"$ref": "#/body"}));
        for i in 0..3 {
            assert_eq!(doc["texts"][i]["parent"], json!({"$ref": "#/body"}));
        }
        assert_no_track_is_left(&doc);
    }

    #[test]
    fn an_instant_track_source_gets_one_millisecond() {
        let source = |start: f64, end: f64| json!([{"kind": "track", "start_time": start, "end_time": end, "voice": "v"}]);
        let mut texts = json!([
            text("#/texts/0", "#/body", "instant"),
            text("#/texts/1", "#/body", "timed"),
            text("#/texts/2", "#/body", "not a track source"),
        ]);
        texts[0]["source"] = source(3.0, 3.0);
        texts[1]["source"] = source(1.0, 2.5);
        texts[2]["source"] = json!([{"kind": "other", "start_time": 3.0, "end_time": 3.0}]);
        let before = track_doc(&[], texts, json!([]), json!([]));
        let doc = projected(before.clone(), "1.11.0");
        assert_eq!(doc["texts"][0]["source"], source(3.0, 3.001));
        assert_eq!(doc["texts"][1]["source"], before["texts"][1]["source"]);
        assert_eq!(doc["texts"][2]["source"], before["texts"][2]["source"]);
    }

    #[test]
    fn a_track_source_with_no_end_time_ends_at_one_as_in_python() {
        let source = |start: f64| json!([{"kind": "track", "start_time": start}]);
        let mut texts = json!([
            text("#/texts/0", "#/body", "starts at the default end"),
            text("#/texts/1", "#/body", "starts before the default end"),
        ]);
        texts[0]["source"] = source(2.0);
        texts[1]["source"] = source(0.5);
        let before = track_doc(&[], texts, json!([]), json!([]));
        let doc = projected(before.clone(), "1.11.0");
        assert_eq!(
            doc["texts"][0]["source"],
            json!([{"kind": "track", "start_time": 2.0, "end_time": 2.001}])
        );
        assert_eq!(doc["texts"][1]["source"], before["texts"][1]["source"]);
    }

    #[test]
    fn tracks_that_are_each_others_parents_do_not_hang() {
        let texts = json!([text("#/texts/0", "#/tracks/0", "cue")]);
        let tracks = json!([
            track(
                "#/tracks/0",
                "#/tracks/1",
                &["#/texts/0", "#/tracks/1"],
                json!({})
            ),
            track(
                "#/tracks/1",
                "#/tracks/0",
                &["#/tracks/0", "#/tracks/1"],
                json!({})
            ),
        ]);
        let doc = projected(
            track_doc(&["#/tracks/0"], texts, json!([]), tracks),
            "1.11.0",
        );
        // Each track is spliced once: the second reference to it is dropped.
        assert_eq!(doc["body"]["children"], json!([{"$ref": "#/texts/0"}]));
        assert!(doc.get("tracks").is_none());
    }

    #[cfg(feature = "preserve-order")]
    #[test]
    fn tracks_go_and_version_changes_without_moving_another_key() {
        let cover = json!({"prov": [{"page_no": 1}]});
        let mut doc = track_doc(
            &["#/tracks/0"],
            json!([]),
            json!([]),
            json!([track("#/tracks/0", "#/body", &[], cover)]),
        );
        doc["engine"] = json!({"last": true});
        let keys =
            |doc: &Value| -> Vec<String> { doc.as_object().unwrap().keys().cloned().collect() };
        let mut expected = keys(&doc);
        expected.retain(|key| key != "tracks");
        let doc = projected(doc, "1.10.0");
        assert_eq!(keys(&doc), expected);
        assert_eq!(doc["version"], "1.10.0");
        // The picture keeps the track's key order; the keys it gains come last.
        assert_eq!(
            keys(&doc["pictures"][0]),
            ["self_ref", "parent", "children", "label", "prov", "captions"]
        );
    }

    // --- project_to ---

    #[test]
    fn a_target_at_or_above_the_document_version_is_a_no_op() {
        let before = track_doc(
            &["#/tracks/0"],
            json!([]),
            json!([]),
            json!([track("#/tracks/0", "#/body", &[], json!({}))]),
        );
        for target in ["1.12.0", "1.12.7", "1.13.0", "1.99.0"] {
            let mut doc = before.clone();
            assert_eq!(project_to(&mut doc, target), Ok(()));
            assert_eq!(doc, before);
        }
    }

    #[test]
    fn each_step_stops_at_the_target() {
        let before = inline_doc(&[json!(" a ")]);
        let mut doc = before.clone();
        doc["version"] = json!("1.12.3");
        let doc = projected(doc, "1.11.5");
        assert_eq!(doc["version"], "1.11.0");
        assert_eq!(doc["texts"], before["texts"]);
        let doc = projected(doc, "1.10.9");
        assert_eq!(doc["version"], "1.10.0");
        assert_eq!(doc["texts"][0]["text"], "a");
    }

    #[test]
    fn an_unparseable_version_is_an_error() {
        let versions = [
            json!("1.12"),
            json!("1.12.0.0"),
            json!("v1.12.0"),
            json!("1.+12.0"),
            json!("1..0"),
            json!(""),
            json!("1.12.0\n"),
            json!("1.99999999999.0"),
            json!(1.12),
            Value::Null,
        ];
        for version in versions {
            let mut doc = json!({"version": version, "texts": []});
            let before = doc.clone();
            assert_eq!(
                project_to(&mut doc, "1.10.0"),
                Err(ProjectError::Version),
                "{before}"
            );
            assert_eq!(doc, before);
        }
        for mut doc in [
            json!({"texts": []}),
            json!([]),
            json!("1.12.0"),
            Value::Null,
        ] {
            assert_eq!(project_to(&mut doc, "1.10.0"), Err(ProjectError::Version));
        }
        for target in ["", "1.10", "latest", "1.10.x", " 1.10.0"] {
            let mut doc = json!({"version": "1.12.0"});
            assert_eq!(
                project_to(&mut doc, target),
                Err(ProjectError::Version),
                "{target}"
            );
            assert_eq!(doc["version"], "1.12.0");
        }
    }

    #[test]
    fn another_major_is_an_error() {
        for (version, target) in [
            ("1.12.0", "2.10.0"),
            ("2.1.0", "1.10.0"),
            ("1.12.0", "0.9.0"),
        ] {
            let mut doc = json!({"version": version});
            assert_eq!(project_to(&mut doc, target), Err(ProjectError::Major));
            assert_eq!(doc["version"], version);
        }
    }

    #[test]
    fn a_missing_step_is_no_projector_and_changes_nothing() {
        let cases = [
            ("1.12.0", "1.9.0", 10, 9),
            ("1.11.0", "1.5.0", 10, 9),
            ("1.10.0", "1.9.0", 10, 9),
            ("1.13.0", "1.10.0", 13, 12),
            ("1.4000000000.0", "1.0.0", 4_000_000_000, 3_999_999_999),
            // The steps write a 1.x version, so no other major has them.
            ("2.12.0", "2.10.0", 12, 11),
        ];
        for (version, target, from_minor, to_minor) in cases {
            let mut doc = inline_doc(&[json!(" a ")]);
            doc["version"] = json!(version);
            let before = doc.clone();
            assert_eq!(
                project_to(&mut doc, target),
                Err(ProjectError::NoProjector {
                    from_minor,
                    to_minor
                }),
                "{version} to {target}"
            );
            assert_eq!(doc, before);
        }
    }

    #[test]
    fn errors_read_as_fixed_text() {
        let error: Box<dyn std::error::Error> = Box::new(ProjectError::Version);
        assert_eq!(
            error.to_string(),
            "cannot parse the document or target schema version"
        );
        assert_eq!(
            ProjectError::Major.to_string(),
            "cannot project across schema major versions"
        );
        let missing = ProjectError::NoProjector {
            from_minor: 10,
            to_minor: 9,
        };
        assert_eq!(
            missing.to_string(),
            "no projector from schema minor version 10 to 9"
        );
    }

    // --- against Python docling-core (tests/data/compat/README.md) ---

    macro_rules! fixture {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!("../tests/data/compat/", $name, ".json")),
                include_str!(concat!("../tests/data/compat/", $name, ".expected.json")),
            )
        };
    }

    #[test]
    fn documents_without_tracks_project_as_python_does() {
        for (name, input, expected) in [
            fixture!("inline.md"),
            fixture!("inline.html"),
            fixture!("inline.docx"),
        ] {
            let input: Value = serde_json::from_str(input).unwrap();
            let expected: Value = serde_json::from_str(expected).unwrap();
            assert_eq!(input["version"], "1.12.0", "{name}");
            let doc = projected(input.clone(), "1.10.0");
            assert_ne!(doc["texts"], input["texts"], "{name} has no run to strip");
            assert_eq!(doc, expected, "{name}");
            // Under `preserve-order` equality ignores key order; the text does not.
            #[cfg(feature = "preserve-order")]
            assert_eq!(
                serde_json::to_string(&doc).unwrap(),
                serde_json::to_string(&expected).unwrap(),
                "{name}"
            );
        }
    }

    /// What the 1.12 step touches — `track_summary` in
    /// `scripts/dev/compat_fixtures.py`, which wrote the expected files.
    fn track_summary(doc: &Value, pictures_before: usize) -> Value {
        let fields = ["self_ref", "parent", "children", "captions", "prov"];
        let pictures: Vec<Value> = doc["pictures"].as_array().unwrap()[pictures_before..]
            .iter()
            .map(|picture| {
                let kept = fields.map(|field| (field.to_string(), picture[field].clone()));
                Value::Object(kept.into_iter().collect())
            })
            .collect();
        let (mut by_item, mut found) = (Object::new(), BTreeSet::new());
        children(doc, &mut by_item);
        refs(doc, &mut found);
        json!({
            "version": doc["version"],
            "has_tracks": doc.get("tracks").is_some(),
            "pictures": pictures,
            "children": by_item,
            "refs": found,
        })
    }

    #[test]
    fn documents_with_tracks_project_as_python_does() {
        for (name, input, expected) in [
            fixture!("cues.vtt"),
            fixture!("slide_media.pptx"),
            fixture!("nested_tracks"),
        ] {
            let input: Value = serde_json::from_str(input).unwrap();
            let expected: Value = serde_json::from_str(expected).unwrap();
            let tracks = input["tracks"].as_array().unwrap().len();
            assert!(tracks > 0, "{name}");
            let pictures_before = input["pictures"].as_array().unwrap().len();
            let doc = projected(input, "1.10.0");
            assert_eq!(track_summary(&doc, pictures_before), expected, "{name}");
            assert_no_track_is_left(&doc);
        }
    }

    // --- properties ---
    //
    // Generated cases from a fixed seed (xorshift64), so a failure names a
    // case that fails again.

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }

        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[self.below(items.len())]
        }
    }

    const KEYS: &[&str] = &[
        "version",
        "tracks",
        "children",
        "parent",
        "$ref",
        "self_ref",
        "kind",
        "start_time",
        "end_time",
        "label",
        "groups",
        "texts",
        "pictures",
        "text",
        "image",
        "prov",
        "captions",
        "audio",
        "other",
    ];
    // The texts twice over: most references name a text, as in a document.
    const REFS: &[&str] = &[
        "#/body",
        "#/groups/0",
        "#/groups/1",
        "#/texts/0",
        "#/texts/1",
        "#/texts/2",
        "#/texts/0",
        "#/texts/1",
        "#/texts/2",
        "#/pictures/0",
        "#/tracks/0",
        "#/tracks/1",
        "#/tracks/2",
    ];
    const WORDS: &[&str] = &[
        "inline",
        "track",
        "text",
        "1.12.0",
        "1.11.0",
        "1.10.0",
        "2.12.0",
        "1.13.0",
        "",
        "  ",
        " a ",
        "b",
        "\u{1c}c\u{a0}",
        "\u{a0}",
        "d \n",
    ];
    const TARGETS: &[&str] = &[
        "1.10.0", "1.10.0", "1.11.0", "1.9.0", "1.12.0", "2.0.0", "x",
    ];

    /// Any JSON value, its keys and strings drawn from the names the
    /// projectors read so that they are reached.
    fn any_json(rng: &mut Rng, depth: usize) -> Value {
        match rng.below(if depth == 0 { 6 } else { 9 }) {
            0 => Value::Null,
            1 => json!(rng.below(2) == 0),
            2 => json!(rng.below(5) as i64 - 2),
            3 => json!(rng.below(9) as f64 / 4.0),
            4 => json!(rng.pick(REFS)),
            5 => json!(rng.pick(WORDS)),
            6 => (0..rng.below(4))
                .map(|_| any_json(rng, depth - 1))
                .collect(),
            _ => Value::Object(
                (0..rng.below(6))
                    .map(|_| (rng.pick(KEYS).to_string(), any_json(rng, depth - 1)))
                    .collect(),
            ),
        }
    }

    /// A value that is mostly what `shape` builds and now and then anything.
    fn mostly(rng: &mut Rng, shape: impl FnOnce(&mut Rng) -> Value) -> Value {
        if rng.below(12) == 0 {
            any_json(rng, 2)
        } else {
            shape(rng)
        }
    }

    fn any_ref(rng: &mut Rng) -> Value {
        mostly(rng, |rng| json!({"$ref": rng.pick(REFS)}))
    }

    /// An item of any kind, with references to any other, tracks included.
    fn any_item(rng: &mut Rng, self_ref: String) -> Value {
        let time = |rng: &mut Rng| mostly(rng, |rng| json!(rng.below(4) as f64 / 2.0));
        json!({
            "self_ref": self_ref,
            "parent": any_ref(rng),
            "children": mostly(rng, |rng| (0..rng.below(5)).map(|_| any_ref(rng)).collect()),
            "label": rng.pick(&["inline", "inline", "inline", "text", "track", "picture"]),
            "text": mostly(rng, |rng| json!(rng.pick(WORDS))),
            "image": any_json(rng, 1),
            "captions": mostly(rng, |rng| (0..rng.below(2)).map(|_| any_ref(rng)).collect()),
            "source": [{"kind": "track", "start_time": time(rng), "end_time": time(rng)}],
        })
    }

    /// A document-shaped value at 1.12.0 or 1.11.0: valid in outline, with
    /// references that dangle, repeat and form cycles.
    fn any_document(rng: &mut Rng) -> Value {
        let items = |rng: &mut Rng, list: &str, most: usize| -> Value {
            (0..rng.below(most + 1))
                .map(|i| any_item(rng, format!("#/{list}/{i}")))
                .collect()
        };
        json!({
            "version": rng.pick(&["1.12.0", "1.12.0", "1.11.0"]),
            "body": any_item(rng, "#/body".into()),
            "groups": items(rng, "groups", 3),
            "texts": items(rng, "texts", 3),
            "pictures": mostly(rng, |rng| items(rng, "pictures", 1)),
            "tracks": mostly(rng, |rng| items(rng, "tracks", 3)),
            "pages": {},
        })
    }

    /// 1500 cases: documents in outline, objects of anything, and anything.
    fn cases() -> impl Iterator<Item = Value> {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        (0..1500).map(move |i| match i % 3 {
            0 => any_document(&mut rng),
            1 => {
                let mut doc = any_document(&mut rng);
                let extra = any_json(&mut rng, 4);
                if let (Some(doc), Value::Object(extra)) = (doc.as_object_mut(), extra) {
                    doc.extend(extra);
                }
                doc
            }
            _ => any_json(&mut rng, 5),
        })
    }

    #[test]
    fn projecting_any_json_value_returns_and_an_error_changes_nothing() {
        let mut rng = Rng(7);
        let (mut projected, mut refused) = (0, 0);
        for case in cases() {
            let mut doc = case.clone();
            match project_to(&mut doc, rng.pick(TARGETS)) {
                Ok(()) => projected += 1,
                Err(_) => {
                    refused += 1;
                    assert_eq!(doc, case);
                }
            }
        }
        assert!(
            projected > 100 && refused > 100,
            "{projected} projected, {refused} refused"
        );
    }

    #[test]
    fn projecting_twice_equals_projecting_once() {
        let mut rng = Rng(11);
        for case in cases() {
            let target = rng.pick(TARGETS);
            let mut once = case.clone();
            let first = project_to(&mut once, target);
            let mut twice = once.clone();
            assert_eq!(project_to(&mut twice, target), first, "{case}");
            assert_eq!(twice, once, "{case}");
        }
    }

    #[test]
    fn after_projection_to_1_10_no_inline_run_has_edge_whitespace() {
        let mut stripped = 0;
        for case in cases() {
            let mut doc = case.clone();
            let above = matches!(
                case.get("version").and_then(Value::as_str),
                Some("1.12.0" | "1.11.0")
            );
            if !above || project_to(&mut doc, "1.10.0").is_err() {
                continue;
            }
            assert_eq!(doc["version"], "1.10.0");
            // Only the 1.12 step knows `tracks`; a 1.11 document keeps the key.
            if case["version"] == "1.12.0" {
                assert!(doc.get("tracks").is_none(), "{case}");
            }
            let runs: BTreeSet<&str> = (doc["groups"].as_array().into_iter().flatten())
                .filter(|group| group["label"] == "inline")
                .filter_map(|group| group["children"].as_array())
                .flatten()
                .filter_map(|child| child.get("$ref")?.as_str())
                .collect();
            for item in doc["texts"].as_array().into_iter().flatten() {
                let (Some(name), Some(text)) = (item["self_ref"].as_str(), item["text"].as_str())
                else {
                    continue;
                };
                if runs.contains(name) {
                    let edges = [text.chars().next(), text.chars().next_back()];
                    assert!(
                        !edges.into_iter().flatten().any(is_space),
                        "{text:?} in {case}"
                    );
                    stripped += 1;
                }
            }
        }
        assert!(stripped > 100, "{stripped} runs checked");
    }
}
