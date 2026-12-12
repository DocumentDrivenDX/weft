// SPDX-License-Identifier: MIT OR Apache-2.0
//! `graph.closure.inspect` (CONTRACT-020 §13): the scoped closure
//! check of the graph interface's write path (Truss `graph_closure.py`,
//! ADR-011 D8).
//!
//! The host supplies the release baseline (routine digests, references, ACL
//! signatures) that Python reads from its package. Weft computes the static
//! call closure, issues catalog reads in one round, and applies the same
//! checks. Nothing is written and no routine of the installation is called.

use super::program::{native_error, obligation, Cx, Entry, Flow, Read, ReadKind, Spec};
use super::statement::Statement;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const OPERATION: &str = "graph.closure.inspect";

pub const SPEC: Spec = Spec {
    operation: OPERATION,
    max_rounds: 2,
    max_request_bytes: 8 << 20,
    normalize,
    plan,
};

/// `GRAPH_ENTRY_ROUTINES` of `graph_closure.py`.
pub const GRAPH_ENTRY_ROUTINES: [&str; 17] = [
    "person_apply_group",
    "person_apply_group_prepared",
    "person_prepare_group",
    "person_recover_group_request",
    "person_group_context",
    "person_group_type_reference",
    "person_group_relationship_reference",
    "person_catalog_revision",
    "person_reader_catalog",
    "person_lookup_string_key",
    "read_history",
    "person_graph_original_request",
    "person_graph_read_after",
    "person_graph_edge_by_key",
    "person_graph_incident_edges",
    "person_graph_association_partner",
    "person_graph_entity_events",
];

const MAX_CELL_BYTES: usize = 16 << 20;
const MAX_LIST: usize = 100_000;

fn invalid(message: &str) -> Value {
    json!({"outcome": "refused", "code": "invalid_request", "detail": {"message": message}})
}

fn strings(value: &Value, what: &str) -> Result<Vec<String>, Value> {
    let items = value
        .as_array()
        .filter(|items| items.len() <= MAX_LIST)
        .ok_or_else(|| invalid(&format!("{what} must be a list of strings")))?;
    items
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|text| !text.is_empty() && !text.contains('\0'))
                .map(str::to_string)
                .ok_or_else(|| invalid(&format!("{what} must be a list of strings")))
        })
        .collect()
}

fn exact<'a>(
    value: &'a Value,
    members: &[&str],
    what: &str,
) -> Result<&'a Map<String, Value>, Value> {
    let object = value
        .as_object()
        .filter(|o| o.len() == members.len() && members.iter().all(|m| o.contains_key(*m)))
        .ok_or_else(|| invalid(&format!("{what} has the wrong members")))?;
    Ok(object)
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Input: `baseline`, `reader_roles`, `writer_roles`, optional `caller_roles`
/// and `entries`. The normalized value fills both optional members.
fn normalize(input: &Map<String, Value>) -> Result<Value, Value> {
    let allowed = [
        "baseline",
        "reader_roles",
        "writer_roles",
        "caller_roles",
        "entries",
        "fixed_body",
    ];
    if input.keys().any(|k| !allowed.contains(&k.as_str()))
        || !["baseline", "reader_roles", "writer_roles"]
            .iter()
            .all(|k| input.contains_key(*k))
    {
        return Err(invalid(
            "Input requires release, baseline, reader_roles and writer_roles",
        ));
    }
    let baseline = &input["baseline"];
    let baseline_object = exact_subset(baseline, &["routines", "implicit", "acl"])?;
    let mut routines = Vec::new();
    for routine in baseline_object["routines"]
        .as_array()
        .filter(|r| r.len() <= MAX_LIST)
        .ok_or_else(|| invalid("baseline routines must be a list"))?
    {
        let object = exact(
            routine,
            &["name", "arguments", "sha256", "references"],
            "baseline routine",
        )?;
        let text = |name: &str| {
            object[name]
                .as_str()
                .filter(|t| !t.contains('\0'))
                .map(str::to_string)
                .ok_or_else(|| invalid("baseline routine text required"))
        };
        let (name, arguments, digest) = (text("name")?, text("arguments")?, text("sha256")?);
        if name.is_empty() || !is_sha256(&digest) {
            return Err(invalid("baseline routine text required"));
        }
        let mut references = strings(&object["references"], "references")?;
        references.sort();
        references.dedup();
        routines.push(json!({
            "name": name, "arguments": arguments, "sha256": digest, "references": references,
        }));
    }
    let mut implicit = strings(&baseline_object["implicit"], "implicit")?;
    implicit.sort();
    implicit.dedup();
    let acl_object = baseline_object["acl"]
        .as_object()
        .filter(|o| {
            o.keys()
                .all(|k| ["public", "reader", "writer"].contains(&k.as_str()))
        })
        .ok_or_else(|| invalid("baseline acl has the wrong members"))?;
    let mut acl = Map::new();
    for category in ["public", "reader", "writer"] {
        let list = match acl_object.get(category) {
            Some(value) => strings(value, "acl")?,
            None => Vec::new(),
        };
        acl.insert(category.into(), json!(list));
    }
    let roles = |name: &str, required: bool| -> Result<Vec<String>, Value> {
        match input.get(name) {
            Some(value) => strings(value, name),
            None if required => Err(invalid("roles required")),
            None => Ok(Vec::new()),
        }
    };
    let entries = match input.get("entries") {
        Some(value) => strings(value, "entries")?,
        None => GRAPH_ENTRY_ROUTINES.iter().map(|s| s.to_string()).collect(),
    };
    let mut normalized = json!({
        "baseline": {"routines": routines, "implicit": implicit, "acl": acl},
        "entries": entries,
        "reader_roles": roles("reader_roles", true)?,
        "writer_roles": roles("writer_roles", true)?,
        "caller_roles": roles("caller_roles", false)?,
    });
    if let Some(body) = input.get("fixed_body") {
        validate_fixed_body(body)?;
        normalized["fixed_body"] = body.clone();
    }
    Ok(normalized)
}

const FIXED_ROUTINE: &str = "graph_changes_answer";
const FIXED_SIGNATURES: [&str; 2] = [
    "graph_changes(text, text, text)",
    "graph_changes_answer(text, oid)",
];

fn validate_fixed_body(body: &Value) -> Result<(), Value> {
    let body = exact(
        body,
        &["routine", "digests", "relations", "functions", "operators"],
        "fixed_body",
    )?;
    let bad = || invalid("Invalid fixed_body");
    if body["routine"] != FIXED_ROUTINE {
        return Err(bad());
    }
    let mut remaining = BTreeSet::from(FIXED_SIGNATURES);
    for digest in body["digests"]
        .as_array()
        .filter(|d| d.len() == 2)
        .ok_or_else(bad)?
    {
        let digest = exact(digest, &["signature", "sha256"], "fixed definition")?;
        if !remaining.remove(digest["signature"].as_str().ok_or_else(bad)?)
            || !digest["sha256"].as_str().is_some_and(is_sha256)
        {
            return Err(bad());
        }
    }
    for category in ["relations", "functions", "operators"] {
        for name in strings(&body[category], category)? {
            let member = if category == "relations" {
                name.as_str()
            } else {
                let (member, _) = name
                    .strip_suffix(')')
                    .and_then(|s| s.split_once('('))
                    .ok_or_else(bad)?;
                member
            };
            if !member
                .split_once('.')
                .is_some_and(|(schema, name)| !schema.is_empty() && !name.is_empty())
            {
                return Err(bad());
            }
        }
    }
    Ok(())
}

fn exact_subset<'a>(value: &'a Value, members: &[&str]) -> Result<&'a Map<String, Value>, Value> {
    exact(value, members, "baseline")
}

fn read(key: &str, kind: ReadKind, sql: &str, params: Vec<String>) -> Read {
    Read {
        key: weft_core::mutation::canonical(&json!([key])),
        kind,
        statement: Statement {
            sql: sql.to_string(),
            params,
        },
    }
}

const OWNER_SQL: &str = "SELECT owner_oid::pg_catalog.text FROM truss.catalog_runtime_installation";

const ROLES_SQL: &str = "SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(r.rolname::pg_catalog.text, r.oid::pg_catalog.text)), '[]'::pg_catalog.jsonb)::pg_catalog.text \
FROM pg_catalog.pg_roles r WHERE r.rolname = ANY(ARRAY(SELECT pg_catalog.jsonb_array_elements_text($1::pg_catalog.jsonb)))";

const ROUTINES_SQL: &str = "SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(\
p.proname::pg_catalog.text, pg_catalog.pg_get_function_identity_arguments(p.oid), \
p.proname || '(' || coalesce((SELECT pg_catalog.string_agg(pg_catalog.format_type(a.t, NULL), ', ' ORDER BY a.i) \
FROM pg_catalog.unnest(p.proargtypes::pg_catalog.oid[]) WITH ORDINALITY a(t, i)), '') || ')', \
pg_catalog.encode(pg_catalog.sha256(pg_catalog.convert_to(pg_catalog.pg_get_functiondef(p.oid), 'UTF8')), 'hex'), \
p.proowner::pg_catalog.text, \
pg_catalog.to_jsonb(coalesce(p.proconfig, ARRAY[]::pg_catalog.text[])), \
(SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(g.grantee::pg_catalog.text, g.privilege_type, \
CASE WHEN g.grantee = 0 THEN 'PUBLIC' ELSE g.grantee::pg_catalog.regrole::pg_catalog.text END, g.is_grantable)), '[]'::pg_catalog.jsonb) \
FROM pg_catalog.aclexplode(coalesce(p.proacl, pg_catalog.acldefault('f', p.proowner))) g))), '[]'::pg_catalog.jsonb)::pg_catalog.text \
FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid = p.pronamespace \
WHERE n.nspname = 'truss' AND p.proname = ANY(ARRAY(SELECT pg_catalog.jsonb_array_elements_text($1::pg_catalog.jsonb)))";

const BODY_SQL: &str = include_str!("closure_body.sql");

fn pinned_routines_sql() -> String {
    // Correlate the read with the result of set_config. The final projection only
    // restores the path after the materialized definitions have been evaluated.
    let routines = ROUTINES_SQL
        .replace(" = ", " OPERATOR(pg_catalog.=) ")
        .replace(" || ", " OPERATOR(pg_catalog.||) ");
    format!(
        "WITH saved AS MATERIALIZED (
            SELECT pg_catalog.current_setting('search_path') AS path
        ), pinned AS MATERIALIZED (
            SELECT path, pg_catalog.set_config('search_path', 'pg_catalog, pg_temp', true) AS active
            FROM saved
        ), definitions AS MATERIALIZED (
            SELECT path, ({routines} AND pinned.active OPERATOR(pg_catalog.=) 'pg_catalog, pg_temp') AS payload
            FROM pinned
        )
        SELECT CASE WHEN pg_catalog.set_config('search_path', path, true) OPERATOR(pg_catalog.=) path
                    THEN payload END
        FROM definitions"
    )
}

const PRIVILEGES_SQL: &str = "SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_object(\
'role', r.name, \
'create', pg_catalog.has_schema_privilege(r.name, 'truss', 'CREATE'), \
'relations', (SELECT coalesce(pg_catalog.jsonb_agg(pg_catalog.jsonb_build_array(c.relname::pg_catalog.text, c.relkind::pg_catalog.text) ORDER BY c.relname), '[]'::pg_catalog.jsonb) \
FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
WHERE n.nspname = 'truss' AND c.relkind IN ('r', 'p', 'v', 'm', 'f', 'S') \
AND (c.relkind = 'S' AND pg_catalog.has_sequence_privilege(r.name, c.oid, 'USAGE, SELECT, UPDATE') \
OR c.relkind <> 'S' AND pg_catalog.has_table_privilege(r.name, c.oid, 'SELECT, INSERT, UPDATE, DELETE, TRUNCATE, REFERENCES, TRIGGER')))\
)), '[]'::pg_catalog.jsonb)::pg_catalog.text \
FROM (SELECT DISTINCT x.name FROM pg_catalog.jsonb_array_elements_text($1::pg_catalog.jsonb) x(name) \
WHERE EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname = x.name)) r";

fn cell_json(entry: Entry) -> Flow<Value> {
    match entry {
        Entry::Native(state) => Err(native_error(&state)),
        Entry::Cell(None) => Err(obligation("Closure catalog read returned no value")),
        Entry::Cell(Some(text)) => {
            weft_core::json::checked_json_bounded(&text, MAX_CELL_BYTES, 128, MAX_CELL_BYTES)
                .map_err(|_| obligation("Invalid closure catalog payload"))
        }
    }
}

type Key = (String, String);

struct Baseline {
    by_name: BTreeMap<String, Vec<(Key, String, Vec<String>)>>,
}

/// `release_closure`: signatures reachable from the entries and the implicit
/// names, over every overload of each referenced name.
fn closure(input: &Value) -> (BTreeMap<Key, String>, Vec<String>) {
    let mut baseline = Baseline {
        by_name: BTreeMap::new(),
    };
    for routine in input["baseline"]["routines"]
        .as_array()
        .expect("normalized")
    {
        let text = |name: &str| routine[name].as_str().expect("normalized").to_string();
        let references = routine["references"]
            .as_array()
            .expect("normalized")
            .iter()
            .map(|r| r.as_str().expect("normalized").to_string())
            .collect();
        baseline.by_name.entry(text("name")).or_default().push((
            (text("name"), text("arguments")),
            text("sha256"),
            references,
        ));
    }
    let list = |value: &Value| -> Vec<String> {
        value
            .as_array()
            .expect("normalized")
            .iter()
            .map(|v| v.as_str().expect("normalized").to_string())
            .collect()
    };
    let entries = list(&input["entries"]);
    let implicit = list(&input["baseline"]["implicit"]);
    let mut seen: BTreeMap<Key, String> = BTreeMap::new();
    let mut pending: Vec<&(Key, String, Vec<String>)> = entries
        .iter()
        .chain(implicit.iter())
        .flat_map(|name| baseline.by_name.get(name).into_iter().flatten())
        .collect();
    let mut missing: Vec<String> = entries
        .iter()
        .filter(|name| !baseline.by_name.contains_key(*name))
        .cloned()
        .collect();
    missing.sort();
    missing.dedup();
    while let Some((key, digest, references)) = pending.pop() {
        if seen.contains_key(key) {
            continue;
        }
        seen.insert(key.clone(), digest.clone());
        for referenced in references {
            pending.extend(baseline.by_name.get(referenced).into_iter().flatten());
        }
    }
    (seen, missing)
}

struct Installed {
    signature: String,
    digest: String,
    owner: String,
    configuration: Vec<String>,
    /// `(grantee oid, privilege, grantee name, grantable)`.
    grants: Vec<(String, String, String, bool)>,
}

fn text_at(row: &Value, index: usize) -> Flow<String> {
    row.get(index)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| obligation("Invalid closure catalog payload"))
}

fn installed_routines(value: &Value) -> Flow<BTreeMap<Key, Installed>> {
    let mut installed = BTreeMap::new();
    for row in value
        .as_array()
        .ok_or_else(|| obligation("Invalid closure catalog payload"))?
    {
        let configuration = row
            .get(5)
            .and_then(Value::as_array)
            .ok_or_else(|| obligation("Invalid closure catalog payload"))?
            .iter()
            .map(|c| c.as_str().map(str::to_string))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| obligation("Invalid closure catalog payload"))?;
        let mut grants = Vec::new();
        for grant in row
            .get(6)
            .and_then(Value::as_array)
            .ok_or_else(|| obligation("Invalid closure catalog payload"))?
        {
            grants.push((
                text_at(grant, 0)?,
                text_at(grant, 1)?,
                text_at(grant, 2)?,
                grant
                    .get(3)
                    .and_then(Value::as_bool)
                    .ok_or_else(|| obligation("Invalid closure catalog payload"))?,
            ));
        }
        installed.insert(
            (text_at(row, 0)?, text_at(row, 1)?),
            Installed {
                signature: text_at(row, 2)?,
                digest: text_at(row, 3)?,
                owner: text_at(row, 4)?,
                configuration,
                grants,
            },
        );
    }
    Ok(installed)
}

const PINNED: [&str; 2] = [
    "search_path=pg_catalog, pg_temp",
    "search_path=\"pg_catalog\", \"pg_temp\"",
];

fn oid_number(oid: &str) -> u64 {
    oid.parse().unwrap_or(u64::MAX)
}

fn list(input: &Value, name: &str) -> Vec<String> {
    input[name]
        .as_array()
        .expect("normalized")
        .iter()
        .map(|v| v.as_str().expect("normalized").to_string())
        .collect()
}

fn plan(cx: &mut Cx<'_>) -> Flow<Value> {
    let input = cx.input;
    let (closure, missing) = closure(input);
    let reader_roles = list(input, "reader_roles");
    let writer_roles = list(input, "writer_roles");
    let caller_roles = list(input, "caller_roles");
    let all_roles: Vec<String> = reader_roles
        .iter()
        .chain(&writer_roles)
        .chain(&caller_roles)
        .cloned()
        .collect();
    let fixed = input.get("fixed_body");
    let mut names: BTreeSet<&str> = closure.keys().map(|(name, _)| name.as_str()).collect();
    if fixed.is_some() {
        names.extend(["graph_changes", FIXED_ROUTINE]);
    }
    let names_json = weft_core::mutation::canonical(&json!(names));
    let roles_json = weft_core::mutation::canonical(&json!(all_roles));

    let owner_read = read("owner", ReadKind::Demanded, OWNER_SQL, vec![]);
    let roles_read = read(
        "roles",
        ReadKind::Prefetchable,
        ROLES_SQL,
        vec![roles_json.clone()],
    );
    let pinned;
    let routines_sql = if fixed.is_some() {
        pinned = pinned_routines_sql();
        &pinned
    } else {
        ROUTINES_SQL
    };
    let routines_read = read(
        "routines",
        ReadKind::Prefetchable,
        routines_sql,
        vec![names_json],
    );
    let privileges_read = read(
        "privileges",
        ReadKind::Prefetchable,
        PRIVILEGES_SQL,
        vec![roles_json],
    );
    for extra in [&roles_read, &routines_read, &privileges_read] {
        cx.prefetch(extra.clone());
    }
    let body_read = fixed.map(|fixed| {
        read(
            "body",
            ReadKind::Prefetchable,
            BODY_SQL,
            vec![
                FIXED_ROUTINE.into(),
                weft_core::mutation::canonical(&fixed["relations"]),
            ],
        )
    });
    if let Some(body) = &body_read {
        cx.prefetch(body.clone());
    }
    let owner = match cx.read(owner_read)? {
        Entry::Native(state) => return Err(native_error(&state)),
        Entry::Cell(None) => return Err(obligation("Installation owner required")),
        Entry::Cell(Some(owner)) => owner,
    };
    let roles_value = cell_json(cx.read(roles_read)?)?;
    let installed = installed_routines(&cell_json(cx.read(routines_read)?)?)?;
    let privileges = cell_json(cx.read(privileges_read)?)?;
    let body = body_read
        .map(|read| cell_json(cx.read(read)?))
        .transpose()?;

    let mut roles: BTreeMap<String, String> = BTreeMap::new();
    for row in roles_value
        .as_array()
        .ok_or_else(|| obligation("Invalid closure catalog payload"))?
    {
        roles.insert(text_at(row, 0)?, text_at(row, 1)?);
    }
    let acl = |category: &str| -> BTreeSet<String> {
        input["baseline"]["acl"][category]
            .as_array()
            .expect("normalized")
            .iter()
            .map(|s| s.as_str().expect("normalized").to_string())
            .collect()
    };
    let (acl_public, acl_reader, acl_writer) = (acl("public"), acl("reader"), acl("writer"));

    let mut problems: Vec<String> = missing
        .iter()
        .map(|name| format!("entry routine {name} is not in the release"))
        .collect();
    for name in &all_roles {
        if !roles.contains_key(name) {
            problems.push(format!("role {name} does not exist"));
        }
    }
    let oids = |names: &[String]| -> BTreeSet<u64> {
        names
            .iter()
            .filter_map(|n| roles.get(n))
            .map(|oid| oid_number(oid))
            .collect()
    };
    let (reader_oids, writer_oids) = (oids(&reader_roles), oids(&writer_roles));
    let owner_number = oid_number(&owner);

    for ((name, arguments), digest) in &closure {
        let label = format!("{name}({arguments})");
        let Some(found) = installed.get(&(name.clone(), arguments.clone())) else {
            problems.push(format!("{label}: not installed"));
            continue;
        };
        if &found.digest != digest {
            problems.push(format!("{label}: definition differs from the release"));
        }
        if found.owner != owner {
            problems.push(format!("{label}: not owned by the installation owner"));
        }
        if !found
            .configuration
            .iter()
            .any(|c| PINNED.contains(&c.as_str()))
        {
            problems.push(format!("{label}: search_path not pinned"));
        }
        let signature = found.signature.as_str();
        let holders: BTreeSet<u64> = found
            .grants
            .iter()
            .filter(|g| g.1 == "EXECUTE")
            .map(|g| oid_number(&g.0))
            .collect();
        let names_of: BTreeMap<u64, &str> = found
            .grants
            .iter()
            .map(|g| (oid_number(&g.0), g.2.as_str()))
            .collect();
        for (grantee, privilege, grantee_name, grantable) in &found.grants {
            if privilege == "EXECUTE" && *grantable && oid_number(grantee) != owner_number {
                problems.push(format!(
                    "{label}: EXECUTE granted to {grantee_name} WITH GRANT OPTION"
                ));
            }
        }
        let public = acl_public.contains(signature);
        if holders.contains(&0) && !public {
            problems.push(format!("{label}: EXECUTE granted to PUBLIC"));
        }
        if !holders.contains(&0) && public {
            problems.push(format!(
                "{label}: release grants PUBLIC EXECUTE, installation does not"
            ));
        }
        for oid in holders.iter().filter(|o| **o != 0 && **o != owner_number) {
            let allowed = (reader_oids.contains(oid) && acl_reader.contains(signature))
                || (writer_oids.contains(oid) && acl_writer.contains(signature));
            if !allowed {
                problems.push(format!(
                    "{label}: EXECUTE held by {} outside the release grants",
                    names_of[oid]
                ));
            }
        }
        for (category, granted, role_oids) in [
            ("reader", &acl_reader, &reader_oids),
            ("writer", &acl_writer, &writer_oids),
        ] {
            if granted.contains(signature) {
                for oid in role_oids.difference(&holders) {
                    problems.push(format!(
                        "{label}: module {category} role oid {oid} lacks the release grant"
                    ));
                }
            }
        }
    }

    let mut by_role: BTreeMap<String, (bool, Vec<(String, String)>)> = BTreeMap::new();
    for row in privileges
        .as_array()
        .ok_or_else(|| obligation("Invalid closure catalog payload"))?
    {
        let role = row
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| obligation("Invalid closure catalog payload"))?;
        let create = row
            .get("create")
            .and_then(Value::as_bool)
            .ok_or_else(|| obligation("Invalid closure catalog payload"))?;
        let mut relations = Vec::new();
        for relation in row
            .get("relations")
            .and_then(Value::as_array)
            .ok_or_else(|| obligation("Invalid closure catalog payload"))?
        {
            relations.push((text_at(relation, 0)?, text_at(relation, 1)?));
        }
        by_role.insert(role.to_string(), (create, relations));
    }
    for name in &all_roles {
        if !roles.contains_key(name) {
            continue;
        }
        let Some((create, relations)) = by_role.get(name) else {
            return Err(obligation("Closure privileges missing for a role"));
        };
        if *create {
            problems.push(format!("role {name} can CREATE in schema truss"));
        }
        for (relation, kind) in relations {
            let what = if kind == "S" { "sequence" } else { "relation" };
            problems.push(format!(
                "role {name} holds a privilege on {what} truss.{relation}"
            ));
        }
    }

    if let Some((fixed, body)) = fixed.zip(body) {
        check_fixed_body(fixed, &body, &installed, &mut problems)?;
    } else if list(input, "entries")
            .iter()
            .any(|name| name == "person_graph_changes")
    {
        problems.push("person_graph_changes: fixed body not checked".into());
    }

    Ok(json!({
        "entries": list(input, "entries"),
        "routines": closure.keys().map(|(n, a)| format!("{n}({a})")).collect::<Vec<_>>(),
        "passed": problems.is_empty(),
        "problems": problems,
    }))
}

fn check_fixed_body(
    fixed: &Value,
    body: &Value,
    installed: &BTreeMap<Key, Installed>,
    problems: &mut Vec<String>,
) -> Flow<()> {
    let bad = || obligation("Invalid fixed body catalog payload");
    let body = body
        .as_object()
        .filter(|body| body.len() == 5)
        .ok_or_else(bad)?;
    for signature in FIXED_SIGNATURES {
        let digest = fixed["digests"]
            .as_array()
            .expect("normalized")
            .iter()
            .find(|entry| entry["signature"] == signature)
            .expect("normalized");
        if !installed
            .values()
            .any(|routine| routine.signature == signature && digest["sha256"] == routine.digest)
        {
            problems.push(format!("{signature}: fixed definition differs"));
        }
    }
    if !body.get("found").and_then(Value::as_bool).ok_or_else(bad)? {
        problems.push(format!("{FIXED_ROUTINE}: no fixed body"));
    }
    let mut unexpected = BTreeSet::new();
    for category in ["relations", "functions", "operators"] {
        let allowed: BTreeSet<_> = fixed[category]
            .as_array()
            .expect("normalized")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for item in body
            .get(category)
            .and_then(Value::as_array)
            .ok_or_else(bad)?
        {
            let name = item
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(bad)?;
            if !allowed.contains(name) {
                unexpected.insert(name);
            }
        }
    }
    problems.extend(
        unexpected
            .into_iter()
            .map(|name| format!("{FIXED_ROUTINE}: uses {name}")),
    );

    let mut expected: BTreeSet<_> = fixed["relations"]
        .as_array()
        .expect("normalized")
        .iter()
        .filter_map(Value::as_str)
        .filter(|name| name.starts_with("truss."))
        .collect();
    let mut not_plain = BTreeSet::new();
    for row in body
        .get("tables")
        .and_then(Value::as_array)
        .ok_or_else(bad)?
    {
        let Some([name, kind, rls, policies, rules]) = row.as_array().map(Vec::as_slice) else {
            return Err(bad());
        };
        let name = name.as_str().ok_or_else(bad)?;
        if !expected.remove(name) {
            return Err(bad());
        }
        let kind = match kind {
            Value::Null => None,
            Value::String(kind) if kind.len() == 1 => Some(kind.as_str()),
            _ => return Err(bad()),
        };
        let rls = rls.as_bool().ok_or_else(bad)?;
        let number = |v: &Value| {
            v.as_str()
                .and_then(super::values::parse_decimal)
                .ok_or_else(bad)
        };
        let (policies, rules) = (number(policies)?, number(rules)?);
        if kind != Some("r") || rls || policies != 0 || rules != 0 {
            not_plain.insert(name);
        }
    }
    if !expected.is_empty() {
        return Err(bad());
    }
    problems.extend(
        not_plain
            .into_iter()
            .map(|name| format!("{name}: not a plain table")),
    );
    Ok(())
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
    use crate::truss_graph::plan::harness::{run, Answer};

    const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn routine(name: &str, arguments: &str, references: &[&str]) -> Value {
        json!({"name": name, "arguments": arguments, "sha256": DIGEST, "references": references})
    }

    fn input() -> Value {
        json!({
            "baseline": {
                "routines": [
                    routine("person_graph_edge_by_key", "a text", &["helper"]),
                    routine("person_graph_edge_by_key", "a text, b text", &[]),
                    routine("helper", "", &["deep"]),
                    routine("deep", "", &[]),
                    routine("trigger_fn", "", &[]),
                    routine("unrelated", "", &[]),
                ],
                "implicit": ["trigger_fn"],
                "acl": {
                    "public": ["person_graph_edge_by_key(text)"],
                    "reader": ["helper()"],
                    "writer": ["helper()", "deep()"],
                },
            },
            "entries": ["person_graph_edge_by_key"],
            "reader_roles": ["rd"],
            "writer_roles": ["wr"],
        })
    }

    fn row(name: &str, arguments: &str, signature: &str, grants: Value) -> Value {
        json!([
            name,
            arguments,
            signature,
            DIGEST,
            "10",
            ["search_path=pg_catalog, pg_temp"],
            grants
        ])
    }

    fn grants(holders: &[(&str, &str)]) -> Value {
        Value::Array(
            holders
                .iter()
                .map(|(oid, name)| json!([oid, "EXECUTE", name, false]))
                .collect(),
        )
    }

    fn healthy() -> Vec<Value> {
        vec![
            row(
                "person_graph_edge_by_key",
                "a text",
                "person_graph_edge_by_key(text)",
                grants(&[("10", "owner"), ("0", "PUBLIC")]),
            ),
            row(
                "person_graph_edge_by_key",
                "a text, b text",
                "person_graph_edge_by_key(text, text)",
                grants(&[("10", "owner")]),
            ),
            row(
                "helper",
                "",
                "helper()",
                grants(&[("10", "owner"), ("21", "rd"), ("22", "wr")]),
            ),
            row(
                "deep",
                "",
                "deep()",
                grants(&[("10", "owner"), ("22", "wr")]),
            ),
            row("trigger_fn", "", "trigger_fn()", grants(&[("10", "owner")])),
        ]
    }

    struct Db {
        owner: Answer,
        routines: Vec<Value>,
        roles: Value,
        privileges: Value,
    }

    impl Db {
        fn healthy() -> Db {
            Db {
                owner: Ok(Some("10".into())),
                routines: healthy(),
                roles: json!([["rd", "21"], ["wr", "22"]]),
                privileges: json!([
                    {"role": "rd", "create": false, "relations": []},
                    {"role": "wr", "create": false, "relations": []},
                ]),
            }
        }

        fn answer(&self, statement: &Value) -> Answer {
            let sql = statement["sql"].as_str().unwrap();
            if sql == OWNER_SQL {
                self.owner.clone()
            } else if sql == ROLES_SQL {
                Ok(Some(self.roles.to_string()))
            } else if sql == ROUTINES_SQL {
                Ok(Some(Value::Array(self.routines.clone()).to_string()))
            } else if sql == PRIVILEGES_SQL {
                Ok(Some(self.privileges.to_string()))
            } else {
                panic!("unexpected {sql}")
            }
        }
    }

    fn go(input: Value, db: &Db) -> crate::truss_graph::plan::harness::Run {
        run(&SPEC, input, |s| db.answer(s))
    }

    fn problems(run: &crate::truss_graph::plan::harness::Run) -> Vec<String> {
        assert_eq!(run.outcome["outcome"], "ok", "{}", run.outcome);
        run.outcome["value"]["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p.as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn healthy_installation_passes_in_one_round_of_four_statements() {
        let run = go(input(), &Db::healthy());
        assert_eq!(run.rounds.len(), 1);
        assert_eq!(run.rounds[0].len(), 4);
        assert_eq!(run.outcome["outcome"], "ok");
        let value = &run.outcome["value"];
        assert_eq!(value["passed"], true);
        assert_eq!(value["problems"], json!([]));
        assert_eq!(value["entries"], json!(["person_graph_edge_by_key"]));
        // Every overload of an entry, references, and the implicit routine; not `unrelated`.
        assert_eq!(
            value["routines"],
            json!([
                "deep()",
                "helper()",
                "person_graph_edge_by_key(a text)",
                "person_graph_edge_by_key(a text, b text)",
                "trigger_fn()"
            ])
        );
    }

    #[test]
    fn default_entries_are_the_graph_entry_routines() {
        let mut request = input();
        request.as_object_mut().unwrap().remove("entries");
        let db = Db::healthy();
        let run = go(request, &db);
        let value = &run.outcome["value"];
        assert_eq!(value["entries"].as_array().unwrap().len(), 17);
        assert_eq!(value["entries"][16], "person_graph_entity_events");
        let missing = problems(&run);
        assert_eq!(missing.len(), 16 + 0, "{missing:?}");
        assert!(missing.contains(&"entry routine read_history is not in the release".to_string()));
    }

    #[test]
    fn routine_problems_follow_python_order_and_text() {
        let mut db = Db::healthy();
        db.routines.remove(3); // deep(): not installed
        db.routines[0][3] = json!(OTHER);
        db.routines[0][4] = json!("11");
        db.routines[0][5] = json!([]);
        db.routines[1] = row(
            "person_graph_edge_by_key",
            "a text, b text",
            "person_graph_edge_by_key(text, text)",
            json!([
                ["10", "EXECUTE", "owner", true],
                ["0", "EXECUTE", "PUBLIC", false],
                ["30", "EXECUTE", "intruder", true]
            ]),
        );
        db.routines[2] = row(
            "helper",
            "",
            "helper()",
            grants(&[("10", "owner"), ("21", "rd")]),
        );
        let found = problems(&go(input(), &db));
        assert_eq!(
            found,
            [
                "deep(): not installed",
                "helper(): module writer role oid 22 lacks the release grant",
                "person_graph_edge_by_key(a text): definition differs from the release",
                "person_graph_edge_by_key(a text): not owned by the installation owner",
                "person_graph_edge_by_key(a text): search_path not pinned",
                "person_graph_edge_by_key(a text, b text): EXECUTE granted to intruder WITH GRANT OPTION",
                "person_graph_edge_by_key(a text, b text): EXECUTE granted to PUBLIC",
                "person_graph_edge_by_key(a text, b text): EXECUTE held by intruder outside the release grants",
            ]
        );
    }

    #[test]
    fn role_problems_and_missing_roles() {
        let mut request = input();
        request["caller_roles"] = json!(["caller", "ghost"]);
        let mut db = Db::healthy();
        db.roles = json!([["rd", "21"], ["wr", "22"], ["caller", "23"]]);
        db.privileges = json!([
            {"role": "rd", "create": true, "relations": []},
            {"role": "wr", "create": false, "relations": []},
            {"role": "caller", "create": false, "relations": [["object", "r"], ["object_seq", "S"]]},
        ]);
        assert_eq!(
            problems(&go(request, &db)),
            [
                "role ghost does not exist",
                "role rd can CREATE in schema truss",
                "role caller holds a privilege on relation truss.object",
                "role caller holds a privilege on sequence truss.object_seq",
            ]
        );
    }

    #[test]
    fn native_errors_and_malformed_payloads() {
        let mut db = Db::healthy();
        db.owner = Err("42501");
        let run = go(input(), &db);
        assert_eq!(run.outcome["class"], "native");
        assert_eq!(run.outcome["sqlstate"], "42501");

        let mut db = Db::healthy();
        db.owner = Ok(None);
        assert_eq!(go(input(), &db).outcome["class"], "execution_obligation");

        let mut db = Db::healthy();
        db.roles = json!({"not": "a list"});
        assert_eq!(go(input(), &db).outcome["class"], "execution_obligation");
    }

    #[test]
    fn input_validation() {
        let bad = |mutate: &dyn Fn(&mut Value)| {
            let mut request = input();
            mutate(&mut request);
            let run = go(request, &Db::healthy());
            assert_eq!(run.outcome["code"], "invalid_request", "{}", run.outcome);
        };
        bad(&|r| {
            r["extra"] = json!(1);
        });
        bad(&|r| {
            r.as_object_mut().unwrap().remove("writer_roles");
        });
        bad(&|r| {
            r["baseline"]["routines"][0]["sha256"] = json!("ABC");
        });
        bad(&|r| {
            r["baseline"]["routines"][0]["extra"] = json!("x");
        });
        bad(&|r| {
            r["baseline"]["acl"]["owner"] = json!([]);
        });
        bad(&|r| {
            r["reader_roles"] = json!([""]);
        });
        bad(&|r| {
            r["baseline"] = json!({"routines": []});
        });
    }

    #[test]
    fn fixed_body_is_versioned_and_requires_both_exact_signatures() {
        let mut input = input();
        input["entries"] = json!(["person_graph_changes"]);
        let request = crate::truss_graph::plan::harness::request(&SPEC, input.clone());
        let v3 = |input: Value| {
            let request = crate::truss_graph::plan::harness::request(&SPEC, input);
            request.replacen("truss-host/0.2", "truss-host/0.3", 1)
        };
        let db = Db::healthy();
        for request in [request, v3(input.clone())] {
            let compiled: Value = serde_json::from_str(&compile_json(&request)).unwrap();
            let program = &compiled["program"];
            assert!(program.get("setup").is_none());
            let results: Vec<_> = program["statements"]
                .as_array()
                .unwrap()
                .iter()
                .map(|statement| json!({"rows":[[db.answer(statement).unwrap()]]}))
                .collect();
            let checked: Value = serde_json::from_str(&check_json(
                &program.to_string(),
                &json!({"statements": results}).to_string(),
            ))
            .unwrap();
            assert_eq!(checked["value"]["problems"], json!([
                "entry routine person_graph_changes is not in the release",
                "person_graph_changes: fixed body not checked",
            ]));
        }
        let digest = json!({"signature": FIXED_SIGNATURES[0], "sha256": DIGEST});
        input["fixed_body"] = json!({
            "routine": FIXED_ROUTINE, "digests": [digest, digest],
            "relations": ["truss.table"], "functions": [], "operators": [],
        });
        let compiled: Value = serde_json::from_str(&compile_json(&v3(input.clone()))).unwrap();
        assert_eq!(compiled["code"], "invalid_request");

        input["entries"] = json!(["person_graph_edge_by_key"]);
        input["fixed_body"]["digests"][1]["signature"] = json!(FIXED_SIGNATURES[1]);
        let mut db = db;
        db.routines.extend([
            row("graph_changes", "a text, b text, c text", FIXED_SIGNATURES[0], json!([])),
            row(FIXED_ROUTINE, "a text, b oid", FIXED_SIGNATURES[1], json!([])),
        ]);
        let response: Value = serde_json::from_str(&compile_json(&v3(input))).unwrap();
        let program = &response["program"];
        let check = |relations| {
            let routines = Value::Array(db.routines.clone()).to_string();
            let body = json!({"found": true, "relations": relations, "functions": [],
                              "operators": [], "tables": [["truss.table", "r", false, "0", "0"]]});
            let results = json!({"statements": [
                {"rows": [[db.owner.clone().unwrap()]]},
                {"rows": [[db.roles.to_string()]]},
                {"rows": [[routines]]},
                {"rows": [[db.privileges.to_string()]]},
                {"rows": [[body.to_string()]]},
            ]});
            serde_json::from_str::<Value>(&check_json(&program.to_string(), &results.to_string())).unwrap()
        };
        assert_eq!(check(json!(["truss.table"]))["value"]["passed"], true);
        assert_eq!(check(json!(["truss.table", "truss.other"]))["value"]["problems"],
                   json!(["graph_changes_answer: uses truss.other"]));

    }

    #[test]
    fn statements_are_catalog_reads_with_text_parameters() {
        let run = go(input(), &Db::healthy());
        assert_eq!(run.rounds[0][0], OWNER_SQL);
        let program = crate::truss_graph::plan::harness::request(&SPEC, input());
        let compiled: Value = serde_json::from_str(&compile_json(&program)).unwrap();
        let statements = compiled["program"]["statements"].as_array().unwrap();
        assert_eq!(statements.len(), 4);
        assert_eq!(statements[0]["params"], json!([]));
        assert_eq!(statements[1]["params"][0]["value"], "[\"rd\",\"wr\"]");
        assert_eq!(
            statements[2]["params"][0]["value"],
            "[\"deep\",\"helper\",\"person_graph_edge_by_key\",\"trigger_fn\"]"
        );
        assert!(statements
            .iter()
            .all(|s| !s["sql"].as_str().unwrap().contains(';')));
    }
}
