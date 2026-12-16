// SPDX-License-Identifier: MIT OR Apache-2.0
//! Planner helpers shared by the graph operations: the reader catalog read,
//! pins, `association`, and the edge projection (CONTRACT-020 sections 4 and 6).

use super::catalog::{AssociationShape, Catalog};
use super::native::{self, EdgeRow};
use super::program::{obligation, Cx, Entry, Flow, Read, Stop};
use super::reads::{self, native_stop, Site};
use super::values::{decode_stored_cell, EdgeType, Malformed, NodeType};
use serde_json::{json, Value};

pub fn malformed(error: Malformed) -> Stop {
    obligation(error.0)
}

/// R1. Native P1403 is `authorization_denied`, 55P03 is `busy`, and other
/// native failures retain SQLSTATE. Missing or malformed catalog data is an
/// execution obligation.
pub fn catalog(cx: &mut Cx<'_>) -> Flow<Catalog> {
    match cx.read(reads::reader_catalog(cx.release))? {
        Entry::Native(sqlstate) => Err(native_stop(Site::Catalog, &sqlstate)),
        Entry::Cell(Some(cell)) => native::payload_json(&cell, 1 << 20)
            .and_then(|payload| Catalog::from_payload(&payload))
            .map_err(malformed),
        Entry::Cell(None) => Err(obligation("Reader catalog required")),
    }
}

fn pin(entry: Entry, relationship: bool, site: Site) -> Flow<Option<String>> {
    match entry {
        Entry::Cell(Some(cell)) => native::decode_pin(&cell, relationship)
            .map(Some)
            .map_err(malformed),
        Entry::Cell(None) => Ok(None),
        Entry::Native(sqlstate) => Err(native_stop(site, &sqlstate)),
    }
}

/// R3: the type definition pin, or `None` ("no pin"). A native read failure
/// is returned with its SQLSTATE instead of being treated as a missing pin.
pub fn type_pin(cx: &mut Cx<'_>, node_type: &NodeType) -> Flow<Option<String>> {
    let read = reads::type_reference(
        &node_type.document_id,
        &node_type.module_id,
        &node_type.record_id,
        cx.release,
    );
    match cx.read(read)? {
        entry => pin(entry, false, Site::TypePin),
    }
}

/// R4: the relationship definition pin, or `None`. A native read failure is
/// returned with its SQLSTATE instead of being treated as a missing pin.
pub fn relationship_pin(cx: &mut Cx<'_>, edge_type: &EdgeType) -> Flow<Option<String>> {
    let read = reads::relationship_reference(
        &edge_type.document_id,
        &edge_type.module_id,
        &edge_type.relationship_id,
        cx.release,
    );
    match cx.read(read)? {
        entry => pin(entry, true, Site::RelationshipPin),
    }
}

/// `association(EdgeType)`: the catalog shape with both pins.
#[derive(Debug, Clone)]
pub struct Association {
    pub shape: AssociationShape,
    pub record_pin: String,
    pub relationship_pin: String,
}

/// `_association`. `extra` are further reads the caller will consult next; they
/// are offered for prefetch once the pins are known to be needed.
pub fn association(
    cx: &mut Cx<'_>,
    catalog: &Catalog,
    edge_type: &EdgeType,
    extra: Vec<Read>,
) -> Flow<Option<Association>> {
    let Some(shape) = catalog
        .association_shape(
            &edge_type.document_id,
            &edge_type.module_id,
            &edge_type.relationship_id,
        )
        .map_err(malformed)?
    else {
        return Ok(None);
    };
    cx.prefetch(reads::relationship_reference(
        &edge_type.document_id,
        &edge_type.module_id,
        &edge_type.relationship_id,
        cx.release,
    ));
    for read in extra {
        cx.prefetch(read);
    }
    let record_pin = type_pin(cx, &shape.record_type)?;
    let relationship_pin = relationship_pin(cx, edge_type)?;
    Ok(match (record_pin, relationship_pin) {
        (Some(record_pin), Some(relationship_pin)) => Some(Association {
            shape,
            record_pin,
            relationship_pin,
        }),
        _ => None,
    })
}

/// R6: the edge row for a key, refusal mapping on error.
pub fn edge_row(cx: &mut Cx<'_>, edge_type: &EdgeType, key: &str) -> Flow<Option<EdgeRow>> {
    let read = reads::edge_by_key(
        &edge_type.document_id,
        &edge_type.module_id,
        &edge_type.relationship_id,
        key,
        cx.release,
    );
    match cx.read(read)? {
        Entry::Native(sqlstate) => Err(native_stop(Site::Refusal, &sqlstate)),
        Entry::Cell(cell) => native::decode_edge_row(cell.as_deref()).map_err(malformed),
    }
}

/// `{"type": NodeType, "key": [cell…]}` for an edge endpoint (`_edge.endpoint`).
fn endpoint(
    catalog_types: &std::collections::BTreeMap<i64, super::catalog::TypeInfo>,
    side: &native::RowEntity,
) -> Flow<Value> {
    let info = catalog_types
        .get(&side.type_id)
        .ok_or_else(|| obligation("Unreadable endpoint type"))?;
    let mut key = Vec::new();
    if let Some(primary) = &info.primary {
        for property_id in &primary.property_ids {
            if let Some(cell) = side.props.get(&property_id.to_string()) {
                key.push(decode_stored_cell(cell).map_err(malformed)?);
            }
        }
    }
    Ok(json!({"type": info.node_type.to_json(), "key": key}))
}

/// The edge projection (`_edge`, section 6).
pub fn project_edge(cx: &mut Cx<'_>, catalog: &Catalog, row: &EdgeRow) -> Flow<Value> {
    let types = catalog.types();
    let edge_type = EdgeType {
        document_id: row.document_id.clone(),
        module_id: row.module_id.clone(),
        relationship_id: row.relationship_id.clone(),
    };
    let definition_pin =
        relationship_pin(cx, &edge_type)?.ok_or_else(|| obligation("Relationship pin required"))?;
    let object_info = types
        .get(&row.object.type_id)
        .ok_or_else(|| obligation("Unreadable association record type"))?;
    let mut values: Vec<(String, Value)> = Vec::new();
    for (property_id, cell) in &row.object.props {
        let id: i64 = property_id
            .parse()
            .map_err(|_| obligation("Invalid property id"))?;
        if let Some(name) = object_info.names.get(&id) {
            values.push((name.clone(), decode_stored_cell(cell).map_err(malformed)?));
        }
    }
    values.sort_by(|a, b| a.0.cmp(&b.0));
    let version = row
        .edge_version
        .parse::<u128>()
        .ok()
        .zip(
            row.object
                .version
                .as_deref()
                .and_then(|v| v.parse::<u128>().ok()),
        )
        .and_then(|(edge, object)| edge.checked_add(object)?.checked_sub(1))
        .ok_or_else(|| obligation("Invalid edge version"))?;
    Ok(json!({
        "type": edge_type.to_json(),
        "key": [{"kind": "string", "text": row.key}],
        "identity": {"id": row.edge_id, "type_id": row.rel_type_id, "definition_pin": definition_pin,
                     "owner": {"document_id": row.document_id, "module_id": row.module_id}},
        "source": endpoint(&types, &row.source)?,
        "target": endpoint(&types, &row.target)?,
        "values": values.into_iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "version": version.to_string(),
    }))
}

/// Test harness: runs a planner through compile and check with a scripted
/// database. `answer` maps a statement (as program JSON) to a cell or a
/// SQLSTATE.
#[cfg(test)]
pub(crate) mod harness {
    use super::super::program::{check, compile, Spec};
    use super::super::release::test_release_input;
    use serde_json::{json, Value};

    pub type Answer = Result<Option<String>, &'static str>;

    pub struct Run {
        pub outcome: Value,
        /// The statements of every program, as the routine name each calls.
        pub rounds: Vec<Vec<String>>,
    }

    pub fn routine(sql: &str) -> String {
        match sql.find("truss.") {
            Some(start)
                if sql.starts_with("SELECT pg_catalog.encode(")
                    || sql.starts_with("SELECT truss.") =>
            {
                sql[start + 6..].split('(').next().unwrap().to_string()
            }
            _ => sql.to_string(),
        }
    }

    pub fn request(spec: &Spec, input: Value) -> String {
        request_with_protocol(spec, input, "truss-host/0.2")
    }

    fn request_with_protocol(spec: &Spec, mut input: Value, protocol: &str) -> String {
        input["release"] = test_release_input();
        json!({"protocol": protocol, "operation": spec.operation, "input": input}).to_string()
    }

    /// Drive to a terminal outcome. `answer` sees each statement's JSON.
    pub fn run(spec: &Spec, input: Value, answer: impl FnMut(&Value) -> Answer) -> Run {
        run_with_protocol(spec, input, "truss-host/0.2", answer)
    }

    pub(crate) fn run_with_protocol(
        spec: &Spec,
        input: Value,
        protocol: &str,
        mut answer: impl FnMut(&Value) -> Answer,
    ) -> Run {
        let request = request_with_protocol(spec, input, protocol);
        let mut response: Value = serde_json::from_str(&compile(spec, &request)).unwrap();
        let mut rounds = Vec::new();
        for _ in 0..20 {
            let Some(program) = response.get("program").cloned() else {
                return Run {
                    outcome: response,
                    rounds,
                };
            };
            let statements = program["statements"].as_array().unwrap();
            rounds.push(
                statements
                    .iter()
                    .map(|s| routine(s["sql"].as_str().unwrap()))
                    .collect(),
            );
            let mut results = Vec::new();
            for statement in statements {
                match answer(statement) {
                    Ok(cell) => results.push(json!({"rows": [[cell]]})),
                    Err(state) => {
                        results.push(json!({"error": {"class": "native", "sqlstate": state}}));
                        break;
                    }
                }
            }
            response = serde_json::from_str(&check(
                spec,
                &program.to_string(),
                &json!({"statements": results}).to_string(),
            ))
            .unwrap();
        }
        panic!("did not terminate");
    }
}
