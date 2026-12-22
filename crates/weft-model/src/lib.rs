// SPDX-License-Identifier: MIT OR Apache-2.0
pub mod catalog;
pub mod core_literal;
pub mod descriptor;
pub mod diagnostic;
pub mod exact;
pub mod exact_instant;
pub mod json;
pub mod name;
pub mod string_domain;
pub mod types;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
