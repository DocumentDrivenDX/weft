// SPDX-License-Identifier: MIT OR Apache-2.0
//! One-shot replacement of a copy store (CONTRACT-020 §14.1).

use super::copy::{endpoint, has_members, native, type_and_key};
use super::native::payload_json;
use super::program::{self, obligation, Cx, Entry, Flow, Spec, Stop};
use super::statement::{Args, Cast};
use super::values::{admit_cell, parse_decimal};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};
use weft_core::mutation::{canonical, canonical_object};

pub const OPERATION: &str = "graph.replace";
const MAX_SET: usize = 16 << 20;
const MAX_OPTIONS: usize = 1 << 20;
const MAX_LISTED: usize = 100;
const COUNTS: [&str; 4] = ["created", "changed", "deleted", "unchanged"];

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 1,
    max_request_bytes: 37_115_224,
    normalize,
    plan,
};

pub(super) fn too_large() -> Value {
    json!({"outcome":"refused","code":"too_large",
           "detail":{"total":"0","scopes":[],"nodes":[],"links":[]}})
}

pub(super) fn has_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(has_nul),
        Value::Object(object) => object
            .iter()
            .any(|(key, value)| key.contains('\0') || has_nul(value)),
        _ => false,
    }
}

fn strings(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

pub(super) fn reference(object: &Map<String, Value>, link: bool) -> bool {
    type_and_key(object) && (!link || object["key"].as_array().is_some_and(|key| key.len() == 1))
}

pub(super) fn item(value: &Value, link: bool) -> bool {
    let members = if link {
        &["type", "key", "values", "source", "target"][..]
    } else {
        &["type", "key", "values"][..]
    };
    value.as_object().is_some_and(|object| {
        has_members(object, members)
            && reference(object, link)
            && object["values"]
                .as_object()
                .is_some_and(|values| values.values().all(admit_cell))
            && (!link || (endpoint(&object["source"]) && endpoint(&object["target"])))
    })
}

fn scope(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        has_members(object, &["name", "nodes", "links"])
            && object["name"].is_string()
            && object["nodes"]
                .as_array()
                .is_some_and(|items| items.iter().all(|v| item(v, false)))
            && object["links"]
                .as_array()
                .is_some_and(|items| items.iter().all(|v| item(v, true)))
    })
}

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let bad = || program::refused_envelope("invalid_request", "Invalid graph replace input");
    if !has_members(input, &["scopes", "options"])
        || input.values().any(has_nul)
        || !input["scopes"]
            .as_array()
            .is_some_and(|scopes| scopes.iter().all(scope))
        || !input["options"].as_object().is_some_and(|options| {
            has_members(options, &["allowEmpty", "remove"])
                && options["allowEmpty"].is_boolean()
                && strings(&options["remove"])
        })
    {
        return Err(bad());
    }
    let options = canonical(&input["options"]);
    if options.len() > MAX_OPTIONS {
        return Err(bad());
    }
    let version = json!("truss-graph-replace/0.1.0");
    let set = canonical_object([("interfaceVersion", &version), ("scopes", &input["scopes"])]);
    if set.len() > MAX_SET {
        return Err(too_large());
    }
    Ok(Value::Object(Map::from_iter([
        ("set".into(), Value::String(STANDARD.encode(set))),
        ("options".into(), Value::String(STANDARD.encode(options))),
    ])))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let entry = cx.effect("replace", || {
        let mut args = Args::new();
        args.bytea_base64(cx.input["set"].as_str().expect("normalized set"))
            .bytea_base64(cx.input["options"].as_str().expect("normalized options"))
            .text(&cx.release.id)
            .text(&cx.release.sha256);
        args.call("person_graph_replace", Cast::Base64)
    })?;
    let bad = || obligation("Invalid graph replace response");
    let payload = match entry {
        Entry::Native(state) => return Err(native(&state, "Truss graph replace failed")),
        Entry::Cell(Some(cell)) => payload_json(&cell, 48 << 20).map_err(|_| bad())?,
        Entry::Cell(None) => return Err(bad()),
    };
    let mut object = match payload {
        Value::Object(object) => object,
        _ => return Err(bad()),
    };
    match object.remove("outcome").as_ref().and_then(Value::as_str) {
        Some("replaced")
            if has_members(&object, &COUNTS)
                && object
                    .values()
                    .all(|value| value.as_str().and_then(parse_decimal).is_some()) =>
        {
            object.insert("kind".into(), json!("replaced"));
            Ok(Value::Object(object))
        }
        Some("refused") => {
            let reason = object.remove("reason").ok_or_else(bad)?;
            let reason = reason.as_str().ok_or_else(bad)?;
            if valid_refusal(reason, &object) {
                return Err(Stop::Done(Value::Object(Map::from_iter([
                    ("outcome".into(), "refused".into()),
                    ("code".into(), reason.into()),
                    ("detail".into(), Value::Object(object)),
                ]))));
            }
            Err(bad())
        }
        _ => Err(bad()),
    }
}

fn valid_refusal(reason: &str, detail: &Map<String, Value>) -> bool {
    if !matches!(
        reason,
        "too_large"
            | "busy"
            | "second_replace"
            | "invalid"
            | "duplicate"
            | "wrong_scope"
            | "empty"
            | "unlisted_scope"
            | "missing_end"
            | "multiplicity"
    ) || !has_members(detail, &["total", "scopes", "nodes", "links"])
        || !strings(&detail["scopes"])
    {
        return false;
    }
    let Some(total) = detail["total"].as_str().and_then(parse_decimal) else {
        return false;
    };
    let mut listed = detail["scopes"].as_array().expect("checked scopes").len();
    let fields = reason == "invalid";
    for (name, link) in [("nodes", false), ("links", true)] {
        let Some(items) = detail[name].as_array() else {
            return false;
        };
        listed += items.len();
        if !items.iter().all(|item| {
            item.as_object().is_some_and(|object| {
                reference(object, link)
                    && if fields {
                        object.len() == 3
                            && object.get("fields").is_some_and(|v| {
                                strings(v) && v.as_array().is_some_and(|fields| fields.len() <= 5)
                            })
                    } else {
                        object.len() == 2
                    }
            })
        }) {
            return false;
        }
    }
    listed as u128 == total.min(MAX_LISTED as u128)
}

pub fn compile_json(request: &str) -> String {
    program::compile(&SPEC, request)
}

pub fn check_json(program: &str, results: &str) -> String {
    program::check(&SPEC, program, results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::release::test_release_input;

    fn request(scopes: Value, options: Value) -> String {
        json!({"protocol":"truss-host/0.3", "operation":OPERATION,
               "input":{"release":test_release_input(),"scopes":scopes,"options":options}})
        .to_string()
    }

    fn options() -> Value {
        json!({"remove":[],"allowEmpty":false})
    }

    fn scopes() -> Value {
        json!([{"name":"alpha","links":[],"nodes":[{"type":["docs","docs","Document"],
               "key":[{"kind":"decimal","text":"1.00"}],"values":{"title":{"kind":"string","text":"A"}}}]}])
    }

    #[test]
    fn replace_preserves_key_spelling_and_holds_the_set_once() {
        let scopes = scopes();
        let reply: Value =
            serde_json::from_str(&compile_json(&request(scopes.clone(), options()))).unwrap();
        let program = &reply["program"];
        assert_eq!(program["state"]["input"], json!({}));
        let statement = &program["statements"][0];
        assert_eq!(statement["sql"], "SELECT pg_catalog.encode(truss.person_graph_replace(pg_catalog.decode($1::pg_catalog.text,'base64'),pg_catalog.decode($2::pg_catalog.text,'base64'),$3::pg_catalog.text,$4::pg_catalog.text),'base64')");
        let argument = |index| {
            STANDARD
                .decode(statement["params"][index]["value"].as_str().unwrap())
                .unwrap()
        };
        assert_eq!(
            argument(0),
            canonical(&json!({
                "interfaceVersion":"truss-graph-replace/0.1.0","scopes":scopes,
            }))
            .as_bytes()
        );
        assert_eq!(argument(1), canonical(&options()).as_bytes());
        let encoded = statement["params"][0]["value"].as_str().unwrap();
        assert_eq!(reply.to_string().matches(encoded).count(), 1);
    }

    #[test]
    fn replace_checks_sizes_and_closed_input_before_calling_truss() {
        let mut versioned = scopes();
        versioned[0]["nodes"][0]["version"] = json!("1");
        let oversized_set = {
            let mut scopes = scopes();
            scopes[0]["name"] = json!("a".repeat(MAX_SET));
            scopes
        };
        let oversized_options = json!({"allowEmpty": true, "remove": ["a".repeat(MAX_OPTIONS)]});
        for (input, code) in [
            (request(versioned, options()), "invalid_request"),
            (
                request(json!([{"name":"a\0","nodes":[],"links":[]}]), options()),
                "invalid_request",
            ),
            (request(json!([]), oversized_options), "invalid_request"),
            (request(oversized_set, options()), "too_large"),
            (" ".repeat(SPEC.max_request_bytes + 1), "too_large"),
        ] {
            let response: Value = serde_json::from_str(&compile_json(&input)).unwrap();
            assert_eq!(response["code"], code);
            if code == "too_large" {
                assert_eq!(response, too_large());
            }
        }
    }

    #[test]
    fn replace_checks_success_and_capped_refusals() {
        let reply: Value =
            serde_json::from_str(&compile_json(&request(scopes(), options()))).unwrap();
        let program = reply["program"].to_string();
        let check = |payload: Value| -> Value {
            let results = json!({"statements":[{"rows":[[STANDARD.encode(payload.to_string())]]}]});
            serde_json::from_str(&check_json(&program, &results.to_string())).unwrap()
        };
        assert_eq!(
            check(
                json!({"outcome":"replaced","created":"1","changed":"0","deleted":"0","unchanged":"0"})
            ),
            json!({"outcome":"ok","value":{"kind":"replaced","created":"1","changed":"0","deleted":"0","unchanged":"0"}})
        );
        let names: Vec<String> = (0..100).map(|n| n.to_string()).collect();
        let mut refusal = json!({"outcome":"refused","reason":"unlisted_scope","total":"101",
                                 "scopes":names,"nodes":[],"links":[]});
        let outcome = check(refusal.clone());
        assert_eq!(
            outcome["detail"],
            json!({"total":"101","scopes":names,"nodes":[],"links":[]})
        );
        refusal["scopes"].as_array_mut().unwrap().push(json!("100"));
        assert_eq!(check(refusal)["class"], "execution_obligation");
        assert_eq!(
            check(json!({"outcome":"refused","reason":"busy","scopes":[],"nodes":[],"links":[]}))
                ["class"],
            "execution_obligation"
        );
        assert_eq!(
            check(
                json!({"outcome":"refused","reason":"invalid","total":"1","scopes":[],
            "nodes":[{"type":["a","b","c"],"key":[],"fields":["a","b","c","d","e","f"]}],"links":[]})
            )["class"],
            "execution_obligation"
        );
    }
}
