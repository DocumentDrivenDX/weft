// SPDX-License-Identifier: MIT OR Apache-2.0
//! `records.read`: bounded keyset pages of stored records for the Truss bulk-load audit.

use super::copy;
use super::program::{obligation, refusal, Cx, Entry, Flow, Read, ReadKind, Spec};
use super::statement::Statement;
use super::values::parse_decimal;
use base64::{engine::general_purpose::URL_SAFE, Engine as _};
use serde::Deserialize;
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "records.read";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 2,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

const MAX_PAGE: usize = 1_024;
const DEFAULT_LIMIT: &str = "128";
// Measure the SQL cell before transport escaping. Leave room for the outer
// results envelope and its JSON escapes under the shared 48 MiB limit.
const MAX_CELL_BYTES: usize = 8 << 20;

// Page over live copy items in primary-key order. A missing or ambiguous
// companion yields NULL so the checker can report the broken record.
const RECORDS_SQL: &str = r#"
WITH snapshot AS MATERIALIZED (
    SELECT pg_catalog.current_setting('transaction_isolation') IN ('repeatable read', 'serializable')
           AND pg_catalog.current_setting('transaction_read_only') = 'on'
           AND NOT (
               pg_catalog.row_security_active('truss.graph_copy_item'::pg_catalog.regclass)
               OR pg_catalog.row_security_active('truss.object'::pg_catalog.regclass)
               OR pg_catalog.row_security_active('truss.object_key_bucket'::pg_catalog.regclass)
               OR pg_catalog.row_security_active('truss.edge'::pg_catalog.regclass)
           ) AS supported,
           pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(
               pg_catalog.concat_ws('/', pg_catalog.current_database(), pg_catalog.pg_backend_pid(),
                   EXTRACT(EPOCH FROM pg_catalog.transaction_timestamp()),
                   pg_catalog.pg_current_snapshot(), $7::pg_catalog.text), 'UTF8')), 'hex') AS stamp
),
candidates AS MATERIALIZED (
    SELECT item.*
    FROM (VALUES ('link'), ('node')) AS kinds(kind)
    CROSS JOIN LATERAL (
        SELECT i.* FROM ONLY truss.graph_copy_item i
        WHERE i.live AND i.kind = kinds.kind
          AND (SELECT supported AND ($1 = '' OR stamp = $1) FROM snapshot)
          AND kinds.kind COLLATE pg_catalog."C" >= $2::pg_catalog.text
          AND (i.type_id, i.key_sha256) > (
              CASE WHEN kinds.kind = $2 THEN $3::pg_catalog.int4 ELSE '-2147483648'::pg_catalog.int4 END,
              CASE WHEN kinds.kind = $2 THEN pg_catalog.decode($4, 'hex') ELSE ''::pg_catalog.bytea END
          )
        ORDER BY i.type_id, i.key_sha256
        LIMIT ($5::pg_catalog.int4 + 1)
    ) item
    ORDER BY item.kind COLLATE pg_catalog."C", item.type_id, item.key_sha256
    LIMIT ($5::pg_catalog.int4 + 1)
),
edges AS MATERIALIZED (
    SELECT DISTINCT e.id, e.rel_type_id, e.source_id, e.source_type, e.target_id, e.target_type
    FROM candidates i JOIN ONLY truss.edge e
      ON i.kind = 'link' AND e.id = i.edge_id AND e.rel_type_id = i.type_id
),
endpoint_ids AS (
    SELECT source_id AS id, source_type AS type_id FROM edges
    UNION
    SELECT target_id, target_type FROM edges
),
endpoints AS MATERIALIZED (
    SELECT n.object_id, n.type_id, pg_catalog.min(pg_catalog.encode(n.key_bytes, 'hex')) AS key_hex
    FROM ONLY truss.graph_copy_item n JOIN endpoint_ids ids
      ON n.object_id = ids.id AND n.type_id = ids.type_id
    WHERE n.kind = 'node' AND n.live
    GROUP BY n.object_id, n.type_id
    HAVING pg_catalog.count(*) = 1
),
projected AS (
    SELECT i.kind, i.type_id, i.key_sha256,
           pg_catalog.jsonb_build_object(
               'digest', pg_catalog.encode(i.key_sha256, 'hex'),
               'record', pg_catalog.jsonb_build_object(
                   'kind', i.kind, 'typeId', i.type_id::pg_catalog.text,
                   'itemKey', pg_catalog.encode(i.key_bytes, 'hex'), 'item', i.item,
                   'props', obj.props, 'bucketKey', pg_catalog.encode(bucket.key_bytes, 'hex'),
                   'sourceKey', CASE WHEN i.kind = 'node' THEN '' ELSE src.key_hex END,
                   'targetKey', CASE WHEN i.kind = 'node' THEN '' ELSE dst.key_hex END
               )
           ) AS payload
    FROM candidates i
    LEFT JOIN LATERAL (
        SELECT pg_catalog.min(o.type_id) AS type_id, pg_catalog.min(o.props) AS props
        FROM (
            SELECT o.type_id, o.props::pg_catalog.text AS props
            FROM ONLY truss.object o
            WHERE o.id = i.object_id AND (i.kind = 'link' OR o.type_id = i.type_id)
            LIMIT 2
        ) o
        HAVING pg_catalog.count(*) = 1
    ) obj ON true
    LEFT JOIN LATERAL (
        SELECT (pg_catalog.array_agg(b.key_bytes))[1] AS key_bytes
        FROM (
            SELECT b.key_bytes FROM ONLY truss.object_key_bucket b
            WHERE b.object_id = i.object_id AND b.type_id = obj.type_id
            LIMIT 2
        ) b
        HAVING pg_catalog.count(*) = 1
    ) bucket ON true
    LEFT JOIN edges e ON i.kind = 'link' AND e.id = i.edge_id AND e.rel_type_id = i.type_id
    LEFT JOIN endpoints src ON src.object_id = e.source_id AND src.type_id = e.source_type
    LEFT JOIN endpoints dst ON dst.object_id = e.target_id AND dst.type_id = e.target_type
),
sized AS (
    SELECT *, pg_catalog.row_number() OVER page_order AS position,
           pg_catalog.sum(pg_catalog.octet_length(pg_catalog.convert_to(payload::pg_catalog.text, 'UTF8'))::pg_catalog.int8 + 2)
               OVER page_order AS bytes
    FROM projected
    WINDOW page_order AS (ORDER BY kind COLLATE pg_catalog."C", type_id, key_sha256 ROWS UNBOUNDED PRECEDING)
),
page AS (
    SELECT coalesce(pg_catalog.jsonb_agg(payload ORDER BY position)
                    FILTER (WHERE position <= $5::pg_catalog.int4 AND bytes <= $6::pg_catalog.int8 - 256),
                    '[]'::pg_catalog.jsonb) AS rows,
           coalesce(pg_catalog.bool_or(position > $5::pg_catalog.int4 OR bytes > $6::pg_catalog.int8 - 256), false) AS more,
           coalesce(pg_catalog.bool_or(position = 1 AND bytes > $6::pg_catalog.int8 - 256), false) AS oversized
    FROM sized
)
SELECT CASE
    WHEN NOT snapshot.supported THEN '"unsupported_profile"'
    WHEN $1 <> '' AND snapshot.stamp <> $1 THEN '"snapshot_changed"'
    WHEN page.oversized THEN '"record_too_large"'
    ELSE pg_catalog.jsonb_build_object('stamp', snapshot.stamp, 'rows', page.rows, 'more', page.more)::pg_catalog.text
END
FROM snapshot CROSS JOIN page
"#;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct RecordKey(String, i32, String);

struct Cursor {
    stamp: String,
    key: RecordKey,
}

impl Cursor {
    fn encode(&self) -> String {
        let RecordKey(kind, type_id, digest) = &self.key;
        URL_SAFE.encode(json!([self.stamp, kind, type_id, digest]).to_string())
    }

    fn decode(token: &str) -> Option<Self> {
        if token.len() > 256 {
            return None;
        }
        let (stamp, kind, type_id, digest): (String, String, i32, String) =
            serde_json::from_slice(&URL_SAFE.decode(token).ok()?).ok()?;
        let cursor = Self {
            stamp,
            key: RecordKey(kind, type_id, digest),
        };
        (is_digest(&cursor.stamp) && cursor.key.valid() && cursor.encode() == token)
            .then_some(cursor)
    }
}

impl RecordKey {
    fn valid(&self) -> bool {
        matches!(self.0.as_str(), "link" | "node") && is_digest(&self.2)
    }
}

fn is_hex(text: &str) -> bool {
    text.len() % 2 == 0 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && is_hex(text)
}

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input
        .keys()
        .any(|name| name != "continuation" && name != "limit")
    {
        return Err(invalid("Input allows only continuation and limit"));
    }
    let limit = input
        .get("limit")
        .map_or(Some(DEFAULT_LIMIT), Value::as_str)
        .filter(|limit| parse_decimal(limit).is_some_and(|n| (1..=MAX_PAGE as u128).contains(&n)))
        .ok_or_else(|| invalid("Limit requires a bounded canonical decimal string"))?;
    let token = input.get("continuation").unwrap_or(&Value::Null);
    if !token.is_null() && token.as_str().and_then(Cursor::decode).is_none() {
        return Err(invalid("Invalid continuation"));
    }
    Ok(json!({"continuation": token, "limit": limit}))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let limit = cx.input["limit"]
        .as_str()
        .and_then(|limit| limit.parse::<usize>().ok())
        .filter(|limit| (1..=MAX_PAGE).contains(limit))
        .ok_or_else(|| obligation("Invalid page limit"))?;
    let cursor = match &cx.input["continuation"] {
        Value::Null => None,
        token => Some(
            token
                .as_str()
                .and_then(Cursor::decode)
                .ok_or_else(|| obligation("Invalid page continuation"))?,
        ),
    };
    let mut params = cursor.as_ref().map_or_else(
        || vec![String::new(), String::new(), "0".into(), String::new()],
        |cursor| {
            vec![
                cursor.stamp.clone(),
                cursor.key.0.clone(),
                cursor.key.1.to_string(),
                cursor.key.2.clone(),
            ]
        },
    );
    params.extend([
        limit.to_string(),
        MAX_CELL_BYTES.to_string(),
        cx.release.sha256.clone(),
    ]);
    let read = Read {
        key: weft_core::mutation::canonical(&json!(["records", cx.input])),
        kind: ReadKind::Demanded,
        statement: Statement {
            sql: RECORDS_SQL.to_string(),
            params,
        },
    };
    match cx.read(read)? {
        Entry::Native(sqlstate) if sqlstate == "42501" => {
            Err(refusal("authorization_denied", None, &sqlstate))
        }
        Entry::Native(sqlstate) => Err(copy::native(&sqlstate, "Stored record read failed")),
        Entry::Cell(None) => Err(obligation("Records read returned no cell")),
        Entry::Cell(Some(cell)) => decode(&cell, cursor.as_ref(), limit),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    stamp: String,
    rows: Vec<StoredRow>,
    more: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredRow {
    digest: String,
    record: Value,
}

fn record_key(row: &StoredRow) -> Option<RecordKey> {
    let record = row.record.as_object()?;
    if record.len() != 8 {
        return None;
    }
    let kind = record.get("kind")?.as_str()?;
    let type_id = record.get("typeId")?.as_str()?;
    let number = type_id.parse::<i32>().ok()?;
    if number.to_string() != type_id {
        return None;
    }
    for member in ["itemKey", "bucketKey", "sourceKey", "targetKey"] {
        let text = record.get(member)?.as_str()?;
        if !is_hex(text)
            || (matches!(member, "sourceKey" | "targetKey") && kind == "node" && !text.is_empty())
        {
            return None;
        }
    }
    record.get("props")?.as_str()?;
    record.get("item")?.as_str()?;
    let key = RecordKey(kind.to_string(), number, row.digest.clone());
    key.valid().then_some(key)
}

fn decode(cell: &str, cursor: Option<&Cursor>, limit: usize) -> Flow<Value> {
    match cell {
        "\"unsupported_profile\"" => {
            return Err(refusal(
                "unsupported_profile",
                None,
                "Records read requires a read-only repeatable snapshot with full store visibility",
            ))
        }
        "\"snapshot_changed\"" => {
            return Err(refusal(
                "snapshot_changed",
                None,
                "Restart the audit in one transaction",
            ))
        }
        "\"record_too_large\"" => {
            return Err(refusal(
                "record_too_large",
                None,
                "A stored record exceeds the page byte bound",
            ))
        }
        _ => {}
    }
    if cell.len() > MAX_CELL_BYTES {
        return Err(obligation("Records page exceeds the byte bound"));
    }
    let page: Page =
        serde_json::from_str(cell).map_err(|_| obligation("Malformed records page"))?;
    if !is_digest(&page.stamp)
        || cursor.is_some_and(|cursor| cursor.stamp != page.stamp)
        || page.rows.len() > limit
        || (page.more && page.rows.is_empty())
    {
        return Err(obligation("Invalid records page bounds or snapshot"));
    }
    let mut last = cursor.map(|cursor| cursor.key.clone());
    let mut records = Vec::with_capacity(page.rows.len());
    for row in page.rows {
        let key = record_key(&row)
            .ok_or_else(|| obligation("Invalid stored record or missing or ambiguous companion"))?;
        if last.as_ref().is_some_and(|prior| *prior >= key) {
            return Err(obligation("Stored records must advance in key order"));
        }
        last = Some(key);
        records.push(row.record);
    }
    let continuation = if page.more {
        last.map(|key| {
            Cursor {
                stamp: page.stamp,
                key,
            }
            .encode()
        })
    } else {
        None
    };
    Ok(json!({"records": records, "continuation": continuation}))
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
    use crate::truss_graph::plan::harness::run_with_protocol;

    fn row(kind: &str, number: i32, digest: &str) -> Value {
        json!({
            "digest": digest.repeat(32),
            "record": {"kind": kind, "typeId": number.to_string(), "itemKey": "61", "props": "{}",
                       "item": "{}", "bucketKey": "61", "sourceKey": "", "targetKey": ""}
        })
    }

    fn page(rows: &[Value], more: bool) -> String {
        json!({"stamp": "aa".repeat(32), "rows": rows, "more": more}).to_string()
    }

    #[test]
    fn continuation_advances_and_terminates() {
        let result = run_with_protocol(
            &SPEC,
            json!({"limit": "1"}),
            super::super::program::PROTOCOL,
            |_| Ok(Some(page(&[row("link", 2, "bb")], true))),
        )
        .outcome;
        let token = result["value"]["continuation"].as_str().unwrap();
        let cursor = Cursor::decode(token).unwrap();
        assert_eq!(cursor.key, RecordKey("link".into(), 2, "bb".repeat(32)));
        let result = run_with_protocol(
            &SPEC,
            json!({"limit": "1", "continuation": token}),
            super::super::program::PROTOCOL,
            |_| Ok(Some(page(&[row("node", 1, "aa")], false))),
        )
        .outcome;
        assert_eq!(result["value"]["records"][0]["kind"], "node");
        assert_eq!(result["value"]["continuation"], Value::Null);

        let empty = run_with_protocol(&SPEC, json!({}), super::super::program::PROTOCOL, |_| {
            Ok(Some(page(&[], false)))
        })
        .outcome;
        assert_eq!(empty["value"], json!({"records": [], "continuation": null}));
    }

    #[test]
    fn refuses_legacy_protocol_before_sql() {
        let result: Value = serde_json::from_str(&compile_json(
            &json!({
                "protocol": "truss-host/0.2",
                "operation": OPERATION,
                "input": {},
            })
            .to_string(),
        ))
        .unwrap();
        assert_eq!(result["outcome"], "refused");
        assert_eq!(result["code"], "unsupported_protocol");
        assert!(result.get("program").is_none());
    }

    #[test]
    fn refuses_invalid_inputs_before_sql() {
        for fields in [
            json!({"limit": "0"}),
            json!({"limit": "1025"}),
            json!({"limit": 1}),
            json!({"offset": "0"}),
            json!({"continuation": "invalid"}),
        ] {
            let mut input = fields.as_object().unwrap().clone();
            input.insert(
                "release".into(),
                super::super::release::test_release_input(),
            );
            let result: Value = serde_json::from_str(&compile_json(
                &json!({
                    "protocol": "truss-host/0.3", "operation": OPERATION, "input": input,
                })
                .to_string(),
            ))
            .unwrap();
            assert_eq!(result["code"], "invalid_request");
        }
    }

    #[test]
    fn rejects_invalid_page_shape_bounds_and_order() {
        let stored = row("node", 1, "bb");
        let mut bad_type = stored.clone();
        bad_type["record"]["typeId"] = json!(1);
        let mut missing_bucket = stored.clone();
        missing_bucket["record"]["bucketKey"] = Value::Null;
        for cell in [
            "not json".to_string(),
            page(&[], true),
            page(&[row("node", 1, "cc"), stored.clone()], false),
            page(&[stored.clone(), stored.clone()], false),
            page(&[bad_type], false),
            page(&[missing_bucket], false),
            " ".repeat(MAX_CELL_BYTES + 1),
        ] {
            assert!(decode(&cell, None, 2).is_err());
        }
        assert!(decode(
            &page(&[stored.clone(), row("node", 1, "cc")], false),
            None,
            1
        )
        .is_err());

        let cursor = Cursor {
            stamp: "cc".repeat(32),
            key: RecordKey("link".into(), 1, "bb".repeat(32)),
        };
        assert!(decode(&page(&[stored], false), Some(&cursor), 2).is_err());
        let native = run_with_protocol(&SPEC, json!({}), super::super::program::PROTOCOL, |_| {
            Err("P1403")
        })
        .outcome;
        assert_eq!(native["code"], "authorization_denied");
    }
}
