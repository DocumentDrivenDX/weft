// SPDX-License-Identifier: MIT OR Apache-2.0
//! Source-only acceptance of a prepared CONTRACT-015 bundle.
use super::{
    admin::*,
    copy::has_members,
    encodings::ascii_json,
    program::{self, Cx, Flow, Spec, Stop},
    statement::Statement,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Map, Value};
use weft_core::json::{checked_json_bounded, sha256};

pub const OPERATION: &str = "catalog.accept";
const SPEC: Spec = Spec {
    operation: OPERATION,
    max_request_bytes: 24 << 20,
    max_rounds: 1,
    normalize,
    plan,
};

fn validation(v: &Value) -> bool {
    v["valid"] == true && v["complete"].is_boolean() && v["diagnostics"].is_array()
}

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    if !has_members(
        input,
        &[
            "release",
            "prepared_base64",
            "documents_base64",
            "capability_profiles_base64",
            "request_key",
        ],
    ) || !input["documents_base64"].is_array()
        || !input["prepared_base64"].is_string()
        || !input["capability_profiles_base64"].is_string()
        || text(&input["request_key"], 1024).is_none()
    {
        return Err(invalid());
    }
    prepare(input)
        .ok_or_else(|| program::refused_envelope("invalid_input", "Invalid prepared catalog"))
}

fn prepare(input: &Map<String, Value>) -> Option<Value> {
    let manifest = manifest(&input["release"])?;
    let profiles = Value::String(decoded(&input["capability_profiles_base64"])?);
    let profiles: Value =
        serde_json::from_str(verified(&manifest, "capability-profiles.json", &profiles)?).ok()?;
    let catalog = profiles["profiles"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == "catalog")?;
    let pin = &catalog["pin"];
    let definition = catalog["definition"].as_str()?;
    if pin["sha256"] != sha256(definition.as_bytes()) {
        return None;
    }

    // The SQL replay key covers the original input bytes. Never round-trip
    // this member through a sorted object or the host's JSON encoder.
    let raw = decoded(&input["prepared_base64"])?;
    let (original, evidence) = raw
        .strip_prefix("{\"input\":")?
        .strip_suffix('}')?
        .split_once(",\"reportEvidence\":")?;
    let accepted = checked_json_bounded(original, 16 << 20, 128, 100000).ok()?;
    let report = checked_json_bounded(evidence, 8 << 20, 128, 1000000).ok()?;
    let pins = accepted["documents"].as_array()?;
    let entries = report["documents"].as_array()?;
    let docs = input["documents_base64"].as_array()?;
    if accepted["interfaceVersion"] != "truss-acceptance-input/0.2.0"
        || report["interfaceVersion"] != "truss-registration-preparation/2.0"
        || report.as_object()?.len() != 2
        || !(1..=512).contains(&pins.len())
        || pins.len() != docs.len()
        || entries.len() != docs.len()
    {
        return None;
    }
    let profile = &accepted["validatorProfile"];
    if !profile.is_object() {
        return None;
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut archive = vec![];
    for ((doc, p), entry) in docs.iter().zip(pins).zip(entries) {
        let source = decoded(doc)?;
        let body = checked_json_bounded(&source, 4 << 20, 128, 1000000).ok()?;
        let id = text(&p["documentId"], 4096)?;
        let rev = text(&p["documentRevision"], 4096)?;
        let hash = sha256(source.as_bytes());
        if !seen.insert(id)
            || body["id"] != id
            || body["umf"] != "0.10.0"
            || p.as_object()?.len() != 5
            || p["artifact"] != json!({"identity":id,"sha256":hash})
            || p["ingress"] != json!({"kind":"native"})
            || &p["umfProfile"] != profile
            || entry["documentId"] != id
            || entry["contentSha256"] != hash
            || !validation(&entry["validation"])
        {
            return None;
        }
        let mut stored = json!({"storageFormat":"truss-catalog-source/2","sourceValidation":entry["validation"],"transition":null});
        if body["vocabularies"]["umf.ddd"]["version"] == "0.1.0" {
            if entry.as_object()?.len() != 5
                || !validation(&entry["dddValidation"])
                || entry["dddProfile"]
                    != json!({"identity":"umf-ddd-document-validation","version":profile["version"],"sha256":profile["sha256"]})
            {
                return None;
            }
            stored["dddProfile"] = entry["dddProfile"].clone();
            stored["dddValidation"] = entry["dddValidation"].clone();
        } else if entry.as_object()?.len() != 3 {
            return None;
        }
        archive.push(json!({"documentId":id,"revision":rev,"umfVersion":"0.10.0","originalText":source,"validation":stored}));
    }
    let summary = ascii_json(
        &json!({"sourceFormat":"truss-registration-summary/2.0","documentValidations":entries,
        "umf":[{"version":"0.10.0","interpretationProfile":profile,"supportedSubset":{
            "identity":format!("{}/{}",pin["identity"].as_str()?,pin["version"].as_str()?),
            "bytesBase64":STANDARD.encode(definition),"sha256":pin["sha256"]}}]}),
    );
    let documents = ascii_json(&Value::Array(archive));
    if summary.len() > 4 << 20 || original.len() + summary.len() + documents.len() + 2 > 16 << 20 {
        return None;
    }
    Some(
        json!({"args":[STANDARD.encode(original),STANDARD.encode(documents),STANDARD.encode(summary),input["request_key"]]}),
    )
}

// Only compatibility rows defined by the registrar can become refusals.
fn violation(v: &Value) -> bool {
    let Some(fields) = v.as_object() else {
        return false;
    };
    let Some(count) = v["affectedObjectCount"]
        .as_str()
        .filter(|s| s.len() <= 19)
        .and_then(super::values::parse_decimal)
        .filter(|n| *n > 0)
    else {
        return false;
    };
    if !v["documentId"].is_string() || !v["moduleId"].is_string() {
        return false;
    }
    match v["rule"].as_str() {
        Some("relationship.min" | "relationship.max") => {
            fields.len() == 6
                && v["relationshipId"].is_string()
                && matches!(v["side"].as_str(), Some("source" | "target"))
        }
        Some("key.duplicate") => {
            fields.len() == 6 && v["recordId"].is_string() && v["keyId"].is_string()
        }
        Some(
            "property.required"
            | "property.scalar_type"
            | "property.facets"
            | "property.retained_name_collision"
            | "property.rebind_value",
        ) => {
            v["recordId"].is_string()
                && v["fieldModuleId"].is_string()
                && v["fieldId"].is_string()
                && (fields.len() == 7
                    || (fields.len() == 8
                        && v["rule"] == "property.facets"
                        && v["storedValues"].as_array().is_some_and(|items| {
                            items.len() as u128 == count
                                && items.iter().all(|item| {
                                    item.as_object().map(Map::len) == Some(2)
                                        && item["text"].is_string()
                                        && item["objectId"]
                                            .as_str()
                                            .and_then(super::values::parse_decimal)
                                            .is_some()
                                })
                        })))
        }
        _ => false,
    }
}

const ACCEPT: &str = r#"WITH result AS MATERIALIZED (
 SELECT *,pg_catalog.convert_from(report_bytes,'UTF8')::pg_catalog.jsonb AS report
 FROM truss.person_catalog_accept_with_keys(pg_catalog.decode($1::text,'base64'),pg_catalog.decode($2::text,'base64'),
 ''::bytea,pg_catalog.decode($3::text,'base64'),'{}'::bytea,$4::text,NULL,false,-1,'[]'::bytea)
)
SELECT CASE
 WHEN violations_bytes IS NOT NULL AND registration_id IS NULL AND report IS NULL AND NOT replayed AND NOT unchanged
 THEN pg_catalog.json_build_object('revision',revision,'violations',pg_catalog.convert_from(violations_bytes,'UTF8')::json)
 WHEN violations_bytes IS NULL AND report->>'revision'=revision AND report->>'registrationId'=registration_id
 AND report->'acceptedInput'=pg_catalog.convert_from(pg_catalog.decode($1::text,'base64'),'UTF8')::jsonb
 THEN pg_catalog.json_build_object('revision',revision,'registration_id',registration_id,'replayed',replayed,'unchanged',unchanged)
END::text FROM result"#;

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let entry = cx.effect("accept", || Statement {
        sql: ACCEPT.into(),
        params: cx.input["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(String::from))
            .collect(),
    })?;
    let malformed = || program::obligation("Invalid acceptance result");
    let raw = cell(OPERATION, entry)?;
    let value = checked_json_bounded(&raw, 48 << 20, 128, 1000000).map_err(|_| malformed())?;
    let revision = value["revision"].as_str().ok_or_else(malformed)?;
    if revision
        .parse::<u32>()
        .ok()
        .filter(|n| *n <= i32::MAX as u32 && n.to_string() == revision)
        .is_none()
    {
        return Err(malformed());
    }
    if value.as_object().map(Map::len) == Some(2)
        && value["violations"]
            .as_array()
            .is_some_and(|v| !v.is_empty() && v.iter().all(violation))
    {
        return Err(Stop::Done(
            json!({"outcome":"refused","code":"compatibility","detail":value}),
        ));
    }
    if revision == "0"
        || value.as_object().map(Map::len) != Some(4)
        || !value["registration_id"].as_str().is_some_and(uuid)
        || !value["replayed"].is_boolean()
    {
        return Err(malformed());
    }
    let kind = if value["unchanged"].as_bool().ok_or_else(malformed)? {
        "unchanged"
    } else {
        "registered"
    };
    Ok(
        json!({"kind":kind,"revision":revision,"registration_id":value["registration_id"],"replayed":value["replayed"]}),
    )
}

pub fn compile_json(request: &str) -> String {
    program::compile(&SPEC, request)
}
pub fn check_json(p: &str, r: &str) -> String {
    program::check(&SPEC, p, r)
}
