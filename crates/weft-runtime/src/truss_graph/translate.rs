// SPDX-License-Identifier: MIT OR Apache-2.0
//! Translation of key-addressed graph operations into engine group operations
//! (CONTRACT-020 section 8.3; port of `GraphInterface._translate`).

use super::catalog::{Catalog, Property};
use super::encodings::EdgeCursor;
use super::native::{self, EdgeRow, FoundObject, Identity};
use super::object_read::{lookup_for, read_object, ObjectRead};
use super::plan::{association, edge_row, malformed, type_pin};
use super::program::{obligation, refusal, with_index, Cx, Entry, Flow, Stop};
use super::reads::{self, native_stop, Site};
use super::values::{
    cells_equal, declared_kind, decode_stored_cell, parse_decimal, value_problem, EdgeType, Kind,
    NodeType, Operation,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// One entry of the plan: the graph operation and how many engine operations it became.
#[derive(Debug, Clone)]
pub struct PlanEntry {
    pub index: usize,
    pub kind: Kind,
    pub type_json: Value,
    pub key: Vec<Value>,
    pub count: usize,
}

#[derive(Debug)]
pub struct Translated {
    pub group: Vec<Value>,
    pub plan: Vec<PlanEntry>,
}

type Values = BTreeMap<String, Value>;

#[derive(Debug, Clone)]
struct Node {
    reference: Value,
    version: u128,
    values: Values,
    touched: bool,
}

#[derive(Debug, Clone)]
struct EdgeState {
    edge: Value,
    object: Value,
    edge_version: u128,
    object_version: u128,
    version: u128,
    endpoints: [Value; 2],
    values: Values,
    touched: bool,
}

fn identity_reference(id: &str, type_id: &str, pin: &str, document: &str, module: &str) -> Value {
    json!({"identity": {"id": id, "typeId": type_id, "definitionPin": pin,
                        "owner": {"documentId": document, "moduleId": module}},
           "state": "stored"})
}

fn stored(identity: &Identity) -> Value {
    identity_reference(
        &identity.id,
        &identity.type_id,
        &identity.definition_pin,
        &identity.owner_document,
        &identity.owner_module,
    )
}

fn alias(name: &str) -> Value {
    json!({"alias": name, "state": "alias"})
}

fn is_stored(reference: &Value) -> bool {
    reference["state"] == "stored"
}

/// `same_ref`: stored references by `(id, typeId)`, anything else by equality.
fn same_ref(a: &Value, b: &Value) -> bool {
    if is_stored(a) && is_stored(b) {
        return a["identity"]["id"] == b["identity"]["id"]
            && a["identity"]["typeId"] == b["identity"]["typeId"];
    }
    a == b
}

fn versioned(reference: &Value, version: u128, touched: bool) -> Option<String> {
    (!touched && is_stored(reference)).then(|| version.to_string())
}

fn values_equal(a: &Values, b: &Values) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(name, cell)| b.get(name).is_some_and(|other| cells_equal(cell, other)))
}

fn authored(values: &[(String, Value)]) -> Vec<Value> {
    values
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect()
}

fn node_slot(node_type: &NodeType, key: &[Value]) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        node_type.document_id,
        node_type.module_id,
        node_type.record_id,
        weft_core::mutation::canonical(&Value::Array(key.to_vec()))
    )
}

fn edge_slot(document: &str, module: &str, relationship: &str, key: &str) -> String {
    format!("{document}\0{module}\0{relationship}\0{key}")
}

fn parse_version(text: &str) -> Flow<u128> {
    parse_decimal(text).ok_or_else(|| obligation("Invalid version"))
}

/// Offer the reads the faithful sequence is likely to consult, in operation order.
/// They are effect-free (A-2), so reading one the sequence never reaches is harmless.
fn prefetch(cx: &mut Cx<'_>, catalog: &Catalog, operations: &[Operation]) {
    for operation in operations {
        let mut nodes: Vec<(&NodeType, &[Value])> = Vec::new();
        if let Some(node_type) = &operation.node_type {
            nodes.push((node_type, &operation.key));
            if let Some(read) = lookup_for(catalog, node_type, &operation.key, cx.release).ok() {
                cx.prefetch(read);
            }
            cx.prefetch(reads::type_reference(
                &node_type.document_id,
                &node_type.module_id,
                &node_type.record_id,
                cx.release,
            ));
        }
        if let Some(edge_type) = &operation.edge_type {
            if let Ok(Some(shape)) = catalog.association_shape(
                &edge_type.document_id,
                &edge_type.module_id,
                &edge_type.relationship_id,
            ) {
                cx.prefetch(reads::type_reference(
                    &shape.record_type.document_id,
                    &shape.record_type.module_id,
                    &shape.record_type.record_id,
                    cx.release,
                ));
                cx.prefetch(reads::relationship_reference(
                    &edge_type.document_id,
                    &edge_type.module_id,
                    &edge_type.relationship_id,
                    cx.release,
                ));
                if let [cell] = operation.key.as_slice() {
                    if let Some(text) = super::values::string_text(cell) {
                        cx.prefetch(reads::edge_by_key(
                            &edge_type.document_id,
                            &edge_type.module_id,
                            &edge_type.relationship_id,
                            text,
                            cx.release,
                        ));
                    }
                }
            }
        }
        for node in [&operation.source, &operation.target].into_iter().flatten() {
            if let Ok(read) = lookup_for(catalog, &node.node_type, &node.key, cx.release) {
                cx.prefetch(read);
            }
        }
        let _ = nodes;
    }
}

struct Translation<'c> {
    catalog: &'c Catalog,
    nodes: BTreeMap<String, Option<Node>>,
    edges: BTreeMap<String, Option<EdgeState>>,
    group: Vec<Value>,
    plan: Vec<PlanEntry>,
}

impl Translation<'_> {
    /// `node_state`: reads the node once per slot. Returns the slot.
    fn node_state(
        &mut self,
        cx: &mut Cx<'_>,
        index: usize,
        node_type: &NodeType,
        key: &[Value],
    ) -> Flow<String> {
        let slot = node_slot(node_type, key);
        if !self.nodes.contains_key(&slot) {
            let found =
                read_object(cx, self.catalog, node_type, key).map_err(|s| with_index(s, index))?;
            let state = match found {
                ObjectRead::NotFound => None,
                ObjectRead::Found(found) => Some(self.found_node(&found)?),
            };
            self.nodes.insert(slot.clone(), state);
        }
        Ok(slot)
    }

    fn found_node(&self, found: &FoundObject) -> Flow<Node> {
        Ok(Node {
            reference: stored(&found.identity),
            version: parse_version(&found.version)?,
            values: found.values.iter().cloned().collect(),
            touched: false,
        })
    }
}

/// `_edge_state`: `None` when a pin or type is missing.
fn edge_state(cx: &mut Cx<'_>, catalog: &Catalog, row: &EdgeRow) -> Flow<Option<EdgeState>> {
    let types = catalog.types();
    let edge_type = EdgeType {
        document_id: row.document_id.clone(),
        module_id: row.module_id.clone(),
        relationship_id: row.relationship_id.clone(),
    };
    let edge_pin = super::plan::relationship_pin(cx, &edge_type)?;
    let record_info = types.get(&row.object.type_id);
    let (Some(edge_pin), Some(record_info)) = (edge_pin, record_info) else {
        return Ok(None);
    };
    let Some(record_pin) = type_pin(cx, &record_info.node_type)? else {
        return Ok(None);
    };
    let mut endpoints = Vec::new();
    for side in [&row.source, &row.target] {
        let Some(info) = types.get(&side.type_id) else {
            return Ok(None);
        };
        let Some(pin) = type_pin(cx, &info.node_type)? else {
            return Ok(None);
        };
        endpoints.push(identity_reference(
            &side.id,
            &side.type_id.to_string(),
            &pin,
            &info.node_type.document_id,
            &info.node_type.module_id,
        ));
    }
    let edge_version = parse_version(&row.edge_version)?;
    let object_version = parse_version(row.object.version.as_deref().unwrap_or(""))?;
    let mut values = Values::new();
    for (property_id, cell) in &row.object.props {
        let id: i64 = property_id
            .parse()
            .map_err(|_| obligation("Invalid property id"))?;
        if let Some(name) = record_info.names.get(&id) {
            values.insert(name.clone(), decode_stored_cell(cell).map_err(malformed)?);
        }
    }
    let target = endpoints.pop().expect("two endpoints");
    let source = endpoints.pop().expect("two endpoints");
    Ok(Some(EdgeState {
        edge: identity_reference(
            &row.edge_id,
            &row.rel_type_id,
            &edge_pin,
            &row.document_id,
            &row.module_id,
        ),
        object: identity_reference(
            &row.object.id,
            &row.object.type_id.to_string(),
            &record_pin,
            &record_info.node_type.document_id,
            &record_info.node_type.module_id,
        ),
        edge_version,
        object_version,
        version: (edge_version + object_version)
            .checked_sub(1)
            .ok_or_else(|| obligation("Invalid edge version"))?,
        endpoints: [source, target],
        values,
        touched: false,
    }))
}

/// `_live_incident`: association edges still incident to a node once earlier
/// operations of this group apply.
fn live_incident(
    cx: &mut Cx<'_>,
    reference: &Value,
    edges: &BTreeMap<String, Option<EdgeState>>,
) -> Flow<usize> {
    let mut live: BTreeSet<String> = edges
        .iter()
        .filter_map(|(slot, state)| {
            let state = state.as_ref()?;
            state
                .endpoints
                .iter()
                .any(|endpoint| same_ref(reference, endpoint))
                .then(|| slot.clone())
        })
        .collect();
    if is_stored(reference) {
        let id = reference["identity"]["id"].as_str().unwrap_or("");
        let type_id = reference["identity"]["typeId"].as_str().unwrap_or("");
        let mut after: Option<EdgeCursor> = None;
        loop {
            let read = reads::incident_edges(
                id,
                type_id,
                "both",
                None,
                after.as_ref(),
                "1000",
                "8388608",
                cx.release,
            );
            let (rows, more) = match cx.read(read)? {
                Entry::Native(sqlstate) => return Err(native_stop(Site::Refusal, &sqlstate)),
                Entry::Cell(Some(cell)) => native::decode_incident(&cell).map_err(malformed)?,
                Entry::Cell(None) => return Err(obligation("Invalid edge page")),
            };
            for row in &rows {
                let slot = edge_slot(
                    &row.document_id,
                    &row.module_id,
                    &row.relationship_id,
                    &row.key,
                );
                if !edges.contains_key(&slot) {
                    live.insert(slot);
                }
            }
            match (more, rows.last()) {
                (true, Some(last)) => {
                    after = Some(EdgeCursor {
                        document_id: last.document_id.clone(),
                        module_id: last.module_id.clone(),
                        relationship_id: last.relationship_id.clone(),
                        key: last.key.clone(),
                    });
                }
                (true, None) => return Err(obligation("Empty incident page claims more")),
                _ => break,
            }
        }
    }
    Ok(live.len())
}

fn property_named<'a>(properties: &'a [Property], name: &str) -> Option<&'a Property> {
    properties.iter().find(|p| p.name == name)
}

/// The full translation. Refusals stop with the operation index.
pub fn translate(cx: &mut Cx<'_>, catalog: &Catalog, operations: &[Operation]) -> Flow<Translated> {
    prefetch(cx, catalog, operations);
    let mut t = Translation {
        catalog,
        nodes: BTreeMap::new(),
        edges: BTreeMap::new(),
        group: Vec::new(),
        plan: Vec::new(),
    };
    for (index, operation) in operations.iter().enumerate() {
        let at = |stop: Stop| with_index(stop, index);
        let invalid = |message: &str| refusal("invalid", Some(index), message);
        let object_op = matches!(operation.kind, Kind::PutObject | Kind::DeleteObject);
        let key = &operation.key;
        let mut node_slot_key = String::new();
        let mut edge_slot_key = String::new();
        let reference: Option<Value>;
        let version: Option<u128>;
        let mut properties: Vec<Property> = Vec::new();
        let mut primary_ids: Vec<i64> = Vec::new();
        let mut association_info = None;
        if object_op {
            let node_type = operation.node_type.as_ref().expect("object operation");
            let Some(record) = catalog.record(node_type) else {
                return Err(invalid("unknown node type"));
            };
            let Some(primary) = record.primary.clone() else {
                return Err(refusal(
                    "unsupported",
                    Some(index),
                    "node type has no primary key",
                ));
            };
            if key.len() != primary.property_ids.len() {
                return Err(invalid("key arity"));
            }
            properties = record.properties.clone();
            primary_ids = primary.property_ids.clone();
            node_slot_key = t.node_state(cx, index, node_type, key)?;
            let node = t.nodes[&node_slot_key].as_ref();
            reference = node.map(|n| n.reference.clone());
            version = node.map(|n| n.version);
        } else {
            let edge_type = operation.edge_type.as_ref().expect("edge operation");
            let Some(found) = association(cx, catalog, edge_type, Vec::new())? else {
                return Err(invalid("unknown association relationship"));
            };
            let key_text = match key.as_slice() {
                [cell] => super::values::string_text(cell),
                _ => None,
            };
            let Some(key_text) = key_text else {
                return Err(invalid("edge key is one string"));
            };
            properties = found.shape.properties.clone();
            edge_slot_key = edge_slot(
                &edge_type.document_id,
                &edge_type.module_id,
                &edge_type.relationship_id,
                key_text,
            );
            if !t.edges.contains_key(&edge_slot_key) {
                let row = edge_row(cx, edge_type, key_text).map_err(at)?;
                let state = match row {
                    None => None,
                    Some(row) => match edge_state(cx, catalog, &row)? {
                        Some(state) => Some(state),
                        None => return Err(refusal("authorization_denied", Some(index), "")),
                    },
                };
                t.edges.insert(edge_slot_key.clone(), state);
            }
            let state = t.edges[&edge_slot_key].as_ref();
            reference = state.map(|s| s.edge.clone());
            version = state.map(|s| s.version);
            association_info = Some(found);
        }
        // Expectations.
        match &operation.expected {
            super::values::Expected::Absent if version.is_some() => {
                return Err(refusal("key_conflict", Some(index), ""));
            }
            super::values::Expected::Version(_) if version.is_none() => {
                return Err(refusal("not_found", Some(index), ""));
            }
            super::values::Expected::Version(expected) if Some(*expected) != version => {
                return Err(refusal(
                    "version_conflict",
                    Some(index),
                    &format!("live version {}", version.unwrap_or(0)),
                ));
            }
            _ => {}
        }
        if matches!(operation.kind, Kind::DeleteObject | Kind::DeleteEdge) && version.is_none() {
            return Err(refusal("not_found", Some(index), ""));
        }
        let type_json = operation
            .node_type
            .as_ref()
            .map(NodeType::to_json)
            .or_else(|| operation.edge_type.as_ref().map(EdgeType::to_json))
            .expect("typed operation");
        let entry = |count: usize| PlanEntry {
            index,
            kind: operation.kind.clone(),
            type_json: type_json.clone(),
            key: key.clone(),
            count,
        };
        if operation.kind == Kind::DeleteObject {
            let reference = reference.clone().expect("live node");
            let blocking = live_incident(cx, &reference, &t.edges).map_err(at)?;
            if blocking > 0 {
                return Err(refusal(
                    "has_edges",
                    Some(index),
                    &format!("{blocking} association edges"),
                ));
            }
            let node = t.nodes[&node_slot_key].as_ref().expect("live node");
            let mut delete = json!({"operation": "delete_object", "target": reference});
            if let Some(expected) = versioned(&reference, version.unwrap_or(0), node.touched) {
                delete["expectedVersion"] = json!(expected);
            }
            t.group.push(delete);
            t.plan.push(entry(1));
            t.nodes.insert(node_slot_key, None);
            continue;
        }
        if operation.kind == Kind::DeleteEdge {
            let state = t.edges[&edge_slot_key].clone().expect("live edge");
            let mut delete_edge = json!({"operation": "delete_edge", "target": state.edge});
            if let Some(v) = versioned(&state.edge, state.edge_version, state.touched) {
                delete_edge["expectedVersion"] = json!(v);
            }
            let mut delete_object = json!({"operation": "delete_object", "target": state.object});
            if let Some(v) = versioned(&state.object, state.object_version, state.touched) {
                delete_object["expectedVersion"] = json!(v);
            }
            t.group.push(delete_edge);
            t.group.push(delete_object);
            t.plan.push(entry(2));
            t.edges.insert(edge_slot_key, None);
            continue;
        }
        // Puts: values with key injection.
        let mut values: Vec<(String, Value)> = operation.values.clone();
        if operation.kind == Kind::PutObject {
            let mut injected = Vec::new();
            for (property_id, key_value) in primary_ids.iter().zip(key.iter()) {
                let property = properties
                    .iter()
                    .find(|p| p.property_id == *property_id)
                    .ok_or_else(|| obligation("Primary key property missing"))?;
                match operation
                    .values
                    .iter()
                    .find(|(name, _)| *name == property.name)
                {
                    Some((_, given)) => {
                        if !cells_equal(given, key_value) {
                            return Err(invalid(&format!(
                                "{}: key field differs from object key",
                                property.name
                            )));
                        }
                    }
                    None => injected.push((property.name.clone(), key_value.clone())),
                }
            }
            if !injected.is_empty() {
                injected.extend(values);
                values = injected;
            }
        } else {
            let found = association_info.as_ref().expect("edge operation");
            let key_name = &found.shape.key_name;
            match operation.values.iter().find(|(name, _)| name == key_name) {
                Some((_, given)) => {
                    if !cells_equal(given, &key[0]) {
                        return Err(invalid("key field differs from edge key"));
                    }
                }
                None => values.insert(0, (key_name.clone(), key[0].clone())),
            }
        }
        let mut exact_values: Vec<(String, Value)> = Vec::new();
        for (name, value) in &values {
            let declared = property_named(&properties, name).map(Property::declared);
            let coerced = declared_kind(declared.as_ref(), value);
            if let Some(problem) = value_problem(declared.as_ref(), &coerced) {
                return Err(invalid(&format!("{name}: {problem}")));
            }
            exact_values.push((name.clone(), coerced));
        }
        let authored_values = authored(&exact_values);
        let new_values: Values = exact_values.iter().cloned().collect();
        let mut unset: Vec<String> = properties
            .iter()
            .filter(|p| !new_values.contains_key(&p.name))
            .map(|p| p.name.clone())
            .collect();
        unset.sort();
        unset.dedup();
        if operation.kind == Kind::PutObject {
            let node_type = operation.node_type.as_ref().expect("object operation");
            match t.nodes[&node_slot_key].clone() {
                None => {
                    let Some(pin) = type_pin(cx, node_type)? else {
                        return Err(refusal("authorization_denied", Some(index), ""));
                    };
                    let name = format!("graph-{index}");
                    t.group
                        .push(json!({"alias": name, "operation": "create_object",
                        "ownership": {"state": "rootless"}, "typeDefinitionPin": pin,
                        "values": authored_values}));
                    t.nodes.insert(
                        node_slot_key,
                        Some(Node {
                            reference: alias(&name),
                            version: 1,
                            values: new_values,
                            touched: true,
                        }),
                    );
                }
                Some(node) => {
                    let mut update = json!({"operation": "update_object", "target": node.reference,
                        "set": authored_values, "unset": unset});
                    if let Some(v) = versioned(&node.reference, node.version, node.touched) {
                        update["expectedVersion"] = json!(v);
                    }
                    t.group.push(update);
                    let changed = !values_equal(&new_values, &node.values);
                    t.nodes.insert(
                        node_slot_key,
                        Some(Node {
                            reference: node.reference,
                            version: node.version + u128::from(changed),
                            values: new_values,
                            touched: true,
                        }),
                    );
                }
            }
            t.plan.push(entry(1));
            continue;
        }
        // put_edge: resolve both endpoints, earlier operations of the group included.
        let found = association_info.expect("edge operation");
        let mut endpoint_types = Vec::new();
        let mut endpoints = Vec::new();
        for (side, node) in [("source", &operation.source), ("target", &operation.target)] {
            let node = node.as_ref().expect("put_edge endpoints");
            let Some(endpoint_record) = catalog.record(&node.node_type) else {
                return Err(refusal(
                    "endpoint_violation",
                    Some(index),
                    &format!("{side} type"),
                ));
            };
            endpoint_types.push(endpoint_record.type_id);
            let slot = t.node_state(cx, index, &node.node_type, &node.key)?;
            let Some(state) = t.nodes[&slot].as_ref() else {
                return Err(refusal(
                    "endpoint_violation",
                    Some(index),
                    &format!("{side} not found"),
                ));
            };
            endpoints.push(state.reference.clone());
        }
        let admitted = found
            .shape
            .endpoints
            .as_ref()
            .ok_or_else(|| obligation("Unreadable association endpoints"))?;
        if !admitted.contains(&(endpoint_types[0], endpoint_types[1])) {
            return Err(refusal(
                "endpoint_violation",
                Some(index),
                "endpoint pair not admitted",
            ));
        }
        let edge_type = operation.edge_type.as_ref().expect("edge operation");
        let _ = edge_type;
        let name = format!("graph-{index}");
        let key_text = super::values::string_text(&key[0])
            .expect("one string")
            .to_string();
        let target = endpoints.pop().expect("two endpoints");
        let source = endpoints.pop().expect("two endpoints");
        match t.edges[&edge_slot_key].clone() {
            None => {
                t.group.push(
                    json!({"alias": format!("{name}-record"), "operation": "create_object",
                    "ownership": {"state": "rootless"}, "typeDefinitionPin": found.record_pin,
                    "values": authored_values}),
                );
                t.group
                    .push(json!({"alias": name, "operation": "create_edge",
                    "orderKey": {"state": "text", "text": key_text},
                    "relationshipDefinitionPin": found.relationship_pin,
                    "source": source, "target": target, "values": []}));
                t.edges.insert(
                    edge_slot_key,
                    Some(EdgeState {
                        edge: alias(&name),
                        object: alias(&format!("{name}-record")),
                        edge_version: 1,
                        object_version: 1,
                        version: 1,
                        endpoints: [source, target],
                        values: new_values,
                        touched: true,
                    }),
                );
            }
            Some(state) => {
                let mut update_object = json!({"operation": "update_object", "target": state.object,
                    "set": authored_values, "unset": unset});
                if let Some(v) = versioned(&state.object, state.object_version, state.touched) {
                    update_object["expectedVersion"] = json!(v);
                }
                t.group.push(update_object);
                let same_endpoints = same_ref(&source, &state.endpoints[0])
                    && same_ref(&target, &state.endpoints[1]);
                let mut update_edge = json!({"operation": "update_edge", "target": state.edge,
                    "set": [], "unset": []});
                if !same_endpoints {
                    update_edge["endpointChange"] = json!({"source": source, "target": target});
                }
                if let Some(v) = versioned(&state.edge, state.edge_version, state.touched) {
                    update_edge["expectedVersion"] = json!(v);
                }
                t.group.push(update_edge);
                let object_version =
                    state.object_version + u128::from(!values_equal(&new_values, &state.values));
                let edge_version = state.edge_version + u128::from(!same_endpoints);
                t.edges.insert(
                    edge_slot_key,
                    Some(EdgeState {
                        edge: state.edge,
                        object: state.object,
                        edge_version,
                        object_version,
                        version: object_version + edge_version - 1,
                        endpoints: [source, target],
                        values: new_values,
                        touched: true,
                    }),
                );
            }
        }
        t.plan.push(entry(2));
    }
    if t.group.len() > 1024 {
        return Err(refusal(
            "invalid",
            None,
            "group exceeds 1024 engine operations",
        ));
    }
    Ok(Translated {
        group: t.group,
        plan: t.plan,
    })
}
