// SPDX-License-Identifier: MIT OR Apache-2.0
//! Tests of `graph.apply`: the differential translation vectors produced by
//! running Python's `GraphInterface._translate`, and scripted round transcripts.

use super::apply::{OPERATION, SPEC};
use super::catalog::fixture_catalog;
use super::encodings::graph_request_digest;
use super::group_result::tests as gr;
use super::native::b64;
use super::plan::harness::{routine, run, Answer, Run};
use super::program::Spec;
use super::values::admit_operations;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

fn vectors() -> Vec<Value> {
    serde_json::from_str(include_str!("golden/translate_vectors.json")).unwrap()
}

fn param(statement: &Value, index: usize) -> String {
    statement["params"][index]["value"]
        .as_str()
        .unwrap()
        .to_string()
}

struct Db {
    fixture: Value,
    context: Answer,
    original: Vec<Answer>,
    apply: Answer,
    recover: Answer,
    statements: Vec<Value>,
}

impl Db {
    fn new(fixture: &Value) -> Db {
        Db {
            fixture: fixture.clone(),
            context: Ok(Some(b64(&json!({
                "layoutProfile": gr::pin(), "mutationProfile": gr::pin(), "valueProfile": gr::pin(),
                "requestFingerprintProfile": gr::pin(), "authorizedScopeIdentity": "scope:1",
                "sourceEpoch": "7", "historyProfile": "h"})))),
            original: Vec::new(),
            apply: Err("XX000"),
            recover: Err("XX000"),
            statements: Vec::new(),
        }
    }

    fn answer(&mut self, statement: &Value) -> Answer {
        self.statements.push(statement.clone());
        let sql = statement["sql"].as_str().unwrap();
        match routine(sql).as_str() {
            "person_reader_catalog" => Ok(Some(b64(&fixture_catalog()))),
            "person_lookup_string_key" => {
                let key: Value = serde_json::from_slice(&STANDARD.decode(param(statement, 4)).unwrap()).unwrap();
                for (slot, node) in self.fixture["nodes"].as_object().unwrap() {
                    if serde_json::from_str::<Value>(slot).unwrap() == key {
                        let values: Vec<Value> = node["values"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| {
                                let cell = &v[1];
                                let flat = if cell["kind"] == "string" { cell["text"].clone() } else { cell.clone() };
                                json!([v[0], flat])
                            })
                            .collect();
                        let release = super::release::Release::from_input(&super::release::test_release_input()).unwrap();
                        return Ok(Some(b64(&json!({
                            "profile": "truss-python-scalar-object/0.4", "releaseId": release.id, "releaseSha256": release.sha256,
                            "documentId": statement["params"][0]["value"], "moduleId": statement["params"][1]["value"],
                            "recordId": statement["params"][2]["value"], "id": node["id"], "typeId": node["typeId"],
                            "definitionPin": node["pin"], "version": node["version"].to_string(), "catalogRevision": "2",
                            "recordRevision": "5", "createdAt": "x", "updatedAt": "y", "values": values, "retained": []}))));
                    }
                }
                Ok(None)
            }
            "person_group_type_reference" => Ok(self.fixture["typePins"][param(statement, 2)].as_str().map(|pin| {
                b64(&json!({"kind": "type", "definitionPin": pin, "typeId": "5", "authoredIdentity": "x",
                            "owner": {"documentId": "adoc", "moduleId": "m"}}))
            })),
            "person_group_relationship_reference" => Ok(self.fixture["relPins"][param(statement, 2)].as_str().map(|pin| {
                b64(&json!({"kind": "relationship", "definitionPin": pin, "relationshipId": "8", "authoredIdentity": "x",
                            "owner": {"documentId": "adoc", "moduleId": "m"}}))
            })),
            "person_graph_edge_by_key" => Ok(self.fixture["edges"].get(param(statement, 3)).map(b64)),
            "person_graph_incident_edges" => {
                let rows = self.fixture["incident"].get(param(statement, 0)).cloned().unwrap_or(json!([]));
                Ok(Some(b64(&json!({"edges": rows, "more": false}))))
            }
            "person_group_context" => self.context.clone(),
            "person_graph_original_request" => {
                if self.original.is_empty() {
                    Ok(None)
                } else {
                    self.original.remove(0)
                }
            }
            "person_apply_group" => self.apply.clone(),
            "person_recover_group_request" => self.recover.clone(),
            other => panic!("unexpected {other}"),
        }
    }
}

fn input(operations: &Value) -> Value {
    json!({"documents": [{"document_id": "adoc", "source_text": "module m {}"}], "operations": operations,
           "request_id": null, "actor": null, "now": null})
}

fn go(spec: &Spec, input: Value, db: &mut Db) -> Run {
    run(spec, input, |s| db.answer(s))
}

fn apply_statement(db: &Db) -> Option<&Value> {
    db.statements
        .iter()
        .find(|s| routine(s["sql"].as_str().unwrap()) == "person_apply_group")
}

fn refused(code: &str, message: &str) -> Value {
    json!({"outcome": "refused", "code": code, "detail": {"message": message}})
}

#[test]
fn translation_matches_the_python_reference() {
    for vector in vectors() {
        let name = vector["name"].as_str().unwrap();
        let mut db = Db::new(&vector["fixture"]);
        let run = go(&SPEC, input(&vector["operations"]), &mut db);
        if let Some(expected) = vector.get("refused") {
            let outcome = &run.outcome;
            assert_eq!(outcome["outcome"], "refused", "{name}: {outcome}");
            assert_eq!(outcome["code"], expected["kind"], "{name}: {outcome}");
            assert_eq!(outcome["detail"]["message"], expected["detail"], "{name}");
            match expected["index"].as_u64() {
                Some(i) => assert_eq!(outcome["detail"]["index"], i.to_string(), "{name}"),
                None => assert!(outcome["detail"].get("index").is_none(), "{name}"),
            }
            assert!(
                apply_statement(&db).is_none(),
                "{name}: no effect before a refusal"
            );
        } else {
            let statement =
                apply_statement(&db).unwrap_or_else(|| panic!("{name}: no apply: {}", run.outcome));
            let e3: Value =
                serde_json::from_slice(&STANDARD.decode(param(statement, 0)).unwrap()).unwrap();
            assert_eq!(e3["operations"], vector["group"], "{name}");
            assert_eq!(e3["interfaceVersion"], "truss-group-input/0.1.0");
            assert_eq!(e3["catalog"], json!({"selection": "current"}));
            assert_eq!(run.outcome["class"], "native", "{name}");
        }
    }
}

#[test]
fn an_unpatched_plan_lists_the_vector_counts() {
    // The plan counts only matter through the outcome; check them with a hand-built result.
    let vector = vectors()
        .into_iter()
        .find(|v| v["name"] == "put_edge_new_and_object_in_same_group")
        .unwrap();
    assert_eq!(vector["plan"], json!([[0, 1], [1, 2]]));
    let mut db = Db::new(&vector["fixture"]);
    let result = |op: &str, id: &str, alias: &str| {
        json!({"operation": op, "outcome": "created", "identity": gr::identity(id), "version": "1",
               "events": [gr::event(if id == "22" { "8200" } else { "8199" })], "alias": alias})
    };
    let mut semantic = gr::semantic_json();
    semantic["results"] = json!([
        result("create_object", "20", "graph-0"),
        result("create_object", "21", "graph-1-record"),
        result("create_edge", "22", "graph-1")
    ]);
    semantic["aliases"] = json!([]);
    let mut applied = gr::applied(Value::Null);
    applied["semantic"] = semantic;
    db.apply = Ok(Some(b64(&applied)));
    let run = go(&SPEC, input(&vector["operations"]), &mut db);
    let value = &run.outcome["value"];
    assert_eq!(value["kind"], "applied", "{}", run.outcome);
    assert_eq!(value["replayed"], false);
    assert_eq!(value["revision"], "8200");
    let results = value["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["index"], "0");
    assert_eq!(results[0]["identity"]["id"], "20");
    assert_eq!(results[0]["record_identity"], Value::Null);
    // put_edge: results are [object, edge]; the edge is primary and its version counts both.
    assert_eq!(results[1]["identity"]["id"], "22");
    assert_eq!(results[1]["record_identity"]["id"], "21");
    assert_eq!(results[1]["version"], "1");
    assert_eq!(results[1]["outcome"], "created");
    assert_eq!(
        results[1]["type"],
        json!({"document_id": "adoc", "module_id": "m", "relationship_id": "Knows"})
    );
}

fn put_zed() -> Value {
    json!([{"operation": "put_object", "type": {"document_id": "adoc", "module_id": "m", "record_id": "Person"},
            "key": [{"kind": "string", "text": "zed"}], "values": [], "expected": {"state": "any"}}])
}

fn base_fixture() -> Value {
    vectors()
        .into_iter()
        .find(|v| v["name"] == "create_object_with_integer_for_decimal")
        .unwrap()["fixture"]
        .clone()
}

#[test]
fn local_validation_precedes_every_read() {
    for (operations, message) in [
        (json!([]), "operations"),
        (json!("x"), "operations"),
        (json!([{"operation": "put_object"}]), "operation shape"),
    ] {
        let mut db = Db::new(&base_fixture());
        let run = go(&SPEC, input(&operations), &mut db);
        assert_eq!(run.outcome, refused("invalid", message));
        assert!(run.rounds.is_empty());
    }
    let mut request = input(&put_zed());
    request["request_id"] = json!("");
    let mut db = Db::new(&base_fixture());
    let run = go(&SPEC, request, &mut db);
    assert_eq!(run.outcome, refused("invalid", "request id"));
    assert!(run.rounds.is_empty());
}

#[test]
fn context_errors_and_native_unavailable_reasons() {
    let mut db = Db::new(&base_fixture());
    db.context = Err("P1403");
    assert_eq!(
        go(&SPEC, input(&put_zed()), &mut db).outcome,
        refused("authorization_denied", "")
    );
    for (reason, code) in [
        ("profile", "catalog_changed"),
        ("resource", "invalid"),
        ("observation", "busy"),
        ("request_not_observed", "catalog_changed"),
    ] {
        let mut db = Db::new(&base_fixture());
        db.apply = Ok(Some(b64(
            &json!({"outcome": "unavailable", "reason": reason}),
        )));
        let outcome = go(&SPEC, input(&put_zed()), &mut db).outcome;
        if reason == "request_not_observed" {
            // Without a request id the receipt reasons are malformed.
            assert_eq!(outcome["class"], "execution_obligation");
        } else {
            assert_eq!(outcome, refused(code, reason), "{reason}");
        }
    }
    let mut db = Db::new(&base_fixture());
    db.apply = Err("P1403");
    assert_eq!(
        go(&SPEC, input(&put_zed()), &mut db).outcome,
        refused("authorization_denied", "")
    );
}

#[test]
fn failed_operations_map_to_kinds_and_graph_indexes() {
    let vector = vectors()
        .into_iter()
        .find(|v| v["name"] == "put_edge_new_and_object_in_same_group")
        .unwrap();
    for (code, state, kind) in [
        ("key_conflict", "23505", "key_conflict"),
        ("expected_version", "P1003", "version_conflict"),
        ("not_found", "P1004", "not_found"),
        ("dependencies", "P1005", "has_edges"),
        ("invalid_input", "22023", "invalid"),
    ] {
        let mut db = Db::new(&vector["fixture"]);
        // Engine operation 2 is the create_edge of graph operation 1.
        db.apply = Ok(Some(b64(
            &json!({"outcome": "failed", "code": code, "nativeState": state, "operationIndex": "2"}),
        )));
        let outcome = go(&SPEC, input(&vector["operations"]), &mut db).outcome;
        assert_eq!(
            outcome,
            json!({"outcome": "refused", "code": kind, "detail": {"index": "1", "message": ""}}),
            "{code}"
        );
    }
    let mut db = Db::new(&vector["fixture"]);
    db.apply = Ok(Some(b64(
        &json!({"outcome": "failed", "code": "unauthorized_person", "nativeState": "P1403"}),
    )));
    assert_eq!(
        go(&SPEC, input(&vector["operations"]), &mut db).outcome,
        refused("authorization_denied", "")
    );
    // Invalid input without an index carries the whole native result text.
    let native = json!({"outcome": "failed", "code": "invalid_input", "nativeState": "22023"});
    let mut db = Db::new(&vector["fixture"]);
    db.apply = Ok(Some(b64(&native)));
    let outcome = go(&SPEC, input(&vector["operations"]), &mut db).outcome;
    assert_eq!(outcome, refused("invalid", &native.to_string()));
}

#[test]
fn pre_native_checks_come_after_translation_and_before_the_effect() {
    let fixture = base_fixture();
    let mut request = input(&put_zed());
    request["documents"] = json!([]);
    let mut db = Db::new(&fixture);
    assert_eq!(
        go(&SPEC, request, &mut db).outcome,
        refused("invalid", r#"{"code":"original_documents"}"#)
    );
    let mut request = input(&put_zed());
    request["documents"] =
        json!([{"document_id": "a", "source_text": "x"}, {"document_id": "a", "source_text": "y"}]);
    let mut db = Db::new(&fixture);
    assert_eq!(
        go(&SPEC, request, &mut db).outcome,
        refused("invalid", r#"{"code":"duplicate_documents"}"#)
    );
    // A top-level localTimestamp is not a container value.
    let local = json!([{"operation": "put_object", "type": {"document_id": "adoc", "module_id": "m", "record_id": "Person"},
        "key": [{"kind": "string", "text": "zed"}], "values": [["age", {"kind": "localTimestamp", "text": "2026-12-08T10:11:12.123456"}]],
        "expected": {"state": "any"}}]);
    let mut db = Db::new(&fixture);
    let outcome = go(&SPEC, input(&local), &mut db).outcome;
    // The reference's own value check refuses an undeclared kind before the engine does.
    assert_eq!(outcome["outcome"], "refused", "{outcome}");
    assert!(apply_statement(&db).is_none());
    // Oversized documents are unavailable resource.
    let mut request = input(&put_zed());
    request["documents"] = json!([{"document_id": "a", "source_text": "x".repeat(4_200_000)}]);
    let mut db = Db::new(&fixture);
    assert_eq!(
        go(&SPEC, request, &mut db).outcome,
        refused("invalid", "resource")
    );
}

#[test]
fn the_round_budget_keeps_two_rounds_for_the_retry() {
    let spec = Spec {
        max_rounds: 4,
        ..SPEC
    };
    let mut db = Db::new(&base_fixture());
    let outcome = go(&spec, input(&put_zed()), &mut db).outcome;
    assert_eq!(outcome, refused("invalid", "resource"));
    assert!(apply_statement(&db).is_none());
    let spec = Spec {
        max_rounds: 8,
        ..SPEC
    };
    let mut db = Db::new(&base_fixture());
    let outcome = go(&spec, input(&put_zed()), &mut db).outcome;
    assert_eq!(outcome["class"], "native");
    assert!(apply_statement(&db).is_some());
}

fn with_request(request_id: &str) -> Value {
    let mut request = input(&put_zed());
    request["request_id"] = json!(request_id);
    request
}

fn digest_of(operations: &Value) -> String {
    graph_request_digest(&admit_operations(operations).unwrap())
}

fn original_found(digest: &str, interface: &str) -> Answer {
    let input = json!({"interfaceVersion": interface,
        "assertedOrigin": {"kind": "map", "entries": [{"key": "truss.graph.request", "value": {"kind": "string", "text": digest}}]}});
    let request = json!({"state": "present", "identity": {"inputProfile": "truss-group-input/0.1.0", "requestId": "r-1"}});
    Ok(Some(b64(
        &json!({"outcome": "found", "inputBase64": b64(&input), "requestBase64": b64(&request),
                        "documentsBase64": b64(&json!([]))}),
    )))
}

fn replayed(token: &str) -> Answer {
    let mut semantic = gr::semantic_json();
    semantic["results"] = json!([{"operation": "create_object", "outcome": "created", "identity": gr::identity("10"),
                                  "version": "1", "events": [gr::event("8123")], "alias": "graph-0"}]);
    semantic["aliases"] = json!([]);
    let mut applied = gr::applied(json!(token));
    applied["semantic"] = semantic;
    Ok(Some(b64(&applied)))
}

#[test]
fn replay_of_a_found_original_recovers_the_group() {
    let digest = digest_of(&put_zed());
    let mut db = Db::new(&base_fixture());
    db.original = vec![original_found(&digest, "truss-group-input/0.1.0")];
    db.recover = replayed(&gr::token("5", "8123", "7"));
    let run = go(&SPEC, with_request("r-1"), &mut db);
    // The catalog is never read on the replay path; R5 then the recover effect.
    assert_eq!(run.rounds[0], ["person_graph_original_request"]);
    assert_eq!(run.rounds[1], ["person_recover_group_request"]);
    assert_eq!(run.rounds.len(), 2);
    let value = &run.outcome["value"];
    assert_eq!(value["kind"], "applied");
    assert_eq!(value["revision"], "8123");
    assert_eq!(value["results"][0]["outcome"], "created");
    assert_eq!(value["results"][0]["type"]["record_id"], "Person");
}

#[test]
fn replay_mismatches_and_frame_failures() {
    let digest = digest_of(&put_zed());
    let mut db = Db::new(&base_fixture());
    db.original = vec![original_found(&"0".repeat(64), "truss-group-input/0.1.0")];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome,
        refused("request_conflict", "")
    );
    let mut db = Db::new(&base_fixture());
    db.original = vec![original_found(&digest, "other/1")];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome,
        refused("invalid", r#"{"code":"frame_integrity"}"#)
    );
    let mut db = Db::new(&base_fixture());
    db.original = vec![Ok(Some(b64(&json!({"outcome": "expired"}))))];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome,
        refused("request_expired", "")
    );
    let mut db = Db::new(&base_fixture());
    db.original = vec![Err("P1403")];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome,
        refused("authorization_denied", "P1403")
    );
    let mut db = Db::new(&base_fixture());
    db.original = vec![Err("XX000")];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome["class"],
        "native"
    );
}

#[test]
fn truss_request_conflict_reread_preserves_native_error() {
    let digest = digest_of(&put_zed());
    let conflict = json!({"outcome": "failed", "code": "request_conflict", "nativeState": "P1001"});
    // None found on the retry: the conflict stands.
    let mut db = Db::new(&base_fixture());
    db.apply = Ok(Some(b64(&conflict)));
    let run = go(&SPEC, with_request("r-1"), &mut db);
    assert_eq!(run.outcome, refused("request_conflict", ""));
    let last = &run.rounds[run.rounds.len() - 1];
    assert_eq!(last, &["person_graph_original_request"]);
    assert_eq!(
        run.rounds
            .iter()
            .flatten()
            .filter(|r| *r == "person_graph_original_request")
            .count(),
        2
    );
    // Found on the retry: recover.
    let mut db = Db::new(&base_fixture());
    db.apply = Ok(Some(b64(&conflict)));
    db.original = vec![Ok(None), original_found(&digest, "truss-group-input/0.1.0")];
    let run = go(&SPEC, with_request("r-1"), &mut db);
    assert_eq!(
        run.rounds[run.rounds.len() - 1],
        ["person_recover_group_request"]
    );
    // Expired on the retry follows the reference: request_expired.
    let mut db = Db::new(&base_fixture());
    db.apply = Ok(Some(b64(&conflict)));
    db.original = vec![Ok(None), Ok(Some(b64(&json!({"outcome": "expired"}))))];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome,
        refused("request_expired", "")
    );
    // A native error on the retry is returned so the caller can decide whether to retry.
    let mut db = Db::new(&base_fixture());
    db.apply = Ok(Some(b64(&conflict)));
    db.original = vec![Ok(None), Err("XX001")];
    let outcome = go(&SPEC, with_request("r-1"), &mut db).outcome;
    assert_eq!(outcome["class"], "native");
    assert_eq!(outcome["sqlstate"], "XX001");
    let mut db = Db::new(&base_fixture());
    db.apply = Ok(Some(b64(&conflict)));
    db.original = vec![Ok(None), Ok(Some("malformed".to_string()))];
    assert_eq!(
        go(&SPEC, with_request("r-1"), &mut db).outcome["class"],
        "execution_obligation"
    );
}

#[test]
fn the_operation_name_is_graph_apply() {
    assert_eq!(OPERATION, "graph.apply");
}
