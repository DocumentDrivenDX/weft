// SPDX-License-Identifier: MIT OR Apache-2.0
//! Declared read sets (UMF CONTRACT-090): the tree Weft lowers. Meaning and
//! admission rules belong to UMF; this reads the shape and refuses what it cannot lower.
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub enum Bind {
    Parent(Value),
    Input(String),
    Literal(Value),
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub id: String,
    pub field: Value,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub name: String,
    pub read: String,
    pub bind: BTreeMap<String, Bind>,
    #[serde(default)]
    pub fields: Option<Vec<Value>>,
    pub page: u64,
    #[serde(default)]
    pub more: Option<String>,
    #[serde(default)]
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub rows: u64,
    pub bytes: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReadSet {
    pub id: String,
    pub version: u64,
    pub parameters: Vec<Parameter>,
    pub audience: String,
    pub nodes: Vec<Node>,
    pub limits: Limits,
}

pub fn select(model: &Value, module: &str, id: &str, version: u64) -> Result<ReadSet> {
    let module = model["modules"]
        .as_array()
        .and_then(|modules| modules.iter().find(|m| m["id"] == module))
        .ok_or("read set module absent")?;
    let extension = &module["extensions"]["umf.read-sets"];
    if model["vocabularies"]["umf.read-sets"]["version"] != "0.1.0" {
        return Err("read set vocabulary version unsupported");
    }
    let sets = extension["readSets"]
        .as_array()
        .ok_or("read set extension absent")?;
    let raw = sets
        .iter()
        .find(|s| s["id"] == id && s["version"] == version)
        .ok_or("read set absent")?;
    let set: ReadSet =
        serde_json::from_value(raw.clone()).map_err(|_| "read set shape unsupported")?;
    if set.audience != "person" {
        return Err("read set audience unsupported");
    }
    Ok(set)
}
