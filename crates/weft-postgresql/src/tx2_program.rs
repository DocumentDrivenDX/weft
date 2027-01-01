// SPDX-License-Identifier: MIT OR Apache-2.0
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use weft_core::raw_read::{Carrier, Column, Table};

const VERSION: &str = "weft.tx2-program/0.1";
type Result<T> = std::result::Result<T, String>;

fn refuse<T>(message: impl Into<String>) -> Result<T> {
    Err(message.into())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    version: String,
    target: String,
    binding: TableBinding,
    #[serde(default)]
    primary_keys: BTreeMap<String, String>,
    action: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TableBinding {
    schema: Option<String>,
    tables: Vec<Table>,
}

fn quote(name: &str) -> Result<String> {
    crate::Identifier::new(name)
        .map(|identifier| identifier.sql())
        .map_err(|_| "identifier outside the PostgreSQL 18 profile".to_owned())
}

fn text_literal(text: &str) -> Result<String> {
    weft_postgresql_emit::string_literal(text)
        .ok_or_else(|| "text literal outside the PostgreSQL 18 profile".to_owned())
}

struct Program<'a> {
    request: &'a Request,
}

impl<'a> Program<'a> {
    fn table(&self, record: &Value, at: &str) -> Result<(&'a Table, String)> {
        let logical: Vec<String> = match record {
            Value::String(name) => vec![name.clone()],
            Value::Object(parts) => ["module", "element"]
                .iter()
                .map(|part| parts.get(*part).and_then(Value::as_str).map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| format!("{at}: a record reference is a name or module and element"))?,
            _ => return refuse(format!("{at}: a record reference is a name or module and element")),
        };
        let table = self
            .request
            .binding
            .tables
            .iter()
            .find(|table| table.logical == logical)
            .ok_or_else(|| format!("{at}: the binding maps no table to this record"))?;
        let relation = match &self.request.binding.schema {
            Some(schema) => format!("{}.{}", quote(schema)?, quote(&table.native)?),
            None => quote(&table.native)?,
        };
        Ok((table, relation))
    }
}

fn column<'t>(table: &'t Table, logical: &str, at: &str) -> Result<&'t Column> {
    table
        .columns
        .iter()
        .find(|column| column.logical == logical)
        .ok_or_else(|| format!("{at}: the table has no column for field {logical}"))
}

fn key_columns<'t>(table: &'t Table, at: &str) -> Result<Vec<&'t Column>> {
    if table.key.is_empty() {
        return refuse(format!("{at}: the table declares no key"));
    }
    table.key.iter().map(|name| column(table, name, at)).collect()
}

struct Slots {
    list: Vec<Value>,
    last: String,
}

impl Slots {
    fn push(&mut self, source: Value, column: &Column) -> String {
        let identity = json!([source, column.carrier]);
        let position = self
            .list
            .iter()
            .position(|slot| json!([slot["source"], slot["carrier"]]) == identity)
            .unwrap_or_else(|| {
                self.list.push(json!({
                    "id": format!("slot{}", self.list.len()),
                    "source": source,
                    "carrier": column.carrier,
                    "nullable": column.nullable,
                }));
                self.list.len() - 1
            });
        let slot = format!("${}", position + 1);
        self.last = slot.clone();
        match column.carrier {
            Carrier::Bits128 => format!("pg_catalog.decode({slot}::pg_catalog.text,'hex')"),
            Carrier::Date => format!("{slot}::pg_catalog.text::pg_catalog.date"),
            Carrier::Timestamp => format!("{slot}::pg_catalog.text::pg_catalog.timestamptz"),
            Carrier::LocalTimestamp => format!("{slot}::pg_catalog.text::pg_catalog.timestamp"),
            Carrier::Uuid => format!("{slot}::pg_catalog.text::pg_catalog.uuid"),
            Carrier::Boolean => format!("{slot}::pg_catalog.bool"),
            Carrier::Integer | Carrier::Decimal => format!("{slot}::pg_catalog.numeric"),
            Carrier::String => format!("{slot}::pg_catalog.text"),
        }
    }

    fn value(&mut self, value: &Value, column: &Column, at: &str) -> Result<String> {
        if let Some(parts) = value.as_object() {
            let name = match (parts.len(), parts.get("input").and_then(Value::as_str)) {
                (1, Some(name)) => name,
                _ => return refuse(format!("{at}: a value is a scalar or {{\"input\": name}}")),
            };
            return Ok(self.push(json!({"kind": "input", "name": name}), column));
        }
        let fits = match (&column.carrier, value) {
            (_, Value::Null) => column.nullable,
            (Carrier::Boolean, Value::Bool(_)) => true,
            (Carrier::Integer, Value::Number(number)) => {
                number.is_i64() || number.is_u64() || number.as_f64().is_some_and(|f| f.fract() == 0.0)
            }
            (Carrier::Decimal, Value::Number(_)) => true,
            (
                Carrier::String
                | Carrier::Uuid
                | Carrier::Bits128
                | Carrier::Date
                | Carrier::Timestamp
                | Carrier::LocalTimestamp,
                Value::String(_),
            ) => true,
            _ => false,
        };
        if !fits {
            return refuse(format!("{at}: the literal does not fit the column's carrier"));
        }
        Ok(self.push(json!({"kind": "literal", "value": value}), column))
    }
}

fn echo(slot: &str, carrier: &Carrier) -> String {
    match carrier {
        Carrier::Boolean => format!("pg_catalog.to_jsonb({slot}::pg_catalog.bool)"),
        Carrier::Integer | Carrier::Decimal => format!("pg_catalog.to_jsonb({slot}::pg_catalog.numeric)"),
        _ => format!("pg_catalog.to_jsonb({slot}::pg_catalog.text)"),
    }
}

fn ordered_text(expression: String, column: &Column) -> String {
    if column.carrier == Carrier::String {
        format!("({expression} COLLATE pg_catalog.\"C\")")
    } else {
        expression
    }
}

fn predicate(
    table: &Table,
    node: &Value,
    slots: &mut Slots,
    alias: &str,
    at: &str,
) -> Result<String> {
    let parts = node
        .as_object()
        .filter(|parts| parts.len() == 1)
        .ok_or_else(|| format!("{at}: a predicate has one operator"))?;
    let (op, arg) = parts.iter().next().expect("one member");
    let field = |name: &Value| -> Result<(&Column, String)> {
        let column = column(
            table,
            name.as_str().ok_or_else(|| format!("{at}: a field name is text"))?,
            at,
        )?;
        Ok((column, format!("{alias}.{}", quote(&column.native)?)))
    };
    match op.as_str() {
        "eq" | "ne" | "lt" | "lte" | "gt" | "gte" => {
            let pair = arg
                .as_array()
                .filter(|pair| pair.len() == 2)
                .ok_or_else(|| format!("{at}: {op} takes a field and a value"))?;
            let (column, reference) = field(&pair[0])?;
            if pair[1].is_null() {
                return refuse(format!("{at}: compare with null through is_null"));
            }
            let value = slots.value(&pair[1], column, at)?;
            Ok(match op.as_str() {
                "eq" => format!("({reference} OPERATOR(pg_catalog.=) {value})"),
                "ne" => format!("({reference} IS DISTINCT FROM {value})"),
                ordered => {
                    let symbol = match ordered {
                        "lt" => "<",
                        "lte" => "<=",
                        "gt" => ">",
                        _ => ">=",
                    };
                    format!(
                        "({} OPERATOR(pg_catalog.{symbol}) {})",
                        ordered_text(reference, column),
                        ordered_text(value, column)
                    )
                }
            })
        }
        "in" => {
            let pair = arg
                .as_array()
                .filter(|pair| pair.len() == 2)
                .ok_or_else(|| format!("{at}: in takes a field and a list"))?;
            let (column, reference) = field(&pair[0])?;
            let items = pair[1]
                .as_array()
                .filter(|items| !items.is_empty())
                .ok_or_else(|| format!("{at}: in takes a non-empty list"))?;
            let values = items
                .iter()
                .map(|item| {
                    if item.is_null() {
                        return refuse(format!("{at}: a list holds no null"));
                    }
                    slots.value(item, column, at)
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(format!("({reference} IN ({}))", values.join(", ")))
        }
        "and" | "or" => {
            let terms = arg
                .as_array()
                .filter(|terms| !terms.is_empty())
                .ok_or_else(|| format!("{at}: {op} takes a list of predicates"))?
                .iter()
                .map(|term| predicate(table, term, slots, alias, at))
                .collect::<Result<Vec<_>>>()?;
            Ok(format!(
                "({})",
                terms.join(if op == "and" { " AND " } else { " OR " })
            ))
        }
        "not" => Ok(format!("(NOT {})", predicate(table, arg, slots, alias, at)?)),
        "is_null" | "not_null" => {
            let (_, reference) = field(arg)?;
            Ok(format!(
                "({reference} IS {}NULL)",
                if op == "not_null" { "NOT " } else { "" }
            ))
        }
        _ => refuse(format!(
            "{at}: the {op} predicate is not lowered by this profile"
        )),
    }
}

fn exact_key(
    table: &Table,
    key: &Value,
    slots: &mut Slots,
    alias: &str,
    at: &str,
) -> Result<String> {
    let columns = key_columns(table, at)?;
    let values: Vec<&Value> = if columns.len() == 1 {
        vec![key]
    } else {
        let members = key
            .as_object()
            .filter(|members| members.len() == columns.len())
            .ok_or_else(|| format!("{at}: a composite key names each key field"))?;
        columns
            .iter()
            .map(|column| {
                members
                    .get(&column.logical)
                    .ok_or_else(|| format!("{at}: a composite key names each key field"))
            })
            .collect::<Result<Vec<_>>>()?
    };
    let terms = columns
        .iter()
        .zip(values)
        .map(|(column, value)| {
            if value.is_null() {
                return refuse(format!("{at}: a key component is not null"));
            }
            Ok(format!(
                "({alias}.{} OPERATOR(pg_catalog.=) {})",
                quote(&column.native)?,
                slots.value(value, column, at)?
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(terms.join(" AND "))
}

struct Bounds {
    min: Option<u64>,
    max: Option<u64>,
    report: bool,
}

impl Bounds {
    fn of(effect: &Value, at: &str) -> Result<Option<Bounds>> {
        let Some(expect) = effect.get("expect") else {
            return Ok(None);
        };
        let bound = |name: &str| expect.get(name).and_then(Value::as_u64);
        let report = expect.get("on_unmet").and_then(Value::as_str) == Some("report");
        if bound("min").is_none() && bound("max").is_none() {
            return refuse(format!("{at}/expect: expect sets min, max or both"));
        }
        Ok(Some(Bounds {
            min: bound("min"),
            max: bound("max"),
            report,
        }))
    }

    fn unmet(&self, count: &str) -> String {
        let mut terms = Vec::new();
        if let Some(min) = self.min {
            terms.push(format!("{count} < {min}"));
        }
        if let Some(max) = self.max {
            terms.push(format!("{count} > {max}"));
        }
        format!("({})", terms.join(" OR "))
    }
}

fn row_object(id: &str, status: &str, members: &[(&str, String)]) -> Result<String> {
    let mut sql = format!("pg_catalog.jsonb_build_object('effect', {}, 'status', {status}", text_literal(id)?);
    for (name, expression) in members {
        sql.push_str(&format!(", '{name}', {expression}"));
    }
    sql.push(')');
    Ok(sql)
}

struct Lowered {
    sql: String,
    slots: Vec<Value>,
}

fn lower_insert(
    program: &Program<'_>,
    effect: &Value,
    id: &str,
    at: &str,
) -> Result<(Lowered, String, String)> {
    let (table, relation) = program.table(&effect["record"], at)?;
    let rows = effect["rows"]
        .as_array()
        .filter(|rows| !rows.is_empty())
        .ok_or_else(|| format!("{at}/rows: an insert has rows"))?;
    let policy = effect
        .get("on_conflict")
        .and_then(Value::as_str)
        .unwrap_or("reject");
    if !matches!(policy, "reject" | "skip" | "update") {
        return refuse(format!("{at}/on_conflict: only reject, skip and update are lowered"));
    }
    let first = rows[0]
        .as_object()
        .ok_or_else(|| format!("{at}/rows/0: a row is an object"))?;
    let fields: Vec<&String> = first.keys().collect();
    let keys = key_columns(table, at)?;
    for key in &keys {
        if !first.contains_key(&key.logical) {
            return refuse(format!("{at}/rows/0: a row names every key field"));
        }
    }
    let columns = fields
        .iter()
        .map(|field| column(table, field, at))
        .collect::<Result<Vec<_>>>()?;
    let mut slots = Slots { list: Vec::new(), last: String::new() };
    let mut tuples = Vec::new();
    for (ordinal, row) in rows.iter().enumerate() {
        let members = row
            .as_object()
            .filter(|members| {
                members.len() == fields.len() && fields.iter().all(|field| members.contains_key(*field))
            })
            .ok_or_else(|| format!("{at}/rows/{ordinal}: every row names the same fields"))?;
        let mut values = vec![format!("{}::pg_catalog.int8", ordinal + 1)];
        let mut echoes = Vec::new();
        for (field, column) in fields.iter().zip(&columns) {
            values.push(slots.value(&members[*field], column, &format!("{at}/rows/{ordinal}/{field}"))?);
            if keys.iter().any(|key| key.logical == column.logical) {
                echoes.push(echo(&slots.last, &column.carrier));
            }
        }
        values.extend(echoes);
        tuples.push(format!("({})", values.join(", ")));
    }
    let names: Vec<String> = (0..fields.len()).map(|i| format!("\"f{i}\"")).collect();
    let echo_names: Vec<String> = columns
        .iter()
        .enumerate()
        .filter(|(_, column)| keys.iter().any(|key| key.logical == column.logical))
        .map(|(index, _)| format!("\"e{index}\""))
        .collect();
    let native: Vec<String> = columns
        .iter()
        .map(|column| quote(&column.native))
        .collect::<Result<_>>()?;
    let position = |key: &Column| -> usize {
        columns
            .iter()
            .position(|column| column.logical == key.logical)
            .expect("key fields were checked")
    };
    let key_names: Vec<String> = keys
        .iter()
        .map(|key| format!("\"f{}\"", position(key)))
        .collect();
    let key_native: Vec<String> = keys
        .iter()
        .map(|key| quote(&key.native))
        .collect::<Result<_>>()?;
    let matches = |other: &str| -> String {
        key_names
            .iter()
            .zip(&key_native)
            .map(|(name, native)| format!("t.{native} OPERATOR(pg_catalog.=) {other}.{name}"))
            .collect::<Vec<_>>()
            .join(" AND ")
    };
    let conflict = match policy {
        "reject" => String::new(),
        "skip" => format!(" ON CONFLICT ({}) DO NOTHING", key_native.join(", ")),
        _ => {
            let updates: Vec<String> = columns
                .iter()
                .filter(|column| !keys.iter().any(|key| key.logical == column.logical))
                .map(|column| {
                    let native = quote(&column.native)?;
                    Ok(format!("{native} = EXCLUDED.{native}"))
                })
                .collect::<Result<_>>()?;
            if updates.is_empty() {
                return refuse(format!("{at}/on_conflict: update needs a field beyond the key"));
            }
            format!(
                " ON CONFLICT ({}) DO UPDATE SET {}",
                key_native.join(", "),
                updates.join(", ")
            )
        }
    };
    let echoed: Vec<String> = keys
        .iter()
        .map(|key| format!("r.\"e{}\"", position_of(&columns, key)))
        .collect();
    let key_json = if keys.len() == 1 {
        echoed[0].clone()
    } else {
        let members: Vec<String> = keys
            .iter()
            .zip(&echoed)
            .map(|(key, echoed)| Ok(format!("{}, {echoed}", text_literal(&key.logical)?)))
            .collect::<Result<_>>()?;
        format!("pg_catalog.jsonb_build_object({})", members.join(", "))
    };
    let stored = format!(
        "EXISTS (SELECT 1 FROM {relation} AS t WHERE {})",
        matches("r")
    );
    let earlier = format!(
        "EXISTS (SELECT 1 FROM r AS p WHERE p.\"ord\" < r.\"ord\" AND {})",
        key_names
            .iter()
            .map(|name| format!("p.{name} OPERATOR(pg_catalog.=) r.{name}"))
            .collect::<Vec<_>>()
            .join(" AND ")
    );
    let status = match policy {
        "reject" => "'inserted'".to_owned(),
        "skip" => format!("CASE WHEN {stored} OR {earlier} THEN 'exists' ELSE 'inserted' END"),
        _ => format!("CASE WHEN {stored} THEN 'updated' ELSE 'inserted' END"),
    };
    let statuses = format!(
        "(SELECT pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object('key', {key_json}, 'status', {status}) ORDER BY r.\"ord\") FROM r)"
    );
    let sql = format!(
        "WITH r(\"ord\", {}, {}) AS (VALUES {}), ins AS (INSERT INTO {relation} AS t ({}) SELECT {} FROM r ORDER BY r.\"ord\"{conflict}) SELECT {} AS status_row",
        names.join(", "),
        echo_names.join(", "),
        tuples.join(", "),
        native.join(", "),
        names.iter().map(|name| format!("r.{name}")).collect::<Vec<_>>().join(", "),
        row_object(id, "'ok'", &[("statuses", statuses)])?
    );
    let constraint = program
        .request
        .primary_keys
        .get(&record_name(&effect["record"]))
        .cloned()
        .ok_or_else(|| format!("{at}/record: the request names no primary key constraint for this table"))?;
    let message = format!("A row with this key already exists in {}", record_name(&effect["record"]));
    Ok((
        Lowered {
            sql,
            slots: slots.list,
        },
        constraint,
        message,
    ))
}

fn position_of(columns: &[&Column], key: &Column) -> usize {
    columns
        .iter()
        .position(|column| column.logical == key.logical)
        .expect("key fields were checked")
}

fn record_name(record: &Value) -> String {
    match record {
        Value::String(name) => name.clone(),
        other => format!(
            "{}.{}",
            other["module"].as_str().unwrap_or_default(),
            other["element"].as_str().unwrap_or_default()
        ),
    }
}

fn lower_exact_write(
    program: &Program<'_>,
    effect: &Value,
    id: &str,
    at: &str,
) -> Result<Lowered> {
    let (table, relation) = program.table(&effect["record"], at)?;
    let mut slots = Slots { list: Vec::new(), last: String::new() };
    let bounds = Bounds::of(effect, at)?;
    if bounds.as_ref().is_some_and(|bounds| bounds.report) {
        return refuse(format!("{at}/expect: on_unmet report is lowered for assert only"));
    }
    let key = effect
        .get("key")
        .ok_or_else(|| format!("{at}: only exact-key set and delete are lowered"))?;
    let mut assignments = Vec::new();
    let write = if effect["kind"] == "set" {
        let values = effect
            .get("values")
            .and_then(Value::as_object)
            .filter(|values| !values.is_empty())
            .ok_or_else(|| format!("{at}/values: a set assigns fields"))?;
        if effect.get("override_merge").is_some() {
            return refuse(format!("{at}: override_merge belongs to merge rules, which are not lowered"));
        }
        let keys = key_columns(table, at)?;
        for (field, value) in values {
            let column = column(table, field, at)?;
            if keys.iter().any(|key| key.logical == column.logical) {
                return refuse(format!("{at}/values/{field}: a set does not assign a key field"));
            }
            assignments.push(format!(
                "{} = {}",
                quote(&column.native)?,
                slots.value(value, column, &format!("{at}/values/{field}"))?
            ));
        }
        true
    } else {
        false
    };
    let condition = exact_key(table, key, &mut slots, "t", at)?;
    let modify = if write {
        format!("UPDATE {relation} AS t SET {} WHERE {condition} RETURNING 1 AS one", assignments.join(", "))
    } else {
        format!("DELETE FROM {relation} AS t WHERE {condition} RETURNING 1 AS one")
    };
    let status = match &bounds {
        Some(bounds) => format!("CASE WHEN {} THEN 'expect_unmet' ELSE 'ok' END", bounds.unmet("c.n")),
        None => "'ok'".to_owned(),
    };
    let sql = format!(
        "WITH m AS ({modify}), c AS (SELECT pg_catalog.count(*)::pg_catalog.int8 AS n FROM m) SELECT {} AS status_row FROM c",
        row_object(id, &status, &[("changed", "c.n".to_owned())])?
    );
    Ok(Lowered {
        sql,
        slots: slots.list,
    })
}

fn lower_assert(program: &Program<'_>, effect: &Value, id: &str, at: &str) -> Result<Lowered> {
    let (table, relation) = program.table(&effect["record"], at)?;
    let mut slots = Slots { list: Vec::new(), last: String::new() };
    let bounds = Bounds::of(effect, at)?.ok_or_else(|| format!("{at}/expect: an assert has expect"))?;
    let (condition, limit) = match (effect.get("key"), effect.get("where")) {
        (Some(key), None) => (exact_key(table, key, &mut slots, "t", at)?, 1),
        (None, Some(node)) => {
            let limit = effect
                .get("limit")
                .and_then(Value::as_u64)
                .filter(|limit| (1..=1000).contains(limit))
                .ok_or_else(|| format!("{at}/limit: an assert with where has a limit from 1 to 1000"))?;
            (predicate(table, node, &mut slots, "t", &format!("{at}/where"))?, limit)
        }
        _ => return refuse(format!("{at}: an assert has a key or a where")),
    };
    let order: Vec<String> = key_columns(table, at)?
        .iter()
        .map(|key| Ok(format!("t.{}", quote(&key.native)?)))
        .collect::<Result<_>>()?;
    let unmet = bounds.unmet("c.n");
    let status = if bounds.report {
        format!("CASE WHEN c.n <> v.n THEN 'denied' WHEN c.n > {limit} THEN 'limit_exceeded' ELSE 'ok' END")
    } else {
        format!("CASE WHEN c.n <> v.n THEN 'denied' WHEN c.n > {limit} THEN 'limit_exceeded' WHEN {unmet} THEN 'expect_unmet' ELSE 'ok' END")
    };
    let sql = format!(
        "WITH m AS (SELECT 1 AS one FROM {relation} AS t WHERE {condition} ORDER BY {} LIMIT {} FOR UPDATE), c AS (SELECT pg_catalog.count(*)::pg_catalog.int8 AS n FROM m), v AS (SELECT pg_catalog.count(*)::pg_catalog.int8 AS n FROM (SELECT 1 FROM {relation} AS t WHERE {condition} ORDER BY {} LIMIT {}) AS s) SELECT pg_catalog.jsonb_strip_nulls({}) AS status_row FROM c, v",
        order.join(", "),
        limit + 1,
        order.join(", "),
        limit + 1,
        row_object(
            id,
            &status,
            &[
                ("matched", "c.n".to_owned()),
                ("met", format!("(NOT {unmet})")),
                ("sqlstate", "CASE WHEN c.n <> v.n THEN '42501' END".to_owned())
            ]
        )?
    );
    Ok(Lowered {
        sql,
        slots: slots.list,
    })
}

fn compile(raw: &str) -> Result<Value> {
    let request: Request = serde_json::from_value(
        weft_core::json::checked_json(raw).map_err(|_| "the request is not admitted JSON".to_owned())?,
    )
    .map_err(|error| format!("the request does not match the profile: {error}"))?;
    if request.version != VERSION || request.target != "postgresql18" {
        return refuse("the request version or target is outside the profile");
    }
    let action = request.action.clone();
    let effects = action
        .get("effects")
        .and_then(Value::as_array)
        .filter(|effects| !effects.is_empty())
        .ok_or_else(|| "/action/effects: the admitted action has effects".to_owned())?;
    let program = Program { request: &request };
    let mut statements = Vec::new();
    let mut refusals = Map::new();
    for (index, effect) in effects.iter().enumerate() {
        let at = format!("/action/effects/{index}");
        let id = effect
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{at}/id: an effect has an id"))?;
        let kind = effect.get("kind").and_then(Value::as_str).unwrap_or_default();
        let lowered = match kind {
            "insert" => {
                let (lowered, constraint, message) = lower_insert(&program, effect, id, &at)?;
                refusals.insert(constraint, json!({"code": "key_conflict", "message": message}));
                lowered
            }
            "set" | "delete" => lower_exact_write(&program, effect, id, &at)?,
            "assert" => lower_assert(&program, effect, id, &at)?,
            _ => return refuse(format!("{at}/kind: this effect kind is not lowered")),
        };
        statements.push(json!({
            "effect": id,
            "index": index,
            "kind": kind,
            "sql": lowered.sql,
            "parameters": lowered.slots,
        }));
    }
    Ok(json!({
        "version": VERSION,
        "status": "compiled",
        "target": "postgresql18",
        "action": action.get("id"),
        "statements": statements,
        "refusals": refusals,
    }))
}

pub fn compile_json(request: &str) -> String {
    match compile(request) {
        Ok(program) => program.to_string(),
        Err(message) => json!({
            "version": VERSION,
            "status": "blocked",
            "diagnostics": [{"code": "tx2-program-refused", "message": message}],
        })
        .to_string(),
    }
}
