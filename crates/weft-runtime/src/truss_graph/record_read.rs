// SPDX-License-Identifier: MIT OR Apache-2.0
//! `records.read`: one page of whole stored records, the shape the bulk-load
//! audit re-validates (Truss `graph-bulk-load`, slice W1).
//!
//! Unlike the routine calls in [`super::reads`], this read states its SQL here,
//! following [`super::closure`]: it scans the copy-store relations directly so
//! an audit sees exactly what was stored, before any UMF decoding. One demanded
//! statement returns a single text cell holding a JSON array of record objects;
//! paging is offset/limit over a deterministic order. Nothing is validated here
//! beyond shape: value checks belong to the follow-on check step.

use super::copy;
use super::program::{obligation, Cx, Entry, Flow, Read, ReadKind, Spec};
use super::statement::Statement;
use super::values::parse_decimal;
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "records.read";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 2,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

/// Offset bound, so a hostile program cannot demand an unbounded scan.
const MAX_OFFSET: u128 = 1 << 30;
/// Largest page admitted, bounding one result cell.
const MAX_PAGE: u128 = 65_536;
const DEFAULT_LIMIT: u128 = 1_024;

/// The members of one record object, in projection order.
const RECORD_MEMBERS: [&str; 8] = [
    "kind",
    "typeId",
    "itemKey",
    "props",
    "item",
    "bucketKey",
    "sourceKey",
    "targetKey",
];

/// The audit dump join, as one ordered page aggregated into a text cell.
const RECORDS_SQL: &str = "SELECT pg_catalog.coalesce(pg_catalog.jsonb_agg(s.rec ORDER BY s.kind, s.type_id, \
s.key_hex), '[]'::pg_catalog.jsonb)::pg_catalog.text FROM (SELECT pg_catalog.jsonb_build_object('kind', i.kind, \
'typeId', i.type_id, 'itemKey', pg_catalog.encode(i.key_bytes, 'hex'), 'props', o.props::pg_catalog.text, \
'item', i.item, 'bucketKey', pg_catalog.encode(b.key_bytes, 'hex'), 'sourceKey', \
pg_catalog.coalesce(pg_catalog.encode(sn.key_bytes, 'hex'), ''), 'targetKey', \
pg_catalog.coalesce(pg_catalog.encode(tn.key_bytes, 'hex'), '')) AS rec, i.kind, i.type_id, \
pg_catalog.encode(i.key_bytes, 'hex') AS key_hex FROM truss.graph_copy_item i \
JOIN truss.object o ON o.id = i.object_id JOIN truss.object_key_bucket b ON b.object_id = o.id \
LEFT JOIN truss.edge e ON e.id = i.edge_id LEFT JOIN truss.graph_copy_item sn \
ON sn.object_id = e.source_id AND sn.kind = 'node' LEFT JOIN truss.graph_copy_item tn \
ON tn.object_id = e.target_id AND tn.kind = 'node' ORDER BY i.kind, i.type_id, i.key_bytes \
OFFSET $1 LIMIT $2) s";

/// Input members are optional `offset` and `limit` canonical decimal strings
/// (release already removed); both default to the start of the store at
/// [`DEFAULT_LIMIT`] records.
fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| {
        json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}})
    };
    if !input.keys().all(|name| name == "offset" || name == "limit") {
        return Err(invalid("Input allows only offset and limit"));
    }
    let mut offset = 0u128;
    let mut limit = DEFAULT_LIMIT;
    for (name, value) in input {
        let text = value
            .as_str()
            .ok_or_else(|| invalid("Offset and limit require canonical decimal strings"))?;
        let number = parse_decimal(text)
            .ok_or_else(|| invalid("Offset and limit require canonical decimal strings"))?;
        match name.as_str() {
            "offset" if number <= MAX_OFFSET => offset = number,
            "limit" if (1..=MAX_PAGE).contains(&number) => limit = number,
            _ => return Err(invalid("Offset or limit bound exceeded")),
        }
    }
    Ok(json!({"offset": offset.to_string(), "limit": limit.to_string()}))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let offset = parse_decimal(cx.input["offset"].as_str().expect("normalized")).expect("normalized");
    let limit = parse_decimal(cx.input["limit"].as_str().expect("normalized")).expect("normalized");
    let read = Read {
        key: weft_core::mutation::canonical(&json!(["records", offset, limit])),
        kind: ReadKind::Demanded,
        statement: Statement {
            sql: RECORDS_SQL.to_string(),
            params: vec![offset.to_string(), limit.to_string()],
        },
    };
    match cx.read(read)? {
        Entry::Native(sqlstate) => Err(copy::native(&sqlstate, "Stored record read failed")),
        Entry::Cell(None) => Err(obligation("Records read returned no cell")),
        Entry::Cell(Some(cell)) => decode(&cell, offset, limit),
    }
}

/// Even-length lowercase hex, as `encode(…, 'hex')` produces.
fn admit_hex(value: &Value) -> bool {
    value.as_str().is_some_and(|text| {
        text.len() % 2 == 0 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn admit_record(record: &Value) -> bool {
    let Some(object) = record.as_object() else {
        return false;
    };
    object.len() == RECORD_MEMBERS.len()
        && RECORD_MEMBERS.iter().all(|name| object.contains_key(*name))
        && ["node", "link"].contains(&object["kind"].as_str().unwrap_or(""))
        && object["typeId"].as_str().is_some_and(|id| !id.is_empty())
        && admit_hex(&object["itemKey"])
        && admit_hex(&object["bucketKey"])
        && (admit_hex(&object["sourceKey"]) || object["sourceKey"].as_str() == Some(""))
        && (admit_hex(&object["targetKey"]) || object["targetKey"].as_str() == Some(""))
        && object["props"].as_str().is_some_and(|text| !text.is_empty())
        && object["item"].as_str().is_some_and(|text| !text.is_empty())
}

/// One admitted page: the records themselves plus where the next page starts.
fn decode(cell: &str, offset: u128, limit: u128) -> Flow<Value> {
    let records: Vec<Value> = serde_json::from_str(cell)
        .map_err(|_| obligation("Records payload must be a JSON array"))?;
    if !records.iter().all(admit_record) {
        return Err(obligation("A stored record failed admission"));
    }
    Ok(json!({
        "records": records,
        "nextOffset": (offset + records.len() as u128).to_string(),
        "eof": (records.len() as u128) < limit,
    }))
}

pub fn compile_json(request: &str) -> String {
    super::program::compile(&SPEC, request)
}

pub fn check_json(program: &str, results: &str) -> String {
    super::program::check(&SPEC, program, results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::plan::harness::{run, Answer};
    use serde_json::Value;

    fn record(kind: &str) -> Value {
        json!({"kind": kind, "typeId": "Person", "itemKey": "616c696365", "props": "{}",
               "item": "{\"type\":[\"doc\",\"m\",\"Person\"]}", "bucketKey": "616c696365",
               "sourceKey": "", "targetKey": ""})
    }

    fn page(records: &[Value]) -> Answer {
        Ok(Some(Value::Array(records.iter().cloned().collect()).to_string()))
    }

    #[test]
    fn one_page_of_records_completes_in_two_rounds() {
        let run = run(&SPEC, json!({"limit": "2"}), |_| page(&[record("node"), record("link")]));
        assert_eq!(run.outcome["outcome"], "ok");
        let value = &run.outcome["value"];
        assert_eq!(value["records"].as_array().unwrap().len(), 2);
        assert_eq!(value["nextOffset"], json!("2"));
        assert_eq!(value["eof"], json!(false));
        let response: Value =
            serde_json::from_str(&crate::truss_host::call_json(
                "compile_truss_records_read_json",
                &serde_json::to_string(&json!({"protocol": "truss-host/0.3", "operation": OPERATION,
                    "input": {"release": crate::truss_graph::release::test_release_input(), "limit": "2"}}))
                    .unwrap(),
            ))
            .unwrap();
        let program = &response["program"];
        assert!(program["statements"][0]["sql"]
            .as_str()
            .unwrap()
            .contains("truss.graph_copy_item i"));
        assert_eq!(
            program["statements"][0]["params"],
            json!([{"family": "text", "value": "0"}, {"family": "text", "value": "2"}])
        );
        assert!(program.get("setup").is_some());
        assert_eq!(program["obligations"], json!(["text_results", "transaction_setup", "operation_savepoint"]));
    }

    #[test]
    fn an_empty_store_reads_one_empty_page() {
        let run = run(&SPEC, json!({}), |_| page(&[]));
        assert_eq!(run.outcome["outcome"], "ok");
        assert_eq!(run.outcome["value"]["records"], json!([]));
        assert_eq!(run.outcome["value"]["nextOffset"], json!("0"));
        assert_eq!(run.outcome["value"]["eof"], json!(true));
    }

    #[test]
    fn bounds_and_members_are_refused_before_any_statement() {
        for input in [
            json!({"limit": "0"}),
            json!({"limit": "65537"}),
            json!({"offset": "-1"}),
            json!({"offset": "0", "type": "node"}),
            json!({"limit": true}),
        ] {
            let outcome: Value =
                serde_json::from_str(&compile_json(&serde_json::to_string(&json!({
                    "protocol": "truss-host/0.3", "operation": OPERATION,
                    "input": input,
                    "release": crate::truss_graph::release::test_release_input(),
                })).unwrap())).unwrap();
            assert_eq!(outcome["outcome"], "refused", "{input}");
            assert_eq!(outcome["code"], "invalid_request", "{input}");
        }
    }

    #[test]
    fn malformed_pages_and_native_errors_are_terminal() {
        for cell in ["[1]", "not json", "{\"kind\":\"node\"}"] {
            let outcome: Value = run_payload(cell);
            assert_eq!(outcome["outcome"], "error", "{cell}");
            assert_eq!(outcome["class"], "execution_obligation", "{cell}");
        }
        let bad_kind = json!([json!({"kind": "edge"})]).to_string();
        assert_eq!(run_payload(&bad_kind)["message"], "A stored record failed admission");
        let native = run_native("P1403");
        assert_eq!(native["code"], "authorization_denied");
    }

    fn run_payload(cell: &str) -> Value {
        let run = run(&SPEC, json!({}), |_| Ok(Some(cell.to_string())));
        run.outcome
    }

    fn run_native(state: &'static str) -> Value {
        run(&SPEC, json!({}), |_| Err(state)).outcome
    }
}