//! What tools answer: compact JSON of a limited size, with whole numbers that every client reads as
//! they are and text from the design only inside JSON strings.

use serde_json::{Map, Value, json};
use siliconcraft_database::Provenance;
use siliconcraft_engine::{Geometry, Refusal, Result, Shape};
use siliconcraft_geometry::{PathEnd, Point, Rect};

use crate::protocol::MAX_EXACT;

/// The longest answer of a tool, in bytes of JSON. Longer lists come in pages.
pub(crate) const MAX_REPLY_BYTES: usize = 32 * 1024;
/// Kept free after a list for the members that say where it continues.
const RESERVE: usize = 256;
/// Text from the design is cut after this many characters, and the answer says so.
pub(crate) const MAX_TEXT_CHARS: usize = 512;
/// A list shows geometry up to this many points. A longer outline is read with `layout.get_shape`.
pub(crate) const MAX_LISTED_POINTS: usize = 256;

/// An answer under construction. Its length is known at every step, so a list can stop in time.
#[derive(Debug)]
pub(crate) struct Reply {
    members: Map<String, Value>,
    bytes: usize,
}

/// How far a list got.
pub(crate) struct Listed<T> {
    /// The last entry on the page.
    pub last: Option<T>,
    /// Whether there are more after it.
    pub more: bool,
}

impl Reply {
    pub fn new() -> Self {
        Self { members: Map::new(), bytes: 2 }
    }

    /// Add a member. Every key is a plain word, and set once.
    pub fn set(&mut self, key: &str, value: Value) {
        self.bytes += member_bytes(key, &value);
        self.members.insert(key.to_owned(), value);
    }

    /// Add text from the design, cut if it is very long.
    pub fn set_text(&mut self, key: &str, text: &str) {
        let mut members = Map::new();
        put_text(&mut members, key, text);
        for (key, value) in members {
            self.set(&key, value);
        }
    }

    /// Say what a result was made with.
    pub fn provenance(&mut self, provenance: &Provenance) {
        self.set_text("tool", &provenance.tool);
        self.set_text("tool_version", &provenance.tool_version);
        self.set_text("pdk_name", &provenance.pdk.name);
        self.set_text("pdk_version", &provenance.pdk.version);
        self.set_text("pdk_sha256", &provenance.pdk.sha256);
    }

    /// Add a list of up to `limit` entries that takes up to `budget` bytes, or what is left.
    pub fn list<T>(&mut self, key: &str, limit: usize, budget: usize, entries: impl IntoIterator<Item = T>, show: impl Fn(&T) -> Value) -> Listed<T> {
        let mut left = budget.min(MAX_REPLY_BYTES.saturating_sub(self.bytes + RESERVE + key.len()));
        let mut shown = Vec::new();
        let mut listed = Listed { last: None, more: false };
        for entry in entries {
            let value = show(&entry);
            let bytes = value.to_string().len() + 1;
            if shown.len() == limit || bytes > left {
                listed.more = true;
                break;
            }
            left -= bytes;
            shown.push(value);
            listed.last = Some(entry);
        }
        self.set(key, Value::Array(shown));
        listed
    }

    /// Add a list that is cut after `budget` bytes. `<key>_cut_from` then says how many entries there are.
    pub fn list_cut<T>(&mut self, key: &str, budget: usize, entries: impl ExactSizeIterator<Item = T>, show: impl Fn(&T) -> Value) {
        let total = entries.len();
        if self.list(key, usize::MAX, budget, entries, show).more {
            self.set(&format!("{key}_cut_from"), json!(total));
        }
    }

    /// Add as much of a text as fits, from the character at `first`, and return the position to go on from if there
    /// is more. The piece ends with a line where it can.
    pub fn text_page(&mut self, key: &str, text: &str, first: usize) -> Option<usize> {
        let mut left = MAX_REPLY_BYTES.saturating_sub(self.bytes + RESERVE + key.len());
        let rest = text.char_indices().nth(first).map_or("", |(at, _)| &text[at..]);
        let (mut end, mut line_end) = (0, None);
        for c in rest.chars() {
            let Some(room) = left.checked_sub(escaped_bytes(c)) else { break };
            left = room;
            end += c.len_utf8();
            if c == '\n' {
                line_end = Some(end);
            }
        }
        let shown = &rest[..if end < rest.len() { line_end.unwrap_or(end) } else { end }];
        self.set(key, json!(shown));
        (shown.len() < rest.len()).then(|| first + shown.chars().count())
    }

    pub fn into_members(self) -> Map<String, Value> {
        self.members
    }

    pub fn into_text(self) -> String {
        Value::Object(self.members).to_string()
    }
}

/// The bytes a member adds to an object: `"key":value,`.
fn member_bytes(key: &str, value: &Value) -> usize {
    key.len() + value.to_string().len() + 4
}

/// The most bytes that a character takes in a JSON string.
fn escaped_bytes(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' => 2,
        c if c.is_control() => 6,
        c => c.len_utf8(),
    }
}

/// A list inside an entry. One that takes more than `budget` bytes is cut, as by [`Reply::list_cut`].
pub(crate) fn put_list<T>(
    members: &mut Map<String, Value>,
    key: &str,
    budget: usize,
    entries: impl ExactSizeIterator<Item = T>,
    show: impl Fn(&T) -> Value,
) {
    let mut list = Reply::new();
    list.list_cut(key, budget, entries, show);
    members.extend(list.into_members());
}

/// Text from the design as an entry of a list.
pub(crate) fn text(text: &str) -> Value {
    let mut members = Map::new();
    put_text(&mut members, "text", text);
    if members.len() == 1 { members.remove("text").unwrap_or_default() } else { Value::Object(members) }
}

/// Text from the design as one member, or cut, with a second member that says how long it is.
pub(crate) fn put_text(members: &mut Map<String, Value>, key: &str, text: &str) {
    let cut: String = text.chars().take(MAX_TEXT_CHARS).collect();
    if cut.len() < text.len() {
        members.insert(format!("{key}_cut_from_chars"), json!(text.chars().count()));
    }
    members.insert(key.to_owned(), Value::String(cut));
}

/// A whole number. One that a client reading numbers as floating point could round is sent as text.
pub(crate) fn whole(value: i128) -> Value {
    match i64::try_from(value) {
        Ok(value) if value.unsigned_abs() <= MAX_EXACT.unsigned_abs() => json!(value),
        _ => json!(value.to_string()),
    }
}

pub(crate) fn point(point: Point) -> Value {
    json!([whole(point.x.into()), whole(point.y.into())])
}

pub(crate) fn points(points: &[Point]) -> Value {
    points.iter().copied().map(point).collect()
}

pub(crate) fn rect(rect: &Rect) -> Value {
    json!({"min_nm": point(rect.min), "max_nm": point(rect.max)})
}

pub(crate) fn path_end(end: PathEnd) -> Value {
    match end {
        PathEnd::Flush => json!("flush"),
        PathEnd::HalfWidth => json!("half_width"),
        PathEnd::Round => json!("round"),
        PathEnd::Extended { begin, end } => json!({"begin_extension_nm": whole(begin.into()), "end_extension_nm": whole(end.into())}),
    }
}

/// The points of an outline that has them.
pub(crate) fn outline(geometry: &Geometry) -> &[Point] {
    match geometry {
        Geometry::Polygon(polygon) => &polygon.points,
        Geometry::Path(path) => &path.points,
        Geometry::Rect(_) | Geometry::Label { .. } => &[],
    }
}

/// The bounds of a geometry. A wire's need its outline, and checking that takes quadratic time in its
/// points, so a wire of more than `max_points` is refused.
pub(crate) fn bounds_within(geometry: &Geometry, max_points: usize) -> Result<Rect> {
    match geometry {
        Geometry::Path(path) if path.points.len() > max_points => {
            Err(Refusal::unsupported("mcp::bounds", format!("the bounds of a path of more than {max_points} points are not computed here")))
        }
        _ => geometry.bounding_box(),
    }
}

/// A shape, with its geometry in the form that the editing tools take. An outline of many points is
/// left out, and `geometry_omitted` says how many it has. Bounds that cannot be computed, or not for
/// up to `max_points`, are replaced by the reason in `bounds_unknown`.
pub(crate) fn shape(shape: &Shape, max_points: usize) -> Value {
    let mut entry = Map::new();
    entry.insert("shape_id".into(), json!(shape.id.0));
    entry.insert("layer_id".into(), json!(shape.layer.0));
    if let Some(net) = shape.net {
        entry.insert("net_id".into(), json!(net.0));
    }
    match bounds_within(&shape.geometry, max_points) {
        Ok(bounds) => entry.insert("bounds".into(), rect(&bounds)),
        Err(refusal) => entry.insert("bounds_unknown".into(), json!(refusal.to_string())),
    };
    let mut members = Map::new();
    let kind = match &shape.geometry {
        Geometry::Rect(Rect { min, max }) => {
            members.insert("min_nm".into(), point(*min));
            members.insert("max_nm".into(), point(*max));
            "rect"
        }
        Geometry::Polygon(_) => "polygon",
        Geometry::Path(path) => {
            members.insert("width_nm".into(), whole(path.width.into()));
            members.insert("end".into(), path_end(path.end));
            "path"
        }
        Geometry::Label { at, text } => {
            members.insert("at_nm".into(), point(*at));
            put_text(&mut members, "text", text);
            "label"
        }
    };
    let outline = outline(&shape.geometry);
    let long = outline.len() > MAX_LISTED_POINTS;
    if long {
        members.insert("point_count".into(), json!(outline.len()));
    } else if !outline.is_empty() {
        members.insert("points_nm".into(), points(outline));
    }
    entry.insert(if long { "geometry_omitted" } else { "geometry" }.into(), json!({ kind: members }));
    Value::Object(entry)
}
