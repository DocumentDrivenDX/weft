// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::{json, Value};

fn table(name: &str, key: &[&str], columns: &[&str]) -> Value {
    json!({
        "logical": [name],
        "native": name,
        "key": key,
        "columns": columns.iter().map(|c| json!({"logical": c, "native": c, "carrier": "string", "nullable": false})).collect::<Vec<_>>(),
    })
}

fn compile(effects: Value) -> Value {
    let request = json!({
        "version": "weft.tx2-program/0.1",
        "target": "postgresql18",
        "binding": {
            "schema": "app",
            "tables": [
                table("weeks", &["id"], &["id", "status"]),
                table("entries", &["id"], &["id", "week"]),
            ],
        },
        "primaryKeys": {"entries": "entries_pkey", "weeks": "weeks_pkey"},
        "action": {"id": "submit", "effects": effects},
    });
    serde_json::from_str(&weft_postgresql::tx2_program::compile_json(&request.to_string())).unwrap()
}

fn effects() -> Value {
    json!([
        {"id": "add", "kind": "insert", "record": "entries", "rows": [{"id": {"input": "entry"}, "week": "w1"}], "index": 0},
        {"id": "open", "kind": "assert", "record": "weeks", "where": {"eq": ["id", {"input": "week"}]}, "limit": 1, "expect": {"min": 1, "max": 1}, "index": 1},
        {"id": "close", "kind": "set", "record": "weeks", "key": {"input": "week"}, "values": {"status": "closed"}, "expect": {"min": 1}, "index": 2},
        {"id": "drop", "kind": "delete", "record": "entries", "key": {"input": "entry"}, "index": 3},
    ])
}

#[test]
fn one_statement_per_effect_in_order() {
    let program = compile(effects());
    assert_eq!(program["status"], "compiled", "{program}");
    let statements = program["statements"].as_array().unwrap();
    let ids: Vec<_> = statements.iter().map(|s| s["effect"].as_str().unwrap()).collect();
    assert_eq!(ids, ["add", "open", "close", "drop"]);
    for (index, statement) in statements.iter().enumerate() {
        assert_eq!(statement["index"], index);
        assert!(statement["sql"].as_str().unwrap().contains("AS status_row"));
    }
    assert_eq!(
        program["refusals"],
        json!({"entries_pkey": {"code": "key_conflict", "message": "A row with this key already exists in entries"}})
    );
}

#[test]
fn an_insert_never_returns_rows_and_an_assert_locks_its_matches() {
    let program = compile(effects());
    let sql = |i: usize| program["statements"][i]["sql"].as_str().unwrap().to_owned();
    assert!(!sql(0).contains("RETURNING"), "{}", sql(0));
    assert!(sql(1).contains("LIMIT 2 FOR UPDATE"), "{}", sql(1));
    assert!(sql(2).contains("RETURNING 1") && sql(3).contains("RETURNING 1"));
    assert_eq!(
        program["statements"][0]["parameters"],
        json!([
            {"id": "slot0", "source": {"kind": "input", "name": "entry"}, "carrier": "string", "nullable": false},
            {"id": "slot1", "source": {"kind": "literal", "value": "w1"}, "carrier": "string", "nullable": false},
        ])
    );
}

#[test]
fn what_the_profile_does_not_lower_is_refused() {
    let refused = [
        json!({"id": "s", "kind": "set", "record": "weeks", "where": {"eq": ["id", "w1"]}, "limit": 2, "values": {"status": "x"}}),
        json!({"id": "m", "kind": "insert", "record": "weeks", "rows": [{"id": "x", "status": "y"}], "on_conflict": "merge"}),
        json!({"id": "c", "kind": "assert", "record": "weeks", "where": {"contains": ["status", "o"]}, "limit": 1, "expect": {"min": 1}}),
        json!({"id": "k", "kind": "set", "record": "weeks", "key": "w1", "values": {"id": "z"}}),
        json!({"id": "r", "kind": "set", "record": "weeks", "key": "w1", "values": {"status": "z"}, "expect": {"min": 1, "on_unmet": "report"}}),
        json!({"id": "u", "kind": "insert", "record": "nowhere", "rows": [{"id": "x"}]}),
        json!({"id": "e", "kind": "emit", "channel": "c"}),
        json!({"id": "n", "kind": "insert", "record": "entries", "rows": [{"week": "w1"}]}),
        json!({"id": "d", "kind": "insert", "record": "entries", "rows": [{"id": "a", "week": null}]}),
    ];
    for effect in refused {
        let program = compile(json!([effect]));
        assert_eq!(program["status"], "blocked", "{effect}: {program}");
    }
}

#[test]
fn an_insert_into_a_table_with_no_named_key_constraint_is_refused() {
    let request = json!({
        "version": "weft.tx2-program/0.1",
        "target": "postgresql18",
        "binding": {"schema": null, "tables": [table("entries", &["id"], &["id"])]},
        "action": {"id": "a", "effects": [{"id": "add", "kind": "insert", "record": "entries", "rows": [{"id": "x"}]}]},
    });
    let program: Value =
        serde_json::from_str(&weft_postgresql::tx2_program::compile_json(&request.to_string())).unwrap();
    assert_eq!(program["status"], "blocked", "{program}");
}
