// SPDX-License-Identifier: MIT OR Apache-2.0
//! One-round copy-store operations and the graph changes stream (CONTRACT-020 §14).

use super::native::payload_json;
use super::program::{
    self, native_error_with_message, obligation, refusal, Cx, Entry, Flow, Spec, Stop,
};
use super::statement::{Args, Cast};
use super::values::{admit_cell, parse_decimal};
use crate::truss_host::{seal_program, verify_digest};
use serde::Deserialize;
use serde_json::{json, value::RawValue, Map, Value};

pub const CHANGES: &str = "graph.changes";
pub const RESET: &str = "graph.reset_positions";
const SCHEMA: &str = "truss-graph-stream/0.1";
const MAX_CELL: usize = 2 << 20;
const MAX_STATE: usize = 16 << 10;
const MAX_ROW_INPUT: usize = 8 << 20;

pub const CHANGES_SPEC: Spec = Spec {
    operation: CHANGES,
    max_rounds: 1,
    max_request_bytes: 1 << 20,
    normalize: normalize_changes,
    plan: plan_changes,
};

pub const RESET_SPEC: Spec = Spec {
    operation: RESET,
    max_rounds: 1,
    max_request_bytes: 1 << 20,
    normalize: normalize_reset,
    plan: plan_reset,
};

fn normalize_changes(input: &Map<String, Value>) -> Result<Value, Value> {
    match input.get("after").filter(|_| input.len() == 1) {
        Some(Value::String(after)) if after.len() > 1024 || after.contains('\0') => Err(
            changes_refusal("start_over", json!({"detail": "malformed"})),
        ),
        Some(after) if after.is_null() || after.is_string() => Ok(json!({"after": after})),
        _ => Err(program::refused_envelope(
            "invalid_request",
            "Input requires release and after (text or null)",
        )),
    }
}

fn normalize_reset(input: &Map<String, Value>) -> Result<Value, Value> {
    if !input.is_empty() {
        return Err(program::refused_envelope(
            "invalid_request",
            "Input requires only release",
        ));
    }
    Ok(json!({}))
}

fn changes_refusal(code: &str, detail: Value) -> Value {
    json!({"outcome": "refused", "code": code, "detail": detail})
}

fn refusal_row(row: &Map<String, Value>) -> Option<Value> {
    if row.get("outcome")?.as_str()? != "refused" {
        return None;
    }
    match row.get("reason")?.as_str()? {
        code @ ("authorization_denied" | "not_ready") if row.len() == 2 => {
            Some(changes_refusal(code, json!({})))
        }
        "start_over" if row.len() == 3 => {
            let detail = row.get("detail")?.as_str()?;
            matches!(detail, "malformed" | "epoch" | "future")
                .then(|| changes_refusal("start_over", json!({"detail": detail})))
        }
        _ => None,
    }
}

pub(super) fn native(sqlstate: &str, message: &str) -> Stop {
    match sqlstate {
        "P1403" => refusal("authorization_denied", None, sqlstate),
        "55P03" => refusal("busy", None, sqlstate),
        _ => native_error_with_message(sqlstate, message),
    }
}

fn plan_changes(cx: &mut Cx<'_>) -> Flow<Value> {
    let entry = cx.effect("changes", || {
        let mut args = Args::new();
        match cx.input["after"].as_str() {
            Some(after) => args.text(after),
            None => args.null("text"),
        };
        args.text(&cx.release.id).text(&cx.release.sha256);
        args.ordered_rows("person_graph_changes")
    })?;
    match entry {
        Entry::Native(state) => Err(native(&state, "Truss graph changes failed")),
        Entry::Cell(_) => Err(obligation("Graph changes requires a stream result")),
    }
}

fn plan_reset(cx: &mut Cx<'_>) -> Flow<Value> {
    let entry = cx.effect("reset", || {
        let mut args = Args::new();
        args.text(&cx.release.id).text(&cx.release.sha256);
        args.call("person_graph_reset_positions", Cast::Base64)
    })?;
    match entry {
        Entry::Native(state) => Err(native(&state, "Truss graph reset failed")),
        Entry::Cell(Some(cell))
            if payload_json(&cell, 1 << 20).ok() == Some(json!({"outcome": "reset"})) =>
        {
            Ok(json!({"kind": "reset"}))
        }
        Entry::Cell(_) => Err(obligation("Invalid graph reset response")),
    }
}

pub(super) fn has_members(object: &Map<String, Value>, names: &[&str]) -> bool {
    object.len() == names.len() && names.iter().all(|name| object.contains_key(*name))
}

pub(super) fn type_and_key(item: &Map<String, Value>) -> bool {
    item.get("type")
        .and_then(Value::as_array)
        .is_some_and(|types| types.len() == 3 && types.iter().all(Value::is_string))
        && item
            .get("key")
            .and_then(Value::as_array)
            .is_some_and(|key| key.iter().all(admit_cell))
}

pub(super) fn endpoint(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.len() == 2 && type_and_key(object))
}

pub(super) fn copy_item(value: &Value, full: bool) -> bool {
    let Some(outer) = value.as_object().filter(|object| object.len() == 1) else {
        return false;
    };
    let (kind, value) = outer.iter().next().expect("one member");
    let Some(item) = value.as_object().filter(|object| type_and_key(object)) else {
        return false;
    };
    match kind.as_str() {
        "deletedNode" | "deletedLink" => return !full && item.len() == 2,
        "node" if has_members(item, &["type", "key", "values", "version"]) => {}
        "link"
            if has_members(
                item,
                &["type", "key", "values", "version", "source", "target"],
            ) && endpoint(&item["source"])
                && endpoint(&item["target"]) => {}
        _ => return false,
    }
    item["values"]
        .as_object()
        .is_some_and(|values| values.values().all(admit_cell))
        && count(&item["version"]).is_some_and(|version| version > 0)
}

fn count(value: &Value) -> Option<u128> {
    parse_decimal(value.as_str()?)
}

struct Stream {
    parts: u128,
    items: u128,
    end: Value,
}

impl Stream {
    fn open(state: &Value, program_digest: &Value) -> Option<Self> {
        if state.to_string().len() > MAX_STATE {
            return None;
        }
        if state.is_null() {
            return Some(Self {
                parts: 0,
                items: 0,
                end: Value::Null,
            });
        }
        let object = state.as_object()?;
        if !has_members(
            object,
            &["schema", "program", "parts", "items", "end", "digest"],
        ) || object["schema"] != SCHEMA
            || &object["program"] != program_digest
            || !verify_digest(object)
        {
            return None;
        }
        let parts = count(&object["parts"])?;
        let items = count(&object["items"])?;
        let end = &object["end"];
        if items < parts
            || (parts == 0 && items != 0)
            || !(end.is_null()
                || end.as_str().is_some_and(valid_position)
                || (parts == 0 && end.as_object().and_then(refusal_row).is_some()))
        {
            return None;
        }
        Some(Self {
            parts,
            items,
            end: end.clone(),
        })
    }

    fn seal(self, program_digest: &Value) -> Value {
        let parts = self.parts.to_string();
        let items = self.items.to_string();
        seal_program(Map::from_iter([
            ("schema".into(), json!(SCHEMA)),
            ("program".into(), program_digest.clone()),
            ("parts".into(), json!(parts)),
            ("items".into(), json!(items)),
            ("end".into(), self.end),
        ]))
    }

    fn row(&mut self, row: &Map<String, Value>, full: bool) -> Option<Value> {
        if !self.end.is_null() {
            return None;
        }
        if has_members(row, &["part", "items"]) {
            let part = count(&row["part"])?;
            let items = row["items"].as_array()?;
            if part != self.parts.checked_add(1)?
                || items.is_empty()
                || !items.iter().all(|item| copy_item(item, full))
            {
                return None;
            }
            self.parts = part;
            self.items = self.items.checked_add(items.len() as u128)?;
            return Some(row["items"].clone());
        }
        if has_members(row, &["position", "parts", "items"])
            && row["position"].as_str().is_some_and(valid_position)
            && count(&row["parts"]) == Some(self.parts)
            && count(&row["items"]) == Some(self.items)
        {
            self.end = row["position"].clone();
        } else if self.parts == 0 && refusal_row(row).is_some() {
            self.end = Value::Object(row.clone());
        } else {
            return None;
        }
        Some(json!([]))
    }
}

fn valid_position(text: &str) -> bool {
    (1..=1024).contains(&text.len())
}

fn stream_error(message: &str) -> Value {
    program::outcome_error("execution_obligation", message)
}

pub(crate) fn finish_changes(program: &Value, state: &Value) -> Value {
    let Some(stream) = Stream::open(state, &program["digest"]) else {
        return stream_error("Invalid graph changes stream state");
    };
    match stream.end {
        Value::String(position) => json!({
            "outcome": "ok",
            "value": {"kind": "changes", "position": position,
                      "parts": stream.parts.to_string(), "items": stream.items.to_string()}
        }),
        Value::Object(row) => refusal_row(&row).expect("checked stream refusal"),
        _ => stream_error("Answer ended before its last row"),
    }
}

pub fn check_changes_row_json(program: &str, state: &str, row: &str) -> String {
    // Include the enclosing object's keys in the same bound as call_json.
    if [program, state, row]
        .iter()
        .any(|text| text.len() > MAX_ROW_INPUT)
        || program.len() + state.len() + row.len() + r#"{"program":,"state":,"row":}"#.len()
            > MAX_ROW_INPUT
        || state.len() > MAX_STATE
    {
        return stream_error("Graph changes row input exceeds the byte bound").to_string();
    }
    let parse = |text: &str, limit| weft_core::json::checked_json_bounded(text, limit, 128, limit);
    let (Ok(program), Ok(state), Ok(row)) = (
        parse(program, MAX_ROW_INPUT),
        parse(state, MAX_STATE),
        parse(row, MAX_ROW_INPUT),
    ) else {
        return stream_error("Bounded JSON row input required").to_string();
    };
    check_row(&program, &state, &row).to_string()
}

pub(crate) fn call_row_json(input: &str) -> String {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct RowInput<'a> {
        #[serde(borrow)]
        program: &'a RawValue,
        #[serde(borrow)]
        state: &'a RawValue,
        #[serde(borrow)]
        row: &'a RawValue,
    }
    if input.len() <= MAX_ROW_INPUT {
        if let Ok(input) = serde_json::from_str::<RowInput<'_>>(input) {
            return check_changes_row_json(input.program.get(), input.state.get(), input.row.get());
        }
    }
    stream_error("Bounded JSON row input required").to_string()
}

fn check_row(program: &Value, state: &Value, row: &Value) -> Value {
    if let Err(outcome) = program::verify_program(&CHANGES_SPEC, program) {
        return outcome;
    }
    let Some(mut stream) = Stream::open(state, &program["digest"]) else {
        return stream_error("Invalid graph changes stream state");
    };
    let Some([cell]) = row.as_array().map(Vec::as_slice) else {
        return stream_error("Exactly one cell required");
    };
    let Some(cell) = cell.as_str() else {
        return stream_error("Graph changes requires a text cell");
    };
    let Ok(value) = weft_core::json::checked_json_bounded(cell, MAX_CELL, 128, MAX_CELL) else {
        return stream_error("Invalid graph changes row");
    };
    let full = program["state"]["input"]["after"].is_null();
    let Some(items) = value.as_object().and_then(|row| stream.row(row, full)) else {
        return stream_error("Invalid graph changes row");
    };
    json!({"state": stream.seal(&program["digest"]), "items": items})
}

pub fn compile_changes_json(request: &str) -> String {
    program::compile(&CHANGES_SPEC, request)
}

pub fn check_changes_json(program: &str, results: &str) -> String {
    program::check(&CHANGES_SPEC, program, results)
}

pub fn compile_reset_json(request: &str) -> String {
    program::compile(&RESET_SPEC, request)
}

pub fn check_reset_json(program: &str, results: &str) -> String {
    program::check(&RESET_SPEC, program, results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::release::test_release_input;

    fn program(after: Value) -> Value {
        let request = json!({
            "protocol": "truss-host/0.3", "operation": CHANGES,
            "input": {"release": test_release_input(), "after": after}
        });
        let output: Value =
            serde_json::from_str(&compile_changes_json(&request.to_string())).unwrap();
        output["program"].clone()
    }

    fn row(program: &Value, state: &Value, cell: Value) -> Value {
        check_row(program, state, &json!([cell.to_string()]))
    }

    #[test]
    fn stream_requires_ordered_parts_with_closed_items_and_exact_totals() {
        let full = program(Value::Null);
        let incremental = program(json!("old"));
        let key = json!({"type": ["d", "m", "n"], "key": [{"kind": "string", "text": "k"}]});
        let deleted = json!({"part": "1", "items": [{"deletedNode": key}, {"deletedLink": key}]});
        assert_eq!(
            row(&full, &Value::Null, deleted.clone())["class"],
            "execution_obligation"
        );
        let accepted = row(&incremental, &Value::Null, deleted.clone());
        assert_eq!(accepted["items"], deleted["items"]);

        let item = json!({"link": {"type": ["d", "m", "r"], "key": key["key"],
            "source": key, "target": key, "values": {"title": {"kind":"null"}}, "version": "1"}});
        let part = json!({"part": "1", "items": [item]});
        let mut bad_cell = part.clone();
        bad_cell["items"][0]["link"]["values"]["title"]["extra"] = json!(true);
        let mut bad_endpoint = part.clone();
        bad_endpoint["items"][0]["link"]["target"]["key"] = json!(["not a cell"]);
        for bad in [
            bad_cell,
            bad_endpoint,
            json!({"part": "1", "items": []}),
            json!({"part": "01", "items": [item]}),
            json!({"part": "2", "items": [item]}),
            json!({"outcome":"refused","reason":"start_over","detail":"unknown"}),
            json!({"outcome":"refused","reason":"not_ready","extra":true}),
        ] {
            assert_eq!(
                row(&full, &Value::Null, bad)["class"],
                "execution_obligation"
            );
        }
        let first = row(&full, &Value::Null, part)["state"].clone();
        let final_row = json!({"position": "P", "parts": "1", "items": "1"});
        let mut wrong_total = final_row.clone();
        wrong_total["items"] = json!("2");
        assert_eq!(
            row(&full, &first, wrong_total)["class"],
            "execution_obligation"
        );
        let refused = json!({"outcome":"refused","reason":"not_ready"});
        assert_eq!(row(&full, &first, refused)["class"], "execution_obligation");
        let ended = row(&full, &first, final_row.clone())["state"].clone();
        assert_eq!(
            row(&full, &ended, final_row)["class"],
            "execution_obligation"
        );
        assert_eq!(finish_changes(&full, &ended)["value"]["position"], "P");

        let mut tampered = ended.clone();
        tampered["end"] = json!("other position");
        for bad in [&tampered, &json!("x".repeat(MAX_STATE))] {
            assert_eq!(finish_changes(&full, bad)["class"], "execution_obligation");
        }
        assert_eq!(
            finish_changes(&incremental, &ended)["class"],
            "execution_obligation"
        );
        assert_eq!(
            finish_changes(&full, &Value::Null)["message"],
            "Answer ended before its last row"
        );
    }

    #[test]
    fn stream_uses_copy_store_error_rules_and_preserves_admitted_positions() {
        let full = program(Value::Null);
        let check = |entry: Value| -> Value {
            serde_json::from_str(&check_changes_json(
                &full.to_string(),
                &json!({"statements": [entry]}).to_string(),
            ))
            .unwrap()
        };
        for (sqlstate, code) in [("P1403", "authorization_denied"), ("55P03", "busy")] {
            assert_eq!(
                check(json!({"error":{"class":"native","sqlstate":sqlstate}})),
                json!({"outcome":"refused","code":code,"detail":{"message":sqlstate}})
            );
        }
        assert_eq!(
            check(json!({"error":{"class":"native","sqlstate":"0A000"}}))["message"],
            "Truss graph changes failed"
        );
        assert_eq!(
            check(json!({"error":{"class":"cancelled"}}))["class"],
            "cancelled"
        );
        assert_eq!(
            check(json!({"rows":[["{}"]]}))["class"],
            "execution_obligation"
        );
        assert_eq!(
            check(json!({"rows":[],"stream":null}))["class"],
            "execution_obligation"
        );
        let request = |after| -> Value {
            serde_json::from_str(&compile_changes_json(
                &json!({
                    "protocol":"truss-host/0.3", "operation":CHANGES,
                    "input":{"release":test_release_input(),"after":after}
                })
                .to_string(),
            ))
            .unwrap()
        };
        for invalid in [json!("a\0b"), json!("é".repeat(513))] {
            assert_eq!(
                request(invalid),
                json!({"outcome":"refused","code":"start_over","detail":{"detail":"malformed"}})
            );
        }
        let empty = &request(json!(""))["program"]["statements"][0];
        assert_eq!(empty["params"][0]["value"], "");
        assert!(!empty["sql"].as_str().unwrap().contains("NULL"));
    }

    #[test]
    fn row_check_admits_only_one_bounded_json_text_cell() {
        let full = program(Value::Null);
        for row in [
            json!([null]),
            json!(["{}", "{}"]),
            json!(["a".repeat(MAX_CELL + 1)]),
            json!(["{\"position\":\"P\",\"position\":\"Q\",\"parts\":\"0\",\"items\":\"0\"}"]),
        ] {
            assert_eq!(
                check_row(&full, &Value::Null, &row)["class"],
                "execution_obligation"
            );
        }
    }
}
