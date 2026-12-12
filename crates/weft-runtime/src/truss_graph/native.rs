// SPDX-License-Identifier: MIT OR Apache-2.0
//! Decoders for installed-routine payloads (CONTRACT-020 sections 3.3, 5, 6).
//!
//! A cell is base64 text (PostgreSQL inserts a newline every 76 characters);
//! its bytes are UTF-8 JSON. Every decoder is strict about the members the
//! Python reference reads and ignores the rest. A failure is `Malformed`, which
//! the operation reports as `error`/`execution_obligation`.

use super::release::Release;
use super::values::{decode_flat_cell, parse_decimal, Malformed};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

const BAD: Malformed = Malformed("Invalid native result");

/// Strict standard base64 after removing the newlines PostgreSQL inserts.
pub fn decode_base64(cell: &str) -> Result<Vec<u8>, Malformed> {
    let compact: String = cell.chars().filter(|c| *c != '\n').collect();
    STANDARD.decode(compact).map_err(|_| BAD)
}

/// Base64 cell to a bounded, duplicate-free JSON value.
pub fn payload_json(cell: &str, max_bytes: usize) -> Result<Value, Malformed> {
    let bytes = decode_base64(cell)?;
    if bytes.len() > max_bytes {
        return Err(BAD);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| BAD)?;
    weft_core::json::checked_json_bounded(text, max_bytes, 128, max_bytes).map_err(|_| BAD)
}

fn text<'a>(object: &'a Value, name: &str) -> Result<&'a str, Malformed> {
    object.get(name).and_then(Value::as_str).ok_or(BAD)
}

/// A canonical decimal string, returned as is.
fn decimal<'a>(object: &'a Value, name: &str) -> Result<&'a str, Malformed> {
    let value = text(object, name)?;
    parse_decimal(value).ok_or(BAD)?;
    Ok(value)
}

/// R3 and R4: the definition pin. A successful non-NULL payload that is
/// malformed or lacks a required member is an execution obligation.
pub fn decode_pin(cell: &str, relationship: bool) -> Result<String, Malformed> {
    let value = payload_json(cell, 1 << 20)?;
    let owner = value.get("owner").ok_or(BAD)?;
    owner.get("documentId").and_then(Value::as_str).ok_or(BAD)?;
    owner.get("moduleId").and_then(Value::as_str).ok_or(BAD)?;
    value.get("authoredIdentity").ok_or(BAD)?;
    value
        .get(if relationship {
            "relationshipId"
        } else {
            "typeId"
        })
        .ok_or(BAD)?;
    value
        .get("definitionPin")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or(BAD)
}

/// A typed identity (`TypedIdentity`), with the owner as `{document_id, module_id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub id: String,
    pub type_id: String,
    pub definition_pin: String,
    pub owner_document: String,
    pub owner_module: String,
}

impl Identity {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "type_id": self.type_id, "definition_pin": self.definition_pin,
               "owner": {"document_id": self.owner_document, "module_id": self.owner_module}})
    }

    /// `_identity`: `{id, typeId, definitionPin, owner:{documentId, moduleId}}`.
    pub fn from_native(value: &Value) -> Result<Identity, Malformed> {
        let owner = value.get("owner").ok_or(BAD)?;
        Ok(Identity {
            id: text(value, "id")?.to_string(),
            type_id: text(value, "typeId")?.to_string(),
            definition_pin: text(value, "definitionPin")?.to_string(),
            owner_document: text(owner, "documentId")?.to_string(),
            owner_module: text(owner, "moduleId")?.to_string(),
        })
    }
}

/// An object found by key lookup (R2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundObject {
    pub identity: Identity,
    /// `[name, exact cell]` in the routine's order.
    pub values: Vec<(String, Value)>,
    pub version: String,
    pub catalog_revision: String,
}

/// `_object_result` then `_read`: `None` for SQL NULL (not found).
pub fn decode_lookup(
    cell: Option<&str>,
    release: &Release,
) -> Result<Option<FoundObject>, Malformed> {
    let Some(cell) = cell else { return Ok(None) };
    let basis = payload_json(cell, 1 << 21)?;
    let profile = text(&basis, "profile")?;
    if profile != "truss-python-scalar-object/0.4" && profile != "truss-python-logical-object/0.1" {
        return Err(Malformed("Exact selected object read profile required"));
    }
    if text(&basis, "releaseId")? != release.id || text(&basis, "releaseSha256")? != release.sha256
    {
        return Err(Malformed("Exact selected installed runtime required"));
    }
    if profile == "truss-python-logical-object/0.1" {
        Identity::from_native(basis.get("root").ok_or(BAD)?)?;
    }
    for name in ["recordId", "createdAt", "updatedAt"] {
        text(&basis, name)?;
    }
    decimal(&basis, "recordRevision")?;
    let owner_document = text(&basis, "documentId")?.to_string();
    let owner_module = text(&basis, "moduleId")?.to_string();
    let pairs = |name: &str| -> Result<Vec<(String, Value)>, Malformed> {
        basis
            .get(name)
            .and_then(Value::as_array)
            .ok_or(BAD)?
            .iter()
            .map(|pair| {
                let pair = pair.as_array().filter(|p| p.len() == 2).ok_or(BAD)?;
                Ok((
                    pair[0].as_str().ok_or(BAD)?.to_string(),
                    decode_flat_cell(&pair[1])?,
                ))
            })
            .collect()
    };
    let values = pairs("values")?;
    pairs("retained")?;
    Ok(Some(FoundObject {
        identity: Identity {
            id: decimal(&basis, "id")?.to_string(),
            type_id: decimal(&basis, "typeId")?.to_string(),
            definition_pin: text(&basis, "definitionPin")?.to_string(),
            owner_document,
            owner_module,
        },
        values,
        version: decimal(&basis, "version")?.to_string(),
        catalog_revision: decimal(&basis, "catalogRevision")?.to_string(),
    }))
}

/// One endpoint or the association object of an edge row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowEntity {
    pub id: String,
    pub type_id: i64,
    /// The routine's props map, decoded lazily by the projection.
    pub props: serde_json::Map<String, Value>,
    pub version: Option<String>,
}

/// An edge row (`runtime_graph_edge_row`, section 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeRow {
    pub rel_type_id: String,
    pub relationship_id: String,
    pub document_id: String,
    pub module_id: String,
    pub edge_id: String,
    pub edge_version: String,
    pub key: String,
    pub object: RowEntity,
    pub source: RowEntity,
    pub target: RowEntity,
}

fn entity(row: &Value, name: &str, versioned: bool) -> Result<RowEntity, Malformed> {
    let value = row.get(name).ok_or(BAD)?;
    Ok(RowEntity {
        id: decimal(value, "id")?.to_string(),
        type_id: decimal(value, "typeId")?.parse().map_err(|_| BAD)?,
        props: value
            .get("props")
            .and_then(Value::as_object)
            .ok_or(BAD)?
            .clone(),
        version: if versioned {
            Some(decimal(value, "version")?.to_string())
        } else {
            None
        },
    })
}

pub fn decode_edge_row_value(row: &Value) -> Result<EdgeRow, Malformed> {
    Ok(EdgeRow {
        rel_type_id: decimal(row, "relTypeId")?.to_string(),
        relationship_id: text(row, "relationshipId")?.to_string(),
        document_id: text(row, "documentId")?.to_string(),
        module_id: text(row, "moduleId")?.to_string(),
        edge_id: decimal(row, "edgeId")?.to_string(),
        edge_version: decimal(row, "edgeVersion")?.to_string(),
        key: text(row, "key")?.to_string(),
        object: entity(row, "object", true)?,
        source: entity(row, "source", false)?,
        target: entity(row, "target", false)?,
    })
}

/// R6: `None` for SQL NULL.
pub fn decode_edge_row(cell: Option<&str>) -> Result<Option<EdgeRow>, Malformed> {
    match cell {
        None => Ok(None),
        Some(cell) => decode_edge_row_value(&payload_json(cell, 1 << 24)?).map(Some),
    }
}

/// R7: `{"edges":[row…],"more":bool}`.
pub fn decode_incident(cell: &str) -> Result<(Vec<EdgeRow>, bool), Malformed> {
    let page = payload_json(cell, 1 << 24)?;
    let more = page.get("more").and_then(Value::as_bool).ok_or(BAD)?;
    let rows = page.get("edges").and_then(Value::as_array).ok_or(BAD)?;
    Ok((
        rows.iter()
            .map(decode_edge_row_value)
            .collect::<Result<_, _>>()?,
        more,
    ))
}

/// A `{identity, version, sha256}` profile pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePin {
    pub identity: String,
    pub version: String,
    pub sha256: String,
}

impl ProfilePin {
    /// `ProfilePin(**value)`: exactly the three string members.
    pub fn from_native(value: &Value) -> Result<ProfilePin, Malformed> {
        let object = value.as_object().filter(|o| o.len() == 3).ok_or(BAD)?;
        let get = |n: &str| {
            object
                .get(n)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or(BAD)
        };
        Ok(ProfilePin {
            identity: get("identity")?,
            version: get("version")?,
            sha256: get("sha256")?,
        })
    }

    pub fn to_json(&self) -> Value {
        json!({"identity": self.identity, "version": self.version, "sha256": self.sha256})
    }
}

/// R11 group context (`_runtime_context`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupContext {
    pub layout_profile: ProfilePin,
    pub mutation_profile: ProfilePin,
    pub value_profile: ProfilePin,
    pub request_fingerprint_profile: ProfilePin,
    pub authorized_scope_identity: String,
    pub source_epoch: String,
    pub history_profile: String,
}

pub fn decode_group_context(cell: &str) -> Result<GroupContext, Malformed> {
    let value = payload_json(cell, 1 << 20)?;
    let pin = |name: &str| ProfilePin::from_native(value.get(name).ok_or(BAD)?);
    Ok(GroupContext {
        layout_profile: pin("layoutProfile")?,
        mutation_profile: pin("mutationProfile")?,
        value_profile: pin("valueProfile")?,
        request_fingerprint_profile: pin("requestFingerprintProfile")?,
        authorized_scope_identity: text(&value, "authorizedScopeIdentity")?.to_string(),
        source_epoch: text(&value, "sourceEpoch")?.to_string(),
        history_profile: text(&value, "historyProfile")?.to_string(),
    })
}

/// R5 original request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OriginalRequest {
    Expired,
    Found {
        input: String,
        request: String,
        documents: String,
    },
}

pub fn decode_original_request(cell: Option<&str>) -> Result<Option<OriginalRequest>, Malformed> {
    let Some(cell) = cell else { return Ok(None) };
    let value = payload_json(cell, 1 << 24)?;
    match text(&value, "outcome")? {
        "expired" => Ok(Some(OriginalRequest::Expired)),
        "found" => Ok(Some(OriginalRequest::Found {
            input: text(&value, "inputBase64")?.to_string(),
            request: text(&value, "requestBase64")?.to_string(),
            documents: text(&value, "documentsBase64")?.to_string(),
        })),
        _ => Err(BAD),
    }
}

/// One retained history event (R10 and R14 share the shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEvent {
    pub content: Vec<u8>,
    pub writer_xid: u64,
    pub seq: u64,
    pub version: String,
}

fn history_event(value: &Value) -> Result<HistoryEvent, Malformed> {
    let content = decode_base64(text(value, "contentBase64")?)?;
    if weft_core::json::sha256(&content) != text(value, "sha256")? {
        return Err(Malformed("Exact retained history content required"));
    }
    Ok(HistoryEvent {
        content,
        writer_xid: decimal(value, "writerXid")?.parse().map_err(|_| BAD)?,
        seq: decimal(value, "seq")?.parse().map_err(|_| BAD)?,
        version: decimal(value, "version")?.to_string(),
    })
}

/// R14 entity events: all events of one entity, sorted by (writerXid, seq).
pub fn decode_entity_events(cell: &str) -> Result<Vec<HistoryEvent>, Malformed> {
    let value = payload_json(cell, 1 << 25)?;
    if text(&value, "outcome")? != "events" {
        return Err(BAD);
    }
    decimal(&value, "safeWatermarkXid")?;
    let mut events: Vec<HistoryEvent> = value
        .get("events")
        .and_then(Value::as_array)
        .ok_or(BAD)?
        .iter()
        .map(history_event)
        .collect::<Result<_, _>>()?;
    events.sort_by_key(|e| (e.writer_xid, e.seq));
    Ok(events)
}

/// One fact of a feed transaction (R8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedFact {
    pub seq: String,
    pub at: String,
    pub kind: String,
    pub type_id: String,
    pub id: String,
    pub version: String,
    pub event_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedTransaction {
    pub writer_xid: String,
    pub position: String,
    pub facts: Vec<FeedFact>,
}

/// R8: `{"transactions":[…],"next":…}`; `next` is a position or null.
pub fn decode_feed_page(cell: &str) -> Result<(Vec<FeedTransaction>, Value), Malformed> {
    let page = payload_json(cell, 1 << 25)?;
    let next = page.get("next").cloned().ok_or(BAD)?;
    if !matches!(next, Value::Null | Value::String(_)) {
        return Err(BAD);
    }
    let mut transactions = Vec::new();
    for transaction in page
        .get("transactions")
        .and_then(Value::as_array)
        .ok_or(BAD)?
    {
        let mut facts = Vec::new();
        for fact in transaction
            .get("facts")
            .and_then(Value::as_array)
            .ok_or(BAD)?
        {
            facts.push(FeedFact {
                seq: decimal(fact, "seq")?.to_string(),
                at: text(fact, "at")?.to_string(),
                kind: text(fact, "kind")?.to_string(),
                type_id: decimal(fact, "typeId")?.to_string(),
                id: decimal(fact, "id")?.to_string(),
                version: decimal(fact, "version")?.to_string(),
                event_base64: text(fact, "eventBase64")?.to_string(),
            });
        }
        transactions.push(FeedTransaction {
            writer_xid: decimal(transaction, "writerXid")?.to_string(),
            position: text(transaction, "position")?.to_string(),
            facts,
        });
    }
    Ok((transactions, next))
}

#[cfg(test)]
pub(crate) fn b64(value: &Value) -> String {
    STANDARD.encode(value.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::truss_graph::release::test_release_input;

    fn release() -> Release {
        Release::from_input(&test_release_input()).unwrap()
    }

    pub(crate) fn lookup_payload(rel: &Release) -> Value {
        // Shaped like read.sql's `truss-python-scalar-object/0.4` document.
        json!({"profile": "truss-python-scalar-object/0.4", "releaseId": rel.id, "releaseSha256": rel.sha256,
               "documentId": "adoc", "moduleId": "m", "recordId": "Person", "id": "13", "typeId": "4",
               "definitionPin": "pin-person", "version": "3", "catalogRevision": "2", "recordRevision": "5",
               "createdAt": "2026-12-08T00:00:00.000000Z", "updatedAt": "2026-12-08T00:00:01.000000Z",
               "values": [["id", "alice"], ["age", {"kind": "integer", "text": "31"}], ["ok", true], ["nick", null]],
               "retained": [["legacy", "x"]]})
    }

    #[test]
    fn base64_is_strict_and_tolerates_postgresql_newlines() {
        let long = STANDARD.encode(vec![b'a'; 200]);
        let wrapped = format!("{}\n{}\n{}", &long[..76], &long[76..152], &long[152..]);
        assert_eq!(decode_base64(&wrapped).unwrap(), vec![b'a'; 200]);
        for bad in ["AA", "A", "A A=", "AA=\r", "!!!!", "AB==", " AAAA"] {
            assert!(decode_base64(bad).is_err(), "{bad:?}");
        }
        assert_eq!(decode_base64("").unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn lookup_decodes_flat_cells_in_order() {
        let rel = release();
        let found = decode_lookup(Some(&b64(&lookup_payload(&rel))), &rel)
            .unwrap()
            .unwrap();
        assert_eq!(
            found.identity.to_json(),
            json!({"id": "13", "type_id": "4", "definition_pin": "pin-person",
            "owner": {"document_id": "adoc", "module_id": "m"}})
        );
        assert_eq!(found.version, "3");
        assert_eq!(found.catalog_revision, "2");
        assert_eq!(
            found.values[0],
            ("id".to_string(), json!({"kind": "string", "text": "alice"}))
        );
        assert_eq!(found.values[1].1, json!({"kind": "integer", "text": "31"}));
        assert_eq!(found.values[2].1, json!({"kind": "boolean", "value": true}));
        assert_eq!(found.values[3].1, json!({"kind": "null"}));
        assert_eq!(decode_lookup(None, &rel).unwrap(), None);
    }

    #[test]
    fn lookup_rejections() {
        let rel = release();
        let good = lookup_payload(&rel);
        let mutate = |f: &dyn Fn(&mut Value)| {
            let mut v = good.clone();
            f(&mut v);
            decode_lookup(Some(&b64(&v)), &rel).is_err()
        };
        assert!(mutate(
            &|v| v["profile"] = json!("truss-python-temporal-scalar-object/0.1")
        ));
        assert!(mutate(&|v| v["releaseId"] = json!("other")));
        assert!(mutate(&|v| v["releaseSha256"] = json!("0".repeat(64))));
        assert!(mutate(&|v| v["version"] = json!("03")));
        assert!(mutate(&|v| v["version"] = json!(3)));
        assert!(mutate(&|v| {
            v.as_object_mut().unwrap().remove("retained");
        }));
        assert!(mutate(&|v| {
            v.as_object_mut().unwrap().remove("recordRevision");
        }));
        assert!(mutate(&|v| v["values"] = json!([["id", 5]])));
        assert!(mutate(&|v| v["values"] = json!([["id"]])));
        assert!(mutate(&|v| v["values"] = json!([[1, "x"]])));
        assert!(mutate(
            &|v| v["retained"] =
                json!([["k", {"kind": "localTimestamp", "text": "2026-12-08T10:11:12.123456"}]])
        ));
        // The logical profile needs a root identity.
        assert!(mutate(
            &|v| v["profile"] = json!("truss-python-logical-object/0.1")
        ));
        let mut logical = good.clone();
        logical["profile"] = json!("truss-python-logical-object/0.1");
        logical["root"] = json!({"id": "1", "typeId": "2", "definitionPin": "p", "owner": {"documentId": "adoc", "moduleId": "m"}});
        assert!(decode_lookup(Some(&b64(&logical)), &rel).unwrap().is_some());
        assert!(decode_lookup(Some("!!"), &rel).is_err());
        assert!(decode_lookup(Some(&STANDARD.encode("[1")), &rel).is_err());
        assert!(decode_lookup(Some(&STANDARD.encode(r#"{"a":1,"a":2}"#)), &rel).is_err());
    }

    pub(crate) fn edge_row_json(key: &str) -> Value {
        // Shaped like `runtime_graph_edge_row`.
        json!({"relTypeId": "8", "relationshipId": "Knows", "documentId": "adoc", "moduleId": "m",
               "edgeId": "12", "edgeVersion": "1", "key": key,
               "object": {"id": "13", "typeId": "5", "version": "2",
                          "props": {"20": {"kind": "string", "text": key}, "21": {"kind": "decimal", "text": "2.5"}}},
               "source": {"id": "10", "typeId": "4", "props": {"10": {"kind": "string", "text": "alice"}}},
               "target": {"id": "11", "typeId": "4", "props": {"10": {"kind": "string", "text": "bob"}}}})
    }

    #[test]
    fn edge_rows_and_incident_pages() {
        let row = decode_edge_row(Some(&b64(&edge_row_json("e1"))))
            .unwrap()
            .unwrap();
        assert_eq!(
            (
                row.edge_id.as_str(),
                row.edge_version.as_str(),
                row.key.as_str()
            ),
            ("12", "1", "e1")
        );
        assert_eq!(row.object.type_id, 5);
        assert_eq!(row.object.version.as_deref(), Some("2"));
        assert_eq!(row.source.type_id, 4);
        assert_eq!(decode_edge_row(None).unwrap(), None);
        let page = json!({"edges": [edge_row_json("e1"), edge_row_json("e2")], "more": true});
        let (rows, more) = decode_incident(&b64(&page)).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(more);
        let (rows, more) = decode_incident(&b64(&json!({"edges": [], "more": false}))).unwrap();
        assert!(rows.is_empty() && !more);
        for bad in [
            json!({"edges": []}),
            json!({"more": false}),
            json!({"edges": {}, "more": false}),
            json!({"edges": [{}], "more": false}),
            json!({"edges": [], "more": "no"}),
        ] {
            assert!(decode_incident(&b64(&bad)).is_err(), "{bad}");
        }
        for member in [
            "relTypeId",
            "relationshipId",
            "documentId",
            "moduleId",
            "edgeId",
            "edgeVersion",
            "key",
            "object",
            "source",
            "target",
        ] {
            let mut v = edge_row_json("e1");
            v.as_object_mut().unwrap().remove(member);
            assert!(decode_edge_row(Some(&b64(&v))).is_err(), "{member}");
        }
        let mut v = edge_row_json("e1");
        v["object"]["version"] = json!(2);
        assert!(decode_edge_row(Some(&b64(&v))).is_err());
        let mut v = edge_row_json("e1");
        v["source"]["props"] = json!([]);
        assert!(decode_edge_row(Some(&b64(&v))).is_err());
    }

    #[test]
    fn pins_and_context() {
        let pin = json!({"kind": "type", "definitionPin": "pin-x", "typeId": "4", "authoredIdentity": "Person",
                         "owner": {"documentId": "adoc", "moduleId": "m"}});
        assert_eq!(decode_pin(&b64(&pin), false).as_deref(), Ok("pin-x"));
        let rel = json!({"kind": "relationship", "definitionPin": "pin-r", "relationshipId": "8", "authoredIdentity": "Knows",
                         "owner": {"documentId": "adoc", "moduleId": "m"}});
        assert_eq!(decode_pin(&b64(&rel), true).as_deref(), Ok("pin-r"));
        assert!(decode_pin(&b64(&rel), false).is_err());
        assert!(decode_pin(&b64(&json!({"definitionPin": "p"})), false).is_err());
        assert!(decode_pin(
            &b64(&json!({
                "kind": "type",
                "definitionPin": 5,
                "typeId": "4",
                "authoredIdentity": "x",
                "owner": {"documentId": "a", "moduleId": "m"}
            })),
            false
        )
        .is_err());
        assert!(decode_pin("###", false).is_err());

        let prof = |n: &str| json!({"identity": n, "version": "0.1", "sha256": "f".repeat(64)});
        let context = json!({"layoutProfile": prof("l"), "mutationProfile": prof("m"), "valueProfile": prof("v"),
            "requestFingerprintProfile": prof("r"), "authorizedScopeIdentity": "truss-person:inst:16385",
            "catalogRevision": "2", "installationId": "i", "sourceEpoch": "7", "historyProfile": "truss-native-owned-create/0.1"});
        let decoded = decode_group_context(&b64(&context)).unwrap();
        assert_eq!(decoded.authorized_scope_identity, "truss-person:inst:16385");
        assert_eq!(decoded.mutation_profile.identity, "m");
        for member in [
            "layoutProfile",
            "mutationProfile",
            "valueProfile",
            "requestFingerprintProfile",
            "authorizedScopeIdentity",
            "sourceEpoch",
            "historyProfile",
        ] {
            let mut v = context.clone();
            v.as_object_mut().unwrap().remove(member);
            assert!(decode_group_context(&b64(&v)).is_err(), "{member}");
        }
        let mut v = context.clone();
        v["layoutProfile"]["extra"] = json!("x");
        assert!(decode_group_context(&b64(&v)).is_err());
    }

    #[test]
    fn original_request_and_entity_events() {
        assert_eq!(decode_original_request(None).unwrap(), None);
        assert_eq!(
            decode_original_request(Some(&b64(&json!({"outcome": "expired"})))).unwrap(),
            Some(OriginalRequest::Expired)
        );
        let found = json!({"outcome": "found", "inputBase64": "a", "requestBase64": "b", "documentsBase64": "c"});
        assert!(matches!(
            decode_original_request(Some(&b64(&found))).unwrap(),
            Some(OriginalRequest::Found { .. })
        ));
        assert!(decode_original_request(Some(&b64(&json!({"outcome": "other"})))).is_err());

        let event = |xid: &str, seq: &str, body: &str| {
            let content = body.as_bytes();
            json!({"contentBase64": STANDARD.encode(content), "sha256": weft_core::json::sha256(content), "writerXid": xid, "seq": seq, "version": "1"})
        };
        let payload = json!({"outcome": "events", "safeWatermarkXid": "900", "events": [event("20", "1", "{}"), event("10", "2", "{}"), event("10", "1", "{}")]});
        let events = decode_entity_events(&b64(&payload)).unwrap();
        assert_eq!(
            events
                .iter()
                .map(|e| (e.writer_xid, e.seq))
                .collect::<Vec<_>>(),
            [(10, 1), (10, 2), (20, 1)]
        );
        assert!(decode_entity_events(&b64(
            &json!({"outcome": "events", "safeWatermarkXid": "1", "events": []})
        ))
        .unwrap()
        .is_empty());
        let mut tampered = payload.clone();
        tampered["events"][0]["sha256"] = json!("0".repeat(64));
        assert!(decode_entity_events(&b64(&tampered)).is_err());
        let mut bad_xid = payload.clone();
        bad_xid["events"][0]["writerXid"] = json!("01");
        assert!(decode_entity_events(&b64(&bad_xid)).is_err());
        assert!(decode_entity_events(&b64(
            &json!({"outcome": "page", "safeWatermarkXid": "1", "events": []})
        ))
        .is_err());
        assert!(decode_entity_events(&b64(&json!({"outcome": "events", "events": []}))).is_err());
    }
}
