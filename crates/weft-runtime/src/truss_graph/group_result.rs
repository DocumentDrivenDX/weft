// SPDX-License-Identifier: MIT OR Apache-2.0
//! Native group result, receipt position and replay observation decoders
//! (CONTRACT-020 section 8.7; ports of `_group_runtime._result`, `_semantic`,
//! `_native_receipt_observation` and `_receipt_position.py`).

use super::native::{decode_base64, Identity};
use super::strict_json::{decode, decode_acceptance, Limits};
use super::values::Malformed;
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use serde_json::{Map, Value};

const BAD: Malformed = Malformed("Invalid native group result");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub source_epoch: String,
    pub history_profile: String,
    pub xid: String,
    pub seq: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Changed,
    Unchanged,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpResult {
    pub operation: String,
    pub outcome: Outcome,
    pub identity: Identity,
    /// `version`, or `deletionVersion` for a deleted result.
    pub version: String,
    pub events: Vec<Event>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Semantic {
    pub executed_catalog_revision: String,
    pub results: Vec<OpResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Precondition,
    /// Invalid input without an operation index; the diagnostic is the whole native result.
    InvalidInput {
        diagnostic: Vec<u8>,
    },
    RequestConflict,
    Unauthorized,
    /// `code` is one of invalid_input, key_conflict, expected_version, not_found, dependencies, multiplicity.
    Operation {
        index: Option<u32>,
        code: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Success {
    pub replayed: bool,
    pub committed: bool,
    pub semantic: Semantic,
    pub receipt_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupResult {
    Unavailable(String),
    Failed(Failure),
    Success(Success),
}

fn closed<'a>(
    value: &'a Value,
    fields: &[&str],
    optional: &[&str],
) -> Result<&'a Map<String, Value>, Malformed> {
    let object = value.as_object().ok_or(BAD)?;
    if !fields.iter().all(|f| object.contains_key(*f))
        || object
            .keys()
            .any(|k| !fields.contains(&k.as_str()) && !optional.contains(&k.as_str()))
    {
        return Err(BAD);
    }
    Ok(object)
}

fn string<'a>(value: &'a Value, name: &str) -> Result<&'a str, Malformed> {
    value.get(name).and_then(Value::as_str).ok_or(BAD)
}

fn canonical_decimal(text: &str) -> bool {
    text == "0"
        || (text
            .as_bytes()
            .first()
            .is_some_and(|b| (b'1'..=b'9').contains(b))
            && text.bytes().all(|b| b.is_ascii_digit()))
}

fn canonical_uuid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12].iter().zip(&parts).all(|(n, p)| {
            p.len() == *n && p.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

fn semantic(value: &Value) -> Result<Semantic, Malformed> {
    let object = value.as_object().ok_or(BAD)?;
    let expected = [
        "interfaceVersion",
        "executedCatalogRevision",
        "layoutProfile",
        "mutationProfile",
        "results",
        "aliases",
    ];
    if object.len() != expected.len()
        || !expected.iter().all(|k| object.contains_key(*k))
        || string(value, "interfaceVersion")? != "truss-group-result/0.1.0"
    {
        return Err(Malformed("Complete original semantic result required"));
    }
    for pin in ["layoutProfile", "mutationProfile"] {
        super::native::ProfilePin::from_native(&object[pin])?;
    }
    let mut results = Vec::new();
    for entry in object["results"].as_array().ok_or(BAD)? {
        let events = entry
            .get("events")
            .and_then(Value::as_array)
            .ok_or(BAD)?
            .iter()
            .map(|e| {
                Ok(Event {
                    source_epoch: string(e, "sourceEpoch")?.to_string(),
                    history_profile: string(e, "historyProfile")?.to_string(),
                    xid: string(e, "xid")?.to_string(),
                    seq: string(e, "seq")?.to_string(),
                })
            })
            .collect::<Result<Vec<_>, Malformed>>()?;
        let identity = Identity::from_native(entry.get("identity").ok_or(BAD)?)?;
        let operation = string(entry, "operation")?;
        let creates = matches!(operation, "create_object" | "create_edge");
        let updates = matches!(operation, "update_object" | "update_edge");
        let deletes = matches!(operation, "delete_object" | "delete_edge");
        let (outcome, version) = match string(entry, "outcome")? {
            "created" if creates && !events.is_empty() => {
                if let Some(alias) = entry.get("alias") {
                    alias.as_str().ok_or(BAD)?;
                }
                (Outcome::Created, string(entry, "version")?)
            }
            "changed" if updates && !events.is_empty() => {
                (Outcome::Changed, string(entry, "version")?)
            }
            "unchanged" if updates && events.is_empty() => {
                (Outcome::Unchanged, string(entry, "version")?)
            }
            "deleted" if deletes && !events.is_empty() => {
                for deleted in entry.get("deleted").and_then(Value::as_array).ok_or(BAD)? {
                    Identity::from_native(deleted.get("identity").ok_or(BAD)?)?;
                    string(deleted, "deletionVersion")?;
                }
                (Outcome::Deleted, string(entry, "deletionVersion")?)
            }
            _ => return Err(Malformed("Selected native object or edge result required")),
        };
        results.push(OpResult {
            operation: operation.to_string(),
            outcome,
            identity,
            version: version.to_string(),
            events,
        });
    }
    if results.is_empty() {
        return Err(BAD);
    }
    for alias in object["aliases"].as_array().ok_or(BAD)? {
        string(alias, "alias")?;
        Identity::from_native(alias.get("identity").ok_or(BAD)?)?;
    }
    Ok(Semantic {
        executed_catalog_revision: string(value, "executedCatalogRevision")?.to_string(),
        results,
    })
}

fn bounded_text(value: &Value, maximum: usize) -> Result<&str, Malformed> {
    let text = value.as_str().ok_or(BAD)?;
    if text.is_empty() || text.len() > maximum || text.contains('\0') {
        return Err(Malformed("Bounded locator text required"));
    }
    Ok(text)
}

fn bounded_integer(value: &Value, maximum: u128, positive: bool) -> Result<&str, Malformed> {
    let text = value
        .as_str()
        .filter(|t| t.len() <= 20 && canonical_decimal(t))
        .ok_or(Malformed("Canonical integer text required"))?;
    let n: u128 = text.parse().map_err(|_| BAD)?;
    if n > maximum || (positive && n == 0) {
        return Err(Malformed("Locator integer domain"));
    }
    Ok(text)
}

/// The locator a receipt token carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiptLocator {
    pub source_epoch: String,
    pub receipt_storage_row_id: String,
    pub writer_xid: String,
}

/// `decode_receipt_position`: syntax only.
pub fn decode_receipt_position(token: &str) -> Result<ReceiptLocator, Malformed> {
    if token.is_empty()
        || token.len() > 16384
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Malformed("Canonical bounded base64url required"));
    }
    let original = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Malformed("Invalid base64url"))?;
    if URL_SAFE_NO_PAD.encode(&original) != token {
        return Err(Malformed("Noncanonical base64url"));
    }
    let value = decode_acceptance(&original).map_err(|_| BAD)?;
    let object = closed(
        &value,
        &[
            "interfaceVersion",
            "positionProfile",
            "installationId",
            "sourceEpoch",
            "receiptStorageRowId",
            "writerXid",
        ],
        &[],
    )?;
    if object["interfaceVersion"] != "truss-receipt-position/0.1.0" {
        return Err(Malformed("Unsupported locator wire"));
    }
    let profile = closed(
        &object["positionProfile"],
        &["identity", "version", "sha256"],
        &[],
    )?;
    let identity = bounded_text(&profile["identity"], 256)?;
    let version = bounded_text(&profile["version"], 256)?;
    let digest = profile["sha256"]
        .as_str()
        .filter(|d| d.len() == 64 && d.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .ok_or(BAD)?;
    let installation = bounded_text(&object["installationId"], 1024)?;
    let epoch = bounded_text(&object["sourceEpoch"], 256)?;
    let row = bounded_integer(&object["receiptStorageRowId"], i64::MAX as u128, true)?;
    let xid = bounded_integer(&object["writerXid"], u64::MAX as u128, false)?;
    // The bytes must be exactly the members in declared order (not sorted).
    let quote = |s: &str| serde_json::to_string(s).unwrap();
    let ordered = format!(
        "{{\"interfaceVersion\":\"truss-receipt-position/0.1.0\",\"positionProfile\":{{\"identity\":{},\"version\":{},\"sha256\":\"{digest}\"}},\"installationId\":{},\"sourceEpoch\":{},\"receiptStorageRowId\":\"{row}\",\"writerXid\":\"{xid}\"}}",
        quote(identity),
        quote(version),
        quote(installation),
        quote(epoch)
    );
    if ordered.as_bytes() != original.as_slice() {
        return Err(Malformed("Noncanonical locator bytes"));
    }
    Ok(ReceiptLocator {
        source_epoch: epoch.to_string(),
        receipt_storage_row_id: row.to_string(),
        writer_xid: xid.to_string(),
    })
}

/// `_native_receipt_observation`: returns the observation bytes.
pub fn check_receipt_observation(
    encoded: &str,
    digest: &str,
    token: &str,
    durability_pending: bool,
) -> Result<Vec<u8>, Malformed> {
    if encoded.len() > 1_398_104
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(Malformed(
            "Bounded original native receipt observation required",
        ));
    }
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|_| Malformed("Canonical native receipt observation required"))?;
    if weft_core::json::sha256(&bytes) != digest {
        return Err(Malformed(
            "Original native receipt observation digest required",
        ));
    }
    let value = decode_acceptance(&bytes).map_err(|_| BAD)?;
    let fields = [
        "profile",
        "sourceEpoch",
        "observingXid",
        "originalWriterXid",
        "receiptStorageId",
        "receiptGeneration",
        "receiptSha256",
        "actorOid",
        "actor",
        "scopeIdentity",
        "releaseId",
        "releaseSha256",
        "basis",
    ];
    let object = closed(&value, &fields, &[])?;
    let text = |name: &str| -> Result<&str, Malformed> {
        let t = object[name].as_str().ok_or(BAD)?;
        if t.is_empty() || t.contains('\0') || t.len() > 4096 {
            return Err(Malformed(
                "Complete native receipt observation fields required",
            ));
        }
        Ok(t)
    };
    for name in fields {
        text(name)?;
    }
    if text("profile")? != "truss-native-create-replay-observation/0.1" {
        return Err(Malformed(
            "Supported native receipt observation profile required",
        ));
    }
    let hex64 =
        |t: &str| t.len() == 64 && t.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let positive = |t: &str| canonical_decimal(t) && t != "0";
    let (observing, original, storage, generation, actor) = (
        text("observingXid")?,
        text("originalWriterXid")?,
        text("receiptStorageId")?,
        text("receiptGeneration")?,
        text("actorOid")?,
    );
    if !positive(observing)
        || !positive(original)
        || !positive(storage)
        || !canonical_decimal(generation)
        || !hex64(text("receiptSha256")?)
        || !positive(actor)
        || actor.len() > 10
        || actor.parse::<u64>().map_err(|_| BAD)? > u32::MAX as u64
        || !hex64(text("releaseSha256")?)
    {
        return Err(Malformed(
            "Canonical native receipt observation identifiers required",
        ));
    }
    let within = |t: &str, max: u128| t.len() <= 20 && t.parse::<u128>().is_ok_and(|n| n <= max);
    if !within(observing, u64::MAX as u128)
        || !within(original, u64::MAX as u128)
        || !within(storage, i64::MAX as u128)
        || !within(generation, i64::MAX as u128)
    {
        return Err(Malformed(
            "Native receipt observation identifier range required",
        ));
    }
    let locator = decode_receipt_position(token)?;
    if text("sourceEpoch")? != locator.source_epoch
        || original != locator.writer_xid
        || storage != locator.receipt_storage_row_id
    {
        return Err(Malformed(
            "Original native receipt locator correspondence required",
        ));
    }
    let same_transaction = observing == original;
    let expected_basis = if durability_pending {
        "same_transaction"
    } else {
        "committed_receipt"
    };
    if text("basis")? != expected_basis || same_transaction != durability_pending {
        return Err(Malformed(
            "Native receipt durability correspondence required",
        ));
    }
    Ok(bytes)
}

/// `_result`: decode one R12 or R13 cell's bytes.
pub fn decode_group_result(cell: &str, request_present: bool) -> Result<GroupResult, Malformed> {
    let raw = decode_base64(cell)?;
    decode_group_result_bytes(&raw, request_present)
}

pub fn decode_group_result_bytes(
    raw: &[u8],
    request_present: bool,
) -> Result<GroupResult, Malformed> {
    let value = decode(raw, Limits::GROUP_RESULT)
        .map_err(|_| Malformed("Valid exact native group result required"))?;
    let outcome = value.get("outcome").and_then(Value::as_str).ok_or(BAD)?;
    match outcome {
        "unavailable" => {
            closed(&value, &["outcome", "reason"], &[])?;
            let reason = string(&value, "reason")?;
            if ![
                "profile",
                "receipt",
                "receipt_expired",
                "request_not_observed",
                "observation",
                "resource",
            ]
            .contains(&reason)
            {
                return Err(BAD);
            }
            if !request_present
                && ["receipt", "receipt_expired", "request_not_observed"].contains(&reason)
            {
                return Err(BAD);
            }
            Ok(GroupResult::Unavailable(reason.to_string()))
        }
        "failed" => failed(&value, raw, request_present),
        "success" => success(&value, request_present),
        _ => Err(BAD),
    }
}

fn failed(value: &Value, raw: &[u8], request_present: bool) -> Result<GroupResult, Malformed> {
    let code = value.get("code").and_then(Value::as_str);
    if code == Some("precondition_failed") {
        closed(value, &["outcome", "code", "failures"], &[])?;
        let failures = value["failures"]
            .as_array()
            .filter(|f| !f.is_empty())
            .ok_or(BAD)?;
        for failure in failures {
            closed(failure, &["conditionId", "reason", "rule"], &[])?;
            let rule = string(failure, "rule")?;
            if string(failure, "conditionId")?.is_empty()
                || string(failure, "reason")?.is_empty()
                || ![
                    "object_exists",
                    "key_absent",
                    "property_equals",
                    "relationship_absent",
                    "relationship_count",
                ]
                .contains(&rule)
            {
                return Err(BAD);
            }
        }
        return Ok(GroupResult::Failed(Failure::Precondition));
    }
    let object = value.as_object().ok_or(BAD)?;
    let keys: std::collections::BTreeSet<&str> = object.keys().map(String::as_str).collect();
    fn with<'a>(extra: &[&'a str]) -> std::collections::BTreeSet<&'a str> {
        ["outcome", "code", "nativeState"]
            .iter()
            .chain(extra)
            .copied()
            .collect()
    }
    let base = with(&[]);
    if keys != base
        && keys != with(&["operationIndex"])
        && keys != with(&["phase", "rule", "entity", "relationship"])
    {
        return Err(Malformed("Exact native group failure required"));
    }
    let code = code.ok_or(BAD)?;
    let native = match code {
        "invalid_input" => "22023",
        "key_conflict" => "23505",
        "request_conflict" => "P1001",
        "expected_version" => "P1003",
        "not_found" => "P1004",
        "dependencies" => "P1005",
        "unauthorized_person" => "P1403",
        "multiplicity" => "P1405",
        _ => return Err(BAD),
    };
    if string(value, "nativeState")? != native {
        return Err(Malformed("Original native group failure mapping required"));
    }
    if code == "multiplicity" {
        if keys != with(&["phase", "rule", "entity", "relationship"])
            || value["phase"] != "final_state"
            || ![
                "relationship.source_min",
                "relationship.source_max",
                "relationship.target_min",
                "relationship.target_max",
            ]
            .contains(&string(value, "rule")?)
        {
            return Err(Malformed(
                "Exact final-state multiplicity diagnostic required",
            ));
        }
        let entity = &value["entity"];
        let identity_field = match entity.get("kind").and_then(Value::as_str) {
            Some("new_object") => "creationOperationIndex",
            Some("object") => "id",
            _ => return Err(BAD),
        };
        closed(entity, &["kind", identity_field, "typeId"], &[])?;
        for name in [identity_field, "typeId"] {
            if !canonical_decimal(string(entity, name)?) {
                return Err(BAD);
            }
        }
        let number = |t: &str| t.parse::<u128>().unwrap_or(u128::MAX);
        if number(string(entity, "typeId")?) < 1
            || (identity_field == "creationOperationIndex"
                && number(string(entity, identity_field)?) > 1023)
        {
            return Err(BAD);
        }
        let relationship = closed(
            &value["relationship"],
            &["documentId", "moduleId", "relationshipId"],
            &[],
        )?;
        if relationship
            .values()
            .any(|v| v.as_str().is_none_or(str::is_empty))
        {
            return Err(BAD);
        }
    } else if object.contains_key("phase") || object.contains_key("rule") {
        return Err(BAD);
    }
    let mut index = None;
    if let Some(operation_index) = object.get("operationIndex") {
        let text = operation_index
            .as_str()
            .filter(|t| canonical_decimal(t))
            .ok_or(BAD)?;
        let n: u32 = text.parse().map_err(|_| BAD)?;
        if n > 1023 {
            return Err(BAD);
        }
        index = Some(n);
    }
    Ok(GroupResult::Failed(match code {
        "invalid_input" if index.is_none() => Failure::InvalidInput {
            diagnostic: raw.to_vec(),
        },
        "unauthorized_person" => Failure::Unauthorized,
        "request_conflict" => {
            if !request_present {
                return Err(BAD);
            }
            Failure::RequestConflict
        }
        other => Failure::Operation {
            index,
            code: other.to_string(),
        },
    }))
}

fn success(value: &Value, request_present: bool) -> Result<GroupResult, Malformed> {
    match value.get("disposition").and_then(Value::as_str) {
        Some("applied") => {
            closed(
                value,
                &[
                    "outcome",
                    "disposition",
                    "durability",
                    "semantic",
                    "receiptToken",
                    "attemptId",
                ],
                &[],
            )?;
            if value["durability"] != "pending"
                || !string(value, "attemptId").is_ok_and(canonical_uuid)
            {
                return Err(Malformed("Original pending group attempt required"));
            }
            let semantic = semantic(&value["semantic"])?;
            let token = if request_present {
                let token = string(value, "receiptToken")?;
                decode_receipt_position(token)?;
                Some(token.to_string())
            } else {
                if !value["receiptToken"].is_null() {
                    return Err(BAD);
                }
                None
            };
            Ok(GroupResult::Success(Success {
                replayed: false,
                committed: false,
                semantic,
                receipt_token: token,
            }))
        }
        Some("replayed") => {
            closed(
                value,
                &[
                    "outcome",
                    "disposition",
                    "durability",
                    "semantic",
                    "receiptToken",
                    "observationBase64",
                    "observationSha256",
                ],
                &["attemptId"],
            )?;
            if let Some(attempt) = value.get("attemptId") {
                if !attempt.as_str().is_some_and(canonical_uuid) {
                    return Err(BAD);
                }
            }
            let durability = string(value, "durability")?;
            if !request_present || !["pending", "committed"].contains(&durability) {
                return Err(Malformed("Original request replay durability required"));
            }
            let token = string(value, "receiptToken")?;
            let semantic = semantic(&value["semantic"])?;
            check_receipt_observation(
                string(value, "observationBase64")?,
                string(value, "observationSha256")?,
                token,
                durability == "pending",
            )?;
            Ok(GroupResult::Success(Success {
                replayed: true,
                committed: durability == "committed",
                semantic,
                receipt_token: Some(token.to_string()),
            }))
        }
        _ => Err(BAD),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn identity(id: &str) -> Value {
        json!({"id": id, "typeId": "4", "definitionPin": "pin", "owner": {"documentId": "adoc", "moduleId": "m"}})
    }

    pub(crate) fn event(xid: &str) -> Value {
        json!({"sourceEpoch": "7", "historyProfile": "truss-native-owned-create/0.1", "xid": xid, "seq": "1"})
    }

    pub(crate) fn pin() -> Value {
        json!({"identity": "p", "version": "0.1", "sha256": "f".repeat(64)})
    }

    pub(crate) fn semantic_json() -> Value {
        json!({"interfaceVersion": "truss-group-result/0.1.0", "executedCatalogRevision": "2", "layoutProfile": pin(), "mutationProfile": pin(),
               "results": [
                 {"operation": "create_object", "outcome": "created", "identity": identity("10"), "version": "1", "events": [event("8123")], "alias": "graph-0"},
                 {"operation": "update_object", "outcome": "changed", "identity": identity("11"), "version": "2", "events": [event("8123")]},
                 {"operation": "update_object", "outcome": "unchanged", "identity": identity("12"), "version": "3", "events": []},
                 {"operation": "delete_object", "outcome": "deleted", "identity": identity("13"), "deletionVersion": "4",
                  "deleted": [{"identity": identity("13"), "deletionVersion": "4"}], "events": [event("8123")]}],
               "aliases": [{"alias": "graph-0", "identity": identity("10")}]})
    }

    pub(crate) fn token(row: &str, xid: &str, epoch: &str) -> String {
        let ordered = format!(
            "{{\"interfaceVersion\":\"truss-receipt-position/0.1.0\",\"positionProfile\":{{\"identity\":\"pp\",\"version\":\"1\",\"sha256\":\"{}\"}},\"installationId\":\"inst\",\"sourceEpoch\":\"{epoch}\",\"receiptStorageRowId\":\"{row}\",\"writerXid\":\"{xid}\"}}",
            "a".repeat(64)
        );
        URL_SAFE_NO_PAD.encode(ordered)
    }

    fn decode_value(v: &Value, present: bool) -> Result<GroupResult, Malformed> {
        decode_group_result_bytes(v.to_string().as_bytes(), present)
    }

    pub(crate) fn applied(token_value: Value) -> Value {
        json!({"outcome": "success", "disposition": "applied", "durability": "pending", "semantic": semantic_json(),
               "receiptToken": token_value, "attemptId": "0f8fad5b-d9cb-469f-a165-70867728950e"})
    }

    #[test]
    fn applied_with_and_without_request() {
        let GroupResult::Success(s) = decode_value(&applied(Value::Null), false).unwrap() else {
            panic!()
        };
        assert!(!s.replayed && s.receipt_token.is_none());
        assert_eq!(s.semantic.results.len(), 4);
        assert_eq!(s.semantic.results[3].outcome, Outcome::Deleted);
        assert_eq!(s.semantic.results[3].version, "4");
        assert_eq!(s.semantic.results[0].events[0].xid, "8123");
        let t = token("5", "8123", "7");
        let GroupResult::Success(s) = decode_value(&applied(json!(t)), true).unwrap() else {
            panic!()
        };
        assert_eq!(s.receipt_token.as_deref(), Some(t.as_str()));
        // Token rules.
        assert!(decode_value(&applied(Value::Null), true).is_err());
        assert!(decode_value(&applied(json!(t)), false).is_err());
        assert!(decode_value(&applied(json!("!!")), true).is_err());
    }

    #[test]
    fn applied_rejections() {
        let mutate = |f: &dyn Fn(&mut Value), present: bool| {
            let mut v = applied(Value::Null);
            f(&mut v);
            decode_value(&v, present).is_err()
        };
        assert!(mutate(&|v| v["durability"] = json!("committed"), false));
        assert!(mutate(
            &|v| v["attemptId"] = json!("0F8FAD5B-D9CB-469F-A165-70867728950E"),
            false
        ));
        assert!(mutate(&|v| v["attemptId"] = json!("nope"), false));
        assert!(mutate(
            &|v| {
                v.as_object_mut().unwrap().remove("attemptId");
            },
            false
        ));
        assert!(mutate(&|v| v["extra"] = json!(1), false));
        assert!(mutate(
            &|v| v["semantic"]["interfaceVersion"] = json!("x"),
            false
        ));
        assert!(mutate(&|v| v["semantic"]["extra"] = json!(1), false));
        assert!(mutate(&|v| v["semantic"]["results"] = json!([]), false));
        assert!(mutate(
            &|v| v["semantic"]["results"][0]["events"] = json!([]),
            false
        )); // created needs events
        assert!(mutate(
            &|v| v["semantic"]["results"][2]["events"] = json!([event("1")]),
            false
        )); // unchanged has none
        assert!(mutate(
            &|v| v["semantic"]["results"][0]["operation"] = json!("update_object"),
            false
        ));
        assert!(mutate(
            &|v| v["semantic"]["results"][3]["deleted"] = json!([{"identity": identity("1")}]),
            false
        ));
        assert!(mutate(
            &|v| v["semantic"]["results"][0]["alias"] = json!(5),
            false
        ));
        assert!(mutate(
            &|v| v["semantic"]["results"][1]["version"] = json!(2),
            false
        ));
        assert!(mutate(
            &|v| v["semantic"]["layoutProfile"]["x"] = json!("y"),
            false
        ));
        assert!(mutate(&|v| v["outcome"] = json!("other"), false));
        assert!(mutate(&|v| v["disposition"] = json!("other"), false));
    }

    #[test]
    fn numbers_and_duplicates_are_refused() {
        assert!(decode_group_result_bytes(
            br#"{"outcome":"unavailable","reason":"resource","n":1}"#,
            false
        )
        .is_err());
        assert!(decode_group_result_bytes(
            br#"{"outcome":"unavailable","reason":"resource","reason":"profile"}"#,
            false
        )
        .is_err());
        let mut v = applied(Value::Null);
        v["semantic"]["results"][0]["version"] = json!(1);
        assert!(decode_value(&v, false).is_err());
        assert!(decode_group_result_bytes(&vec![b' '; 18_500_001], false).is_err());
    }

    #[test]
    fn unavailable_reasons() {
        for reason in ["profile", "observation", "resource"] {
            assert_eq!(
                decode_value(&json!({"outcome": "unavailable", "reason": reason}), false).unwrap(),
                GroupResult::Unavailable(reason.into())
            );
        }
        for reason in ["receipt", "receipt_expired", "request_not_observed"] {
            assert!(
                decode_value(&json!({"outcome": "unavailable", "reason": reason}), false).is_err()
            );
            assert!(
                decode_value(&json!({"outcome": "unavailable", "reason": reason}), true).is_ok()
            );
        }
        assert!(decode_value(&json!({"outcome": "unavailable", "reason": "weird"}), true).is_err());
        assert!(decode_value(
            &json!({"outcome": "unavailable", "reason": "profile", "x": "y"}),
            true
        )
        .is_err());
        assert!(decode_value(&json!({"outcome": "unavailable"}), true).is_err());
    }

    #[test]
    fn failures() {
        let f = |code: &str, state: &str| json!({"outcome": "failed", "code": code, "nativeState": state});
        assert_eq!(
            decode_value(&f("unauthorized_person", "P1403"), false).unwrap(),
            GroupResult::Failed(Failure::Unauthorized)
        );
        assert_eq!(
            decode_value(&f("request_conflict", "P1001"), true).unwrap(),
            GroupResult::Failed(Failure::RequestConflict)
        );
        assert!(decode_value(&f("request_conflict", "P1001"), false).is_err());
        assert!(decode_value(&f("key_conflict", "P1001"), false).is_err()); // wrong native state
        assert!(decode_value(&f("surprise", "22023"), false).is_err());
        let GroupResult::Failed(Failure::InvalidInput { diagnostic }) =
            decode_value(&f("invalid_input", "22023"), false).unwrap()
        else {
            panic!()
        };
        assert!(diagnostic.starts_with(b"{"));
        for (code, state) in [
            ("key_conflict", "23505"),
            ("expected_version", "P1003"),
            ("not_found", "P1004"),
            ("dependencies", "P1005"),
            ("invalid_input", "22023"),
        ] {
            let mut v = f(code, state);
            v["operationIndex"] = json!("1023");
            assert_eq!(
                decode_value(&v, false).unwrap(),
                GroupResult::Failed(Failure::Operation {
                    index: Some(1023),
                    code: code.into()
                })
            );
            for bad in [json!("1024"), json!("01"), json!(5), json!("-1")] {
                v["operationIndex"] = bad;
                assert!(decode_value(&v, false).is_err());
            }
        }
        // phase and rule only with multiplicity.
        let mut v = f("not_found", "P1004");
        v["phase"] = json!("final_state");
        assert!(decode_value(&v, false).is_err());

        let mult = json!({"outcome": "failed", "code": "multiplicity", "nativeState": "P1405", "phase": "final_state", "rule": "relationship.source_min",
            "entity": {"kind": "new_object", "creationOperationIndex": "3", "typeId": "4"},
            "relationship": {"documentId": "adoc", "moduleId": "m", "relationshipId": "Knows"}});
        assert_eq!(
            decode_value(&mult, false).unwrap(),
            GroupResult::Failed(Failure::Operation {
                index: None,
                code: "multiplicity".into()
            })
        );
        let object_entity =
            |m: &mut Value| m["entity"] = json!({"kind": "object", "id": "9", "typeId": "4"});
        let mut m = mult.clone();
        object_entity(&mut m);
        assert!(decode_value(&m, false).is_ok());
        for mutate in [
            (|m: &mut Value| {
                m.as_object_mut().unwrap().remove("phase");
            }) as fn(&mut Value),
            |m| m["phase"] = json!("other"),
            |m| m["rule"] = json!("relationship.middle_min"),
            |m| m["entity"]["typeId"] = json!("0"),
            |m| m["entity"]["creationOperationIndex"] = json!("1024"),
            |m| m["entity"]["kind"] = json!("thing"),
            |m| m["entity"]["extra"] = json!("x"),
            |m| m["entity"]["typeId"] = json!(4),
            |m| m["relationship"]["moduleId"] = json!(""),
            |m| m["relationship"] = json!({"documentId": "a"}),
            |m| m["operationIndex"] = json!("1"),
        ] {
            let mut m = mult.clone();
            mutate(&mut m);
            assert!(decode_value(&m, false).is_err(), "{m}");
        }

        let pre = json!({"outcome": "failed", "code": "precondition_failed",
            "failures": [{"conditionId": "c", "reason": "r", "rule": "key_absent"}]});
        assert_eq!(
            decode_value(&pre, false).unwrap(),
            GroupResult::Failed(Failure::Precondition)
        );
        for bad in [
            json!([]),
            json!([{"conditionId": "", "reason": "r", "rule": "key_absent"}]),
            json!([{"conditionId": "c", "reason": "r", "rule": "other"}]),
            json!([{"conditionId": "c", "reason": "r"}]),
        ] {
            let mut p = pre.clone();
            p["failures"] = bad;
            assert!(decode_value(&p, false).is_err());
        }
    }

    #[test]
    fn receipt_position_canonicality() {
        let ok = token("5", "8123", "7");
        let locator = decode_receipt_position(&ok).unwrap();
        assert_eq!(
            (
                locator.receipt_storage_row_id.as_str(),
                locator.writer_xid.as_str(),
                locator.source_epoch.as_str()
            ),
            ("5", "8123", "7")
        );
        assert!(decode_receipt_position(&token("5", "0", "7")).is_ok()); // xid may be zero
        assert!(decode_receipt_position(&token("0", "1", "7")).is_err()); // row id positive
        assert!(decode_receipt_position(&token("05", "1", "7")).is_err());
        assert!(decode_receipt_position(&token("9223372036854775808", "1", "7")).is_err());
        assert!(decode_receipt_position(&token("1", "18446744073709551616", "7")).is_err());
        assert!(decode_receipt_position(&token("1", "18446744073709551615", "7")).is_ok());
        assert!(decode_receipt_position("").is_err());
        assert!(decode_receipt_position(&format!("{ok}=")).is_err());
        assert!(decode_receipt_position(&"A".repeat(16385)).is_err());
        // Sorted-key bytes are not the declared order.
        let sorted = json!({"installationId": "inst", "interfaceVersion": "truss-receipt-position/0.1.0", "positionProfile": {"identity": "pp", "sha256": "a".repeat(64), "version": "1"},
                            "receiptStorageRowId": "5", "sourceEpoch": "7", "writerXid": "1"});
        assert!(decode_receipt_position(&URL_SAFE_NO_PAD.encode(sorted.to_string())).is_err());
        // Extra whitespace and a number token.
        let spaced = String::from_utf8(URL_SAFE_NO_PAD.decode(&ok).unwrap())
            .unwrap()
            .replace(',', ", ");
        assert!(decode_receipt_position(&URL_SAFE_NO_PAD.encode(spaced)).is_err());
        let numeric = String::from_utf8(URL_SAFE_NO_PAD.decode(&ok).unwrap())
            .unwrap()
            .replace("\"5\"", "5");
        assert!(decode_receipt_position(&URL_SAFE_NO_PAD.encode(numeric)).is_err());
        // Non-canonical base64 (trailing bits) is refused.
        let mut noncanonical = ok.clone();
        let last = noncanonical.pop().unwrap();
        noncanonical.push(if last == 'A' { 'B' } else { 'A' });
        assert!(decode_receipt_position(&noncanonical).is_err());
    }

    fn observation(
        token_epoch: &str,
        observing: &str,
        original: &str,
        storage: &str,
        basis: &str,
    ) -> (String, String) {
        let v = json!({"profile": "truss-native-create-replay-observation/0.1", "sourceEpoch": token_epoch, "observingXid": observing,
            "originalWriterXid": original, "receiptStorageId": storage, "receiptGeneration": "0", "receiptSha256": "b".repeat(64),
            "actorOid": "16385", "actor": "alice", "scopeIdentity": "scope", "releaseId": "rel", "releaseSha256": "c".repeat(64), "basis": basis});
        let bytes = v.to_string().into_bytes();
        (STANDARD.encode(&bytes), weft_core::json::sha256(&bytes))
    }

    fn replayed(durability: &str, observation_pair: (String, String), token_value: &str) -> Value {
        json!({"outcome": "success", "disposition": "replayed", "durability": durability, "semantic": semantic_json(), "receiptToken": token_value,
               "observationBase64": observation_pair.0, "observationSha256": observation_pair.1})
    }

    #[test]
    fn replay_observation_correspondence() {
        let t = token("5", "8123", "7");
        let same = replayed(
            "pending",
            observation("7", "8123", "8123", "5", "same_transaction"),
            &t,
        );
        let GroupResult::Success(s) = decode_value(&same, true).unwrap() else {
            panic!()
        };
        assert!(s.replayed && !s.committed);
        let committed = replayed(
            "committed",
            observation("7", "9000", "8123", "5", "committed_receipt"),
            &t,
        );
        let GroupResult::Success(s) = decode_value(&committed, true).unwrap() else {
            panic!()
        };
        assert!(s.committed);
        assert!(decode_value(&same, false).is_err()); // replay needs a request
                                                      // Violations.
        for bad in [
            replayed(
                "committed",
                observation("7", "8123", "8123", "5", "committed_receipt"),
                &t,
            ), // same xid but committed
            replayed(
                "pending",
                observation("7", "9000", "8123", "5", "same_transaction"),
                &t,
            ), // different xid but pending
            replayed(
                "pending",
                observation("7", "8123", "8123", "5", "committed_receipt"),
                &t,
            ), // wrong basis
            replayed(
                "pending",
                observation("8", "8123", "8123", "5", "same_transaction"),
                &t,
            ), // epoch differs from token
            replayed(
                "pending",
                observation("7", "8123", "8123", "6", "same_transaction"),
                &t,
            ), // storage id differs
            replayed(
                "pending",
                observation("7", "8123", "8124", "5", "same_transaction"),
                &t,
            ), // original xid differs
            replayed(
                "other",
                observation("7", "8123", "8123", "5", "same_transaction"),
                &t,
            ),
            replayed("pending", ("!!".into(), "0".repeat(64)), &t),
            replayed(
                "pending",
                observation("7", "8123", "8123", "5", "same_transaction"),
                "bad",
            ),
        ] {
            assert!(decode_value(&bad, true).is_err(), "{bad}");
        }
        let mut wrong_digest = same.clone();
        wrong_digest["observationSha256"] = json!("0".repeat(64));
        assert!(decode_value(&wrong_digest, true).is_err());
        let mut with_attempt = same.clone();
        with_attempt["attemptId"] = json!("0f8fad5b-d9cb-469f-a165-70867728950e");
        assert!(decode_value(&with_attempt, true).is_ok());
        with_attempt["attemptId"] = json!("x");
        assert!(decode_value(&with_attempt, true).is_err());
        // Observation field rules.
        let tweak = |f: &dyn Fn(&mut Value)| {
            let mut v: Value = serde_json::from_slice(
                &STANDARD
                    .decode(observation("7", "8123", "8123", "5", "same_transaction").0)
                    .unwrap(),
            )
            .unwrap();
            f(&mut v);
            let bytes = v.to_string().into_bytes();
            let r = replayed(
                "pending",
                (STANDARD.encode(&bytes), weft_core::json::sha256(&bytes)),
                &t,
            );
            decode_value(&r, true).is_err()
        };
        assert!(tweak(&|v| v["profile"] = json!("other")));
        assert!(tweak(&|v| v["actorOid"] = json!("4294967296")));
        assert!(tweak(&|v| v["actorOid"] = json!("0")));
        assert!(tweak(&|v| v["receiptSha256"] = json!("B".repeat(64))));
        assert!(tweak(&|v| v["receiptGeneration"] = json!("01")));
        assert!(tweak(&|v| v["actor"] = json!("")));
        assert!(tweak(&|v| v["extra"] = json!("x")));
        assert!(tweak(&|v| {
            v.as_object_mut().unwrap().remove("basis");
        }));
        assert!(tweak(
            &|v| v["originalWriterXid"] = json!("18446744073709551616")
        ));
    }
}
