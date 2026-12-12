// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared administration protocol (CONTRACT-020 §15).
use super::program::{self, Cx, Entry, Flow};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;

pub(super) const COMMAND: &str = "admin.command";

pub(super) fn operation(name: &str) -> bool {
    matches!(
        name,
        super::install::OPERATION | super::accept::OPERATION | super::grant::OPERATION
    )
}

pub(super) fn invalid() -> Value {
    program::refused_envelope("invalid_request", "Invalid administration input")
}

pub(super) fn text(value: &Value, max: usize) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= max && !s.contains('\0'))
}

pub(super) fn manifest(release: &Value) -> Option<Value> {
    let raw = STANDARD.decode(release["manifest_base64"].as_str()?).ok()?;
    serde_json::from_slice(&raw).ok()
}

pub(super) fn verified<'a>(manifest: &Value, name: &str, value: &'a Value) -> Option<&'a str> {
    let source = value.as_str()?;
    (manifest["files"][name] == weft_core::json::sha256(source.as_bytes())).then_some(source)
}

// No external text can terminate either the command or a nested literal.
pub(super) fn quote(s: &str) -> String {
    let mut tag = "$weft$".to_string();
    while s.contains(&tag) || s.ends_with(&tag[..tag.len() - 1]) {
        tag.insert(1, '_');
    }
    format!("{tag}{s}{tag}")
}

pub(super) fn recipe(manifest: &Value, file: &Value) -> Option<Value> {
    let spec: Value = serde_json::from_str(verified(manifest, "installation.json", file)?).ok()?;
    (spec["interfaceVersion"] == "truss-installation/1").then_some(spec)
}

pub(super) fn signatures(spec: &Value, group: &str) -> Result<Vec<String>, Value> {
    spec[group]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|value| {
            let sig = text(value, 16384).ok_or_else(invalid)?;
            Ok(format!("truss.{sig}"))
        })
        .collect()
}

pub(super) fn select(cx: &mut Cx<'_>, name: &str, sql: &str) -> Flow<Entry> {
    cx.effect(name, || super::statement::Statement {
        sql: sql.into(),
        params: vec![],
    })
}

pub(super) fn decoded(value: &Value) -> Option<String> {
    String::from_utf8(STANDARD.decode(value.as_str()?).ok()?).ok()
}

pub(super) fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

// Native statuses shared by the three administration sites. Keep unrelated
// SQLSTATEs as native errors, including their original state.
pub(super) fn cell(operation: &str, entry: Entry) -> Flow<String> {
    use super::{accept, grant, install};
    let state = match entry {
        Entry::Cell(Some(s)) => return Ok(s),
        Entry::Cell(None) => return Err(program::obligation("Missing administration result")),
        Entry::Native(s) => s,
    };
    let code = match (operation, state.as_str()) {
        (_, "55P03") => "busy",
        (_, "42501" | "P1403" | "WT001") => "unauthorized",
        (install::OPERATION, "25006") => "read_only",
        (install::OPERATION, "WT002") => "unsupported_postgres",
        (install::OPERATION, "WT003") => "role_exists",
        (install::OPERATION, "WT004") => "already_installed",
        (install::OPERATION | grant::OPERATION, "WT005") => "incompatible",
        (install::OPERATION, "WT006" | "WT008" | "WT009" | "WT010") => "incompatible",
        (grant::OPERATION, "42P01" | "42883" | "3F000") => "incompatible",
        (accept::OPERATION, "42P01" | "42883" | "3F000") => "installation",
        (accept::OPERATION, "22023") => "invalid_input",
        (accept::OPERATION, "P1001") => "request_conflict",
        (accept::OPERATION, "54000") => "resource",
        (_, "WT007" | "25006" | "0A000") => "unsupported_profile",
        _ => return Err(program::native_error(&state)),
    };
    let detail = match (operation, state.as_str()) {
        (install::OPERATION, "WT001" | "WT005" | "42501" | "P1403") => "Use Truss's Python installer",
        (install::OPERATION, "WT006") => "Installation ownership, grants or custody check failed",
        (install::OPERATION, "WT008") => "Existing Truss schema is incompatible",
        (install::OPERATION, "WT009") => "Enabled event trigger",
        (install::OPERATION, "WT010") => "Non-built-in role membership",
        _ => &state,
    };
    Err(program::refusal(code, None, detail))
}
