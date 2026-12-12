// SPDX-License-Identifier: MIT OR Apache-2.0
//! Trusted administration of module policy and routine grants.
use super::{
    admin::*,
    copy::has_members,
    program::{self, Cx, Flow, Spec, Stop},
    statement::Statement,
};
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "module_access.grant";
const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 2,
    max_request_bytes: 8 << 20,
    normalize,
    plan,
};

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    if !has_members(input, &["release", "installation_base64", "grants"]) {
        return Err(invalid());
    }
    let grants = input["grants"]
        .as_array()
        .filter(|v| (1..=512).contains(&v.len()))
        .ok_or_else(invalid)?;
    for g in grants {
        if !has_members(
            g.as_object().ok_or_else(invalid)?,
            &["document_id", "module_id", "reader_role", "writer_role"],
        ) || text(&g["document_id"], 4096).is_none()
            || text(&g["module_id"], 4096).is_none()
            || text(&g["reader_role"], 63).is_none()
            || text(&g["writer_role"], 63).is_none()
            || g["reader_role"] == g["writer_role"]
        {
            return Err(invalid());
        }
    }
    let manifest = manifest(&input["release"]).ok_or_else(invalid)?;
    let raw = decoded(&input["installation_base64"]).ok_or_else(invalid)?;
    let spec = recipe(&manifest, &Value::String(raw)).ok_or_else(invalid)?;
    let list = |name| signatures(&spec, name).map(|v| quote(&v.join(", ")));
    let batch = input["grants"].to_string();
    let lock = format!(
        include_str!("grant_lock.sql"),
        release = quote(manifest["releaseId"].as_str().ok_or_else(invalid)?)
    );
    let write = format!(
        include_str!("grant.sql"),
        batch = quote(&batch),
        reader = list("reader")?,
        writer = list("writer")?,
        all_writers = list("allWriters")?,
        closed = list("closedWriter")?
    );
    Ok(
        json!({"count":grants.len(),"batch":batch,"commands":[format!("DO {}",quote(&lock)),format!("DO {}",quote(&write))]}),
    )
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let raw = cell(
        OPERATION,
        cx.effect("validate", || Statement {
            sql: include_str!("grant_check.sql").into(),
            params: vec![cx.input["batch"].as_str().unwrap_or_default().into()],
        })?,
    )?;
    let malformed = || program::obligation("Invalid grant result");
    let errors =
        weft_core::json::checked_json_bounded(&raw, 1 << 20, 8, 16384).map_err(|_| malformed())?;
    let errors = errors.as_array().ok_or_else(malformed)?;
    if !errors.is_empty() {
        let count = cx.input["count"].as_u64().ok_or_else(malformed)?;
        if errors.iter().any(|e| {
            e.as_object().map(Map::len) != Some(2)
                || !matches!(
                    e["code"].as_str(),
                    Some("duplicate_selection" | "unknown_role" | "unknown_module" | "unsafe_role")
                )
                || !e["index"].as_str().is_some_and(|s| {
                    s.parse::<u64>()
                        .is_ok_and(|n| n < count && n.to_string() == s)
                })
        }) {
            return Err(malformed());
        }
        return Err(Stop::Done(
            json!({"outcome":"refused","code":"invalid_input","detail":{"errors":errors}}),
        ));
    }
    if cell(
        OPERATION,
        select(cx, "grant", "SELECT 'granted'::pg_catalog.text")?,
    )? != "granted"
    {
        return Err(malformed());
    }
    Ok(json!({"kind":"granted"}))
}

pub fn compile_json(request: &str) -> String {
    program::compile(&SPEC, request)
}
pub fn check_json(p: &str, r: &str) -> String {
    program::check(&SPEC, p, r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    #[test]
    fn command_and_readback_are_one_checked_effect() {
        let recipe = json!({"interfaceVersion":"truss-installation/1",
            "reader":["r()"],"writer":["w()"],"allWriters":["a()"],"closedWriter":["c()"]})
        .to_string();
        let manifest = json!({"releaseId":"test","files":{"installation.json":weft_core::json::sha256(recipe.as_bytes())}});
        let request = json!({"protocol":program::PROTOCOL,"operation":OPERATION,"input":{
            "release":{"manifest_base64":STANDARD.encode(manifest.to_string())},
            "installation_base64":STANDARD.encode(recipe),
            "grants":[{"document_id":"d","module_id":"m","reader_role":"read","writer_role":"write"}]}});
        let compiled: Value = serde_json::from_str(&compile_json(&request.to_string())).unwrap();
        let first = &compiled["program"];
        let check = |p: &Value, results: Value| -> Value {
            serde_json::from_str(&check_json(
                &p.to_string(),
                &json!({"statements":results}).to_string(),
            ))
            .unwrap()
        };
        assert_eq!(first["statements"][0]["columns"], 0);
        assert_eq!(
            check(first, json!([{"rows":[["unexpected"]]},{"rows":[["[]"]]}]))["class"],
            "execution_obligation"
        );
        let next = check(first, json!([{"rows":[]},{"rows":[["[]"]]}]));
        let second = &next["program"];
        assert_eq!(second["round"], 2);
        assert!(second.get("setup").is_none());
        assert_eq!(
            check(
                second,
                json!([{"error":{"class":"native","sqlstate":"55P03"}}])
            )["code"],
            "busy"
        );
        assert_eq!(
            check(second, json!([{"rows":[]}]))["class"],
            "execution_obligation"
        );
    }
}
