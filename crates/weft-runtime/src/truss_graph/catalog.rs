// SPDX-License-Identifier: MIT OR Apache-2.0
//! Reader-catalog model (CONTRACT-020 section 4, R1).
//!
//! The reader catalog is `{"catalogRevision":n,"layoutProfile":…,"modules":[M…]}`.
//! This decodes only the members the Python reference reads
//! (`record`, `types`, `association`); everything else is ignored.

use super::values::{Declared, Malformed, NodeType};
use serde_json::Value;
use std::collections::BTreeMap;

const BAD: Malformed = Malformed("Exact reader catalog required");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDef {
    pub type_id: i64,
    pub record_id: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub property_id: i64,
    pub type_id: i64,
    pub name: String,
    pub scalar_type: Option<String>,
    pub cardinality: Option<String>,
    pub nullability: Option<String>,
}

impl Property {
    pub fn declared(&self) -> Declared<'_> {
        Declared {
            scalar_type: self.scalar_type.as_deref(),
            cardinality: self.cardinality.as_deref(),
            nullability: self.nullability.as_deref(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub type_id: i64,
    pub key_id: String,
    pub property_ids: Vec<i64>,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    pub relationship_id: i64,
    pub authored_id: String,
    pub association_type_id: Option<i64>,
    /// `(sourceType, targetType)` pairs; the catalog emits `null` when a
    /// relationship has none.
    pub endpoints: Option<Vec<(i64, i64)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub document_id: String,
    pub module_id: String,
    pub types: Vec<TypeDef>,
    pub properties: Vec<Property>,
    pub keys: Vec<Key>,
    pub relationships: Vec<Relationship>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalog {
    pub modules: Vec<Module>,
}

/// `record(NodeType)`: the first matching record type of the first matching module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub type_id: i64,
    /// That module's properties of the type, in catalog order.
    pub properties: Vec<Property>,
    pub primary: Option<Key>,
}

/// `types()[typeId]`: the node type, its primary key and its property names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeInfo {
    pub node_type: NodeType,
    pub primary: Option<Key>,
    pub names: BTreeMap<i64, String>,
}

/// The catalog-only half of `association(EdgeType)`; the pins come from reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssociationShape {
    pub relation_type_id: i64,
    pub record_type: NodeType,
    pub record_type_id: i64,
    /// The record's properties.
    pub properties: Vec<Property>,
    pub key_name: String,
    pub endpoints: Option<Vec<(i64, i64)>>,
}

fn text(object: &Value, name: &str) -> Result<String, Malformed> {
    object
        .get(name)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or(BAD)
}

fn optional_text(object: &Value, name: &str) -> Option<String> {
    object.get(name).and_then(Value::as_str).map(str::to_string)
}

fn integer(object: &Value, name: &str) -> Result<i64, Malformed> {
    object.get(name).and_then(Value::as_i64).ok_or(BAD)
}

fn list<'a>(object: &'a Value, name: &str) -> Result<&'a Vec<Value>, Malformed> {
    object.get(name).and_then(Value::as_array).ok_or(BAD)
}

impl Catalog {
    /// Decode an R1 payload. The payload needs `catalogRevision`,
    /// `layoutProfile` and `modules`, as `reader_catalog_in_transaction` does.
    pub fn from_payload(payload: &Value) -> Result<Catalog, Malformed> {
        if payload.get("catalogRevision").is_none() || payload.get("layoutProfile").is_none() {
            return Err(BAD);
        }
        let mut modules = Vec::new();
        for module in list(payload, "modules")? {
            let types = list(module, "types")?
                .iter()
                .map(|t| {
                    Ok(TypeDef {
                        type_id: integer(t, "typeId")?,
                        record_id: text(t, "recordId")?,
                        kind: text(t, "kind")?,
                    })
                })
                .collect::<Result<Vec<_>, Malformed>>()?;
            let properties = list(module, "properties")?
                .iter()
                .map(|p| {
                    Ok(Property {
                        property_id: integer(p, "propertyId")?,
                        type_id: integer(p, "typeId")?,
                        name: text(p, "name")?,
                        scalar_type: optional_text(p, "scalarType"),
                        cardinality: optional_text(p, "cardinality"),
                        nullability: optional_text(p, "nullability"),
                    })
                })
                .collect::<Result<Vec<_>, Malformed>>()?;
            let keys = list(module, "keys")?
                .iter()
                .map(|k| {
                    Ok(Key {
                        type_id: integer(k, "typeId")?,
                        key_id: text(k, "keyId")?,
                        property_ids: list(k, "propertyIds")?
                            .iter()
                            .map(|id| id.as_i64().ok_or(BAD))
                            .collect::<Result<_, _>>()?,
                        primary: k.get("primary").and_then(Value::as_bool).ok_or(BAD)?,
                    })
                })
                .collect::<Result<Vec<_>, Malformed>>()?;
            let relationships = list(module, "relationships")?
                .iter()
                .map(|r| {
                    let endpoints = match r.get("endpoints") {
                        Some(Value::Array(pairs)) => Some(
                            pairs
                                .iter()
                                .map(|pair| {
                                    Ok((integer(pair, "sourceType")?, integer(pair, "targetType")?))
                                })
                                .collect::<Result<Vec<_>, Malformed>>()?,
                        ),
                        _ => None,
                    };
                    Ok(Relationship {
                        relationship_id: match r.get("relationshipId") {
                            Some(Value::String(id)) => id.parse().map_err(|_| BAD)?,
                            _ => integer(r, "relationshipId")?,
                        },
                        authored_id: text(r, "authoredId")?,
                        association_type_id: r.get("associationTypeId").and_then(Value::as_i64),
                        endpoints,
                    })
                })
                .collect::<Result<Vec<_>, Malformed>>()?;
            modules.push(Module {
                document_id: text(module, "documentId")?,
                module_id: text(module, "moduleId")?,
                types,
                properties,
                keys,
                relationships,
            });
        }
        Ok(Catalog { modules })
    }

    /// `_record`: the first module with the document and module, and in it the
    /// first record-kind type with that record id.
    pub fn record(&self, node_type: &NodeType) -> Option<Record> {
        for module in &self.modules {
            if module.document_id != node_type.document_id
                || module.module_id != node_type.module_id
            {
                continue;
            }
            for selected in &module.types {
                if selected.kind == "record" && selected.record_id == node_type.record_id {
                    let type_id = selected.type_id;
                    return Some(Record {
                        type_id,
                        properties: module
                            .properties
                            .iter()
                            .filter(|p| p.type_id == type_id)
                            .cloned()
                            .collect(),
                        primary: module
                            .keys
                            .iter()
                            .find(|k| k.type_id == type_id && k.primary)
                            .cloned(),
                    });
                }
            }
        }
        None
    }

    /// `_types`: every record type of every module; a later module overwrites
    /// an earlier one.
    pub fn types(&self) -> BTreeMap<i64, TypeInfo> {
        let mut types = BTreeMap::new();
        for module in &self.modules {
            for selected in module.types.iter().filter(|t| t.kind == "record") {
                let type_id = selected.type_id;
                types.insert(
                    type_id,
                    TypeInfo {
                        node_type: NodeType {
                            document_id: module.document_id.clone(),
                            module_id: module.module_id.clone(),
                            record_id: selected.record_id.clone(),
                        },
                        primary: module
                            .keys
                            .iter()
                            .find(|k| k.type_id == type_id && k.primary)
                            .cloned(),
                        names: module
                            .properties
                            .iter()
                            .filter(|p| p.type_id == type_id)
                            .map(|p| (p.property_id, p.name.clone()))
                            .collect(),
                    },
                );
            }
        }
        types
    }

    /// Steps 1 and 2 of `association(EdgeType)`: the first module with the edge
    /// type's document and module, its relationship, and the association record.
    /// `Err` is a catalog inconsistency (the reference raises).
    pub fn association_shape(
        &self,
        document_id: &str,
        module_id: &str,
        relationship_id: &str,
    ) -> Result<Option<AssociationShape>, Malformed> {
        for module in &self.modules {
            if module.document_id != document_id || module.module_id != module_id {
                continue;
            }
            let Some(relation) = module
                .relationships
                .iter()
                .find(|r| r.authored_id == relationship_id)
            else {
                return Ok(None);
            };
            let Some(association_type_id) = relation.association_type_id else {
                return Ok(None);
            };
            let types = self.types();
            let Some(info) = types.get(&association_type_id) else {
                return Ok(None);
            };
            let Some(primary) = info.primary.as_ref().filter(|k| k.property_ids.len() == 1) else {
                return Ok(None);
            };
            let Some(record) = self.record(&info.node_type) else {
                return Ok(None);
            };
            let key_name = info
                .names
                .get(&primary.property_ids[0])
                .cloned()
                .ok_or(BAD)?;
            return Ok(Some(AssociationShape {
                relation_type_id: relation.relationship_id,
                record_type: info.node_type.clone(),
                record_type_id: association_type_id,
                properties: record.properties,
                key_name,
                endpoints: relation.endpoints.clone(),
            }));
        }
        Ok(None)
    }
}

#[cfg(test)]
pub(crate) fn fixture_catalog() -> Value {
    // Shaped like `truss.reader_catalog` output (reader.sql): ids are JSON
    // integers, `endpoints` and `associationTypeId` as built there.
    serde_json::json!({
        "catalogRevision": 2,
        "layoutProfile": {"identity": "truss-layout", "version": "0.1", "sha256": "ab"},
        "modules": [
            {"documentId": "adoc", "moduleId": "m", "documentRevision": 1, "documentSha256": "x", "sourceCatalogRevision": 1,
             "types": [
                {"typeId": 4, "recordId": "Person", "kind": "record", "provisional": false},
                {"typeId": 5, "recordId": "Knows", "kind": "record", "provisional": false},
                {"typeId": 6, "recordId": "Tag", "kind": "enum", "provisional": false},
                {"typeId": 7, "recordId": "Loose", "kind": "record", "provisional": false}],
             "properties": [
                {"propertyId": 10, "typeId": 4, "fieldId": "id", "name": "id", "scalarType": "string", "nullability": "required", "cardinality": "one", "itemDefinition": null},
                {"propertyId": 11, "typeId": 4, "fieldId": "age", "name": "age", "scalarType": "integer", "nullability": "nullable", "cardinality": "one", "itemDefinition": null},
                {"propertyId": 12, "typeId": 4, "fieldId": "score", "name": "score", "scalarType": "decimal", "nullability": "nullable", "cardinality": "one", "itemDefinition": null},
                {"propertyId": 20, "typeId": 5, "fieldId": "key", "name": "key", "scalarType": "string", "nullability": "required", "cardinality": "one", "itemDefinition": null},
                {"propertyId": 21, "typeId": 5, "fieldId": "weight", "name": "weight", "scalarType": "decimal", "nullability": "required", "cardinality": "one", "itemDefinition": null},
                {"propertyId": 30, "typeId": 7, "fieldId": "x", "name": "x", "scalarType": "string", "nullability": "required", "cardinality": "one", "itemDefinition": null}],
             "keys": [
                {"typeId": 4, "keyId": "person-primary", "keyNumber": 1, "propertyIds": [10], "primary": true},
                {"typeId": 4, "keyId": "person-alt", "keyNumber": 2, "propertyIds": [11, 10], "primary": false},
                {"typeId": 5, "keyId": "knows-primary", "keyNumber": 1, "propertyIds": [20], "primary": true}],
             "relationships": [
                {"relationshipId": 8, "authoredId": "Knows", "name": "Knows", "sourceMin": 0, "sourceMax": null, "targetMin": 0, "targetMax": null, "directed": true,
                 "endpoints": [{"sourceType": 4, "targetType": 4}], "associationTypeId": 5},
                {"relationshipId": 9, "authoredId": "Plain", "name": "Plain", "sourceMin": 0, "sourceMax": null, "targetMin": 0, "targetMax": null, "directed": true,
                 "endpoints": [{"sourceType": 4, "targetType": 4}]}]},
            {"documentId": "adoc", "moduleId": "other", "documentRevision": 1, "documentSha256": "x", "sourceCatalogRevision": 1,
             "types": [{"typeId": 40, "recordId": "Person", "kind": "record", "provisional": false}],
             "properties": [{"propertyId": 100, "typeId": 40, "fieldId": "id", "name": "id", "scalarType": "string", "nullability": "required", "cardinality": "one", "itemDefinition": null}],
             "keys": [{"typeId": 40, "keyId": "p", "keyNumber": 1, "propertyIds": [100], "primary": true}],
             "relationships": []}
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog() -> Catalog {
        Catalog::from_payload(&fixture_catalog()).unwrap()
    }

    fn node(doc: &str, module: &str, record: &str) -> NodeType {
        NodeType {
            document_id: doc.into(),
            module_id: module.into(),
            record_id: record.into(),
        }
    }

    #[test]
    fn record_selects_the_first_record_type_in_the_matching_module() {
        let catalog = catalog();
        let person = catalog.record(&node("adoc", "m", "Person")).unwrap();
        assert_eq!(person.type_id, 4);
        assert_eq!(
            person
                .properties
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["id", "age", "score"]
        );
        assert_eq!(person.primary.unwrap().key_id, "person-primary");
        // A non-record kind, an unknown record, and a mismatched module are unknown.
        assert!(catalog.record(&node("adoc", "m", "Tag")).is_none());
        assert!(catalog.record(&node("adoc", "m", "Nope")).is_none());
        assert!(catalog.record(&node("adoc", "zz", "Person")).is_none());
        assert!(catalog.record(&node("zdoc", "m", "Person")).is_none());
        // No primary key.
        assert!(catalog
            .record(&node("adoc", "m", "Loose"))
            .unwrap()
            .primary
            .is_none());
        // Another module's Person is a different type.
        assert_eq!(
            catalog
                .record(&node("adoc", "other", "Person"))
                .unwrap()
                .type_id,
            40
        );
    }

    #[test]
    fn types_map_by_type_id() {
        let types = catalog().types();
        assert_eq!(types.keys().copied().collect::<Vec<_>>(), [4, 5, 7, 40]);
        assert_eq!(types[&4].node_type, node("adoc", "m", "Person"));
        assert_eq!(types[&4].names[&11], "age");
        assert_eq!(types[&5].primary.as_ref().unwrap().property_ids, [20]);
        assert!(types[&7].primary.is_none());
        // A later module overwrites an earlier one for the same type id.
        let mut payload = fixture_catalog();
        payload["modules"][1]["types"][0]["typeId"] = json!(4);
        payload["modules"][1]["properties"][0]["typeId"] = json!(4);
        let overwritten = Catalog::from_payload(&payload).unwrap().types();
        assert_eq!(overwritten[&4].node_type, node("adoc", "other", "Person"));
    }

    #[test]
    fn association_shape_follows_the_reference() {
        let catalog = catalog();
        let shape = catalog
            .association_shape("adoc", "m", "Knows")
            .unwrap()
            .unwrap();
        assert_eq!(shape.relation_type_id, 8);
        assert_eq!(shape.record_type, node("adoc", "m", "Knows"));
        assert_eq!(shape.record_type_id, 5);
        assert_eq!(shape.key_name, "key");
        assert_eq!(shape.endpoints, Some(vec![(4, 4)]));
        assert_eq!(
            shape
                .properties
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["key", "weight"]
        );
        // A relationship without an association, an unknown one, and an unknown module.
        assert!(catalog
            .association_shape("adoc", "m", "Plain")
            .unwrap()
            .is_none());
        assert!(catalog
            .association_shape("adoc", "m", "Nope")
            .unwrap()
            .is_none());
        assert!(catalog
            .association_shape("adoc", "nope", "Knows")
            .unwrap()
            .is_none());
        // The search stops at the first module with the document and module.
        let mut payload = fixture_catalog();
        let first = payload["modules"][0].clone();
        payload["modules"].as_array_mut().unwrap().push(first);
        payload["modules"][2]["relationships"][0]["authoredId"] = json!("Extra");
        let c = Catalog::from_payload(&payload).unwrap();
        assert!(c.association_shape("adoc", "m", "Extra").unwrap().is_none());
        // An association record without exactly one key property, or without a primary key.
        let mut payload = fixture_catalog();
        payload["modules"][0]["keys"][2]["propertyIds"] = json!([20, 21]);
        assert!(Catalog::from_payload(&payload)
            .unwrap()
            .association_shape("adoc", "m", "Knows")
            .unwrap()
            .is_none());
        let mut payload = fixture_catalog();
        payload["modules"][0]["keys"].as_array_mut().unwrap().pop();
        assert!(Catalog::from_payload(&payload)
            .unwrap()
            .association_shape("adoc", "m", "Knows")
            .unwrap()
            .is_none());
        // A key property with no name is a catalog inconsistency.
        let mut payload = fixture_catalog();
        payload["modules"][0]["keys"][2]["propertyIds"] = json!([99]);
        assert!(Catalog::from_payload(&payload)
            .unwrap()
            .association_shape("adoc", "m", "Knows")
            .is_err());
    }

    #[test]
    fn decoding_requires_the_members_the_reference_reads() {
        for member in ["catalogRevision", "layoutProfile", "modules"] {
            let mut payload = fixture_catalog();
            payload.as_object_mut().unwrap().remove(member);
            assert!(Catalog::from_payload(&payload).is_err(), "{member}");
        }
        let mut payload = fixture_catalog();
        payload["modules"][0]
            .as_object_mut()
            .unwrap()
            .remove("keys");
        assert!(Catalog::from_payload(&payload).is_err());
        let mut payload = fixture_catalog();
        payload["modules"][0]["types"][0]["typeId"] = json!("4");
        assert!(Catalog::from_payload(&payload).is_err());
        assert!(Catalog::from_payload(&json!([])).is_err());
        // A relationship with `endpoints: null` still decodes (no association use).
        let mut payload = fixture_catalog();
        payload["modules"][0]["relationships"][1]["endpoints"] = Value::Null;
        assert_eq!(
            Catalog::from_payload(&payload).unwrap().modules[0].relationships[1].endpoints,
            None
        );
    }
}
