// SPDX-License-Identifier: MIT OR Apache-2.0

use serde::Deserialize;
use serde_json::{json, value::RawValue, Map, Value};

pub const PROTOCOL: &str = "truss-host/0.3";
pub const PROTOCOL_V2: &str = "truss-host/0.2";
pub const PROTOCOL_V1: &str = "truss-host/0.1";
const MAX_INPUT_BYTES: usize = 1 << 20;

pub const OPERATIONS: &[&str] = &[
    #[cfg(feature = "truss-admin")]
    "compile_truss_module_access_grant_json",
    #[cfg(feature = "truss-admin")]
    "check_truss_module_access_grant_json",
    #[cfg(feature = "truss-admin")]
    "compile_truss_catalog_accept_json",
    #[cfg(feature = "truss-admin")]
    "check_truss_catalog_accept_json",
    #[cfg(feature = "truss-admin")]
    "compile_truss_installation_install_json",
    #[cfg(feature = "truss-admin")]
    "check_truss_installation_install_json",
    "compile_truss_installation_inspect_json",
    "check_truss_installation_inspect_json",
    "compile_truss_object_read_by_key_json",
    "check_truss_object_read_by_key_json",
    "compile_truss_edge_read_by_key_json",
    "check_truss_edge_read_by_key_json",
    "compile_truss_records_read_json",
    "check_truss_records_read_json",
    "compile_truss_edges_neighborhood_json",
    "check_truss_edges_neighborhood_json",
    "compile_truss_graph_apply_json",
    "check_truss_graph_apply_json",
    "compile_truss_history_revisions_json",
    "check_truss_history_revisions_json",
    "compile_truss_feed_read_after_json",
    "check_truss_feed_read_after_json",
    "compile_truss_graph_closure_inspect_json",
    "check_truss_graph_closure_inspect_json",
    "compile_truss_graph_changes_json",
    "check_truss_graph_changes_json",
    "check_truss_graph_changes_row_json",
    "compile_truss_graph_reset_positions_json",
    "check_truss_graph_reset_positions_json",
    "compile_truss_graph_replace_json",
    "check_truss_graph_replace_json",
    "compile_truss_graph_apply_batch_json",
    "check_truss_graph_apply_batch_json",
];

fn accepts_protocol(value: Option<&str>) -> bool {
    matches!(value, Some(PROTOCOL | PROTOCOL_V2 | PROTOCOL_V1))
}

const INSTALLATION_RELATIONS: [&str; 6] = [
    "schema_head",
    "schema_rev",
    "schema_doc",
    "catalog_acceptance_report",
    "installation_marker",
    "object",
];

fn outcome_error(class: &str, message: &str) -> Value {
    json!({"outcome": "error", "class": class, "message": message})
}

fn refused(code: &str, message: &str) -> Value {
    json!({"outcome": "refused", "code": code, "detail": {"message": message}})
}

fn parse_bounded(raw: &str) -> Option<Value> {
    if raw.len() > MAX_INPUT_BYTES {
        return None;
    }
    serde_json::from_str(raw).ok()
}

pub(crate) fn digest(program_without_digest: &Value) -> String {
    let canonical = weft_core::mutation::canonical(program_without_digest);
    format!("sha256:{}", weft_core::json::sha256(canonical.as_bytes()))
}

pub(crate) fn seal_program(program: Map<String, Value>) -> Value {
    let mut sealed = Value::Object(program);
    sealed["digest"] = Value::String(digest(&sealed));
    sealed
}

#[cfg(test)]
pub(crate) fn seal_value(mut program: Value) -> Value {
    if let Some(object) = program.as_object_mut() {
        object.remove("digest");
    }
    let Value::Object(object) = program else {
        return program;
    };
    seal_program(object)
}

fn seal(program: Map<String, Value>) -> Value {
    json!({ "program": seal_program(program) })
}

fn verify_program(program: &Value, operation: &str) -> Result<(), Value> {
    let object = program
        .as_object()
        .ok_or_else(|| outcome_error("execution_obligation", "Program object required"))?;
    if !accepts_protocol(object.get("protocol").and_then(Value::as_str))
        || object.get("operation").and_then(Value::as_str) != Some(operation)
    {
        return Err(outcome_error(
            "execution_obligation",
            "Program protocol or operation mismatch",
        ));
    }
    if !verify_digest(object) {
        return Err(outcome_error(
            "execution_obligation",
            "Program digest mismatch",
        ));
    }
    Ok(())
}

pub(crate) fn verify_digest(object: &Map<String, Value>) -> bool {
    let Some(claimed) = object.get("digest").and_then(Value::as_str) else {
        return false;
    };
    let canonical = weft_core::mutation::canonical_object(
        object.iter().filter(|(key, _)| *key != "digest")
            .map(|(key, value)| (key.as_str(), value)),
    );
    claimed == format!("sha256:{}", weft_core::json::sha256(canonical.as_bytes()))
}

fn statement_error(error: &Value) -> Value {
    let class = error.get("class").and_then(Value::as_str).unwrap_or("");
    match class {
        "native" => {
            let sqlstate = error.get("sqlstate").and_then(Value::as_str).unwrap_or("");
            let valid = sqlstate.len() == 5 && sqlstate.bytes().all(|b| b.is_ascii_alphanumeric());
            if !valid {
                outcome_error("execution_obligation", "Native error requires a SQLSTATE")
            } else if sqlstate == "P1403" {
                json!({"outcome": "refused", "code": "authorization_denied", "detail": {}})
            } else {
                json!({"outcome": "error", "class": "native", "sqlstate": sqlstate,
                       "message": "Native database error"})
            }
        }
        "transport_lost" | "cancelled" | "deadline" => {
            json!({"outcome": "error", "class": class, "message": "Statement did not complete"})
        }
        _ => outcome_error("execution_obligation", "Unknown statement error class"),
    }
}

fn empty_input_request(request: &str, operation: &str) -> Result<String, Value> {
    let value = parse_bounded(request)
        .ok_or_else(|| refused("invalid_request", "Bounded JSON request required"))?;
    let object = value
        .as_object()
        .ok_or_else(|| refused("invalid_request", "Request object required"))?;
    let keys_ok = object.len() == 3
        && object.contains_key("protocol")
        && object.contains_key("operation")
        && object.contains_key("input");
    if !keys_ok {
        return Err(refused(
            "invalid_request",
            "Request requires exactly protocol, operation and input",
        ));
    }
    if !accepts_protocol(object["protocol"].as_str()) {
        return Err(refused(
            "unsupported_protocol",
            "Unsupported truss-host protocol",
        ));
    }
    if object["operation"].as_str() != Some(operation) {
        return Err(refused("invalid_request", "Operation mismatch"));
    }
    if object["input"].as_object().map(Map::is_empty) != Some(true) {
        return Err(refused(
            "invalid_request",
            "Operation input must be an empty object",
        ));
    }
    Ok(object["protocol"].as_str().unwrap_or(PROTOCOL).to_string())
}

fn installation_inspect_sql() -> String {
    let relations = INSTALLATION_RELATIONS
        .iter()
        .map(|name| {
            format!(
                "(SELECT c.relkind::pg_catalog.text FROM pg_catalog.pg_class c \
JOIN pg_catalog.pg_namespace n ON n.oid OPERATOR(pg_catalog.=) c.relnamespace \
WHERE n.nspname OPERATOR(pg_catalog.=) 'truss' AND c.relname OPERATOR(pg_catalog.=) '{name}')"
            )
        })
        .collect::<Vec<_>>()
        .join(",\n");
    format!(
        "SELECT\n EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname OPERATOR(pg_catalog.=) 'truss')::pg_catalog.text,\n{relations}"
    )
}

pub fn compile_truss_installation_inspect_json(request: &str) -> String {
    const OPERATION: &str = "installation.inspect";
    let protocol = match empty_input_request(request, OPERATION) {
        Ok(protocol) => protocol,
        Err(outcome) => return outcome.to_string(),
    };
    let mut program = Map::new();
    program.insert("protocol".into(), json!(protocol));
    program.insert("operation".into(), json!(OPERATION));
    program.insert("round".into(), json!(1));
    program.insert("max_rounds".into(), json!(1));
    program.insert(
        "statements".into(),
        json!([{ "sql": installation_inspect_sql(), "params": [],
                 "columns": 1 + INSTALLATION_RELATIONS.len() }]),
    );
    program.insert(
        "obligations".into(),
        json!(["text_results", "operation_savepoint"]),
    );
    seal(program).to_string()
}

fn decode_installation_rows(rows: &Value) -> Result<Value, Value> {
    let invalid = || {
        outcome_error(
            "execution_obligation",
            "Invalid installation footprint response",
        )
    };
    let rows = rows.as_array().ok_or_else(invalid)?;
    if rows.len() != 1 {
        return Err(invalid());
    }
    let cells = rows[0].as_array().ok_or_else(invalid)?;
    if cells.len() != 1 + INSTALLATION_RELATIONS.len() {
        return Err(invalid());
    }
    let present = match cells[0].as_str() {
        Some("true") => true,
        Some("false") => false,
        _ => return Err(invalid()),
    };
    let mut relations = Vec::with_capacity(INSTALLATION_RELATIONS.len());
    for (name, cell) in INSTALLATION_RELATIONS.iter().zip(&cells[1..]) {
        let kind = match cell {
            Value::Null => Value::Null,
            Value::String(kind) if kind.chars().count() == 1 => Value::String(kind.clone()),
            _ => return Err(invalid()),
        };
        relations.push(json!({"name": name, "kind": kind}));
    }
    if !present && relations.iter().any(|relation| !relation["kind"].is_null()) {
        return Err(outcome_error(
            "execution_obligation",
            "Inconsistent installation footprint response",
        ));
    }
    Ok(json!({
        "namespace_present": present,
        "relations": relations,
        "readiness": "unverified",
        "scope": "current_snapshot_catalog_footprint",
    }))
}

pub fn check_truss_installation_inspect_json(program: &str, results: &str) -> String {
    const OPERATION: &str = "installation.inspect";
    let (Some(program), Some(results)) = (parse_bounded(program), parse_bounded(results)) else {
        return outcome_error(
            "execution_obligation",
            "Bounded JSON program and results required",
        )
        .to_string();
    };
    if let Err(outcome) = verify_program(&program, OPERATION) {
        return outcome.to_string();
    }
    let statements = match results.get("statements").and_then(Value::as_array) {
        Some(statements) if statements.len() == 1 => statements,
        _ => {
            return outcome_error("execution_obligation", "One statement result required")
                .to_string()
        }
    };
    let result = &statements[0];
    if let Some(error) = result.get("error") {
        return statement_error(error).to_string();
    }
    match result.get("rows").map(decode_installation_rows) {
        Some(Ok(value)) => json!({"outcome": "ok", "value": value}).to_string(),
        Some(Err(outcome)) => outcome.to_string(),
        None => outcome_error("execution_obligation", "Statement rows required").to_string(),
    }
}

fn call_graph_check(input: &str, check: fn(&str, &str) -> String) -> String {
    const BOUND: usize = (64 + 48) << 20;
    #[derive(Deserialize)]
    #[serde(bound(deserialize = "'de: 'a"))]
    struct CheckInput<'a> {
        program: &'a RawValue,
        results: &'a RawValue,
    }
    if weft_core::json::validate_json_bounded(input, BOUND + 1024, 132, BOUND).is_err() {
        return outcome_error("execution_obligation", "Bounded JSON input required").to_string();
    }
    let value = if input.trim_start().starts_with('{') {
        serde_json::from_str::<CheckInput>(input).ok()
    } else {
        None
    };
    let Some(value) = value else {
        return outcome_error(
            "execution_obligation",
            "Check input requires program and results",
        )
        .to_string();
    };
    fn compact_if_over_bound<'a>(
        raw: &'a str,
        bound: usize,
    ) -> Result<std::borrow::Cow<'a, str>, ()> {
        if raw.len() <= bound {
            return Ok(std::borrow::Cow::Borrowed(raw));
        }
        weft_core::json::checked_json_bounded(raw, BOUND + 1024, 132, BOUND)
            .map(|value| std::borrow::Cow::Owned(value.to_string()))
            .map_err(|_| ())
    }
    let (Ok(program), Ok(results)) = (
        compact_if_over_bound(value.program.get(), 64 << 20),
        compact_if_over_bound(value.results.get(), 48 << 20),
    ) else {
        return outcome_error("execution_obligation", "Bounded JSON input required").to_string();
    };
    check(&program, &results)
}

pub fn call_json(name: &str, input: &str) -> String {
    for pair in crate::truss_graph::PAIRS {
        if name == pair.compile_name {
            return (pair.compile)(input);
        }
        if name == pair.check_name {
            return call_graph_check(input, pair.check);
        }
    }
    match name {
        "check_truss_graph_changes_row_json" => crate::truss_graph::copy::call_row_json(input),
        "compile_truss_installation_inspect_json" => compile_truss_installation_inspect_json(input),
        "check_truss_installation_inspect_json" => {
            let Some(value) = parse_bounded(input) else {
                return outcome_error("execution_obligation", "Bounded JSON input required")
                    .to_string();
            };
            match (value.get("program"), value.get("results")) {
                (Some(program), Some(results)) => check_truss_installation_inspect_json(
                    &program.to_string(),
                    &results.to_string(),
                ),
                _ => outcome_error(
                    "execution_obligation",
                    "Check input requires program and results",
                )
                .to_string(),
            }
        }
        _ => refused("unknown_operation", "Unknown Weft operation").to_string(),
    }
}

#[cfg(test)]
mod tests {
    // @covers US-050-AC1 US-050-AC2 US-050-AC4
    use super::*;

    fn request() -> String {
        json!({"protocol": PROTOCOL, "operation": "installation.inspect", "input": {}}).to_string()
    }

    fn program() -> Value {
        let compiled: Value =
            serde_json::from_str(&compile_truss_installation_inspect_json(&request())).unwrap();
        compiled["program"].clone()
    }

    fn check(rows: Value) -> Value {
        let results = json!({"statements": [{"rows": rows}]});
        serde_json::from_str(&check_truss_installation_inspect_json(
            &program().to_string(),
            &results.to_string(),
        ))
        .unwrap()
    }

    #[test]
    fn compile_emits_one_text_statement_with_obligations() {
        let program = program();
        let statement = &program["statements"][0];
        assert_eq!(program["statements"].as_array().unwrap().len(), 1);
        assert_eq!(statement["columns"], 7);
        assert_eq!(statement["params"], json!([]));
        let sql = statement["sql"].as_str().unwrap();
        assert!(sql.contains("pg_catalog.pg_namespace"));
        assert_eq!(sql.matches("::pg_catalog.text").count(), 7);
        assert_eq!(
            program["obligations"],
            json!(["text_results", "operation_savepoint"])
        );
        assert!(program["digest"].as_str().unwrap().starts_with("sha256:"));
    }

    #[test]
    fn compile_refuses_bad_envelopes() {
        for bad in [
            "not json".to_string(),
            json!({"protocol": "truss-host/9.0", "operation": "installation.inspect", "input": {}}).to_string(),
            json!({"protocol": PROTOCOL, "operation": "object.read", "input": {}}).to_string(),
            json!({"protocol": PROTOCOL, "operation": "installation.inspect", "input": {"x": 1}}).to_string(),
            json!({"protocol": PROTOCOL, "operation": "installation.inspect", "input": {}, "extra": 1}).to_string(),
        ] {
            let outcome: Value =
                serde_json::from_str(&compile_truss_installation_inspect_json(&bad)).unwrap();
            assert_eq!(outcome["outcome"], "refused", "{bad}");
        }
    }

    #[test]
    fn check_absent() {
        let outcome = check(json!([["false", null, null, null, null, null, null]]));
        assert_eq!(outcome["outcome"], "ok");
        assert_eq!(outcome["value"]["namespace_present"], false);
        assert!(outcome["value"]["relations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|relation| relation["kind"].is_null()));
        assert_eq!(outcome["value"]["readiness"], "unverified");
    }

    #[test]
    fn check_partial() {
        let outcome = check(json!([["true", "r", null, null, null, null, "v"]]));
        assert_eq!(outcome["outcome"], "ok");
        let relations = outcome["value"]["relations"].as_array().unwrap();
        assert_eq!(relations[0], json!({"name": "schema_head", "kind": "r"}));
        assert_eq!(relations[5], json!({"name": "object", "kind": "v"}));
        assert!(relations[1]["kind"].is_null());
    }

    #[test]
    fn check_rejects_malformed_rows() {
        for rows in [
            json!([]),
            json!([["false", null, null, null, null, null]]),
            json!([["yes", null, null, null, null, null, null]]),
            json!([["true", "rr", null, null, null, null, null]]),
            json!([["false", "r", null, null, null, null, null]]),
            json!([["true", 1, null, null, null, null, null]]),
            json!([
                ["false", null, null, null, null, null, null],
                ["false", null, null, null, null, null, null]
            ]),
        ] {
            let outcome = check(rows.clone());
            assert_eq!(outcome["outcome"], "error", "{rows}");
            assert_eq!(outcome["class"], "execution_obligation", "{rows}");
        }
    }

    #[test]
    fn check_rejects_tampered_program() {
        let mut tampered = program();
        tampered["statements"][0]["sql"] = json!("SELECT 'true'");
        let results =
            json!({"statements": [{"rows": [["false", null, null, null, null, null, null]]}]});
        let outcome: Value = serde_json::from_str(&check_truss_installation_inspect_json(
            &tampered.to_string(),
            &results.to_string(),
        ))
        .unwrap();
        assert_eq!(outcome["class"], "execution_obligation");
    }

    #[test]
    fn check_maps_statement_errors() {
        let run = |error: Value| -> Value {
            let results = json!({"statements": [{"error": error}]});
            serde_json::from_str(&check_truss_installation_inspect_json(
                &program().to_string(),
                &results.to_string(),
            ))
            .unwrap()
        };
        assert_eq!(
            run(json!({"class": "native", "sqlstate": "P1403"}))["code"],
            "authorization_denied"
        );
        let native = run(json!({"class": "native", "sqlstate": "42501"}));
        assert_eq!(
            (native["outcome"].as_str(), native["sqlstate"].as_str()),
            (Some("error"), Some("42501"))
        );
        assert_eq!(
            run(json!({"class": "transport_lost"}))["class"],
            "transport_lost"
        );
        assert_eq!(
            run(json!({"class": "bogus"}))["class"],
            "execution_obligation"
        );
    }

    #[test]
    fn call_json_dispatches() {
        let compiled: Value = serde_json::from_str(&call_json(
            "compile_truss_installation_inspect_json",
            &request(),
        ))
        .unwrap();
        let input = json!({"program": compiled["program"],
                           "results": {"statements": [{"rows": [["false", null, null, null, null, null, null]]}]}});
        let outcome: Value = serde_json::from_str(&call_json(
            "check_truss_installation_inspect_json",
            &input.to_string(),
        ))
        .unwrap();
        assert_eq!(outcome["outcome"], "ok");
        let unknown: Value = serde_json::from_str(&call_json("nope", "{}")).unwrap();
        assert_eq!(unknown["code"], "unknown_operation");
    }

    #[test]
    fn protocol_one_is_accepted_for_installation_inspect_and_echoed() {
        let old =
            json!({"protocol": PROTOCOL_V1, "operation": "installation.inspect", "input": {}})
                .to_string();
        let compiled: Value =
            serde_json::from_str(&compile_truss_installation_inspect_json(&old)).unwrap();
        assert_eq!(compiled["program"]["protocol"], PROTOCOL_V1);
        let results =
            json!({"statements": [{"rows": [["false", null, null, null, null, null, null]]}]});
        let outcome: Value = serde_json::from_str(&check_truss_installation_inspect_json(
            &compiled["program"].to_string(),
            &results.to_string(),
        ))
        .unwrap();
        assert_eq!(outcome["outcome"], "ok");
        let bad =
            json!({"protocol": "truss-host/0.4", "operation": "installation.inspect", "input": {}})
                .to_string();
        let refused: Value =
            serde_json::from_str(&compile_truss_installation_inspect_json(&bad)).unwrap();
        assert_eq!(refused["code"], "unsupported_protocol");
    }

    #[test]
    fn shared_embedding_transcript() {
        let transcript: Value = serde_json::from_str(include_str!(
            "../../../tests/truss-host/protocol-transcript.json"
        ))
        .unwrap();
        assert_eq!(PROTOCOL, transcript["protocol"]);
        for case in transcript["cases"].as_array().unwrap() {
            let raw = call_json(case["name"].as_str().unwrap(), &case["input"].to_string());
            #[cfg(not(feature = "truss-admin"))]
            if matches!(
                case["input"]["operation"].as_str(),
                Some("installation.install" | "catalog.accept" | "module_access.grant")
            ) {
                assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["code"], "unknown_operation");
                continue;
            }
            if let Some(hash) = case["responseSha256"].as_str() {
                assert_eq!(
                    weft_core::json::sha256(raw.as_bytes()),
                    hash,
                    "{}",
                    case["id"]
                );
            }
            let result: Value = serde_json::from_str(&raw).unwrap();
            if let Some(protocol) = case.get("programProtocol").and_then(Value::as_str) {
                assert_eq!(result["program"]["protocol"], protocol, "{}", case["id"]);
            }
            if let Some(expected) = case.get("expectedObligations") {
                let program = &result["program"];
                assert_eq!(&program["obligations"], expected, "{}", case["id"]);
                assert_eq!(program["round"], 1);
                assert_eq!(program["max_rounds"], case["expectedMaxRounds"].as_u64().unwrap_or(1));
                assert_eq!(program["setup"]["columns"], 1);
            }
            if let Some(expected) = case.get("expectedOutcome").and_then(Value::as_str) {
                assert_eq!(result["outcome"], expected, "{}", case["id"]);
            }
            if let Some(expected) = case.get("expectedCode").and_then(Value::as_str) {
                assert_eq!(result["code"], expected, "{}", case["id"]);
            }
            if let Some(expected) = case.get("expectedClass").and_then(Value::as_str) {
                assert_eq!(result["class"], expected, "{}", case["id"]);
            }
        }
    }

    #[test]
    fn transaction_setup_is_sealed_and_runs_only_before_round_one() {
        let transcript: Value = serde_json::from_str(include_str!(
            "../../../tests/truss-host/protocol-transcript.json"
        ))
        .unwrap();
        let case = transcript["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "object.read_by_key-v02-round2")
            .unwrap();
        let first = transcript["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "object.read_by_key-v02-program")
            .unwrap();
        let mut request = first["input"].clone();
        request["protocol"] = json!(PROTOCOL);
        let response: Value = serde_json::from_str(&call_json(
            "compile_truss_object_read_by_key_json",
            &request.to_string(),
        ))
        .unwrap();
        let program = &response["program"];
        assert_eq!(
            program["setup"],
            json!({"sql":"SELECT pg_catalog.set_config('truss.runtime_digest',$1::pg_catalog.text,true)",
                   "params":[{"family":"text","value":program["statements"][0]["params"][1]["value"]}],
                   "columns":1})
        );
        assert_eq!(
            program["obligations"],
            json!(["text_results", "transaction_setup", "operation_savepoint"])
        );
        let run = |program: &Value| -> Value {
            serde_json::from_str(&call_json(
                "check_truss_object_read_by_key_json",
                &json!({"program":program, "results":case["input"]["results"]}).to_string(),
            ))
            .unwrap()
        };
        let second = run(program);
        let next = &second["program"];
        assert_eq!(next["round"], 2, "{second}");
        assert_eq!(next["protocol"], PROTOCOL);
        assert_eq!(
            next["obligations"],
            json!(["text_results", "operation_savepoint"])
        );
        assert!(next.get("setup").is_none());
        let mut tampered = program.clone();
        tampered["setup"]["sql"] = json!("SELECT 'other setup'");
        assert_eq!(run(&tampered)["message"], "Program digest mismatch");
    }

    #[test]
    fn call_json_dispatches_the_graph_reads() {
        let bad = json!({"protocol": PROTOCOL_V1, "operation": "object.read_by_key", "input": {}})
            .to_string();
        let refused: Value =
            serde_json::from_str(&call_json("compile_truss_object_read_by_key_json", &bad))
                .unwrap();
        assert_eq!(refused["outcome"], "refused");
        let bad =
            json!({"protocol": PROTOCOL, "operation": "edge.read_by_key", "input": {}}).to_string();
        let refused: Value =
            serde_json::from_str(&call_json("compile_truss_edge_read_by_key_json", &bad)).unwrap();
        assert_eq!(refused["outcome"], "refused");
        let checked: Value =
            serde_json::from_str(&call_json("check_truss_edge_read_by_key_json", "{}")).unwrap();
        assert_eq!(checked["outcome"], "error");
        assert!(call_json("check_truss_edge_read_by_key_json", " \n[{},{}]").contains("Check input requires program and results"));
    }

    fn binding_names(source: &str) -> std::collections::BTreeSet<String> {
        let mut names = std::collections::BTreeSet::new();
        for (start, _) in source.match_indices("_truss_") {
            let begin = source[..start]
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .map_or(0, |i| i + 1);
            let end = source[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .map_or(source.len(), |i| start + i);
            let name = &source[begin..end];
            let called_by_path = source[..begin].ends_with("::");
            if !called_by_path && (name.starts_with("compile_truss_") || name.starts_with("check_truss_")) {
                names.insert(name.to_string());
            }
        }
        names
    }

    #[test]
    fn python_and_wasm_export_every_operation_and_only_listed_extras() {
        let bindings = [
            (
                "weft-python",
                &[include_str!("../../weft-python/src/lib.rs")][..],
                &["compile_truss_postgresql_json", "compile_truss_runtime_json", "compile_truss_runtime_page_json"][..],
            ),
            (
                "weft-wasm",
                &[include_str!("../../weft-wasm/src/lib.rs"), include_str!("../../weft-wasm/src/full.rs")][..],
                &["compile_truss_runtime_json", "compile_truss_runtime_page_json", "compile_truss_copy_json", "check_truss_copy_json"][..],
            ),
        ];
        for (binding, sources, extras) in bindings {
            let names: std::collections::BTreeSet<String> =
                sources.iter().flat_map(|source| binding_names(source)).collect();
            for operation in OPERATIONS {
                assert!(names.contains(*operation), "{binding} does not export {operation}");
            }
            for name in &names {
                assert!(
                    OPERATIONS.contains(&name.as_str()) || extras.contains(&name.as_str()),
                    "{binding} exports {name}, which is neither a host operation nor a listed extra"
                );
            }
            for extra in extras {
                assert!(names.contains(*extra), "{binding} no longer exports listed extra {extra}");
            }
        }
    }

    #[test]
    fn operations_list_every_pair() {
        for pair in crate::truss_graph::PAIRS {
            assert!(
                OPERATIONS.contains(&pair.compile_name),
                "{}",
                pair.compile_name
            );
            assert!(OPERATIONS.contains(&pair.check_name), "{}", pair.check_name);
        }
        assert!(OPERATIONS.contains(&"check_truss_graph_changes_row_json"));
        assert_eq!(OPERATIONS.len(), 3 + 2 * crate::truss_graph::PAIRS.len());
    }
}
