// SPDX-License-Identifier: MIT OR Apache-2.0
//! Truss graph operations (CONTRACT-020, `truss-host/0.3`).
//!
//! Each server operation is a pure compile/check pair over a multi-round program:
//! a planner runs over a read cache, demands the statements it needs, and a host
//! executes them under its own custody. Nothing here performs I/O, and nothing
//! begins, commits, retries or rolls back a transaction.
//!
//! | File | Content |
//! |---|---|
//! | `program.rs` | protocol driver: envelope, rounds, state, read cache, results |
//! | `statement.rs` | statement text and parameter builder |
//! | `release.rs` | release manifest identity |
//! | `reads.rs` | the thirteen installed-routine calls and their error tables |
//! | `strict_json.rs` | numeric-free strict JSON decoder |
//! | `values.rs` | exact cells, operation admission, value checks |
//! | `encodings.rs` | E1 to E8 canonical encodings |
//! | `catalog.rs` | reader-catalog model |
//! | `native.rs` | decoders for routine payloads |
//! | `group_result.rs` | native group result, receipt position, replay observation |
//! | `plan.rs` | planner helpers shared by operations |
//! | `object_read.rs`, `edge_read.rs` | the key reads |
//! | `record_read.rs` | `records.read`, the stored-record scan behind bulk-load audits |
//! | `record_check.rs` | stored-record audit behind `records.read`; UMF-qualified re-proof, feature `truss-record-audit` |
//! | `neighborhood.rs`, `apply.rs`, `translate.rs`, `history.rs`, `feed.rs` | the other graph operations |
//! | `admin.rs`, `install.rs`, `accept.rs`, `grant.rs` | fresh installation and catalog administration |
//! | `closure.rs` | `graph.closure.inspect`, the write-path closure check |
//! | `local.rs` | single-round browser replica operations (`weft-copy/0.1`) |

mod admin;
pub mod install;
pub mod accept;
pub mod grant;
pub mod apply;
pub mod apply_batch;
#[cfg(test)]
mod apply_tests;
pub mod catalog;
pub mod closure;
pub mod copy;
pub mod edge_read;
pub mod encodings;
pub mod feed;
pub mod group_result;
pub mod history;
pub mod local;
pub mod native;
pub mod neighborhood;
pub mod object_read;
pub mod plan;
pub mod program;
pub mod reads;
pub mod record_read;
#[cfg(feature = "truss-record-audit")]
pub mod record_check;
pub mod release;
pub mod replace;
pub mod statement;
pub mod strict_json;
pub mod translate;
pub mod values;

/// One compile/check pair as exposed to hosts and bindings.
pub struct Pair {
    /// The wire `operation` (CONTRACT-020 section 1).
    pub operation: &'static str,
    pub compile_name: &'static str,
    pub check_name: &'static str,
    pub compile: fn(&str) -> String,
    pub check: fn(&str, &str) -> String,
}

/// Every graph pair. `truss_host::OPERATIONS` lists their function names.
pub const PAIRS: &[Pair] = &[
    #[cfg(feature = "truss-admin")]
    Pair {
        operation: grant::OPERATION,
        compile_name: "compile_truss_module_access_grant_json",
        check_name: "check_truss_module_access_grant_json",
        compile: grant::compile_json,
        check: grant::check_json,
    },
    #[cfg(feature = "truss-admin")]
    Pair {
        operation: accept::OPERATION,
        compile_name: "compile_truss_catalog_accept_json",
        check_name: "check_truss_catalog_accept_json",
        compile: accept::compile_json,
        check: accept::check_json,
    },
    #[cfg(feature = "truss-admin")]
    Pair {
        operation: install::OPERATION,
        compile_name: "compile_truss_installation_install_json",
        check_name: "check_truss_installation_install_json",
        compile: install::compile_json,
        check: install::check_json,
    },
    Pair {
        operation: object_read::OPERATION,
        compile_name: "compile_truss_object_read_by_key_json",
        check_name: "check_truss_object_read_by_key_json",
        compile: object_read::compile_json,
        check: object_read::check_json,
    },
    Pair {
        operation: edge_read::OPERATION,
        compile_name: "compile_truss_edge_read_by_key_json",
        check_name: "check_truss_edge_read_by_key_json",
        compile: edge_read::compile_json,
        check: edge_read::check_json,
    },
    Pair {
        operation: record_read::OPERATION,
        compile_name: "compile_truss_records_read_json",
        check_name: "check_truss_records_read_json",
        compile: record_read::compile_json,
        check: record_read::check_json,
    },
    Pair {
        operation: apply::OPERATION,
        compile_name: "compile_truss_graph_apply_json",
        check_name: "check_truss_graph_apply_json",
        compile: apply::compile_json,
        check: apply::check_json,
    },
    Pair {
        operation: feed::OPERATION,
        compile_name: "compile_truss_feed_read_after_json",
        check_name: "check_truss_feed_read_after_json",
        compile: feed::compile_json,
        check: feed::check_json,
    },
    Pair {
        operation: history::OPERATION,
        compile_name: "compile_truss_history_revisions_json",
        check_name: "check_truss_history_revisions_json",
        compile: history::compile_json,
        check: history::check_json,
    },
    Pair {
        operation: neighborhood::OPERATION,
        compile_name: "compile_truss_edges_neighborhood_json",
        check_name: "check_truss_edges_neighborhood_json",
        compile: neighborhood::compile_json,
        check: neighborhood::check_json,
    },
    Pair {
        operation: closure::OPERATION,
        compile_name: "compile_truss_graph_closure_inspect_json",
        check_name: "check_truss_graph_closure_inspect_json",
        compile: closure::compile_json,
        check: closure::check_json,
    },
    Pair {
        operation: copy::CHANGES,
        compile_name: "compile_truss_graph_changes_json",
        check_name: "check_truss_graph_changes_json",
        compile: copy::compile_changes_json,
        check: copy::check_changes_json,
    },
    Pair {
        operation: copy::RESET,
        compile_name: "compile_truss_graph_reset_positions_json",
        check_name: "check_truss_graph_reset_positions_json",
        compile: copy::compile_reset_json,
        check: copy::check_reset_json,
    },
    Pair {
        operation: replace::OPERATION,
        compile_name: "compile_truss_graph_replace_json",
        check_name: "check_truss_graph_replace_json",
        compile: replace::compile_json,
        check: replace::check_json,
    },
    Pair {
        operation: apply_batch::OPERATION,
        compile_name: "compile_truss_graph_apply_batch_json",
        check_name: "check_truss_graph_apply_batch_json",
        compile: apply_batch::compile_json,
        check: apply_batch::check_json,
    },
];
