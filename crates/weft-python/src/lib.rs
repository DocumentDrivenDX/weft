// SPDX-License-Identifier: MIT OR Apache-2.0
use pyo3::prelude::*;
/// Original ontology Subject/Record/Key source selection only; no authority.
#[pyfunction]
fn inspect_security_mapping_subject_key_json(request: &str, selection: &str) -> String {
    weft_runtime::inspect_security_mapping_subject_key_json(request, selection)
}
#[pyfunction]
fn prepare_security_mapping_json(request: &str) -> String {
    weft_runtime::prepare_security_mapping_json(request)
}
#[pyfunction]
fn compile_json(request: &str) -> String {
    weft_runtime::compile_json(request)
}
/// Explicit PathsKeys transport; generic compile_json retains its original composition.
#[cfg(feature = "ashlar-databricks-paths-keys")]
#[pyfunction]
fn compile_paths_keys_json(request: &str) -> String {
    weft_runtime::paths_keys::compile_json(request)
}
#[cfg(feature = "test-original")]
#[pyfunction]
fn compile_json_with_conformance_configuration(request: &str, configuration: &str) -> String {
    weft_runtime::compile_json_with_conformance_configuration(request, configuration)
}
/// Host-selected production Truss PG18 composition, not a conformance feature.
#[cfg(feature = "truss-postgresql-pg18")]
#[pyfunction]
fn compile_truss_postgresql_json(request: &str, composition: &str) -> String {
    weft_runtime::compile_truss_postgresql_json(request, composition)
}
/// Truss host operations (Truss CONTRACT-015). Pure JSON; no I/O or authority.
#[pyfunction]
fn compile_truss_installation_inspect_json(request: &str) -> String {
    weft_runtime::truss_host::compile_truss_installation_inspect_json(request)
}
#[pyfunction]
fn check_truss_installation_inspect_json(program: &str, results: &str) -> String {
    weft_runtime::truss_host::check_truss_installation_inspect_json(program, results)
}
#[pyfunction]
fn call_truss_host_json(name: &str, input: &str) -> String {
    weft_runtime::truss_host::call_json(name, input)
}
/// Truss graph operations (Truss CONTRACT-020). Pure JSON; no I/O or authority.
macro_rules! graph_pairs {
    ($(($compile:ident, $check:ident, $module:ident)),* $(,)?) => {
        $(
            #[pyfunction]
            fn $compile(request: &str) -> String {
                weft_runtime::truss_graph::$module::compile_json(request)
            }
            #[pyfunction]
            fn $check(program: &str, results: &str) -> String {
                weft_runtime::truss_graph::$module::check_json(program, results)
            }
        )*
        fn add_graph_pairs(m: &Bound<'_, PyModule>) -> PyResult<()> {
            $(
                m.add_function(wrap_pyfunction!($compile, m)?)?;
                m.add_function(wrap_pyfunction!($check, m)?)?;
            )*
            Ok(())
        }
    };
}
graph_pairs!(
    (compile_truss_module_access_grant_json, check_truss_module_access_grant_json, grant),
    (compile_truss_catalog_accept_json, check_truss_catalog_accept_json, accept),
    (compile_truss_installation_install_json, check_truss_installation_install_json, install),
    (compile_truss_object_read_by_key_json, check_truss_object_read_by_key_json, object_read),
    (compile_truss_edge_read_by_key_json, check_truss_edge_read_by_key_json, edge_read),
    (compile_truss_records_read_json, check_truss_records_read_json, record_read),
    (compile_truss_graph_apply_json, check_truss_graph_apply_json, apply),
    (compile_truss_feed_read_after_json, check_truss_feed_read_after_json, feed),
    (compile_truss_history_revisions_json, check_truss_history_revisions_json, history),
    (compile_truss_edges_neighborhood_json, check_truss_edges_neighborhood_json, neighborhood),
    (compile_truss_graph_closure_inspect_json, check_truss_graph_closure_inspect_json, closure)
);
#[pyfunction]
fn compile_truss_graph_changes_json(request: &str) -> String {
    weft_runtime::truss_graph::copy::compile_changes_json(request)
}
#[pyfunction]
fn check_truss_graph_changes_json(program: &str, results: &str) -> String {
    weft_runtime::truss_graph::copy::check_changes_json(program, results)
}
#[pyfunction]
fn check_truss_graph_changes_row_json(program: &str, state: &str, row: &str) -> String {
    weft_runtime::truss_graph::copy::check_changes_row_json(program, state, row)
}
#[pyfunction]
fn compile_truss_graph_reset_positions_json(request: &str) -> String {
    weft_runtime::truss_graph::copy::compile_reset_json(request)
}
#[pyfunction]
fn check_truss_graph_reset_positions_json(program: &str, results: &str) -> String {
    weft_runtime::truss_graph::copy::check_reset_json(program, results)
}
#[pyfunction]
fn compile_truss_graph_replace_json(request: &str) -> String {
    weft_runtime::truss_graph::replace::compile_json(request)
}
#[pyfunction]
fn check_truss_graph_replace_json(program: &str, results: &str) -> String {
    weft_runtime::truss_graph::replace::check_json(program, results)
}
#[pyfunction]
fn compile_truss_graph_apply_batch_json(request: &str) -> String {
    weft_runtime::truss_graph::apply_batch::compile_json(request)
}
#[pyfunction]
fn check_truss_graph_apply_batch_json(program: &str, results: &str) -> String {
    weft_runtime::truss_graph::apply_batch::check_json(program, results)
}
/// Stored-record audit of `records.read` pages (Truss CONTRACT-020 section 14.8).
/// Pure JSON; no I/O or authority. Preparation digest-checks the five engine
/// resources once and prepares each referenced source document exactly once; each
/// scan session then proves rows under one admitted policy and reports bounded,
/// aggregateable findings that never quote stored values.
#[pyclass(frozen, module = "weft")]
struct PreparedRecordAudit {
    inner: std::sync::Arc<weft_runtime::truss_graph::record_check::RecordAudit>,
}
fn record_audit_error(e: weft_runtime::truss_graph::record_check::RecordAuditError) -> PyErr {
    pyo3::exceptions::PyValueError::new_err(format!("{}: {}", e.code, e.detail))
}
#[pymethods]
impl PreparedRecordAudit {
    /// Start one scan session. `policy_json` selects the check policy: omitted or
    /// null means the default full policy; otherwise exactly
    /// `{"mode":"sample","every":n}` with n an integer from 2 through 1000000.
    /// Invalid options refuse as RECORD_AUDIT_OPTION_INVALID before any row counts.
    #[pyo3(signature=(policy_json=None))]
    fn scan(&self, policy_json: Option<&str>) -> PyResult<RecordAuditScan> {
        let inner = weft_runtime::truss_graph::record_check::RecordAuditScan::from_options_text(
            std::sync::Arc::clone(&self.inner),
            policy_json,
        )
        .map_err(record_audit_error)?;
        Ok(RecordAuditScan { inner })
    }
}
#[pyfunction]
#[pyo3(signature=(context, resources))]
fn prepare_record_audit_json(context: &str, resources: Vec<String>) -> PyResult<PreparedRecordAudit> {
    let texts: Vec<&str> = resources.iter().map(String::as_str).collect();
    let texts: [&str; 5] = texts.try_into().map_err(|texts: Vec<&str>| {
        pyo3::exceptions::PyValueError::new_err(format!(
            "RECORD_AUDIT_CONTEXT_INVALID: expected {} engine resource texts in ENGINE_RESOURCES order, got {}",
            weft_runtime::truss_graph::record_check::ENGINE_RESOURCES.len(),
            texts.len()
        ))
    })?;
    let inner =
        weft_runtime::truss_graph::record_check::RecordAudit::prepare_text(context, texts)
            .map_err(record_audit_error)?;
    Ok(PreparedRecordAudit { inner })
}
/// Pure structural check of one normalized storage-facts document: the closed
/// `weft-storage-facts/0.1` shape a backend adapter projects from its physical
/// store (counts, companion relations, duplicate key groups, guard hashes,
/// loader-written metadata and the load receipt). Structural checks always run in
/// full independently of any item sample, never quote stored payloads, and refuse
/// malformed input as STORAGE_FACT_INPUT_INVALID.
#[pyfunction]
fn check_storage_facts(facts_json: &str) -> PyResult<String> {
    weft_runtime::truss_graph::record_check::check_storage_facts_text(facts_json)
        .map_err(record_audit_error)
}
/// One bounded audit scan session over checked `records.read` pages. Feed every
/// page of one read exactly once, in order; finish renders the versioned report.
/// A malformed or oversized page refuses operationally and poisons the session:
/// later feeds and the report refuse as RECORD_AUDIT_SCAN_POISONED instead of
/// silently dropping rows, so data findings never hide an operational failure.
#[pyclass(module = "weft")]
struct RecordAuditScan {
    inner: weft_runtime::truss_graph::record_check::RecordAuditScan,
}
#[pymethods]
impl RecordAuditScan {
    /// Feed one page given as the text `records.read` returned. The continuation
    /// token passes through untouched; only its shape is proved.
    fn feed_page(&mut self, page: &str) -> PyResult<()> {
        self.inner.feed_page_text(page).map_err(record_audit_error)
    }
    /// Render the versioned report: the audit spec token, the admitted policy,
    /// scanned/checked/skipped counts, total and omitted findings, and at most 32
    /// findings, each naming the stable digest of one qualified stored identity.
    fn finish(&self) -> PyResult<String> {
        self.inner.finish_text().map_err(record_audit_error)
    }
    /// The admitted policy as JSON: `{"mode":"full"}` or `{"mode":"sample","every":n}`.
    fn policy(&self) -> String {
        self.inner.policy().to_json().to_string()
    }
}
#[pymodule]
fn weft(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add("TRUSS_HOST_PROTOCOL", weft_runtime::truss_host::PROTOCOL)?;
    m.add_function(wrap_pyfunction!(call_truss_host_json, m)?)?;
    m.add_function(wrap_pyfunction!(compile_truss_installation_inspect_json, m)?)?;
    m.add_function(wrap_pyfunction!(check_truss_installation_inspect_json, m)?)?;
    add_graph_pairs(m)?;
    m.add_function(wrap_pyfunction!(compile_truss_graph_changes_json, m)?)?;
    m.add_function(wrap_pyfunction!(check_truss_graph_changes_json, m)?)?;
    m.add_function(wrap_pyfunction!(check_truss_graph_changes_row_json, m)?)?;
    m.add_function(wrap_pyfunction!(compile_truss_graph_reset_positions_json, m)?)?;
    m.add_function(wrap_pyfunction!(check_truss_graph_reset_positions_json, m)?)?;
    m.add_function(wrap_pyfunction!(compile_truss_graph_replace_json, m)?)?;
    m.add_function(wrap_pyfunction!(check_truss_graph_replace_json, m)?)?;
    m.add_function(wrap_pyfunction!(compile_truss_graph_apply_batch_json, m)?)?;
    m.add_function(wrap_pyfunction!(check_truss_graph_apply_batch_json, m)?)?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_engine_temporal_page_json, m)?)?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_engine_temporal_read_json, m)?)?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_engine_temporal_page_shape_json, m)?)?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_engine_temporal_read_shape_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_raw_read_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_table_operation_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v2_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v3_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v4_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v5_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v6_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v7_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_generated_read_algebra_v8_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_table_operation_module_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_class::<PreparedTableOperationModule>()?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_class::<PreparedTableOperation>()?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_table_seed_json, m)?)?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_table_seed_json, m)?)?;
    #[cfg(feature="raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_table_operation_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_table_query_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_class::<PreparedTableQuery>()?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(prepare_table_query_module_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_class::<PreparedTableQueryModule>()?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_native_privilege_probes_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_native_privilege_probes_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_related_read_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_native_action_json, m)?)?;
    #[cfg(feature = "managed-delta-mutation-candidate")]
    m.add_function(wrap_pyfunction!(compile_managed_action_json, m)?)?;
    #[cfg(feature = "managed-delta-mutation-candidate")]
    m.add_function(wrap_pyfunction!(compile_managed_bulk_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_native_bulk_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_search_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_unity_search_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_engine_read_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_engine_related_read_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_engine_related_page_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_engine_read_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_engine_page_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(check_engine_page_json, m)?)?;
    #[cfg(feature = "raw-postgresql-reads")]
    m.add_function(wrap_pyfunction!(compile_engine_export_json, m)?)?;
    m.add_class::<MutationCompiler>()?;
    m.add_function(wrap_pyfunction!(prepare_record_audit_json, m)?)?;
    m.add_class::<PreparedRecordAudit>()?;
    m.add_class::<RecordAuditScan>()?;
    m.add_function(wrap_pyfunction!(check_storage_facts, m)?)?;
    #[cfg(feature = "truss-security-relationship-candidate")]
    {
        m.add_function(wrap_pyfunction!(
            prepare_truss_security_relationship_candidate_json,
            m
        )?)?;
        m.add_function(wrap_pyfunction!(
            inspect_truss_security_relationship_result_json,
            m
        )?)?;
    }
    m.add_function(wrap_pyfunction!(
        inspect_security_mapping_subject_key_json,
        m
    )?)?;
    m.add_function(wrap_pyfunction!(prepare_security_mapping_json, m)?)?;
    m.add_function(wrap_pyfunction!(compile_json, m)?)?;
    #[cfg(feature = "application-lineage-candidate")]
    {
        m.add_function(wrap_pyfunction!(prepare_application_lineage_json, m)?)?;
        m.add_function(wrap_pyfunction!(prepare_application_lineage, m)?)?;
        m.add_class::<ApplicationLineagePreparation>()?;
        m.add_class::<CurrentQueryPreparation>()?;
    }
    #[cfg(feature = "current-presence-candidate")]
    m.add_class::<CurrentPresencePreparation>()?;
    #[cfg(feature = "truss-postgresql-pg18")]
    m.add_function(wrap_pyfunction!(compile_truss_runtime_json, m)?)?;
    #[cfg(feature = "truss-postgresql-pg18")]
    m.add_function(wrap_pyfunction!(compile_truss_runtime_page_json, m)?)?;
    #[cfg(feature = "truss-postgresql-pg18")]
    m.add_function(wrap_pyfunction!(compile_truss_postgresql_json, m)?)?;
    #[cfg(feature = "ashlar-databricks-paths-keys")]
    m.add_function(wrap_pyfunction!(compile_paths_keys_json, m)?)?;
    #[cfg(feature = "test-original")]
    m.add_function(wrap_pyfunction!(
        compile_json_with_conformance_configuration,
        m
    )?)?;
    #[cfg(feature = "ashlar-databricks-implicit-arithmetic")]
    m.add_function(wrap_pyfunction!(compile_implicit_arithmetic_json, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION").replace("-dev.", ".dev"))?;
    Ok(())
}

#[cfg(feature = "ashlar-databricks-implicit-arithmetic")]
#[pyfunction]
fn compile_implicit_arithmetic_json(request: &str) -> String {
    weft_runtime::implicit_arithmetic::compile_json(request)
}

#[cfg(feature = "truss-postgresql-pg18")]
#[pyfunction]
fn compile_truss_runtime_json(request: &str) -> String {
    weft_runtime::compile_truss_runtime_json(request)
}

#[cfg(feature = "truss-postgresql-pg18")]
#[pyfunction]
#[pyo3(signature=(request,page_size,after=None))]
fn compile_truss_runtime_page_json(
    request: &str,
    page_size: u16,
    after: Option<Vec<String>>,
) -> String {
    weft_runtime::compile_truss_runtime_page_json(request, page_size, after)
}

/// Host-owned original mutation/action registry. This class executes no database effects.
#[pyclass]
struct MutationCompiler {
    registry: weft_runtime::MutationRegistry,
}
fn mutation_error(e: impl std::fmt::Display) -> PyErr {
    pyo3::exceptions::PyValueError::new_err(e.to_string())
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyclass(frozen, module = "weft")]
struct PreparedTableQuery {
    inner: weft_runtime::PreparedTableQuery,
}
#[cfg(feature = "raw-postgresql-reads")]
#[pymethods]
impl PreparedTableQuery {
    fn bind_json(&self, call: &str) -> String {
        self.inner.bind_json(call)
    }
    fn program_json(&self) -> String { self.inner.program_json() }
    fn export_generated_program_json(&self) -> PyResult<String> {
        self.inner.export_generated_program_json().map_err(mutation_error)
    }
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_table_query_json(request: &str) -> PyResult<PreparedTableQuery> {
    let inner=weft_runtime::PreparedTableQuery::prepare(request).map_err(mutation_error)?;
    Ok(PreparedTableQuery { inner })
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyclass(frozen, module = "weft")]
struct PreparedTableQueryModule { inner: weft_runtime::PreparedTableQueryModule }
#[cfg(feature = "raw-postgresql-reads")]
#[pymethods]
impl PreparedTableQueryModule {
    fn prepare(&self, operation: &str) -> PyResult<PreparedTableQuery> {
        let inner = self.inner.prepare_operation(operation).map_err(mutation_error)?;
        Ok(PreparedTableQuery { inner })
    }
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_table_query_module_json(request: &str) -> PyResult<PreparedTableQueryModule> {
    let inner = weft_runtime::PreparedTableQueryModule::prepare(request).map_err(mutation_error)?;
    Ok(PreparedTableQueryModule { inner })
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyclass(frozen, module = "weft")]
struct PreparedTableOperationModule { inner: weft_runtime::PreparedTableOperationModule }
#[cfg(feature = "raw-postgresql-reads")]
#[pymethods]
impl PreparedTableOperationModule {
    fn prepare(&self, operation: &str) -> PyResult<PreparedTableOperation> {
        let inner = self.inner.prepare_operation(operation).map_err(mutation_error)?;
        Ok(PreparedTableOperation { inner })
    }
    fn prepare_query(&self, operation: &str) -> PyResult<PreparedTableQuery> {
        let inner = self.inner.prepare_query(operation).map_err(mutation_error)?;
        Ok(PreparedTableQuery { inner })
    }
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyclass(frozen, module = "weft")]
struct PreparedTableOperation { inner: weft_runtime::PreparedTableOperation }
#[cfg(feature = "raw-postgresql-reads")]
#[pymethods]
impl PreparedTableOperation {
    fn bind_json(&self, call: &str) -> String { self.inner.bind_json(call) }
    fn bind_connection_json(&self, call: &str) -> String { self.inner.bind_connection_json(call) }
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_table_operation_module_json(request: &str) -> PyResult<PreparedTableOperationModule> {
    let inner = weft_runtime::PreparedTableOperationModule::prepare(request).map_err(mutation_error)?;
    Ok(PreparedTableOperationModule { inner })
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_json(request).map_err(mutation_error)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v2_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v2_json(request).map_err(mutation_error)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v3_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v3_json(request).map_err(mutation_error)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v4_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v4_json(request).map_err(mutation_error)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v5_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v5_json(request).map_err(mutation_error)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v6_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v6_json(request).map_err(mutation_error)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v8_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v8_json(request).map_err(mutation_error)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn prepare_generated_read_algebra_v7_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_generated_read_algebra_v7_json(request).map_err(mutation_error)
}
#[pymethods]
impl MutationCompiler {
    #[new]
    fn new(configuration: &str) -> PyResult<Self> {
        let registry = weft_runtime::MutationRegistry::from_json(configuration)
            .map_err(|e| mutation_error(format!("{}: {}", e.code, e.message)))?;
        Ok(Self { registry })
    }
    fn compile_json(&self, request: &str) -> String {
        self.registry.compile_json(request)
    }
    #[cfg(feature = "truss-postgresql-pg18")]
    fn register_truss_selection(&mut self, configuration: &str) -> PyResult<usize> {
        weft_runtime::install_truss_mutation_backend(&mut self.registry, configuration)
            .map_err(|e| mutation_error(format!("{}: {}", e.code, e.message)))
    }
    fn lower_selection_json(&self, handle: usize, request: &str) -> PyResult<String> {
        weft_runtime::lower_mutation_selection_json(&self.registry, handle, request)
            .map_err(|e| mutation_error(format!("{}: {}", e.code, e.message)))
    }
}

#[cfg(feature = "truss-security-relationship-candidate")]
#[pyfunction]
fn prepare_truss_security_relationship_candidate_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_truss_security_relationship_candidate_json(request)
        .map_err(|d| pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message)))
}
#[cfg(feature = "truss-security-relationship-candidate")]
#[pyfunction]
fn inspect_truss_security_relationship_result_json(request: &str) -> PyResult<String> {
    weft_runtime::inspect_truss_security_relationship_result_json(request)
        .map_err(|d| pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message)))
}

/// Opt-in source lineage candidate; no native authorization or execution.
#[cfg(feature = "application-lineage-candidate")]
#[pyfunction]
fn prepare_application_lineage_json(request: &str) -> PyResult<String> {
    weft_runtime::prepare_application_lineage_json(request)
        .map_err(|d| pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message)))
}

/// Core-issued immutable preparation. Actual source/current/native admission remains external.
#[cfg(feature = "application-lineage-candidate")]
#[pyclass(frozen, module = "weft")]
struct ApplicationLineagePreparation {
    inner: weft_runtime::ApplicationLineagePreparation,
}
#[cfg(feature = "application-lineage-candidate")]
#[pymethods]
impl ApplicationLineagePreparation {
    fn json(&self) -> &str {
        self.inner.json()
    }
    fn source_request_json(&self) -> &str {
        self.inner.source_request_json()
    }
    fn current_query_designations_json(&self) -> PyResult<String> {
        self.inner.current_query_designations_json().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })
    }
    #[cfg(feature = "current-presence-candidate")]
    fn prepare_current_presence(slf: PyRef<'_, Self>) -> PyResult<CurrentPresencePreparation> {
        let inner = slf.inner.prepare_current_presence().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })?;
        Ok(CurrentPresencePreparation {
            original: slf.into(),
            inner,
        })
    }
    fn prepare_current_query(slf: PyRef<'_, Self>) -> PyResult<CurrentQueryPreparation> {
        let inner = slf.inner.prepare_current_query().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })?;
        Ok(CurrentQueryPreparation {
            original: slf.into(),
            inner,
        })
    }
}
#[cfg(feature = "application-lineage-candidate")]
#[pyfunction]
fn prepare_application_lineage(request: &str) -> PyResult<ApplicationLineagePreparation> {
    weft_runtime::prepare_application_lineage(request)
        .map(|inner| ApplicationLineagePreparation { inner })
        .map_err(|d| pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message)))
}

/// Non-importable original-object custody. Possession establishes no native authority.
#[cfg(feature = "application-lineage-candidate")]
#[pyclass(frozen, module = "weft")]
struct CurrentQueryPreparation {
    original: Py<ApplicationLineagePreparation>,
    inner: weft_runtime::CurrentQueryPreparation,
}
#[cfg(feature = "application-lineage-candidate")]
#[pymethods]
impl CurrentQueryPreparation {
    fn source_preparation(&self, py: Python<'_>) -> PyResult<Py<ApplicationLineagePreparation>> {
        self.check_original(py)?;
        Ok(self.original.clone_ref(py))
    }
    fn designation_json(&self, py: Python<'_>) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .with_context(|_, designation, _| Ok(designation.json().to_owned()))
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-postgresql-scalar-candidate")]
    fn lower_postgresql_current_rows_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_postgresql_current_rows_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-postgresql-scalar-candidate")]
    fn lower_postgresql_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_postgresql_current_contributors_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-postgresql-scalar-candidate")]
    fn lower_postgresql_current_sum_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_postgresql_current_sum_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-databricks-scalar-candidate")]
    fn lower_databricks_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_databricks_current_contributors_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-databricks-scalar-candidate")]
    fn lower_databricks_current_sum_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_databricks_current_sum_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-spark-scalar-candidate")]
    fn lower_spark_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_spark_current_contributors_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    #[cfg(feature = "current-spark-scalar-candidate")]
    fn check_spark_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_spark_current_contributors_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "current-query-refinement-candidate")]
    fn check_postgresql_current_rows_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_postgresql_current_rows_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "current-query-refinement-candidate")]
    fn check_postgresql_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_postgresql_current_contributors_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "current-query-refinement-candidate")]
    fn check_postgresql_current_sum_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_postgresql_current_sum_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "current-query-refinement-candidate")]
    fn check_databricks_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_databricks_current_contributors_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "current-query-refinement-candidate")]
    fn check_databricks_current_sum_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_databricks_current_sum_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "bounded-current-string-candidate")]
    fn lower_postgresql_bounded_current_rows_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        self.inner
            .lower_postgresql_bounded_current_rows_candidate_json(&binding)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "bounded-current-string-candidate")]
    fn check_postgresql_bounded_current_rows_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_postgresql_bounded_current_rows_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "bounded-current-string-candidate")]
    fn lower_postgresql_bounded_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        self.inner
            .lower_postgresql_bounded_current_contributors_candidate_json(&binding)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "bounded-current-string-candidate")]
    fn check_postgresql_bounded_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_postgresql_bounded_current_contributors_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "bounded-current-string-candidate")]
    fn lower_databricks_bounded_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        self.inner
            .lower_databricks_bounded_current_contributors_candidate_json(&binding)
            .map_err(|_| refinement_python_failure())
    }
    #[cfg(feature = "bounded-current-string-candidate")]
    fn check_databricks_bounded_current_contributors_candidate_json(
        &self,
        py: Python<'_>,
        original_binding_json: &Bound<'_, PyAny>,
        refinement_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)
            .map_err(|_| refinement_python_failure())?;
        let binding = refinement_text(original_binding_json, 4_000_000)?;
        let input = refinement_text(refinement_input_json, 16_777_216)?;
        self.inner
            .check_databricks_bounded_current_contributors_candidate_json(&binding, &input)
            .map_err(|_| refinement_python_failure())
    }
    fn operand_count(&self, py: Python<'_>) -> PyResult<usize> {
        self.check_original(py)?;
        Ok(self.inner.operand_count())
    }
    fn native_request_json(&self, py: Python<'_>) -> PyResult<String> {
        self.check_original(py)?;
        self.inner.native_request_json().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })
    }

    #[cfg(feature = "current-postgresql-scalar-candidate")]
    fn lower_postgresql_scalar_candidate_json(
        &self,
        py: Python<'_>,
        binding: &str,
    ) -> PyResult<String> {
        self.check_original(py)?;
        self.inner
            .lower_postgresql_scalar_candidate_json(binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
}

#[cfg(feature = "application-lineage-candidate")]
impl CurrentQueryPreparation {
    fn check_original(&self, py: Python<'_>) -> PyResult<()> {
        if !self.inner.is_from(&self.original.bind(py).borrow().inner) {
            return Err(pyo3::exceptions::PyValueError::new_err(
                "WFT-CURRENT-QUERY-CONTEXT: Original current query context refused",
            ));
        }
        Ok(())
    }
}

#[cfg(feature = "current-query-refinement-candidate")]
fn refinement_python_failure() -> PyErr {
    pyo3::exceptions::PyValueError::new_err(
        "WFT-CURRENT-QUERY-REFINEMENT: Conditional current-query refinement refused",
    )
}
#[cfg(feature = "current-query-refinement-candidate")]
fn refinement_text(value: &Bound<'_, PyAny>, maximum: usize) -> PyResult<String> {
    if !value.is_exact_instance_of::<pyo3::types::PyString>()
        || value.len().map_err(|_| refinement_python_failure())? > maximum
    {
        return Err(refinement_python_failure());
    }
    let text = value
        .extract::<String>()
        .map_err(|_| refinement_python_failure())?;
    if text.len() > maximum {
        return Err(refinement_python_failure());
    }
    Ok(text)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_raw_read_json(request: &str) -> String {
    weft_runtime::compile_raw_read_json(request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_native_privilege_probes_json(request: &str) -> String {
    weft_runtime::compile_native_privilege_probes_json(request)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn check_native_privilege_probes_json(program: &str) -> String {
    weft_runtime::check_native_privilege_probes_json(program)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_native_action_json(request: &str) -> String {
    weft_runtime::compile_native_action_json(request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_native_bulk_json(request: &str) -> String {
    weft_runtime::compile_native_bulk_json(request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_search_json(request: &str) -> String {
    weft_runtime::compile_search_json(request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_engine_read_json(request: &str) -> String {
    weft_runtime::engine_read::compile_json(request)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_engine_related_read_json(request: &str) -> String {
    weft_runtime::engine_related_read::compile_json(request)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_engine_related_page_json(request: &str) -> String {
    weft_runtime::engine_related_read::compile_page_json(request)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn check_engine_read_json(program: &str, current_request: &str) -> String {
    weft_runtime::engine_read::check_json(program, current_request)
}
#[cfg(feature = "current-presence-candidate")]
fn presence_failure() -> PyErr {
    pyo3::exceptions::PyValueError::new_err(
        "WFT-CURRENT-PRESENCE-BRIDGE: Current presence bridge refused",
    )
}
#[cfg(feature = "current-presence-candidate")]
fn presence_text(value: &Bound<'_, PyAny>, maximum: usize) -> PyResult<String> {
    if !value.is_exact_instance_of::<pyo3::types::PyString>()
        || value.len().map_err(|_| presence_failure())? > maximum
    {
        return Err(presence_failure());
    }
    let text = value.extract::<String>().map_err(|_| presence_failure())?;
    if text.len() > maximum {
        return Err(presence_failure());
    }
    Ok(text)
}
/// Distinct issued type. No constructor, subclassing, report import or old methods.
#[cfg(feature = "current-presence-candidate")]
#[pyclass(frozen, module = "weft")]
struct CurrentPresencePreparation {
    original: Py<ApplicationLineagePreparation>,
    inner: weft_runtime::CurrentPresencePreparation,
}
#[cfg(feature = "current-presence-candidate")]
#[pymethods]
impl CurrentPresencePreparation {
    fn source_preparation(&self, py: Python<'_>) -> PyResult<Py<ApplicationLineagePreparation>> {
        self.check_original(py)?;
        Ok(self.original.clone_ref(py))
    }
    fn json(&self, py: Python<'_>) -> PyResult<String> {
        self.check_original(py)?;
        Ok(self.inner.json().to_owned())
    }
    fn native_request_json(&self, py: Python<'_>) -> PyResult<String> {
        self.check_original(py)?;
        self.inner.native_request_json().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })
    }
    #[cfg(feature = "current-presence-model-requirements-candidate")]
    fn model_requirements_json(&self, py: Python<'_>) -> PyResult<String> {
        self.check_original(py)?;
        self.inner.model_requirements_json().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })
    }
    #[cfg(feature = "current-presence-graph-requirements-candidate")]
    fn graph_requirements_json(&self, py: Python<'_>) -> PyResult<String> {
        self.check_original(py)?;
        self.inner.graph_requirements_json().map_err(|d| {
            pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
        })
    }
    fn lower_postgresql_current_presence_candidate_json(
        &self,
        py: Python<'_>,
        binding_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)?;
        let binding = presence_text(binding_json, 4_000_000)?;
        self.inner
            .lower_postgresql_current_presence_candidate_json(&binding)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
    fn check_postgresql_current_presence_candidate_json(
        &self,
        py: Python<'_>,
        binding_json: &Bound<'_, PyAny>,
        transport_input_json: &Bound<'_, PyAny>,
    ) -> PyResult<String> {
        self.check_original(py)?;
        let binding = presence_text(binding_json, 4_000_000)?;
        let input = presence_text(transport_input_json, 16_000_000)?;
        self.inner
            .check_postgresql_current_presence_candidate_json(&binding, &input)
            .map_err(|d| {
                pyo3::exceptions::PyValueError::new_err(format!("{}: {}", d.code, d.message))
            })
    }
}
#[cfg(feature = "current-presence-candidate")]
impl CurrentPresencePreparation {
    fn check_original(&self, py: Python<'_>) -> PyResult<()> {
        if !self.inner.is_from(&self.original.bind(py).borrow().inner) {
            return Err(presence_failure());
        }
        Ok(())
    }
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_engine_page_json(request: &str) -> String {
    weft_runtime::engine_read::compile_page_json(request)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn check_engine_page_json(program: &str, current_request: &str, after_json: &str) -> String {
    weft_runtime::engine_read::check_page_json(program, current_request, after_json)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_engine_export_json(program: &str, current_request: &str) -> String {
    weft_runtime::engine_export::compile_json(program, current_request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
fn compile_unity_search_json(request: &str) -> String {
    weft_runtime::compile_unity_search_json(request)
}

#[cfg(feature = "managed-delta-mutation-candidate")]
#[pyfunction]
pub fn compile_managed_action_json(request: &str) -> String {
    weft_runtime::compile_managed_action_json(request)
}
#[cfg(feature = "managed-delta-mutation-candidate")]
#[pyfunction]
pub fn compile_managed_bulk_json(request: &str) -> String {
    weft_runtime::compile_managed_bulk_json(request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_related_read_json(request: &str) -> String {
    weft_runtime::compile_related_read_json(request)
}

#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn compile_table_operation_json(request: &str) -> String {
    weft_runtime::compile_table_operation_json(request)
}
#[cfg(feature = "raw-postgresql-reads")]
#[pyfunction]
pub fn check_table_operation_json(program:&str)->String{weft_runtime::check_table_operation_json(program)}

#[cfg(feature="raw-postgresql-reads")]
#[pyfunction]
pub fn compile_table_seed_json(request:&str)->String{weft_runtime::compile_table_seed_json(request)}
#[cfg(feature="raw-postgresql-reads")]
#[pyfunction]
pub fn check_table_seed_json(program:&str)->String{weft_runtime::check_table_seed_json(program)}

#[cfg(feature="raw-postgresql-reads")]
#[pyfunction]
pub fn check_engine_temporal_read_shape_json(program: &str, original_request: &str) -> String { weft_runtime::engine_temporal::check_json(program,original_request,None,false,true) }

#[cfg(feature="raw-postgresql-reads")]
#[pyfunction]
pub fn check_engine_temporal_page_shape_json(program: &str, original_request: &str) -> String { weft_runtime::engine_temporal::check_json(program,original_request,None,true,true) }

#[cfg(feature="raw-postgresql-reads")]
#[pyfunction]
pub fn check_engine_temporal_read_json(program: &str, current_request: &str) -> String { weft_runtime::engine_temporal::check_json(program,current_request,None,false,false) }

#[cfg(feature="raw-postgresql-reads")]
#[pyfunction]
pub fn check_engine_temporal_page_json(program: &str, current_request: &str, after_json: &str) -> String { weft_runtime::engine_temporal::check_json(program,current_request,Some(after_json),true,false) }
