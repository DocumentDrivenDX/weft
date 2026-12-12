// SPDX-License-Identifier: MIT OR Apache-2.0
//! `history.revisions` (CONTRACT-020 section 10) and the history machinery the
//! feed shares: entity events (R14), the edge history merge and node keys.

use super::catalog::{Catalog, Property};
use super::encodings::GRAPH_ORIGIN_KEY;
use super::native::decode_entity_events;
use super::object_read::{read_object, ObjectRead};
use super::plan::{association, catalog, edge_row, malformed, Association};
use super::program::{native_error, obligation, refusal, Cx, Entry, Flow, Spec, Stop};
use super::reads::{self, map_native, Mapped, Site};
use super::values::{
    admit_key, decode_stored_cell, parse_decimal, string_text, EdgeType, NodeType,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub const OPERATION: &str = "history.revisions";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 8,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

/// A history result that is not a list: the reason it is unavailable.
pub type Hist<T> = Result<T, String>;

/// The stop that ends an operation with `history_unavailable`.
pub fn unavailable(reason: &str) -> Stop {
    Stop::Done(json!({"outcome": "ok", "value": {"kind": "history_unavailable", "reason": reason}}))
}

/// One retained event with its parsed content.
#[derive(Debug, Clone)]
pub struct Ev {
    pub xid: u64,
    pub seq: u64,
    pub json: Value,
}

impl Ev {
    pub fn operation(&self) -> Option<&str> {
        self.json.get("operation").and_then(Value::as_str)
    }

    pub fn semantic(&self) -> bool {
        matches!(self.operation(), Some("create" | "metadata" | "delete"))
    }

    /// `_image`: `before` for a delete, else `after`.
    pub fn image(&self) -> Flow<&Value> {
        let name = if self.operation() == Some("delete") {
            "before"
        } else {
            "after"
        };
        self.json
            .get(name)
            .ok_or_else(|| obligation("Retained event image required"))
    }

    fn origin(&self) -> Value {
        self.json
            .get("origin")
            .cloned()
            .unwrap_or_else(|| json!({}))
    }
}

/// A JSON string or number holding a canonical non-negative decimal.
pub fn decimal_text(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    parse_decimal(&text).map(|_| text)
}

fn bounded_name(text: &str) -> bool {
    (1..=4096).contains(&text.len()) && !text.contains('\0')
}

/// R14 for one entity (`_events`, `_read_history`'s entity validation first).
pub fn entity_events(
    cx: &mut Cx<'_>,
    kind: &str,
    document: &str,
    module: &str,
    definition: &str,
    id: &str,
) -> Flow<Hist<Vec<Ev>>> {
    let id_ok = parse_decimal(id).is_some_and(|n| (1..=i64::MAX as u128).contains(&n));
    if !(id_ok && bounded_name(document) && bounded_name(module) && bounded_name(definition)) {
        return Ok(Err("context".into()));
    }
    let read = reads::entity_events(kind, document, module, definition, id, cx.release);
    match cx.read(read)? {
        Entry::Native(sqlstate) => match map_native(Site::History, &sqlstate) {
            Mapped::HistoryUnavailable(reason) => Ok(Err(reason.into())),
            Mapped::Refused { .. } => Err(reads::native_stop(Site::History, &sqlstate)),
            _ => Err(native_error(&sqlstate)),
        },
        Entry::Cell(Some(cell)) => {
            let events = decode_entity_events(&cell).map_err(malformed)?;
            let mut out = Vec::with_capacity(events.len());
            for event in events {
                let text = std::str::from_utf8(&event.content)
                    .map_err(|_| obligation("Retained event is not text"))?;
                let json = weft_core::json::checked_json_bounded(
                    text,
                    event.content.len().max(1),
                    128,
                    event.content.len().max(1),
                )
                .map_err(|_| obligation("Retained event is not JSON"))?;
                out.push(Ev {
                    xid: event.writer_xid,
                    seq: event.seq,
                    json,
                });
            }
            Ok(Ok(out))
        }
        Entry::Cell(None) => Err(obligation("Entity events required")),
    }
}

/// A revision of a node, an edge or an association object.
#[derive(Debug, Clone)]
pub struct Revision {
    pub version: u128,
    pub operation: &'static str,
    pub values: Vec<(String, Value)>,
    pub actor: Vec<(String, Value)>,
    pub database_role: String,
    pub committed_at: String,
    pub revision: String,
    pub source: Option<Value>,
    pub target: Option<Value>,
}

impl Revision {
    pub fn to_json(&self) -> Value {
        json!({
            "version": self.version.to_string(),
            "operation": self.operation,
            "values": self.values.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
            "actor": self.actor.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
            "database_role": self.database_role,
            "committed_at": self.committed_at,
            "revision": self.revision,
            "source": self.source,
            "target": self.target,
        })
    }
}

fn operation_name(raw: &str) -> &'static str {
    match raw {
        "create" => "create",
        "delete" => "delete",
        _ => "update",
    }
}

/// `(name, cell)` for each image property, sorted by name; the decimal
/// property id names an unknown property.
pub fn image_values(image: &Value, names: &BTreeMap<i64, String>) -> Flow<Vec<(String, Value)>> {
    let properties = image
        .get("properties")
        .and_then(Value::as_array)
        .ok_or_else(|| obligation("Retained image properties required"))?;
    let mut values = Vec::new();
    for property in properties {
        let id = decimal_text(&property["propertyId"])
            .ok_or_else(|| obligation("Invalid property id"))?;
        let name = id
            .parse::<i64>()
            .ok()
            .and_then(|n| names.get(&n).cloned())
            .unwrap_or(id);
        let cell =
            decode_stored_cell(property.get("value").unwrap_or(&Value::Null)).map_err(malformed)?;
        values.push((name, cell));
    }
    values.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(values)
}

/// Asserted-origin entries other than the graph request digest, and the database role.
pub fn actor_and_role(origin: &Value) -> Flow<(Vec<(String, Value)>, String)> {
    let mut actor = Vec::new();
    if let Some(entries) = origin
        .get("asserted")
        .and_then(|a| a.get("entries"))
        .and_then(Value::as_array)
    {
        for entry in entries {
            let key = entry["key"]
                .as_str()
                .ok_or_else(|| obligation("Invalid origin entry"))?;
            if key != GRAPH_ORIGIN_KEY {
                let cell = decode_stored_cell(&entry["value"]).map_err(malformed)?;
                actor.push((key.to_string(), cell));
            }
        }
    }
    let role = origin
        .get("databaseRole")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((actor, role))
}

/// `_revision` for one event of a node: `None` for a non-semantic event.
fn node_revision(event: &Ev, names: &BTreeMap<i64, String>) -> Flow<Option<Revision>> {
    if !event.semantic() {
        return Ok(None);
    }
    let image = event.image()?;
    let (actor, database_role) = actor_and_role(&event.origin())?;
    let version = event
        .json
        .get("eventVersion")
        .and_then(decimal_text)
        .and_then(|t| parse_decimal(&t))
        .ok_or_else(|| obligation("Invalid event version"))?;
    Ok(Some(Revision {
        version,
        operation: operation_name(event.operation().unwrap_or("")),
        values: image_values(image, names)?,
        actor,
        database_role,
        committed_at: image
            .get("updatedAt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        revision: event.xid.to_string(),
        source: None,
        target: None,
    }))
}

fn event_version(event: &Ev) -> Flow<u128> {
    event
        .json
        .get("eventVersion")
        .and_then(decimal_text)
        .and_then(|t| parse_decimal(&t))
        .ok_or_else(|| obligation("Invalid event version"))
}

/// The per-operation (or per-page) caches of the edge history.
#[derive(Debug, Default)]
pub struct EdgeCtx {
    node_keys: BTreeMap<(String, String), Value>,
    /// `(record type triple, object id)` to edge id, for the feed.
    pub edge_of: BTreeMap<(String, String, String, String), String>,
}

fn node_ref_json(node_type: &NodeType, key: Vec<Value>) -> Value {
    json!({"type": node_type.to_json(), "key": key})
}

/// `_node_key`: an endpoint as a node reference, from the node's retained history.
fn node_key(
    cx: &mut Cx<'_>,
    catalog: &Catalog,
    endpoint: &Value,
    ctx: &mut EdgeCtx,
) -> Flow<Hist<Value>> {
    let type_id =
        decimal_text(&endpoint["typeId"]).ok_or_else(|| obligation("Invalid endpoint"))?;
    let id = decimal_text(&endpoint["id"]).ok_or_else(|| obligation("Invalid endpoint"))?;
    let slot = (type_id.clone(), id.clone());
    if let Some(known) = ctx.node_keys.get(&slot) {
        return Ok(Ok(known.clone()));
    }
    let types = catalog.types();
    let Some(info) = type_id.parse::<i64>().ok().and_then(|n| types.get(&n)) else {
        return Err(refusal(
            "authorization_denied",
            None,
            "unreadable endpoint type",
        ));
    };
    let events = match entity_events(
        cx,
        "object",
        &info.node_type.document_id,
        &info.node_type.module_id,
        &info.node_type.record_id,
        &id,
    )? {
        Ok(events) => events,
        Err(reason) => return Ok(Err(reason)),
    };
    let mut key = Vec::new();
    if let Some(primary) = &info.primary {
        if let Some(first) = events.iter().find(|e| e.semantic()) {
            let image = first.image()?;
            let mut by_id: BTreeMap<i64, Value> = BTreeMap::new();
            for property in image
                .get("properties")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let id = decimal_text(&property["propertyId"]).and_then(|t| t.parse().ok());
                if let Some(id) = id {
                    by_id.insert(
                        id,
                        decode_stored_cell(&property["value"]).map_err(malformed)?,
                    );
                }
            }
            for property_id in &primary.property_ids {
                key.push(by_id.get(property_id).cloned().unwrap_or(Value::Null));
            }
        }
    }
    let node = node_ref_json(&info.node_type, key);
    ctx.node_keys.insert(slot, node.clone());
    Ok(Ok(node))
}

/// `_event_key`: the association key of a semantic event.
pub fn event_key(event: &Ev, association: &Association) -> Flow<Option<String>> {
    if !event.semantic() {
        return Ok(None);
    }
    let image = event.image()?;
    if image.get("kind").and_then(Value::as_str) == Some("edge") {
        return Ok(image
            .get("orderKey")
            .and_then(|k| k.get("text"))
            .and_then(Value::as_str)
            .map(str::to_string));
    }
    let key_property = association
        .shape
        .properties
        .iter()
        .find(|p| p.name == association.shape.key_name)
        .map(|p| p.property_id)
        .ok_or_else(|| obligation("Association key property missing"))?;
    for property in image
        .get("properties")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if decimal_text(&property["propertyId"]).and_then(|t| t.parse::<i64>().ok())
            == Some(key_property)
        {
            let cell = decode_stored_cell(&property["value"]).map_err(malformed)?;
            return cell
                .get("text")
                .and_then(Value::as_str)
                .map(|t| Some(t.to_string()))
                .ok_or_else(|| obligation("Association key is not text"));
        }
    }
    Ok(None)
}

fn partner(
    cx: &mut Cx<'_>,
    edge_type: &EdgeType,
    xid: u64,
    side: &str,
    key: &str,
) -> Flow<Option<String>> {
    let read = reads::association_partner(
        &xid.to_string(),
        &edge_type.document_id,
        &edge_type.module_id,
        &edge_type.relationship_id,
        side,
        key,
        cx.release,
    );
    match cx.read(read)? {
        Entry::Native(sqlstate) => Err(reads::native_stop(Site::Refusal, &sqlstate)),
        Entry::Cell(None) => Ok(None),
        Entry::Cell(Some(text)) => parse_decimal(&text)
            .map(|_| Some(text))
            .ok_or_else(|| obligation("Invalid partner id")),
    }
}

fn names_of(properties: &[Property]) -> BTreeMap<i64, String> {
    properties
        .iter()
        .map(|p| (p.property_id, p.name.clone()))
        .collect()
}

/// `_edge_history`: the revisions of one association edge, its object's and
/// edge row's events merged per transaction, oldest first.
pub fn edge_history(
    cx: &mut Cx<'_>,
    catalog: &Catalog,
    edge_type: &EdgeType,
    association: &Association,
    edge_id: Option<String>,
    object_id: Option<String>,
    ctx: &mut EdgeCtx,
) -> Flow<Hist<Vec<Revision>>> {
    let record = &association.shape.record_type;
    let (mut edge_id, mut object_id) = (edge_id, object_id);
    // Both streams are consulted in the reference's order; offer the second with the first.
    if let (Some(edge), Some(object)) = (&edge_id, &object_id) {
        cx.prefetch(reads::entity_events(
            "object",
            &record.document_id,
            &record.module_id,
            &record.record_id,
            object,
            cx.release,
        ));
        let _ = edge;
    }
    let mut edge_events = match &edge_id {
        Some(id) => match entity_events(
            cx,
            "edge",
            &edge_type.document_id,
            &edge_type.module_id,
            &edge_type.relationship_id,
            id,
        )? {
            Ok(events) => events,
            Err(reason) => return Ok(Err(reason)),
        },
        None => Vec::new(),
    };
    let mut object_events = match &object_id {
        Some(id) => match entity_events(
            cx,
            "object",
            &record.document_id,
            &record.module_id,
            &record.record_id,
            id,
        )? {
            Ok(events) => events,
            Err(reason) => return Ok(Err(reason)),
        },
        None => Vec::new(),
    };
    if object_id.is_none() && !edge_events.is_empty() {
        if let Some(first) = edge_events.iter().find(|e| e.semantic()) {
            if let Some(key) = event_key(first, association)? {
                object_id = partner(cx, edge_type, first.xid, "o", &key)?;
            }
        }
        if let Some(id) = &object_id {
            object_events = match entity_events(
                cx,
                "object",
                &record.document_id,
                &record.module_id,
                &record.record_id,
                id,
            )? {
                Ok(events) => events,
                Err(reason) => return Ok(Err(reason)),
            };
        }
    }
    if edge_id.is_none() && !object_events.is_empty() {
        if let Some(first) = object_events.iter().find(|e| e.semantic()) {
            if let Some(key) = event_key(first, association)? {
                edge_id = partner(cx, edge_type, first.xid, "e", &key)?;
            }
        }
        if let Some(id) = &edge_id {
            edge_events = match entity_events(
                cx,
                "edge",
                &edge_type.document_id,
                &edge_type.module_id,
                &edge_type.relationship_id,
                id,
            )? {
                Ok(events) => events,
                Err(reason) => return Ok(Err(reason)),
            };
        }
    }
    if edge_events.is_empty() && object_events.is_empty() {
        return Ok(Ok(Vec::new()));
    }
    if edge_events.is_empty() || object_events.is_empty() {
        return Ok(Err("association pair".into()));
    }
    if let (Some(object), Some(edge)) = (&object_id, &edge_id) {
        ctx.edge_of.insert(
            (
                record.document_id.clone(),
                record.module_id.clone(),
                record.record_id.clone(),
                object.clone(),
            ),
            edge.clone(),
        );
    }
    probe_edge_history(
        cx,
        catalog,
        edge_type,
        association,
        edge_id.as_deref(),
        object_id.as_deref(),
    );
    let names = names_of(&association.shape.properties);
    let mut semantic: Vec<(char, &Ev)> = Vec::new();
    semantic.extend(
        object_events
            .iter()
            .filter(|e| e.semantic())
            .map(|e| ('o', e)),
    );
    semantic.extend(
        edge_events
            .iter()
            .filter(|e| e.semantic())
            .map(|e| ('e', e)),
    );
    semantic.sort_by_key(|(_, e)| (e.xid, e.seq));
    let mut revisions = Vec::new();
    let mut o: Option<&Value> = None;
    let mut e: Option<&Value> = None;
    let (mut o_version, mut e_version) = (0u128, 0u128);
    let mut index = 0;
    while index < semantic.len() {
        let (side, first) = semantic[index];
        let raw_op = first.operation().unwrap_or("").to_string();
        let xid = first.xid;
        let mut versions = (o_version, e_version);
        apply_event(side, first, &mut o, &mut e, &mut versions)?;
        let mut origin = first.origin();
        index += 1;
        while index < semantic.len() {
            let (next_side, next) = semantic[index];
            if next.xid != xid || next.operation() != Some(raw_op.as_str()) {
                break;
            }
            if raw_op != "metadata" && next_side == side {
                break;
            }
            apply_event(next_side, next, &mut o, &mut e, &mut versions)?;
            if let Some(next_origin) = next.json.get("origin") {
                origin = next_origin.clone();
            }
            index += 1;
            if raw_op != "metadata" {
                break;
            }
        }
        (o_version, e_version) = versions;
        let (Some(o_image), Some(e_image)) = (o, e) else {
            continue;
        };
        let source = match node_key(cx, catalog, &e_image["source"], ctx)? {
            Ok(node) => node,
            Err(reason) => return Ok(Err(reason)),
        };
        let target = match node_key(cx, catalog, &e_image["target"], ctx)? {
            Ok(node) => node,
            Err(reason) => return Ok(Err(reason)),
        };
        let (actor, database_role) = actor_and_role(&origin)?;
        let updated = |image: &Value| {
            image
                .get("updatedAt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        revisions.push(Revision {
            version: (o_version + e_version)
                .checked_sub(1)
                .ok_or_else(|| obligation("Invalid revision version"))?,
            operation: operation_name(&raw_op),
            values: image_values(o_image, &names)?,
            actor,
            database_role,
            committed_at: updated(o_image).max(updated(e_image)),
            revision: xid.to_string(),
            source: Some(source),
            target: Some(target),
        });
    }
    Ok(Ok(revisions))
}

/// Offer the reads `edge_history` will want next, as far as the cache lets us
/// see: the entity streams, then partners, then endpoint node streams. Nothing
/// is demanded; every missing read is only queued.
pub fn probe_edge_history(
    cx: &mut Cx<'_>,
    catalog: &Catalog,
    edge_type: &EdgeType,
    association: &Association,
    edge_id: Option<&str>,
    object_id: Option<&str>,
) {
    let record = &association.shape.record_type;
    let release = cx.release;
    let peek = |cx: &mut Cx<'_>,
                kind: &str,
                doc: &str,
                module: &str,
                def: &str,
                id: &str|
     -> Option<Vec<Ev>> {
        let id_ok = parse_decimal(id).is_some_and(|n| (1..=i64::MAX as u128).contains(&n));
        if !id_ok {
            return None;
        }
        let read = reads::entity_events(kind, doc, module, def, id, release);
        cx.prefetch(read.clone());
        match cx.read(read) {
            Ok(Entry::Cell(Some(cell))) => {
                let events = decode_entity_events(&cell).ok()?;
                events
                    .into_iter()
                    .map(|event| {
                        let text = std::str::from_utf8(&event.content).ok()?;
                        let json = weft_core::json::checked_json_bounded(
                            text,
                            event.content.len().max(1),
                            128,
                            event.content.len().max(1),
                        )
                        .ok()?;
                        Some(Ev {
                            xid: event.writer_xid,
                            seq: event.seq,
                            json,
                        })
                    })
                    .collect()
            }
            _ => None,
        }
    };
    let rel = &edge_type.relationship_id;
    let mut edge_events = edge_id.and_then(|id| {
        peek(
            cx,
            "edge",
            &edge_type.document_id,
            &edge_type.module_id,
            rel,
            id,
        )
    });
    let mut object_events = object_id.and_then(|id| {
        peek(
            cx,
            "object",
            &record.document_id,
            &record.module_id,
            &record.record_id,
            id,
        )
    });
    let mut found_object = object_id.map(str::to_string);
    let mut found_edge = edge_id.map(str::to_string);
    let partner_of = |cx: &mut Cx<'_>, events: &[Ev], side: &str| -> Option<String> {
        let first = events.iter().find(|e| e.semantic())?;
        let key = event_key(first, association).ok().flatten()?;
        let read = reads::association_partner(
            &first.xid.to_string(),
            &edge_type.document_id,
            &edge_type.module_id,
            rel,
            side,
            &key,
            release,
        );
        cx.prefetch(read.clone());
        match cx.read(read) {
            Ok(Entry::Cell(Some(text))) => parse_decimal(&text).map(|_| text),
            _ => None,
        }
    };
    if found_object.is_none() {
        if let Some(events) = edge_events.as_deref().filter(|e| !e.is_empty()) {
            found_object = partner_of(cx, events, "o");
            if let Some(id) = &found_object {
                object_events = peek(
                    cx,
                    "object",
                    &record.document_id,
                    &record.module_id,
                    &record.record_id,
                    id,
                );
            }
        }
    }
    if found_edge.is_none() {
        if let Some(events) = object_events.as_deref().filter(|e| !e.is_empty()) {
            found_edge = partner_of(cx, events, "e");
            if let Some(id) = &found_edge {
                edge_events = peek(
                    cx,
                    "edge",
                    &edge_type.document_id,
                    &edge_type.module_id,
                    rel,
                    id,
                );
            }
        }
    }
    let (Some(edges), Some(objects)) = (&edge_events, &object_events) else {
        return;
    };
    if edges.is_empty() || objects.is_empty() {
        return;
    }
    let types = catalog.types();
    for event in edges.iter().filter(|e| e.semantic()) {
        let Ok(image) = event.image() else { continue };
        for side in ["source", "target"] {
            let endpoint = &image[side];
            if let (Some(type_id), Some(id)) = (
                decimal_text(&endpoint["typeId"]),
                decimal_text(&endpoint["id"]),
            ) {
                if let Some(info) = type_id.parse::<i64>().ok().and_then(|n| types.get(&n)) {
                    let n = &info.node_type;
                    cx.prefetch(reads::entity_events(
                        "object",
                        &n.document_id,
                        &n.module_id,
                        &n.record_id,
                        &id,
                        release,
                    ));
                }
            }
        }
    }
}

/// Take the event's image as the state of its side.
fn apply_event<'a>(
    side: char,
    event: &'a Ev,
    o: &mut Option<&'a Value>,
    e: &mut Option<&'a Value>,
    versions: &mut (u128, u128),
) -> Flow<()> {
    let image = event.image()?;
    let version = event_version(event)?;
    if side == 'o' {
        *o = Some(image);
        versions.0 = version;
    } else {
        *e = Some(image);
        versions.1 = version;
    }
    Ok(())
}

// -- history.revisions ------------------------------------------------------------

const MEMBERS: [&str; 6] = [
    "type",
    "key",
    "identity",
    "record_identity",
    "limit",
    "continuation",
];

fn identity_id(value: &Value) -> Option<String> {
    let o = value.as_object()?;
    let strings = ["id", "type_id", "definition_pin"]
        .iter()
        .all(|m| o.get(*m).is_some_and(Value::is_string));
    let owner = o.get("owner")?.as_object()?;
    let owner_ok = owner.len() == 2
        && owner.get("document_id").is_some_and(Value::is_string)
        && owner.get("module_id").is_some_and(Value::is_string);
    (o.len() == 4 && strings && owner_ok).then(|| o["id"].as_str().unwrap().to_string())
}

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input.keys().any(|k| !MEMBERS.contains(&k.as_str())) {
        return Err(invalid("Unknown input member"));
    }
    let entity = input.get("type").ok_or_else(|| invalid("Type required"))?;
    let (is_node, type_json) = match (NodeType::from_json(entity), EdgeType::from_json(entity)) {
        (Some(t), _) => (true, t.to_json()),
        (_, Some(t)) => (false, t.to_json()),
        _ => return Err(invalid("Node or edge type required")),
    };
    let key = match input.get("key") {
        None | Some(Value::Null) => Value::Null,
        Some(value) => json!(admit_key(value).ok_or_else(|| invalid("Exact key cells required"))?),
    };
    let identity = |name: &str| -> Result<Value, Value> {
        match input.get(name) {
            None | Some(Value::Null) => Ok(Value::Null),
            Some(value) => identity_id(value)
                .map(|_| value.clone())
                .ok_or_else(|| invalid("Identity required")),
        }
    };
    let record_identity = identity("record_identity")?;
    if is_node && !record_identity.is_null() {
        return Err(invalid("record_identity requires an edge type"));
    }
    let text = |name: &str, default: Option<&str>| match input.get(name) {
        None | Some(Value::Null) => Ok(default.map_or(Value::Null, |d| json!(d))),
        Some(Value::String(s)) => Ok(json!(s)),
        Some(_) => Err(invalid(&format!("{name} must be a string"))),
    };
    Ok(json!({
        "type": type_json,
        "key": key,
        "identity": identity("identity")?,
        "record_identity": record_identity,
        "limit": text("limit", Some("100"))?,
        "continuation": text("continuation", None)?,
    }))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let invalid = |message: &str| refusal("invalid", None, message);
    let limit = cx.input["limit"]
        .as_str()
        .and_then(parse_decimal)
        .filter(|n| (1..=1000).contains(n));
    let continuation = match cx.input["continuation"].as_str() {
        None => None,
        Some(text) => match parse_decimal(text).filter(|n| *n >= 1) {
            Some(n) => Some(n),
            None => return Err(invalid("limit or continuation")),
        },
    };
    let Some(limit) = limit else {
        return Err(invalid("limit or continuation"));
    };
    if cx.input["key"].is_null() && cx.input["identity"].is_null() {
        return Err(invalid("key or identity required"));
    }
    let catalog = catalog(cx)?;
    let identity_id = |value: &Value| value["id"].as_str().map(str::to_string);
    let mut revisions: Vec<Revision> =
        if let Some(node_type) = NodeType::from_json(&cx.input["type"]) {
            let Some(record) = catalog.record(&node_type) else {
                return Err(invalid("unknown node type"));
            };
            let id = if cx.input["identity"].is_null() {
                let key = admit_key(&cx.input["key"]).expect("normalized");
                match read_object(cx, &catalog, &node_type, &key)? {
                    ObjectRead::NotFound => return Ok(json!({"kind": "not_found"})),
                    ObjectRead::Found(found) => found.identity.id,
                }
            } else {
                identity_id(&cx.input["identity"]).unwrap_or_default()
            };
            let events = entity_events(
                cx,
                "object",
                &node_type.document_id,
                &node_type.module_id,
                &node_type.record_id,
                &id,
            )?
            .map_err(|reason| unavailable(&reason))?;
            let names = names_of(&record.properties);
            let mut out = Vec::new();
            for event in &events {
                if let Some(revision) = node_revision(event, &names)? {
                    out.push(revision);
                }
            }
            out
        } else {
            let edge_type = EdgeType::from_json(&cx.input["type"]).expect("normalized");
            let key_text = if cx.input["identity"].is_null() {
                let key = admit_key(&cx.input["key"]).expect("normalized");
                match key.as_slice() {
                    [cell] => string_text(cell).map(str::to_string),
                    _ => None,
                }
            } else {
                None
            };
            let extra = key_text
                .iter()
                .map(|text| {
                    reads::edge_by_key(
                        &edge_type.document_id,
                        &edge_type.module_id,
                        &edge_type.relationship_id,
                        text,
                        cx.release,
                    )
                })
                .collect();
            let Some(found) = association(cx, &catalog, &edge_type, extra)? else {
                return Err(invalid("unknown association relationship"));
            };
            let (edge_id, object_id) = if cx.input["identity"].is_null() {
                let Some(text) = key_text else {
                    return Err(invalid("edge key is one string"));
                };
                match edge_row(cx, &edge_type, &text)? {
                    None => return Ok(json!({"kind": "not_found"})),
                    Some(row) => (Some(row.edge_id), Some(row.object.id)),
                }
            } else {
                (
                    identity_id(&cx.input["identity"]),
                    identity_id(&cx.input["record_identity"]),
                )
            };
            let mut ctx = EdgeCtx::default();
            edge_history(
                cx, &catalog, &edge_type, &found, edge_id, object_id, &mut ctx,
            )?
            .map_err(|reason| unavailable(&reason))?
        };
    revisions.sort_by(|a, b| b.version.cmp(&a.version));
    if let Some(continuation) = continuation {
        revisions.retain(|r| r.version < continuation);
    }
    let limit = limit as usize;
    let more = revisions.len() > limit;
    revisions.truncate(limit);
    let next = match (more, revisions.last()) {
        (true, Some(last)) => json!(last.version.to_string()),
        _ => Value::Null,
    };
    Ok(
        json!({"kind": "page", "revisions": revisions.iter().map(Revision::to_json).collect::<Vec<_>>(), "continuation": next}),
    )
}

pub fn compile_json(request: &str) -> String {
    super::program::compile(&SPEC, request)
}

pub fn check_json(program: &str, results: &str) -> String {
    super::program::check(&SPEC, program, results)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::truss_graph::catalog::fixture_catalog;
    use crate::truss_graph::native::b64;
    use crate::truss_graph::native::tests::{edge_row_json, lookup_payload};
    use crate::truss_graph::plan::harness::{routine, run, Answer, Run};
    use crate::truss_graph::release::{test_release_input, Release};
    use std::collections::BTreeMap;

    pub(crate) fn event_cell(events: &[Value]) -> String {
        let items: Vec<Value> = events
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let content = e.to_string();
                json!({"contentBase64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, content.as_bytes()),
                       "sha256": weft_core::json::sha256(content.as_bytes()),
                       "writerXid": e["xid"], "seq": e["seq"], "version": e["eventVersion"], "i": i})
            })
            .map(|mut v| {
                v.as_object_mut().unwrap().remove("i");
                v
            })
            .collect();
        b64(&json!({"outcome": "events", "safeWatermarkXid": "9000", "events": items}))
    }

    fn origin(actor: &str) -> Value {
        json!({"asserted": {"entries": [
            {"key": "truss.graph.request", "value": {"kind": "string", "text": "d"}},
            {"key": "actor", "value": {"kind": "string", "text": actor}}]}, "databaseRole": "consumer"})
    }

    pub(crate) fn ev(
        xid: &str,
        seq: &str,
        operation: &str,
        version: &str,
        image: Value,
        actor: &str,
    ) -> Value {
        let name = if operation == "delete" {
            "before"
        } else {
            "after"
        };
        json!({"xid": xid, "seq": seq, "operation": operation, "eventVersion": version, name: image, "origin": origin(actor)})
    }

    pub(crate) fn node_image(name: &str, extra: Vec<Value>, updated: &str) -> Value {
        let mut properties =
            vec![json!({"propertyId": "10", "value": {"kind": "string", "text": name}})];
        properties.extend(extra);
        json!({"kind": "object", "updatedAt": updated, "properties": properties})
    }

    pub(crate) fn record_image(key: &str, weight: &str, updated: &str) -> Value {
        json!({"kind": "object", "updatedAt": updated, "properties": [
            {"propertyId": "21", "value": {"kind": "decimal", "text": weight}},
            {"propertyId": "20", "value": {"kind": "string", "text": key}}]})
    }

    pub(crate) fn edge_image(key: &str, target: &str, updated: &str) -> Value {
        json!({"kind": "edge", "updatedAt": updated, "orderKey": {"state": "text", "text": key},
               "source": {"id": "10", "typeId": "4"}, "target": {"id": target, "typeId": "4"}})
    }

    pub(crate) struct Db {
        pub events: BTreeMap<(String, String), Answer>,
        pub edge: Answer,
        pub partners: BTreeMap<(String, String), Answer>,
        pub lookup: Answer,
        pub statements: Vec<Value>,
    }

    impl Db {
        pub(crate) fn new() -> Db {
            let rel = Release::from_input(&test_release_input()).unwrap();
            let mut events = BTreeMap::new();
            events.insert(
                ("object".into(), "10".into()),
                Ok(Some(event_cell(&[ev(
                    "8000",
                    "1",
                    "create",
                    "1",
                    node_image("alice", vec![], "t"),
                    "x",
                )]))),
            );
            events.insert(
                ("object".into(), "11".into()),
                Ok(Some(event_cell(&[ev(
                    "8000",
                    "2",
                    "create",
                    "1",
                    node_image("bob", vec![], "t"),
                    "x",
                )]))),
            );
            Db {
                events,
                edge: Ok(Some(b64(&edge_row_json("e1")))),
                partners: BTreeMap::new(),
                lookup: Ok(Some(b64(&lookup_payload(&rel)))),
                statements: Vec::new(),
            }
        }

        pub(crate) fn answer(&mut self, s: &Value) -> Answer {
            self.statements.push(s.clone());
            let p = |i: usize| s["params"][i]["value"].as_str().unwrap_or("").to_string();
            match routine(s["sql"].as_str().unwrap()).as_str() {
                "person_reader_catalog" => Ok(Some(b64(&fixture_catalog()))),
                "person_lookup_string_key" => self.lookup.clone(),
                "person_graph_edge_by_key" => self.edge.clone(),
                "person_group_type_reference" => Ok(Some(b64(
                    &json!({"kind": "type", "definitionPin": "pin-t", "typeId": "5", "authoredIdentity": "x", "owner": {"documentId": "adoc", "moduleId": "m"}}),
                ))),
                "person_group_relationship_reference" => Ok(Some(b64(
                    &json!({"kind": "relationship", "definitionPin": "pin-r", "relationshipId": "8", "authoredIdentity": "x", "owner": {"documentId": "adoc", "moduleId": "m"}}),
                ))),
                "person_graph_entity_events" => {
                    let selection: Value = serde_json::from_str(&p(0)).unwrap();
                    let key = (
                        selection["kind"].as_str().unwrap().to_string(),
                        selection["id"].as_str().unwrap().to_string(),
                    );
                    self.events
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| Ok(Some(event_cell(&[]))))
                }
                "person_graph_association_partner" => self
                    .partners
                    .get(&(p(4), p(0)))
                    .cloned()
                    .unwrap_or(Ok(None)),
                other => panic!("unexpected {other}"),
            }
        }
    }

    fn go(input: Value, db: &mut Db) -> Run {
        run(&SPEC, input, |s| db.answer(s))
    }

    fn node_input(extra: Value) -> Value {
        let mut input = json!({"type": {"document_id": "adoc", "module_id": "m", "record_id": "Person"},
                               "key": [{"kind": "string", "text": "alice"}]});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        input
    }

    fn edge_input(extra: Value) -> Value {
        let mut input = json!({"type": {"document_id": "adoc", "module_id": "m", "relationship_id": "Knows"},
                               "key": [{"kind": "string", "text": "e1"}]});
        for (k, v) in extra.as_object().unwrap() {
            input[k] = v.clone();
        }
        input
    }

    #[test]
    fn node_revisions_are_newest_first_with_decoded_fields_and_paging() {
        let mut db = Db::new();
        let create = ev(
            "8100",
            "1",
            "create",
            "1",
            node_image("alice", vec![], "2026-01-01T00:00:00.000000Z"),
            "alice",
        );
        let update = ev(
            "8101",
            "1",
            "metadata",
            "2",
            node_image(
                "alice",
                vec![
                    json!({"propertyId": "11", "value": {"kind": "integer", "text": "31"}}),
                    json!({"propertyId": "99", "value": {"kind": "boolean", "value": true}}),
                ],
                "2026-01-02T00:00:00.000000Z",
            ),
            "bob",
        );
        let rebind = json!({"xid": "8102", "seq": "1", "operation": "rebind", "eventVersion": "3"});
        let delete = ev(
            "8103",
            "1",
            "delete",
            "3",
            node_image("alice", vec![], "2026-01-03T00:00:00.000000Z"),
            "carol",
        );
        db.events.insert(
            ("object".into(), "13".into()),
            Ok(Some(event_cell(&[create, update, rebind, delete]))),
        );
        let run = go(node_input(json!({"limit": "2"})), &mut db);
        assert_eq!(
            run.rounds,
            [
                vec!["person_reader_catalog"],
                vec!["person_lookup_string_key"],
                vec!["person_graph_entity_events"]
            ]
        );
        let value = &run.outcome["value"];
        assert_eq!(value["kind"], "page");
        let revisions = value["revisions"].as_array().unwrap();
        assert_eq!(revisions.len(), 2);
        assert_eq!(revisions[0]["version"], "3");
        assert_eq!(revisions[0]["operation"], "delete");
        assert_eq!(revisions[0]["revision"], "8103");
        assert_eq!(
            revisions[0]["actor"],
            json!([["actor", {"kind": "string", "text": "carol"}]])
        );
        assert_eq!(revisions[0]["database_role"], "consumer");
        assert_eq!(revisions[1]["operation"], "update");
        // Names sorted; an unknown property is named by its decimal id.
        let names: Vec<&str> = revisions[1]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v[0].as_str().unwrap())
            .collect();
        assert_eq!(names, ["99", "age", "id"]);
        assert_eq!(revisions[1]["committed_at"], "2026-01-02T00:00:00.000000Z");
        assert_eq!(revisions[1]["source"], Value::Null);
        assert_eq!(value["continuation"], "2");
        let again = go(
            node_input(json!({"limit": "2", "continuation": "2"})),
            &mut Db {
                events: db.events.clone(),
                ..Db::new()
            },
        );
        assert_eq!(
            again.outcome["value"]["revisions"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(again.outcome["value"]["revisions"][0]["version"], "1");
        assert_eq!(again.outcome["value"]["continuation"], Value::Null);
    }

    #[test]
    fn node_history_by_identity_skips_the_lookup_and_a_missing_node_is_not_found() {
        let identity = json!({"id": "13", "type_id": "4", "definition_pin": "p", "owner": {"document_id": "adoc", "module_id": "m"}});
        let mut db = Db::new();
        let run = go(
            node_input(json!({"key": null, "identity": identity})),
            &mut db,
        );
        assert_eq!(
            run.rounds,
            [
                vec!["person_reader_catalog"],
                vec!["person_graph_entity_events"]
            ]
        );
        assert_eq!(
            run.outcome["value"],
            json!({"kind": "page", "revisions": [], "continuation": null})
        );
        let mut db = Db::new();
        db.lookup = Ok(None);
        assert_eq!(
            go(node_input(json!({})), &mut db).outcome["value"],
            json!({"kind": "not_found"})
        );
    }

    #[test]
    fn history_errors_map_to_unavailable_reasons() {
        for (state, reason) in [
            ("P1403", "authorization"),
            ("54000", "resource"),
            ("0A000", "profile"),
            ("55000", "integrity"),
            ("22023", "context"),
            ("P1010", "history"),
        ] {
            let mut db = Db::new();
            db.events.insert(
                ("object".into(), "13".into()),
                Err(Box::leak(state.to_string().into_boxed_str())),
            );
            let outcome = go(node_input(json!({})), &mut db).outcome;
            assert_eq!(
                outcome["value"],
                json!({"kind": "history_unavailable", "reason": reason}),
                "{state}"
            );
        }
        let mut db = Db::new();
        db.events
            .insert(("object".into(), "13".into()), Err("55P03"));
        let outcome = go(node_input(json!({})), &mut db).outcome;
        assert_eq!(outcome["code"], "busy");
        assert_eq!(outcome["detail"]["message"], "55P03");
        let mut db = Db::new();
        db.events
            .insert(("object".into(), "13".into()), Err("XX000"));
        assert_eq!(
            go(node_input(json!({})), &mut db).outcome["class"],
            "native"
        );
        // A malformed payload and a wrong digest are obligations.
        let mut db = Db::new();
        db.events.insert(
            ("object".into(), "13".into()),
            Ok(Some(b64(&json!({"outcome": "page"})))),
        );
        assert_eq!(
            go(node_input(json!({})), &mut db).outcome["class"],
            "execution_obligation"
        );
    }

    #[test]
    fn validation_precedes_reads() {
        for extra in [
            json!({"limit": "0"}),
            json!({"limit": "1001"}),
            json!({"continuation": "0"}),
            json!({"continuation": "x"}),
            json!({"key": null}),
        ] {
            let mut db = Db::new();
            let run = go(node_input(extra.clone()), &mut db);
            assert!(run.rounds.is_empty(), "{extra}");
            let expected = if extra.get("key").is_some() {
                "key or identity required"
            } else {
                "limit or continuation"
            };
            assert_eq!(run.outcome["detail"]["message"], expected, "{extra}");
        }
    }

    pub(crate) fn edge_db() -> Db {
        let mut db = Db::new();
        // Transaction 8100 creates the pair; 8110 changes values then the target (one merged update);
        // 8120 updates only the object; 8130 deletes (edge row first, then object).
        db.events.insert(
            ("object".into(), "13".into()),
            Ok(Some(event_cell(&[
                ev(
                    "8100",
                    "1",
                    "create",
                    "1",
                    record_image("e1", "1", "2026-01-01T00:00:00.000000Z"),
                    "a1",
                ),
                ev(
                    "8110",
                    "5",
                    "metadata",
                    "2",
                    record_image("e1", "2", "2026-01-02T00:00:00.000000Z"),
                    "a2",
                ),
                ev(
                    "8120",
                    "9",
                    "metadata",
                    "3",
                    record_image("e1", "3", "2026-01-03T00:00:00.000000Z"),
                    "a3",
                ),
                ev(
                    "8130",
                    "13",
                    "delete",
                    "4",
                    record_image("e1", "3", "2026-01-04T00:00:00.000000Z"),
                    "a4",
                ),
                json!({"xid": "8130", "seq": "14", "operation": "audit", "eventVersion": "5"}),
            ]))),
        );
        db.events.insert(
            ("edge".into(), "12".into()),
            Ok(Some(event_cell(&[
                ev(
                    "8100",
                    "2",
                    "create",
                    "1",
                    edge_image("e1", "11", "2026-01-01T00:00:01.000000Z"),
                    "a1",
                ),
                ev(
                    "8110",
                    "6",
                    "metadata",
                    "2",
                    edge_image("e1", "11", "2026-01-02T00:00:01.000000Z"),
                    "a2",
                ),
                ev(
                    "8130",
                    "12",
                    "delete",
                    "3",
                    edge_image("e1", "11", "2026-01-04T00:00:01.000000Z"),
                    "a4",
                ),
            ]))),
        );
        db
    }

    #[test]
    fn an_edge_history_merges_the_pair_per_transaction() {
        let mut db = edge_db();
        let run = go(edge_input(json!({})), &mut db);
        let value = &run.outcome["value"];
        assert_eq!(value["kind"], "page", "{}", run.outcome);
        let revisions = value["revisions"].as_array().unwrap();
        let summary: Vec<(String, String, String)> = revisions
            .iter()
            .map(|r| {
                (
                    r["version"].as_str().unwrap().into(),
                    r["operation"].as_str().unwrap().into(),
                    r["revision"].as_str().unwrap().into(),
                )
            })
            .collect();
        // delete: object 4 + edge 3 - 1; the 8120 object-only update; the 8110 merged update; the create.
        assert_eq!(
            summary,
            [
                ("6".into(), "delete".into(), "8130".into()),
                ("4".into(), "update".into(), "8120".into()),
                ("3".into(), "update".into(), "8110".into()),
                ("1".into(), "create".into(), "8100".into())
            ]
        );
        // The merged update takes the later origin, the larger updatedAt and both endpoint keys.
        let merged = &revisions[2];
        assert_eq!(
            merged["actor"],
            json!([["actor", {"kind": "string", "text": "a2"}]])
        );
        assert_eq!(merged["committed_at"], "2026-01-02T00:00:01.000000Z");
        let node = |name: &str| json!({"type": {"document_id": "adoc", "module_id": "m", "record_id": "Person"}, "key": [{"kind": "string", "text": name}]});
        assert_eq!(merged["source"], node("alice"));
        assert_eq!(merged["target"], node("bob"));
        // Association properties are named by the catalog and sorted.
        let names: Vec<&str> = merged["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v[0].as_str().unwrap())
            .collect();
        assert_eq!(names, ["key", "weight"]);
    }

    #[test]
    fn a_transaction_with_create_update_delete_gives_versions_four_two_one() {
        let mut db = Db::new();
        db.events.insert(
            ("object".into(), "13".into()),
            Ok(Some(event_cell(&[
                ev(
                    "8100",
                    "1",
                    "create",
                    "1",
                    record_image("e1", "1", "t"),
                    "a",
                ),
                ev(
                    "8100",
                    "3",
                    "metadata",
                    "2",
                    record_image("e1", "2", "t"),
                    "a",
                ),
                ev(
                    "8100",
                    "5",
                    "delete",
                    "3",
                    record_image("e1", "2", "t"),
                    "a",
                ),
            ]))),
        );
        db.events.insert(
            ("edge".into(), "12".into()),
            Ok(Some(event_cell(&[
                ev("8100", "2", "create", "1", edge_image("e1", "11", "t"), "a"),
                ev("8100", "4", "delete", "2", edge_image("e1", "11", "t"), "a"),
            ]))),
        );
        let run = go(edge_input(json!({})), &mut db);
        let versions: Vec<&str> = run.outcome["value"]["revisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["version"].as_str().unwrap())
            .collect();
        assert_eq!(versions, ["4", "2", "1"]);
    }

    #[test]
    fn partners_and_pairs() {
        // Identity only for the edge: the object is found through the partner read.
        let identity = json!({"id": "12", "type_id": "8", "definition_pin": "p", "owner": {"document_id": "adoc", "module_id": "m"}});
        let mut db = edge_db();
        db.partners
            .insert(("o".into(), "8100".into()), Ok(Some("13".into())));
        let run = go(
            edge_input(json!({"key": null, "identity": identity.clone()})),
            &mut db,
        );
        assert_eq!(
            run.outcome["value"]["revisions"].as_array().unwrap().len(),
            4,
            "{}",
            run.outcome
        );
        // No partner: exactly one stream has events.
        let mut db = edge_db();
        let run = go(
            edge_input(json!({"key": null, "identity": identity})),
            &mut db,
        );
        assert_eq!(
            run.outcome["value"],
            json!({"kind": "history_unavailable", "reason": "association pair"})
        );
        // Neither stream: empty history.
        let mut db = Db::new();
        let run = go(edge_input(json!({})), &mut db);
        assert_eq!(
            run.outcome["value"],
            json!({"kind": "page", "revisions": [], "continuation": null})
        );
    }

    #[test]
    fn edge_validation_and_not_found() {
        let mut db = Db::new();
        db.edge = Ok(None);
        assert_eq!(
            go(edge_input(json!({})), &mut db).outcome["value"],
            json!({"kind": "not_found"})
        );
        let mut db = Db::new();
        let run = go(
            edge_input(
                json!({"key": [{"kind": "string", "text": "a"}, {"kind": "string", "text": "b"}]}),
            ),
            &mut db,
        );
        assert_eq!(run.outcome["detail"]["message"], "edge key is one string");
        let mut db = Db::new();
        let mut input = edge_input(json!({}));
        input["type"]["relationship_id"] = json!("Plain");
        assert_eq!(
            go(input, &mut db).outcome["detail"]["message"],
            "unknown association relationship"
        );
        let mut db = Db::new();
        let mut input = node_input(json!({}));
        input["type"]["record_id"] = json!("Nope");
        assert_eq!(
            go(input, &mut db).outcome["detail"]["message"],
            "unknown node type"
        );
    }

    #[test]
    fn an_unreadable_endpoint_type_is_authorization_denied() {
        let mut db = edge_db();
        let bad = ev(
            "8100",
            "2",
            "create",
            "1",
            json!({"kind": "edge", "orderKey": {"text": "e1"}, "source": {"id": "10", "typeId": "99"},
                                                           "target": {"id": "11", "typeId": "4"}, "updatedAt": "t"}),
            "a",
        );
        db.events
            .insert(("edge".into(), "12".into()), Ok(Some(event_cell(&[bad]))));
        let run = go(edge_input(json!({})), &mut db);
        assert_eq!(
            run.outcome,
            json!({"outcome": "refused", "code": "authorization_denied", "detail": {"message": "unreadable endpoint type"}})
        );
    }
}
