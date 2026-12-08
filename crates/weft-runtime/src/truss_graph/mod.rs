// SPDX-License-Identifier: MIT OR Apache-2.0
//! Truss graph operations (CONTRACT-020, `truss-host/0.2`).
//!
//! Every operation is a pure compile/check pair over a multi-round program:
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

pub mod catalog;
pub mod edge_read;
pub mod encodings;
pub mod group_result;
pub mod native;
pub mod object_read;
pub mod plan;
pub mod program;
pub mod reads;
pub mod release;
pub mod statement;
pub mod strict_json;
pub mod values;
