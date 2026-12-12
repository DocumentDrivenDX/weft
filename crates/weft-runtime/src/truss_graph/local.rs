// SPDX-License-Identifier: MIT OR Apache-2.0
//! Local PGlite replica (CONTRACT-020 §16). The page owns the transaction.
use super::copy::{copy_item, endpoint, type_and_key};
use super::program::{outcome_error, refused_envelope};
use super::statement::Statement;
use crate::truss_host::{seal_program, verify_digest};
use serde_json::{Map, Value};
use std::collections::HashSet;
use weft_core::json::checked_json_bounded;

const PROTOCOL: &str = "weft-copy/0.1";
const FORMAT: &str = "2";

fn sql(text: &str, params: Vec<String>, columns: u8) -> Value {
    let mut statement = Statement {
        sql: text.into(),
        params,
    }
    .into_json();
    statement["columns"] = columns.into();
    statement
}

fn schema() -> Vec<Value> {
    // Hash indexes compare the whole address without a B-tree key size limit.
    let mut statements = vec![];
    for table in ["copy_nodes", "copy_links"] {
        statements.push(sql(
            &format!(
                "CREATE TABLE IF NOT EXISTS {table} (address jsonb NOT NULL, item jsonb NOT NULL)"
            ),
            vec![],
            0,
        ));
        statements.push(sql(
            &format!("CREATE INDEX IF NOT EXISTS {table}_address ON {table} USING hash(address)"),
            vec![],
            0,
        ));
    }
    // Bound the B-tree entry even for long UTF-8 types and keys.
    statements.push(sql(
        r#"CREATE INDEX IF NOT EXISTS copy_nodes_list ON copy_nodes (
           (left((address->'type')::text,128) COLLATE "C"),
           (left((address->'key')::text,384) COLLATE "C"))"#,
        vec![],
        0,
    ));
    for end in ["source", "target"] {
        let index = format!(
            "CREATE INDEX IF NOT EXISTS copy_links_{end}
                             ON copy_links USING hash((item->'{end}'))"
        );
        statements.push(sql(&index, vec![], 0));
    }
    statements.push(sql(
        "CREATE TABLE IF NOT EXISTS copy_position (
           singleton boolean PRIMARY KEY CHECK (singleton), format text NOT NULL, held text)",
        vec![],
        0,
    ));
    statements.push(sql(
        "INSERT INTO copy_position VALUES (true,$1,NULL) ON CONFLICT DO NOTHING",
        vec![FORMAT.into()],
        0,
    ));
    statements
}

fn apply(items: &[Value]) -> Option<Vec<Value>> {
    if items.is_empty() || !items.iter().all(|item| copy_item(item, false)) {
        return None;
    }
    let mut statements = vec![];
    let mut seen = HashSet::new();
    for (table, live, deleted) in [
        ("copy_nodes", "node", "deletedNode"),
        ("copy_links", "link", "deletedLink"),
    ] {
        let batch: Vec<_> = items
            .iter()
            .filter_map(|item| item.get(live).or_else(|| item.get(deleted)))
            .collect();
        if batch.is_empty() {
            continue;
        }
        // MERGE would insert both rows for a repeated new address.
        if batch
            .iter()
            .any(|item| !seen.insert((&item["type"], &item["key"])))
        {
            return None;
        }
        // A tombstone has only type and key.
        let merge = format!(
            "MERGE INTO {table} d
            USING (SELECT jsonb_build_object('type',v->'type','key',v->'key') AS address, v
                   FROM jsonb_array_elements($1::text::jsonb) AS v) s
            ON d.address = s.address
            WHEN MATCHED AND NOT (v ? 'version') THEN DELETE
            WHEN MATCHED THEN UPDATE SET item = v
            WHEN NOT MATCHED AND v ? 'version' THEN INSERT VALUES (s.address,v)"
        );
        statements.push(sql(&merge, vec![serde_json::to_string(&batch).ok()?], 0));
    }
    Some(statements)
}

fn compile(request: &str) -> Option<Value> {
    let req = checked_json_bounded(request, 8 << 20, 132, 8 << 20).ok()?;
    if req.as_object()?.len() != 3 || req["protocol"] != PROTOCOL {
        return None;
    }
    let op = req["operation"].as_str()?;
    let input = &req["input"];
    let obj = input.as_object()?;
    let statements = match op {
        "copy.schema" if obj.is_empty() => schema(),
        "copy.position" if obj.is_empty() => {
            vec![sql("SELECT format,held FROM copy_position", vec![], 2)]
        }
        "copy.clear" if obj.is_empty() => vec![
            sql("DELETE FROM copy_links", vec![], 0),
            sql("DELETE FROM copy_nodes", vec![], 0),
        ],
        "copy.apply" if obj.len() == 1 => apply(input["items"].as_array()?)?,
        "copy.finish" if obj.len() == 1 => {
            let p = input["position"].as_str()?;
            if !(1..=1024).contains(&p.len()) || p.contains('\0') {
                return None;
            }
            vec![sql(
                "UPDATE copy_position SET held=$1 WHERE format=$2 RETURNING format",
                vec![p.into(), FORMAT.into()],
                1,
            )]
        }
        "copy.node" if endpoint(input) => vec![sql(
            "SELECT item::text FROM copy_nodes WHERE address=$1::text::jsonb",
            vec![input.to_string()],
            1,
        )],
        "copy.list" => {
            let limit = input["limit"].as_u64()?;
            let after = obj.get("after");
            let mut address = Map::new();
            address.insert("type".into(), input["type"].clone());
            address.insert("key".into(), after.cloned().unwrap_or(Value::Array(vec![])));
            if obj.len() != 2 + usize::from(after.is_some())
                || !(1..=1000).contains(&limit)
                || !type_and_key(&address)
            {
                return None;
            }
            vec![sql(
                r#"SELECT item::text FROM
                   (SELECT item,address->'type' AS t,(address->'key')::text AS k FROM copy_nodes) n,
                   (SELECT $1::text::jsonb AS wanted,
                     COALESCE(NULLIF($2::text,'')::jsonb::text,'') COLLATE "C" AS a) p
                   WHERE left(t::text,128) COLLATE "C"=left(wanted::text,128)
                     AND (length(wanted::text)<128 OR t=wanted)
                     AND left(k,384) COLLATE "C">=left(a,384) AND k COLLATE "C">a
                   ORDER BY left(k,384) COLLATE "C",k COLLATE "C" LIMIT $3::text::int"#,
                vec![
                    input["type"].to_string(),
                    after.map(Value::to_string).unwrap_or_default(),
                    limit.to_string(),
                ],
                1,
            )]
        }
        "copy.neighborhood" if obj.len() == 3 && type_and_key(obj) => {
            let predicate = match input["direction"].as_str()? {
                "out" => "item->'source'=$1::text::jsonb",
                "in" => "item->'target'=$1::text::jsonb",
                "both" => "item->'source'=$1::text::jsonb OR item->'target'=$1::text::jsonb",
                _ => return None,
            };
            let address = Value::Object(Map::from_iter([
                ("type".into(), input["type"].clone()),
                ("key".into(), input["key"].clone()),
            ]));
            vec![sql(
                &format!("SELECT item::text FROM copy_links WHERE {predicate}"),
                vec![address.to_string()],
                1,
            )]
        }
        _ => return None,
    };
    let program = seal_program(Map::from_iter([
        ("protocol".into(), PROTOCOL.into()),
        ("operation".into(), op.into()),
        ("format".into(), FORMAT.into()),
        ("statements".into(), Value::Array(statements)),
    ]));
    Some(Value::Object(Map::from_iter([("program".into(), program)])))
}

pub fn compile_json(request: &str) -> String {
    compile(request)
        .unwrap_or_else(|| refused_envelope("invalid_request", "Invalid copy request"))
        .to_string()
}

fn check(program: &str, results: &str) -> Option<Value> {
    let p = checked_json_bounded(program, 18 << 20, 16, 1024).ok()?;
    if p["protocol"] != PROTOCOL || p["format"] != FORMAT || !verify_digest(p.as_object()?) {
        return None;
    }
    let result = checked_json_bounded(results, results.len(), 8, results.len()).ok()?;
    let entries = result["statements"].as_array()?;
    let statements = p["statements"].as_array()?;
    if result.as_object()?.len() != 1 || entries.len() != statements.len() {
        return None;
    }
    let mut rows = &[][..];
    for (entry, stmt) in entries.iter().zip(statements) {
        rows = entry["rows"].as_array()?.as_slice();
        if entry.as_object()?.len() != 1 || (stmt["columns"] == 0 && !rows.is_empty()) {
            return None;
        }
    }
    let op = p["operation"].as_str()?;
    let value = match op {
        "copy.position" | "copy.finish" => {
            let [row] = rows else {
                return None;
            };
            let cells = row.as_array()?;
            if cells.first()?.as_str()? != FORMAT {
                return Some(refused_envelope("format_mismatch", "Recreate the copy"));
            }
            match (op, cells.as_slice()) {
                ("copy.position", [_, held]) if held.is_null() || held.is_string() => held.clone(),
                ("copy.finish", [_]) => Value::Null,
                _ => return None,
            }
        }
        "copy.node" | "copy.list" | "copy.neighborhood" => {
            let mut items = Vec::new();
            let kind = if op == "copy.neighborhood" {
                "link"
            } else {
                "node"
            };
            let params = &statements.first()?["params"];
            if op == "copy.list"
                && rows.len() > params[2]["value"].as_str()?.parse::<usize>().ok()?
            {
                return None;
            }
            for row in rows {
                let [cell] = row.as_array()?.as_slice() else {
                    return None;
                };
                let item = checked_json_bounded(cell.as_str()?, 2 << 20, 128, 2 << 20).ok()?;
                let wrapped = Value::Object(Map::from_iter([(kind.into(), item.clone())]));
                if !copy_item(&wrapped, true)
                    || (op == "copy.list" && item["type"].to_string() != params[0]["value"])
                {
                    return None;
                }
                items.push(item);
            }
            if op != "copy.node" {
                Value::Array(items)
            } else if items.len() <= 1 {
                items.pop().unwrap_or(Value::Null)
            } else {
                return None;
            }
        }
        "copy.schema" | "copy.clear" | "copy.apply" => Value::Null,
        _ => return None,
    };
    Some(Value::Object(Map::from_iter([
        ("outcome".into(), "ok".into()),
        ("value".into(), value),
    ])))
}

pub fn check_json(program: &str, results: &str) -> String {
    check(program, results)
        .unwrap_or_else(|| outcome_error("execution_obligation", "Invalid copy program or results"))
        .to_string()
}
