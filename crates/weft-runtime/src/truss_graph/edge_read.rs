// SPDX-License-Identifier: MIT OR Apache-2.0
//! `edge.read_by_key` (CONTRACT-020 section 7.2).

use super::plan::{association, catalog, edge_row, project_edge};
use super::program::{refusal, Cx, Flow, Spec};
use super::reads;
use super::values::{admit_key, string_text, EdgeType};
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "edge.read_by_key";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 4,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

/// Input `{"type": EdgeType, "key": [cell…]}` (release already removed).
fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input.len() != 2 {
        return Err(invalid("Input requires exactly release, type and key"));
    }
    let edge_type = input
        .get("type")
        .and_then(EdgeType::from_json)
        .ok_or_else(|| invalid("Edge type required"))?;
    let key = input
        .get("key")
        .and_then(admit_key)
        .ok_or_else(|| invalid("Exact key cells required"))?;
    Ok(json!({"type": edge_type.to_json(), "key": key}))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let catalog = catalog(cx)?;
    let edge_type = EdgeType::from_json(&cx.input["type"]).expect("normalized");
    let key = admit_key(&cx.input["key"]).expect("normalized");
    let key_text = match key.as_slice() {
        [cell] => string_text(cell).map(str::to_string),
        _ => None,
    };
    // The edge read follows the association check; offer it with the pins.
    let extra = key_text
        .iter()
        .map(|text| {
            reads::edge_by_key(
                &edge_type.document_id,
                &edge_type.module_id,
                &edge_type.relationship_id,
                text,
                cx.release,
            )
        })
        .collect();
    if association(cx, &catalog, &edge_type, extra)?.is_none() {
        return Err(refusal("invalid", None, "unknown association relationship"));
    }
    let Some(key_text) = key_text else {
        return Err(refusal("invalid", None, "edge key is one string"));
    };
    let Some(row) = edge_row(cx, &edge_type, &key_text)? else {
        return Ok(json!({"kind": "not_found"}));
    };
    let mut found = project_edge(cx, &catalog, &row)?;
    found["kind"] = json!("found");
    Ok(found)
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
    use crate::truss_graph::native::tests::edge_row_json;
    use crate::truss_graph::plan::harness::{routine, run, Answer};

    fn input(relationship: &str, key: Value) -> Value {
        json!({"type": {"document_id": "adoc", "module_id": "m", "relationship_id": relationship}, "key": key})
    }

    fn e1() -> Value {
        json!([{"kind": "string", "text": "e1"}])
    }

    fn pin(kind: &str, extra: (&str, &str)) -> String {
        b64(
            &json!({"kind": kind, "definitionPin": format!("pin-{kind}"), extra.0: extra.1, "authoredIdentity": "x",
                    "owner": {"documentId": "adoc", "moduleId": "m"}}),
        )
    }

    struct Db {
        type_pin: Answer,
        rel_pin: Answer,
        edge: Answer,
    }

    impl Db {
        fn good() -> Db {
            Db {
                type_pin: Ok(Some(pin("type", ("typeId", "5")))),
                rel_pin: Ok(Some(pin("relationship", ("relationshipId", "8")))),
                edge: Ok(Some(b64(&edge_row_json("e1")))),
            }
        }

        fn answer(&self, statement: &Value) -> Answer {
            match routine(statement["sql"].as_str().unwrap()).as_str() {
                "person_reader_catalog" => Ok(Some(b64(&fixture_catalog()))),
                "person_group_type_reference" => self.type_pin.clone(),
                "person_group_relationship_reference" => self.rel_pin.clone(),
                "person_graph_edge_by_key" => self.edge.clone(),
                other => panic!("unexpected {other}"),
            }
        }
    }

    fn go(relationship: &str, key: Value, db: Db) -> crate::truss_graph::plan::harness::Run {
        run(&SPEC, input(relationship, key), |s| db.answer(s))
    }

    #[test]
    fn found_in_three_rounds_with_prefetched_pins_and_edge() {
        let run = go("Knows", e1(), Db::good());
        assert_eq!(
            run.rounds,
            [
                vec!["person_reader_catalog"],
                vec![
                    "person_group_type_reference",
                    "person_group_relationship_reference",
                    "person_graph_edge_by_key"
                ]
            ]
        );
        let v = &run.outcome["value"];
        assert_eq!(v["kind"], "found");
        assert_eq!(
            v["type"],
            json!({"document_id": "adoc", "module_id": "m", "relationship_id": "Knows"})
        );
        assert_eq!(v["key"], e1());
        assert_eq!(
            v["identity"],
            json!({"id": "12", "type_id": "8", "definition_pin": "pin-relationship",
            "owner": {"document_id": "adoc", "module_id": "m"}})
        );
        let node = |name: &str| json!({"type": {"document_id": "adoc", "module_id": "m", "record_id": "Person"}, "key": [{"kind": "string", "text": name}]});
        assert_eq!(v["source"], node("alice"));
        assert_eq!(v["target"], node("bob"));
        // Names come from the catalog, sorted; the edge version counts the object too (1 + 2 - 1).
        assert_eq!(
            v["values"],
            json!([["key", {"kind": "string", "text": "e1"}], ["weight", {"kind": "decimal", "text": "2.5"}]])
        );
        assert_eq!(v["version"], "2");
    }

    #[test]
    fn not_found_and_edge_errors() {
        let run1 = go(
            "Knows",
            e1(),
            Db {
                edge: Ok(None),
                ..Db::good()
            },
        );
        assert_eq!(
            run1.outcome,
            json!({"outcome": "ok", "value": {"kind": "not_found"}})
        );
        let table = [
            (
                "P1403",
                json!({"outcome": "refused", "code": "authorization_denied", "detail": {"message": "P1403"}}),
            ),
            (
                "22023",
                json!({"outcome": "refused", "code": "invalid", "detail": {"message": "22023"}}),
            ),
            (
                "54000",
                json!({"outcome": "refused", "code": "invalid", "detail": {"message": "54000"}}),
            ),
            (
                "55P03",
                json!({"outcome": "refused", "code": "busy", "detail": {"message": "55P03"}}),
            ),
            (
                "0A000",
                json!({"outcome": "refused", "code": "unsupported", "detail": {"message": "0A000"}}),
            ),
            (
                "XX000",
                json!({"outcome": "error", "class": "native", "sqlstate": "XX000", "message": "Native database error"}),
            ),
        ];
        for (state, expected) in table {
            let run = go(
                "Knows",
                e1(),
                Db {
                    edge: Err(state),
                    ..Db::good()
                },
            );
            assert_eq!(run.outcome, expected, "{state}");
        }
    }

    #[test]
    fn missing_pins_still_refuse_as_an_unknown_association() {
        let unknown = json!({"outcome": "refused", "code": "invalid", "detail": {"message": "unknown association relationship"}});
        for db in [
            Db {
                type_pin: Ok(None),
                ..Db::good()
            },
            Db {
                rel_pin: Ok(None),
                ..Db::good()
            },
        ] {
            assert_eq!(go("Knows", e1(), db).outcome, unknown);
        }
        let malformed = go(
            "Knows",
            e1(),
            Db {
                type_pin: Ok(Some(b64(&json!({"definitionPin": 5})))),
                ..Db::good()
            },
        );
        assert_eq!(malformed.outcome["class"], "execution_obligation");
    }

    #[test]
    fn type_reference_native_error_is_reported_with_its_sqlstate() {
        let outcome = go(
            "Knows",
            e1(),
            Db {
                type_pin: Err("25006"),
                ..Db::good()
            },
        )
        .outcome;
        assert_eq!(
            outcome,
            json!({"outcome": "error", "class": "native", "sqlstate": "25006", "message": "Truss type reference failed"})
        );
    }

    #[test]
    fn relationship_reference_native_error_is_reported_with_its_sqlstate() {
        let outcome = go(
            "Knows",
            e1(),
            Db {
                rel_pin: Err("55P03"),
                ..Db::good()
            },
        )
        .outcome;
        assert_eq!(
            outcome,
            json!({"outcome": "refused", "code": "busy", "detail": {"message": "55P03"}})
        );
    }

    #[test]
    fn native_pin_error_stops_after_the_failed_prefetch_round() {
        let run = go(
            "Knows",
            e1(),
            Db {
                type_pin: Err("XX000"),
                ..Db::good()
            },
        );
        assert_eq!(run.rounds.len(), 2);
        assert_eq!(run.outcome["sqlstate"], "XX000");
        let run = go(
            "Knows",
            e1(),
            Db {
                rel_pin: Err("XX000"),
                ..Db::good()
            },
        );
        assert_eq!(run.rounds.len(), 2);
        assert_eq!(run.outcome["sqlstate"], "XX000");
    }

    #[test]
    fn refusals_in_the_faithful_order() {
        let refused = |relationship: &str, key: Value, message: &str, rounds: usize| {
            let run = go(relationship, key, Db::good());
            assert_eq!(
                run.outcome,
                json!({"outcome": "refused", "code": "invalid", "detail": {"message": message}})
            );
            assert_eq!(run.rounds.len(), rounds);
        };
        // No association: a relationship without one, or an unknown one, stops after the catalog.
        refused("Plain", e1(), "unknown association relationship", 1);
        refused("Nope", e1(), "unknown association relationship", 1);
        // The association check precedes the key check.
        refused("Nope", json!([]), "unknown association relationship", 1);
        // Key shape: exactly one string cell.
        refused("Knows", json!([]), "edge key is one string", 2);
        refused(
            "Knows",
            json!([{"kind": "integer", "text": "1"}]),
            "edge key is one string",
            2,
        );
        refused(
            "Knows",
            json!([{"kind": "string", "text": "a"}, {"kind": "string", "text": "b"}]),
            "edge key is one string",
            2,
        );
    }

    #[test]
    fn catalog_failure_and_malformed_rows() {
        let run = run(&SPEC, input("Knows", e1()), |_| Err("42P01"));
        assert_eq!(run.outcome["class"], "native");
        assert_eq!(run.outcome["sqlstate"], "42P01");
        // A row whose endpoint type is not a record type of the catalog.
        let mut row = edge_row_json("e1");
        row["source"]["typeId"] = json!("999");
        let run = go(
            "Knows",
            e1(),
            Db {
                edge: Ok(Some(b64(&row))),
                ..Db::good()
            },
        );
        assert_eq!(run.outcome["class"], "execution_obligation");
        // A row for an edge type with no pin.
        let mut row = edge_row_json("e1");
        row["relationshipId"] = json!("Other");
        let run = go(
            "Knows",
            e1(),
            Db {
                edge: Ok(Some(b64(&row))),
                ..Db::good()
            },
        );
        // Same pin answer for every relationship reference in this scripted database, so it projects.
        assert_eq!(run.outcome["outcome"], "ok");
        // An unreadable stored cell.
        let mut row = edge_row_json("e1");
        row["object"]["props"]["21"] = json!({"kind": "bogus"});
        let run = go(
            "Knows",
            e1(),
            Db {
                edge: Ok(Some(b64(&row))),
                ..Db::good()
            },
        );
        assert_eq!(run.outcome["class"], "execution_obligation");
        // Properties the catalog does not name are not projected.
        let mut row = edge_row_json("e1");
        row["object"]["props"]["99"] = json!({"kind": "string", "text": "hidden"});
        let run = go(
            "Knows",
            e1(),
            Db {
                edge: Ok(Some(b64(&row))),
                ..Db::good()
            },
        );
        assert_eq!(run.outcome["value"]["values"].as_array().unwrap().len(), 2);
        // A key property missing from the endpoint props is skipped.
        let mut row = edge_row_json("e1");
        row["source"]["props"] = json!({});
        let run = go(
            "Knows",
            e1(),
            Db {
                edge: Ok(Some(b64(&row))),
                ..Db::good()
            },
        );
        assert_eq!(run.outcome["value"]["source"]["key"], json!([]));
    }

    #[test]
    fn envelope_validation() {
        let bad = |input: Value| {
            let request = crate::truss_graph::plan::harness::request(&SPEC, input);
            let outcome: Value = serde_json::from_str(&compile_json(&request)).unwrap();
            assert_eq!(outcome["code"], "invalid_request", "{outcome}");
        };
        bad(json!({}));
        bad(json!({"type": {"document_id": "a", "module_id": "m", "record_id": "R"}, "key": []}));
        bad(
            json!({"type": {"document_id": "a", "module_id": "m", "relationship_id": "L"}, "key": "x"}),
        );
    }
}
