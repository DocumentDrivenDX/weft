// SPDX-License-Identifier: MIT OR Apache-2.0
//! Exact cells, operation admission and value checks (CONTRACT-020 sections
//! 3.1 to 3.3 and 8.1).
//!
//! A cell is a closed JSON object (`{"kind":K,"text":T}`, boolean, null,
//! sequence, map, localTimestamp). Cells stay `serde_json::Value`; equality is
//! equality of canonical JSON text, which matches Python dataclass equality.

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// A native payload or input that does not have the exact expected shape. The
/// Python reference raises for these; the operation reports
/// `error`/`execution_obligation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed(pub(crate) &'static str);

pub const TEXT_KINDS: [&str; 6] = [
    "string",
    "integer",
    "decimal",
    "binary",
    "timestamp",
    "date",
];

pub fn kind(cell: &Value) -> Option<&str> {
    cell.get("kind").and_then(Value::as_str)
}

fn members(object: &Map<String, Value>, expected: &[&str]) -> bool {
    object.len() == expected.len() && expected.iter().all(|name| object.contains_key(*name))
}

pub fn string_cell(text: &str) -> Value {
    json!({"kind": "string", "text": text})
}

/// The text of a `string` cell.
pub fn string_text(cell: &Value) -> Option<&str> {
    match (kind(cell), cell.get("text").and_then(Value::as_str)) {
        (Some("string"), Some(text)) => Some(text),
        _ => None,
    }
}

/// Section 3.1 admission: a closed exact cell.
pub fn admit_cell(cell: &Value) -> bool {
    let Some(object) = cell.as_object() else {
        return false;
    };
    match kind(cell) {
        Some("null") => members(object, &["kind"]),
        Some("boolean") => members(object, &["kind", "value"]) && object["value"].is_boolean(),
        Some("sequence") => {
            members(object, &["kind", "items"])
                && object["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().all(admit_cell))
        }
        Some("map") => {
            members(object, &["kind", "entries"])
                && object["entries"].as_array().is_some_and(|entries| {
                    entries.iter().all(|entry| {
                        entry.as_object().is_some_and(|e| {
                            members(e, &["key", "value"])
                                && e["key"].is_string()
                                && admit_cell(&e["value"])
                        })
                    })
                })
        }
        Some(other) if TEXT_KINDS.contains(&other) || other == "localTimestamp" => {
            members(object, &["kind", "text"]) && object["text"].is_string()
        }
        _ => false,
    }
}

/// Cell equality: canonical JSON text.
pub fn cells_equal(a: &Value, b: &Value) -> bool {
    weft_core::mutation::canonical(a) == weft_core::mutation::canonical(b)
}

/// `LocalTimestampValue` text: `YYYY-MM-DDTHH:MM:SS.ffffff`, a Gregorian date
/// and a valid clock time (Truss `validate_local_timestamp_text`).
pub fn valid_local_timestamp(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() != 26 {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(u8::is_ascii_digit);
    let shape = digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
        && b[10] == b'T'
        && digits(11..13)
        && b[13] == b':'
        && digits(14..16)
        && b[16] == b':'
        && digits(17..19)
        && b[19] == b'.'
        && digits(20..26);
    if !shape {
        return false;
    }
    let number = |range: std::ops::Range<usize>| text[range].parse::<u32>().unwrap_or(u32::MAX);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + u32::from(leap),
        _ => return false,
    };
    year >= 1
        && (1..=days).contains(&day)
        && number(11..13) <= 23
        && number(14..16) <= 59
        && number(17..19) <= 59
}

/// Stored and retained cells (`_cell`): edge-row props, history values and
/// asserted-origin values. Extra members are ignored, as in the reference.
pub fn decode_stored_cell(cell: &Value) -> Result<Value, Malformed> {
    const BAD: Malformed = Malformed("Exact retained cell required");
    let object = cell.as_object().ok_or(BAD)?;
    match kind(cell).ok_or(BAD)? {
        "null" => Ok(json!({"kind": "null"})),
        "boolean" => match object.get("value") {
            Some(Value::Bool(value)) => Ok(json!({"kind": "boolean", "value": value})),
            _ => Err(BAD),
        },
        "sequence" => {
            let items = object.get("items").and_then(Value::as_array).ok_or(BAD)?;
            Ok(
                json!({"kind": "sequence", "items": items.iter().map(decode_stored_cell).collect::<Result<Vec<_>, _>>()?}),
            )
        }
        "map" => {
            let entries = object.get("entries").and_then(Value::as_array).ok_or(BAD)?;
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                let key = entry.get("key").and_then(Value::as_str).ok_or(BAD)?;
                out.push(json!({"key": key, "value": decode_stored_cell(entry.get("value").ok_or(BAD)?)?}));
            }
            Ok(json!({"kind": "map", "entries": out}))
        }
        "localTimestamp" => {
            let text = object.get("text").and_then(Value::as_str).ok_or(BAD)?;
            if !valid_local_timestamp(text) {
                return Err(BAD);
            }
            Ok(json!({"kind": "localTimestamp", "text": text}))
        }
        scalar if TEXT_KINDS.contains(&scalar) => {
            let text = object.get("text").and_then(Value::as_str).ok_or(BAD)?;
            Ok(json!({"kind": scalar, "text": text}))
        }
        _ => Err(BAD),
    }
}

/// Flat object-read cells (`logical_object_cell(local=False)` then `_exact`).
pub fn decode_flat_cell(cell: &Value) -> Result<Value, Malformed> {
    match cell {
        Value::String(text) => Ok(string_cell(text)),
        Value::Bool(value) => Ok(json!({"kind": "boolean", "value": value})),
        Value::Null => Ok(json!({"kind": "null"})),
        Value::Object(_) => {
            if kind(cell) == Some("localTimestamp") {
                return Err(Malformed(
                    "Local output requires explicit temporal provider",
                ));
            }
            exact_closed(cell)
        }
        _ => Err(Malformed("Admitted direct object primitive required")),
    }
}

fn exact_closed(cell: &Value) -> Result<Value, Malformed> {
    const BAD: Malformed = Malformed("Exact native cell required");
    let object = cell.as_object().ok_or(BAD)?;
    match kind(cell) {
        Some("null") if members(object, &["kind"]) => Ok(json!({"kind": "null"})),
        Some("boolean") if members(object, &["kind", "value"]) && object["value"].is_boolean() => {
            Ok(cell.clone())
        }
        Some("sequence") if members(object, &["kind", "items"]) => {
            let items = object["items"].as_array().ok_or(BAD)?;
            Ok(
                json!({"kind": "sequence", "items": items.iter().map(exact_closed).collect::<Result<Vec<_>, _>>()?}),
            )
        }
        Some("map") if members(object, &["kind", "entries"]) => {
            let entries = object["entries"].as_array().ok_or(BAD)?;
            let mut out = Vec::with_capacity(entries.len());
            for entry in entries {
                let key = entry.get("key").and_then(Value::as_str).ok_or(BAD)?;
                out.push(
                    json!({"key": key, "value": exact_closed(entry.get("value").ok_or(BAD)?)?}),
                );
            }
            Ok(json!({"kind": "map", "entries": out}))
        }
        Some(scalar)
            if TEXT_KINDS.contains(&scalar)
                && members(object, &["kind", "text"])
                && object["text"].is_string() =>
        {
            Ok(cell.clone())
        }
        _ => Err(BAD),
    }
}

/// What the reader catalog declares for a property.
#[derive(Debug, Clone, Copy, Default)]
pub struct Declared<'a> {
    pub scalar_type: Option<&'a str>,
    pub cardinality: Option<&'a str>,
    pub nullability: Option<&'a str>,
}

/// `_declared_kind`: an integer given for a decimal field is sent as the same
/// exact decimal, the kind the engine stores.
pub fn declared_kind(declared: Option<&Declared<'_>>, cell: &Value) -> Value {
    if let Some(d) = declared {
        if d.scalar_type == Some("decimal")
            && d.cardinality == Some("one")
            && kind(cell) == Some("integer")
        {
            return json!({"kind": "decimal", "text": cell["text"]});
        }
    }
    cell.clone()
}

/// `_value_problem`: a local check that names the field; the engine still
/// validates every value.
pub fn value_problem(declared: Option<&Declared<'_>>, cell: &Value) -> Option<String> {
    let Some(d) = declared else {
        return Some("undeclared field".into());
    };
    if kind(cell) == Some("null") {
        return if d.nullability == Some("nullable") {
            None
        } else {
            Some("null not allowed".into())
        };
    }
    let scalar = d.scalar_type?;
    let allowed: &[&str] = match scalar {
        "string" => &["string"],
        "integer" => &["integer"],
        "decimal" => &["decimal", "integer"],
        "boolean" => &["boolean"],
        "timestamp" => &["timestamp"],
        "date" => &["date"],
        "binary" => &["binary"],
        _ => return None,
    };
    if d.cardinality != Some("one") {
        return None;
    }
    if allowed.contains(&kind(cell).unwrap_or("")) {
        None
    } else {
        Some(format!("expected {scalar}"))
    }
}

// -- operations (section 8.1) ----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeType {
    pub document_id: String,
    pub module_id: String,
    pub record_id: String,
}

impl NodeType {
    pub fn from_json(value: &Value) -> Option<NodeType> {
        let o = value.as_object()?;
        if !members(o, &["document_id", "module_id", "record_id"]) {
            return None;
        }
        Some(NodeType {
            document_id: o["document_id"].as_str()?.to_string(),
            module_id: o["module_id"].as_str()?.to_string(),
            record_id: o["record_id"].as_str()?.to_string(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({"document_id": self.document_id, "module_id": self.module_id, "record_id": self.record_id})
    }

    pub fn triple(&self) -> [&str; 3] {
        [&self.document_id, &self.module_id, &self.record_id]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeType {
    pub document_id: String,
    pub module_id: String,
    pub relationship_id: String,
}

impl EdgeType {
    pub fn from_json(value: &Value) -> Option<EdgeType> {
        let o = value.as_object()?;
        if !members(o, &["document_id", "module_id", "relationship_id"]) {
            return None;
        }
        Some(EdgeType {
            document_id: o["document_id"].as_str()?.to_string(),
            module_id: o["module_id"].as_str()?.to_string(),
            relationship_id: o["relationship_id"].as_str()?.to_string(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({"document_id": self.document_id, "module_id": self.module_id, "relationship_id": self.relationship_id})
    }
}

/// A key: a non-empty-or-empty array of admitted cells.
pub fn admit_key(value: &Value) -> Option<Vec<Value>> {
    let items = value.as_array()?;
    items.iter().all(admit_cell).then(|| items.clone())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expected {
    Any,
    Absent,
    /// A live version, at least 1.
    Version(u128),
}

impl Expected {
    pub fn from_json(value: &Value) -> Option<Expected> {
        let o = value.as_object()?;
        match o.get("state")?.as_str()? {
            "any" if o.len() == 1 => Some(Expected::Any),
            "absent" if o.len() == 1 => Some(Expected::Absent),
            "version" if members(o, &["state", "version"]) => {
                let version = parse_decimal(o["version"].as_str()?)?;
                (version >= 1).then_some(Expected::Version(version))
            }
            _ => None,
        }
    }
}

/// A canonical decimal string (`0|[1-9][0-9]*`) as an integer.
pub fn parse_decimal(text: &str) -> Option<u128> {
    let canonical = text == "0"
        || (text.starts_with(|c: char| ('1'..='9').contains(&c))
            && text.bytes().all(|b| b.is_ascii_digit()));
    if canonical {
        text.parse().ok()
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRef {
    pub node_type: NodeType,
    pub key: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    PutObject,
    PutEdge,
    DeleteObject,
    DeleteEdge,
}

impl Kind {
    pub fn name(&self) -> &'static str {
        match self {
            Kind::PutObject => "put_object",
            Kind::PutEdge => "put_edge",
            Kind::DeleteObject => "delete_object",
            Kind::DeleteEdge => "delete_edge",
        }
    }
}

/// One admitted graph operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub kind: Kind,
    /// Present for object operations.
    pub node_type: Option<NodeType>,
    /// Present for edge operations.
    pub edge_type: Option<EdgeType>,
    pub key: Vec<Value>,
    pub expected: Expected,
    /// Caller order; puts only.
    pub values: Vec<(String, Value)>,
    pub source: Option<NodeRef>,
    pub target: Option<NodeRef>,
}

fn admit_node_ref(value: &Value) -> Option<NodeRef> {
    let o = value.as_object()?;
    if !members(o, &["type", "key"]) {
        return None;
    }
    Some(NodeRef {
        node_type: NodeType::from_json(&o["type"])?,
        key: admit_key(&o["key"])?,
    })
}

fn admit_values(value: &Value) -> Option<Vec<(String, Value)>> {
    let items = value.as_array()?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let pair = item.as_array()?;
        if pair.len() != 2 {
            return None;
        }
        let name = pair[0].as_str()?;
        if name.is_empty() || !seen.insert(name.to_string()) || !admit_cell(&pair[1]) {
            return None;
        }
        out.push((name.to_string(), pair[1].clone()));
    }
    Some(out)
}

/// One operation of section 8.1, or `None` when it is not exactly one of the
/// four shapes.
pub fn admit_operation(value: &Value) -> Option<Operation> {
    let o = value.as_object()?;
    let kind = match o.get("operation")?.as_str()? {
        "put_object" => Kind::PutObject,
        "put_edge" => Kind::PutEdge,
        "delete_object" => Kind::DeleteObject,
        "delete_edge" => Kind::DeleteEdge,
        _ => return None,
    };
    let expected_members: &[&str] = match kind {
        Kind::PutObject => &["operation", "type", "key", "values", "expected"],
        Kind::PutEdge => &[
            "operation",
            "type",
            "key",
            "source",
            "target",
            "values",
            "expected",
        ],
        Kind::DeleteObject | Kind::DeleteEdge => &["operation", "type", "key", "expected"],
    };
    if !members(o, expected_members) {
        return None;
    }
    let (node_type, edge_type) = match kind {
        Kind::PutObject | Kind::DeleteObject => (Some(NodeType::from_json(&o["type"])?), None),
        Kind::PutEdge | Kind::DeleteEdge => (None, Some(EdgeType::from_json(&o["type"])?)),
    };
    let key = admit_key(&o["key"])?;
    let expected = Expected::from_json(&o["expected"])?;
    let values = match kind {
        Kind::PutObject | Kind::PutEdge => admit_values(&o["values"])?,
        _ => Vec::new(),
    };
    let (source, target) = if kind == Kind::PutEdge {
        (
            Some(admit_node_ref(&o["source"])?),
            Some(admit_node_ref(&o["target"])?),
        )
    } else {
        (None, None)
    };
    Some(Operation {
        kind,
        node_type,
        edge_type,
        key,
        expected,
        values,
        source,
        target,
    })
}

/// Section 8.1 steps 1 and 2: `Err` carries the refusal message
/// (`operations` or `operation shape`).
pub fn admit_operations(value: &Value) -> Result<Vec<Operation>, &'static str> {
    let items = value
        .as_array()
        .filter(|items| (1..=1024).contains(&items.len()))
        .ok_or("operations")?;
    items
        .iter()
        .map(|item| admit_operation(item).ok_or("operation shape"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d<'a>(scalar: &'a str, cardinality: &'a str, nullability: &'a str) -> Declared<'a> {
        Declared {
            scalar_type: Some(scalar),
            cardinality: Some(cardinality),
            nullability: Some(nullability),
        }
    }

    #[test]
    fn admits_every_kind_and_refuses_open_or_wrong_shapes() {
        for good in [
            json!({"kind": "string", "text": "a"}),
            json!({"kind": "integer", "text": "5"}),
            json!({"kind": "decimal", "text": "x"}),
            json!({"kind": "binary", "text": ""}),
            json!({"kind": "timestamp", "text": "t"}),
            json!({"kind": "date", "text": "d"}),
            json!({"kind": "localTimestamp", "text": "anything"}),
            json!({"kind": "boolean", "value": true}),
            json!({"kind": "null"}),
            json!({"kind": "sequence", "items": [{"kind": "null"}, {"kind": "string", "text": "q"}]}),
            json!({"kind": "map", "entries": [{"key": "k", "value": {"kind": "boolean", "value": false}}]}),
        ] {
            assert!(admit_cell(&good), "{good}");
        }
        for bad in [
            json!("plain"),
            json!(5),
            json!(null),
            json!({"kind": "string"}),
            json!({"kind": "string", "text": 1}),
            json!({"kind": "string", "text": "a", "x": 1}),
            json!({"kind": "null", "x": 1}),
            json!({"kind": "boolean", "value": "true"}),
            json!({"kind": "boolean"}),
            json!({"kind": "sequence", "items": [1]}),
            json!({"kind": "sequence"}),
            json!({"kind": "map", "entries": [{"key": 1, "value": {"kind": "null"}}]}),
            json!({"kind": "map", "entries": [{"key": "k"}]}),
            json!({"kind": "map", "entries": [{"key": "k", "value": {"kind": "null"}, "x": 1}]}),
            json!({"kind": "record", "text": "x"}),
            json!({"text": "x"}),
        ] {
            assert!(!admit_cell(&bad), "{bad}");
        }
    }

    #[test]
    fn stored_cells_follow_the_reference_decoder() {
        let seq = json!({"kind": "sequence", "items": [{"kind": "null", "ignored": 1}, {"kind": "integer", "text": "1", "x": 2}]});
        assert_eq!(
            decode_stored_cell(&seq).unwrap(),
            json!({"kind": "sequence", "items": [{"kind": "null"}, {"kind": "integer", "text": "1"}]})
        );
        let lt = json!({"kind": "localTimestamp", "text": "2026-12-08T10:11:12.123456"});
        assert_eq!(decode_stored_cell(&lt).unwrap(), lt);
        for bad in [
            json!(null),
            json!("x"),
            json!({"text": "x"}),
            json!({"kind": "boolean"}),
            json!({"kind": "boolean", "value": 1}),
            json!({"kind": "sequence", "items": {}}),
            json!({"kind": "map", "entries": [{"key": 1, "value": {"kind": "null"}}]}),
            json!({"kind": "localTimestamp", "text": "2026-02-30T10:11:12.123456"}),
            json!({"kind": "localTimestamp", "text": "2026-12-08T24:00:00.000000"}),
            json!({"kind": "localTimestamp", "text": "2026-12-08T10:11:12"}),
            json!({"kind": "string"}),
            json!({"kind": "nope", "text": "x"}),
        ] {
            assert!(decode_stored_cell(&bad).is_err(), "{bad}");
        }
        assert!(valid_local_timestamp("2024-02-29T23:59:59.999999"));
        assert!(!valid_local_timestamp("2023-02-29T00:00:00.000000"));
        assert!(!valid_local_timestamp("0000-01-01T00:00:00.000000"));
    }

    #[test]
    fn flat_cells_follow_the_reference_decoder() {
        assert_eq!(decode_flat_cell(&json!("a")).unwrap(), string_cell("a"));
        assert_eq!(
            decode_flat_cell(&json!(true)).unwrap(),
            json!({"kind": "boolean", "value": true})
        );
        assert_eq!(
            decode_flat_cell(&json!(null)).unwrap(),
            json!({"kind": "null"})
        );
        let nested = json!({"kind": "map", "entries": [{"key": "k", "value": {"kind": "sequence", "items": [{"kind": "date", "text": "2026-01-02"}]}}]});
        assert_eq!(decode_flat_cell(&nested).unwrap(), nested);
        for bad in [
            json!(5),
            json!([1]),
            json!({"kind": "localTimestamp", "text": "2026-12-08T10:11:12.123456"}),
            json!({"kind": "null", "x": 1}),
            json!({"kind": "string", "text": "a", "x": 1}),
            json!({"kind": "boolean", "value": "t"}),
            json!({"kind": "sequence", "items": [5]}),
            json!({"kind": "bogus", "text": "a"}),
            // Nested localTimestamp is not one of the six scalar kinds.
            json!({"kind": "sequence", "items": [{"kind": "localTimestamp", "text": "2026-12-08T10:11:12.123456"}]}),
        ] {
            assert!(decode_flat_cell(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn coercion_table() {
        let int = json!({"kind": "integer", "text": "7"});
        let dec_one = d("decimal", "one", "required");
        assert_eq!(
            declared_kind(Some(&dec_one), &int),
            json!({"kind": "decimal", "text": "7"})
        );
        assert_eq!(
            declared_kind(Some(&d("decimal", "array", "required")), &int),
            int
        );
        assert_eq!(
            declared_kind(Some(&d("integer", "one", "required")), &int),
            int
        );
        assert_eq!(declared_kind(None, &int), int);
        let dec = json!({"kind": "decimal", "text": "7"});
        assert_eq!(declared_kind(Some(&dec_one), &dec), dec);
    }

    #[test]
    fn value_problem_table() {
        let s = json!({"kind": "string", "text": "a"});
        let i = json!({"kind": "integer", "text": "1"});
        let dec = json!({"kind": "decimal", "text": "1"});
        let b = json!({"kind": "boolean", "value": true});
        let n = json!({"kind": "null"});
        let seq = json!({"kind": "sequence", "items": []});
        assert_eq!(value_problem(None, &s).as_deref(), Some("undeclared field"));
        assert_eq!(value_problem(None, &n).as_deref(), Some("undeclared field"));
        assert_eq!(
            value_problem(Some(&d("string", "one", "nullable")), &n),
            None
        );
        assert_eq!(
            value_problem(Some(&d("string", "one", "required")), &n).as_deref(),
            Some("null not allowed")
        );
        assert_eq!(
            value_problem(Some(&d("string", "one", "required")), &s),
            None
        );
        assert_eq!(
            value_problem(Some(&d("string", "one", "required")), &i).as_deref(),
            Some("expected string")
        );
        assert_eq!(
            value_problem(Some(&d("integer", "one", "required")), &dec).as_deref(),
            Some("expected integer")
        );
        assert_eq!(
            value_problem(Some(&d("decimal", "one", "required")), &i),
            None
        );
        assert_eq!(
            value_problem(Some(&d("decimal", "one", "required")), &dec),
            None
        );
        assert_eq!(
            value_problem(Some(&d("decimal", "one", "required")), &s).as_deref(),
            Some("expected decimal")
        );
        assert_eq!(
            value_problem(Some(&d("boolean", "one", "required")), &b),
            None
        );
        assert_eq!(
            value_problem(Some(&d("boolean", "one", "required")), &s).as_deref(),
            Some("expected boolean")
        );
        assert_eq!(
            value_problem(Some(&d("timestamp", "one", "required")), &s).as_deref(),
            Some("expected timestamp")
        );
        assert_eq!(
            value_problem(Some(&d("date", "one", "required")), &s).as_deref(),
            Some("expected date")
        );
        assert_eq!(
            value_problem(Some(&d("binary", "one", "required")), &s).as_deref(),
            Some("expected binary")
        );
        // Other scalar types and cardinalities are not checked locally.
        assert_eq!(
            value_problem(Some(&d("string", "array", "required")), &i),
            None
        );
        assert_eq!(
            value_problem(Some(&d("record", "one", "required")), &i),
            None
        );
        assert_eq!(
            value_problem(Some(&d("string", "array", "required")), &seq),
            None
        );
        assert_eq!(
            value_problem(Some(&d("localTimestamp", "one", "required")), &s),
            None
        );
        // A declared property missing its scalar type is unchecked.
        assert_eq!(value_problem(Some(&Declared::default()), &s), None);
    }

    fn put_object() -> Value {
        json!({"operation": "put_object", "type": {"document_id": "d", "module_id": "m", "record_id": "R"},
               "key": [{"kind": "string", "text": "k"}], "values": [["a", {"kind": "null"}]], "expected": {"state": "any"}})
    }

    #[test]
    fn operation_admission() {
        let op = admit_operation(&put_object()).unwrap();
        assert_eq!(op.kind, Kind::PutObject);
        assert_eq!(op.values.len(), 1);
        let edge = json!({"operation": "put_edge", "type": {"document_id": "d", "module_id": "m", "relationship_id": "L"},
            "key": [], "source": {"type": {"document_id": "d", "module_id": "m", "record_id": "R"}, "key": []},
            "target": {"type": {"document_id": "d", "module_id": "m", "record_id": "R"}, "key": []},
            "values": [], "expected": {"state": "version", "version": "3"}});
        assert_eq!(
            admit_operation(&edge).unwrap().expected,
            Expected::Version(3)
        );
        let delete = json!({"operation": "delete_edge", "type": {"document_id": "d", "module_id": "m", "relationship_id": "L"},
            "key": [{"kind": "string", "text": "k"}], "expected": {"state": "absent"}});
        assert_eq!(admit_operation(&delete).unwrap().kind, Kind::DeleteEdge);

        let mut cases: Vec<Value> = Vec::new();
        let mut extra = put_object();
        extra["x"] = json!(1);
        cases.push(extra);
        let mut missing = put_object();
        missing.as_object_mut().unwrap().remove("values");
        cases.push(missing);
        let mut wrong_type = put_object();
        wrong_type["type"] = json!({"document_id": "d", "module_id": "m", "relationship_id": "L"});
        cases.push(wrong_type);
        for values in [
            json!([["", {"kind": "null"}]]),
            json!([["a", {"kind": "null"}], ["a", {"kind": "null"}]]),
            json!([["a"]]),
            json!([[1, {"kind": "null"}]]),
            json!([["a", 5]]),
            json!({}),
        ] {
            let mut v = put_object();
            v["values"] = values;
            cases.push(v);
        }
        for expected in [
            json!({"state": "version", "version": "0"}),
            json!({"state": "version", "version": "01"}),
            json!({"state": "version", "version": 3}),
            json!({"state": "version"}),
            json!({"state": "any", "version": "1"}),
            json!({"state": "later"}),
            json!("any"),
        ] {
            let mut v = put_object();
            v["expected"] = expected;
            cases.push(v);
        }
        let mut bad_key = put_object();
        bad_key["key"] = json!(["plain"]);
        cases.push(bad_key);
        let mut unknown = put_object();
        unknown["operation"] = json!("rename");
        cases.push(unknown);
        for case in cases {
            assert!(admit_operation(&case).is_none(), "{case}");
        }
        // Section 8.1 steps 1 and 2.
        assert_eq!(admit_operations(&json!([])), Err("operations"));
        assert_eq!(admit_operations(&json!({})), Err("operations"));
        assert_eq!(
            admit_operations(&Value::Array(vec![put_object(); 1025])),
            Err("operations")
        );
        assert_eq!(
            admit_operations(&Value::Array(vec![put_object(); 1024]))
                .unwrap()
                .len(),
            1024
        );
        assert_eq!(
            admit_operations(&json!([put_object(), {"operation": "put_object"}])),
            Err("operation shape")
        );
    }
}
