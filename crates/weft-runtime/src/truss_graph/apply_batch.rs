// SPDX-License-Identifier: MIT OR Apache-2.0
//! Bounded copy-store writes (CONTRACT-020 §14.4).

use super::copy::{has_members, native};
use super::native::payload_json;
use super::program::{self, obligation, Cx, Entry, Flow, Spec, Stop};
use super::replace::{has_nul, item, reference};
use super::statement::{Args, Cast};
use super::values::parse_decimal;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};
use weft_core::mutation::canonical_object;

pub const OPERATION: &str = "graph.apply_batch";
const EFFECT: &str = "apply_batch";
const ARRAYS: [&str; 4] = ["putNodes", "putLinks", "deleteNodes", "deleteLinks"];
const COUNTS: [&str; 4] = ["created", "changed", "deleted", "unchanged"];
const MAX_BATCH_BYTES: usize = 2 << 20;
const MAX_OPERATIONS: usize = 2048;
const MAX_PAYLOAD_BYTES: usize = 64 << 10;
// Room for base64, escaped PostgreSQL line breaks, and the results envelope.
const MAX_RESULTS_BYTES: usize = 96 << 10;

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 1,
    max_request_bytes: 2 * MAX_BATCH_BYTES + 1_398_104 + (64 << 10),
    normalize,
    plan,
};

pub(super) fn too_large() -> Value {
    json!({"outcome":"refused","code":"too_large",
           "detail":{"diagnostics":[],"truncated":false}})
}

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let bad = || program::refused_envelope("invalid_request", "Invalid graph apply batch input");
    if !has_members(input, &ARRAYS) {
        return Err(bad());
    }
    let mut count = 0;
    for name in ARRAYS {
        count += input[name].as_array().ok_or_else(bad)?.len();
    }
    if count == 0 {
        return Err(bad());
    }
    if count > MAX_OPERATIONS {
        return Err(too_large());
    }
    for name in ARRAYS {
        let link = matches!(name, "putLinks" | "deleteLinks");
        let entries = input[name].as_array().expect("checked array");
        if !entries.iter().all(|entry| {
            !has_nul(entry)
                && if matches!(name, "putNodes" | "putLinks") {
                    item(entry, link)
                } else {
                    entry.as_object().is_some_and(|object| {
                        has_members(object, &["type", "key"]) && reference(object, link)
                    })
                }
        }) {
            return Err(bad());
        }
    }
    let version = json!("truss-graph-apply-batch/0.1.0");
    let batch = canonical_object(
        [("interfaceVersion", &version)]
            .into_iter()
            .chain(ARRAYS.map(|name| (name, &input[name]))),
    );
    if batch.len() > MAX_BATCH_BYTES {
        return Err(too_large());
    }
    Ok(json!({"batch": STANDARD.encode(batch)}))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    if cx.round > 1 && cx.effect_round(EFFECT) != Some(1) {
        return Err(obligation(
            "Graph apply batch result does not match the effect",
        ));
    }
    let entry = cx.effect(EFFECT, || {
        let mut args = Args::new();
        args.bytea_base64(cx.input["batch"].as_str().expect("normalized batch"))
            .text(&cx.release.id)
            .text(&cx.release.sha256);
        args.call("person_graph_apply_batch", Cast::Base64)
    })?;
    let bad = || obligation("Invalid graph apply batch response");
    let payload = match entry {
        Entry::Native(state) => return Err(native(&state, "Truss graph apply batch failed")),
        Entry::Cell(Some(cell)) => payload_json(&cell, MAX_PAYLOAD_BYTES).map_err(|_| bad())?,
        Entry::Cell(None) => return Err(bad()),
    };
    let Value::Object(mut object) = payload else {
        return Err(bad());
    };
    match object.remove("outcome").as_ref().and_then(Value::as_str) {
        Some("applied") if valid_counts(&object) => {
            object.insert("kind".into(), json!("applied"));
            Ok(Value::Object(object))
        }
        Some("refused") => {
            let reason = object.remove("reason").ok_or_else(bad)?;
            let reason = reason.as_str().ok_or_else(bad)?;
            if !valid_refusal(reason, &object) {
                return Err(bad());
            }
            Err(Stop::Done(
                json!({"outcome":"refused","code":reason,"detail":object}),
            ))
        }
        _ => Err(bad()),
    }
}

fn valid_counts(counts: &Map<String, Value>) -> bool {
    if !has_members(counts, &COUNTS) {
        return false;
    }
    let total = counts.values().try_fold(0u128, |total, count| {
        total.checked_add(parse_decimal(count.as_str()?)?)
    });
    total.is_some_and(|total| (1..=MAX_OPERATIONS as u128).contains(&total))
}

fn valid_refusal(reason: &str, detail: &Map<String, Value>) -> bool {
    if !has_members(detail, &["diagnostics", "truncated"]) {
        return false;
    }
    let (Some(entries), Some(truncated)) = (
        detail["diagnostics"].as_array(),
        detail["truncated"].as_bool(),
    ) else {
        return false;
    };
    match reason {
        "busy" | "second_write" | "work_limit" => return entries.is_empty() && !truncated,
        "invalid" | "duplicate" | "missing_end" | "has_edges" | "multiplicity" | "too_large" => {}
        _ => return false,
    }
    let mut previous = None;
    entries.len() <= 100
        && (!entries.is_empty() || reason == "too_large")
        && entries.iter().all(|entry| {
            let Some(position) = diagnostic_position(entry, reason, truncated) else {
                return false;
            };
            previous
                .replace(position)
                .is_none_or(|last| last < position)
        })
}

fn diagnostic_position(entry: &Value, reason: &str, truncated: bool) -> Option<(usize, u64)> {
    let entry = entry.as_object()?;
    let array = entry.get("array")?.as_str()?;
    let index = entry.get("index")?.as_u64()?;
    if index >= MAX_OPERATIONS as u64 {
        return None;
    }
    let valid = match reason {
        "invalid" | "missing_end" => {
            (reason != "missing_end" || array == "putLinks")
                && match entry.get("fields") {
                    Some(fields) => entry.len() == 3 && valid_fields(fields),
                    None => truncated && entry.len() == 2,
                }
        }
        "multiplicity" => {
            matches!(
                entry.get("side").and_then(Value::as_str),
                Some("source" | "target")
            ) && match entry.get("relationship") {
                Some(relationship) => {
                    entry.len() == 4
                        && relationship.as_array().is_some_and(|parts| {
                            parts.len() == 3 && parts.iter().all(Value::is_string)
                        })
                }
                None => truncated && entry.len() == 3,
            }
        }
        "has_edges" => array == "deleteNodes" && entry.len() == 2,
        _ => entry.len() == 2,
    };
    let order = ARRAYS.iter().position(|name| *name == array)?;
    valid.then_some((order, index))
}

fn valid_fields(fields: &Value) -> bool {
    let Some(fields) = fields.as_array() else {
        return false;
    };
    (1..=5).contains(&fields.len())
        && fields.iter().all(Value::is_string)
        && fields
            .windows(2)
            .all(|pair| pair[0].as_str() < pair[1].as_str())
}

pub fn compile_json(request: &str) -> String {
    program::compile(&SPEC, request)
}

pub fn check_json(program: &str, results: &str) -> String {
    if results.len() > MAX_RESULTS_BYTES {
        return program::outcome_error("execution_obligation", "Result too large").to_string();
    }
    program::check(&SPEC, program, results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::release::test_release_input;

    fn input() -> Value {
        let node = json!({"type":["docs","docs","Document"],
                          "key":[{"kind":"string","text":"alpha"},{"kind":"decimal","text":"1.00"}]});
        json!({
            "release": test_release_input(),
            "putNodes":[{"type":node["type"],"key":node["key"],
                         "values":{"title":{"kind":"null"}}}],
            "putLinks":[{"type":["docs","docs","Next"],"key":[{"kind":"string","text":"link"}],
                         "source":node,"target":node,"values":{}}],
            "deleteNodes":[node],
            "deleteLinks":[{"type":["docs","docs","Next"],"key":[{"kind":"string","text":"old"}]}],
        })
    }

    fn request(input: Value) -> String {
        json!({"protocol":"truss-host/0.3","operation":OPERATION,"input":input}).to_string()
    }

    fn compile(request: &str) -> Value {
        serde_json::from_str(&compile_json(request)).unwrap()
    }

    #[test]
    fn compiles_the_exact_single_effect_with_the_batch_held_once() {
        let mut input = input();
        let reply = compile(&request(input.clone()));
        let program = &reply["program"];
        assert_eq!(program["round"], 1);
        assert_eq!(program["max_rounds"], 1);
        assert_eq!(program["state"]["input"], json!({}));
        assert_eq!(program["statements"].as_array().unwrap().len(), 1);
        assert_eq!(
            program["obligations"],
            json!(["text_results", "transaction_setup", "checked_savepoint"])
        );
        let statement = &program["statements"][0];
        assert_eq!(statement["columns"], 1);
        assert_eq!(statement["sql"], "SELECT pg_catalog.encode(truss.person_graph_apply_batch(pg_catalog.decode($1::pg_catalog.text,'base64'),$2::pg_catalog.text,$3::pg_catalog.text),'base64')");
        let params = statement["params"].as_array().unwrap();
        assert_eq!(params.len(), 3);
        assert_eq!(params[1]["value"], program["state"]["release"]["id"]);
        assert_eq!(params[2]["value"], program["state"]["release"]["sha256"]);
        assert_eq!(params[2], program["setup"]["params"][0]);
        let encoded = params[0]["value"].as_str().unwrap();
        let wire = STANDARD.decode(encoded).unwrap();
        input.as_object_mut().unwrap().remove("release");
        input["interfaceVersion"] = json!("truss-graph-apply-batch/0.1.0");
        assert_eq!(wire, weft_core::mutation::canonical(&input).as_bytes());
        assert_eq!(reply.to_string().matches(encoded).count(), 1);
    }

    #[test]
    fn refuses_nonclosed_and_empty_batches_and_older_protocols() {
        let mut wrong_cell = input();
        wrong_cell["putNodes"][0]["values"]["title"] = json!(12);
        let mut versioned = input();
        versioned["deleteNodes"][0]["version"] = json!("2");
        let mut invalid_end = input();
        invalid_end["putLinks"][0]["source"]["values"] = json!({});
        let mut invalid_link = input();
        invalid_link["deleteLinks"][0]["key"] = json!([]);
        let mut nul = input();
        nul["putNodes"][0]["values"]["nul\0"] = json!({"kind":"null"});
        let mut missing = input();
        missing.as_object_mut().unwrap().remove("deleteLinks");
        let mut empty = input();
        for name in ARRAYS {
            empty[name] = json!([]);
        }
        for invalid in [
            wrong_cell,
            versioned,
            invalid_end,
            invalid_link,
            nul,
            missing,
            empty,
        ] {
            assert_eq!(compile(&request(invalid))["code"], "invalid_request");
        }
        let duplicate = request(input()).replace("\"title\":", "\"title\":{},\"title\":");
        assert_eq!(compile(&duplicate)["code"], "invalid_request");
        let older = request(input()).replace("truss-host/0.3", "truss-host/0.2");
        assert_eq!(compile(&older)["code"], "unsupported_protocol");
    }

    #[test]
    fn enforces_batch_byte_and_operation_bounds() {
        let mut batch = input();
        let deletes = vec![batch["deleteNodes"][0].clone(); MAX_OPERATIONS - 3];
        batch["deleteNodes"] = json!(deletes);
        assert!(compile(&request(batch.clone()))["program"].is_object());
        let extra = batch["deleteLinks"][0].clone();
        batch["deleteLinks"].as_array_mut().unwrap().push(extra);
        assert_eq!(compile(&request(batch)), too_large());

        let mut batch = input();
        batch["putNodes"][0]["values"]["title"] = json!({"kind":"string","text":""});
        let empty_program = compile(&request(batch.clone()));
        let base = empty_program["program"]["statements"][0]["params"][0]["value"]
            .as_str()
            .unwrap();
        let limit = MAX_BATCH_BYTES - STANDARD.decode(base).unwrap().len();
        batch["putNodes"][0]["values"]["title"]["text"] = json!("a".repeat(limit));
        assert!(compile(&request(batch.clone()))["program"].is_object());
        batch["putNodes"][0]["values"]["title"]["text"] = json!("a".repeat(limit + 1));
        assert_eq!(compile(&request(batch)), too_large());
        assert_eq!(
            compile(&" ".repeat(SPEC.max_request_bytes + 1)),
            too_large()
        );
    }

    #[test]
    fn checks_native_errors_and_bounded_closed_results() {
        let program = compile(&request(input()))["program"].to_string();
        let check = |entry: Value| -> Value {
            let results = json!({"statements":[entry]});
            serde_json::from_str(&check_json(&program, &results.to_string())).unwrap()
        };
        let cell = |payload: &str| {
            let encoded = STANDARD.encode(payload);
            let wrapped = encoded
                .as_bytes()
                .chunks(76)
                .map(|line| std::str::from_utf8(line).unwrap())
                .collect::<Vec<_>>()
                .join("\n");
            check(json!({"rows":[[wrapped]]}))
        };
        let applied =
            json!({"outcome":"applied","created":"1","changed":"0","deleted":"2","unchanged":"1"});
        assert_eq!(
            cell(&applied.to_string()),
            json!({"outcome":"ok","value":{"kind":"applied","created":"1","changed":"0","deleted":"2","unchanged":"1"}})
        );
        let details = json!({"diagnostics":[
            {"array":"putNodes","index":0,"side":"source","relationship":["docs","docs","Next"]},
            {"array":"deleteLinks","index":0,"side":"source"}
        ],"truncated":true});
        let refused = json!({"outcome":"refused","reason":"multiplicity",
                            "diagnostics":details["diagnostics"],"truncated":true});
        assert_eq!(
            cell(&refused.to_string()),
            json!({"outcome":"refused","code":"multiplicity","detail":details})
        );
        for (state, code) in [("P1403", "authorization_denied"), ("55P03", "busy")] {
            assert_eq!(
                check(json!({"error":{"class":"native","sqlstate":state}})),
                json!({"outcome":"refused","code":code,"detail":{"message":state}})
            );
        }
        assert_eq!(
            check(json!({"error":{"class":"native","sqlstate":"22023"}}))["class"],
            "native"
        );
        for bad in [
            json!({"outcome":"applied","created":"01","changed":"0","deleted":"0","unchanged":"0"}),
            json!({"outcome":"refused","reason":"empty","diagnostics":[],"truncated":false}),
            json!({"outcome":"refused","reason":"busy","diagnostics":[],"truncated":"false"}),
            json!({"outcome":"refused","reason":"invalid","diagnostics":[{"array":"putNodes","index":0,"fields":["z","a"]}],"truncated":false}),
            json!({"outcome":"refused","reason":"invalid","diagnostics":[{"array":"putNodes","index":"0","fields":["a"]}],"truncated":false}),
            json!({"outcome":"refused","reason":"duplicate","diagnostics":vec![json!({"array":"putNodes","index":0}); 101],"truncated":true}),
        ] {
            assert_eq!(cell(&bad.to_string())["class"], "execution_obligation");
        }
        let payload = applied.to_string();
        let padding = " ".repeat(MAX_PAYLOAD_BYTES - payload.len());
        let padded = payload + &padding;
        assert_eq!(cell(&padded)["outcome"], "ok");
        assert_eq!(cell(&(padded + " "))["class"], "execution_obligation");
        assert_eq!(
            check(json!({"rows":[["A".repeat(MAX_RESULTS_BYTES)]]}))["class"],
            "execution_obligation"
        );
        assert_eq!(
            check(json!({"rows":[[null]]}))["class"],
            "execution_obligation"
        );
    }

    #[test]
    fn rejects_a_result_for_a_different_effect() {
        let mut program = compile(&request(input()))["program"].clone();
        program["state"]["pending"] = json!(["replace"]);
        let program = crate::truss_host::seal_value(program);
        let results = json!({"statements":[{"rows":[[null]]}]});
        let outcome: Value =
            serde_json::from_str(&check_json(&program.to_string(), &results.to_string())).unwrap();
        assert_eq!(outcome["class"], "execution_obligation");
    }
}
