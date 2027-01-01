// SPDX-License-Identifier: MIT OR Apache-2.0
pub mod access;
pub mod binding;
pub mod candidate;
pub mod collection;
#[cfg(feature = "conformance-original")]
pub mod conformance_original;
pub mod current_scalar;
mod dbapi;
mod json_codec;
pub mod mutation;
mod native_catalog_fence;
pub mod native_privilege_probes;
pub mod original_admission;
pub mod pg18;
pub mod presence_definition;
pub mod raw_read;
pub mod read_context_definition;
pub mod recursive_observation;
pub mod relationship_definition;
pub mod relationship_lowering;
mod row_codec;
pub mod row_tree_mapping;
pub mod row_value_traversal;
mod storage_composition;
pub mod structured;
mod tree;
pub mod truss_mutation;
pub mod truss_runtime;
pub mod value_definition;
pub use weft_postgresql_emit::{qualified, CatalogDomain, Identifier, Parameters};

pub mod leaf_codec_definition;

pub mod native_comparator_definition;

pub mod comparator_requirements;

pub mod row_join_definition;

pub mod property_definition;

pub mod numeric_correspondence;

pub mod registered_access;

pub mod expression;

pub mod relational;

pub mod record_definition;

pub mod result_definition;

pub mod select_definition;

pub mod row_custody;

pub mod value_traversal;

pub mod original_backend;

pub mod native_profile;

pub mod qualified_profile;

pub mod security_predicate_spike;

pub mod security_graph_binding;

pub mod security_graph_query;

pub mod security_graph_parameters;

pub mod security_guarded_transport;

pub mod security_query_use_guards;

pub mod security_relational_parameters;

pub mod security_relational_sql;

pub mod security_relational_transport;

pub mod security_native_codecs;

mod truss_browser_binding;

pub mod raw_action;

pub mod raw_bulk;

pub mod search;

#[cfg(feature = "current-presence-candidate")]
pub mod current_presence;

pub mod related_read;

pub mod table_operation;
pub mod table_seed;
pub mod table_query;
pub mod tx2_program;
mod query_wire;
