// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pure Ashlar/Databricks backend components. Hosts own native execution.
pub mod binding;
pub mod candidate;
pub mod mathematical_integer;

pub mod native_profile;
pub mod managed_20261016;

pub mod qualified_profile;

pub mod arithmetic;

pub mod count_distinct;

pub mod count_having;

pub mod left_join;

pub mod paths;

pub mod paths_keys;

pub mod paths_keys_having;
pub mod paths_keys_having_spark42;
pub mod managed_current_core;
pub mod managed_current_pages;
pub mod managed_current_core_xxhash64;
pub mod managed_current_pages_xxhash64;

pub mod implicit_arithmetic;

pub mod compatible_profile;

pub mod current_scalar;

pub mod raw_read;
mod raw_numeric;
mod raw_aggregates;

pub mod local_spark4;
pub mod local_spark42;
pub mod local_spark4_fields;

pub mod raw_action;

pub mod raw_bulk;

pub mod authored_pages;

pub mod unity_search;

pub mod unity_current_read;
mod unity_current_predicate;
mod unity_current_summary;
mod unity_current_summary_lowering;
mod unity_current_sum;
mod unity_current_sum_lowering;
mod unity_current_avg;
mod unity_current_avg_lowering;

mod raw_pages;
mod spark_shapes;

pub mod local_spark4_sdk;

#[cfg(feature="sdk-ordered-page-candidate")]
pub mod local_spark4_sdk_pages;
