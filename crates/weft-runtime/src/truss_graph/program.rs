// SPDX-License-Identifier: MIT OR Apache-2.0
//! Protocol driver for multi-round graph operations (CONTRACT-020 section 2).
//!
//! An operation is a pure *planner* over a read cache. `compile` runs the
//! planner with an empty cache; `check` records the round's results into the
//! cache and runs the planner again from the start. A planner either finishes
//! (`Ok(value)`, or an early `Err(Stop::Done(outcome))` for a refusal or an
//! error) or demands a read (`Err(Stop::Demand(read))`), which the driver turns
//! into the next program. The cache and the normalized input travel in the
//! program's `state` member, which the program digest covers.

use super::admin;
use super::statement::Statement;
use super::{apply_batch, closure, copy, record_read, release::Release, replace};
pub use crate::truss_host::PROTOCOL;
use crate::truss_host::{verify_digest, PROTOCOL_V2};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const STATE_SCHEMA: &str = "truss-graph-state/0.1";

const MAX_PROGRAM_BYTES: usize = 64 << 20;
const MAX_RESULTS_BYTES: usize = 48 << 20;
const MAX_STATEMENTS: usize = 256;
/// A request nests `input` one level under the root; a program nests it under
/// `state`, so programs are parsed with room for that extra level.
const REQUEST_DEPTH: usize = 128;
const PROGRAM_DEPTH: usize = 130;

/// How the driver may schedule a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadKind {
    /// Only ever the first statement of a round.
    Demanded,
    /// May ride along behind the demanded statement (assumption A-2: no lasting effect).
    Prefetchable,
    /// Always the only statement of its round; never issued twice.
    Effect,
}

/// One statement a planner needs, identified by its read key.
#[derive(Debug, Clone)]
pub struct Read {
    pub key: String,
    pub kind: ReadKind,
    pub statement: Statement,
}

/// A recorded result: the single text cell, or the SQLSTATE of a native error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Cell(Option<String>),
    Native(String),
}

impl Entry {
    fn to_json(&self) -> Value {
        match self {
            Entry::Cell(cell) => json!({"cell": cell}),
            Entry::Native(sqlstate) => json!({"native": sqlstate}),
        }
    }

    fn from_json(value: &Value) -> Option<Entry> {
        let object = value.as_object().filter(|o| o.len() == 1)?;
        match (object.get("cell"), object.get("native")) {
            (Some(Value::Null), None) => Some(Entry::Cell(None)),
            (Some(Value::String(cell)), None) => Some(Entry::Cell(Some(cell.clone()))),
            (None, Some(Value::String(state))) => Some(Entry::Native(state.clone())),
            _ => None,
        }
    }
}

/// Why a planner stopped.
#[derive(Debug)]
pub enum Stop {
    /// The next program must start with this read.
    Demand(Read),
    /// A terminal outcome other than success.
    Done(Value),
}

pub type Flow<T> = Result<T, Stop>;

pub fn obligation(message: &str) -> Stop {
    Stop::Done(json!({"outcome": "error", "class": "execution_obligation", "message": message}))
}

/// A graph refusal: `detail.index` only when there is one, `detail.message`
/// always (Python's `GraphRefused.detail`, often empty).
pub fn refusal(code: &str, index: Option<usize>, message: &str) -> Stop {
    let mut detail = Map::new();
    if let Some(index) = index {
        detail.insert("index".into(), json!(index.to_string()));
    }
    detail.insert("message".into(), json!(message));
    Stop::Done(json!({"outcome": "refused", "code": code, "detail": detail}))
}

pub fn native_error(sqlstate: &str) -> Stop {
    native_error_with_message(sqlstate, "Native database error")
}

pub fn native_error_with_message(sqlstate: &str, message: &str) -> Stop {
    Stop::Done(
        json!({"outcome": "error", "class": "native", "sqlstate": sqlstate, "message": message}),
    )
}

/// Re-issue a graph refusal with an operation index (`node_state` and friends);
/// every other outcome passes through.
pub fn with_index(stop: Stop, index: usize) -> Stop {
    match stop {
        Stop::Done(mut outcome)
            if outcome["outcome"] == "refused" && outcome["detail"].get("index").is_none() =>
        {
            outcome["detail"]["index"] = json!(index.to_string());
            Stop::Done(outcome)
        }
        other => other,
    }
}

/// The planning context of one run of a planner.
pub struct Cx<'a> {
    /// The normalized input (everything in the request's `input` except `release`).
    pub input: &'a Value,
    pub release: &'a Release,
    /// The round of the program this run would produce if it demands a read.
    pub round: u32,
    pub max_rounds: u32,
    cache: &'a BTreeMap<String, Entry>,
    prefetch: Vec<Read>,
}

impl Cx<'_> {
    /// Consult a read: its recorded result, or a demand for it.
    pub fn read(&mut self, read: Read) -> Flow<Entry> {
        match self.cache.get(&read.key) {
            Some(entry) => Ok(entry.clone()),
            None => Err(Stop::Demand(read)),
        }
    }

    /// Offer a read the faithful sequence may consult later. Ignored unless it
    /// is prefetchable and not yet recorded.
    pub fn prefetch(&mut self, read: Read) {
        if read.kind == ReadKind::Prefetchable
            && !self.cache.contains_key(&read.key)
            && !self.prefetch.iter().any(|queued| queued.key == read.key)
        {
            self.prefetch.push(read);
        }
    }

    /// The round an effect named `name` was issued in, once it has been.
    pub fn effect_round(&self, name: &str) -> Option<u32> {
        let prefix = format!("[{},", Value::String(name.to_string()));
        self.cache
            .keys()
            .find_map(|key| key.strip_prefix(&prefix)?.strip_suffix(']')?.parse().ok())
    }

    /// Consult or issue an effect. The key is `[name, round]`; once any entry
    /// with that name exists it is returned and the effect is never issued again.
    pub fn effect(&mut self, name: &str, build: impl FnOnce() -> Statement) -> Flow<Entry> {
        let prefix = format!("[{},", Value::String(name.to_string()));
        if let Some((_, entry)) = self.cache.iter().find(|(key, _)| key.starts_with(&prefix)) {
            return Ok(entry.clone());
        }
        let key = weft_core::mutation::canonical(&json!([name, self.round]));
        Err(Stop::Demand(Read {
            key,
            kind: ReadKind::Effect,
            statement: build(),
        }))
    }
}

/// A planner's result: `Ok(value)` is the success value of the outcome.
pub type Planner = fn(&mut Cx<'_>) -> Flow<Value>;

/// Normalize the request's `input` (with `release` already removed) into the
/// value the planner and the program state carry, or return the terminal
/// outcome that refuses it.
pub type Normalizer = fn(&Map<String, Value>) -> Result<Value, Value>;

/// One graph operation.
pub struct Spec {
    /// The wire `operation` name, for example `object.read_by_key`.
    pub operation: &'static str,
    pub max_rounds: u32,
    pub max_request_bytes: usize,
    pub normalize: Normalizer,
    pub plan: Planner,
}

pub(crate) fn outcome_error(class: &str, message: &str) -> Value {
    json!({"outcome": "error", "class": class, "message": message})
}

pub(crate) fn refused_envelope(code: &str, message: &str) -> Value {
    json!({"outcome": "refused", "code": code, "detail": {"message": message}})
}

pub(crate) struct State {
    input: Value,
    release: Release,
    reads: BTreeMap<String, Entry>,
    pending: Vec<String>,
}

impl State {
    fn to_json(&self) -> Value {
        json!({
            "schema": STATE_SCHEMA,
            "input": self.input,
            "release": {"id": self.release.id, "sha256": self.release.sha256},
            "reads": self.reads.iter().map(|(k, e)| (k.clone(), e.to_json())).collect::<Map<_, _>>(),
            "pending": self.pending,
        })
    }

    fn from_json(value: &Value) -> Option<State> {
        let object = value.as_object().filter(|o| o.len() == 5)?;
        if object.get("schema")?.as_str()? != STATE_SCHEMA {
            return None;
        }
        let release = object
            .get("release")?
            .as_object()
            .filter(|o| o.len() == 2)?;
        let reads = object
            .get("reads")?
            .as_object()?
            .iter()
            .map(|(key, entry)| Entry::from_json(entry).map(|e| (key.clone(), e)))
            .collect::<Option<BTreeMap<_, _>>>()?;
        let pending = object
            .get("pending")?
            .as_array()?
            .iter()
            .map(|key| key.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()?;
        Some(State {
            input: object.get("input")?.clone(),
            release: Release {
                id: release.get("id")?.as_str()?.to_string(),
                sha256: release.get("sha256")?.as_str()?.to_string(),
            },
            reads,
            pending,
        })
    }
}

/// What one planner run produced.
enum Advance {
    Outcome(Value),
    Program(String),
}

fn accepts_protocol(operation: &str, protocol: Option<&str>) -> bool {
    protocol == Some(PROTOCOL)
        || (protocol == Some(PROTOCOL_V2)
            && !admin::operation(operation)
            && !copy_operation(operation)
            && operation != record_read::OPERATION)
}

fn copy_operation(operation: &str) -> bool {
    matches!(
        operation,
        copy::CHANGES | copy::RESET | replace::OPERATION | apply_batch::OPERATION
    )
}

fn advance(spec: &Spec, protocol: &str, state: &mut State, next_round: u32) -> Advance {
    let mut cx = Cx {
        input: &state.input,
        release: &state.release,
        round: next_round,
        max_rounds: spec.max_rounds,
        cache: &state.reads,
        prefetch: Vec::new(),
    };
    let stop = match (spec.plan)(&mut cx) {
        Ok(value) => return Advance::Outcome(json!({"outcome": "ok", "value": value})),
        Err(stop) => stop,
    };
    let first = match stop {
        Stop::Done(outcome) => return Advance::Outcome(outcome),
        Stop::Demand(first) => first,
    };
    if next_round > spec.max_rounds {
        return Advance::Outcome(outcome_error(
            "execution_obligation",
            "Round budget exceeded",
        ));
    }
    let mut reads = vec![first];
    if reads[0].kind != ReadKind::Effect {
        for extra in std::mem::take(&mut cx.prefetch) {
            if reads.len() >= MAX_STATEMENTS {
                break;
            }
            if extra.kind == ReadKind::Prefetchable
                && !state.reads.contains_key(&extra.key)
                && !reads.iter().any(|read| read.key == extra.key)
            {
                reads.push(extra);
            }
        }
    }
    if matches!(spec.operation, replace::OPERATION | apply_batch::OPERATION) {
        state.input = json!({});
    }
    state.pending = reads.iter().map(|read| read.key.clone()).collect();
    let mut program = Map::new();
    program.insert("protocol".into(), json!(protocol));
    program.insert("operation".into(), json!(spec.operation));
    program.insert("round".into(), json!(next_round));
    program.insert("max_rounds".into(), json!(spec.max_rounds));
    let mut statements: Vec<_> = reads.into_iter().map(|read| read.statement.into_json()).collect();
    if admin::operation(spec.operation) {
        // The command and its readback share the checked savepoint. Retain
        // only what is needed to verify the result, never another DDL copy.
        if let Some(sql) = state.input.get_mut("commands")
            .and_then(|v| v.get_mut(next_round as usize - 1))
        {
            statements.insert(0, json!({"sql":sql.take(), "params":[], "columns":0}));
            state.pending.insert(0, admin::COMMAND.into());
        }
        if next_round == spec.max_rounds { state.input = Value::Null; }
    }
    program.insert("statements".into(), Value::Array(statements));
    let mut obligations = vec!["text_results"];
    if protocol == PROTOCOL && next_round == 1 && spec.operation != closure::OPERATION {
        program.insert(
            "setup".into(),
            Statement {
                sql:
                    "SELECT pg_catalog.set_config('truss.runtime_digest',$1::pg_catalog.text,true)"
                        .into(),
                params: vec![state.release.sha256.clone()],
            }
            .to_json(),
        );
        obligations.push("transaction_setup");
    }
    if admin::operation(spec.operation) || copy_operation(spec.operation) {
        obligations.push("checked_savepoint");
    } else {
        obligations.push("operation_savepoint");
    }
    if spec.operation == copy::CHANGES {
        obligations.push("stream_rows");
    }
    program.insert("obligations".into(), json!(obligations));
    program.insert("state".into(), state.to_json());
    let sealed = crate::truss_host::seal_program(program);
    let response = serde_json::to_string(&Map::from_iter([("program".into(), sealed)]))
        .expect("serialize program");
    if response.len() - r#"{"program":}"#.len() > MAX_PROGRAM_BYTES {
        return Advance::Outcome(refused_envelope("invalid", "resource"));
    }
    Advance::Program(response)
}

/// Compile a request: validate the envelope and input, run the planner with an
/// empty cache, and return the first program or a terminal outcome.
pub fn compile(spec: &Spec, request: &str) -> String {
    match compile_value(spec, request) {
        Advance::Outcome(outcome) => outcome.to_string(),
        Advance::Program(response) => response,
    }
}

fn compile_value(spec: &Spec, request: &str) -> Advance {
    let refuse = |code: &str, message: &str| Advance::Outcome(refused_envelope(code, message));
    if request.len() > spec.max_request_bytes {
        match spec.operation {
            replace::OPERATION => return Advance::Outcome(replace::too_large()),
            apply_batch::OPERATION => return Advance::Outcome(apply_batch::too_large()),
            _ => {}
        }
    }
    let Ok(parsed) = weft_core::json::checked_json_bounded(
        request,
        spec.max_request_bytes,
        REQUEST_DEPTH,
        spec.max_request_bytes,
    ) else {
        return refuse("invalid_request", "Bounded JSON request required");
    };
    let Value::Object(mut object) = parsed else {
        return refuse("invalid_request", "Request object required");
    };
    if object.len() != 3
        || !["protocol", "operation", "input"]
            .iter()
            .all(|k| object.contains_key(*k))
    {
        return refuse(
            "invalid_request",
            "Request requires exactly protocol, operation and input",
        );
    }
    let protocol_value = object.remove("protocol").expect("envelope");
    let protocol = protocol_value.as_str();
    if !accepts_protocol(spec.operation, protocol) {
        return refuse("unsupported_protocol", "Unsupported truss-host protocol");
    }
    if object["operation"].as_str() != Some(spec.operation) {
        let code = if admin::operation(spec.operation) { "unknown_operation" } else { "invalid_request" };
        return refuse(code, "Operation mismatch");
    }
    let Some(Value::Object(mut input)) = object.remove("input") else {
        return refuse("invalid_request", "Operation input must be an object");
    };
    if protocol == Some(PROTOCOL_V2)
        && spec.operation == closure::OPERATION
        && input.contains_key("fixed_body")
    {
        return refuse("invalid_request", "fixed_body requires truss-host/0.3");
    }
    let Some(release_input) = input.remove("release") else {
        return refuse("invalid_request", "Release required");
    };
    let release = match Release::from_input(&release_input) {
        Ok(release) => release,
        Err(message) => return refuse("invalid_request", message),
    };
    if admin::operation(spec.operation) {
        input.insert("release".into(), release_input);
    }
    let normalized = match (spec.normalize)(&input) {
        Ok(normalized) => normalized,
        Err(outcome) => return Advance::Outcome(outcome),
    };
    drop(input);
    let mut state = State {
        input: normalized,
        release,
        reads: BTreeMap::new(),
        pending: Vec::new(),
    };
    advance(spec, protocol.expect("accepted protocol"), &mut state, 1)
}

/// Check a round: verify the program, record the results, and return the next
/// program or the terminal outcome.
pub fn check(spec: &Spec, program: &str, results: &str) -> String {
    match check_value(spec, program, results) {
        Advance::Outcome(outcome) => outcome.to_string(),
        Advance::Program(response) => response,
    }
}

fn check_value(spec: &Spec, program: &str, results: &str) -> Advance {
    let obligation =
        |message: &str| Advance::Outcome(outcome_error("execution_obligation", message));
    if spec.operation == replace::OPERATION && results.len() > MAX_RESULTS_BYTES {
        return obligation("Result too large");
    }
    if program.len() > MAX_PROGRAM_BYTES || results.len() > MAX_RESULTS_BYTES {
        return obligation("Program or results exceed the byte bound");
    }
    let (Ok(program), Ok(results)) = (
        weft_core::json::checked_json_bounded(
            program,
            MAX_PROGRAM_BYTES,
            PROGRAM_DEPTH,
            MAX_PROGRAM_BYTES,
        ),
        weft_core::json::checked_json_bounded(
            results,
            MAX_RESULTS_BYTES,
            REQUEST_DEPTH,
            MAX_RESULTS_BYTES,
        ),
    ) else {
        return obligation("Bounded JSON program and results required");
    };
    let (round, mut state) = match verify_program(spec, &program) {
        Ok(verified) => verified,
        Err(outcome) => return Advance::Outcome(outcome),
    };
    if spec.operation == copy::CHANGES {
        if let Some(stream) = results
            .as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.get("statements"))
            .and_then(Value::as_array)
            .filter(|entries| entries.len() == 1)
            .and_then(|entries| entries[0].as_object())
            .filter(|entry| entry.len() == 1)
            .and_then(|entry| entry.get("stream"))
        {
            return Advance::Outcome(copy::finish_changes(&program, stream));
        }
    }
    match record_results(&results, &mut state) {
        Ok(()) => {}
        Err(outcome) => return Advance::Outcome(outcome),
    }
    advance(
        spec,
        program["protocol"].as_str().expect("verified protocol"),
        &mut state,
        round + 1,
    )
}

pub(crate) fn verify_program(spec: &Spec, program: &Value) -> Result<(u32, State), Value> {
    let invalid = |message| outcome_error("execution_obligation", message);
    let Some(object) = program.as_object() else {
        return Err(invalid("Program object required"));
    };
    if !accepts_protocol(
        spec.operation,
        object.get("protocol").and_then(Value::as_str),
    ) || object.get("operation").and_then(Value::as_str) != Some(spec.operation)
    {
        return Err(invalid("Program protocol or operation mismatch"));
    }
    if !verify_digest(object) {
        return Err(invalid("Program digest mismatch"));
    }
    let number = |name: &str| {
        object
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
    };
    let (Some(round), Some(max_rounds)) = (number("round"), number("max_rounds")) else {
        return Err(invalid("Program round and max_rounds required"));
    };
    if max_rounds != spec.max_rounds || round < 1 || round > max_rounds {
        return Err(invalid("Program round or max_rounds mismatch"));
    }
    let Some(state) = object.get("state").and_then(State::from_json) else {
        return Err(invalid("Program state required"));
    };
    let statements = object
        .get("statements")
        .and_then(Value::as_array)
        .map(Vec::len);
    if statements != Some(state.pending.len()) || state.pending.is_empty()
        || (state.pending.iter().any(|key| key == admin::COMMAND)
            && (!admin::operation(spec.operation) || state.pending.len() != 2 || state.pending[0] != admin::COMMAND)) {
        return Err(invalid("Program statements do not match its state"));
    }
    Ok((round, state))
}

/// Section 2.6: one success per statement, or k successes then one error.
fn record_results(results: &Value, state: &mut State) -> Result<(), Value> {
    let invalid = |message: &str| outcome_error("execution_obligation", message);
    let statements = results
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("statements"))
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("Results require exactly a statements array"))?;
    if statements.len() > state.pending.len() {
        return Err(invalid("More results than statements"));
    }
    let mut recorded = Vec::with_capacity(statements.len());
    let mut errored = false;
    for (index, result) in statements.iter().enumerate() {
        if errored {
            return Err(invalid("A statement error must be the last result"));
        }
        let object = result
            .as_object()
            .filter(|o| o.len() == 1)
            .ok_or_else(|| invalid("Statement result shape"))?;
        if let Some(error) = object.get("error") {
            errored = true;
            let class = error.get("class").and_then(Value::as_str).unwrap_or("");
            match class {
                "transport_lost" | "cancelled" | "deadline" => {
                    return Err(outcome_error(class, "Statement did not complete"));
                }
                "native" => {
                    let sqlstate = error.get("sqlstate").and_then(Value::as_str).unwrap_or("");
                    if sqlstate.len() != 5 || !sqlstate.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        return Err(invalid("Native error requires a SQLSTATE"));
                    }
                    recorded.push((index, Entry::Native(sqlstate.to_string())));
                }
                _ => return Err(invalid("Unknown statement error class")),
            }
        } else {
            let rows = object
                .get("rows")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid("Statement rows required"))?;
            if state.pending[index] == admin::COMMAND {
                if !rows.is_empty() {
                    return Err(invalid("Command returned rows"));
                }
                recorded.push((index, Entry::Cell(None)));
                continue;
            }
            let [row] = rows.as_slice() else {
                return Err(invalid("Exactly one row required"));
            };
            let [cell] = row.as_array().map(Vec::as_slice).unwrap_or(&[]) else {
                return Err(invalid("Exactly one cell required"));
            };
            match cell {
                Value::Null => recorded.push((index, Entry::Cell(None))),
                Value::String(text) => recorded.push((index, Entry::Cell(Some(text.clone())))),
                _ => return Err(invalid("Text or null cell required")),
            }
        }
    }
    if !errored && statements.len() != state.pending.len() {
        return Err(invalid("A result is required for every statement"));
    }
    // The command and scalar readback form one logical effect. An error
    // in either is terminal and is consumed at the same planner site.
    if state.pending.first().is_some_and(|k| k == admin::COMMAND) {
        let (_, entry) = recorded.pop().expect("complete or failed command");
        state.reads.insert(state.pending[1].clone(), entry);
        state.pending.clear();
        return Ok(());
    }
    for (index, entry) in recorded {
        state.reads.insert(state.pending[index].clone(), entry);
    }
    state.pending.clear();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::release::test_release_input;
    use crate::truss_graph::statement::{Args, Cast};

    const OP: &str = "test.driver";

    fn stmt(name: &str) -> Statement {
        let mut args = Args::new();
        args.text(name);
        args.call("probe", Cast::Base64)
    }

    fn read(name: &str, kind: ReadKind) -> Read {
        Read {
            key: format!("[\"{name}\"]"),
            kind,
            statement: stmt(name),
        }
    }

    fn cell(entry: Entry) -> Result<Option<String>, Stop> {
        match entry {
            Entry::Cell(cell) => Ok(cell),
            Entry::Native(state) => {
                Err(Stop::Done(json!({"outcome": "native", "sqlstate": state})))
            }
        }
    }

    /// Demands `a`, offers `b` and `c` for prefetch, then consults `b`, then
    /// `c`, and answers with their cells.
    fn plan_abc(cx: &mut Cx<'_>) -> Flow<Value> {
        cx.prefetch(read("b", ReadKind::Prefetchable));
        cx.prefetch(read("c", ReadKind::Prefetchable));
        cx.prefetch(read("a", ReadKind::Prefetchable)); // duplicate of the demanded read: ignored
        cx.prefetch(read("d", ReadKind::Demanded)); // not prefetchable: ignored
        let a = cell(cx.read(read("a", ReadKind::Demanded))?)?;
        let b = cell(cx.read(read("b", ReadKind::Prefetchable))?)?;
        let c = cell(cx.read(read("c", ReadKind::Prefetchable))?)?;
        Ok(json!({"a": a, "b": b, "c": c}))
    }

    fn plan_effect(cx: &mut Cx<'_>) -> Flow<Value> {
        let a = cell(cx.read(read("a", ReadKind::Demanded))?)?;
        cx.prefetch(read("b", ReadKind::Prefetchable));
        let e = cell(cx.effect("apply", || stmt("effect"))?)?;
        let b = cell(cx.read(read("b", ReadKind::Prefetchable))?)?;
        Ok(json!({"a": a, "e": e, "b": b}))
    }

    fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
        if input.contains_key("bad") {
            return Err(refused_envelope("invalid_request", "bad"));
        }
        Ok(Value::Object(input.clone()))
    }

    fn spec(plan: Planner, max_rounds: u32) -> Spec {
        Spec {
            operation: OP,
            max_rounds,
            max_request_bytes: 1 << 20,
            normalize,
            plan,
        }
    }

    fn request(extra: Value) -> String {
        let mut input = json!({"release": test_release_input()});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        json!({"protocol": PROTOCOL, "operation": OP, "input": input}).to_string()
    }

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn rows(cells: &[Option<&str>]) -> Value {
        json!({"statements": cells.iter().map(|c| json!({"rows": [[c]]})).collect::<Vec<_>>()})
    }

    fn compile_abc(max_rounds: u32) -> Value {
        parse(&compile(
            &spec(plan_abc, max_rounds),
            &request(json!({"x": "y"})),
        ))["program"]
            .clone()
    }

    fn sqls(program: &Value) -> Vec<String> {
        program["statements"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["params"][0]["value"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn compile_emits_round_one_with_demand_then_prefetch_and_sealed_state() {
        let program = compile_abc(4);
        assert_eq!(program["protocol"], PROTOCOL);
        assert_eq!(program["round"], 1);
        assert_eq!(program["max_rounds"], 4);
        assert_eq!(
            program["obligations"],
            json!(["text_results", "transaction_setup", "operation_savepoint"])
        );
        assert_eq!(sqls(&program), ["a", "b", "c"]);
        let state = &program["state"];
        assert_eq!(state["schema"], STATE_SCHEMA);
        assert_eq!(state["input"], json!({"x": "y"}));
        assert_eq!(state["pending"], json!(["[\"a\"]", "[\"b\"]", "[\"c\"]"]));
        assert_eq!(state["reads"], json!({}));
        assert_eq!(
            state["release"]["id"],
            "truss-catalog-runtime/0.76-candidate"
        );
        assert!(program["digest"].as_str().unwrap().starts_with("sha256:"));
    }

    #[test]
    fn check_runs_a_round_and_completes() {
        let spec = spec(plan_abc, 4);
        let program = compile_abc(4);
        let outcome = parse(&check(
            &spec,
            &program.to_string(),
            &rows(&[Some("1"), None, Some("3")]).to_string(),
        ));
        assert_eq!(
            outcome,
            json!({"outcome": "ok", "value": {"a": "1", "b": null, "c": "3"}})
        );
    }

    #[test]
    fn native_error_is_recorded_not_terminal_and_unexecuted_statements_are_redemanded() {
        let spec = spec(plan_abc, 4);
        let program = compile_abc(4);
        // `a` succeeds, `b` fails natively; `c` was never executed.
        let results = json!({"statements": [{"rows": [["1"]]}, {"error": {"class": "native", "sqlstate": "55P03"}}]});
        let next = parse(&check(&spec, &program.to_string(), &results.to_string()));
        // The planner consults `b` next, finds the native entry and stops with it.
        assert_eq!(next, json!({"outcome": "native", "sqlstate": "55P03"}));

        // A planner that tolerates the error re-demands the dropped statement.
        fn tolerant(cx: &mut Cx<'_>) -> Flow<Value> {
            cx.prefetch(read("b", ReadKind::Prefetchable));
            cx.prefetch(read("c", ReadKind::Prefetchable));
            let a = cell(cx.read(read("a", ReadKind::Demanded))?)?;
            let b = matches!(
                cx.read(read("b", ReadKind::Prefetchable))?,
                Entry::Native(_)
            );
            let c = cell(cx.read(read("c", ReadKind::Prefetchable))?)?;
            Ok(json!({"a": a, "b_failed": b, "c": c}))
        }
        let spec = Spec {
            plan: tolerant,
            ..spec
        };
        let program = parse(&compile(&spec, &request(json!({}))))["program"].clone();
        let round2 =
            parse(&check(&spec, &program.to_string(), &results.to_string()))["program"].clone();
        assert_eq!(round2["round"], 2);
        assert_eq!(sqls(&round2), ["c"]);
        assert_eq!(
            round2["state"]["reads"]["[\"b\"]"],
            json!({"native": "55P03"})
        );
        assert_eq!(round2["state"]["pending"], json!(["[\"c\"]"]));
        let done = parse(&check(
            &spec,
            &round2.to_string(),
            &rows(&[Some("3")]).to_string(),
        ));
        assert_eq!(done["value"], json!({"a": "1", "b_failed": true, "c": "3"}));
    }

    #[test]
    fn round_budget_is_error_execution_obligation() {
        let spec = spec(plan_abc, 1);
        let program = compile_abc(1);
        // Only `a` answered by an error-free prefix: the planner needs `b` again.
        let results = json!({"statements": [{"rows": [["1"]]}, {"error": {"class": "native", "sqlstate": "42P01"}}]});
        // plan consults b -> native entry -> plan_abc maps it as a cell error via `cell` -> Done, not a demand.
        let outcome = parse(&check(&spec, &program.to_string(), &results.to_string()));
        assert_eq!(outcome["outcome"], "native");
        // A genuine demand beyond the budget.
        fn two_rounds(cx: &mut Cx<'_>) -> Flow<Value> {
            cell(cx.read(read("a", ReadKind::Demanded))?)?;
            cell(cx.read(read("b", ReadKind::Demanded))?)?;
            Ok(json!(null))
        }
        let spec = Spec {
            plan: two_rounds,
            ..spec
        };
        let program = parse(&compile(&spec, &request(json!({}))))["program"].clone();
        let outcome = parse(&check(
            &spec,
            &program.to_string(),
            &rows(&[Some("1")]).to_string(),
        ));
        assert_eq!(
            outcome,
            json!({"outcome": "error", "class": "execution_obligation", "message": "Round budget exceeded"})
        );
        // With room, round increments.
        let spec = Spec {
            max_rounds: 2,
            ..spec
        };
        let program = parse(&compile(&spec, &request(json!({}))))["program"].clone();
        let next = parse(&check(
            &spec,
            &program.to_string(),
            &rows(&[Some("1")]).to_string(),
        ))["program"]
            .clone();
        assert_eq!(next["round"], 2);
        let outcome = parse(&check(
            &spec,
            &next.to_string(),
            &rows(&[Some("2")]).to_string(),
        ));
        assert_eq!(outcome["outcome"], "ok");
    }

    #[test]
    fn check_refuses_round_and_max_rounds_inconsistencies() {
        let spec_ok = spec(plan_abc, 4);
        let mut program = compile_abc(4);
        let good_results = rows(&[Some("1"), Some("2"), Some("3")]).to_string();
        for (member, value) in [
            ("round", json!(5)),
            ("round", json!(0)),
            ("max_rounds", json!(5)),
            ("round", json!("1")),
            ("round", json!(1.5)),
        ] {
            let mut tampered = program.clone();
            tampered[member] = value;
            let tampered = crate::truss_host::seal_value(tampered);
            let outcome = parse(&check(&spec_ok, &tampered.to_string(), &good_results));
            assert_eq!(outcome["class"], "execution_obligation", "{member}");
        }
        // Operation, protocol and digest.
        program["operation"] = json!("other.op");
        assert_eq!(
            parse(&check(&spec_ok, &program.to_string(), &good_results))["class"],
            "execution_obligation"
        );
    }

    #[test]
    fn tampering_with_state_or_statements_fails_the_digest() {
        let spec = spec(plan_abc, 4);
        let program = compile_abc(4);
        let good = rows(&[Some("1"), Some("2"), Some("3")]).to_string();
        let mut variants = Vec::new();
        let mut v = program.clone();
        v["state"]["input"] = json!({"x": "z"});
        variants.push(v);
        let mut v = program.clone();
        v["state"]["reads"] = json!({"[\"a\"]": {"cell": "forged"}});
        variants.push(v);
        let mut v = program.clone();
        v["statements"][0]["sql"] = json!("SELECT 1");
        variants.push(v);
        let mut v = program.clone();
        v["state"]["pending"] = json!(["[\"c\"]", "[\"b\"]", "[\"a\"]"]);
        variants.push(v);
        for v in variants {
            let outcome = parse(&check(&spec, &v.to_string(), &good));
            assert_eq!(outcome["message"], "Program digest mismatch");
        }
        // A resealed program with a malformed state is refused on shape.
        for bad_state in [
            json!(null),
            json!({"schema": "other"}),
            {
                let mut s = program["state"].clone();
                s["reads"] = json!({"k": {"cell": 5}});
                s
            },
            {
                let mut s = program["state"].clone();
                s["pending"] = json!(["[\"a\"]"]);
                s
            },
        ] {
            let mut v = program.clone();
            v["state"] = bad_state;
            let outcome = parse(&check(
                &spec,
                &crate::truss_host::seal_value(v).to_string(),
                &good,
            ));
            assert_eq!(outcome["class"], "execution_obligation");
        }
        // Digest missing.
        let mut v = program.clone();
        v.as_object_mut().unwrap().remove("digest");
        assert_eq!(
            parse(&check(&spec, &v.to_string(), &good))["message"],
            "Program digest mismatch"
        );
    }

    #[test]
    fn results_validation() {
        let spec = spec(plan_abc, 4);
        let program = compile_abc(4).to_string();
        let one_ok = json!({"rows": [["1"]]});
        let native = json!({"error": {"class": "native", "sqlstate": "42P01"}});
        let cases = [
            json!({"statements": [one_ok.clone(), one_ok.clone()]}), // too few, no error
            json!({"statements": [one_ok.clone(), one_ok.clone(), one_ok.clone(), one_ok.clone()]}), // too many
            json!({"statements": [native.clone(), one_ok.clone()]}), // error not last
            json!({"statements": [one_ok.clone(), native.clone(), native.clone()]}), // two errors
            json!({"statements": [{"rows": []}, one_ok.clone(), one_ok.clone()]}), // zero rows
            json!({"statements": [{"rows": [["1"], ["2"]]}, one_ok.clone(), one_ok.clone()]}), // two rows
            json!({"statements": [{"rows": [["1", "2"]]}, one_ok.clone(), one_ok.clone()]}), // two cells
            json!({"statements": [{"rows": [[1]]}, one_ok.clone(), one_ok.clone()]}), // non-text cell
            json!({"statements": [{"rows": [[true]]}, one_ok.clone(), one_ok.clone()]}),
            json!({"statements": [{"rows": [["1"]], "extra": 1}, one_ok.clone(), one_ok.clone()]}),
            json!({"statements": [{}, one_ok.clone(), one_ok.clone()]}),
            json!({"statements": "x"}),
            json!({"statements": [], "extra": 1}),
            json!({}),
            json!([]),
            json!({"statements": [one_ok.clone(), {"error": {"class": "native"}}]}),
            json!({"statements": [one_ok.clone(), {"error": {"class": "native", "sqlstate": "42P0"}}]}),
            json!({"statements": [one_ok.clone(), {"error": {"class": "native", "sqlstate": "42P0!"}}]}),
            json!({"statements": [one_ok.clone(), {"error": {"class": "bogus"}}]}),
            json!({"statements": [one_ok.clone(), {"error": {}}]}),
        ];
        for results in cases {
            let outcome = parse(&check(&spec, &program, &results.to_string()));
            assert_eq!(outcome["outcome"], "error", "{results}");
            assert_eq!(outcome["class"], "execution_obligation", "{results}");
        }
        for class in ["transport_lost", "cancelled", "deadline"] {
            let results = json!({"statements": [one_ok.clone(), {"error": {"class": class}}]});
            let outcome = parse(&check(&spec, &program, &results.to_string()));
            assert_eq!(
                outcome,
                json!({"outcome": "error", "class": class, "message": "Statement did not complete"})
            );
        }
        assert_eq!(
            parse(&check(&spec, "not json", "{}"))["class"],
            "execution_obligation"
        );
    }

    #[test]
    fn effects_are_alone_in_their_round_and_never_issued_twice() {
        let spec = spec(plan_effect, 6);
        let program = parse(&compile(&spec, &request(json!({}))))["program"].clone();
        // Round 1: only `a`; the prefetch is queued after the demanded read is satisfied.
        assert_eq!(sqls(&program), ["a"]);
        let r2 = parse(&check(
            &spec,
            &program.to_string(),
            &rows(&[Some("1")]).to_string(),
        ))["program"]
            .clone();
        // Round 2: the effect alone, even though `b` is queued for prefetch.
        assert_eq!(r2["round"], 2);
        assert_eq!(sqls(&r2), ["effect"]);
        assert_eq!(r2["state"]["pending"], json!(["[\"apply\",2]"]));
        let r3 = parse(&check(
            &spec,
            &r2.to_string(),
            &rows(&[Some("done")]).to_string(),
        ))["program"]
            .clone();
        assert_eq!(sqls(&r3), ["b"]);
        let done = parse(&check(
            &spec,
            &r3.to_string(),
            &rows(&[Some("2")]).to_string(),
        ));
        assert_eq!(done["value"], json!({"a": "1", "e": "done", "b": "2"}));

        // An effect that errors natively is recorded under its key and consulted, not re-issued.
        fn effect_native(cx: &mut Cx<'_>) -> Flow<Value> {
            cell(cx.read(read("a", ReadKind::Demanded))?)?;
            let entry = cx.effect("apply", || stmt("effect"))?;
            Ok(json!({"native": matches!(entry, Entry::Native(_))}))
        }
        let spec = Spec {
            plan: effect_native,
            ..spec
        };
        let program = parse(&compile(&spec, &request(json!({}))))["program"].clone();
        let r2 = parse(&check(
            &spec,
            &program.to_string(),
            &rows(&[Some("1")]).to_string(),
        ))["program"]
            .clone();
        let results = json!({"statements": [{"error": {"class": "native", "sqlstate": "P1403"}}]});
        let done = parse(&check(&spec, &r2.to_string(), &results.to_string()));
        assert_eq!(done["value"], json!({"native": true}));
    }

    #[test]
    fn prefetch_is_capped_at_256_statements() {
        fn many(cx: &mut Cx<'_>) -> Flow<Value> {
            for i in 0..400 {
                cx.prefetch(read(&format!("p{i:03}"), ReadKind::Prefetchable));
            }
            cell(cx.read(read("first", ReadKind::Demanded))?)?;
            Ok(json!(null))
        }
        let program = parse(&compile(&spec(many, 3), &request(json!({}))))["program"].clone();
        let statements = program["statements"].as_array().unwrap();
        assert_eq!(statements.len(), 256);
        assert_eq!(program["state"]["pending"][0], "[\"first\"]");
        assert_eq!(program["state"]["pending"][255], "[\"p254\"]");
    }

    #[test]
    fn compile_validates_the_envelope() {
        let spec = spec(plan_abc, 4);
        let ok = |extra: Value| request(extra);
        assert!(compile(&spec, &ok(json!({}))).contains("\"program\""));
        let bads = [
            ("not json".to_string(), "invalid_request"),
            (json!([]).to_string(), "invalid_request"),
            (json!({"protocol": PROTOCOL, "operation": OP}).to_string(), "invalid_request"),
            (json!({"protocol": PROTOCOL, "operation": OP, "input": {}, "extra": 1}).to_string(), "invalid_request"),
            (json!({"protocol": "truss-host/0.1", "operation": OP, "input": {"release": test_release_input()}}).to_string(), "unsupported_protocol"),
            (json!({"protocol": "truss-host/9.0", "operation": OP, "input": {}}).to_string(), "unsupported_protocol"),
            (json!({"protocol": PROTOCOL, "operation": "other", "input": {}}).to_string(), "invalid_request"),
            (json!({"protocol": PROTOCOL, "operation": OP, "input": []}).to_string(), "invalid_request"),
            (json!({"protocol": PROTOCOL, "operation": OP, "input": {}}).to_string(), "invalid_request"), // no release
            (json!({"protocol": PROTOCOL, "operation": OP, "input": {"release": {"manifest_base64": "e30="}}}).to_string(), "invalid_request"),
            (request(json!({"bad": 1})), "invalid_request"),
            (format!("{{\"protocol\":\"{PROTOCOL}\",\"protocol\":\"{PROTOCOL}\",\"operation\":\"{OP}\",\"input\":{{}}}}"), "invalid_request"),
        ];
        for (bad, code) in bads {
            let outcome = parse(&compile(&spec, &bad));
            assert_eq!(outcome["outcome"], "refused", "{bad}");
            assert_eq!(outcome["code"], code, "{bad}");
        }
        // Byte bound.
        let small = Spec {
            max_request_bytes: 100,
            ..spec
        };
        assert_eq!(
            parse(&compile(&small, &ok(json!({}))))["code"],
            "invalid_request"
        );
    }

    #[test]
    fn refusal_and_index_helpers() {
        let Stop::Done(outcome) = refusal("not_found", None, "") else {
            panic!()
        };
        assert_eq!(
            outcome,
            json!({"outcome": "refused", "code": "not_found", "detail": {"message": ""}})
        );
        let Stop::Done(outcome) = with_index(refusal("invalid", None, "key arity"), 2) else {
            panic!()
        };
        assert_eq!(
            outcome["detail"],
            json!({"index": "2", "message": "key arity"})
        );
        // Already indexed and error outcomes pass through.
        let Stop::Done(outcome) = with_index(refusal("invalid", Some(1), "x"), 9) else {
            panic!()
        };
        assert_eq!(outcome["detail"]["index"], "1");
        let Stop::Done(outcome) = with_index(native_error("42501"), 3) else {
            panic!()
        };
        assert_eq!(outcome["class"], "native");
    }
}
