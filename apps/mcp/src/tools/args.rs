//! What tools take: the pieces of their input schemas, and reading the arguments that match them.
//!
//! The server checks a call against its schema first, so a refusal from [`Args`] means that a schema
//! and its reader disagree. Coordinates are read in the range that every JSON client keeps exactly.

use serde_json::{Map, Value, json};
use siliconcraft_engine::{Geometry, LayerId, Refusal, Result, ShapeId};
use siliconcraft_geometry::{Path, PathEnd, Point, Polygon, Rect, Rotation, Transform};

use crate::protocol::{MAX_EXACT, NAME_PATTERN, exact_integer, object};

/// Most points in a shape that a tool accepts: as many as one GDSII record holds.
pub(crate) const MAX_POINTS: usize = 8191;
/// Most shapes one call selects.
const MAX_SELECTED: usize = 500;
/// Most entries on a page, and how many there are when the call does not say.
const MAX_PAGE: usize = 500;
const DEFAULT_PAGE: usize = 100;

/// The properties of `base` and those of `extra`.
pub(crate) fn with(base: Value, extra: Value) -> Value {
    match (base, extra) {
        (Value::Object(mut base), Value::Object(extra)) => {
            base.extend(extra);
            Value::Object(base)
        }
        (base, _) => base,
    }
}

fn whole(min: i64, max: i64, description: &str) -> Value {
    let schema = json!({"type": "integer", "minimum": min, "maximum": max});
    if description.is_empty() { schema } else { with(schema, json!({"description": description})) }
}

pub(crate) fn id(description: &str) -> Value {
    whole(0, MAX_EXACT, description)
}

pub(crate) fn layer(description: &str) -> Value {
    whole(0, i64::from(u32::MAX), description)
}

pub(crate) fn count(description: &str) -> Value {
    whole(1, i64::from(u32::MAX), description)
}

pub(crate) fn number_16_bit() -> Value {
    whole(0, i64::from(u16::MAX), "")
}

pub(crate) fn text(min: usize, max: usize, description: &str) -> Value {
    let schema = json!({"type": "string", "minLength": min, "maxLength": max});
    if description.is_empty() { schema } else { with(schema, json!({"description": description})) }
}

/// A name for the design database: no spaces around it.
pub(crate) fn name() -> Value {
    json!({"type": "string", "minLength": 1, "maxLength": 255, "pattern": NAME_PATTERN})
}

pub(crate) fn choice(options: &[&str], description: &str) -> Value {
    let schema = json!({"type": "string", "enum": options});
    if description.is_empty() { schema } else { with(schema, json!({"description": description})) }
}

fn coordinate() -> Value {
    whole(-MAX_EXACT, MAX_EXACT, "")
}

pub(crate) fn point(description: &str) -> Value {
    let schema = json!({"type": "array", "items": coordinate(), "minItems": 2, "maxItems": 2});
    if description.is_empty() { schema } else { with(schema, json!({"description": description})) }
}

pub(crate) fn rect() -> Value {
    object(json!({"min_nm": point("Lower left [x, y]"), "max_nm": point("Upper right [x, y]")}), &["min_nm", "max_nm"])
}

fn points(min: usize) -> Value {
    json!({"type": "array", "items": point(""), "minItems": min, "maxItems": MAX_POINTS})
}

pub(crate) fn geometry() -> Value {
    let extended = object(json!({"begin_extension_nm": coordinate(), "end_extension_nm": coordinate()}), &["begin_extension_nm", "end_extension_nm"]);
    let end = json!({"anyOf": [choice(&["flush", "half_width", "round"], ""), extended]});
    let mut schema = object(
        json!({
            "rect": rect(),
            "polygon": object(json!({"points_nm": points(3)}), &["points_nm"]),
            "path": object(json!({"points_nm": points(1), "width_nm": whole(0, MAX_EXACT, ""), "end": end}), &["points_nm", "width_nm", "end"]),
            "label": object(json!({"at_nm": point(""), "text": text(1, 512, "")}), &["at_nm", "text"]),
        }),
        &[],
    );
    schema["minProperties"] = json!(1);
    schema["maxProperties"] = json!(1);
    schema["description"] = json!("Exactly one kind. A polygon closes itself. A path is a wire: a centreline with a width.");
    schema
}

/// Where a cell is placed. A new placement may leave out the rotation and the mirror.
pub(crate) fn placement() -> Value {
    with(json!({"offset_nm": point("Where the cell's origin goes, [x, y]")}), orientation())
}

pub(crate) fn orientation() -> Value {
    json!({
        "rotation_deg": {"type": "integer", "enum": [0, 90, 180, 270], "description": "Counter-clockwise, after mirroring"},
        "mirror_x": flag("Mirror about the x axis first"),
    })
}

pub(crate) fn flag(description: &str) -> Value {
    json!({"type": "boolean", "description": description})
}

pub(crate) fn shape_ids() -> Value {
    json!({"type": "array", "items": id(""), "minItems": 1, "maxItems": MAX_SELECTED})
}

fn page_limit() -> Value {
    whole(1, MAX_PAGE as i64, "Most entries to return. Default 100. A page can hold fewer.")
}

/// A list that continues after an ID.
pub(crate) fn paged_by_id(properties: Value) -> Value {
    with(properties, json!({"after_id": id("Continue here: the `next_after_id` of the page before"), "limit": page_limit()}))
}

/// A list that continues at a position.
pub(crate) fn paged_by_position(properties: Value) -> Value {
    with(properties, json!({"first": id("Continue here: the `next_first` of the page before"), "limit": page_limit()}))
}

/// A text that continues at a character.
pub(crate) fn paged_text(properties: Value) -> Value {
    with(properties, json!({"first": id("Continue here: the `next_first` of the page before")}))
}

/// Arguments that match the schema of the tool they are for.
#[derive(Clone, Copy)]
pub(crate) struct Args<'a>(pub &'a Map<String, Value>);

impl<'a> Args<'a> {
    pub fn find(self, key: &str) -> Option<&'a Value> {
        self.0.get(key)
    }

    fn read<T>(self, key: &str, read: impl FnOnce(&'a Value) -> Option<T>) -> Result<T> {
        self.find(key).and_then(read).ok_or_else(|| Refusal::invalid(READER, format!("`{key}` does not match its schema")))
    }

    /// The value of an argument that may be left out.
    fn read_if_given<T>(self, key: &str, read: impl FnOnce(&'a Value) -> Option<T>) -> Result<Option<T>> {
        self.find(key).map(|_| self.read(key, read)).transpose()
    }

    pub fn id(self, key: &str) -> Result<u64> {
        self.read(key, unsigned)
    }

    pub fn layer(self, key: &str) -> Result<LayerId> {
        self.read(key, unsigned).map(LayerId)
    }

    pub fn layer_if_given(self, key: &str) -> Result<Option<LayerId>> {
        Ok(self.read_if_given(key, unsigned)?.map(LayerId))
    }

    pub fn small<T: TryFrom<u64>>(self, key: &str) -> Result<T> {
        self.read(key, unsigned)
    }

    pub fn text(self, key: &str) -> Result<&'a str> {
        self.read(key, Value::as_str)
    }

    pub fn text_if_given(self, key: &str) -> Result<Option<&'a str>> {
        self.read_if_given(key, Value::as_str)
    }

    pub fn list(self, key: &str) -> Result<&'a [Value]> {
        self.read(key, |value| value.as_array().map(Vec::as_slice))
    }

    pub fn object(self, key: &str) -> Result<Args<'a>> {
        self.read(key, Value::as_object).map(Args)
    }

    fn coordinate(self, key: &str) -> Result<i64> {
        self.read(key, exact_integer)
    }

    pub fn point(self, key: &str) -> Result<Point> {
        self.read(key, as_point)
    }

    pub fn point_if_given(self, key: &str) -> Result<Option<Point>> {
        self.read_if_given(key, as_point)
    }

    fn points(self, key: &str) -> Result<Vec<Point>> {
        self.read(key, |value| value.as_array()?.iter().map(as_point).collect())
    }

    pub fn shape_ids(self) -> Result<Vec<ShapeId>> {
        self.read("shape_ids", |value| value.as_array()?.iter().map(|id| unsigned(id).map(ShapeId)).collect())
    }

    pub fn rect(self, key: &str) -> Result<Rect> {
        let rect = self.object(key)?;
        Ok(Rect { min: rect.point("min_nm")?, max: rect.point("max_nm")? })
    }

    /// The one kind of geometry in the `geometry` argument.
    pub fn geometry(self) -> Result<Geometry> {
        let geometry = self.object("geometry")?;
        if geometry.find("rect").is_some() {
            return Ok(Geometry::Rect(geometry.rect("rect")?));
        }
        if geometry.find("polygon").is_some() {
            return Ok(Geometry::Polygon(Polygon { points: geometry.object("polygon")?.points("points_nm")? }));
        }
        if geometry.find("label").is_some() {
            let label = geometry.object("label")?;
            return Ok(Geometry::Label { at: label.point("at_nm")?, text: label.text("text")?.to_owned() });
        }
        let path = geometry.object("path")?;
        let end = match path.find("end") {
            Some(Value::String(end)) if end == "flush" => PathEnd::Flush,
            Some(Value::String(end)) if end == "half_width" => PathEnd::HalfWidth,
            Some(Value::String(end)) if end == "round" => PathEnd::Round,
            _ => {
                let end = path.object("end")?;
                PathEnd::Extended { begin: end.coordinate("begin_extension_nm")?, end: end.coordinate("end_extension_nm")? }
            }
        };
        Ok(Geometry::Path(Path { points: path.points("points_nm")?, width: path.coordinate("width_nm")?, end }))
    }

    pub fn transform(self) -> Result<Transform> {
        self.turned(Transform { offset: self.point("offset_nm")?, ..Transform::default() })
    }

    /// `start` with the rotation and the mirroring that are given.
    pub fn turned(self, start: Transform) -> Result<Transform> {
        let quarter_turns = self.read_if_given("rotation_deg", |value| u8::try_from(exact_integer(value)? / 90).ok())?;
        Ok(Transform {
            mirror_x: self.flag("mirror_x")?.unwrap_or(start.mirror_x),
            rotation: quarter_turns.map_or(start.rotation, Rotation::from_quarter_turns),
            offset: start.offset,
        })
    }

    pub fn flag(self, key: &str) -> Result<Option<bool>> {
        self.read_if_given(key, Value::as_bool)
    }

    pub fn id_if_given(self, key: &str) -> Result<Option<u64>> {
        self.read_if_given(key, unsigned)
    }

    /// The strings of a list that may be left out.
    pub fn texts(self, key: &str) -> Result<Vec<&'a str>> {
        let texts = self.read_if_given(key, |value| value.as_array()?.iter().map(Value::as_str).collect())?;
        Ok(texts.unwrap_or_default())
    }

    pub fn limit(self) -> Result<usize> {
        Ok(self.read_if_given("limit", unsigned)?.unwrap_or(DEFAULT_PAGE))
    }

    /// The position a page starts at.
    pub fn first(self) -> Result<usize> {
        Ok(self.read_if_given("first", unsigned)?.unwrap_or_default())
    }

    /// The ID a page continues after.
    pub fn after(self) -> Result<Option<u64>> {
        self.read_if_given("after_id", unsigned)
    }
}

/// Names the reader in a refusal that no call should be able to cause.
pub(crate) const READER: &str = "mcp::Args";

fn unsigned<T: TryFrom<u64>>(value: &Value) -> Option<T> {
    T::try_from(u64::try_from(exact_integer(value)?).ok()?).ok()
}

fn as_point(value: &Value) -> Option<Point> {
    let [x, y] = value.as_array()?.as_slice() else {
        return None;
    };
    Some(Point { x: exact_integer(x)?, y: exact_integer(y)? })
}
