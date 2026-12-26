// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::{json, Value};
fn source() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/raw-postgresql/table-operation-model.json"
    ))
    .unwrap()
}
fn request(id: &str) -> Value {
    let source = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/raw-postgresql/table-operation-model.json"
    ))
    .unwrap();
    let template: Value = serde_json::from_str(include_str!(
        "../../../tests/raw-postgresql/table-lifecycle-read-template.json"
    ))
    .unwrap();
    let mut binding = template["binding"].clone();
    binding["modelJson"] = json!(source);
    binding["modelSha256"] = json!(weft_core::json::sha256(source.as_bytes()));
    let inputs = if id.starts_with("read_") {
        json!({"owner":{"string":"alice"}})
    } else if id == "remove" {
        json!({"id":{"string":"n1"}})
    } else {
        json!({"id":{"string":"n1"},"owner":{"string":"alice"}})
    };
    let call = if id == "create_batch" {
        json!({"kind":"batch","items":[inputs.clone(),inputs]})
    } else {
        json!({"kind":"single","inputs":inputs})
    };
    let mut r = json!({"version":"weft.table-operation/0.1","target":"postgresql18","module":"demo","operation":id,"binding":binding,"call":call});
    if !id.starts_with("read_") {
        r["idempotencyKey"] = json!("synthetic-replay-key")
    };
    r
}
fn query_request() -> Value {
    let mut r = request("read_many");
    let mut model: Value = serde_json::from_str(
        r["binding"]["modelJson"].as_str().unwrap(),
    ).unwrap();
    let command = model["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut().unwrap().iter_mut()
        .find(|command| command["id"] == "read_many").unwrap();
    command["parameters"].as_array_mut().unwrap().push(json!({
        "id":"note_id",
        "field":{"module":"demo","element":"id"}
    }));
    command["body"] = json!({
        "kind":"query",
        "language":"weft.pg-select/0.1",
        "sql":"SELECT 'fixed' AS id FROM notes WHERE id = :note_id AND owner = :owner",
        "outputs":[{"name":"id","field":{"module":"demo","element":"id"}}],
        "maxRows":100
    });
    let model_text = serde_json::to_string(&model).unwrap();
    r["binding"]["modelSha256"] = json!(weft_core::json::sha256(model_text.as_bytes()));
    r["binding"]["modelJson"] = json!(model_text);
    r
}
fn repin(r: &mut Value, source: Value) {
    let text = serde_json::to_string(&source).unwrap();
    r["binding"]["modelJson"] = json!(text);
    r["binding"]["modelSha256"] = json!(weft_core::json::sha256(text.as_bytes()));
}
fn add_default_measure(
    document: &mut Value,
    binding: &mut Value,
    scalar_type: &str,
    carrier: &str,
    native_type: Value,
    logical_default: Value,
    native_default: Value,
) {
    let module = &mut document["modules"][0];
    let facets = if scalar_type == "decimal" {
        json!({"precision":8,"scale":2})
    } else {
        json!({})
    };
    module["elements"].as_array_mut().unwrap().push(json!({
        "id":"measure", "kind":"field", "scalarType":scalar_type,
        "cardinality":"one", "nullability":"required", "extensions":{},
        "facets":facets, "default":{"on":"missing","value":logical_default}
    }));
    module["elements"][2]["members"].as_array_mut().unwrap().push(
        json!({"module":"demo","element":"measure"})
    );
    module["extensions"]["umf.tables"]["tables"][0]["columns"]
        .as_array_mut().unwrap().push(json!({
            "field":{"module":"demo","element":"measure"},
            "name":"measure", "nativeType":native_type,
            "default":{"kind":"literal","value":native_default}
        }));
    binding["tables"][0]["columns"].as_array_mut().unwrap().push(json!({
        "logical":"measure", "native":"measure", "carrier":carrier,
        "nullable":false
    }));
}
fn compile(r: Value) -> Value {
    serde_json::from_str(&weft_postgresql::table_operation::compile_json(
        &r.to_string(),
    ))
    .unwrap()
}
#[test]
fn all_declared_read_write_conflict_and_batch_shapes_compile_without_native_authority() {
    for id in [
        "read_many",
        "read_one",
        "read_optional",
        "read_page",
        "read_count",
        "create",
        "rename",
        "remove",
        "put_ignore",
        "put_update",
        "create_batch",
    ] {
        let r = request(id);
        let p = compile(r.clone());
        assert_eq!(p["status"], "compiled", "{id}: {p}");
        assert_eq!(p["version"], "weft.table-operation/0.1");
        assert_eq!(p["binding"], r["binding"]);
        assert_eq!(p["obligations"]["nativeExecutionQualified"], false);
        assert_eq!(p["obligations"]["transaction"]["writeLimitClipping"], false);
        let checked: Value = serde_json::from_str(&weft_postgresql::table_operation::check_json(
            &p.to_string(),
        ))
        .unwrap();
        assert_eq!(checked["status"], "checked", "{id}: {checked}");
        assert_eq!(
            p["parameterOrder"].as_array().unwrap().len(),
            p["parameterSources"].as_array().unwrap().len()
        );
    }
}
#[test]
fn prepared_operation_module_reuses_source_and_returns_compact_call_programs() {
    let first = request("read_many");
    let source = json!({
        "version":"weft.table-operation-module/0.1",
        "target":first["target"],
        "module":first["module"],
        "binding":first["binding"],
    });
    let module =
        weft_postgresql::table_operation::PreparedOperationModule::prepare(&source.to_string())
            .unwrap();
    let operation = module.prepare_operation("read_many").unwrap();
    let bind = |inputs: Value| json!({"call":{"kind":"single","inputs":inputs}}).to_string();
    let compiled: Value =
        serde_json::from_str(&operation.bind_json(&bind(json!({"owner":{"string":"alice"}}))))
            .unwrap();
    let changed: Value =
        serde_json::from_str(&operation.bind_json(&bind(json!({"owner":{"string":"bob"}}))))
            .unwrap();
    assert_eq!(compiled["status"], "compiled");
    assert_eq!(compiled["sql"], changed["sql"]);
    assert_eq!(compiled["nativeInputs"][0]["owner"], json!("alice"));
    assert_eq!(changed["nativeInputs"][0]["owner"], json!("bob"));
    assert_eq!(
        compiled["binding"],
        json!({"modelSha256":first["binding"]["modelSha256"]})
    );
    for retired in [
        "requestJson",
        "requestSha256",
        "declaration",
        "structuralDigest",
    ] {
        assert!(
            compiled.get(retired).is_none(),
            "compact program retained {retired}"
        );
    }
    assert_eq!(compiled["callKind"], "single");
    assert_eq!(compiled["declarationDigest"].as_str().unwrap().len(), 64);
}

#[test]
fn explicit_module020_admits_only_matching_defaults_and_does_not_fill_omitted_inputs() {
    let first = request("create");
    let mut document = source();
    let mut binding = first["binding"].clone();
    add_default_measure(
        &mut document, &mut binding, "string", "string", json!({"kind":"text"}),
        json!({"string":"alice"}), json!({"string":"alice"}),
    );
    document["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut().unwrap().push(json!({
            "version":"umf.table-operation/0.1", "id":"owner_query",
            "parameters":[], "consistency":"statement", "replay":"none",
            "body":{
                "kind":"query", "language":"weft.pg-select/0.1",
                "sql":"SELECT COALESCE(id, '') AS id FROM notes",
                "outputs":[{"name":"id","field":{"module":"demo","element":"id"}}],
                "maxRows":10
            }
        }));
    let text = serde_json::to_string(&document).unwrap();
    binding["modelJson"] = json!(text);
    binding["modelSha256"] = json!(weft_core::json::sha256(text.as_bytes()));

    let module_request = |version: &str, binding: Value| json!({
        "version":version,
        "target":"postgresql18",
        "module":"demo",
        "binding":binding,
    });
    assert!(weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &module_request("weft.table-operation-module/0.1", binding.clone()).to_string()
    ).is_err());

    let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &module_request("weft.table-operation-module/0.2", binding.clone()).to_string()
    ).expect("explicit module 0.2 should admit an exact matching source default");
    let create = module.prepare_operation("create").unwrap();
    let omitted: Value = serde_json::from_str(&create.bind_json(
        r#"{"idempotencyKey":"test-key","call":{"kind":"single","inputs":{"id":{"string":"n2"}}}}"#
    )).unwrap();
    assert_eq!(omitted["status"], "blocked");
    let complete: Value = serde_json::from_str(&create.bind_json(
        r#"{"idempotencyKey":"test-key","call":{"kind":"single","inputs":{"id":{"string":"n2"},"owner":{"string":"alice"}}}}"#
    )).unwrap();
    assert_eq!(complete["status"], "compiled", "{complete}");
    assert_eq!(complete["nativeInputs"][0], json!({"id":"n2","owner":"alice"}));
    assert!(!complete["sql"].as_str().unwrap().contains("measure"));
    let owner_query = module
        .prepare_query("owner_query")
        .expect("module 0.2 should prepare the valid required-output query");
    let owner_query_program: Value = serde_json::from_str(&owner_query.program_json()).unwrap();
    assert_eq!(owner_query_program["status"], "compiled", "{owner_query_program}");
    let owner_query_bind: Value = serde_json::from_str(
        &owner_query.bind_json(r#"{"inputs":{}}"#),
    )
    .unwrap();
    assert_eq!(owner_query_bind, json!({"nativeInputs":[{}]}));
    let standalone_query_module = json!({
        "version":"weft.table-query-module/0.1",
        "target":"postgresql18",
        "module":"demo",
        "binding":binding.clone(),
    });
    assert!(weft_postgresql::table_query::PreparedQueryModule::prepare(
        &standalone_query_module.to_string()
    ).is_err());
    assert!(weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &module_request("weft.table-operation-module/0.3", binding.clone()).to_string()
    ).is_err());
    let mut unknown_envelope = module_request("weft.table-operation-module/0.2", binding.clone());
    unknown_envelope["unexpected"] = json!(true);
    assert!(weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &unknown_envelope.to_string()
    ).is_err());

    let mut direct = first.clone();
    direct["binding"] = binding.clone();
    assert_eq!(compile(direct)["status"], "blocked");

    let mut native_only = document.clone();
    native_only["modules"][0]["elements"][3].as_object_mut().unwrap().remove("default");
    let native_only_text = serde_json::to_string(&native_only).unwrap();
    let mut native_only_binding = binding.clone();
    native_only_binding["modelJson"] = json!(native_only_text);
    native_only_binding["modelSha256"] =
        json!(weft_core::json::sha256(native_only_text.as_bytes()));
    let native_only_module = json!({
        "version":"weft.table-operation-module/0.1",
        "target":"postgresql18",
        "module":"demo",
        "binding":native_only_binding,
    });
    assert!(weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &native_only_module.to_string()
    ).is_ok());
    let native_only_legacy = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &native_only_module.to_string()
    ).unwrap().prepare_operation("create").unwrap();
    let native_only_v02 = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &module_request("weft.table-operation-module/0.2", native_only_binding.clone()).to_string()
    ).unwrap().prepare_operation("create").unwrap();
    let call = r#"{"idempotencyKey":"test-key","call":{"kind":"single","inputs":{"id":{"string":"n2"},"owner":{"string":"alice"}}}}"#;
    let baseline_text = native_only_legacy.bind_json(call);
    let selected_text = native_only_v02.bind_json(call);
    let baseline: Value = serde_json::from_str(&baseline_text).unwrap();
    let selected: Value = serde_json::from_str(&selected_text).unwrap();
    assert_eq!(baseline["status"], "compiled", "{baseline}");
    assert_eq!(selected["status"], "compiled", "{selected}");
    assert_eq!(baseline_text, selected_text);

    let native_only_query_module = json!({
        "version":"weft.table-operation-module/0.1",
        "target":"postgresql18",
        "module":"demo",
        "binding":native_only_binding.clone(),
    });
    let native_only_query = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &native_only_query_module.to_string()
    )
    .expect("native-only module 0.1 query baseline should prepare")
    .prepare_query("owner_query")
    .expect("native-only module 0.1 query should prepare");
    let native_only_query_program: Value = serde_json::from_str(&native_only_query.program_json()).unwrap();
    assert_eq!(native_only_query_program["status"], "compiled", "{native_only_query_program}");
    let native_only_query_bind: Value = serde_json::from_str(
        &native_only_query.bind_json(r#"{"inputs":{}}"#),
    )
    .unwrap();
    assert_eq!(native_only_query_bind, json!({"nativeInputs":[{}]}));

    let mut mismatch = document.clone();
    mismatch["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"][2]["default"]["value"] =
        json!({"string":"eve"});
    let mut bad_binding = binding.clone();
    let mismatch_text = serde_json::to_string(&mismatch).unwrap();
    bad_binding["modelJson"] = json!(mismatch_text);
    bad_binding["modelSha256"] = json!(weft_core::json::sha256(mismatch_text.as_bytes()));
    let mismatch_module = json!({
        "version":"weft.table-operation-module/0.2",
        "target":"postgresql18",
        "module":"demo",
        "binding":bad_binding,
    });
    assert!(weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &mismatch_module.to_string()
    ).is_err());

    let mut mismatched_native_binding = binding.clone();
    let mismatched_text = serde_json::to_string(&mismatch).unwrap();
    mismatched_native_binding["modelJson"] = json!(mismatched_text);
    mismatched_native_binding["modelSha256"] =
        json!(weft_core::json::sha256(mismatched_text.as_bytes()));
    assert!(compile(json!({
        "version":"weft.table-operation/0.1",
        "target":"postgresql18",
        "module":"demo",
        "operation":"create",
        "binding":mismatched_native_binding,
        "call":{"kind":"single","inputs":{"id":{"string":"n2"},"owner":{"string":"alice"}}},
        "idempotencyKey":"test-key"
    }))["status"].as_str().unwrap() == "blocked");
}

#[test]
fn explicit_module020_admits_matching_defaults_through_all_six_native_families() {
    let cases = [
        ("boolean", "boolean", json!({"kind":"boolean"}), json!({"boolean":true}), json!({"boolean":true})),
        ("string", "string", json!({"kind":"text"}), json!({"string":"Ada"}), json!({"string":"Ada"})),
        ("integer", "integer", json!({"kind":"int4"}), json!({"integerToken":"5"}), json!({"integerToken":"5"})),
        ("decimal", "decimal", json!({"kind":"numeric","precision":8,"scale":2}), json!({"decimalToken":"5.00"}), json!({"decimalToken":"5.0"})),
        ("uuid", "uuid", json!({"kind":"uuid"}), json!({"uuid":"ABCDEF01-2345-6789-ABCD-EF0123456789"}), json!({"uuid":"abcdef01-2345-6789-abcd-ef0123456789"})),
        ("bits128", "bits128", json!({"kind":"bytea"}), json!({"bits128Hex":"ABCDEF0123456789ABCDEF0123456789"}), json!({"bits128Hex":"abcdef0123456789abcdef0123456789"})),
    ];
    for (scalar_type, carrier, native_type, logical, native) in cases {
        let first = request("create");
        let mut document = source();
        let mut binding = first["binding"].clone();
        add_default_measure(
            &mut document, &mut binding, scalar_type, carrier, native_type,
            logical, native,
        );
        let text = serde_json::to_string(&document).unwrap();
        binding["modelJson"] = json!(text);
        binding["modelSha256"] = json!(weft_core::json::sha256(text.as_bytes()));
        let module_request = json!({
            "version":"weft.table-operation-module/0.2",
            "target":"postgresql18",
            "module":"demo",
            "binding":binding,
        });
        let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
            &module_request.to_string()
        ).unwrap_or_else(|error| panic!("{scalar_type} module preparation: {error}"));
        let create = module.prepare_operation("create").unwrap();
        let call = r#"{"idempotencyKey":"test-key","call":{"kind":"single","inputs":{"id":{"string":"n2"},"owner":{"string":"alice"}}}}"#;
        let output: Value = serde_json::from_str(&create.bind_json(call)).unwrap();
        assert_eq!(output["status"], "compiled", "{scalar_type}: {output}");
        assert_eq!(output["nativeInputs"][0], json!({"id":"n2","owner":"alice"}));
        assert!(!output["sql"].as_str().unwrap().contains("measure"));
    }
}

#[test]
fn prepared_query_exports_deterministic_generated_program_with_complete_ordered_codecs() {
    let request = query_request();
    let source = json!({
        "version":"weft.table-operation-module/0.1",
        "target":request["target"],
        "module":request["module"],
        "binding":request["binding"],
    });
    let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &source.to_string(),
    ).unwrap();
    let query = module.prepare_query("read_many").unwrap();
    let artifact_text = query.export_generated_program_json().unwrap();
    let artifact: Value = serde_json::from_str(&artifact_text).unwrap();

    assert_eq!(artifact["version"], "weft.generated-query-program/1");
    assert_eq!(artifact["readiness"], "weft.fixed-query-executable/1");
    assert_eq!(artifact["source"]["modelSha256"], request["binding"]["modelSha256"]);
    assert_eq!(artifact["target"]["modelSha256"], request["binding"]["modelSha256"]);
    assert_eq!(artifact["source"]["module"], "demo");
    assert_eq!(artifact["source"]["operation"], "read_many");
    assert_eq!(artifact["parameterOrder"], json!(["note_id", "owner"]));
    assert_eq!(artifact["parameters"].as_array().unwrap().len(), 2);
    assert_eq!(artifact["parameters"][0]["slot"], 1);
    assert_eq!(artifact["parameters"][0]["id"], "note_id");
    assert_eq!(artifact["parameters"][0]["carrier"], "string");
    assert_eq!(artifact["parameters"][0]["nullable"], false);
    assert_eq!(artifact["parameters"][0]["declaration"],
        request["binding"]["modelJson"]
            .as_str().and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .unwrap()["modules"][0]["elements"][0]);
    assert_eq!(artifact["parameters"][1]["slot"], 2);
    assert_eq!(artifact["parameters"][1]["id"], "owner");
    assert_eq!(artifact["parameters"][1]["declaration"],
        request["binding"]["modelJson"]
            .as_str().and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .unwrap()["modules"][0]["elements"][1]);
    assert_eq!(artifact["parameters"][0]["codec"]["profile"], "weft.query-codec-instructions/1");
    assert_eq!(artifact["parameters"][0]["codec"]["steps"][0], json!({"op":"require-exact-wrapper","wrapper":"string","nullable":false}));
    assert_eq!(artifact["parameters"][0]["codec"]["steps"][1], json!({"op":"parse-carrier","carrier":"string","profile":"weft.string/1","scale":null,"precision":null,"maxTokenBytes":null}));
    assert_eq!(artifact["parameters"][0]["codec"]["steps"][2], json!({"op":"check-refinements","carrier":"string","length":null,"integerWidth":null,"range":null,"allowedIdentities":null}));
    assert_eq!(artifact["parameters"][0]["codec"]["steps"][3], json!({"op":"normalize-native-query-value","carrier":"string","mode":"identity"}));
    assert_eq!(artifact["parameterSources"], artifact["program"]["parameterSources"]);
    assert!(!artifact["template"]["sql"].as_str().unwrap().contains(":owner"));
    assert!(artifact["template"]["sql"].as_str().unwrap().contains("$1::pg_catalog.text"));
    assert_eq!(artifact["program"], serde_json::from_str::<Value>(&query.program_json()).unwrap());
    assert_eq!(artifact["programDigest"],weft_core::json::sha256(weft_core::mutation::canonical(&artifact["program"]).as_bytes()));
    assert_eq!(artifact_text, query.export_generated_program_json().unwrap());

    let bound: Value = serde_json::from_str(&query.bind_json(
        &json!({"inputs":{"owner":{"string":"alice"},"note_id":{"string":"n1"}}}).to_string(),
    )).unwrap();
    assert_eq!(bound["nativeInputs"][0]["owner"], "alice");
    assert_eq!(bound["nativeInputs"][0]["note_id"], "n1");
    assert_eq!(artifact["parameterSources"][0]["source"]["parameter"], "note_id");
    assert_eq!(artifact["parameterSources"][1]["source"]["parameter"], "owner");
}
#[test]
fn source_original_sql_is_not_a_request_surface_and_legacy_guards_stay_closed() {
    let mut r = request("read_many");
    r["sql"] = json!("SELECT secret");
    assert_eq!(compile(r)["status"], "blocked");
    let mut r: Value = serde_json::from_str(include_str!(
        "../../../tests/raw-postgresql/table-lifecycle-read-template.json"
    ))
    .unwrap();
    let original = request("read_many");
    r["binding"] = original["binding"].clone();
    let p: Value =
        serde_json::from_str(&weft_postgresql::raw_read::compile_json(&r.to_string())).unwrap();
    assert_eq!(p["status"], "blocked");
}
#[test]
fn module_operation_mapping_inputs_and_replay_are_source_checked() {
    for pointer in [
        "/module",
        "/operation",
        "/binding/nativeLifecycle/module",
        "/binding/tables/0/native",
    ] {
        let mut r = request("create");
        *r.pointer_mut(pointer).unwrap() = json!("forged");
        assert_eq!(compile(r)["status"], "blocked", "{pointer}");
    }
    let mut missing = request("create");
    missing["call"]["inputs"]
        .as_object_mut()
        .unwrap()
        .remove("owner");
    assert_eq!(compile(missing)["status"], "blocked");
    let mut extra = request("create");
    extra["call"]["inputs"]["extra"] = json!({"string":"x"});
    assert_eq!(compile(extra)["status"], "blocked");
    let mut wrong = request("create");
    wrong["call"]["inputs"]["owner"] = json!({"integerToken":"1"});
    assert_eq!(compile(wrong)["status"], "blocked");
    for key in [Value::Null, json!(""), json!("x".repeat(257))] {
        let mut r = request("create");
        r["idempotencyKey"] = key;
        assert_eq!(compile(r)["status"], "blocked");
    }
    let mut read = request("read_many");
    read["idempotencyKey"] = json!("forged");
    assert_eq!(compile(read)["status"], "blocked");
}
#[test]
fn page_string_keys_order_and_continue_under_c_collation() {
    let first = compile(request("read_page"));
    assert_eq!(first["status"], "compiled", "{first}");
    let sql = first["sql"].as_str().unwrap();
    assert!(sql.contains("ORDER BY (t.\"id\" COLLATE pg_catalog.\"C\") ASC"));
    assert!(sql.contains("(t.\"id\" COLLATE pg_catalog.\"C\") AS \"umf_sort_0\""));
    assert!(sql.contains("(t.\"owner\" COLLATE pg_catalog.\"C\") IS NOT DISTINCT FROM"));
    let mut r = request("read_page");
    r["call"]["after"] = json!([{"string":"n1"}]);
    let next = compile(r);
    assert_eq!(next["status"], "compiled", "{next}");
    assert!(next["sql"]
        .as_str()
        .unwrap()
        .contains("(t.\"id\" COLLATE pg_catalog.\"C\") >"));
}
#[test]
fn keyset_continuation_uses_exact_original_key_tuple_and_lookahead() {
    let first = compile(request("read_page"));
    assert!(first["sql"].as_str().unwrap().contains("LIMIT ($"));
    assert_eq!(first["nativeLimit"], 101);
    let mut r = request("read_page");
    r["call"]["after"] = json!([{"string":"n1"}]);
    let next = compile(r);
    assert_eq!(next["status"], "compiled", "{next}");
    assert_ne!(next["sql"], first["sql"]);
    assert!(next["parameterSources"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["source"]["kind"] == "after"));
    for after in [
        json!([]),
        json!([{"string":"n1"},{"string":"n2"}]),
        json!([null]),
        json!([{"integerToken":"1"}]),
    ] {
        let mut r = request("read_page");
        r["call"]["after"] = after;
        assert_eq!(compile(r)["status"], "blocked");
    }
    let mut r = request("read_many");
    r["call"]["after"] = json!([{"string":"n1"}]);
    assert_eq!(compile(r)["status"], "blocked");
}
#[test]
fn literals_and_user_data_are_only_bound_values_and_native_text_capacity_is_exact() {
    let mut r = request("create");
    r["call"]["inputs"]["owner"] = json!({"string":"O'Reilly %_; DROP TABLE never;--"});
    let p = compile(r);
    assert_eq!(p["status"], "compiled", "{p}");
    assert!(!p["sql"].as_str().unwrap().contains("O'Reilly"));
    assert!(p["dbapiSql"].as_str().unwrap().contains("%s"));
    let mut d = source();
    d["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"][1]["nativeType"] =
        json!({"kind":"varchar","length":2});
    for (text, status) in [
        ("😀é", "compiled"),
        ("abc", "blocked"),
        ("ab ", "blocked"),
        ("a\0", "blocked"),
    ] {
        let mut r = request("create");
        repin(&mut r, d.clone());
        r["call"]["inputs"]["owner"] = json!({"string":text});
        assert_eq!(compile(r)["status"], status, "{text:?}");
    }
}
#[test]
fn source_command_tampering_and_self_rehashed_programs_refuse() {
    for pointer in [
        "/future",
        "/body/future",
        "/body/values/0/future",
        "/parameters/0/future",
    ] {
        let mut r = request("create");
        let mut d = source();
        let command = &mut d["modules"][0]["extensions"]["umf.tables"]["commands"][5];
        if pointer == "/future" {
            command["future"] = json!(true)
        } else {
            let parent = pointer.rsplit_once('/').unwrap().0;
            command.pointer_mut(parent).unwrap()["future"] = json!(true)
        }
        repin(&mut r, d);
        assert_eq!(compile(r)["status"], "blocked", "{pointer}");
    }
    let p = compile(request("rename"));
    for key in [
        "sql",
        "module",
        "operation",
        "obligations",
        "parameterSources",
    ] {
        let mut changed = p.clone();
        changed[key] = json!("forged");
        changed.as_object_mut().unwrap().remove("structuralDigest");
        changed["structuralDigest"] = json!(weft_core::json::sha256(
            weft_core::mutation::canonical(&changed).as_bytes()
        ));
        let checked: Value = serde_json::from_str(&weft_postgresql::table_operation::check_json(
            &changed.to_string(),
        ))
        .unwrap();
        assert_eq!(checked["status"], "blocked", "{key}");
    }
}
#[test]
fn bulk_is_one_declared_operation_with_explicit_atomic_bounds_and_no_hidden_write_limit() {
    let p = compile(request("create_batch"));
    assert_eq!(p["status"], "compiled", "{p}");
    assert_eq!(p["obligations"]["transaction"]["batch"], true);
    assert!(!p["sql"].as_str().unwrap().contains("LIMIT"));
    assert!(p["sql"].as_str().unwrap().contains("RETURNING"));
    for items in [json!([]), json!([{"id":{"string":"n1"}}])] {
        let mut r = request("create_batch");
        r["call"]["items"] = items;
        assert_eq!(compile(r)["status"], "blocked");
    }
    let mut r = request("create");
    r["call"] = request("create_batch")["call"].clone();
    assert_eq!(compile(r)["status"], "blocked");
    let mut r = request("create_batch");
    let row = r["call"]["items"][0].clone();
    r["call"]["items"] = json!(vec![row; 101]);
    assert_eq!(compile(r)["status"], "blocked");
}

#[test]
fn plain_insert_batch_emits_ordered_insert_only_merge_with_source_ordinals() {
    let r = request("create_batch");
    let program = compile(r.clone());
    assert_eq!(program["status"], "compiled", "{program}");
    let batch = &program["nativeBatch"];
    assert_eq!(batch["version"], "weft.table-insert-batch/0.1");
    assert_eq!(batch["ordinalColumn"], "umf_input_ordinal");
    assert_eq!(batch["parameterOrder"], json!(["nativeRows"]));
    assert_eq!(batch["dbapiParameterOrder"], json!(["nativeRows"]));
    let sql = batch["sql"].as_str().unwrap();
    assert!(sql.contains("jsonb_array_elements($1::pg_catalog.jsonb) WITH ORDINALITY"));
    assert!(sql.contains("effects <= 100 AND frame_bytes"));
    assert!(sql.contains("MERGE INTO"));
    assert!(sql.contains("ON FALSE WHEN NOT MATCHED THEN INSERT"));
    assert!(sql.contains("ORDER BY umf_input_ordinal"));
    assert!(sql.contains("RETURNING i.umf_input_ordinal AS umf_input_ordinal"));
    assert!(sql.contains("pg_catalog.count(*) AS effects"));
    assert!(!sql.contains("count(DISTINCT"));
    assert!(sql.contains("umf_input_ordinal"));
    assert!(!sql.contains("WHEN MATCHED"));
    assert_eq!(
        serde_json::from_str::<Value>(&weft_postgresql::table_operation::check_json(
            &program.to_string()
        ))
        .unwrap()["status"],
        "checked"
    );

    let mut no_key_output = r;
    let mut source: Value =
        serde_json::from_str(no_key_output["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let command = source["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["id"] == "create_batch")
        .unwrap();
    command["body"]["returning"] = json!([{"module":"demo","element":"owner"}]);
    repin(&mut no_key_output, source);
    let no_key_program = compile(no_key_output);
    assert_eq!(no_key_program["status"], "compiled", "{no_key_program}");
    assert!(no_key_program.get("nativeBatch").is_some());
    assert!(no_key_program["nativeBatch"]["sql"]
        .as_str()
        .unwrap()
        .contains("RETURNING i.umf_input_ordinal AS umf_input_ordinal"));
    assert!(!no_key_program["nativeBatch"]["sql"]
        .as_str()
        .unwrap()
        .contains("umf_batch_key_"));

    let mut literal_batch = request("create_batch");
    let mut literal_source: Value =
        serde_json::from_str(literal_batch["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let command = literal_source["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["id"] == "create_batch")
        .unwrap();
    command["parameters"]
        .as_array_mut()
        .unwrap()
        .retain(|parameter| parameter["id"] != "owner");
    command["body"]["values"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|assignment| assignment["field"]["element"] == "owner")
        .unwrap()["value"] = json!({"kind":"literal","value":{"string":"fixed"}});
    repin(&mut literal_batch, literal_source);
    for item in literal_batch["call"]["items"].as_array_mut().unwrap() {
        item.as_object_mut().unwrap().remove("owner");
    }
    let literal_program = compile(literal_batch);
    assert_eq!(literal_program["status"], "compiled", "{literal_program}");
    assert_eq!(
        literal_program["nativeBatch"]["parameterOrder"],
        json!(["nativeRows", "nativeLiterals"])
    );
    assert_eq!(
        literal_program["nativeBatch"]["dbapiParameterOrder"],
        json!(["nativeRows", "nativeLiterals"])
    );
    let literal_sql = literal_program["nativeBatch"]["sql"].as_str().unwrap();
    assert!(literal_sql.contains("CROSS JOIN umf_batch_literals AS l"));
    assert!(literal_sql.contains("VALUES (i.\"slot0\", i.\"slot1\")"));

    let mut empty_returning = request("create_batch");
    let mut empty_source: Value =
        serde_json::from_str(empty_returning["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let command = empty_source["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["id"] == "create_batch")
        .unwrap();
    command["body"]["returning"] = json!([]);
    repin(&mut empty_returning, empty_source);
    let empty_program = compile(empty_returning);
    assert_eq!(empty_program["status"], "compiled", "{empty_program}");
    assert!(empty_program.get("nativeBatch").is_some());
    let empty_sql = empty_program["nativeBatch"]["sql"].as_str().unwrap();
    assert!(!empty_sql.contains(", ,"));
    assert!(empty_sql.contains("SELECT m.umf_input_ordinal, m.umf_affected FROM"));
}

#[test]
fn exact_integer_decimal_and_noncanonical_json_integer_bounds_never_round_or_panic() {
    for (family, native, facets, carrier, values) in [
        (
            "integer",
            json!({"kind":"int2"}),
            json!({"integerWidth":{"bits":16,"signed":true}}),
            "integer",
            vec![
                ("-32768", true),
                ("32767", true),
                ("32768", false),
                ("-32769", false),
                ("1e0", true),
                ("1.5", false),
            ],
        ),
        (
            "decimal",
            json!({"kind":"numeric","precision":5,"scale":2}),
            json!({"precision":5,"scale":2}),
            "decimal",
            vec![
                ("999.99", true),
                ("-999.99", true),
                ("1.230", true),
                ("1000", false),
                ("1.234", false),
            ],
        ),
    ] {
        let mut d = source();
        d["modules"][0]["elements"][0]["scalarType"] = json!(family);
        d["modules"][0]["elements"][0]["facets"] = facets;
        d["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"][0]["nativeType"] =
            native;
        for (token, accepted) in values {
            let mut r = request("create");
            repin(&mut r, d.clone());
            r["binding"]["tables"][0]["columns"][0]["carrier"] = json!(carrier);
            r["call"]["inputs"]["id"] = if family == "integer" {
                json!({"integerToken":token})
            } else {
                json!({"decimalToken":token})
            };
            let p = compile(r);
            assert_eq!(
                p["status"],
                if accepted { "compiled" } else { "blocked" },
                "{family} {token}: {p}"
            );
        }
    }
    let mut r = request("read_page");
    let d = serde_json::to_string(&source())
        .unwrap()
        .replace("\"maxRows\":100", "\"maxRows\":1e2");
    r["binding"]["modelJson"] = json!(d);
    r["binding"]["modelSha256"] = json!(weft_core::json::sha256(d.as_bytes()));
    let p = compile(r);
    assert_eq!(p["status"], "compiled", "{p}");
    assert!(p["sql"].as_str().unwrap().contains("LIMIT ($"));
    assert_eq!(p["nativeLimit"], 101);
    assert_eq!(p["result"]["maxRows"].as_u64(), Some(100));
    assert_eq!(p["declaration"]["body"]["maxRows"].as_u64(), Some(100));
    assert!(p["binding"]["modelJson"].as_str().unwrap().contains("1e2"));
}

#[test]
fn driver_numeric_values_are_canonical_without_losing_original_tokens() {
    for (family, native, facets, carrier, token, expected) in [
        (
            "integer",
            json!({"kind":"int2"}),
            json!({"integerWidth":{"bits":16,"signed":true}}),
            "integer",
            "0e999999999999999999999999999",
            "0",
        ),
        (
            "decimal",
            json!({"kind":"numeric","precision":5,"scale":2}),
            json!({"precision":5,"scale":2}),
            "decimal",
            "0e-999999999999999999999999999",
            "0",
        ),
        (
            "decimal",
            json!({"kind":"numeric","precision":5,"scale":2}),
            json!({"precision":5,"scale":2}),
            "decimal",
            "1.2300",
            "123e-2",
        ),
    ] {
        let mut d = source();
        d["modules"][0]["elements"][0]["scalarType"] = json!(family);
        d["modules"][0]["elements"][0]["facets"] = facets;
        d["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"][0]["nativeType"] =
            native;
        let mut r = request("create");
        repin(&mut r, d);
        r["binding"]["tables"][0]["columns"][0]["carrier"] = json!(carrier);
        r["call"]["inputs"]["id"] = if family == "integer" {
            json!({"integerToken":token})
        } else {
            json!({"decimalToken":token})
        };
        let p = compile(r.clone());
        assert_eq!(p["status"], "compiled", "{p}");
        assert_eq!(p["nativeInputs"][0]["id"], expected);
        assert!(p["requestJson"].as_str().unwrap().contains(token));
        let checked: Value = serde_json::from_str(&weft_postgresql::table_operation::check_json(
            &p.to_string(),
        ))
        .unwrap();
        assert_eq!(checked["status"], "checked");
    }
}

#[test]
fn requested_read_size_can_only_lower_a_declared_many_or_page_bound() {
    for id in ["read_many", "read_page"] {
        let mut r = request(id);
        r["call"]["size"] = json!(2);
        let p = compile(r);
        assert_eq!(p["status"], "compiled", "{p}");
        assert_eq!(p["result"]["maxRows"], 2);
        assert_eq!(p["result"]["declaredMaxRows"], 100);
        assert!(p["sql"].as_str().unwrap().contains("LIMIT ($"));
        assert_eq!(p["nativeLimit"], 3);
    }
    for (id, size) in [
        ("read_page", 0),
        ("read_page", 101),
        ("read_one", 1),
        ("read_optional", 1),
        ("read_count", 1),
        ("create", 1),
        ("rename", 1),
    ] {
        let mut r = request(id);
        r["call"]["size"] = json!(size);
        assert_eq!(compile(r)["status"], "blocked", "{id}/{size}");
    }
}

#[test]
fn read_frames_bound_uncompressed_bytes_and_preserve_unprojected_order() {
    for id in [
        "read_many",
        "read_one",
        "read_optional",
        "read_page",
        "read_count",
    ] {
        let p = compile(request(id));
        assert_eq!(p["status"], "compiled", "{p}");
        assert_eq!(
            p["result"]["nativeReadGuard"],
            json!({
                "profile":"pg18-read-frame/0.1", "maxNativeBytes":8388608,
                "sqlstate":"22012", "includesLookahead":true, "partialFrames":false
            })
        );
        match id {
            "read_one" | "read_optional" => assert_eq!(p["nativeLimit"], 2),
            "read_count" => assert!(p.get("nativeLimit").is_none()),
            _ => {}
        }
        let sql = p["sql"].as_str().unwrap();
        assert!(sql.starts_with("WITH umf_read AS MATERIALIZED ("));
        assert!(sql.contains("pg_catalog.octet_length("));
        assert!(!sql.contains("pg_column_size"));
        assert!(sql.contains("pg_catalog.count(*) - pg_catalog.count(*)"));
    }
    let mut r = request("read_many");
    let mut model = source();
    model["modules"][0]["extensions"]["umf.tables"]["commands"][0]["body"]["fields"] =
        json!([{"module":"demo","element":"owner"}]);
    repin(&mut r, model);
    let p = compile(r);
    assert_eq!(p["status"], "compiled", "{p}");
    assert_eq!(p["outputs"].as_array().unwrap().len(), 1);
    let sql = p["sql"].as_str().unwrap();
    assert!(sql.contains("(t.\"id\" COLLATE pg_catalog.\"C\") AS \"umf_sort_0\""));
    assert!(sql.ends_with("ORDER BY r.\"umf_sort_0\" ASC"));
    assert!(compile(request("create"))["result"]["nativeReadGuard"].is_null());
}

#[test]
fn mutation_frames_bound_returning_octets_and_effects_atomically() {
    for id in [
        "create",
        "rename",
        "remove",
        "put_ignore",
        "put_update",
        "create_batch",
    ] {
        let p = compile(request(id));
        assert_eq!(p["status"], "compiled", "{p}");
        assert_eq!(
            p["result"]["nativeWriteFrameGuard"],
            json!({
                "profile":"pg18-write-frame/0.1","maxNativeBytes":8388608,
                "sqlstate":"22012","includesLookahead":false,"partialFrames":false
            })
        );
        let sql = p["sql"].as_str().unwrap();
        assert!(sql.contains("AND COALESCE(pg_catalog.sum("));
        assert!(sql.contains("pg_catalog.octet_length("));
        assert!(sql.contains("<= 8388608"));
        assert!(!sql.contains("pg_column_size"));
        assert!(!sql.contains(" LIMIT "));
    }
    assert!(compile(request("read_many"))["result"]["nativeWriteFrameGuard"].is_null());
}

#[test]
fn temporal_operations_are_exact_and_do_not_expand_raw_read_admission() {
    let mut r = request("create");
    let mut source = source();
    for (id, family, native) in [("day", "date", "date"), ("at", "timestamp", "timestamptz")] {
        let reference = json!({"module":"demo","element":id});
        source["modules"][0]["elements"].as_array_mut().unwrap().push(json!({"id":id,"kind":"field","scalarType":family,"cardinality":"one","nullability":"required","extensions":{}}));
        source["modules"][0]["elements"][2]["members"]
            .as_array_mut()
            .unwrap()
            .push(reference.clone());
        source["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"field":reference,"name":id,"nativeType":{"kind":native}}));
        r["binding"]["tables"][0]["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"logical":id,"native":id,"carrier":family,"nullable":false}));
        let op = source["modules"][0]["extensions"]["umf.tables"]["commands"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|v| v["id"] == "create")
            .unwrap();
        op["parameters"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"field":reference}));
        op["body"]["values"]
            .as_array_mut()
            .unwrap()
            .push(json!({"field":reference,"value":{"kind":"parameter","parameter":id}}));
        op["body"]["returning"]
            .as_array_mut()
            .unwrap()
            .push(reference);
    }
    repin(&mut r, source);
    r["call"]["inputs"]["day"] = json!({"date":"2000-02-29"});
    r["call"]["inputs"]["at"] = json!({"timestamp":"2026-01-01T00:30:00.123456000+01:00"});
    let program = compile(r.clone());
    assert_eq!(program["status"], "compiled", "{program}");
    assert_eq!(
        program["nativeInputs"][0]["at"],
        "2025-12-31T23:30:00.123456Z"
    );
    assert_eq!(program["nativeInputs"][0]["day"], "2000-02-29");
    assert!(program["sql"]
        .as_str()
        .unwrap()
        .contains("AT TIME ZONE 'UTC'"));
    for (field, value) in [
        ("day", json!({"date":"1900-02-29"})),
        ("day", json!({"date":"infinity"})),
        ("at", json!({"timestamp":"2026-01-01T00:00:00.1234567Z"})),
        ("at", json!({"timestamp":"2026-01-01T00:00:00-00:00"})),
    ] {
        let mut bad = r.clone();
        bad["call"]["inputs"][field] = value;
        assert_ne!(compile(bad)["status"], "compiled");
    }
    let raw = json!({"version":"weft.raw-read/0.1","target":"postgresql18","binding":r["binding"],"sql":"SELECT day FROM demo.Note","parameters":[],"maxRows":10,"keyset":false,"snapshot":false});
    assert!(weft_core::raw_read::admit_json(&raw.to_string()).is_err());
    let bound: weft_core::raw_read::Binding = serde_json::from_value(r["binding"].clone()).unwrap();
    assert!(weft_core::raw_read::binding_record(&bound, &["demo".into(), "Note".into()]).is_err());
}

#[test]
fn declared_domains_enforce_original_enumerations_ranges_and_literal_inputs() {
    let mut r = request("create");
    let mut model = source();
    model["modules"][0]["elements"][1]["allowedValues"] =
        json!([{"string":"alice"},{"string":"bob"}]);
    model["modules"][0]["elements"][1]["facets"] =
        json!({"length":{"unit":"unicode-scalar","min":1,"max":8}});
    repin(&mut r, model);
    assert_eq!(compile(r.clone())["status"], "compiled");
    r["call"]["inputs"]["owner"] = json!({"string":"other"});
    assert_eq!(compile(r.clone())["status"], "blocked");
    let binding: weft_core::raw_read::Binding =
        serde_json::from_value(r["binding"].clone()).unwrap();
    assert!(
        weft_core::raw_read::binding_record(&binding, &["demo".into(), "Note".into()]).is_err()
    );
}

#[test]
fn transaction_clock_values_are_typed_and_never_become_input_slots() {
    let mut r = request("create");
    let mut model = source();
    let reference = json!({"module":"demo","element":"at"});
    model["modules"][0]["elements"].as_array_mut().unwrap().push(json!({"id":"at","kind":"field","scalarType":"timestamp","cardinality":"one","nullability":"required","extensions":{}}));
    model["modules"][0]["elements"][2]["members"]
        .as_array_mut()
        .unwrap()
        .push(reference.clone());
    model["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"field":reference,"name":"at","nativeType":{"kind":"timestamptz"}}));
    r["binding"]["tables"][0]["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"logical":"at","native":"at","carrier":"timestamp","nullable":false}));
    let command = model["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == "create")
        .unwrap();
    command["body"]["values"]
        .as_array_mut()
        .unwrap()
        .push(json!({"field":reference,"value":{"kind":"currentTimestamp"}}));
    command["body"]["returning"]
        .as_array_mut()
        .unwrap()
        .push(reference);
    repin(&mut r, model.clone());
    let program = compile(r.clone());
    assert_eq!(program["status"], "compiled", "{program}");
    assert!(program["sql"]
        .as_str()
        .unwrap()
        .contains("CURRENT_TIMESTAMP"));
    assert_eq!(program["nativeInputs"][0].as_object().unwrap().len(), 2);
    let command = model["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == "create")
        .unwrap();
    command["body"]["values"][2]["field"] = json!({"module":"demo","element":"owner"});
    repin(&mut r, model);
    assert_eq!(compile(r)["status"], "blocked");
}

#[test]
fn batch_principal_is_native_and_has_no_caller_slot() {
    let mut r = request("create_batch");
    let mut model = source();
    let command = model["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == "create_batch")
        .unwrap();
    command["parameters"] = json!([{"id":"id","field":{"module":"demo","element":"id"}}]);
    command["body"]["values"][1]["value"] = json!({"kind":"currentPrincipal"});
    repin(&mut r, model);
    r["call"]["items"] = json!([{"id":{"string":"a"}},{"id":{"string":"b"}}]);
    let p = compile(r.clone());
    assert_eq!(p["status"], "compiled", "{p}");
    assert!(p["nativeBatch"]["sql"]
        .as_str()
        .unwrap()
        .contains("CURRENT_USER::pg_catalog.text"));
    assert_eq!(p["nativeBatch"]["parameterOrder"], json!(["nativeRows"]));
    r["call"]["items"][0]["owner"] = json!({"string":"forged"});
    assert_eq!(compile(r)["status"], "blocked");
}

#[test]
fn mixed_direction_cursor_carries_complete_order_with_original_key_suffix() {
    let mut r = request("read_page");
    let mut model = source();
    let command = model["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|c| c["id"] == "read_page")
        .unwrap();
    command["body"]["orderBy"] = json!([{"field":{"module":"demo","element":"owner"},"direction":"desc"},{"field":{"module":"demo","element":"id"},"direction":"asc"}]);
    repin(&mut r, model);
    r["call"]["after"] = json!([{"string":"alice"},{"string":"n1"}]);
    let p = compile(r.clone());
    assert_eq!(p["status"], "compiled", "{p}");
    assert_eq!(p["nativeAfter"], json!(["alice", "n1"]));
    assert_eq!(p["result"]["cursor"]["directions"], json!(["desc", "asc"]));
    let sql = p["sql"].as_str().unwrap();
    assert!(sql.contains(" < "));
    assert!(sql.contains(" > "));
    assert!(sql.contains(" OR "));
    assert!(sql.contains(" DESC"));
    r["call"]["after"] = json!([{"string":"n1"}]);
    assert_eq!(compile(r)["status"], "blocked");
}

fn g02_request(expression: Value) -> Value {
    let mut r = request("rename");
    let mut model: Value =
        serde_json::from_str(r["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let commands = model["modules"][0]["extensions"]["umf.tables"]["commands"]
        .as_array_mut()
        .unwrap();
    commands.push(json!({
        "version":"umf.table-operation/0.2",
        "id":"backfill_owner",
        "parameters":[],
        "consistency":"transaction",
        "replay":"caller-key-required",
        "body":{"kind":"update","table":"notes","values":[{"field":{"module":"demo","element":"owner"},"value":{"kind":"rowExpression","expression":expression}}],"where":{"op":"isNull","field":{"module":"demo","element":"owner"}},"returning":[],"maxRows":100}
    }));
    repin(&mut r, model);
    r["version"] = json!("weft.table-operation/0.2");
    r["operation"] = json!("backfill_owner");
    r["call"] = json!({"kind":"single","inputs":{}});
    r["idempotencyKey"] = json!("g02-replay-key");
    r
}

#[test]
fn g02_row_expression_compiles_closed_ast_with_private_full_effects_guard() {
    let expression = json!({"op":"concat","args":[
        {"op":"field","field":{"module":"demo","element":"id"}},
        {"op":"literal","value":{"string":" "}},
        {"op":"literal","value":{"string":"x"}}
    ]});
    let r = g02_request(expression);
    let p = compile(r.clone());
    assert_eq!(p["status"], "compiled", "{p}");
    assert_eq!(p["version"], "weft.table-operation/0.2");
    assert_eq!(
        p["result"]["nativeExactValueGuard"],
        json!({
            "profile":"pg18-row-expression-exact/0.1","sqlstate":"22012","scope":"all-direct-target-rows",
            "nullResult":"statement-error-and-transaction-rollback","nonfiniteInput":"statement-error-and-transaction-rollback",
            "lossyAssignment":"statement-error-and-transaction-rollback","privateResults":true
        })
    );
    let sql = p["sql"].as_str().unwrap();
    assert!(sql.contains("OPERATOR(pg_catalog.||)"), "{sql}");
    for qualified in [
        "OPERATOR(pg_catalog.<=)",
        "OPERATOR(pg_catalog.-)",
        "OPERATOR(pg_catalog./)",
        "OPERATOR(pg_catalog.=)",
    ] {
        assert!(
            sql.contains(qualified),
            "missing qualified G02 operator {qualified}: {sql}"
        );
    }
    assert!(
        sql.contains("umf_native_exact")
            && sql.contains("umf_native_nonnull")
            && sql.contains("bool_and"),
        "{sql}"
    );
    assert!(
        sql.ends_with(
            "SELECT e.umf_affected FROM umf_bound AS b CROSS JOIN umf_effects AS e WHERE b.ok OPERATOR(pg_catalog.=) 1"
        ),
        "{sql}"
    );
    assert_eq!(p["outputs"], json!([]));
    assert_eq!(p["status"], "compiled");
    let checked: Value = serde_json::from_str(&weft_postgresql::table_operation::check_json(
        &p.to_string(),
    ))
    .unwrap();
    assert_eq!(checked["status"], "checked", "{checked}");
    assert_eq!(p["version"], "weft.table-operation/0.2");
    assert_eq!(p["binding"], r["binding"]);
}

#[test]
fn g02_refuses_target_self_reference_old_dispatch_and_bad_ast_shapes() {
    let target = json!({"module":"demo","element":"owner"});
    for expression in [
        json!({"op":"field","field":target.clone()}),
        json!({"op":"rawSql","sql":"x"}),
        json!({"op":"concat","args":[{"op":"field","field":{"module":"demo","element":"id"}}]}),
        json!({"op":"concat","args":[{"op":"field","field":{"module":"demo","element":"id"}},{"op":"literal","value":{"string":"\0"}}]}),
        json!({"op":"conditional","when":{"op":"isNull","field":target.clone()},"then":{"op":"field","field":{"module":"demo","element":"id"}},"else":{"op":"field","field":{"module":"demo","element":"id"}}}),
        json!({"op":"literal","value":{"date":"2025-02-30"}}),
        json!({"op":"literal","value":{"uuid":"not-a-uuid"}}),
    ] {
        assert_eq!(compile(g02_request(expression))["status"], "blocked");
    }
    let mut wrong = g02_request(json!({"op":"field","field":{"module":"demo","element":"id"}}));
    wrong["version"] = json!("weft.table-operation/0.1");
    assert_eq!(compile(wrong)["status"], "blocked");

    let null_result = compile(g02_request(json!({"op":"literal","value":null})));
    assert_eq!(
        null_result["status"], "compiled",
        "all-NULL expression uses target context and is checked at runtime"
    );
    assert!(null_result["sql"]
        .as_str()
        .unwrap()
        .contains("umf_native_nonnull"));
}

fn g02_numeric_request(expression: Value) -> Value {
    let mut r = request("rename");
    let mut model: Value =
        serde_json::from_str(r["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let module = &mut model["modules"][0];
    let elements = module["elements"].as_array_mut().unwrap();
    elements.push(json!({"id":"sourceAmount","kind":"field","scalarType":"decimal","cardinality":"one","nullability":"required","facets":{"precision":10,"scale":2},"extensions":{}}));
    elements.push(json!({"id":"amount","kind":"field","scalarType":"decimal","cardinality":"one","nullability":"absent-allowed","facets":{"precision":12,"scale":2},"extensions":{}}));
    elements.push(json!({"id":"integerTarget","kind":"field","scalarType":"integer","cardinality":"one","nullability":"absent-allowed","extensions":{}}));
    elements.push(json!({"id":"narrowInteger","kind":"field","scalarType":"integer","cardinality":"one","nullability":"absent-allowed","extensions":{}}));
    elements.push(json!({"id":"unusedAmount","kind":"field","scalarType":"decimal","cardinality":"one","nullability":"required","facets":{"precision":8,"scale":2},"extensions":{}}));
    elements.iter_mut().find(|e| e["id"] == "Note").unwrap()["members"]
        .as_array_mut()
        .unwrap()
        .extend([
            json!({"module":"demo","element":"sourceAmount"}),
            json!({"module":"demo","element":"amount"}),
            json!({"module":"demo","element":"integerTarget"}),
            json!({"module":"demo","element":"narrowInteger"}),
            json!({"module":"demo","element":"unusedAmount"}),
        ]);
    let table = &mut module["extensions"]["umf.tables"]["tables"][0];
    table["columns"].as_array_mut().unwrap().extend([
        json!({"field":{"module":"demo","element":"sourceAmount"},"name":"source_amount","nativeType":{"kind":"numeric","precision":10,"scale":2}}),
        json!({"field":{"module":"demo","element":"amount"},"name":"amount","nativeType":{"kind":"numeric","precision":12,"scale":2}}),
        json!({"field":{"module":"demo","element":"integerTarget"},"name":"integer_target","nativeType":{"kind":"int4"}}),
        json!({"field":{"module":"demo","element":"narrowInteger"},"name":"narrow_integer","nativeType":{"kind":"int2"}}),
        json!({"field":{"module":"demo","element":"unusedAmount"},"name":"unused_amount","nativeType":{"kind":"numeric","precision":8,"scale":2}})
    ]);
    let columns = r["binding"]["tables"][0]["columns"].as_array_mut().unwrap();
    columns.extend([
        json!({"logical":"sourceAmount","native":"source_amount","carrier":"decimal","nullable":false}),
        json!({"logical":"amount","native":"amount","carrier":"decimal","nullable":true}),
        json!({"logical":"integerTarget","native":"integer_target","carrier":"integer","nullable":true}),
        json!({"logical":"narrowInteger","native":"narrow_integer","carrier":"integer","nullable":true}),
        json!({"logical":"unusedAmount","native":"unused_amount","carrier":"decimal","nullable":false})
    ]);
    module["extensions"]["umf.tables"]["commands"].as_array_mut().unwrap().push(json!({
        "version":"umf.table-operation/0.2","id":"backfill_amount","parameters":[],"consistency":"transaction","replay":"caller-key-required",
        "body":{"kind":"update","table":"notes","values":[{"field":{"module":"demo","element":"amount"},"value":{"kind":"rowExpression","expression":expression}}],"where":{"op":"isNull","field":{"module":"demo","element":"amount"}},"returning":[],"maxRows":100}
    }));
    module["extensions"]["umf.tables"]["commands"].as_array_mut().unwrap().push(json!({
        "version":"umf.table-operation/0.2","id":"backfill_narrow","parameters":[],"consistency":"transaction","replay":"caller-key-required",
        "body":{"kind":"update","table":"notes","values":[{"field":{"module":"demo","element":"narrowInteger"},"value":{"kind":"rowExpression","expression":expression}}],"where":{"op":"isNull","field":{"module":"demo","element":"narrowInteger"}},"returning":[],"maxRows":100}
    }));
    module["extensions"]["umf.tables"]["commands"].as_array_mut().unwrap().push(json!({
        "version":"umf.table-operation/0.2","id":"backfill_integer","parameters":[],"consistency":"transaction","replay":"caller-key-required",
        "body":{"kind":"update","table":"notes","values":[{"field":{"module":"demo","element":"integerTarget"},"value":{"kind":"rowExpression","expression":expression}}],"where":{"op":"isNull","field":{"module":"demo","element":"integerTarget"}},"returning":[],"maxRows":100}
    }));
    repin(&mut r, model);
    r["version"] = json!("weft.table-operation/0.2");
    r["operation"] = json!("backfill_amount");
    r["call"] = json!({"kind":"single","inputs":{}});
    r["idempotencyKey"] = json!("g02-numeric-replay-key");
    r
}

fn g02_id_predicate_request(predicate: Value, field_change: impl FnOnce(&mut Value)) -> Value {
    let expression = json!({"op":"conditional","when":predicate,"then":{"op":"field","field":{"module":"demo","element":"id"}},"else":{"op":"field","field":{"module":"demo","element":"id"}}});
    let mut request = g02_request(expression);
    let mut model: Value = serde_json::from_str(request["binding"]["modelJson"].as_str().unwrap()).unwrap();
    field_change(&mut model["modules"][0]["elements"][0]);
    repin(&mut request, model);
    request
}

#[test]
fn g02_predicate_literals_obey_source_field_nullability_and_refinements() {
    let id = json!({"module":"demo","element":"id"});
    let comparison = |value| json!({"op":"eq","field":id,"value":{"kind":"literal","value":value}});
    let in_values = |values: Vec<Value>| json!({"op":"in","field":id,"values":values.into_iter().map(|value| json!({"kind":"literal","value":value})).collect::<Vec<_>>()});
    assert_eq!(compile(g02_id_predicate_request(comparison(Value::Null), |_| {}))["status"], "blocked", "required fields reject NULL predicate literals");
    let mut optional_null = g02_id_predicate_request(comparison(Value::Null), |field| field["nullability"] = json!("absent-allowed"));
    let mut model: Value = serde_json::from_str(optional_null["binding"]["modelJson"].as_str().unwrap()).unwrap();
    optional_null["binding"]["tables"][0]["columns"][0]["nullable"] = json!(true);
    repin(&mut optional_null, model.take());
    assert_eq!(compile(optional_null)["status"], "compiled");

    let enum_change = |field: &mut Value| field["allowedValues"] = json!([{"string":"alice"},{"string":"bob"}]);
    assert_eq!(compile(g02_id_predicate_request(comparison(json!({"string":"alice"})), enum_change))["status"], "compiled");
    assert_eq!(compile(g02_id_predicate_request(comparison(json!({"string":"outside"})), enum_change))["status"], "blocked", "comparison literals outside allowedValues refuse");
    assert_eq!(compile(g02_id_predicate_request(in_values(vec![json!({"string":"bob"}), json!({"string":"outside"})]), enum_change))["status"], "blocked", "every IN literal is checked against allowedValues");
    assert_eq!(compile(g02_id_predicate_request(in_values(vec![json!({"string":"alice"}), json!({"string":"bob"})]), enum_change))["status"], "compiled");

    let length_change = |field: &mut Value| field["facets"] = json!({"length":{"unit":"unicode-scalar","max":5}});
    assert_eq!(compile(g02_id_predicate_request(comparison(json!({"string":"longer"})), length_change))["status"], "blocked");
    assert_eq!(compile(g02_id_predicate_request(comparison(json!({"string":"short"})), length_change))["status"], "compiled");

    let mut long_native = g02_id_predicate_request(comparison(json!({"string":"abcd"})), |_| {});
    let mut native_model: Value = serde_json::from_str(long_native["binding"]["modelJson"].as_str().unwrap()).unwrap();
    native_model["modules"][0]["extensions"]["umf.tables"]["tables"][0]["columns"][0]["nativeType"] = json!({"kind":"varchar","length":3});
    repin(&mut long_native, native_model);
    assert_eq!(compile(long_native)["status"], "compiled", "varchar width is native assignment capacity, not logical Field semantics");
}

#[test]
fn g02_predicate_numeric_literals_obey_wrappers_ranges_enums_and_native_width() {
    let predicate = |value| json!({"op":"eq","field":{"module":"demo","element":"sourceAmount"},"value":{"kind":"literal","value":value}});
    let expression = |value| json!({"op":"conditional","when":predicate(value),"then":{"op":"field","field":{"module":"demo","element":"sourceAmount"}},"else":{"op":"literal","value":{"decimalToken":"0"}}});
    let mut valid = g02_numeric_request(expression(json!({"decimalToken":"1.00"})));
    valid["operation"] = json!("backfill_amount");
    assert_eq!(compile(valid)["status"], "compiled");
    let mut wrong_wrapper = g02_numeric_request(expression(json!({"integerToken":"1"})));
    wrong_wrapper["operation"] = json!("backfill_amount");
    assert_eq!(compile(wrong_wrapper)["status"], "blocked", "decimal fields require the decimalToken wrapper");

    let range = json!({"min":{"decimalToken":"0.25"},"minInclusive":true,"max":{"decimalToken":"8.00"},"maxInclusive":true});
    let make_with_range = |value| {
        let mut request = g02_numeric_request(expression(value));
        request["operation"] = json!("backfill_amount");
        let mut model: Value = serde_json::from_str(request["binding"]["modelJson"].as_str().unwrap()).unwrap();
        let source_amount = model["modules"][0]["elements"].as_array_mut().unwrap().iter_mut().find(|field| field["id"] == "sourceAmount").unwrap();
        source_amount["facets"]["range"] = range.clone();
        repin(&mut request, model);
        request
    };
    let within_range = compile(make_with_range(json!({"decimalToken":"2.50"})));
    assert_eq!(within_range["status"], "compiled");
    let outside_range = compile(make_with_range(json!({"decimalToken":"9.00"})));
    assert_eq!(outside_range["status"], "blocked", "numeric range refinements apply to predicate literals");

    let mut in_valid = g02_numeric_request(json!({"op":"conditional","when":{"op":"in","field":{"module":"demo","element":"sourceAmount"},"values":[{"kind":"literal","value":{"decimalToken":"2.00"}}]},"then":{"op":"field","field":{"module":"demo","element":"sourceAmount"}},"else":{"op":"literal","value":{"decimalToken":"0"}}}));
    in_valid["operation"] = json!("backfill_amount");
    let mut model: Value = serde_json::from_str(in_valid["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let source_amount = model["modules"][0]["elements"].as_array_mut().unwrap().iter_mut().find(|field| field["id"] == "sourceAmount").unwrap();
    source_amount["allowedValues"] = json!([{"decimalToken":"2.00"}]);
    repin(&mut in_valid, model);
    assert_eq!(compile(in_valid)["status"], "compiled");
    let mut in_outside = g02_numeric_request(json!({"op":"conditional","when":{"op":"in","field":{"module":"demo","element":"sourceAmount"},"values":[{"kind":"literal","value":{"decimalToken":"3.00"}}]},"then":{"op":"field","field":{"module":"demo","element":"sourceAmount"}},"else":{"op":"literal","value":{"decimalToken":"0"}}}));
    in_outside["operation"] = json!("backfill_amount");
    let mut model: Value = serde_json::from_str(in_outside["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let source_amount = model["modules"][0]["elements"].as_array_mut().unwrap().iter_mut().find(|field| field["id"] == "sourceAmount").unwrap();
    source_amount["allowedValues"] = json!([{"decimalToken":"2.00"}]);
    repin(&mut in_outside, model);
    assert_eq!(compile(in_outside)["status"], "blocked", "IN rejects literals outside the enum");

    let integer_predicate = |value| json!({"op":"eq","field":{"module":"demo","element":"integerTarget"},"value":{"kind":"literal","value":value}});
    let integer_expression = |value| json!({"op":"conditional","when":integer_predicate(value),"then":{"op":"field","field":{"module":"demo","element":"integerTarget"}},"else":{"op":"literal","value":{"integerToken":"0"}}});
    let mut integer_ok = g02_numeric_request(integer_expression(json!({"integerToken":"1"})));
    integer_ok["operation"] = json!("backfill_narrow");
    assert_eq!(compile(integer_ok)["status"], "compiled");
    let mut integer_wrong_wrapper = g02_numeric_request(integer_expression(json!({"decimalToken":"1.0"})));
    integer_wrong_wrapper["operation"] = json!("backfill_narrow");
    assert_eq!(compile(integer_wrong_wrapper)["status"], "blocked", "integer fields reject decimalToken wrappers");

    let large_integer_predicate = json!({"op":"eq","field":{"module":"demo","element":"narrowInteger"},"value":{"kind":"literal","value":{"integerToken":"200000"}}});
    let large_integer_expression = json!({"op":"conditional","when":large_integer_predicate,"then":{"op":"field","field":{"module":"demo","element":"narrowInteger"}},"else":{"op":"literal","value":{"integerToken":"0"}}});
    let mut beyond_native_width = g02_numeric_request(large_integer_expression);
    beyond_native_width["operation"] = json!("backfill_integer");
    assert_eq!(compile(beyond_native_width)["status"], "compiled", "int2 width is native assignment capacity, not logical Field semantics");
}

#[test]
fn g02_numeric_and_conditional_algebra_uses_unconstrained_qualified_intermediates() {
    let source_field = json!({"op":"field","field":{"module":"demo","element":"sourceAmount"}});
    let literal = json!({"op":"literal","value":{"decimalToken":"1.25"}});
    let cases = [
        source_field.clone(),
        json!({"op":"literal","value":{"decimalToken":"1.25"}}),
        json!({"op":"coalesce","args":[{"op":"literal","value":null},source_field.clone()]}),
        json!({"op":"add","left":source_field.clone(),"right":literal.clone()}),
        json!({"op":"subtract","left":source_field.clone(),"right":literal.clone()}),
        json!({"op":"multiply","left":source_field.clone(),"right":literal.clone()}),
        json!({"op":"conditional","when":{"op":"gt","field":{"module":"demo","element":"sourceAmount"},"value":{"kind":"literal","value":{"decimalToken":"0"}}},"then":source_field.clone(),"else":literal.clone()}),
        json!({"op":"conditional","when":{"op":"in","field":{"module":"demo","element":"sourceAmount"},"values":[{"kind":"literal","value":{"decimalToken":"1.00"}}]},"then":source_field.clone(),"else":{"op":"field","field":{"module":"demo","element":"unusedAmount"}}}),
    ];
    for (index, expression) in cases.into_iter().enumerate() {
        let mut r = g02_numeric_request(expression);
        r["operation"] = json!("backfill_amount");
        let p = compile(r);
        assert_eq!(p["status"], "compiled", "case {index}: {p}");
        let sql = p["sql"].as_str().unwrap();
        assert!(
            sql.contains("umf_native_finite") && sql.contains("bool_and"),
            "{sql}"
        );
        if index >= 3 {
            assert!(
                sql.contains("::pg_catalog.numeric") && sql.contains("OPERATOR(pg_catalog."),
                "{sql}"
            );
        }
        if index == 3 {
            assert!(
                sql.contains("OPERATOR(pg_catalog.+)"),
                "numeric addition must be explicitly qualified: {sql}"
            );
        }
    }
    let expression = json!({"op":"add","left":source_field,"right":literal});
    let mut r = g02_numeric_request(expression);
    r["operation"] = json!("backfill_integer");
    assert_eq!(
        compile(r)["status"],
        "blocked",
        "fractional arithmetic must not target an integer carrier"
    );

    let narrow = json!({"op":"subtract","left":{"op":"literal","value":{"integerToken":"100000"}},"right":{"op":"literal","value":{"integerToken":"99999"}}});
    let mut r = g02_numeric_request(narrow);
    r["operation"] = json!("backfill_narrow");
    let p = compile(r);
    assert_eq!(
        p["status"], "compiled",
        "wide operands whose result fits int2 must stay numeric until assignment: {p}"
    );
    assert!(p["sql"].as_str().unwrap().contains("::pg_catalog.numeric"));

    let unused = json!({"op":"conditional","when":{"op":"all"},"then":{"op":"field","field":{"module":"demo","element":"sourceAmount"}},"else":{"op":"field","field":{"module":"demo","element":"unusedAmount"}}});
    let mut r = g02_numeric_request(unused);
    r["operation"] = json!("backfill_amount");
    let p = compile(r);
    let sql = p["sql"].as_str().unwrap();
    assert_eq!(p["status"], "compiled", "{p}");
    assert!(
        sql.contains("t.\"unused_amount\"") && sql.contains("'NaN'::pg_catalog.numeric"),
        "all numeric refs must be finite, including unused conditional branches: {sql}"
    );

    let mut nested = json!({"op":"field","field":{"module":"demo","element":"sourceAmount"}});
    for _ in 0..12 {
        nested = json!({"op":"coalesce","args":[nested,{"op":"literal","value":null}]});
    }
    let mut r = g02_numeric_request(nested);
    r["operation"] = json!("backfill_amount");
    let p = compile(r);
    assert_eq!(p["status"], "compiled", "{p}");
    assert!(
        p["sql"].as_str().unwrap().len() < 30_000,
        "COALESCE lowering should keep bounded AST SQL linear"
    );

    let numeric_literal = |token: &str| json!({"op":"literal","value":{"integerToken":token}});
    for (token, normalized) in [
        ("1.0", "1"),
        ("1e2", "100"),
        ("-0.0", "0"),
        ("0e999999999999999999999999999999", "0"),
    ] {
        let mut r = g02_numeric_request(numeric_literal(token));
        r["operation"] = json!("backfill_amount");
        let p = compile(r);
        assert_eq!(p["status"], "compiled", "integerToken {token}: {p}");
        assert_eq!(
            p["parameterSources"][0]["source"]["nativeValue"],
            normalized
        );

        let mut r = g02_numeric_request(numeric_literal(token));
        r["operation"] = json!("backfill_integer");
        let p = compile(r);
        assert_eq!(
            p["status"], "compiled",
            "integral integerToken {token} must type-check for integer targets: {p}"
        );
    }
    let cancelled_integral = format!("0.{}99999e2005", "0".repeat(2000));
    for tag in ["integerToken", "decimalToken"] {
        let mut value = serde_json::Map::new();
        value.insert(tag.to_owned(), json!(cancelled_integral));
        let expression = json!({"op":"literal","value":Value::Object(value)});
        for operation in ["backfill_amount", "backfill_integer"] {
            let mut request = g02_numeric_request(expression.clone());
            request["operation"] = json!(operation);
            let program = compile(request);
            assert_eq!(
                program["status"], "compiled",
                "{tag} {operation}: {program}"
            );
            assert_eq!(
                program["parameterSources"][0]["source"]["nativeValue"],
                "99999"
            );
        }
    }
    let cancelled_fraction = format!("0.{}99999e2004", "0".repeat(2000));
    let mut decimal = serde_json::Map::new();
    decimal.insert("decimalToken".to_owned(), json!(cancelled_fraction));
    let mut request = g02_numeric_request(json!({"op":"literal","value":Value::Object(decimal)}));
    request["operation"] = json!("backfill_amount");
    let program = compile(request);
    assert_eq!(program["status"], "compiled", "{program}");
    assert_eq!(
        program["parameterSources"][0]["source"]["nativeValue"],
        "9999.9"
    );

    let mut decimal = serde_json::Map::new();
    decimal.insert("decimalToken".to_owned(), json!(cancelled_fraction));
    let mut request = g02_numeric_request(json!({"op":"literal","value":Value::Object(decimal)}));
    request["operation"] = json!("backfill_integer");
    assert_eq!(compile(request)["status"], "blocked");

    for token in ["1.2", "1e1000"] {
        let mut r = g02_numeric_request(numeric_literal(token));
        r["operation"] = json!("backfill_amount");
        assert_eq!(
            compile(r)["status"],
            "blocked",
            "nonintegral or over-budget integerToken {token} must refuse"
        );
    }
    for token in ["1.0", "100e-2", "-0.00e999999999999999999999999999999"] {
        let mut r = g02_numeric_request(json!({"op":"literal","value":{"decimalToken":token}}));
        r["operation"] = json!("backfill_integer");
        let p = compile(r);
        assert_eq!(
            p["status"], "compiled",
            "integral decimalToken {token} must type-check for integer targets: {p}"
        );
        if token.starts_with('-') {
            assert_eq!(p["parameterSources"][0]["source"]["nativeValue"], "0");
        }
    }
    let mut fractional_decimal =
        g02_numeric_request(json!({"op":"literal","value":{"decimalToken":"1.2"}}));
    fractional_decimal["operation"] = json!("backfill_integer");
    assert_eq!(
        compile(fractional_decimal)["status"],
        "blocked",
        "fractional decimalToken must refuse an integer target"
    );

    let deep_condition = |not_count: usize| {
        let mut condition = json!({"op":"eq","field":{"module":"demo","element":"sourceAmount"},"value":{"kind":"literal","value":{"decimalToken":"1"}}});
        for _ in 0..not_count {
            condition = json!({"op":"not","arg":condition});
        }
        json!({"op":"conditional","when":condition,"then":{"op":"field","field":{"module":"demo","element":"sourceAmount"}},"else":{"op":"literal","value":{"decimalToken":"0"}}})
    };
    let mut at_limit = g02_numeric_request(deep_condition(14));
    at_limit["operation"] = json!("backfill_amount");
    assert_eq!(
        compile(at_limit)["status"],
        "compiled",
        "predicate operand at AST depth 16 is admitted"
    );
    let mut over_limit = g02_numeric_request(deep_condition(15));
    over_limit["operation"] = json!("backfill_amount");
    assert_eq!(
        compile(over_limit)["status"],
        "blocked",
        "predicate operand at AST depth 17 refuses"
    );

    let exponent = json!({"op":"literal","value":{"decimalToken":"1e10"}});
    let mut r = g02_numeric_request(exponent);
    r["operation"] = json!("backfill_amount");
    assert_eq!(
        compile(r)["status"],
        "compiled",
        "positive exponent should be admitted with bounded numeric precision"
    );
}

#[test]
fn g02_intrinsic_null_types_and_null_safe_comparisons_remain_closed() {
    let null_literal = json!({"op":"literal","value":null});
    let text_concat =
        g02_request(json!({"op":"concat","args":[null_literal.clone(),null_literal.clone()]}));
    let compiled = compile(text_concat);
    assert_eq!(compiled["status"], "compiled", "{compiled}");
    assert!(compiled["sql"]
        .as_str()
        .unwrap()
        .contains("OPERATOR(pg_catalog.||)"));

    let numeric_add = json!({"op":"add","left":null_literal.clone(),"right":null_literal.clone()});
    let mut request = g02_numeric_request(numeric_add.clone());
    request["operation"] = json!("backfill_amount");
    let compiled = compile(request);
    assert_eq!(compiled["status"], "compiled", "{compiled}");
    assert!(compiled["sql"]
        .as_str()
        .unwrap()
        .contains("OPERATOR(pg_catalog.+)"));

    let large_numeric = json!({"op":"literal","value":{"decimalToken":"1e999"}});
    let null_plus_large = json!({"op":"add","left":null_literal.clone(),"right":large_numeric});
    let mut request = g02_numeric_request(null_plus_large);
    request["operation"] = json!("backfill_amount");
    let compiled = compile(request);
    assert_eq!(
        compiled["status"], "compiled",
        "NULL preserves the other numeric operand bound: {compiled}"
    );

    let mut wrong_concat_target = g02_numeric_request(
        json!({"op":"concat","args":[null_literal.clone(),null_literal.clone()]}),
    );
    wrong_concat_target["operation"] = json!("backfill_amount");
    assert_eq!(compile(wrong_concat_target)["status"], "blocked");
    assert_eq!(compile(g02_request(numeric_add))["status"], "blocked");

    let predicate = |op: &str| json!({"op":op,"field":{"module":"demo","element":"sourceAmount"},"value":{"kind":"literal","value":null}});
    for (op, not_wrapped) in [("eq", false), ("ne", false), ("eq", true), ("ne", true)] {
        let condition = if not_wrapped {
            json!({"op":"not","arg":predicate(op)})
        } else {
            predicate(op)
        };
        let expression = json!({"op":"conditional","when":condition,"then":{"op":"field","field":{"module":"demo","element":"sourceAmount"}},"else":{"op":"literal","value":{"decimalToken":"0"}}});
        let mut request = g02_numeric_request(expression);
        request["operation"] = json!("backfill_amount");
        let mut model: Value = serde_json::from_str(request["binding"]["modelJson"].as_str().unwrap()).unwrap();
        model["modules"][0]["elements"].as_array_mut().unwrap().iter_mut().find(|field| field["id"] == "sourceAmount").unwrap()["nullability"] = json!("absent-allowed");
        request["binding"]["tables"][0]["columns"].as_array_mut().unwrap().iter_mut().find(|column| column["logical"] == "sourceAmount").unwrap()["nullable"] = json!(true);
        repin(&mut request, model);
        let compiled = compile(request);
        assert_eq!(compiled["status"], "compiled", "{compiled}");
        let sql = compiled["sql"].as_str().unwrap();
        assert!(sql.contains("OPERATOR(pg_catalog.=)"), "{sql}");
        assert!(
            sql.contains("IS TRUE OR (") && sql.contains(" IS NULL AND "),
            "{sql}"
        );
        if op == "ne" || not_wrapped {
            assert!(sql.contains("NOT (("), "{sql}");
        }
    }
}

#[test]
fn connection_binding_is_additive_bounded_and_issues_exact_previous_probe() {
    let r = request("read_page");
    let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &json!({"version":"weft.table-operation-module/0.1","target":r["target"],
                "binding":r["binding"],"module":r["module"]}).to_string()).unwrap();
    let page = module.prepare_operation("read_page").unwrap();
    let zero = json!({"call":{"kind":"single","inputs":r["call"]["inputs"],"size":0}});
    let ordinary: Value = serde_json::from_str(&page.bind_json(&zero.to_string())).unwrap();
    assert_eq!(ordinary["status"], "blocked");
    let zero: Value = serde_json::from_str(&page.bind_connection_json(&zero.to_string())).unwrap();
    assert_eq!(zero["status"], "compiled");
    assert_eq!(zero["result"]["maxRows"], 0);
    assert_eq!(zero["result"]["connectionProfile"], "forward-edge/1");
    assert_eq!(zero["previous"], false);
    assert!(zero["sql"].as_str().unwrap().contains("LIMIT ($"));
    assert_eq!(zero["nativeLimit"], 1);
    let after = json!({"call":{"kind":"single","inputs":r["call"]["inputs"],"size":0,
                               "after":[{"string":"n1"}]}});
    let bound: Value = serde_json::from_str(&page.bind_connection_json(&after.to_string())).unwrap();
    assert_eq!(bound["status"], "compiled");
    assert!(bound["previous"]["dbapiSql"].as_str().unwrap().contains("AND NOT"));
    assert!(bound["previous"]["sql"].as_str().unwrap().contains("EXISTS"));
    assert_eq!(bound["previous"]["nativeAfter"], bound["nativeAfter"]);
    assert_eq!(bound["previous"]["parameterOrder"], json!(["slot0", "slot1"]));
    assert_eq!(
        bound["previous"]["parameterOrder"],
        bound["previous"]["dbapiParameterOrder"]
    );
    assert_eq!(
        bound["previous"]["parameterSources"],
        json!(&bound["parameterSources"].as_array().unwrap()[..2])
    );
    assert!(bound["previous"].get("nativeLimit").is_none());
    let other = module.prepare_operation("read_many").unwrap();
    let refused: Value = serde_json::from_str(&other.bind_connection_json(&json!({"call":r["call"]}).to_string())).unwrap();
    assert_eq!(refused["status"], "blocked");
}

fn prepare_query_sql(sql: &str, mapping: impl FnOnce(&mut Value, &mut Value)) -> Result<(), &'static str> {
    prepare_query(sql, "id", mapping).map(drop)
}
fn prepare_query(
    sql: &str,
    output: &str,
    mapping: impl FnOnce(&mut Value, &mut Value),
) -> Result<weft_postgresql::table_query::PreparedQuery, &'static str> {
    let mut operation = query_request();
    let mut model: Value =
        serde_json::from_str(operation["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let tables = &mut model["modules"][0]["extensions"]["umf.tables"];
    let command = tables["commands"].as_array_mut().unwrap().iter_mut()
        .find(|command| command["id"] == "read_many").unwrap();
    command["body"]["sql"] = json!(sql);
    command["body"]["outputs"][0]["name"] = json!(output);
    mapping(&mut tables["tables"][0], &mut operation["binding"]["tables"][0]);
    repin(&mut operation, model);
    let request = json!({
        "version": "weft.table-query/0.1",
        "target": operation["target"],
        "binding": operation["binding"],
        "module": operation["module"],
        "operation": operation["operation"],
    });
    weft_postgresql::table_query::PreparedQuery::prepare(&request.to_string())
}
fn rename_native_owner(table: &mut Value, bound: &mut Value) {
    table["columns"][1]["name"] = json!("owner_native");
    bound["columns"][1]["native"] = json!("owner_native");
}
#[test]
fn query_admission_refuses_unnamed_sql_placeholders() {
    assert_eq!(
        prepare_query_sql(
            "SELECT 'fixed' AS id FROM notes WHERE id = :note_id AND owner = :owner AND id = $1",
            |_, _| {},
        ),
        Err("query SQL placeholders must be named"),
    );
}
#[test]
fn query_admission_refuses_references_outside_the_pinned_columns() {
    const FILTER: &str = "n.id = :note_id AND n.owner = :owner";
    for sql in [
        format!("SELECT coalesce(missing, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(n.missing, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(demo.n.id, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce((n.owner).missing, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(((n.id, n.missing)).f1, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(((n.id, n.owner)).f3, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(n.missing[1], '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(\"ID\", '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} AND missing = 'x'"),
        format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} ORDER BY missing"),
        format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} LIMIT (SELECT length(missing) FROM notes)"),
        format!("SELECT 'x' AS id FROM (SELECT id, owner AS label FROM notes GROUP BY id, lower(label)) AS d, notes AS n WHERE {FILTER}"),
        "SELECT coalesce(notes::text, '') AS id FROM notes WHERE id = :note_id AND owner = :owner".into(),
        format!("SELECT coalesce(n::text, '') AS id FROM notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} HAVING count(n.*) > 0"),
        format!("WITH c AS (SELECT id AS k FROM notes) SELECT coalesce(c::text, '') AS id FROM c, notes AS n WHERE {FILTER}"),
        format!("SELECT coalesce(d::text, '') AS id FROM (SELECT id AS k FROM notes) AS d, notes AS n WHERE {FILTER}"),
        format!("WITH c AS (SELECT extra AS k FROM notes)
                 SELECT 'x' AS id FROM c, notes AS n, (SELECT 'x' AS extra) AS e WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM (SELECT 'x' AS extra) AS e, (SELECT extra AS k FROM notes) AS d, notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM (SELECT 'x' AS extra) AS e, notes AS n JOIN notes AS m ON extra = m.id WHERE {FILTER}"),
        format!("WITH c AS (SELECT * FROM notes) SELECT 'x' AS id FROM c, notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} AND EXISTS (SELECT n.*)"),
        format!("SELECT coalesce(j.b, '') AS id FROM (notes AS a CROSS JOIN notes AS c) AS j(a, b), notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM ((SELECT id, owner AS o FROM notes) AS d JOIN notes AS c USING (id)) AS j(k, p, q), notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM (notes AS c JOIN (SELECT id, owner AS o FROM notes) AS d USING (id)) AS j(k, p), notes AS n WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM notes AS n JOIN notes AS m USING (missing) WHERE {FILTER}"),
        format!("SELECT 'x' AS id FROM notes AS n NATURAL JOIN notes AS m WHERE {FILTER}"),
    ] {
        assert_eq!(
            prepare_query_sql(&sql, |_, _| {}),
            Err("query column is not a pinned column of a relation in scope"),
            "{sql}",
        );
    }
    for value in ["missing", "owner_native", "notes::text"] {
        assert_eq!(
            prepare_query_sql(
                &format!("SELECT coalesce({value}, '') AS id FROM notes WHERE id = :note_id AND owner = :owner"),
                rename_native_owner,
            ),
            Err("query column is not a pinned column of a relation in scope"),
            "{value}",
        );
    }
}
#[test]
fn query_admission_refuses_clauses_and_widths_outside_the_postgresql_profile() {
    const MODIFIER: &str = "query relation/query modifier outside read profile";
    const FILTER: &str = "n.id = :note_id AND n.owner = :owner";
    let wide = vec!["1"; 1664].join(", ");
    let joined = (0..20).map(|index| format!("c AS c{index}")).collect::<Vec<_>>().join(", ");
    for (sql, reason) in [
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} QUALIFY missing = 'x'"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} CONNECT BY missing = 'x'"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} CLUSTER BY missing"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} DISTRIBUTE BY missing"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} SORT BY missing"), MODIFIER),
        (format!("SELECT TOP (missing) 'x' AS id FROM notes AS n WHERE {FILTER}"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} AND EXISTS (SELECT TOP (missing) 1 FROM notes)"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n LATERAL VIEW lower(missing) v AS k WHERE {FILTER}"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n, (SELECT 1 AS k) AS d TABLESAMPLE SYSTEM (missing) WHERE {FILTER}"), MODIFIER),
        (format!("SELECT 'x' AS id FROM notes AS n WHERE {FILTER} AND EXISTS (SELECT {wide}, 1)"),
         "query SELECT columns exceed PostgreSQL capacity"),
        (format!("WITH c AS (SELECT {wide}) SELECT 'x' AS id FROM notes AS n, {joined} WHERE {FILTER}"),
         "query join columns exceed PostgreSQL capacity"),
    ] {
        assert_eq!(prepare_query_sql(&sql, |_, _| {}), Err(reason), "{sql}");
    }
}
#[test]
fn query_admission_accepts_references_to_pinned_and_derived_columns() {
    for sql in [
        "SELECT coalesce(id, '') AS id FROM notes WHERE notes.id = :note_id AND owner = :owner",
        "SELECT coalesce(N.ID, '') AS id FROM notes AS n WHERE n.\"id\" = :note_id AND Owner = :owner",
        "SELECT coalesce(n.a, '') AS id FROM notes AS n(a) WHERE a = :note_id AND owner = :owner",
        "WITH c(k) AS (SELECT id, owner FROM notes), d AS (SELECT * FROM c)
         SELECT coalesce(d.k, '') AS id FROM d WHERE k = :note_id AND d.owner = :owner",
        "WITH notes AS (SELECT id AS k, lower(owner) FROM notes)
         SELECT coalesce(k, '') AS id FROM notes WHERE k = :note_id AND lower = :owner",
        "SELECT coalesce(d.k, '') AS id FROM (SELECT (n.id)::text, n.owner AS o FROM notes AS n) AS d(k)
         WHERE k = :note_id AND o = :owner",
        "SELECT coalesce(n.id, '') AS id FROM notes AS n CROSS JOIN LATERAL (SELECT n.owner AS o) AS d
         WHERE n.id = :note_id AND o = :owner",
        "SELECT coalesce(n.id, '') AS id FROM notes AS n JOIN notes AS m USING (id)
         WHERE id = :note_id AND m.owner = :owner",
        "SELECT coalesce(n.id, '') AS id FROM notes AS n WHERE n.id = :note_id
         AND EXISTS (SELECT 1 FROM notes AS m WHERE m.id = n.id AND m.owner = :owner)",
        "SELECT coalesce(d.id, '') AS id FROM
         (SELECT id, lower(owner) AS label FROM notes GROUP BY id, label ORDER BY label) AS d
         WHERE d.id = :note_id AND label = :owner ORDER BY id",
        "SELECT coalesce(n.id, '') AS id FROM notes AS n WHERE n.id = :note_id AND n.owner = :owner
         GROUP BY n.id HAVING count(*) > 0",
        "WITH c AS (SELECT id, owner FROM notes)
         SELECT coalesce(d.id, '') AS id FROM (SELECT DISTINCT ON (label) lower(c.owner) AS label, c.* FROM c) AS d
         WHERE d.id = :note_id AND d.owner = :owner",
        "SELECT coalesce(d.id, '') AS id FROM
         (SELECT id, lower(owner) AS label FROM notes GROUP BY ROLLUP(id, label)) AS d
         WHERE d.id = :note_id AND label = :owner",
        "SELECT coalesce(d.id, '') AS id FROM
         (SELECT lower(id) AS id, lower(owner) AS label, 'x' AS tag FROM notes GROUP BY (id, label), (tag)) AS d
         WHERE d.id = :note_id AND label = :owner",
        "SELECT coalesce(d.id, '') AS id FROM
         (SELECT DISTINCT ON ((label)) lower(id) AS id, lower(owner) AS label FROM notes
          GROUP BY ((id)), ((id, label)) ORDER BY ((label))) AS d
         WHERE d.id = :note_id AND label = :owner",
        "WITH notes AS (SELECT id AS k FROM notes)
         SELECT coalesce(m.id, '') AS id FROM demo.notes AS m JOIN notes ON k = m.id
         WHERE m.id = :note_id AND m.owner = :owner",
        "SELECT coalesce(j.p, '') AS id FROM (notes AS a(x, y) CROSS JOIN notes AS c(z)) AS j(p, q, r, s)
         WHERE j.r = :note_id AND s = :owner",
        "SELECT coalesce(j.k, '') AS id FROM ((SELECT id, owner AS o FROM notes) AS d JOIN notes AS c USING (id)) AS j(k, p)
         WHERE k = :note_id AND p = :owner AND j.owner = p",
        "SELECT coalesce(j.k, '') AS id FROM (notes AS c JOIN (SELECT id, owner AS o FROM notes) AS d USING (id)) AS j(k)
         WHERE k = :note_id AND o = :owner",
        "SELECT coalesce(d.id, '') AS id FROM
         (SELECT id, owner, substring(owner FROM 1), substr(owner, 1), trim(owner), trim(LEADING 'x' FROM owner),
          trim(TRAILING 'x' FROM owner), overlay(owner PLACING 'x' FROM 1), position('x' IN owner), ceil(1.5), floor(1.5),
          extract(year FROM DATE '2025-01-01'), TIMESTAMP '2025-01-01' AT TIME ZONE 'UTC' FROM notes) AS d
         WHERE d.id = :note_id AND d.owner = :owner AND d.substring = d.substr AND btrim = ltrim AND rtrim = d.overlay
         AND d.position = d.ceil AND d.floor = d.extract AND timezone IS NOT NULL",
        "SELECT coalesce(d.f1, '') AS id FROM (SELECT ((n.id, n.owner)).f1, n.owner AS o FROM notes AS n) AS d
         WHERE d.f1 = :note_id AND d.o = :owner",
        "SELECT coalesce(((((n.id, n.owner)).F2, n.id)).f2, '') AS id FROM notes AS n
         WHERE ((id, owner)).f1 = :note_id AND n.owner = :owner",
        "SELECT coalesce(owner, '') AS id FROM notes AS owner WHERE id = :note_id AND owner = :owner",
    ] {
        assert_eq!(prepare_query_sql(sql, |_, _| {}), Ok(()), "{sql}");
        assert_eq!(prepare_query_sql(sql, rename_native_owner), Ok(()), "renamed: {sql}");
    }
    assert_eq!(
        prepare_query_sql(
            "SELECT coalesce(j.p, '') AS id FROM (notes AS a CROSS JOIN notes AS c) AS j(p, q, r, s)
             WHERE j.r = :note_id AND s = :owner",
            rename_native_owner,
        ),
        Ok(()),
    );
}
#[test]
fn query_order_by_output_alias_or_ordinal_sorts_by_the_projected_expression() {
    for (projected, key) in [
        ("coalesce(owner, '')", "title"),
        ("coalesce(owner, '')", "((Title))"),
        ("coalesce(owner, '')", "(1)"),
        ("(coalesce(owner, ''))", "(coalesce(owner, ''))"),
    ] {
        let sql = format!("SELECT DISTINCT {projected} AS title FROM notes WHERE id = :note_id AND owner = :owner ORDER BY {key}");
        let prepared = prepare_query(&sql, "title", |_, _| {}).unwrap_or_else(|error| panic!("{sql}: {error}"));
        let program: Value = serde_json::from_str(&prepared.program_json()).unwrap();
        let lowered = program["dbapiSql"].as_str().unwrap();
        assert!(lowered.contains(&format!("{projected} AS \"__weft_sort_0_0\"")), "{lowered}");
    }
}

#[test]
fn read_limit_is_one_parameterized_text_for_every_size_and_shape() {
    let r = request("read_page");
    let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &json!({"version":"weft.table-operation-module/0.1","target":r["target"],
                "binding":r["binding"],"module":r["module"]}).to_string()).unwrap();
    for id in ["read_many", "read_page"] {
        let operation = module.prepare_operation(id).unwrap();
        let r = request(id);
        for after in [false, true] {
            if after && id == "read_many" { continue; }
            let mut texts = std::collections::BTreeSet::new();
            for size in [0u64, 1, 100, 101] {
                let mut call = json!({"call":{"kind":"single","inputs":r["call"]["inputs"],"size":size}});
                if after { call["call"]["after"] = json!([{"string":"n1"}]); }
                let ordinary: Value = serde_json::from_str(&operation.bind_json(&call.to_string())).unwrap();
                let connection: Value = if id == "read_page" {
                    serde_json::from_str(&operation.bind_connection_json(&call.to_string())).unwrap()
                } else { Value::Null };
                if size == 0 || size == 101 {
                    assert_eq!(ordinary["status"], "blocked", "{id}/{after}/{size}");
                } else {
                    assert_eq!(ordinary["status"], "compiled", "{id}/{after}/{size}");
                    assert_eq!(ordinary["nativeLimit"], size + 1);
                    assert_eq!(ordinary["result"]["maxRows"], size);
                    assert_eq!(ordinary["result"]["limitParameter"]["source"], "limit");
                    assert!(ordinary["parameterSources"].as_array().unwrap().iter().any(|s| s["source"]["kind"] == "limit"));
                    assert!(ordinary["dbapiSql"].as_str().unwrap().contains("LIMIT (%s::pg_catalog.int8)"));
                    texts.insert(ordinary["sql"].as_str().unwrap().to_owned());
                }
                if id == "read_page" && size == 101 {
                    assert_eq!(connection["status"], "blocked", "{id}/{after}/{size}");
                } else if id == "read_page" {
                    assert_eq!(connection["status"], "compiled", "{id}/{after}/{size}");
                    assert_eq!(connection["nativeLimit"], size + 1);
                    assert_eq!(connection["result"]["maxRows"], size);
                    texts.insert(connection["sql"].as_str().unwrap().to_owned());
                }
            }
            assert_eq!(texts.len(), 1, "{id}/{after}: SQL text must not vary with size");
        }
    }
}

#[test]
fn insert_batch_text_is_identical_for_every_item_count() {
    let mut texts = std::collections::BTreeSet::new();
    for count in [1usize, 2, 5] {
        let mut r = request("create_batch");
        let item = r["call"]["items"][0].clone();
        r["call"]["items"] = json!(vec![item; count]);
        let p = compile(r);
        assert_eq!(p["status"], "compiled", "{p}");
        texts.insert(p["nativeBatch"]["sql"].as_str().unwrap().to_owned());
    }
    assert_eq!(texts.len(), 1);
}

fn program_schema() -> jsonschema::Validator {
    let schema: Value = serde_json::from_str(include_str!(
        "../../../tests/vectors/prepared-tables-1.program.schema.json"
    ))
    .unwrap();
    jsonschema::validator_for(&schema).unwrap()
}
#[test]
fn export_gives_contract_programs_for_every_shape_equal_to_bound_calls() {
    let r = request("read_page");
    let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &json!({"version":"weft.table-operation-module/0.1","target":r["target"],
                "binding":r["binding"],"module":r["module"]}).to_string()).unwrap();
    let validator = program_schema();
    let expected = [
        ("read_many", "read", vec!["single"]),
        ("read_one", "read", vec!["single"]),
        ("read_optional", "read", vec!["single"]),
        ("read_page", "read", vec!["single", "single+after"]),
        ("read_count", "read", vec!["single"]),
        ("create", "write", vec!["single"]),
        ("rename", "write", vec!["single"]),
        ("remove", "write", vec!["single"]),
        ("put_ignore", "write", vec!["single"]),
        ("put_update", "write", vec!["single"]),
        ("create_batch", "write", vec!["item", "matrix", "single"]),
    ];
    for (id, kind, shapes) in expected {
        let operation = module.prepare_operation(id).unwrap();
        let entry: Value = serde_json::from_str(&operation.export_json()).unwrap();
        assert_eq!(entry["kind"], kind, "{id}: {entry}");
        let mut keys: Vec<_> = entry.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["declaration", "kind", "shapes"], "{id}");
        let names: Vec<_> = entry["shapes"].as_object().unwrap().keys().cloned().collect();
        let mut want: Vec<String> = shapes.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(names, want, "{id}");
        for (name, program) in entry["shapes"].as_object().unwrap() {
            let mut program = program.clone();
            assert!(program["obligations"].is_object(), "{id}/{name}");
            program["obligations"] = json!([]);
            program["programDigest"] = json!("0".repeat(64));
            let errors: Vec<_> = validator.iter_errors(&program).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{id}/{name}: {errors:?}");
        }
        let inputs = request(id)["call"]["inputs"].clone();
        let inputs = if inputs.is_null() { request(id)["call"]["items"][0].clone() } else { inputs };
        let mut calls = vec![("single", json!({"call":{"kind":"single","inputs":inputs}}))];
        if id == "read_page" {
            calls.push(("single+after", json!({"call":{"kind":"single","inputs":inputs,"after":[{"string":"n1"}]}})));
        }
        if id == "create_batch" {
            calls.push(("item", json!({"call":{"kind":"batch","items":[inputs.clone(), inputs.clone()]}})));
            calls.push(("matrix", json!({"call":{"kind":"batch","items":[inputs.clone(), inputs.clone()]}})));
        }
        for (name, mut call) in calls {
            if kind == "write" { call["idempotencyKey"] = json!("k"); }
            let bound: Value = serde_json::from_str(&operation.bind_json(&call.to_string())).unwrap();
            assert_eq!(bound["status"], "compiled", "{id}/{name}: {bound}");
            let program = &entry["shapes"][name];
            if name == "matrix" {
                assert_eq!(program["dbapiSql"], bound["nativeBatch"]["dbapiSql"]);
                assert_eq!(program["dbapiParameterOrder"], bound["nativeBatch"]["dbapiParameterOrder"]);
                assert_eq!(program["parameterSources"], json!([{"id":"nativeRows","source":{"kind":"nativeRows","columns":["id","owner"],"layout":"one-array-per-item-columns-in-order"}}]));
                continue;
            } else {
                assert_eq!(program["dbapiSql"], bound["dbapiSql"], "{id}/{name}");
                assert!(program.get("nativeDescriptionSql").is_none(), "{id}/{name}");
                assert_eq!(program["dbapiParameterOrder"], bound["dbapiParameterOrder"], "{id}/{name}");
            }
            assert_eq!(program["parameterSources"], bound["parameterSources"], "{id}/{name}");
        }
    }
}
#[test]
fn export_does_not_refuse_parameters_whose_domain_excludes_the_witness() {
    let r = request("read_many");
    let mut model: Value = serde_json::from_str(r["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let owner = model["modules"][0]["elements"]
        .as_array_mut().unwrap().iter_mut().find(|e| e["id"] == "owner").unwrap();
    owner["allowedValues"] = json!([{"string":"red"},{"string":"blue"}]);
    let text = model.to_string();
    let mut binding = r["binding"].clone();
    binding["modelJson"] = json!(text);
    binding["modelSha256"] = json!(weft_core::json::sha256(text.as_bytes()));
    let module = weft_postgresql::table_operation::PreparedOperationModule::prepare(
        &json!({"version":"weft.table-operation-module/0.1","target":r["target"],"binding":binding,"module":r["module"]}).to_string()).unwrap();
    let operation = module.prepare_operation("read_many").unwrap();
    let entry: Value = serde_json::from_str(&operation.export_json()).unwrap();
    assert_eq!(entry["kind"], "read", "{entry}");
    let red = operation.bind_json(&json!({"call":{"kind":"single","inputs":{"owner":{"string":"red"}}}}).to_string());
    let red: Value = serde_json::from_str(&red).unwrap();
    assert_eq!(red["status"], "compiled", "{red}");
    assert_eq!(red["dbapiSql"], entry["shapes"]["single"]["dbapiSql"]);
    let green = operation.bind_json(&json!({"call":{"kind":"single","inputs":{"owner":{"string":"green"}}}}).to_string());
    assert!(green.contains("blocked"), "{green}");
}

#[test]
fn no_public_path_compiles_a_caller_value_that_skips_the_domain_check() {
    let r = request("read_many");
    let mut model: Value = serde_json::from_str(r["binding"]["modelJson"].as_str().unwrap()).unwrap();
    let owner = model["modules"][0]["elements"]
        .as_array_mut().unwrap().iter_mut().find(|e| e["id"] == "owner").unwrap();
    owner["allowedValues"] = json!([{"string":"red"},{"string":"blue"}]);
    let text = model.to_string();
    let mut binding = r["binding"].clone();
    binding["modelJson"] = json!(text);
    binding["modelSha256"] = json!(weft_core::json::sha256(text.as_bytes()));
    let module = weft_core::table_operation::prepare_module_json(
        &json!({"version":"weft.table-operation-module/0.1","target":r["target"],"binding":binding,"module":r["module"]}).to_string()).unwrap();
    let operation = module.prepare_operation("read_many").unwrap();
    assert!(operation.bind_witness_shape("bogus").is_err());
    assert!(operation.bind_witness_shape("single+after").is_err());
    assert!(operation.bind_witness_shape("batch").is_err());
    let shape = operation.bind_witness_shape("single").unwrap();
    let program = shape
        .lower_shape_with(|admitted| weft_postgresql::table_operation::compile_admitted(admitted, true))
        .unwrap();
    assert_eq!(program["nativeInputs"], json!([{"owner":"a"}]));
    let refused = operation.bind_json(&json!({"call":{"kind":"single","inputs":{"owner":{"string":"green"}}}}).to_string());
    assert!(refused.is_err());
}
