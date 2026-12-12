// SPDX-License-Identifier: MIT OR Apache-2.0
//! `graph.apply` (CONTRACT-020 section 8): key-addressed operations as one
//! atomic group, with request-id replay.

use super::encodings::{
    asserted_origin, documents_bytes, graph_request_digest, group_input_bytes, group_request_bytes,
};
use super::group_result::{decode_group_result, Failure, GroupResult, OpResult, Outcome, Success};
use super::native::{self, decode_base64, GroupContext, OriginalRequest};
use super::plan::{catalog, malformed};
use super::program::{obligation, refusal, Cx, Entry, Flow, Spec, Stop};
use super::reads::{self, native_stop, Site};
use super::strict_json::decode_acceptance;
use super::translate::{translate, PlanEntry};
use super::values::{admit_operations, parse_decimal, Kind, Operation};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub const OPERATION: &str = "graph.apply";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 8192,
    max_request_bytes: 8 << 20,
    normalize,
    plan,
};

const MEMBERS: [&str; 5] = ["documents", "operations", "request_id", "actor", "now"];
const OWNED_MUTATION_PROFILE: (&str, &str, &str) = (
    "truss-owned-scalar-graph",
    "0.1",
    "5f5badaa3b0beb01fef08d48883395eabc8499155d4c31f7ef802e63d49a6dde",
);

/// Input members other than `release`. `operations` is kept as given: its
/// problems are refusals of the operation, not of the envelope.
fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input.len() != MEMBERS.len() || MEMBERS.iter().any(|m| !input.contains_key(*m)) {
        return Err(invalid(
            "Input requires exactly release, documents, operations, request_id, actor and now",
        ));
    }
    let documents = input["documents"]
        .as_array()
        .filter(|items| {
            items.iter().all(|d| {
                d.as_object().is_some_and(|o| {
                    o.len() == 2
                        && o.get("document_id").is_some_and(Value::is_string)
                        && o.get("source_text").is_some_and(Value::is_string)
                })
            })
        })
        .ok_or_else(|| invalid("Documents required"))?;
    for name in ["request_id", "actor", "now"] {
        if !matches!(input[name], Value::Null | Value::String(_)) {
            return Err(invalid(&format!("{name} must be a string or null")));
        }
    }
    Ok(json!({
        "documents": documents,
        "operations": input["operations"],
        "request_id": input["request_id"],
        "actor": input["actor"],
        "now": input["now"],
    }))
}

fn optional_text(value: &Value) -> Option<&str> {
    value.as_str()
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let operations = admit_operations(&cx.input["operations"])
        .map_err(|message| refusal("invalid", None, message))?;
    let digest = graph_request_digest(&operations);
    let origin = asserted_origin(
        &digest,
        optional_text(&cx.input["actor"]),
        optional_text(&cx.input["now"]),
    );
    let request_id = optional_text(&cx.input["request_id"]).map(str::to_string);
    if let Some(request_id) = &request_id {
        if !(1..=1024).contains(&request_id.len()) || request_id.contains('\0') {
            return Err(refusal("invalid", None, "request id"));
        }
        let read = reads::original_request(request_id, None, cx.release);
        if let Some(prior) = original(cx, read)? {
            return replay(cx, prior, &digest, &operations, request_id);
        }
    }
    let catalog = catalog(cx)?;
    let translated = translate(cx, &catalog, &operations)?;
    let context = group_context(cx)?;
    let group_input = json!({
        "assertedOrigin": origin,
        "catalog": {"selection": "current"},
        "interfaceVersion": "truss-group-input/0.1.0",
        "layoutProfile": context.layout_profile.to_json(),
        "mutationProfile": context.mutation_profile.to_json(),
        "valueProfile": context.value_profile.to_json(),
        "operations": translated.group,
    });
    let documents: Vec<(String, String)> = cx.input["documents"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|d| {
                    (
                        d["document_id"].as_str().unwrap_or("").to_string(),
                        d["source_text"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let request = request_id
        .as_deref()
        .map(|id| (context.authorized_scope_identity.as_str(), id));
    let input_bytes = group_input_bytes(&group_input);
    let request_bytes = group_request_bytes(request);
    let documents_bytes = documents_bytes(&documents);
    pre_native(
        &group_input,
        &context,
        &documents,
        &input_bytes,
        &request_bytes,
        &documents_bytes,
    )?;
    if cx.effect_round("apply").is_none() && cx.round + 2 > cx.max_rounds {
        return Err(refusal("invalid", None, "resource"));
    }
    let (round, release) = (cx.round, cx.release);
    let entry = cx.effect("apply", || {
        reads::apply_group(
            round,
            &input_bytes,
            &documents_bytes,
            &request_bytes,
            release,
        )
        .statement
    })?;
    let result = group_result(entry, request_id.is_some())?;
    if let (Some(request_id), GroupResult::Failed(Failure::RequestConflict)) =
        (&request_id, &result)
    {
        let applied = cx.effect_round("apply").unwrap_or(round);
        let read = reads::original_request(request_id, Some(applied), cx.release);
        // Found or expired originals continue; none/refusal leaves the conflict, errors propagate.
        if let Some(prior) = original_lenient(cx, read)? {
            return replay(cx, prior, &digest, &operations, request_id);
        }
    }
    outcome(&result, &translated.plan)
}

fn group_context(cx: &mut Cx<'_>) -> Flow<GroupContext> {
    match cx.read(reads::group_context(cx.release))? {
        Entry::Native(sqlstate) => Err(native_stop(Site::Context, &sqlstate)),
        Entry::Cell(Some(cell)) => native::decode_group_context(&cell).map_err(malformed),
        Entry::Cell(None) => Err(obligation("Group context required")),
    }
}

/// R5 with the refusal mapping; `None` when there is no original request.
fn original(cx: &mut Cx<'_>, read: super::program::Read) -> Flow<Option<OriginalRequest>> {
    match cx.read(read)? {
        Entry::Native(sqlstate) => Err(native_stop(Site::Refusal, &sqlstate)),
        Entry::Cell(cell) => native::decode_original_request(cell.as_deref()).map_err(malformed),
    }
}

/// The retry read: preserve native failures so callers can decide whether to
/// retry. A demand still propagates so the read is issued.
fn original_lenient(
    cx: &mut Cx<'_>,
    read: super::program::Read,
) -> Result<Option<OriginalRequest>, Stop> {
    match cx.read(read)? {
        Entry::Native(sqlstate) => Err(native_stop(Site::Refusal, &sqlstate)),
        Entry::Cell(cell) => native::decode_original_request(cell.as_deref()).map_err(malformed),
    }
}

fn group_result(entry: Entry, request_present: bool) -> Flow<GroupResult> {
    match entry {
        Entry::Native(sqlstate) => Err(native_stop(Site::Group, &sqlstate)),
        Entry::Cell(Some(cell)) => decode_group_result(&cell, request_present).map_err(malformed),
        Entry::Cell(None) => Err(obligation("Group result required")),
    }
}

// -- pre-native checks (`apply_group`) --------------------------------------------

/// A container value: depth at most 32, at most 4,096 nodes, collections of at
/// most 1,024 items, leaves null, text or boolean cells.
fn container(value: &Value) -> bool {
    let mut pending = vec![(value, 0usize)];
    let mut count = 0usize;
    while let Some((member, depth)) = pending.pop() {
        count += 1;
        if depth > 32 || count > 4096 {
            return false;
        }
        match member.get("kind").and_then(Value::as_str) {
            Some("null" | "boolean") => continue,
            Some("sequence") => {
                let Some(items) = member.get("items").and_then(Value::as_array) else {
                    return false;
                };
                if items.len() > 1024 {
                    return false;
                }
                pending.extend(items.iter().map(|child| (child, depth + 1)));
            }
            Some("map") => {
                let Some(entries) = member.get("entries").and_then(Value::as_array) else {
                    return false;
                };
                if entries.len() > 1024 {
                    return false;
                }
                pending.extend(entries.iter().map(|entry| (&entry["value"], depth + 1)));
            }
            Some("localTimestamp") | None => return false,
            Some(_) => continue,
        }
        if count + pending.len() > 4096 {
            return false;
        }
    }
    true
}

fn pre_native(
    group_input: &Value,
    context: &GroupContext,
    documents: &[(String, String)],
    input_bytes: &[u8],
    request_bytes: &[u8],
    documents_bytes: &[u8],
) -> Flow<()> {
    let unavailable = |reason: &str| native_unavailable(reason);
    let operations = group_input["operations"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let owned = (
        context.mutation_profile.identity.as_str(),
        context.mutation_profile.version.as_str(),
        context.mutation_profile.sha256.as_str(),
    ) == OWNED_MUTATION_PROFILE;
    let value_lists = |operation: &Value| -> usize {
        ["values", "set"]
            .iter()
            .filter_map(|name| operation.get(*name).and_then(Value::as_array))
            .map(Vec::len)
            .max()
            .unwrap_or(0)
    };
    if operations.is_empty()
        || operations.len() > if owned { 1024 } else { 128 }
        || operations.iter().any(|o| value_lists(o) > 1024)
    {
        return Err(unavailable("resource"));
    }
    let writes_container = |operation: &Value| {
        matches!(
            operation["operation"].as_str(),
            Some("create_object" | "update_object")
        )
    };
    let bad_value = operations.iter().any(|operation| {
        ["values", "set"]
            .iter()
            .filter_map(|name| operation.get(*name).and_then(Value::as_array))
            .flatten()
            .any(|entry| {
                let value = &entry["value"];
                if writes_container(operation) {
                    !container(value)
                } else {
                    !matches!(
                        value.get("kind").and_then(Value::as_str),
                        Some(
                            "null"
                                | "boolean"
                                | "string"
                                | "integer"
                                | "decimal"
                                | "binary"
                                | "timestamp"
                                | "date"
                        )
                    )
                }
            })
    });
    let bad_origin = group_input["assertedOrigin"]["entries"]
        .as_array()
        .is_some_and(|entries| {
            entries
                .iter()
                .any(|entry| !matches!(entry["value"]["kind"].as_str(), Some("null" | "string")))
        });
    if bad_value || bad_origin {
        return Err(unavailable("profile"));
    }
    if documents.is_empty() || documents.len() > 512 {
        return Err(invalid_input(r#"{"code":"original_documents"}"#));
    }
    let ids: BTreeSet<&str> = documents.iter().map(|(id, _)| id.as_str()).collect();
    if ids.len() != documents.len() {
        return Err(invalid_input(r#"{"code":"duplicate_documents"}"#));
    }
    if input_bytes.len() > 1_048_576
        || request_bytes.len() > 65_536
        || documents_bytes.len() > 4_194_304
    {
        return Err(unavailable("resource"));
    }
    Ok(())
}

fn native_unavailable(reason: &str) -> Stop {
    unavailable_refusal(reason)
}

fn unavailable_refusal(reason: &str) -> Stop {
    let code = match reason {
        "receipt_expired" => "request_expired",
        "observation" => "busy",
        "resource" => "invalid",
        _ => "catalog_changed",
    };
    refusal(code, None, reason)
}

fn invalid_input(diagnostic: &str) -> Stop {
    refusal("invalid", None, diagnostic)
}

// -- replay ----------------------------------------------------------------------

fn frame_invalid() -> Stop {
    invalid_input(r#"{"code":"frame_integrity"}"#)
}

fn replay(
    cx: &mut Cx<'_>,
    prior: OriginalRequest,
    digest: &str,
    operations: &[Operation],
    _request_id: &str,
) -> Flow<Value> {
    let OriginalRequest::Found {
        input,
        request,
        documents,
    } = prior
    else {
        return Err(refusal("request_expired", None, ""));
    };
    let input_bytes = decode_base64(&input).map_err(malformed)?;
    let request_bytes = decode_base64(&request).map_err(malformed)?;
    let documents_bytes = decode_base64(&documents).map_err(malformed)?;
    let text =
        std::str::from_utf8(&input_bytes).map_err(|_| obligation("Retained input is not text"))?;
    let retained = weft_core::json::checked_json_bounded(
        text,
        input_bytes.len().max(1),
        128,
        input_bytes.len().max(1),
    )
    .map_err(|_| obligation("Retained input is not JSON"))?;
    let origin_matches = retained
        .get("assertedOrigin")
        .and_then(|o| o.get("entries"))
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries
                .iter()
                .find(|e| e["key"] == super::encodings::GRAPH_ORIGIN_KEY)
        })
        .is_some_and(|entry| entry["value"] == json!({"kind": "string", "text": digest}));
    if !origin_matches {
        return Err(refusal("request_conflict", None, ""));
    }
    // `recover_group_request` frame checks.
    let in_bounds = (1..=1_048_576).contains(&input_bytes.len())
        && (1..=65_536).contains(&request_bytes.len())
        && (1..=4_194_304).contains(&documents_bytes.len());
    if !in_bounds {
        return Err(frame_invalid());
    }
    let (Ok(selected), Ok(request_wire)) = (
        decode_acceptance(&input_bytes),
        decode_acceptance(&request_bytes),
    ) else {
        return Err(frame_invalid());
    };
    let expected = "truss-group-input/0.1.0";
    if selected.get("interfaceVersion").and_then(Value::as_str) != Some(expected)
        || request_wire["identity"]["inputProfile"].as_str() != Some(expected)
    {
        return Err(frame_invalid());
    }
    let (round, release) = (cx.round, cx.release);
    let entry = cx.effect("recover", || {
        reads::recover_group(
            round,
            &input_bytes,
            &documents_bytes,
            &request_bytes,
            release,
        )
        .statement
    })?;
    let result = group_result(entry, true)?;
    let plan: Vec<PlanEntry> = operations
        .iter()
        .enumerate()
        .map(|(index, operation)| PlanEntry {
            index,
            kind: operation.kind.clone(),
            type_json: operation
                .node_type
                .as_ref()
                .map(super::values::NodeType::to_json)
                .or_else(|| {
                    operation
                        .edge_type
                        .as_ref()
                        .map(super::values::EdgeType::to_json)
                })
                .unwrap_or(Value::Null),
            key: operation.key.clone(),
            count: if matches!(operation.kind, Kind::PutEdge | Kind::DeleteEdge) {
                2
            } else {
                1
            },
        })
        .collect();
    outcome(&result, &plan)
}

// -- outcome (`_outcome`) ---------------------------------------------------------

fn graph_index(plan: &[PlanEntry], group_index: usize) -> Option<usize> {
    let mut position = 0;
    for entry in plan {
        if group_index < position + entry.count {
            return Some(entry.index);
        }
        position += entry.count;
    }
    None
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Created => "created",
        Outcome::Changed => "changed",
        Outcome::Unchanged => "unchanged",
        Outcome::Deleted => "deleted",
    }
}

fn success(success: &Success, plan: &[PlanEntry]) -> Flow<Value> {
    let results = &success.semantic.results;
    if plan.iter().map(|entry| entry.count).sum::<usize>() != results.len() {
        return Err(obligation("Group result count differs from the plan"));
    }
    let mut out = Vec::new();
    let mut revision = String::new();
    let mut position = 0;
    for entry in plan {
        let slice: &[OpResult] = &results[position..position + entry.count];
        position += entry.count;
        let mut sum: u128 = 0;
        for result in slice {
            sum += parse_decimal(&result.version)
                .ok_or_else(|| obligation("Invalid result version"))?;
            if let Some(event) = result.events.last() {
                revision = event.xid.clone();
            }
        }
        let (primary, record) = if entry.count == 2 {
            // put_edge writes [object, edge]; delete_edge writes [edge, object].
            let (edge, record) = if entry.kind == Kind::PutEdge {
                (&slice[1], &slice[0])
            } else {
                (&slice[0], &slice[1])
            };
            (edge, Some(record))
        } else {
            (&slice[0], None)
        };
        let outcomes: BTreeSet<&str> = slice.iter().map(|r| outcome_name(r.outcome)).collect();
        let outcome = if outcomes.len() == 1 {
            outcome_name(primary.outcome)
        } else {
            ["created", "deleted", "changed"]
                .into_iter()
                .find(|o| outcomes.contains(o))
                .ok_or_else(|| obligation("Mixed result outcomes"))?
        };
        let version = sum
            .checked_sub((entry.count - 1) as u128)
            .ok_or_else(|| obligation("Invalid result version"))?;
        out.push(json!({
            "index": entry.index.to_string(),
            "type": entry.type_json,
            "key": entry.key,
            "identity": primary.identity.to_json(),
            "version": version.to_string(),
            "outcome": outcome,
            "record_identity": record.map_or(Value::Null, |r| r.identity.to_json()),
        }));
    }
    Ok(
        json!({"kind": "applied", "replayed": success.replayed, "revision": revision, "results": out}),
    )
}

pub(crate) fn outcome(result: &GroupResult, plan: &[PlanEntry]) -> Flow<Value> {
    match result {
        GroupResult::Success(done) => success(done, plan),
        GroupResult::Unavailable(reason) => Err(unavailable_refusal(reason)),
        GroupResult::Failed(failure) => Err(match failure {
            Failure::Operation { index, code } => {
                let kind = match code.as_str() {
                    "invalid_input" => "invalid",
                    "key_conflict" => "key_conflict",
                    "expected_version" => "version_conflict",
                    "not_found" => "not_found",
                    "dependencies" => "has_edges",
                    "multiplicity" => "multiplicity",
                    _ => return Err(obligation("Unknown operation failure")),
                };
                refusal(kind, index.and_then(|i| graph_index(plan, i as usize)), "")
            }
            Failure::RequestConflict => refusal("request_conflict", None, ""),
            Failure::Unauthorized => refusal("authorization_denied", None, ""),
            Failure::Precondition => refusal("version_conflict", None, ""),
            Failure::InvalidInput { diagnostic } => {
                refusal("invalid", None, &String::from_utf8_lossy(diagnostic))
            }
        }),
    }
}

pub fn compile_json(request: &str) -> String {
    super::program::compile(&SPEC, request)
}

pub fn check_json(program: &str, results: &str) -> String {
    super::program::check(&SPEC, program, results)
}
