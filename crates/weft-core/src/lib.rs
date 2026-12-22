/// The `compilerVersion` every compile response reports. A wire identity, fixed
/// independently of the crate's release version so that releases do not change
/// emitted responses.
pub const COMPILER_VERSION: &str = "weft/0.1.0";
#[cfg(feature="engine-temporal")]
pub mod application_temporal;
// SPDX-License-Identifier: MIT OR Apache-2.0
mod application_binary;
pub mod application_ir;
pub mod application_lineage;
pub mod application_model;
pub mod application_navigation;
#[cfg(feature = "engine-ordered-page-candidate")]
pub mod application_ordered_page;
mod application_property_uses;
mod application_read_requirements;
pub mod application_resolve;
mod application_scope;
pub mod application_syntax;
mod arithmetic_application_resolve;
pub mod arithmetic_plan;
mod arithmetic_query;
pub mod arithmetic_resolve;
mod arithmetic_syntax;
pub mod backend;
mod backend_emission;
pub mod compile;
#[cfg(feature = "current-presence-context-candidate")]
pub mod current_presence;
#[cfg(feature = "current-presence-graph-requirements-candidate")]
pub mod current_presence_graph_requirements;
#[cfg(feature = "current-presence-model-requirements-candidate")]
pub mod current_presence_model_requirements;
pub mod current_query_designation;
pub mod current_query_operands;
pub mod current_string_domain;
pub mod error;
mod exact;
mod exact_instant;
pub mod ir;
pub mod json;
pub mod model;
pub mod mutation;
pub mod mutation_backend;
mod mutation_selection;
mod mutation_syntax;
mod path_syntax;
mod resolve;
pub mod security_association_ref;
pub mod security_candidate_dependencies;
pub mod security_candidate_incidence;
pub mod security_candidate_ir;
pub mod security_candidate_ontology;
pub mod security_candidate_policy_types;
pub mod security_composition;
pub mod security_evaluation;
pub mod security_ir;
pub mod security_literals;
pub mod security_mapping_transport;
pub mod security_ontology;
pub mod security_policy_types;
pub mod security_query_profile;
pub mod security_query_properties;
pub mod security_query_uses;
pub mod security_scan_obligations;
pub mod security_source;
pub mod syntax;
use error::{Diagnostic, Result};
use ir::LogicalPlan;
use model::{Catalog, ModuleInput};

/// Frontend boundary only. No target selection, backend lowering or host IO.
pub fn prepare_and_resolve(sql: &str, modules: Vec<ModuleInput>) -> Result<(Catalog, LogicalPlan)> {
    let catalog = Catalog::prepare(modules)?;
    let query = syntax::parse(sql)?;
    let plan = resolve::resolve(&catalog, query)?;
    Ok((catalog, plan))
}
/// Test transport for the frontend. Not CONTRACT-003's public compile artifact.
pub fn frontend_json(request: &str) -> String {
    fn run(request: &str) -> Result<serde_json::Value> {
        if request.len() > 16 * 1024 * 1024 {
            return Err(Diagnostic::new(
                "WFT-LIMIT",
                "input",
                "Request exceeds byte limit",
            ));
        }
        let req = json::checked_json(request)
            .map_err(|c| Diagnostic::new(c, "input", "Invalid JSON input"))?;
        let app = req["dialect"] == "weft-sql/0.2.0";
        if req
            .get("dialect")
            .is_some_and(|v| v != "weft-sql/0.1.0" && !app)
        {
            return Err(Diagnostic::new(
                "WFT-VERSION",
                "input",
                "Unsupported explicit dialect version",
            ));
        }
        let sql = req["sql"]
            .as_str()
            .ok_or_else(|| Diagnostic::new("WFT-INPUT", "input", "SQL must be a string"))?;
        let modules = serde_json::from_value(req["modules"].clone()).map_err(|_| {
            Diagnostic::new("WFT-INPUT", "input", "Malformed supplied module bundle")
        })?;
        if app {
            let parameters = serde_json::from_value(
                req.get("parameters")
                    .cloned()
                    .unwrap_or(serde_json::json!({})),
            )
            .map_err(|_| Diagnostic::new("WFT-INPUT", "input", "Malformed typed parameter map"))?;
            let profile = serde_json::from_value(
                req.get("readProfile")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            )
            .map_err(|_| Diagnostic::new("WFT-INPUT", "input", "Malformed application profile"))?;
            let (catalog, plan) =
                prepare_and_resolve_application(sql, modules, parameters, profile)?;
            return Ok(
                serde_json::json!({"status":"resolved","logicalPlan":plan,"retainedModules":catalog.inputs(),"diagnostics":[]}),
            );
        }
        let (catalog, plan) = prepare_and_resolve(sql, modules)?;
        Ok(
            serde_json::json!({"status":"resolved","logicalPlan":plan,"retainedModules":catalog.inputs(),"diagnostics":[]}),
        )
    }
    let output = match run(request) {
        Ok(v) => v,
        Err(d) => serde_json::json!({"status":"blocked","diagnostics":[d]}),
    };
    serde_json::to_string(&output).expect("serializable frontend report")
}

/// Versioned application frontend. Does not execute or select storage.
pub fn prepare_and_resolve_application(
    sql: &str,
    modules: Vec<ModuleInput>,
    parameters: application_resolve::Parameters,
    profile: Option<application_ir::ReadProfile>,
) -> Result<(Catalog, application_ir::Plan)> {
    let catalog = Catalog::prepare(modules)?;
    let query = application_syntax::parse(sql)?;
    let plan = application_resolve::resolve(&catalog, query, parameters, profile)?;
    Ok((catalog, plan))
}

pub mod backend03;
mod path_application_resolve;
mod path_ir;
mod path_query;
mod path_resolve;
pub mod security_backend;
pub mod security_lowering;
pub mod security_parameter_sources;
pub mod security_requirements;
pub mod security_source_context;

mod security_result_check;

mod security_result_cells;

mod security_result_selection;

mod security_semantic_coverage;

#[cfg(test)]
mod security_record_homes;

#[cfg(test)]
mod security_obligation_custody;

mod security_obligation_sources;
mod security_rule_occurrences;

#[cfg(test)]
mod security_obligation_matching;

mod security_budget;

#[cfg(test)]
mod security_requirement_templates;

#[cfg(test)]
mod security_case_catalog;
#[cfg(test)]
mod security_deployment_catalog;
#[cfg(test)]
mod security_payload_applicability;

mod security_physical_check;

/// Separate aggregate result-domain candidate; no execution authority.
pub mod security_aggregate_results;

/// Original relational operand domain/presence checks; no native authority.
pub mod security_operand_values;

/// Optional conditional relational conformance; never native authority.
#[cfg(feature = "current-query-refinement-candidate")]
pub mod current_query_refinement;

pub mod column_custody;

pub mod raw_read;
pub mod table_lifecycle;

pub mod raw_action;

pub mod raw_bulk;

pub mod search;

pub mod table_operation;
pub mod table_seed;
pub mod table_query;
