// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::{json, Value};
use weft_postgresql::table_operation::PreparedOperationModule;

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
    let tables = &mut module["extensions"]["umf.tables"];
    tables["tables"][0]["columns"].as_array_mut().unwrap().push(json!({"field":{"module":"demo","element":"v"},"name":"v","nativeType":case.native}));
    let v = json!({"module":"demo","element":"v"});
    let owner = json!({"module":"demo","element":"owner"});
    let id = json!({"module":"demo","element":"id"});
    let commands = tables["commands"].as_array_mut().unwrap();
    commands.push(json!({"version":"umf.table-operation/0.1","id":"read_v","parameters":[{"id":"v","field":v}],"consistency":"statement","replay":"none",
        "body":{"kind":"read","table":"notes","fields":[id,owner],"where":{"op":"eq","field":v,"value":{"kind":"parameter","parameter":"v"}},"orderBy":[{"field":id,"direction":"asc"}],"result":"many","maxRows":100}}));
    commands.push(json!({"version":"umf.table-operation/0.1","consistency":"transaction","replay":"caller-key-required","id":"create_v",
        "parameters":[{"id":"id","field":id},{"id":"owner","field":owner},{"id":"v","field":v}],
        "body":{"kind":"insert","table":"notes","values":[{"field":id,"value":{"kind":"parameter","parameter":"id"}},{"field":owner,"value":{"kind":"parameter","parameter":"owner"}},{"field":v,"value":{"kind":"parameter","parameter":"v"}}],"returning":[id,owner],"maxRows":1}}));
    m.to_string()
}

fn prepare(model: &str, scalar: &str, nullable: bool) -> Result<PreparedOperationModule, &'static str> {
    let template: Value = serde_json::from_str(include_str!("../../../tests/raw-postgresql/table-lifecycle-read-template.json")).unwrap();
    let mut binding = template["binding"].clone();
    binding["tables"][0]["columns"].as_array_mut().unwrap().push(json!({"logical":"v","native":"v","carrier":scalar,"nullable":nullable}));
    binding["modelJson"] = json!(model);
    binding["modelSha256"] = json!(weft_core::json::sha256(model.as_bytes()));
    PreparedOperationModule::prepare(&json!({"version":"weft.table-operation-module/0.1","target":"postgresql18","binding":binding,"module":"demo"}).to_string())
}

fn trimmed(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    if v["status"] != "compiled" {
        return json!({"status":v["status"],"diagnostics":v["diagnostics"]});
    }
    json!({"status":v["status"],"dbapiSql":v["dbapiSql"],"dbapiParameterOrder":v["dbapiParameterOrder"],"parameterSources":v["parameterSources"],"nativeInputs":v["nativeInputs"],"nativeLimit":v["nativeLimit"]})
}

fn generate() -> Value {
    let mut out = vec![];
    for case in cases() {
        let mut entry = json!({"carrier":case.name,"scalarType":case.scalar,"nativeType":case.native,"facets":case.facets,"calls":[]});
        for nullable in [false, true] {
            let module = prepare(&model(&case, nullable), case.scalar, nullable).unwrap_or_else(|e| panic!("{}: {e}", case.name));
            let mut values: Vec<Value> = case.values.iter().map(|v| json!({case.key: v})).collect();
            if nullable { values = vec![Value::Null]; }
            for value in values {
                for op in ["read_v", "create_v"] {
                    let operation = module.prepare_operation(op).unwrap();
                    let inputs = if op == "read_v" { json!({"v":value}) } else { json!({"id":{"string":"n1"},"owner":{"string":"alice"},"v":value}) };
                    let call = json!({"call":{"kind":"single","inputs":inputs},"idempotencyKey":if op=="read_v" {Value::Null} else {json!("k")}});
                    let mut call = call;
                    if op == "read_v" { call.as_object_mut().unwrap().remove("idempotencyKey"); }
                    let bound = trimmed(&operation.bind_json(&call.to_string()));
                    entry["calls"].as_array_mut().unwrap().push(json!({"nullable":nullable,"operation":op,"call":call,"bind":bound}));
                }
            }
        }
        out.push(entry);
    }
    for case in refusals() {
        let result = prepare(&model(&case, false), case.scalar, false).map(|_| "prepared").unwrap_or_else(|e| e);
        out.push(json!({"carrier":case.name,"scalarType":case.scalar,"nativeType":case.native,"prepare":result}));
    }
    json!({"version":"weft.prepared-carrier-vectors/0.1","entries":out})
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
        for op in ["read_v", "create_v"] {
            let operation = module.prepare_operation(op).unwrap();
            let exported: Value = serde_json::from_str(&operation.export_json()).unwrap();
            assert_eq!(exported["status"], "exported", "{}/{op}: {exported}", case.name);
            let mut texts = std::collections::BTreeSet::new();
            texts.insert(exported["shapes"]["single"]["dbapiSql"].as_str().unwrap().to_owned());
            for value in &case.values {
                let inputs = if op == "read_v" { json!({"v":{case.key:value}}) } else { json!({"id":{"string":"n1"},"owner":{"string":"alice"},"v":{case.key:value}}) };
                let mut call = json!({"call":{"kind":"single","inputs":inputs}});
                if op == "create_v" { call["idempotencyKey"] = json!("k"); }
                let bound: Value = serde_json::from_str(&operation.bind_json(&call.to_string())).unwrap();
                if bound["status"] == "compiled" {
                    texts.insert(bound["dbapiSql"].as_str().unwrap().to_owned());
                }
            }
            assert_eq!(texts.len(), 1, "{}/{op}", case.name);
        }
    }
}

#[test]
fn float_is_refused_at_prepare_and_local_timestamp_outcome_is_recorded() {
    let float = refusals().remove(0);
    assert!(prepare(&model(&float, false), float.scalar, false).is_err());
}

#[test]
fn witness_violating_a_declared_domain_is_refused_at_export() {
    let case = Case { name: "enum", scalar: "string", facets: json!({}), native: json!({"kind":"text"}), key: "string", values: vec![] };
    let mut m: Value = serde_json::from_str(&model(&case, false)).unwrap();
    m["modules"][0]["elements"][2]["allowedValues"] = json!([{"string":"red"},{"string":"blue"}]);
    let module = prepare(&m.to_string(), "string", false).unwrap();
    let operation = module.prepare_operation("read_v").unwrap();
    let exported: Value = serde_json::from_str(&operation.export_json()).unwrap();
    assert_eq!(exported["status"], "blocked", "{exported}");
    let ok = operation.bind_json(&json!({"call":{"kind":"single","inputs":{"v":{"string":"red"}}}}).to_string());
    assert!(ok.contains("\"compiled\""), "{ok}");
}
