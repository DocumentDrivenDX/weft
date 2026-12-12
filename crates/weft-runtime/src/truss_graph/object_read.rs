// SPDX-License-Identifier: MIT OR Apache-2.0
//! `object.read_by_key` (CONTRACT-020 section 7.1) and the shared node read
//! (`_read`, steps 2 to 5) used by the other operations.

use super::catalog::Catalog;
use super::encodings::lookup_key_values;
use super::native::{self, FoundObject};
use super::plan::{catalog, malformed};
use super::program::{refusal, Cx, Entry, Flow, Spec, Stop};
use super::reads::{self, native_stop, Site};
use super::values::{admit_key, kind, NodeType};
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "object.read_by_key";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 2,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

/// Input `{"type": NodeType, "key": [cell…]}` (release already removed).
fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input.len() != 2 {
        return Err(invalid("Input requires exactly release, type and key"));
    }
    let node_type = input
        .get("type")
        .and_then(NodeType::from_json)
        .ok_or_else(|| invalid("Node type required"))?;
    let key = input
        .get("key")
        .and_then(admit_key)
        .ok_or_else(|| invalid("Exact key cells required"))?;
    Ok(json!({"type": node_type.to_json(), "key": key}))
}

pub enum ObjectRead {
    Found(FoundObject),
    NotFound,
}

/// Lookup admission (`lookup_key_in_transaction`): the refusal message, if any.
fn lookup_problem(node_type: &NodeType, key_id: &str, key: &[Value]) -> Option<&'static str> {
    let bounded = |s: &str| (1..=4096).contains(&s.len()) && !s.contains('\0');
    if !node_type.triple().iter().all(|s| bounded(s)) || !bounded(key_id) {
        return Some("selection");
    }
    let admitted = (1..=1024).contains(&key.len())
        && key.iter().all(|cell| match kind(cell) {
            Some("boolean") => true,
            Some("string" | "integer" | "decimal" | "binary") => {
                cell["text"].as_str().is_some_and(|t| !t.contains('\0'))
            }
            _ => false,
        });
    if !admitted {
        return Some("key_values");
    }
    if lookup_key_values(key).len() > 1_048_576 {
        return Some("resource");
    }
    None
}

/// The lookup read for a node, or the refusal `_read` would return before it.
pub fn lookup_for(
    catalog: &Catalog,
    node_type: &NodeType,
    key: &[Value],
    release: &super::release::Release,
) -> Result<super::program::Read, Stop> {
    let Some(record) = catalog.record(node_type) else {
        return Err(refusal("invalid", None, "unknown node type"));
    };
    let Some(primary) = record.primary else {
        return Err(refusal("unsupported", None, "node type has no primary key"));
    };
    if key.len() != primary.property_ids.len() {
        return Err(refusal("invalid", None, "key arity"));
    }
    if let Some(problem) = lookup_problem(node_type, &primary.key_id, key) {
        return Err(refusal("invalid", None, problem));
    }
    Ok(reads::lookup(
        &node_type.document_id,
        &node_type.module_id,
        &node_type.record_id,
        &primary.key_id,
        key,
        release,
    ))
}

/// `_read`: the node of a type and key. Refusals carry no index; callers that
/// have one re-issue them with `with_index`.
pub fn read_object(
    cx: &mut Cx<'_>,
    catalog: &Catalog,
    node_type: &NodeType,
    key: &[Value],
) -> Flow<ObjectRead> {
    let read = lookup_for(catalog, node_type, key, cx.release)?;
    match cx.read(read)? {
        Entry::Native(sqlstate) => Err(native_stop(Site::Lookup, &sqlstate)),
        Entry::Cell(cell) => Ok(
            match native::decode_lookup(cell.as_deref(), cx.release).map_err(malformed)? {
                None => ObjectRead::NotFound,
                Some(found) => ObjectRead::Found(found),
            },
        ),
    }
}

/// The `found` value of `object.read_by_key`.
pub fn found_value(node_type: &NodeType, key: &[Value], found: &FoundObject) -> Value {
    json!({
        "kind": "found",
        "type": node_type.to_json(),
        "key": key,
        "identity": found.identity.to_json(),
        "values": found.values.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "version": found.version,
        "catalog_revision": found.catalog_revision,
    })
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let catalog = catalog(cx)?;
    let node_type = NodeType::from_json(&cx.input["type"]).expect("normalized");
    let key = admit_key(&cx.input["key"]).expect("normalized");
    Ok(match read_object(cx, &catalog, &node_type, &key)? {
        ObjectRead::NotFound => json!({"kind": "not_found"}),
        ObjectRead::Found(found) => found_value(&node_type, &key, &found),
    })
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
    use crate::truss_graph::native::tests::lookup_payload;
    use crate::truss_graph::plan::harness::{routine, run, Answer};
    use crate::truss_graph::release::{test_release_input, Release};

    fn input(record: &str, key: Value) -> Value {
        json!({"type": {"document_id": "adoc", "module_id": "m", "record_id": record}, "key": key})
    }

    fn alice() -> Value {
        json!([{"kind": "string", "text": "alice"}])
    }

    fn rel() -> Release {
        Release::from_input(&test_release_input()).unwrap()
    }

    fn db(lookup: Answer) -> impl FnMut(&Value) -> Answer {
        move |statement| match routine(statement["sql"].as_str().unwrap()).as_str() {
            "person_reader_catalog" => Ok(Some(b64(&fixture_catalog()))),
            "person_lookup_string_key" => lookup.clone(),
            other => panic!("unexpected {other}"),
        }
    }

    #[test]
    fn found_takes_two_rounds_and_keeps_routine_order() {
        let payload = Some(b64(&lookup_payload(&rel())));
        let run = run(&SPEC, input("Person", alice()), db(Ok(payload)));
        assert_eq!(
            run.rounds,
            [
                vec!["person_reader_catalog"],
                vec!["person_lookup_string_key"]
            ]
        );
        let value = &run.outcome["value"];
        assert_eq!(run.outcome["outcome"], "ok");
        assert_eq!(value["kind"], "found");
        assert_eq!(value["key"], alice());
        assert_eq!(
            value["type"],
            json!({"document_id": "adoc", "module_id": "m", "record_id": "Person"})
        );
        assert_eq!(value["identity"]["id"], "13");
        assert_eq!(
            value["identity"]["owner"],
            json!({"document_id": "adoc", "module_id": "m"})
        );
        assert_eq!(value["version"], "3");
        assert_eq!(value["catalog_revision"], "2");
        // Values keep the routine's order, not sorted order.
        let names: Vec<&str> = value["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p[0].as_str().unwrap())
            .collect();
        assert_eq!(names, ["id", "age", "ok", "nick"]);
    }

    #[test]
    fn the_lookup_statement_uses_the_primary_key_and_e6() {
        let mut seen = None;
        let _ = run(&SPEC, input("Person", alice()), |statement| {
            let r = routine(statement["sql"].as_str().unwrap());
            if r == "person_lookup_string_key" {
                seen = Some(statement.clone());
                return Ok(None);
            }
            Ok(Some(b64(&fixture_catalog())))
        });
        let statement = seen.unwrap();
        let params: Vec<&str> = statement["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["value"].as_str().unwrap())
            .collect();
        assert_eq!(&params[..4], ["adoc", "m", "Person", "person-primary"]);
        assert_eq!(
            params[4],
            base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                r#"[{"kind":"string","text":"alice"}]"#
            )
        );
        assert_eq!(statement["columns"], 1);
    }

    #[test]
    fn not_found_is_a_value() {
        let run = run(&SPEC, input("Person", alice()), db(Ok(None)));
        assert_eq!(
            run.outcome,
            json!({"outcome": "ok", "value": {"kind": "not_found"}})
        );
    }

    #[test]
    fn lookup_error_mapping_rows() {
        let table = [
            (
                "P1403",
                json!({"outcome": "refused", "code": "authorization_denied", "detail": {"message": "unauthorized"}}),
            ),
            (
                "22023",
                json!({"outcome": "refused", "code": "invalid", "detail": {"message": "source_or_key"}}),
            ),
            (
                "0A000",
                json!({"outcome": "refused", "code": "invalid", "detail": {"message": "profile"}}),
            ),
            (
                "54000",
                json!({"outcome": "refused", "code": "invalid", "detail": {"message": "resource"}}),
            ),
            (
                "55P03",
                json!({"outcome": "refused", "code": "busy", "detail": {"message": "55P03"}}),
            ),
            (
                "XX000",
                json!({"outcome": "error", "class": "native", "sqlstate": "XX000", "message": "Native database error"}),
            ),
        ];
        for (state, expected) in table {
            assert_eq!(
                run(&SPEC, input("Person", alice()), db(Err(state))).outcome,
                expected,
                "{state}"
            );
        }
    }

    #[test]
    fn reader_catalog_errors_follow_truss_sqlstate_rules() {
        for (state, expected) in [
            (
                "P1403",
                json!({"outcome": "refused", "code": "authorization_denied", "detail": {"message": ""}}),
            ),
            (
                "55P03",
                json!({"outcome": "refused", "code": "busy", "detail": {"message": "55P03"}}),
            ),
            (
                "42P01",
                json!({"outcome": "error", "class": "native", "sqlstate": "42P01", "message": "Truss reader catalog failed"}),
            ),
        ] {
            let outcome = run(&SPEC, input("Person", alice()), |_| Err(state)).outcome;
            assert_eq!(outcome, expected, "{state}");
        }
        for answer in [
            Ok(None),
            Ok(Some(b64(&json!({"catalogRevision": 1})))),
            Ok(Some("!!".to_string())),
        ] {
            let outcome = run(&SPEC, input("Person", alice()), |_| answer.clone()).outcome;
            assert_eq!(outcome["class"], "execution_obligation", "{answer:?}");
        }
    }

    #[test]
    fn local_refusals_before_the_lookup() {
        let refused = |record: &str, key: Value, code: &str, message: &str| {
            let run = run(&SPEC, input(record, key), db(Ok(None)));
            assert_eq!(run.rounds.len(), 1, "no lookup issued");
            assert_eq!(
                run.outcome,
                json!({"outcome": "refused", "code": code, "detail": {"message": message}})
            );
        };
        refused("Nope", alice(), "invalid", "unknown node type");
        refused("Tag", alice(), "invalid", "unknown node type");
        refused(
            "Loose",
            alice(),
            "unsupported",
            "node type has no primary key",
        );
        refused("Person", json!([]), "invalid", "key arity");
        refused(
            "Person",
            json!([{"kind": "string", "text": "a"}, {"kind": "string", "text": "b"}]),
            "invalid",
            "key arity",
        );
        // Lookup admission.
        refused(
            "Person",
            json!([{"kind": "string", "text": "a\u{0}b"}]),
            "invalid",
            "key_values",
        );
        refused(
            "Person",
            json!([{"kind": "timestamp", "text": "2026-12-08T00:00:00Z"}]),
            "invalid",
            "key_values",
        );
        refused("Person", json!([{"kind": "null"}]), "invalid", "key_values");
        refused(
            "Person",
            json!([{"kind": "sequence", "items": []}]),
            "invalid",
            "key_values",
        );
        refused(
            "Person",
            json!([{"kind": "localTimestamp", "text": "2026-12-08T00:00:00.000000"}]),
            "invalid",
            "key_values",
        );
    }

    #[test]
    fn admitted_key_kinds_reach_the_lookup() {
        for key in [
            json!([{"kind": "integer", "text": "5"}]),
            json!([{"kind": "decimal", "text": "5.5"}]),
            json!([{"kind": "binary", "text": "AA=="}]),
            json!([{"kind": "boolean", "value": false}]),
        ] {
            let run = run(&SPEC, input("Person", key), db(Ok(None)));
            assert_eq!(run.rounds.len(), 2);
            assert_eq!(run.outcome["value"]["kind"], "not_found");
        }
    }

    #[test]
    fn selection_bounds_and_resource() {
        assert_eq!(
            lookup_problem(
                &NodeType {
                    document_id: String::new(),
                    module_id: "m".into(),
                    record_id: "r".into()
                },
                "k",
                &[]
            ),
            Some("selection")
        );
        let long = "x".repeat(4097);
        assert_eq!(
            lookup_problem(
                &NodeType {
                    document_id: "d".into(),
                    module_id: "m".into(),
                    record_id: "r".into()
                },
                &long,
                &[]
            ),
            Some("selection")
        );
        let nt = NodeType {
            document_id: "d".into(),
            module_id: "m".into(),
            record_id: "r".into(),
        };
        assert_eq!(
            lookup_problem(
                &nt,
                "k",
                &vec![json!({"kind": "string", "text": "a"}); 1025]
            ),
            Some("key_values")
        );
        assert_eq!(
            lookup_problem(
                &nt,
                "k",
                &[json!({"kind": "string", "text": "a".repeat(1_048_577)})]
            ),
            Some("resource")
        );
        assert_eq!(
            lookup_problem(&nt, "k", &[json!({"kind": "string", "text": "a"})]),
            None
        );
    }

    #[test]
    fn malformed_lookup_payload_is_an_obligation_error() {
        let mut payload = lookup_payload(&rel());
        payload["releaseId"] = json!("a-different-release");
        let run = run(&SPEC, input("Person", alice()), db(Ok(Some(b64(&payload)))));
        assert_eq!(run.outcome["outcome"], "error");
        assert_eq!(run.outcome["class"], "execution_obligation");
    }

    #[test]
    fn envelope_validation() {
        let bad = |input: Value| {
            let request = crate::truss_graph::plan::harness::request(&SPEC, input);
            let outcome: Value = serde_json::from_str(&compile_json(&request)).unwrap();
            assert_eq!(outcome["code"], "invalid_request", "{outcome}");
        };
        bad(json!({}));
        bad(json!({"type": 5, "key": []}));
        bad(input("Person", json!(["plain"])));
        let mut extra = input("Person", alice());
        extra["x"] = json!(1);
        bad(extra);
        bad(json!({"type": {"document_id": "a", "module_id": "m"}, "key": []}));
    }

    #[test]
    fn tampered_check_input_is_refused_through_the_public_pair() {
        let request = crate::truss_graph::plan::harness::request(&SPEC, input("Person", alice()));
        let compiled: Value = serde_json::from_str(&compile_json(&request)).unwrap();
        let mut program = compiled["program"].clone();
        program["state"]["input"]["key"] = json!([{"kind": "string", "text": "mallory"}]);
        let results = json!({"statements": [{"rows": [[b64(&fixture_catalog())]]}]});
        let outcome: Value =
            serde_json::from_str(&check_json(&program.to_string(), &results.to_string())).unwrap();
        assert_eq!(outcome["class"], "execution_obligation");
    }
}
