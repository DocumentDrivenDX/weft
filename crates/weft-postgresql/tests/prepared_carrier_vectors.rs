// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::{json, Value};
use weft_postgresql::table_operation::PreparedOperationModule;

const CORPUS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/vectors/prepared-corpus.json");
const VECTORS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/vectors/prepared-carriers.json");

struct Case {
    name: &'static str,
    scalar: &'static str,
    facets: Value,
    native: Value,
    key: &'static str,
    values: Vec<Value>,
}

fn cases() -> Vec<Case> {
    let c = |name, scalar, facets, native, key, values: Vec<Value>| Case { name, scalar, facets, native, key, values };
    vec![
        c("string-text", "string", json!({}), json!({"kind":"text"}), "string", vec![json!("a"), json!(""), json!("50% 'q' \"x\" \u{e9}")]),
        c("string-varchar5", "string", json!({}), json!({"kind":"varchar","length":5}), "string", vec![json!("abcde"), json!("abcdef")]),
        c("integer-int2", "integer", json!({}), json!({"kind":"int2"}), "integerToken", vec![json!("0"), json!("-32768"), json!("32767"), json!("32768")]),
        c("integer-int4", "integer", json!({}), json!({"kind":"int4"}), "integerToken", vec![json!("0"), json!("-2147483648"), json!("2147483647"), json!("2147483648")]),
        c("integer-int8", "integer", json!({}), json!({"kind":"int8"}), "integerToken", vec![json!("0"), json!("-9223372036854775808"), json!("9223372036854775807"), json!("9223372036854775808")]),
        c("decimal-numeric", "decimal", json!({"precision":8,"scale":2}), json!({"kind":"numeric","precision":8,"scale":2}), "decimalToken", vec![json!("0"), json!("-0.00"), json!("999999.99"), json!("1000000.00"), json!("1.005")]),
        c("date", "date", json!({}), json!({"kind":"date"}), "date", vec![json!("2000-01-01"), json!("0001-01-01"), json!("9999-12-31"), json!("2023-02-29")]),
        c("boolean", "boolean", json!({}), json!({"kind":"boolean"}), "boolean", vec![json!(true), json!(false)]),
        c("uuid", "uuid", json!({}), json!({"kind":"uuid"}), "uuid", vec![json!("abcdef01-2345-6789-abcd-ef0123456789"), json!("ABCDEF01-2345-6789-ABCD-EF0123456789")]),
        c("bits128-bytea", "bits128", json!({}), json!({"kind":"bytea"}), "bits128Hex", vec![json!("00000000000000000000000000000000"), json!("FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"), json!("00")]),
        c("timestamp-timestamptz", "timestamp", json!({}), json!({"kind":"timestamptz"}), "timestamp", vec![json!("2000-01-01T00:00:00Z"), json!("2000-01-01T05:30:00.123456+05:30"), json!("2000-01-01T00:00:00.1234567Z")]),
    ]
}

fn refusals() -> Vec<Case> {
    let c = |name, scalar, native| Case { name, scalar, facets: json!({}), native, key: "string", values: vec![] };
    vec![
        c("float-float8", "float", json!({"kind":"float8"})),
        c("string-char5", "string", json!({"kind":"char","length":5})),
        c("local-timestamp-timestamp", "localTimestamp", json!({"kind":"timestamp"})),
    ]
}

fn model(case: &Case, nullable: bool) -> String {
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/raw-postgresql/table-operation-model.json")).unwrap();
    let mut m: Value = serde_json::from_str(&source).unwrap();
    let module = &mut m["modules"][0];
    let field = json!({"id":"v","kind":"field","scalarType":case.scalar,"cardinality":"one",
        "nullability":if nullable {"absent-allowed"} else {"required"},"extensions":{},"facets":case.facets});
    let elements = module["elements"].as_array_mut().unwrap();
    elements.insert(2, field);
    elements[3]["members"].as_array_mut().unwrap().push(json!({"module":"demo","element":"v"}));
    if !nullable {
        elements[3]["keys"][0]["fields"] = json!([{"module":"demo","element":"v"},{"module":"demo","element":"id"}]);
    }
    let tables = &mut module["extensions"]["umf.tables"];
    tables["tables"][0]["columns"].as_array_mut().unwrap().push(json!({"field":{"module":"demo","element":"v"},"name":"v","nativeType":case.native}));
    let v = json!({"module":"demo","element":"v"});
    let owner = json!({"module":"demo","element":"owner"});
    let id = json!({"module":"demo","element":"id"});
    let commands = tables["commands"].as_array_mut().unwrap();
    commands.push(json!({"version":"umf.table-operation/0.1","id":"read_v","parameters":[{"id":"v","field":v}],"consistency":"statement","replay":"none",
        "body":{"kind":"read","table":"notes","fields":[id,owner,v],"where":{"op":"eq","field":v,"value":{"kind":"parameter","parameter":"v"}},"orderBy":[{"field":id,"direction":"asc"}],"result":"many","maxRows":100}}));
    commands.push(json!({"version":"umf.table-operation/0.1","id":"read_page_v","parameters":[{"id":"v","field":v}],"consistency":"statement","replay":"none",
        "body":{"kind":"read","table":"notes","fields":[id,owner,v],"where":{"op":"eq","field":v,"value":{"kind":"parameter","parameter":"v"}},"orderBy":[{"field":v,"direction":"asc"},{"field":id,"direction":"asc"}],"result":"page","maxRows":100,"cursorKey":"primary"}}));
    commands.push(json!({"version":"umf.table-operation/0.1","consistency":"transaction","replay":"caller-key-required","id":"create_batch_v","batch":{"maxItems":100},
        "parameters":[{"id":"id","field":id},{"id":"owner","field":owner},{"id":"v","field":v}],
        "body":{"kind":"insert","table":"notes","values":[{"field":id,"value":{"kind":"parameter","parameter":"id"}},{"field":owner,"value":{"kind":"parameter","parameter":"owner"}},{"field":v,"value":{"kind":"parameter","parameter":"v"}}],"returning":[id,owner,v],"maxRows":1}}));
    commands.push(json!({"version":"umf.table-operation/0.1","consistency":"transaction","replay":"caller-key-required","id":"create_v",
        "parameters":[{"id":"id","field":id},{"id":"owner","field":owner},{"id":"v","field":v}],
        "body":{"kind":"insert","table":"notes","values":[{"field":id,"value":{"kind":"parameter","parameter":"id"}},{"field":owner,"value":{"kind":"parameter","parameter":"owner"}},{"field":v,"value":{"kind":"parameter","parameter":"v"}}],"returning":[id,owner,v],"maxRows":1}}));
    m.to_string()
}

fn prepare(model: &str, scalar: &str, nullable: bool) -> Result<PreparedOperationModule, &'static str> {
    let template: Value = serde_json::from_str(include_str!("../../../tests/raw-postgresql/table-lifecycle-read-template.json")).unwrap();
    let mut binding = template["binding"].clone();
    binding["tables"][0]["columns"].as_array_mut().unwrap().push(json!({"logical":"v","native":"v","carrier":scalar,"nullable":nullable}));
    if !nullable {
        binding["tables"][0]["key"] = json!(["v", "id"]);
    }
    binding["modelJson"] = json!(model);
    binding["modelSha256"] = json!(weft_core::json::sha256(model.as_bytes()));
    PreparedOperationModule::prepare(&json!({"version":"weft.table-operation-module/0.1","target":"postgresql18","binding":binding,"module":"demo"}).to_string())
}

fn trimmed(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    if v["status"] != "compiled" {
        return json!({"status":v["status"],"diagnostics":v["diagnostics"]});
    }
    let mut out = json!({"status":v["status"],"dbapiSql":v["dbapiSql"],"dbapiParameterOrder":v["dbapiParameterOrder"],"parameterSources":v["parameterSources"],"nativeInputs":v["nativeInputs"],"nativeAfter":v["nativeAfter"],"nativeLimit":v["nativeLimit"]});
    if !v["nativeBatch"].is_null() {
        out["nativeBatch"] = json!({"dbapiSql":v["nativeBatch"]["dbapiSql"],"dbapiParameterOrder":v["nativeBatch"]["dbapiParameterOrder"]});
    }
    out
}

fn calls_for(operation: &str, value: &Value, second: &Value) -> Vec<(String, Value)> {
    let full = |v: &Value, id: &str| json!({"id":{"string":id},"owner":{"string":"alice"},"v":v});
    match operation {
        "read_v" => vec![("single".into(), json!({"call":{"kind":"single","inputs":{"v":value}}}))],
        "create_v" => vec![("single".into(), json!({"call":{"kind":"single","inputs":full(value,"n1")},"idempotencyKey":"k"}))],
        "read_page_v" => vec![
            ("single".into(), json!({"call":{"kind":"single","inputs":{"v":value},"size":2}})),
            ("single+after".into(), json!({"call":{"kind":"single","inputs":{"v":value},"size":2,"after":[value,{"string":"n1"}]}})),
        ],
        _ => vec![("batch".into(), json!({"call":{"kind":"batch","items":[full(value,"n1"),full(second,"n2")]},"idempotencyKey":"k"}))],
    }
}

fn generate() -> Value {
    let mut out = vec![];
    for case in cases() {
        let mut entry = json!({"carrier":case.name,"scalarType":case.scalar,"nativeType":case.native,"facets":case.facets,"models":{},"calls":[]});
        for nullable in [false, true] {
            let text = model(&case, nullable);
            entry["models"][if nullable {"nullable"} else {"required"}] = json!(text);
            let module = prepare(&text, case.scalar, nullable).unwrap_or_else(|e| panic!("{}: {e}", case.name));
            let values: Vec<Value> = if nullable { vec![Value::Null] } else { case.values.iter().map(|v| json!({case.key: v})).collect() };
            for (index, value) in values.iter().enumerate() {
                let second = values.get(index + 1).unwrap_or(value);
                for op in ["read_v", "create_v", "read_page_v", "create_batch_v"] {
                    let operation = match module.prepare_operation(op) {
                        Ok(operation) => operation,
                        Err(reason) => {
                            entry["calls"].as_array_mut().unwrap().push(json!({"nullable":nullable,"operation":op,"prepare":reason}));
                            continue;
                        }
                    };
                    for (shape, call) in calls_for(op, value, second) {
                        let bound = trimmed(&operation.bind_json(&call.to_string()));
                        entry["calls"].as_array_mut().unwrap().push(json!({"nullable":nullable,"operation":op,"shape":shape,"call":call,"bind":bound}));
                    }
                }
            }
        }
        out.push(entry);
    }
    for case in refusals() {
        let result = prepare(&model(&case, false), case.scalar, false).map(|_| "prepared").unwrap_or_else(|e| e);
        out.push(json!({"carrier":case.name,"scalarType":case.scalar,"nativeType":case.native,"prepare":result}));
    }
    json!({"version":"weft.prepared-carrier-vectors/0.2","entries":out})
}

#[test]
fn carrier_vectors_match_the_checked_in_file() {
    let actual = serde_json::to_string_pretty(&generate()).unwrap() + "\n";
    if std::env::var_os("WEFT_UPDATE_VECTORS").is_some() {
        std::fs::write(VECTORS, &actual).unwrap();
    }
    assert_eq!(std::fs::read_to_string(VECTORS).unwrap(), actual);
}

#[test]
fn text_is_identical_across_values_and_export_matches_bind_per_carrier() {
    for case in cases() {
        let module = prepare(&model(&case, false), case.scalar, false).unwrap();
        for op in ["read_v", "create_v", "read_page_v", "create_batch_v"] {
            let Ok(operation) = module.prepare_operation(op) else {
                assert!(op == "read_page_v" && matches!(case.scalar, "boolean" | "bits128"), "{}/{op}", case.name);
                continue;
            };
            let exported: Value = serde_json::from_str(&operation.export_json()).unwrap();
            assert!(exported["shapes"].as_object().is_some(), "{}/{op}: {exported}", case.name);
            let mut texts: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> = Default::default();
            for (shape, program) in exported["shapes"].as_object().unwrap() {
                texts.entry(shape.clone()).or_default().insert(program["dbapiSql"].as_str().unwrap().to_owned());
            }
            for (index, value) in case.values.iter().enumerate() {
                let value = json!({case.key: value});
                let second = case.values.get(index + 1).map(|v| json!({case.key: v})).unwrap_or(value.clone());
                for (shape, call) in calls_for(op, &value, &second) {
                    let bound: Value = serde_json::from_str(&operation.bind_json(&call.to_string())).unwrap();
                    if bound["status"] != "compiled" { continue; }
                    let key = if shape == "batch" { "item".to_owned() } else { shape.clone() };
                    texts.get_mut(&key).unwrap().insert(bound["dbapiSql"].as_str().unwrap().to_owned());
                    if shape == "batch" {
                        if let Some(matrix) = texts.get_mut("matrix") {
                            matrix.insert(bound["nativeBatch"]["dbapiSql"].as_str().unwrap().to_owned());
                        }
                    }
                }
            }
            for (shape, set) in texts {
                assert_eq!(set.len(), 1, "{}/{op}/{shape}", case.name);
            }
        }
    }
}

#[test]
fn float_is_refused_at_prepare() {
    let float = refusals().remove(0);
    assert_eq!(prepare(&model(&float, false), float.scalar, false).err(), Some("operation module request shape differs"));
}

#[test]
fn char_native_type_is_refused_at_prepare() {
    let char_case = refusals().remove(1);
    assert!(prepare(&model(&char_case, false), char_case.scalar, false).is_err());
}

#[test]
fn local_timestamp_is_refused_at_prepare() {
    let case = refusals().remove(2);
    assert_eq!(case.scalar, "localTimestamp");
    assert_eq!(prepare(&model(&case, false), case.scalar, false).err(), Some("column meaning outside scalar read profile"));
}


#[test]
fn corpus_vectors_match_the_checked_in_file() {
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/raw-postgresql/table-operation-model.json")).unwrap();
    let template: Value = serde_json::from_str(include_str!("../../../tests/raw-postgresql/table-lifecycle-read-template.json")).unwrap();
    let mut binding = template["binding"].clone();
    binding["modelJson"] = json!(source);
    binding["modelSha256"] = json!(weft_core::json::sha256(source.as_bytes()));
    let module = PreparedOperationModule::prepare(&json!({"version":"weft.table-operation-module/0.1","target":"postgresql18","binding":binding,"module":"demo"}).to_string()).unwrap();
    let owner = json!({"owner":{"string":"alice"}});
    let full = json!({"id":{"string":"n1"},"owner":{"string":"alice"}});
    let mut entries = vec![];
    for (id, inputs) in [("read_many", &owner), ("read_one", &owner), ("read_optional", &owner), ("read_page", &owner), ("read_count", &owner), ("create", &full), ("rename", &full), ("remove", &json!({"id":{"string":"n1"}})), ("put_ignore", &full), ("put_update", &full), ("create_batch", &full)] {
        let operation = module.prepare_operation(id).unwrap();
        let entry: Value = serde_json::from_str(&operation.export_json()).unwrap();
        let key = if id.starts_with("read_") { Value::Null } else { json!("k") };
        let mut calls = vec![("single", json!({"call":{"kind":"single","inputs":inputs}}))];
        if id == "read_page" {
            calls.push(("single+after", json!({"call":{"kind":"single","inputs":inputs,"after":[{"string":"n1"}]}})));
        }
        if id == "create_batch" {
            calls.push(("item", json!({"call":{"kind":"batch","items":[inputs,inputs]}})));
        }
        let calls: Vec<Value> = calls.into_iter().map(|(shape, mut call)| {
            if !key.is_null() { call["idempotencyKey"] = key.clone(); }
            let bound = trimmed(&operation.bind_json(&call.to_string()));
            json!({"shape":shape,"call":call,"bind":bound})
        }).collect();
        entries.push(json!({"operation":id,"entry":entry,"calls":calls}));
    }
    let actual = serde_json::to_string_pretty(&json!({"version":"weft.prepared-corpus-vectors/0.1","operations":entries})).unwrap() + "\n";
    if std::env::var_os("WEFT_UPDATE_VECTORS").is_some() {
        std::fs::write(CORPUS, &actual).unwrap();
    }
    assert_eq!(std::fs::read_to_string(CORPUS).unwrap(), actual);
}
