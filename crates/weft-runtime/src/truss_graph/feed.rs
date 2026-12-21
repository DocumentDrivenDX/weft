// SPDX-License-Identifier: MIT OR Apache-2.0
//! `feed.read_after` (CONTRACT-020 section 11).

use super::catalog::Catalog;
use super::history::{
    actor_and_role, edge_history, event_key, probe_edge_history, EdgeCtx, Ev, Hist, Revision,
};
use super::native::{self, decode_base64, FeedFact};
use super::plan::{association, catalog, malformed, Association};
use super::program::{obligation, refusal, Cx, Entry, Flow, Spec};
use super::reads::{self, native_stop, Site};
use super::values::{decode_stored_cell, parse_decimal, EdgeType};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const OPERATION: &str = "feed.read_after";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 12,
    max_request_bytes: 1 << 20,
    normalize,
    plan,
};

const MEMBERS: [&str; 4] = ["after", "limit", "document_ids", "maximum_bytes"];

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let invalid = |message: &str| json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}});
    if input.keys().any(|k| !MEMBERS.contains(&k.as_str())) {
        return Err(invalid("Unknown input member"));
    }
    let text = |name: &str, default: Option<&str>| match input.get(name) {
        None | Some(Value::Null) => Ok(default.map_or(Value::Null, |d| json!(d))),
        Some(Value::String(s)) => Ok(json!(s)),
        Some(_) => Err(invalid(&format!("{name} must be a string"))),
    };
    let documents = match input.get("document_ids") {
        None | Some(Value::Null) => Value::Null,
        Some(Value::Array(items)) if items.iter().all(Value::is_string) => {
            Value::Array(items.clone())
        }
        Some(_) => return Err(invalid("document_ids must be strings")),
    };
    Ok(json!({
        "after": text("after", None)?,
        "limit": text("limit", Some("100"))?,
        "document_ids": documents,
        "maximum_bytes": text("maximum_bytes", Some("8388608"))?,
    }))
}

/// A touched association edge within one transaction.
struct Touch {
    edge_type: EdgeType,
    key: Option<String>,
    association: Association,
    edge: Option<String>,
    object: Option<String>,
}

fn record_touch(
    touched: &mut Vec<Touch>,
    edge_type: &EdgeType,
    key: Option<String>,
    association: &Association,
    side_edge: bool,
    id: &str,
) {
    for entry in touched.iter_mut().rev() {
        if entry.edge_type == *edge_type && entry.key == key {
            let slot = if side_edge {
                &mut entry.edge
            } else {
                &mut entry.object
            };
            if slot.is_none() || slot.as_deref() == Some(id) {
                *slot = Some(id.to_string());
                return;
            }
            break;
        }
    }
    touched.push(Touch {
        edge_type: edge_type.clone(),
        key,
        association: association.clone(),
        edge: side_edge.then(|| id.to_string()),
        object: (!side_edge).then(|| id.to_string()),
    });
}

fn operation_name(raw: &str) -> &'static str {
    match raw {
        "create" => "create",
        "delete" => "delete",
        _ => "update",
    }
}

/// A node change from one fact.
fn node_change(
    catalog_types: &BTreeMap<i64, super::catalog::TypeInfo>,
    fact: &FeedFact,
    event: &Ev,
) -> Flow<Option<Value>> {
    let Some(info) = fact
        .type_id
        .parse::<i64>()
        .ok()
        .and_then(|n| catalog_types.get(&n))
    else {
        return Ok(None);
    };
    let image = event.image()?;
    let mut by_id: BTreeMap<i64, Value> = BTreeMap::new();
    for property in image
        .get("properties")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = super::history::decimal_text(&property["propertyId"])
            .and_then(|t| t.parse::<i64>().ok())
            .ok_or_else(|| obligation("Invalid property id"))?;
        by_id.insert(
            id,
            decode_stored_cell(&property["value"]).map_err(malformed)?,
        );
    }
    let key: Vec<Value> = match &info.primary {
        Some(primary) => primary
            .property_ids
            .iter()
            .map(|id| by_id.get(id).cloned().unwrap_or(Value::Null))
            .collect(),
        None => Vec::new(),
    };
    let mut values: Vec<(String, Value)> = by_id
        .iter()
        .map(|(id, cell)| {
            (
                info.names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.to_string()),
                cell.clone(),
            )
        })
        .collect();
    values.sort_by(|a, b| a.0.cmp(&b.0));
    let origin = event
        .json
        .get("origin")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let (actor, database_role) = actor_and_role(&origin)?;
    Ok(Some(json!({
        "type": info.node_type.to_json(),
        "key": key,
        "id": fact.id,
        "operation": operation_name(event.operation().unwrap_or("")),
        "version": fact.version,
        "values": values.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "actor": actor.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "database_role": database_role,
        "at": fact.at,
        "source": null,
        "target": null,
    })))
}

fn edge_change(edge_type: &EdgeType, key: &str, edge_id: &str, revision: &Revision) -> Value {
    json!({
        "type": edge_type.to_json(),
        "key": [{"kind": "string", "text": key}],
        "id": edge_id,
        "operation": revision.operation,
        "version": revision.version.to_string(),
        "values": revision.values.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "actor": revision.actor.iter().map(|(n, c)| json!([n, c])).collect::<Vec<_>>(),
        "database_role": revision.database_role,
        "at": revision.committed_at,
        "source": revision.source,
        "target": revision.target,
    })
}

/// The association edges of the selected documents, by record type and by relationship.
struct Registry {
    by_record: BTreeMap<i64, (EdgeType, Association)>,
    by_relation: BTreeMap<i64, (EdgeType, Association)>,
    omitted_records: BTreeSet<i64>,
}

fn register(cx: &mut Cx<'_>, catalog: &Catalog, selected: &[String]) -> Flow<Registry> {
    // Offer every pin the registration will consult, so they arrive in one round.
    for module in catalog
        .modules
        .iter()
        .filter(|m| selected.contains(&m.document_id))
    {
        for relation in module
            .relationships
            .iter()
            .filter(|r| r.association_type_id.is_some())
        {
            if let Ok(Some(shape)) = catalog.association_shape(
                &module.document_id,
                &module.module_id,
                &relation.authored_id,
            ) {
                let t = &shape.record_type;
                cx.prefetch(reads::type_reference(
                    &t.document_id,
                    &t.module_id,
                    &t.record_id,
                    cx.release,
                ));
                cx.prefetch(reads::relationship_reference(
                    &module.document_id,
                    &module.module_id,
                    &relation.authored_id,
                    cx.release,
                ));
            }
        }
    }
    let mut registry = Registry {
        by_record: BTreeMap::new(),
        by_relation: BTreeMap::new(),
        omitted_records: BTreeSet::new(),
    };
    for module in catalog
        .modules
        .iter()
        .filter(|m| selected.contains(&m.document_id))
    {
        for relation in &module.relationships {
            let Some(association_type_id) = relation.association_type_id else {
                continue;
            };
            let edge_type = EdgeType {
                document_id: module.document_id.clone(),
                module_id: module.module_id.clone(),
                relationship_id: relation.authored_id.clone(),
            };
            if let Some(found) = association(cx, catalog, &edge_type, Vec::new())? {
                registry
                    .by_record
                    .insert(association_type_id, (edge_type.clone(), found.clone()));
                registry
                    .by_relation
                    .insert(relation.relationship_id, (edge_type, found));
            } else {
                registry.omitted_records.insert(association_type_id);
            }
        }
    }
    Ok(registry)
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let invalid = || refusal("invalid", None, "limit or position");
    let Some(limit) = cx.input["limit"]
        .as_str()
        .and_then(parse_decimal)
        .filter(|n| (1..=1000).contains(n))
    else {
        return Err(invalid());
    };
    let Some(maximum_bytes) = cx.input["maximum_bytes"]
        .as_str()
        .and_then(parse_decimal)
        .filter(|n| *n <= i32::MAX as u128)
    else {
        return Err(invalid());
    };
    let after = cx.input["after"].as_str().map(str::to_string);
    let catalog = catalog(cx)?;
    let documents: Vec<String> = match cx.input["document_ids"]
        .as_array()
        .filter(|a| !a.is_empty())
    {
        Some(items) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        None => {
            let mut ids: Vec<String> = catalog
                .modules
                .iter()
                .map(|m| m.document_id.clone())
                .collect();
            ids.sort();
            ids.dedup();
            ids
        }
    };
    let types = catalog.types();
    let registry = register(cx, &catalog, &documents)?;
    let read = reads::read_after(
        after.as_deref(),
        &limit.to_string(),
        &documents,
        &maximum_bytes.to_string(),
        cx.release,
    );
    let (transactions, next) = match cx.read(read)? {
        Entry::Native(sqlstate) => return Err(native_stop(Site::Feed, &sqlstate)),
        Entry::Cell(Some(cell)) => native::decode_feed_page(&cell).map_err(malformed)?,
        Entry::Cell(None) => return Err(obligation("Feed page required")),
    };
    // Pass one (no reads): node changes and the touched association edges of each transaction.
    let mut planned: Vec<(Vec<Value>, Vec<Touch>)> = Vec::new();
    for transaction in &transactions {
        let (mut changes, mut touched) = (Vec::new(), Vec::new());
        for fact in &transaction.facts {
            let bytes = decode_base64(&fact.event_base64).map_err(malformed)?;
            let text =
                std::str::from_utf8(&bytes).map_err(|_| obligation("Feed event is not text"))?;
            let json = weft_core::json::checked_json_bounded(
                text,
                bytes.len().max(1),
                128,
                bytes.len().max(1),
            )
            .map_err(|_| obligation("Feed event is not JSON"))?;
            let event = Ev {
                xid: transaction
                    .writer_xid
                    .parse()
                    .map_err(|_| obligation("Invalid writer xid"))?,
                seq: fact.seq.parse().map_err(|_| obligation("Invalid seq"))?,
                json,
            };
            if !event.semantic() {
                continue;
            }
            let type_id: i64 = fact
                .type_id
                .parse()
                .map_err(|_| obligation("Invalid type id"))?;
            if fact.kind == "e" {
                if let Some((edge_type, found)) = registry.by_relation.get(&type_id) {
                    record_touch(
                        &mut touched,
                        edge_type,
                        event_key(&event, found)?,
                        found,
                        true,
                        &fact.id,
                    );
                }
                continue;
            }
            if let Some((edge_type, found)) = registry.by_record.get(&type_id) {
                record_touch(
                    &mut touched,
                    edge_type,
                    event_key(&event, found)?,
                    found,
                    false,
                    &fact.id,
                );
                continue;
            }
            if registry.omitted_records.contains(&type_id) {
                continue;
            }
            if let Some(change) = node_change(&types, fact, &event)? {
                changes.push(change);
            }
        }
        planned.push((changes, touched));
    }
    // Offer the history reads of every touched edge, level by level as the cache allows.
    for (_, touched) in &planned {
        for slot in touched {
            probe_edge_history(
                cx,
                &catalog,
                &slot.edge_type,
                &slot.association,
                slot.edge.as_deref(),
                slot.object.as_deref(),
            );
        }
    }
    let mut ctx = EdgeCtx::default();
    let mut histories: BTreeMap<(String, Option<String>, Option<String>), Vec<Revision>> =
        BTreeMap::new();
    let mut out = Vec::new();
    for (transaction, (mut changes, touched)) in transactions.iter().zip(planned) {
        for slot in &touched {
            let cache_key = (
                format!(
                    "{}\0{}\0{}",
                    slot.edge_type.document_id,
                    slot.edge_type.module_id,
                    slot.edge_type.relationship_id
                ),
                slot.edge.clone(),
                slot.object.clone(),
            );
            if !histories.contains_key(&cache_key) {
                let history: Hist<Vec<Revision>> = edge_history(
                    cx,
                    &catalog,
                    &slot.edge_type,
                    &slot.association,
                    slot.edge.clone(),
                    slot.object.clone(),
                    &mut ctx,
                )?;
                match history {
                    Ok(revisions) => {
                        histories.insert(cache_key.clone(), revisions);
                    }
                    Err(reason) => {
                        let code = if reason == "authorization" {
                            "authorization_denied"
                        } else {
                            "invalid"
                        };
                        return Err(refusal(
                            code,
                            None,
                            &format!("history_unavailable:{reason}"),
                        ));
                    }
                }
            }
            let edge_id = match &slot.edge {
                Some(id) => id.clone(),
                None => {
                    let record = &slot.association.shape.record_type;
                    slot.object
                        .as_ref()
                        .and_then(|object| {
                            ctx.edge_of.get(&(
                                record.document_id.clone(),
                                record.module_id.clone(),
                                record.record_id.clone(),
                                object.clone(),
                            ))
                        })
                        .cloned()
                        .unwrap_or_default()
                }
            };
            let key = slot
                .key
                .as_deref()
                .ok_or_else(|| obligation("Association key missing"))?;
            for revision in &histories[&cache_key] {
                if revision.revision == transaction.writer_xid {
                    changes.push(edge_change(&slot.edge_type, key, &edge_id, revision));
                }
            }
        }
        out.push(json!({"position": transaction.position, "changes": changes}));
    }
    Ok(json!({"kind": "page", "next": next, "transactions": out}))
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
    use crate::truss_graph::history::tests::{
        edge_db, edge_image, ev, node_image, record_image, Db,
    };
    use crate::truss_graph::native::b64;
    use crate::truss_graph::plan::harness::{routine, run, Answer, Run};

    fn leak(state: &str) -> &'static str {
        Box::leak(state.to_string().into_boxed_str())
    }

    fn fact(seq: &str, kind: &str, type_id: &str, id: &str, version: &str, event: &Value) -> Value {
        json!({"seq": seq, "at": "2026-01-02T00:00:00.000000Z", "kind": kind, "typeId": type_id, "id": id, "version": version,
               "eventBase64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, event.to_string().as_bytes())})
    }

    fn page(transactions: Vec<Value>, next: &str) -> Answer {
        Ok(Some(b64(
            &json!({"transactions": transactions, "next": next}),
        )))
    }

    fn transaction(xid: &str, facts: Vec<Value>) -> Value {
        json!({"writerXid": xid, "position": format!("truss-graph-feed/0.1:{xid}"), "facts": facts})
    }

    fn go(input: Value, db: &mut Db, feed: Answer, rel_pin: bool) -> Run {
        run(&SPEC, input, |s| {
            match routine(s["sql"].as_str().unwrap()).as_str() {
                "person_graph_read_after" => {
                    db.statements.push(s.clone());
                    feed.clone()
                }
                "person_group_relationship_reference" if !rel_pin => Ok(None),
                _ => db.answer(s),
            }
        })
    }

    fn node_event() -> Value {
        ev(
            "8110",
            "1",
            "create",
            "1",
            node_image(
                "zed",
                vec![json!({"propertyId": "77", "value": {"kind": "boolean", "value": false}})],
                "t",
            ),
            "z",
        )
    }

    fn knows_object() -> Value {
        ev(
            "8110",
            "5",
            "metadata",
            "2",
            record_image("e1", "2", "t"),
            "a2",
        )
    }

    fn knows_edge() -> Value {
        ev(
            "8110",
            "6",
            "metadata",
            "2",
            edge_image("e1", "11", "t"),
            "a2",
        )
    }

    #[test]
    fn a_transaction_yields_node_changes_then_one_edge_change_per_touched_edge() {
        let mut db = edge_db();
        let facts = vec![
            fact("1", "o", "4", "30", "1", &node_event()),
            fact("5", "o", "5", "13", "2", &knows_object()),
            fact("6", "e", "8", "12", "2", &knows_edge()),
            fact(
                "7",
                "o",
                "4",
                "31",
                "1",
                &json!({"xid": "8110", "seq": "7", "operation": "audit", "eventVersion": "1"}),
            ),
            fact("8", "o", "99", "32", "1", &node_event()),
            fact("9", "e", "9", "33", "1", &knows_edge()),
        ];
        let run = go(
            json!({"limit": "10"}),
            &mut db,
            page(
                vec![transaction("8110", facts)],
                "truss-graph-feed/0.1:8110",
            ),
            true,
        );
        let value = &run.outcome["value"];
        assert_eq!(value["kind"], "page", "{}", run.outcome);
        assert_eq!(value["next"], "truss-graph-feed/0.1:8110");
        let changes = value["transactions"][0]["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0]["type"]["record_id"], "Person");
        assert_eq!(
            changes[0]["key"],
            json!([{"kind": "string", "text": "zed"}])
        );
        assert_eq!(changes[0]["id"], "30");
        assert_eq!(changes[0]["operation"], "create");
        assert_eq!(changes[0]["version"], "1");
        assert_eq!(changes[0]["at"], "2026-01-02T00:00:00.000000Z");
        let names: Vec<&str> = changes[0]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v[0].as_str().unwrap())
            .collect();
        assert_eq!(names, ["77", "id"]);
        assert_eq!(changes[1]["type"]["relationship_id"], "Knows");
        assert_eq!(changes[1]["key"], json!([{"kind": "string", "text": "e1"}]));
        assert_eq!(changes[1]["id"], "12");
        assert_eq!(changes[1]["operation"], "update");
        assert_eq!(changes[1]["version"], "3");
        assert_eq!(
            changes[1]["source"]["key"],
            json!([{"kind": "string", "text": "alice"}])
        );
        assert!(run.rounds.len() <= 8, "{:?}", run.rounds);
    }

    #[test]
    fn an_object_only_fact_finds_its_edge_through_the_partner_read() {
        let mut db = edge_db();
        db.partners
            .insert(("e".into(), "8100".into()), Ok(Some("12".into())));
        let facts = vec![fact("5", "o", "5", "13", "2", &knows_object())];
        let run = go(
            json!({}),
            &mut db,
            page(vec![transaction("8110", facts)], "p"),
            true,
        );
        let changes = run.outcome["value"]["transactions"][0]["changes"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(changes.len(), 1, "{}", run.outcome);
        assert_eq!(changes[0]["id"], "12", "the edge id comes from the pair");
        assert_eq!(changes[0]["version"], "3");
        assert!(run.rounds.len() <= 8, "{:?}", run.rounds);
    }

    #[test]
    fn touches_pair_by_key_and_split_when_an_id_differs() {
        let association = Association {
            shape: crate::truss_graph::catalog::Catalog::from_payload(
                &crate::truss_graph::catalog::fixture_catalog(),
            )
            .unwrap()
            .association_shape("adoc", "m", "Knows")
            .unwrap()
            .unwrap(),
            record_pin: "r".into(),
            relationship_pin: "p".into(),
        };
        let et = EdgeType {
            document_id: "adoc".into(),
            module_id: "m".into(),
            relationship_id: "Knows".into(),
        };
        let mut touched = Vec::new();
        record_touch(&mut touched, &et, Some("k".into()), &association, true, "1");
        record_touch(
            &mut touched,
            &et,
            Some("k".into()),
            &association,
            false,
            "2",
        );
        assert_eq!(touched.len(), 1);
        assert_eq!(
            (touched[0].edge.as_deref(), touched[0].object.as_deref()),
            (Some("1"), Some("2"))
        );
        // The same key again with a new edge id (delete and recreate) is a new entry.
        record_touch(&mut touched, &et, Some("k".into()), &association, true, "3");
        assert_eq!(touched.len(), 2);
        // A different key is independent; the nearest matching entry decides.
        record_touch(&mut touched, &et, Some("z".into()), &association, true, "9");
        record_touch(
            &mut touched,
            &et,
            Some("k".into()),
            &association,
            false,
            "4",
        );
        assert_eq!(touched.len(), 3);
        assert_eq!(touched[1].object.as_deref(), Some("4"));
    }

    #[test]
    fn a_missing_pin_leaves_the_association_unregistered() {
        let mut db = edge_db();
        let facts = vec![fact("6", "e", "8", "12", "2", &knows_edge())];
        let run = go(
            json!({}),
            &mut db,
            page(vec![transaction("8110", facts)], "p"),
            false,
        );
        assert_eq!(
            run.outcome["value"]["transactions"][0]["changes"],
            json!([])
        );
    }

    #[test]
    fn a_missing_pin_omits_an_association_object_fact() {
        let mut db = edge_db();
        let facts = vec![fact("5", "o", "5", "13", "2", &knows_object())];
        let run = go(
            json!({}),
            &mut db,
            page(vec![transaction("8110", facts)], "p"),
            false,
        );
        assert_eq!(
            run.outcome["value"]["transactions"][0]["changes"],
            json!([])
        );
    }

    #[test]
    fn truss_native_pin_failure_fails_the_feed_page() {
        let mut db = edge_db();
        let facts = vec![fact("6", "e", "8", "12", "2", &knows_edge())];
        let feed = page(vec![transaction("8110", facts)], "p");
        let run = run(&SPEC, json!({}), |s| {
            match routine(s["sql"].as_str().unwrap()).as_str() {
                "person_graph_read_after" => feed.clone(),
                "person_group_relationship_reference" => Err("XX000"),
                _ => db.answer(s),
            }
        });
        assert_eq!(
            run.outcome,
            json!({"outcome": "error", "class": "native", "sqlstate": "XX000", "message": "Truss relationship reference failed"})
        );
    }

    #[test]
    fn feed_and_history_errors() {
        for (state, code, message) in [
            ("P1403", "authorization_denied", "P1403"),
            ("22023", "invalid", "22023"),
            ("54000", "invalid", "54000"),
            ("55P03", "catalog_changed", "55P03"),
        ] {
            let mut db = edge_db();
            let run = go(json!({}), &mut db, Err(leak(state)), true);
            assert_eq!(
                run.outcome,
                json!({"outcome": "refused", "code": code, "detail": {"message": message}}),
                "{state}"
            );
        }
        let mut db = edge_db();
        assert_eq!(
            go(json!({}), &mut db, Err("XX000"), true).outcome["class"],
            "native"
        );
        for (state, code, message) in [
            (
                "P1403",
                "authorization_denied",
                "history_unavailable:authorization",
            ),
            ("54000", "invalid", "history_unavailable:resource"),
        ] {
            let mut db = edge_db();
            db.events
                .insert(("edge".into(), "12".into()), Err(leak(state)));
            let facts = vec![fact("6", "e", "8", "12", "2", &knows_edge())];
            let run = go(
                json!({}),
                &mut db,
                page(vec![transaction("8110", facts)], "p"),
                true,
            );
            assert_eq!(
                run.outcome,
                json!({"outcome": "refused", "code": code, "detail": {"message": message}}),
                "{state}"
            );
        }
    }

    #[test]
    fn validation_and_statement_parameters() {
        for extra in [
            json!({"limit": "0"}),
            json!({"limit": "1001"}),
            json!({"limit": "x"}),
            json!({"maximum_bytes": "2147483648"}),
        ] {
            let mut db = edge_db();
            let run = go(extra.clone(), &mut db, page(vec![], "p"), true);
            assert!(run.rounds.is_empty(), "{extra}");
            assert_eq!(run.outcome["detail"]["message"], "limit or position");
        }
        let mut db = edge_db();
        let run = go(
            json!({"after": "truss-graph-feed/0.1:5", "limit": "7", "document_ids": ["adoc", "b"]}),
            &mut db,
            page(vec![], "q"),
            true,
        );
        assert_eq!(
            run.outcome["value"],
            json!({"kind": "page", "next": "q", "transactions": []})
        );
        let statement = db
            .statements
            .iter()
            .find(|s| s["sql"].as_str().unwrap().contains("read_after"))
            .unwrap();
        let values: Vec<&str> = statement["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["value"].as_str().unwrap())
            .collect();
        assert_eq!(
            values[..4],
            ["truss-graph-feed/0.1:5", "7", "[\"adoc\",\"b\"]", "8388608"]
        );
        let mut db = edge_db();
        let _ = go(json!({}), &mut db, page(vec![], "q"), true);
        let statement = db
            .statements
            .iter()
            .find(|s| s["sql"].as_str().unwrap().contains("read_after"))
            .unwrap();
        assert_eq!(statement["params"][1]["value"], "[\"adoc\"]");
    }
}
