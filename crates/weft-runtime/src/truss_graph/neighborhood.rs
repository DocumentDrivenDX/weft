// SPDX-License-Identifier: MIT OR Apache-2.0
//! `edges.neighborhood` (CONTRACT-020 section 9).

use super::encodings::{decode_continuation, neighborhood_continuation, EdgeCursor};
use super::native;
use super::object_read::{read_object, ObjectRead};
use super::plan::{association, catalog, malformed, project_edge};
use super::program::{refusal, Cx, Entry, Flow, Spec};
use super::reads::{self, native_stop, Site};
use super::values::{admit_key, parse_decimal, EdgeType, NodeType};
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "edges.neighborhood";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 8,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

const MEMBERS: [&str; 6] = [
    "node",
    "direction",
    "relationship",
    "limit",
    "continuation",
    "maximum_bytes",
];

/// Input `{"node": {"type","key"}, "direction"?, "relationship"?, "limit"?,
/// "continuation"?, "maximum_bytes"?}` (release already removed). Absent
/// members take the Python defaults. Integers are decimal strings.
fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input.keys().any(|k| !MEMBERS.contains(&k.as_str())) {
        return Err(invalid("Unknown input member"));
    }
    let node = input
        .get("node")
        .and_then(Value::as_object)
        .filter(|o| o.len() == 2)
        .ok_or_else(|| invalid("Node required"))?;
    let node_type = node
        .get("type")
        .and_then(NodeType::from_json)
        .ok_or_else(|| invalid("Node type required"))?;
    let key = node
        .get("key")
        .and_then(admit_key)
        .ok_or_else(|| invalid("Exact key cells required"))?;
    let text = |name: &str, default: Option<&str>| -> Result<Value, Value> {
        match input.get(name) {
            None => Ok(default.map_or(Value::Null, |d| json!(d))),
            Some(Value::String(s)) => Ok(json!(s)),
            Some(_) => Err(invalid(&format!("{name} must be a string"))),
        }
    };
    let relationship = match input.get("relationship") {
        None | Some(Value::Null) => Value::Null,
        Some(value) => EdgeType::from_json(value)
            .map(|t| t.to_json())
            .ok_or_else(|| invalid("Edge type required"))?,
    };
    let continuation = match input.get("continuation") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::String(s)) => json!(s),
        Some(_) => return Err(invalid("continuation must be a string or null")),
    };
    Ok(json!({
        "node": {"type": node_type.to_json(), "key": key},
        "direction": text("direction", Some("both"))?,
        "relationship": relationship,
        "limit": text("limit", Some("100"))?,
        "continuation": continuation,
        "maximum_bytes": text("maximum_bytes", Some("8388608"))?,
    }))
}

fn bounded(value: &Value, max: u128) -> Option<u128> {
    parse_decimal(value.as_str()?).filter(|n| (1..=max).contains(n))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let direction = cx.input["direction"].as_str().unwrap_or("").to_string();
    let limit = bounded(&cx.input["limit"], 1000);
    let maximum_bytes = bounded(&cx.input["maximum_bytes"], 16_777_216);
    let (Some(limit), Some(maximum_bytes), true) = (
        limit,
        maximum_bytes,
        matches!(direction.as_str(), "out" | "in" | "both"),
    ) else {
        return Err(refusal("invalid", None, "direction or limit"));
    };
    let after: Option<EdgeCursor> = match cx.input["continuation"].as_str() {
        None => None,
        Some(token) => match decode_continuation(token) {
            Some(cursor) => Some(cursor),
            None => return Err(refusal("invalid", None, "continuation")),
        },
    };
    let catalog = catalog(cx)?;
    let mut relationship_type_id = None;
    if let Some(edge_type) = EdgeType::from_json(&cx.input["relationship"]) {
        match association(cx, &catalog, &edge_type, Vec::new())? {
            None => {
                return Err(refusal("invalid", None, "unknown association relationship"));
            }
            Some(found) => relationship_type_id = Some(found.shape.relation_type_id.to_string()),
        }
    }
    let node_type = NodeType::from_json(&cx.input["node"]["type"]).expect("normalized");
    let key = admit_key(&cx.input["node"]["key"]).expect("normalized");
    let found = match read_object(cx, &catalog, &node_type, &key)? {
        ObjectRead::NotFound => return Ok(json!({"kind": "not_found"})),
        ObjectRead::Found(found) => found,
    };
    let read = reads::incident_edges(
        &found.identity.id,
        &found.identity.type_id,
        &direction,
        relationship_type_id.as_deref(),
        after.as_ref(),
        &limit.to_string(),
        &maximum_bytes.to_string(),
        cx.release,
    );
    let (rows, more) = match cx.read(read)? {
        Entry::Native(sqlstate) => return Err(native_stop(Site::Refusal, &sqlstate)),
        Entry::Cell(Some(cell)) => native::decode_incident(&cell).map_err(malformed)?,
        Entry::Cell(None) => return Err(malformed(super::values::Malformed("edge page"))),
    };
    // Offer every distinct relationship pin at once; the projection consults them in order.
    let mut seen = Vec::new();
    for row in &rows {
        let triple = (&row.document_id, &row.module_id, &row.relationship_id);
        if !seen.contains(&triple) {
            seen.push(triple);
            cx.prefetch(reads::relationship_reference(
                triple.0, triple.1, triple.2, cx.release,
            ));
        }
    }
    let mut edges = Vec::new();
    for row in &rows {
        edges.push(project_edge(cx, &catalog, row)?);
    }
    let continuation = match (more, rows.last()) {
        (true, Some(last)) => json!(neighborhood_continuation(&EdgeCursor {
            document_id: last.document_id.clone(),
            module_id: last.module_id.clone(),
            relationship_id: last.relationship_id.clone(),
            key: last.key.clone(),
        })),
        _ => Value::Null,
    };
    Ok(json!({"kind": "page", "edges": edges, "continuation": continuation}))
}

pub fn compile_json(request: &str) -> String {
    super::program::compile(&SPEC, request)
}

pub fn check_json(program: &str, results: &str) -> String {
    super::program::check(&SPEC, program, results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::catalog::fixture_catalog;
    use crate::truss_graph::native::b64;
    use crate::truss_graph::native::tests::{edge_row_json, lookup_payload};
    use crate::truss_graph::plan::harness::{routine, run, Answer};
    use crate::truss_graph::release::{test_release_input, Release};

    fn node() -> Value {
        json!({"type": {"document_id": "adoc", "module_id": "m", "record_id": "Person"},
               "key": [{"kind": "string", "text": "alice"}]})
    }

    fn pin(kind: &str, extra: (&str, &str)) -> String {
        b64(
            &json!({"kind": kind, "definitionPin": format!("pin-{kind}"), extra.0: extra.1,
                    "authoredIdentity": "x", "owner": {"documentId": "adoc", "moduleId": "m"}}),
        )
    }

    struct Db {
        lookup: Answer,
        incident: Answer,
        statements: Vec<Value>,
    }

    fn page(more: bool, keys: &[&str]) -> Answer {
        let edges: Vec<Value> = keys.iter().map(|k| edge_row_json(k)).collect();
        Ok(Some(b64(&json!({"edges": edges, "more": more}))))
    }

    fn params(statement: &Value) -> Vec<String> {
        statement["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["value"].as_str().unwrap().to_string())
            .collect()
    }

    fn go(input: Value, mut db: Db) -> (crate::truss_graph::plan::harness::Run, Vec<Value>) {
        let outcome = run(&SPEC, input, |s| {
            db.statements.push(s.clone());
            match routine(s["sql"].as_str().unwrap()).as_str() {
                "person_reader_catalog" => Ok(Some(b64(&fixture_catalog()))),
                "person_lookup_string_key" => db.lookup.clone(),
                "person_graph_incident_edges" => db.incident.clone(),
                "person_group_type_reference" => Ok(Some(pin("type", ("typeId", "5")))),
                "person_group_relationship_reference" => {
                    Ok(Some(pin("relationship", ("relationshipId", "8"))))
                }
                other => panic!("unexpected {other}"),
            }
        });
        (outcome, db.statements)
    }

    fn db(incident: Answer) -> Db {
        let rel = Release::from_input(&test_release_input()).unwrap();
        Db {
            lookup: Ok(Some(b64(&lookup_payload(&rel)))),
            incident,
            statements: Vec::new(),
        }
    }

    fn refused(message: &str, code: &str) -> Value {
        json!({"outcome": "refused", "code": code, "detail": {"message": message}})
    }

    #[test]
    fn a_page_with_more_carries_a_round_tripping_continuation() {
        let (run, statements) = go(
            json!({"node": node(), "limit": "2"}),
            db(page(true, &["e1", "e2"])),
        );
        assert_eq!(
            run.rounds,
            [
                vec!["person_reader_catalog"],
                vec!["person_lookup_string_key"],
                vec!["person_graph_incident_edges"],
                vec!["person_group_relationship_reference"]
            ]
        );
        let value = &run.outcome["value"];
        assert_eq!(value["kind"], "page");
        assert_eq!(value["edges"].as_array().unwrap().len(), 2);
        assert_eq!(
            value["edges"][1]["key"],
            json!([{"kind": "string", "text": "e2"}])
        );
        let token = value["continuation"].as_str().unwrap().to_string();
        let cursor = decode_continuation(&token).unwrap();
        assert_eq!(
            (cursor.relationship_id.as_str(), cursor.key.as_str()),
            ("Knows", "e2")
        );
        // The incident statement: node id, type id, direction, no relationship, no cursor, bounds.
        let incident = statements
            .iter()
            .find(|s| s["sql"].as_str().unwrap().contains("incident"))
            .unwrap();
        assert_eq!(params(incident)[..5], ["13", "4", "both", "2", "8388608"]);
        // Feeding the token back sends it as the cursor.
        let (run2, statements) = go(
            json!({"node": node(), "limit": "2", "continuation": token}),
            db(page(false, &["e3"])),
        );
        assert_eq!(run2.outcome["value"]["continuation"], Value::Null);
        let incident = statements
            .iter()
            .find(|s| s["sql"].as_str().unwrap().contains("incident"))
            .unwrap();
        assert!(params(incident).contains(&"{\"documentId\":\"adoc\",\"key\":\"e2\",\"moduleId\":\"m\",\"relationshipId\":\"Knows\"}".to_string()));
    }

    #[test]
    fn validation_precedes_every_read() {
        for input in [
            json!({"node": node(), "direction": "sideways"}),
            json!({"node": node(), "limit": "0"}),
            json!({"node": node(), "limit": "1001"}),
            json!({"node": node(), "limit": "07"}),
            json!({"node": node(), "maximum_bytes": "16777217"}),
            json!({"node": node(), "maximum_bytes": "0"}),
        ] {
            let (run, _) = go(input.clone(), db(page(false, &[])));
            assert_eq!(
                run.outcome,
                refused("direction or limit", "invalid"),
                "{input}"
            );
            assert!(run.rounds.is_empty(), "{input}");
        }
        for token in ["", "not base64!", "e30=", "eyJhIjoxfQ=="] {
            let (run, _) = go(
                json!({"node": node(), "continuation": token}),
                db(page(false, &[])),
            );
            assert_eq!(run.outcome, refused("continuation", "invalid"), "{token}");
            assert!(run.rounds.is_empty());
        }
    }

    #[test]
    fn relationship_selection_resolves_the_type_id_and_refuses_unknown_ones() {
        let relationship =
            json!({"document_id": "adoc", "module_id": "m", "relationship_id": "Knows"});
        let (_, statements) = go(
            json!({"node": node(), "relationship": relationship, "direction": "out"}),
            db(page(false, &[])),
        );
        let incident = statements
            .iter()
            .find(|s| s["sql"].as_str().unwrap().contains("incident"))
            .unwrap();
        let p = params(incident);
        assert_eq!(
            (p[1].as_str(), p[2].as_str(), p[3].as_str()),
            ("4", "out", "8")
        );
        let unknown = json!({"document_id": "adoc", "module_id": "m", "relationship_id": "Nope"});
        let (run, _) = go(
            json!({"node": node(), "relationship": unknown}),
            db(page(false, &[])),
        );
        assert_eq!(
            run.outcome,
            refused("unknown association relationship", "invalid")
        );
    }

    #[test]
    fn missing_nodes_and_native_errors() {
        let mut absent = db(page(false, &[]));
        absent.lookup = Ok(None);
        let (run, _) = go(json!({"node": node()}), absent);
        assert_eq!(
            run.outcome,
            json!({"outcome": "ok", "value": {"kind": "not_found"}})
        );
        for (state, code) in [
            ("P1403", "authorization_denied"),
            ("54000", "invalid"),
            ("55P03", "busy"),
            ("0A000", "unsupported"),
        ] {
            let (run, _) = go(
                json!({"node": node()}),
                db(Err(Box::leak(state.to_string().into_boxed_str()))),
            );
            assert_eq!(run.outcome["code"], code, "{state}");
        }
        let (run, _) = go(json!({"node": node()}), db(Err("XX000")));
        assert_eq!(run.outcome["class"], "native");
    }

    #[test]
    fn an_empty_final_page_has_no_continuation_even_when_more() {
        let (run, _) = go(json!({"node": node()}), db(page(true, &[])));
        assert_eq!(
            run.outcome["value"],
            json!({"kind": "page", "edges": [], "continuation": null})
        );
    }

    #[test]
    fn envelope_validation() {
        let rel = test_release_input();
        let bad = |input: Value| {
            let mut input = input;
            input["release"] = rel.clone();
            let request =
                json!({"protocol": "truss-host/0.2", "operation": OPERATION, "input": input});
            let out: Value = serde_json::from_str(&compile_json(&request.to_string())).unwrap();
            out["detail"]["message"].as_str().map(str::to_string)
        };
        assert!(bad(json!({})).is_some());
        assert!(bad(json!({"node": node(), "extra": 1})).is_some());
        assert!(bad(json!({"node": node(), "limit": 5})).is_some());
        assert!(bad(json!({"node": node(), "continuation": 5})).is_some());
    }
}
