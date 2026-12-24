// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn carrier(scalar: &str) -> Option<&'static str> {
    Some(match scalar {
        "string" => "string",
        "integer" => "integer",
        "decimal" => "decimal",
        "boolean" => "boolean",
        "uuid" => "uuid",
        "bits128" => "bits128",
        "date" => "date",
        "timestamp" => "timestamp",
        _ => return None,
    })
}

fn binding(model: &Value, module: &Value) -> Value {
    let tables = &module["extensions"]["umf.tables"]["tables"];
    let elements = module["elements"].as_array().unwrap();
    let element = |id: &str| elements.iter().find(|e| e["id"] == id).unwrap();
    let mut out = vec![];
    for table in tables.as_array().unwrap() {
        let record = element(table["record"]["element"].as_str().unwrap());
        let key: Vec<Value> = record["keys"][0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| element(f["element"].as_str().unwrap())["name"].clone())
            .collect();
        let columns: Vec<Value> = table["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                let field = element(c["field"]["element"].as_str().unwrap());
                json!({
                    "logical":field["name"],"native":c["name"],
                    "carrier":carrier(field["scalarType"].as_str().unwrap()).unwrap_or("unsupported"),
                    "nullable":field["nullability"] != "required"
                })
            })
            .collect();
        out.push(json!({
            "logical":[module["id"],record["name"]],"native":table["name"],
            "columns":columns,"key":key
        }));
    }
    let text = serde_json::to_string(model).unwrap();
    json!({
        "version":"umf.raw-read-binding/0.1","schema":"studio_native",
        "tables":out,"relationships":[],
        "modelJson":text,"modelSha256":weft_core::json::sha256(text.as_bytes()),
        "nativeLifecycle":{
            "version":"umf.table-lifecycle/0.1","module":module["id"],
            "configurationDigest":"a".repeat(64),"deploymentDigest":"b".repeat(64)
        }
    })
}

fn fixed_by_equality(predicate: &Value, out: &mut Vec<Value>) {
    match predicate["op"].as_str() {
        Some("eq") if predicate["value"]["kind"] != "currentPrincipal" => {
            out.push(predicate["field"].clone())
        }
        Some("and") => {
            for arg in predicate["args"].as_array().unwrap() {
                fixed_by_equality(arg, out);
            }
        }
        _ => {}
    }
}

fn with_complete_key_order(model: &Value) -> Value {
    let mut model = model.clone();
    let module = &mut model["modules"][0];
    let elements = module["elements"].as_array().unwrap().clone();
    let tables = module["extensions"]["umf.tables"]["tables"].clone();
    for command in module["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
    {
        let body = &mut command["body"];
        if body["result"] != "page" {
            continue;
        }
        let table = tables
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == body["table"])
            .unwrap();
        let record = elements
            .iter()
            .find(|e| e["id"] == table["record"]["element"])
            .unwrap();
        let key = record["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|k| k["id"] == body["cursorKey"])
            .unwrap();
        let mut fixed = vec![];
        fixed_by_equality(&body["where"], &mut fixed);
        let missing: Vec<Value> = key["fields"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| fixed.contains(f))
            .cloned()
            .collect();
        let mut order: Vec<Value> = missing
            .iter()
            .map(|f| json!({"field":f,"direction":"asc"}))
            .collect();
        order.extend(
            body["orderBy"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|o| !missing.contains(&o["field"]))
                .cloned(),
        );
        body["orderBy"] = Value::Array(order);
    }
    model
}

fn load(dir: &str) -> Vec<(String, Value)> {
    let mut files: Vec<_> = std::fs::read_dir(root().join(dir))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".cases.json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            (
                name,
                serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap(),
            )
        })
        .collect()
}

const CASES: &str = "docs/helix/03-test/fixtures/read-sets/cases.json";

fn names(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

fn child_paths(nodes: &[Value], path: &str) -> Vec<String> {
    nodes
        .iter()
        .map(|n| n["path"].as_str().unwrap())
        .filter(|p| {
            p.strip_prefix(path)
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|rest| !rest.contains('/'))
        })
        .map(str::to_owned)
        .collect()
}

fn check_rows(nodes: &[Value], path: &str, rows: &Value, what: &str) {
    let node = nodes.iter().find(|n| n["path"] == path).unwrap();
    let rows = rows["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("{what}: {path} rows"));
    assert!(
        rows.len() as u64 <= node["limit"].as_u64().unwrap(),
        "{what}: {path} oracle has {} rows past the statement limit {}",
        rows.len(),
        node["limit"]
    );
    let children = child_paths(nodes, path);
    let mut expected: BTreeSet<String> = names(&node["returned"]).into_iter().collect();
    for child in &children {
        expected.insert(child.rsplit('/').next().unwrap().to_owned());
    }
    for row in rows {
        let actual: BTreeSet<String> = row.as_object().unwrap().keys().cloned().collect();
        assert_eq!(actual, expected, "{what}: {path} row members");
        for child in &children {
            let name = child.rsplit('/').next().unwrap();
            check_rows(nodes, child, &row[name], what);
        }
    }
}

fn source_line(source: &Value) -> String {
    match source["kind"].as_str().unwrap() {
        "input" => format!("input {}", source["parameter"].as_str().unwrap()),
        "literal" => format!("literal {}", source["value"]),
        kind => format!(
            "{kind} {} {}",
            source["path"].as_str().unwrap(),
            source["field"]["element"].as_str().unwrap()
        ),
    }
}

fn vector(program: &Value) -> Vec<String> {
    let mut lines = vec![format!("statements {}", program["statements"])];
    for node in program["nodes"].as_array().unwrap() {
        lines.push(format!(
            "node {} read {} limit {} more {} key [{}] returns [{}]",
            node["path"].as_str().unwrap(),
            node["read"].as_str().unwrap(),
            node["limit"],
            node["more"].as_str().unwrap(),
            names(&node["key"]).join(","),
            names(&node["returned"]).join(",")
        ));
    }
    for slot in program["parameterSources"].as_array().unwrap() {
        lines.push(format!(
            "parameter {} {} {}",
            slot["id"].as_str().unwrap(),
            slot["carrier"].as_str().unwrap(),
            source_line(&slot["source"])
        ));
    }
    lines.push(format!(
        "sql sha256 {}",
        weft_core::json::sha256(program["sql"].as_str().unwrap().as_bytes())
    ));
    lines
}

struct NoCapabilities;
impl umf_core::Capabilities for NoCapabilities {
    fn validate_extension(
        &mut self,
        _: u64,
        _: &umf_core::Value,
        _: &umf_core::SemanticContext,
    ) -> Result<Vec<umf_core::Diagnostic>, umf_core::Utf16> {
        Ok(Vec::new())
    }
}

fn umf_admit(model: &Value) -> Value {
    let request = json!({"op":"readSets/admit","source":model}).to_string();
    let parsed = umf_core::serialization::read_json_value(
        &request.encode_utf16().collect::<Vec<_>>(),
        umf_core::serialization::Format::Json,
        &mut umf_core::Context::ordinary(),
    )
    .unwrap();
    let wire = umf_core_wire::encode(&parsed, &mut umf_core_wire::transport_context()).unwrap();
    let response = umf_core_wire::execute_request(
        &wire,
        umf_core::ResourceProfile::Cooperative,
        &mut NoCapabilities,
    );
    let envelope: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(envelope["status"], "ok", "{response}");
    let value = umf_core_wire::decode(
        envelope["wire"].as_str().unwrap(),
        &mut umf_core_wire::transport_context(),
    )
    .unwrap();
    serde_json::from_str(
        &umf_core::serialization::stringify_compact(&value)
            .unwrap()
            .to_utf8()
            .unwrap(),
    )
    .unwrap()
}

fn agrees_with_umf_admission(model: &Value, case: &Value, nodes: &[Value], what: &str) {
    let admitted = umf_admit(model);
    let summary = admitted["readSets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == case["readSet"]["id"] && p["version"] == case["readSet"]["version"])
        .unwrap_or_else(|| {
            panic!(
                "{what}: UMF did not admit the read set: {}",
                admitted["diagnostics"]
            )
        });
    let planned_nodes = summary["nodes"].as_array().unwrap();
    if case.get("continue").is_none() {
        assert_eq!(
            nodes.iter().map(|n| n["path"].clone()).collect::<Vec<_>>(),
            planned_nodes
                .iter()
                .map(|n| n["path"].clone())
                .collect::<Vec<_>>(),
            "{what}: node paths"
        );
    }
    for planned in planned_nodes {
        let path = planned["path"].as_str().unwrap();
        let lowered = nodes
            .iter()
            .find(|n| n["path"] == path)
            .unwrap_or_else(|| panic!("{what}: {path} not lowered"));
        assert_eq!(lowered["read"], planned["read"], "{what}: {path} read");
        assert_eq!(lowered["page"], planned["page"], "{what}: {path} page");
        assert_eq!(lowered["more"], planned["more"], "{what}: {path} more");
        let key = if planned["key"].is_null() {
            vec![]
        } else {
            names(&planned["key"])
        };
        assert_eq!(names(&lowered["key"]), key, "{what}: {path} key");
        let returned: BTreeSet<String> = names(&lowered["returned"]).into_iter().collect();
        let declared: BTreeSet<String> = names(&planned["fields"]).into_iter().collect();
        assert_eq!(returned, declared, "{what}: {path} returned Fields");
    }
}

#[test]
fn umf_host_cases_lower_to_one_statement_with_the_expected_vectors() {
    let mut cases = vec![];
    let mut host_only = vec![];
    for (name, fixture) in load("tests/read-sets/umf") {
        let umf_model = &fixture["model"];
        let normalized = with_complete_key_order(umf_model);
        let model = &normalized;
        let module = &model["modules"][0];
        let binding = binding(model, module);
        let corpus = name.trim_end_matches(".cases.json");
        for case in fixture["hostCases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let what = format!("{corpus}/{id}");
            if case["expectStatements"] == 0 {
                host_only.push(what);
                continue;
            }
            let mut lowering = json!({
                "readSet":{"id":case["readSet"]["id"],"version":case["readSet"]["version"]}
            });
            if let Some(c) = case.get("continue") {
                lowering["continue"] = json!({"path":c["path"]});
            }
            let mut request = lowering.clone();
            request["version"] = json!("weft.read-set/0.1");
            request["target"] = json!("postgresql18");
            request["module"] = module["id"].clone();
            request["binding"] = binding.clone();
            let program: Value =
                serde_json::from_str(&weft_postgresql::read_set::lower_json(&request.to_string()))
                    .unwrap();
            let expected = if program["status"] == "compiled" {
                let nodes = program["nodes"].as_array().unwrap();
                agrees_with_umf_admission(umf_model, case, nodes, &what);
                assert_eq!(program["statements"], 1, "{what}");
                if let Some(oracle) = case.get("oracle") {
                    if let Some(c) = case.get("continue") {
                        check_rows(nodes, c["path"].as_str().unwrap(), oracle, &what);
                    } else {
                        for root in oracle.as_object().unwrap().keys() {
                            check_rows(nodes, root, &oracle[root], &what);
                        }
                    }
                }
                if let Some(failure) = case.get("expectFailure") {
                    assert!(
                        nodes.iter().any(|n| n["path"] == failure["node"]),
                        "{what}: failing node absent"
                    );
                }
                let sql = program["sql"].as_str().unwrap();
                for never in case["statementLog"]["neverBound"]
                    .as_array()
                    .into_iter()
                    .flatten()
                {
                    let value = never["value"].as_str().unwrap();
                    assert!(!sql.contains(value), "{what}: statement embeds {value}");
                    assert!(
                        !program["parameterSources"].to_string().contains(value),
                        "{what}: a parameter source carries {value}"
                    );
                }
                for (input, _) in case["inputs"].as_object().unwrap() {
                    assert!(
                        program["parameterSources"]
                            .to_string()
                            .contains(&format!("\"parameter\":\"{input}\"")),
                        "{what}: input {input} is not bound"
                    );
                }
                assert!(!sql.contains('\n') && sql.matches("SELECT").count() >= 1);
                json!({"status":"compiled","assertions":vector(&program)})
            } else {
                json!({"status":"blocked","code":program["diagnostics"][0]["code"],
                    "assertions":["the statement is refused before any native call"]})
            };
            cases.push(json!({
                "id":format!("read-set.{corpus}.{id}"),
                "category":"backend",
                "covers":["US-012-AC1","US-012-AC2"],
                "request":{"source":format!("tests/read-sets/umf/{name}"),"hostCase":id,"lowering":lowering},
                "setup":{"person":case["person"],"inputs":case["inputs"]},
                "expected":expected
            }));
        }
    }
    let rendered = serde_json::to_string_pretty(&Value::Array(cases)).unwrap() + "\n";
    let path = root().join(CASES);
    if std::env::var("WEFT_REGENERATE_READ_SET_CASES").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &rendered).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).expect("regenerate with WEFT_REGENERATE_READ_SET_CASES=1"),
        rendered,
        "statement vectors differ from {CASES}"
    );
    assert_eq!(host_only, ["migration-during-call/migration-before-call"]);
}

#[test]
fn child_continuation_asks_only_for_the_parent_fields_its_own_binds_name() {
    let (_, fixture) = load("tests/read-sets/umf")
        .into_iter()
        .find(|(name, _)| name == "studio-page.cases.json")
        .unwrap();
    let mut model = with_complete_key_order(&fixture["model"]);
    let field = |element: &str| json!({"module":"studio","element":element});
    let module = &mut model["modules"][0];
    module["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "version":"umf.table-operation/0.1","id":"apps_of_owner",
            "parameters":[{"id":"app_owner","field":field("app_owner")}],
            "consistency":"statement","replay":"none",
            "body":{"kind":"read","table":"apps","fields":[field("app_id"),field("app_owner")],
                "where":{"op":"eq","field":field("app_owner"),"value":{"kind":"parameter","parameter":"app_owner"}},
                "orderBy":[{"field":field("app_id"),"direction":"asc"}],
                "result":"page","maxRows":100,"cursorKey":"primary"}
        }));
    module["extensions"]["umf.read-sets"]["readSets"] = json!([{
        "id":"two_children","version":1,"parameters":[],"audience":"person",
        "nodes":[{"name":"teams","read":"list_teams","bind":{},"page":5,
            "fields":[field("team_id"),field("team_owner")],
            "children":[
                {"name":"members","read":"list_members","bind":{"tm_team":{"parent":field("team_id")}},"page":5,"fields":[field("tm_principal")]},
                {"name":"apps","read":"apps_of_owner","bind":{"app_owner":{"parent":field("team_owner")}},"page":5,"fields":[field("app_id")]}
            ]}],
        "limits":{"rows":1000,"bytes":4194304}
    }]);
    let binding = binding(&model, &model["modules"][0]);
    let program: Value = serde_json::from_str(&weft_postgresql::read_set::lower_json(
        &json!({"version":"weft.read-set/0.1","target":"postgresql18","module":"studio",
            "binding":binding,"readSet":{"id":"two_children","version":1},
            "continue":{"path":"teams/apps"}})
        .to_string(),
    ))
    .unwrap();
    assert_eq!(program["status"], "compiled", "{program}");
    let parents: Vec<&str> = program["parameterSources"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["source"]["kind"] == "parent")
        .map(|s| s["source"]["field"]["element"].as_str().unwrap())
        .collect();
    assert!(
        !parents.is_empty() && parents.iter().all(|f| *f == "team_owner"),
        "{parents:?}"
    );
}
