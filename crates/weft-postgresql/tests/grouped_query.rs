// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::{json, Value};

fn fixture() -> (Value, Value) {
    let raw: Value = serde_json::from_str(include_str!(
        "../../../tests/raw-postgresql/grouped-query-model.json"
    ))
    .unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../../../tests/raw-postgresql/grouped-query-cases.json"
    ))
    .unwrap();
    (raw, cases)
}

fn prepare(raw: &Value, operation: &str) -> Value {
    let mut model = raw["model"].clone();
    let commands = &mut model["modules"][0]["extensions"]["umf.tables"]["commands"];
    *commands = json!(commands.as_array().unwrap().iter().filter(|c| c["id"] == operation).cloned().collect::<Vec<_>>());
    let model = serde_json::to_string(&model).unwrap();
    let mut binding = raw["binding"].clone();
    binding["modelSha256"] = json!(weft_core::json::sha256(model.as_bytes()));
    binding["modelJson"] = json!(model);
    let request = json!({
        "version": "weft.table-query/0.1",
        "target": "postgresql18",
        "module": "demo",
        "operation": operation,
        "binding": binding,
    });
    serde_json::from_str(&weft_postgresql::table_query::prepare_json(&request.to_string())).unwrap()
}

#[test]
fn grouped_profile_is_admitted_as_declared_queries_and_refusals_hold() {
    let (raw, cases) = fixture();
    for case in cases["operations"].as_array().unwrap() {
        let id = case["id"].as_str().unwrap();
        let template = prepare(&raw, id);
        match case["expect"].as_str().unwrap() {
            "admit" => {
                assert_eq!(template["version"], "weft.table-query-template/0.1", "{id}: {template}");
                assert_eq!(template["maxRows"], case["maxRows"], "{id}");
                let names: Vec<&str> = template["outputs"].as_array().unwrap().iter()
                    .map(|o| o["name"].as_str().unwrap()).collect();
                let declared: Vec<&str> = case["outputs"].as_array().unwrap().iter()
                    .map(|o| o.as_str().unwrap()).collect();
                assert_eq!(names, declared, "{id}");
                let sql = template["sql"].as_str().unwrap();
                assert!(sql.contains("GROUP BY") || !case["sql"].as_str().unwrap().contains("GROUP BY"), "{id}: {sql}");
                assert!(!sql.contains(":min_"), "{id}: named parameter left in SQL: {sql}");
            }
            "refuse" => {
                assert_eq!(template["status"], "error", "{id}: {template}");
                assert_eq!(template["error"], case["error"], "{id}: {template}");
            }
            other => panic!("{id}: unknown expectation {other}"),
        }
    }
}
