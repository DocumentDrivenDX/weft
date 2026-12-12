// SPDX-License-Identifier: MIT OR Apache-2.0
//! Fresh Truss install. Preserve release order, including the two split units.
use super::{
    admin::*,
    copy::has_members,
    program::{self, Cx, Flow, Spec},
};
use serde_json::{json, Map, Value};

pub const OPERATION: &str = "installation.install";
const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 2,
    max_request_bytes: 8 << 20,
    normalize,
    plan,
};

fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    if !has_members(
        input,
        &[
            "release",
            "files",
            "key_reuse",
            "owner_role",
            "registrar_role",
        ],
    ) {
        return Err(invalid());
    }
    let role = |key: &str| text(&input[key], 63).filter(|s| !s.starts_with("pg_"));
    let (Some(owner), Some(registrar)) = (role("owner_role"), role("registrar_role")) else {
        return Err(program::refused_envelope(
            "invalid_roles",
            "Two native role names required",
        ));
    };
    if owner == registrar {
        return Err(program::refused_envelope(
            "invalid_roles",
            "Roles must differ",
        ));
    }
    let manifest = manifest(&input["release"]).ok_or_else(invalid)?;
    let files = &input["files"];
    let spec = recipe(&manifest, &files["installation.json"]).ok_or_else(invalid)?;
    let settings = &spec["settings"];
    let reuse = match input["key_reuse"].as_str() {
        Some(s @ ("allow" | "forbid")) => s,
        _ => return Err(invalid()),
    };
    if !settings.is_object() || settings["layoutProfile"] != manifest["layoutProfile"] {
        return Err(invalid());
    }
    let file = |name: &str| verified(&manifest, name, &files[name]).ok_or_else(invalid);
    let mut ddl = String::new();
    let mut bracketed = false;
    for item in spec["units"].as_array().ok_or_else(invalid)? {
        let name = item["file"].as_str().ok_or_else(invalid)?;
        let mut unit = file(name)?;
        if !has_members(item.as_object().ok_or_else(invalid)?, &["file", "startAt"]) {
            return Err(invalid());
        }
        if !item["startAt"].is_null() {
            let mark = text(&item["startAt"], 16384).ok_or_else(invalid)?;
            unit = &unit[unit.find(mark).ok_or_else(invalid)?..];
        }
        if name == "groups.sql" {
            if bracketed || !item["startAt"].is_null() {
                return Err(invalid());
            }
            bracketed = true;
            ddl.push_str("a := clock_timestamp();\n");
        }
        ddl.push_str(&format!("EXECUTE {};\n", quote(unit)));
        if name == "groups.sql" {
            ddl.push_str("b := clock_timestamp();\n");
        }
    }
    if !bracketed {
        return Err(invalid());
    }
    let mut public = vec![];
    for name in [
        "person-entrypoints.json",
        "temporal-person-entrypoints.json",
    ] {
        let spec: Value = serde_json::from_str(file(name)?).map_err(|_| invalid())?;
        if spec["interfaceVersion"] != "truss-person-invocations/0.2" {
            return Err(invalid());
        }
        for f in spec["functions"].as_array().ok_or_else(invalid)? {
            let (_, args) = f["signature"]
                .as_str()
                .and_then(|s| s.split_once('('))
                .ok_or_else(invalid)?;
            public.push(format!(
                "truss.{}({args}",
                f["publicName"].as_str().ok_or_else(invalid)?
            ));
        }
    }
    let release = quote(text(&manifest["releaseId"], 4096).ok_or_else(invalid)?);
    let preflight = format!(
        include_str!("install_check.sql"),
        owner = quote(owner),
        registrar = quote(registrar),
        baseline = manifest["postgresVersion"]
            .as_str()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(invalid)?,
        release = release,
        layout = quote(&manifest["layoutProfile"].to_string())
    );
    let body = format!(
        include_str!("install.sql"),
        owner = quote(owner),
        registrar = quote(registrar),
        ddl = ddl,
        release = release,
        reuse = reuse,
        settings = quote(&settings.to_string()),
        public = quote(&public.join(", ")),
        client = quote(&signatures(&spec, "registrar")?.join(", ")),
        admin = quote(&signatures(&spec, "administrator")?.join(", ")),
        relations = spec["relations"]
            .as_str()
            .ok_or_else(invalid)?
            .trim_end_matches(';'),
        initializer = quote(
            manifest["files"]["groups.sql"]
                .as_str()
                .ok_or_else(invalid)?
        ),
        installer = quote(
            manifest["files"]["../_initialization_custody.py"]
                .as_str()
                .ok_or_else(invalid)?
        )
    );
    Ok(json!({"commands":[format!("DO {}",quote(&preflight)),format!("DO {}",quote(&body))]}))
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    if cell(
        OPERATION,
        select(cx, "ready", "SELECT 'ready'::pg_catalog.text")?,
    )? != "ready"
    {
        return Err(program::obligation("Installation readiness required"));
    }
    let id = cell(OPERATION,select(
        cx, "installed",
        "SELECT installation_id::pg_catalog.text FROM ONLY truss.catalog_runtime_installation WHERE singleton",
    )?)?;
    if !uuid(&id) {
        return Err(program::obligation("Installation identity required"));
    }
    Ok(json!({"kind":"installed","installation_id":id}))
}

pub fn compile_json(request: &str) -> String {
    program::compile(&SPEC, request)
}
pub fn check_json(p: &str, r: &str) -> String {
    program::check(&SPEC, p, r)
}
