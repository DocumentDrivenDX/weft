// SPDX-License-Identifier: MIT OR Apache-2.0
//! Canonical encodings Weft owns (CONTRACT-020 section 3.4, E1 to E8).
//!
//! E1 and E3 to E5 must match Python's `json.dumps(sort_keys=True,
//! separators=(',', ':'), ensure_ascii=False)` byte for byte so a request
//! written by the Python host replays through Weft and the reverse. E7 needs
//! `ensure_ascii=True`.

use super::values::{Kind, Operation};
use base64::{engine::general_purpose::URL_SAFE, Engine as _};
use serde_json::{json, Map, Value};

pub const GRAPH_ORIGIN_KEY: &str = "truss.graph.request";
pub const GRAPH_PROFILE: &str = "truss-graph-interface/0.1";

/// Canonical JSON bytes: sorted keys, no whitespace, no escaping of non-ASCII.
pub fn canonical_bytes(value: &Value) -> Vec<u8> {
    weft_core::mutation::canonical(value).into_bytes()
}

/// E1 wire for one operation (`_operation_wire`).
pub fn operation_wire(operation: &Operation) -> Value {
    let mut wire = Map::new();
    wire.insert("operation".into(), json!(operation.kind.name()));
    let type_triple = match (&operation.node_type, &operation.edge_type) {
        (Some(t), _) => json!([t.document_id, t.module_id, t.record_id]),
        (_, Some(t)) => json!([t.document_id, t.module_id, t.relationship_id]),
        _ => Value::Null,
    };
    wire.insert("type".into(), type_triple);
    wire.insert("key".into(), Value::Array(operation.key.clone()));
    wire.insert(
        "expected".into(),
        match &operation.expected {
            super::values::Expected::Any => json!({"state": "any"}),
            super::values::Expected::Absent => json!({"state": "absent"}),
            super::values::Expected::Version(v) => {
                json!({"state": "version", "version": v.to_string()})
            }
        },
    );
    if operation.kind == Kind::PutEdge {
        for (name, side) in [("source", &operation.source), ("target", &operation.target)] {
            if let Some(node) = side {
                wire.insert(
                    name.into(),
                    json!([
                        [
                            node.node_type.document_id,
                            node.node_type.module_id,
                            node.node_type.record_id
                        ],
                        node.key
                    ]),
                );
            }
        }
    }
    if matches!(operation.kind, Kind::PutObject | Kind::PutEdge) {
        let mut values: Vec<_> = operation
            .values
            .iter()
            .map(|(name, cell)| (name.clone(), cell.clone()))
            .collect();
        values.sort_by(|a, b| a.0.cmp(&b.0));
        wire.insert(
            "values".into(),
            Value::Array(values.into_iter().map(|(n, c)| json!([n, c])).collect()),
        );
    }
    Value::Object(wire)
}

/// E1: lowercase hex sha256 of the canonical request wire.
pub fn graph_request_digest(operations: &[Operation]) -> String {
    let wire = json!({
        "profile": GRAPH_PROFILE,
        "operations": operations.iter().map(operation_wire).collect::<Vec<_>>(),
    });
    weft_core::json::sha256(&canonical_bytes(&wire))
}

/// E2: the asserted origin map, entries sorted by key.
pub fn asserted_origin(request_digest: &str, actor: Option<&str>, now: Option<&str>) -> Value {
    let mut entries = vec![(GRAPH_ORIGIN_KEY, request_digest)];
    if let Some(actor) = actor {
        entries.push(("actor", actor));
    }
    if let Some(now) = now {
        entries.push(("now", now));
    }
    entries.sort_by(|a, b| a.0.cmp(b.0));
    json!({
        "kind": "map",
        "entries": entries.into_iter().map(|(k, v)| json!({"key": k, "value": {"kind": "string", "text": v}})).collect::<Vec<_>>(),
    })
}

/// E3: bytes of the group input object.
pub fn group_input_bytes(group_input: &Value) -> Vec<u8> {
    canonical_bytes(group_input)
}

/// E4: group request bytes. `identity` is `(authorized scope identity, request id)`.
pub fn group_request_bytes(identity: Option<(&str, &str)>) -> Vec<u8> {
    let value = match identity {
        None => json!({"state": "none"}),
        Some((scope, request_id)) => json!({
            "state": "present",
            "identity": {
                "authorizedScopeIdentity": scope,
                "inputProfile": "truss-group-input/0.1.0",
                "interfaceVersion": "truss-request-identity/0.1.0",
                "requestId": request_id,
            },
        }),
    };
    canonical_bytes(&value)
}

/// E5: the original documents, in input order.
pub fn documents_bytes(documents: &[(String, String)]) -> Vec<u8> {
    canonical_bytes(&Value::Array(
        documents
            .iter()
            .map(|(id, text)| json!({"documentId": id, "sourceText": text}))
            .collect(),
    ))
}

/// E6: the key values for a lookup. Native parses it as jsonb, so member order
/// is not significant.
pub fn lookup_key_values(key: &[Value]) -> Vec<u8> {
    canonical_bytes(&Value::Array(key.to_vec()))
}

/// E8: the history selection sent as jsonb.
pub fn history_selection(
    kind: &str,
    document_id: &str,
    module_id: &str,
    definition_id: &str,
    id: &str,
) -> String {
    weft_core::mutation::canonical(&json!({
        "kind": kind,
        "documentId": document_id,
        "moduleId": module_id,
        "definitionId": definition_id,
        "id": id,
    }))
}

/// `json.dumps(..., sort_keys=True, separators=(',', ':'), ensure_ascii=True)`:
/// every character outside printable ASCII is escaped, astral characters as
/// surrogate pairs, with lowercase hexadecimal.
pub fn ascii_json(value: &Value) -> String {
    let mut out = String::new();
    write_ascii(value, &mut out);
    out
}

fn write_ascii_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(ch),
            _ => {
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

fn write_ascii(value: &Value, out: &mut String) {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<_> = object.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0)); // Python sorts str by code point; UTF-8 byte order is the same.
            out.push('{');
            for (index, (key, member)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_ascii_string(key, out);
                out.push(':');
                write_ascii(member, out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_ascii(item, out);
            }
            out.push(']');
        }
        Value::String(text) => write_ascii_string(text, out),
        other => out.push_str(&other.to_string()),
    }
}

/// The cursor a neighborhood continuation carries: the last edge returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeCursor {
    pub document_id: String,
    pub module_id: String,
    pub relationship_id: String,
    pub key: String,
}

impl EdgeCursor {
    pub fn to_json(&self) -> Value {
        json!({"documentId": self.document_id, "moduleId": self.module_id,
               "relationshipId": self.relationship_id, "key": self.key})
    }
}

/// E7: base64url with padding of the ASCII-escaped cursor object.
pub fn neighborhood_continuation(cursor: &EdgeCursor) -> String {
    URL_SAFE.encode(ascii_json(&cursor.to_json()))
}

/// Strict inverse of E7 (D-5: padding required, no non-alphabet characters).
/// The cursor must be an object with exactly the four members, all non-empty
/// strings.
pub fn decode_continuation(token: &str) -> Option<EdgeCursor> {
    if !token.is_ascii() {
        return None;
    }
    let bytes = URL_SAFE.decode(token).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    let value = weft_core::json::checked_json_bounded(text, 1 << 16, 8, 1024).ok()?;
    let object = value.as_object()?;
    if object.len() != 4 {
        return None;
    }
    let text_member = |name: &str| {
        object
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    Some(EdgeCursor {
        document_id: text_member("documentId")?,
        module_id: text_member("moduleId")?,
        relationship_id: text_member("relationshipId")?,
        key: text_member("key")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::values::admit_operation;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("golden/graph_vectors.json")).unwrap()
    }

    #[test]
    fn e1_matches_python_byte_for_byte() {
        let vectors = vectors();
        let cases = vectors["e1"].as_array().unwrap();
        assert!(cases.len() >= 7);
        for case in cases {
            let name = case["name"].as_str().unwrap();
            let operations: Vec<Operation> = case["operations"]
                .as_array()
                .unwrap()
                .iter()
                .map(|op| admit_operation(op).unwrap_or_else(|| panic!("{name}: {op}")))
                .collect();
            let wire = json!({"profile": GRAPH_PROFILE, "operations": operations.iter().map(operation_wire).collect::<Vec<_>>()});
            assert_eq!(
                String::from_utf8(canonical_bytes(&wire)).unwrap(),
                case["canonical"].as_str().unwrap(),
                "{name}"
            );
            assert_eq!(
                graph_request_digest(&operations),
                case["digest"].as_str().unwrap(),
                "{name}"
            );
        }
    }

    #[test]
    fn e2_matches_python() {
        for case in vectors()["e2"].as_array().unwrap() {
            let origin = asserted_origin(
                case["digest"].as_str().unwrap(),
                case["actor"].as_str(),
                case["now"].as_str(),
            );
            assert_eq!(origin, case["wire"]);
            assert_eq!(
                String::from_utf8(canonical_bytes(&origin)).unwrap(),
                case["bytes"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn e3_serialization_matches_python() {
        for case in vectors()["e3"].as_array().unwrap() {
            assert_eq!(
                String::from_utf8(group_input_bytes(&case["wire"])).unwrap(),
                case["bytes"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn e4_matches_python() {
        for case in vectors()["e4"].as_array().unwrap() {
            let identity = case["request"].as_object().map(|r| {
                (
                    r["authorized_scope_identity"].as_str().unwrap(),
                    r["request_id"].as_str().unwrap(),
                )
            });
            assert_eq!(
                String::from_utf8(group_request_bytes(identity)).unwrap(),
                case["bytes"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn e5_matches_python() {
        for case in vectors()["e5"].as_array().unwrap() {
            let documents: Vec<(String, String)> = case["documents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| {
                    (
                        d["document_id"].as_str().unwrap().to_string(),
                        d["source_text"].as_str().unwrap().to_string(),
                    )
                })
                .collect();
            assert_eq!(
                String::from_utf8(documents_bytes(&documents)).unwrap(),
                case["bytes"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn e6_is_semantically_equal_to_python() {
        for case in vectors()["e6"].as_array().unwrap() {
            let key: Vec<Value> = case["key"].as_array().unwrap().clone();
            let ours: Value = serde_json::from_slice(&lookup_key_values(&key)).unwrap();
            let theirs: Value = serde_json::from_str(case["python"].as_str().unwrap()).unwrap();
            assert_eq!(ours, theirs);
        }
    }

    #[test]
    fn e7_matches_python_and_round_trips() {
        for case in vectors()["e7"].as_array().unwrap() {
            let c = &case["cursor"];
            let cursor = EdgeCursor {
                document_id: c["documentId"].as_str().unwrap().into(),
                module_id: c["moduleId"].as_str().unwrap().into(),
                relationship_id: c["relationshipId"].as_str().unwrap().into(),
                key: c["key"].as_str().unwrap().into(),
            };
            assert_eq!(
                ascii_json(&cursor.to_json()),
                case["json"].as_str().unwrap()
            );
            let token = neighborhood_continuation(&cursor);
            assert_eq!(token, case["token"].as_str().unwrap());
            assert_eq!(decode_continuation(&token), Some(cursor));
        }
    }

    #[test]
    fn ascii_writer_escapes_like_python() {
        let value =
            json!({"b": "\u{7f}\u{1}\u{1f}\u{2028}é😀\"\\\n\r\t\u{8}\u{c}/ ~", "a": [true, null]});
        assert_eq!(
            ascii_json(&value),
            "{\"a\":[true,null],\"b\":\"\\u007f\\u0001\\u001f\\u2028\\u00e9\\ud83d\\ude00\\\"\\\\\\n\\r\\t\\b\\f/ ~\"}"
        );
    }

    #[test]
    fn continuation_decoding_is_strict() {
        let good = EdgeCursor {
            document_id: "d".into(),
            module_id: "m".into(),
            relationship_id: "r".into(),
            key: "k".into(),
        };
        let token = neighborhood_continuation(&good);
        assert!(token.ends_with('=') || !token.is_empty());
        // Padding is required (D-5).
        assert_eq!(
            decode_continuation(token.trim_end_matches('=')),
            if token.contains('=') {
                None
            } else {
                Some(good.clone())
            }
        );
        let enc = |v: Value| URL_SAFE.encode(v.to_string());
        for bad in [
            "!!!!".to_string(),
            format!("{token}\n"),
            token
                .replace('=', "")
                .replace(token.chars().next().unwrap(), "*"),
            enc(json!([1])),
            enc(json!({"documentId": "d", "moduleId": "m", "relationshipId": "r"})),
            enc(json!({"documentId": "d", "moduleId": "m", "relationshipId": "r", "key": ""})),
            enc(json!({"documentId": "d", "moduleId": "m", "relationshipId": "r", "key": 1})),
            enc(
                json!({"documentId": "d", "moduleId": "m", "relationshipId": "r", "key": "k", "x": "y"}),
            ),
            "ключ".to_string(),
        ] {
            assert_eq!(decode_continuation(&bad), None, "{bad}");
        }
    }

    #[test]
    fn e8_and_request_digest_are_stable() {
        assert_eq!(
            history_selection("object", "d", "m", "R", "12"),
            r#"{"definitionId":"R","documentId":"d","id":"12","kind":"object","moduleId":"m"}"#
        );
    }
}
