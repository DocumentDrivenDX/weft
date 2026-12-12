// SPDX-License-Identifier: MIT OR Apache-2.0
//! The thirteen installed-routine calls R1 to R13 (CONTRACT-020 section 5),
//! their read keys, and the per-site SQLSTATE mapping tables.

use super::encodings::{canonical_bytes, EdgeCursor};
use super::program::{Read, ReadKind, Stop};
use super::release::Release;
use super::statement::{Args, Cast};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

fn key(descriptor: Value) -> String {
    weft_core::mutation::canonical(&descriptor)
}

fn release_args<'a>(args: &'a mut Args, release: &Release) -> &'a mut Args {
    args.text(&release.id).text(&release.sha256)
}

/// R1 reader catalog: demanded.
pub fn reader_catalog(release: &Release) -> Read {
    let mut args = Args::new();
    args.literal(65536).literal(1_048_576);
    release_args(&mut args, release);
    Read {
        key: key(json!(["catalog"])),
        kind: ReadKind::Demanded,
        statement: args.call("person_reader_catalog", Cast::Base64),
    }
}

/// R2 key lookup: prefetchable. `key_values` is E6.
pub fn lookup(
    document: &str,
    module: &str,
    record: &str,
    key_id: &str,
    key_values: &[Value],
    release: &Release,
) -> Read {
    let e6 = STANDARD.encode(canonical_bytes(&Value::Array(key_values.to_vec())));
    let mut args = Args::new();
    args.text(document)
        .text(module)
        .text(record)
        .text(key_id)
        .null("bytea")
        .bytea_base64(&e6)
        .null("bytea")
        .literal(1_048_576);
    release_args(&mut args, release);
    Read {
        key: key(json!(["lookup", document, module, record, key_id, e6])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_lookup_string_key", Cast::Base64),
    }
}

/// R3 type reference: prefetchable.
pub fn type_reference(document: &str, module: &str, record: &str, release: &Release) -> Read {
    let mut args = Args::new();
    args.text(document).text(module).text(record);
    release_args(&mut args, release);
    Read {
        key: key(json!(["typeref", document, module, record])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_group_type_reference", Cast::Base64),
    }
}

/// R4 relationship reference: prefetchable.
pub fn relationship_reference(
    document: &str,
    module: &str,
    relationship: &str,
    release: &Release,
) -> Read {
    let mut args = Args::new();
    args.text(document).text(module).text(relationship);
    release_args(&mut args, release);
    Read {
        key: key(json!(["relref", document, module, relationship])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_group_relationship_reference", Cast::Base64),
    }
}

/// R5 original request: demanded only. `round` is `Some` for the fresh read
/// after a request conflict.
pub fn original_request(request_id: &str, round: Option<u32>, release: &Release) -> Read {
    let mut args = Args::new();
    args.text(request_id);
    release_args(&mut args, release);
    let descriptor = match round {
        None => json!(["original", request_id]),
        Some(round) => json!(["original", request_id, round]),
    };
    Read {
        key: key(descriptor),
        kind: ReadKind::Demanded,
        statement: args.call("person_graph_original_request", Cast::Base64),
    }
}

/// R6 edge by key: prefetchable.
pub fn edge_by_key(
    document: &str,
    module: &str,
    relationship: &str,
    edge_key: &str,
    release: &Release,
) -> Read {
    let mut args = Args::new();
    args.text(document)
        .text(module)
        .text(relationship)
        .text(edge_key);
    release_args(&mut args, release);
    Read {
        key: key(json!(["edge", document, module, relationship, edge_key])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_graph_edge_by_key", Cast::Base64),
    }
}

/// R7 incident edges: prefetchable. Integers are canonical decimal strings.
#[allow(clippy::too_many_arguments)]
pub fn incident_edges(
    node_id: &str,
    node_type_id: &str,
    direction: &str,
    relationship_type_id: Option<&str>,
    after: Option<&EdgeCursor>,
    limit: &str,
    maximum_bytes: &str,
    release: &Release,
) -> Read {
    let mut args = Args::new();
    args.int8(node_id).int4(node_type_id).text(direction);
    match relationship_type_id {
        Some(id) => args.int4(id),
        None => args.null("int4"),
    };
    let cursor = after.map(|c| weft_core::mutation::canonical(&c.to_json()));
    match &cursor {
        Some(text) => args.jsonb(text),
        None => args.null("jsonb"),
    };
    args.int4(limit).int4(maximum_bytes);
    release_args(&mut args, release);
    Read {
        key: key(json!([
            "incident",
            node_id,
            node_type_id,
            direction,
            relationship_type_id,
            after.map(EdgeCursor::to_json),
            limit,
            maximum_bytes
        ])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_graph_incident_edges", Cast::Base64),
    }
}

/// R8 feed read after: demanded only.
pub fn read_after(
    after: Option<&str>,
    limit: &str,
    documents: &[String],
    maximum_bytes: &str,
    release: &Release,
) -> Read {
    let mut args = Args::new();
    match after {
        Some(position) => args.text(position),
        None => args.null("text"),
    };
    let documents_json = weft_core::mutation::canonical(&json!(documents));
    args.int4(limit).jsonb(&documents_json).int4(maximum_bytes);
    release_args(&mut args, release);
    Read {
        key: key(json!(["feed", after, limit, documents, maximum_bytes])),
        kind: ReadKind::Demanded,
        statement: args.call("person_graph_read_after", Cast::Base64),
    }
}

/// R9 association partner: prefetchable. `side` is `o` (looking for the
/// object of an edge) or `e` (looking for the edge of an object).
pub fn association_partner(
    writer_xid: &str,
    document: &str,
    module: &str,
    relationship: &str,
    side: &str,
    partner_key: &str,
    release: &Release,
) -> Read {
    let mut args = Args::new();
    args.text(writer_xid)
        .text(document)
        .text(module)
        .text(relationship)
        .text(side)
        .text(partner_key);
    release_args(&mut args, release);
    Read {
        key: key(json!([
            "partner",
            writer_xid,
            document,
            module,
            relationship,
            side,
            partner_key
        ])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_graph_association_partner", Cast::Text),
    }
}

/// R14 entity events: prefetchable. Every retained event of one entity below
/// the snapshot frontier, oldest first, in one bounded call. `id` is a canonical
/// decimal string.
pub fn entity_events(
    entity_kind: &str,
    document: &str,
    module: &str,
    definition: &str,
    id: &str,
    release: &Release,
) -> Read {
    let selection =
        super::encodings::history_selection(entity_kind, document, module, definition, id);
    let mut args = Args::new();
    args.jsonb(&selection).int4("65536").int4("16777216");
    release_args(&mut args, release);
    Read {
        key: key(json!([
            "events",
            entity_kind,
            document,
            module,
            definition,
            id
        ])),
        kind: ReadKind::Prefetchable,
        statement: args.call("person_graph_entity_events", Cast::Base64),
    }
}

/// R11 group context: demanded only (it takes `schema_head FOR SHARE NOWAIT`).
pub fn group_context(release: &Release) -> Read {
    let mut args = Args::new();
    release_args(&mut args, release);
    Read {
        key: key(json!(["context"])),
        kind: ReadKind::Demanded,
        statement: args.call("person_group_context", Cast::Base64),
    }
}

fn group_call(
    routine: &str,
    name: &str,
    round: u32,
    input: &[u8],
    documents: &[u8],
    request: &[u8],
    release: &Release,
) -> Read {
    let mut args = Args::new();
    args.bytea_base64(&STANDARD.encode(input))
        .bytea_base64(&STANDARD.encode(documents))
        .bytea_base64(&STANDARD.encode(request));
    release_args(&mut args, release);
    Read {
        key: key(json!([name, round])),
        kind: ReadKind::Effect,
        statement: args.call(routine, Cast::Base64),
    }
}

/// R12 apply group: an effect.
pub fn apply_group(
    round: u32,
    input: &[u8],
    documents: &[u8],
    request: &[u8],
    release: &Release,
) -> Read {
    group_call(
        "person_apply_group",
        "apply",
        round,
        input,
        documents,
        request,
        release,
    )
}

/// R13 recover group request: an effect.
pub fn recover_group(
    round: u32,
    input: &[u8],
    documents: &[u8],
    request: &[u8],
    release: &Release,
) -> Read {
    group_call(
        "person_recover_group_request",
        "recover",
        round,
        input,
        documents,
        request,
        release,
    )
}

// -- SQLSTATE mapping ----------------------------------------------------------

/// The call site whose table maps a native error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// R1: P1403 → `authorization_denied`, 55P03 → `busy`, otherwise native.
    Catalog,
    /// R2: `lookup_key_in_transaction` then `_read`.
    Lookup,
    /// R3 and R4: P1403 → authorization_denied, 55P03 → busy, other native
    /// errors retain SQLSTATE; only SQL NULL is "no pin".
    TypePin,
    RelationshipPin,
    /// R5, R6, R7, R9: the `_refusal` table.
    Refusal,
    /// R8: the feed table (`55P03` is `catalog_changed`).
    Feed,
    /// R14 (and the superseded R10): the history table.
    History,
    /// R11: `P1403` and `55P03` mappings.
    Context,
    /// R12 and R13: `P1403` only.
    Group,
}

/// What a site makes of a native SQLSTATE.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mapped {
    Refused {
        code: &'static str,
        message: String,
    },
    /// A history page that is unavailable, with its reason.
    HistoryUnavailable(&'static str),
    /// `error` / `native` with this SQLSTATE.
    Error,
}

fn refused(code: &'static str, message: &str) -> Mapped {
    Mapped::Refused {
        code,
        message: message.to_string(),
    }
}

pub fn map_native(site: Site, sqlstate: &str) -> Mapped {
    match site {
        Site::Catalog => match sqlstate {
            "P1403" => refused("authorization_denied", ""),
            "55P03" => refused("busy", "55P03"),
            _ => Mapped::Error,
        },
        Site::TypePin | Site::RelationshipPin => match sqlstate {
            "P1403" => refused("authorization_denied", "P1403"),
            "55P03" => refused("busy", "55P03"),
            _ => Mapped::Error,
        },
        Site::Lookup => match sqlstate {
            "P1403" => refused("authorization_denied", "unauthorized"),
            "22023" => refused("invalid", "source_or_key"),
            "0A000" => refused("invalid", "profile"),
            "54000" => refused("invalid", "resource"),
            "55P03" => refused("busy", "55P03"),
            _ => Mapped::Error,
        },
        Site::Refusal => match sqlstate {
            "P1403" => refused("authorization_denied", sqlstate),
            "22023" | "54000" => refused("invalid", sqlstate),
            "55P03" => refused("busy", sqlstate),
            "0A000" => refused("unsupported", sqlstate),
            _ => Mapped::Error,
        },
        Site::Feed => match sqlstate {
            "P1403" => refused("authorization_denied", sqlstate),
            "22023" | "54000" => refused("invalid", sqlstate),
            "55P03" => refused("catalog_changed", sqlstate),
            _ => Mapped::Error,
        },
        Site::History => match sqlstate {
            "P1403" => Mapped::HistoryUnavailable("authorization"),
            "54000" => Mapped::HistoryUnavailable("resource"),
            "55P03" => refused("busy", "55P03"),
            "0A000" => Mapped::HistoryUnavailable("profile"),
            "55000" => Mapped::HistoryUnavailable("integrity"),
            "22023" => Mapped::HistoryUnavailable("context"),
            "P1010" => Mapped::HistoryUnavailable("history"),
            _ => Mapped::Error,
        },
        Site::Context => match sqlstate {
            "P1403" => refused("authorization_denied", ""),
            "55P03" => refused("busy", "55P03"),
            _ => Mapped::Error,
        },
        Site::Group => match sqlstate {
            "P1403" => refused("authorization_denied", ""),
            _ => Mapped::Error,
        },
    }
}

/// The terminal stop for a native error at a site; a history reason becomes
/// the `history_unavailable` value.
pub fn native_stop(site: Site, sqlstate: &str) -> Stop {
    match map_native(site, sqlstate) {
        Mapped::Refused { code, message } => super::program::refusal(code, None, &message),
        Mapped::HistoryUnavailable(reason) => Stop::Done(
            json!({"outcome": "ok", "value": {"kind": "history_unavailable", "reason": reason}}),
        ),
        Mapped::Error => match site {
            Site::Catalog => {
                super::program::native_error_with_message(sqlstate, "Truss reader catalog failed")
            }
            Site::TypePin => {
                super::program::native_error_with_message(sqlstate, "Truss type reference failed")
            }
            Site::RelationshipPin => super::program::native_error_with_message(
                sqlstate,
                "Truss relationship reference failed",
            ),
            _ => super::program::native_error(sqlstate),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::truss_graph::release::test_release_input;

    fn release() -> Release {
        Release::from_input(&test_release_input()).unwrap()
    }

    fn sql(read: &Read) -> &str {
        &read.statement.sql
    }

    #[test]
    fn statements_match_section_5_text() {
        let rel = release();
        let r1 = reader_catalog(&rel);
        assert_eq!(sql(&r1), "SELECT pg_catalog.encode(truss.person_reader_catalog(65536,1048576,$1::pg_catalog.text,$2::pg_catalog.text),'base64')");
        assert_eq!(r1.statement.params, [rel.id.clone(), rel.sha256.clone()]);
        assert_eq!(r1.key, "[\"catalog\"]");
        assert_eq!(r1.kind, ReadKind::Demanded);

        let key = [json!({"kind": "string", "text": "a"})];
        let r2 = lookup("adoc", "m", "N", "n-primary", &key, &rel);
        assert_eq!(sql(&r2), "SELECT pg_catalog.encode(truss.person_lookup_string_key($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,NULL::pg_catalog.bytea,pg_catalog.decode($5::pg_catalog.text,'base64'),NULL::pg_catalog.bytea,1048576,$6::pg_catalog.text,$7::pg_catalog.text),'base64')");
        assert_eq!(
            r2.statement.params[..5],
            [
                "adoc",
                "m",
                "N",
                "n-primary",
                "W3sia2luZCI6InN0cmluZyIsInRleHQiOiJhIn1d"
            ]
        );
        assert_eq!(r2.key, "[\"lookup\",\"adoc\",\"m\",\"N\",\"n-primary\",\"W3sia2luZCI6InN0cmluZyIsInRleHQiOiJhIn1d\"]");
        assert_eq!(r2.kind, ReadKind::Prefetchable);

        let r3 = type_reference("adoc", "m", "N", &rel);
        assert_eq!(sql(&r3), "SELECT pg_catalog.encode(truss.person_group_type_reference($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,$5::pg_catalog.text),'base64')");
        assert_eq!(r3.key, "[\"typeref\",\"adoc\",\"m\",\"N\"]");
        let r4 = relationship_reference("adoc", "m", "L", &rel);
        assert!(sql(&r4).contains("truss.person_group_relationship_reference("));
        assert_eq!(r4.key, "[\"relref\",\"adoc\",\"m\",\"L\"]");

        let r5 = original_request("r-1", None, &rel);
        assert_eq!(sql(&r5), "SELECT pg_catalog.encode(truss.person_graph_original_request($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text),'base64')");
        assert_eq!(r5.key, "[\"original\",\"r-1\"]");
        assert_eq!(
            original_request("r-1", Some(4), &rel).key,
            "[\"original\",\"r-1\",4]"
        );
        assert_eq!(r5.kind, ReadKind::Demanded);

        let r6 = edge_by_key("adoc", "m", "L", "e1", &rel);
        assert_eq!(sql(&r6), "SELECT pg_catalog.encode(truss.person_graph_edge_by_key($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,$5::pg_catalog.text,$6::pg_catalog.text),'base64')");
        assert_eq!(r6.key, "[\"edge\",\"adoc\",\"m\",\"L\",\"e1\"]");

        let r7 = incident_edges("10", "4", "both", None, None, "100", "8388608", &rel);
        assert_eq!(sql(&r7), "SELECT pg_catalog.encode(truss.person_graph_incident_edges($1::pg_catalog.int8,$2::pg_catalog.int4,$3::pg_catalog.text,NULL::pg_catalog.int4,NULL::pg_catalog.jsonb,$4::pg_catalog.int4,$5::pg_catalog.int4,$6::pg_catalog.text,$7::pg_catalog.text),'base64')");
        assert_eq!(
            r7.statement.params[..5],
            ["10", "4", "both", "100", "8388608"]
        );
        let cursor = EdgeCursor {
            document_id: "d".into(),
            module_id: "m".into(),
            relationship_id: "L".into(),
            key: "e".into(),
        };
        let r7c = incident_edges(
            "10",
            "4",
            "out",
            Some("7"),
            Some(&cursor),
            "1000",
            "1",
            &rel,
        );
        assert_eq!(sql(&r7c), "SELECT pg_catalog.encode(truss.person_graph_incident_edges($1::pg_catalog.int8,$2::pg_catalog.int4,$3::pg_catalog.text,$4::pg_catalog.int4,$5::pg_catalog.jsonb,$6::pg_catalog.int4,$7::pg_catalog.int4,$8::pg_catalog.text,$9::pg_catalog.text),'base64')");
        assert_eq!(r7c.statement.params[3], "7");
        assert_eq!(
            r7c.statement.params[4],
            r#"{"documentId":"d","key":"e","moduleId":"m","relationshipId":"L"}"#
        );

        let r8 = read_after(None, "100", &["adoc".to_string()], "8388608", &rel);
        assert_eq!(sql(&r8), "SELECT pg_catalog.encode(truss.person_graph_read_after(NULL::pg_catalog.text,$1::pg_catalog.int4,$2::pg_catalog.jsonb,$3::pg_catalog.int4,$4::pg_catalog.text,$5::pg_catalog.text),'base64')");
        assert_eq!(r8.statement.params[1], "[\"adoc\"]");
        let r8a = read_after(Some("truss-graph-feed/0.1:812"), "1", &[], "1", &rel);
        assert!(
            sql(&r8a).contains("person_graph_read_after($1::pg_catalog.text,$2::pg_catalog.int4,")
        );

        let r9 = association_partner("8123", "adoc", "m", "L", "o", "e1", &rel);
        assert_eq!(sql(&r9), "SELECT truss.person_graph_association_partner($1::pg_catalog.text,$2::pg_catalog.text,$3::pg_catalog.text,$4::pg_catalog.text,$5::pg_catalog.text,$6::pg_catalog.text,$7::pg_catalog.text,$8::pg_catalog.text)::pg_catalog.text");

        let r14 = entity_events("object", "adoc", "m", "N", "12", &rel);
        assert_eq!(sql(&r14), "SELECT pg_catalog.encode(truss.person_graph_entity_events($1::pg_catalog.jsonb,$2::pg_catalog.int4,$3::pg_catalog.int4,$4::pg_catalog.text,$5::pg_catalog.text),'base64')");
        assert_eq!(r14.statement.params[1..3], ["65536", "16777216"]);
        assert_eq!(
            r14.key,
            "[\"events\",\"object\",\"adoc\",\"m\",\"N\",\"12\"]"
        );
        assert_eq!(r14.kind, ReadKind::Prefetchable);

        let r11 = group_context(&rel);
        assert_eq!(sql(&r11), "SELECT pg_catalog.encode(truss.person_group_context($1::pg_catalog.text,$2::pg_catalog.text),'base64')");
        assert_eq!(r11.kind, ReadKind::Demanded);

        let r12 = apply_group(3, b"in", b"docs", b"req", &rel);
        assert_eq!(sql(&r12), "SELECT pg_catalog.encode(truss.person_apply_group(pg_catalog.decode($1::pg_catalog.text,'base64'),pg_catalog.decode($2::pg_catalog.text,'base64'),pg_catalog.decode($3::pg_catalog.text,'base64'),$4::pg_catalog.text,$5::pg_catalog.text),'base64')");
        assert_eq!(r12.statement.params[..3], ["aW4=", "ZG9jcw==", "cmVx"]);
        assert_eq!(
            (r12.key.as_str(), r12.kind),
            ("[\"apply\",3]", ReadKind::Effect)
        );
        let r13 = recover_group(5, b"in", b"docs", b"req", &rel);
        assert!(sql(&r13).contains("truss.person_recover_group_request("));
        assert_eq!(r13.key, "[\"recover\",5]");
    }

    #[test]
    fn every_statement_is_one_truss_routine_call() {
        let rel = release();
        let reads = [
            reader_catalog(&rel),
            lookup(
                "d",
                "m",
                "R",
                "k",
                &[json!({"kind": "string", "text": "x"})],
                &rel,
            ),
            type_reference("d", "m", "R", &rel),
            relationship_reference("d", "m", "L", &rel),
            original_request("r", None, &rel),
            edge_by_key("d", "m", "L", "e", &rel),
            incident_edges("1", "2", "in", None, None, "1", "1", &rel),
            read_after(None, "1", &[], "1", &rel),
            association_partner("1", "d", "m", "L", "e", "k", &rel),
            entity_events("object", "d", "m", "R", "1", &rel),
            group_context(&rel),
            apply_group(1, b"a", b"b", b"c", &rel),
            recover_group(1, b"a", b"b", b"c", &rel),
        ];
        for read in reads {
            let s = &read.statement.sql;
            assert!(s.starts_with("SELECT "), "{s}");
            assert_eq!(s.matches("truss.").count(), 1, "{s}");
            assert_eq!(s.matches("SELECT").count(), 1, "{s}");
            assert!(!s.contains(';'), "{s}");
            // Every parameter placeholder is typed and numbered densely.
            for n in 1..=read.statement.params.len() {
                assert!(s.contains(&format!("${n}::pg_catalog.")), "{s} lacks ${n}");
            }
            assert!(
                !s.contains(&format!("${}::", read.statement.params.len() + 1)),
                "{s}"
            );
        }
    }

    #[test]
    fn sqlstate_tables() {
        use Mapped::*;
        let r = |code: &'static str, message: &str| Refused {
            code,
            message: message.to_string(),
        };
        assert_eq!(
            map_native(Site::Catalog, "P1403"),
            r("authorization_denied", "")
        );
        assert_eq!(map_native(Site::Catalog, "55P03"), r("busy", "55P03"));
        assert_eq!(map_native(Site::Catalog, "42P01"), Error);
        assert_eq!(
            map_native(Site::Context, "P1403"),
            r("authorization_denied", "")
        );
        assert_eq!(map_native(Site::Context, "55P03"), r("busy", "55P03"));
        assert_eq!(map_native(Site::Context, "42P01"), Error);
        // R3/R4: P1403 is denied, 55P03 is busy, all other native errors retain SQLSTATE.
        for site in [Site::TypePin, Site::RelationshipPin] {
            assert_eq!(
                map_native(site, "P1403"),
                r("authorization_denied", "P1403")
            );
            assert_eq!(map_native(site, "55P03"), r("busy", "55P03"));
            for state in ["22023", "XX000"] {
                assert_eq!(map_native(site, state), Error);
            }
        }
        // R2.
        for (state, expected) in [
            ("P1403", r("authorization_denied", "unauthorized")),
            ("22023", r("invalid", "source_or_key")),
            ("0A000", r("invalid", "profile")),
            ("54000", r("invalid", "resource")),
            ("55P03", r("busy", "55P03")),
            ("XX000", Error),
            ("55000", Error),
        ] {
            assert_eq!(map_native(Site::Lookup, state), expected, "{state}");
        }
        // _refusal.
        for (state, expected) in [
            ("P1403", r("authorization_denied", "P1403")),
            ("22023", r("invalid", "22023")),
            ("54000", r("invalid", "54000")),
            ("55P03", r("busy", "55P03")),
            ("0A000", r("unsupported", "0A000")),
            ("XX000", Error),
        ] {
            assert_eq!(map_native(Site::Refusal, state), expected, "{state}");
        }
        // Feed: 55P03 is catalog_changed; 0A000 is not mapped.
        for (state, expected) in [
            ("P1403", r("authorization_denied", "P1403")),
            ("22023", r("invalid", "22023")),
            ("55P03", r("catalog_changed", "55P03")),
            ("54000", r("invalid", "54000")),
            ("0A000", Error),
        ] {
            assert_eq!(map_native(Site::Feed, state), expected, "{state}");
        }
        // History reasons.
        for (state, reason) in [
            ("P1403", "authorization"),
            ("54000", "resource"),
            ("0A000", "profile"),
            ("55000", "integrity"),
            ("22023", "context"),
            ("P1010", "history"),
        ] {
            assert_eq!(
                map_native(Site::History, state),
                HistoryUnavailable(reason),
                "{state}"
            );
        }
        assert_eq!(map_native(Site::History, "55P03"), r("busy", "55P03"));
        assert_eq!(map_native(Site::History, "XX000"), Error);
        // Group context and effects.
        assert_eq!(
            map_native(Site::Group, "P1403"),
            r("authorization_denied", "")
        );
        assert_eq!(map_native(Site::Group, "55P03"), Error);
    }

    #[test]
    fn native_stop_outcomes() {
        let done = |stop: Stop| match stop {
            Stop::Done(v) => v,
            Stop::Demand(_) => panic!(),
        };
        assert_eq!(
            done(native_stop(Site::Lookup, "22023")),
            json!({"outcome": "refused", "code": "invalid", "detail": {"message": "source_or_key"}})
        );
        assert_eq!(
            done(native_stop(Site::Refusal, "XX001")),
            json!({"outcome": "error", "class": "native", "sqlstate": "XX001", "message": "Native database error"})
        );
        assert_eq!(
            done(native_stop(Site::History, "P1010")),
            json!({"outcome": "ok", "value": {"kind": "history_unavailable", "reason": "history"}})
        );
    }
}
