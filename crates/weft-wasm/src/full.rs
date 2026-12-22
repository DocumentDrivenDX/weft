// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::strict_text;
/// Original ontology Subject/Record/Key source selection only; no authority.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn inspect_security_mapping_subject_key_json(request: js_sys::JsString, selection: js_sys::JsString) -> String {
    let Ok(selection)=strict_text(&selection,16_384) else {return weft_runtime::inspect_security_mapping_subject_key_json("","");};
    match strict_text(&request,4_000_000) {
        Ok(request)=>weft_runtime::inspect_security_mapping_subject_key_json(&request,&selection),
        Err(_)=>weft_runtime::inspect_security_mapping_subject_key_json("",&selection),
    }
}
/// Pure logical preparation; never native execution admission.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn prepare_security_mapping_json(request: js_sys::JsString) -> String {
    match strict_text(&request,4_000_000) {
        Ok(request)=>weft_runtime::prepare_security_mapping_json(&request),
        Err(_)=>weft_runtime::prepare_security_mapping_json(""),
    }
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_json(request: &str) -> String {
    weft_runtime::compile_json(request)
}

/// Explicit fixed Truss runtime lowering, shared with the Python binding.
/// Compilation alone grants no native execution or authorization.
#[cfg(feature = "truss-postgresql-pg18")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_runtime_json(request: &str) -> String {
    weft_runtime::compile_truss_runtime_json(request)
}

/// Typed page transport only; all page semantics remain in the shared compiler.
#[cfg(feature = "truss-postgresql-pg18")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_runtime_page_json(request:&js_sys::JsString,page_size:&wasm_bindgen::JsValue,after_json:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue> {
    Ok(weft_runtime::compile_truss_runtime_page_transport_json(
        &strict_text(request,16_777_216)?,page_size.as_f64().unwrap_or(f64::NAN),&strict_text(after_json,1_048_576)?))
}

#[cfg(feature = "test-original")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_json_with_conformance_configuration(request: &str, configuration: &str) -> String {
    weft_runtime::compile_json_with_conformance_configuration(request, configuration)
}

/// Explicit PathsKeys transport; generic compile_json retains its original composition.
#[cfg(feature = "ashlar-databricks-paths-keys")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_paths_keys_json(request: &str) -> String {
    weft_runtime::paths_keys::compile_json(request)
}

#[cfg(feature="ashlar-databricks-implicit-arithmetic")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_implicit_arithmetic_json(request: &str) -> String {
    weft_runtime::implicit_arithmetic::compile_json(request)
}

/// Opt-in source lineage candidate; no native authorization or execution.
#[cfg(feature="application-lineage-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn prepare_application_lineage_json(request:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{
 weft_runtime::prepare_application_lineage_json(&strict_text(&request,4_000_000)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))
}

/// Source-bound designation only. It cannot authorize a native operation.
#[cfg(feature="application-lineage-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn prepare_current_query_designations_json(request:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{
 weft_runtime::prepare_current_query_designations_json(&strict_text(&request,4_000_000)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))
}

/// Host-installed action preparation. Compiles plans; grants no execution authority.
#[wasm_bindgen::prelude::wasm_bindgen]
pub struct MutationCompiler {
    registry: weft_runtime::MutationRegistry,
}
#[wasm_bindgen::prelude::wasm_bindgen]
impl MutationCompiler {
    #[wasm_bindgen::prelude::wasm_bindgen(constructor)]
    pub fn new(configuration: &str) -> Result<MutationCompiler, wasm_bindgen::JsValue> {
        let registry = weft_runtime::MutationRegistry::from_json(configuration)
            .map_err(|d| wasm_bindgen::JsValue::from_str(&format!("{}: {}", d.code, d.message)))?;
        Ok(Self { registry })
    }
    #[cfg(feature="truss-browser-local")]
    pub fn register_browser_selection(&mut self,configuration:&str)->Result<usize,wasm_bindgen::JsValue>{
        weft_runtime::install_browser_mutation_backend(&mut self.registry,configuration)
            .map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))
    }
    pub fn lower_selection_json(&self,handle:usize,request:&str)->Result<String,wasm_bindgen::JsValue>{
        weft_runtime::lower_mutation_selection_json(&self.registry,handle,request)
            .map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))
    }
    pub fn compile_json(&self, request: &str) -> String {
        self.registry.compile_json(request)
    }
}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_raw_read_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue> { let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_raw_read_json(&original)) }

/// Pure preparation for a source-pinned PostgreSQL table query. The prepared
/// value carries no native connection, cursor, authorization, or result state.
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub struct TableQueryPreparation { inner: weft_runtime::PreparedTableQuery }
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
impl TableQueryPreparation {
    #[wasm_bindgen::prelude::wasm_bindgen(constructor)]
    pub fn new(request:&js_sys::JsString)->Result<TableQueryPreparation,wasm_bindgen::JsValue> {
        let source=strict_text(request,8_388_608)?;
        weft_runtime::PreparedTableQuery::prepare(&source)
            .map(|inner|Self{inner})
            .map_err(|error|wasm_bindgen::JsValue::from_str(error))
    }
    pub fn program_json(&self)->String { self.inner.program_json() }
    pub fn bind_json(&self,call:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue> {
        Ok(self.inner.bind_json(&strict_text(call,8_388_608)?))
    }
}

/// Module-level immutable query source index with lazy operation preparation.
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub struct TableQueryModulePreparation { inner: weft_runtime::PreparedTableQueryModule }
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
impl TableQueryModulePreparation {
    #[wasm_bindgen::prelude::wasm_bindgen(constructor)]
    pub fn new(request:&js_sys::JsString)->Result<TableQueryModulePreparation,wasm_bindgen::JsValue> {
        let source=strict_text(request,8_388_608)?;
        weft_runtime::PreparedTableQueryModule::prepare(&source)
            .map(|inner|Self{inner})
            .map_err(|error|wasm_bindgen::JsValue::from_str(error))
    }
    pub fn prepare_operation(&self,operation:&js_sys::JsString)->Result<TableQueryPreparation,wasm_bindgen::JsValue> {
        let id=strict_text(operation,256)?;
        self.inner.prepare_operation(&id).map(|inner|TableQueryPreparation{inner})
            .map_err(|error|wasm_bindgen::JsValue::from_str(error))
    }
}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_native_privilege_probes_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_native_privilege_probes_json(&original))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_native_privilege_probes_json(program:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(program,4_194_304)?;Ok(weft_runtime::check_native_privilege_probes_json(&original))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_native_action_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue> { let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_native_action_json(&original)) }

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_native_bulk_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue> { let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_native_bulk_json(&original)) }

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_search_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue> { let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_search_json(&original)) }
/// Original source preparation object; metadata never confers native authority.
#[cfg(feature="bounded-current-string-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub struct ApplicationLineagePreparation {inner:weft_runtime::ApplicationLineagePreparation}
#[cfg(feature="bounded-current-string-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn prepare_application_lineage(request:js_sys::JsString)->Result<ApplicationLineagePreparation,wasm_bindgen::JsValue>{
    let text=strict_text(&request,4_000_000)?;
    weft_runtime::prepare_application_lineage(&text).map(|inner|ApplicationLineagePreparation{inner}).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))
}
#[cfg(feature="bounded-current-string-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
impl ApplicationLineagePreparation {
    pub fn json(&self)->String{self.inner.json().to_owned()}
    pub fn prepare_current_query(&self)->Result<CurrentQueryPreparation,wasm_bindgen::JsValue>{self.inner.prepare_current_query().map(|inner|CurrentQueryPreparation{inner}).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
}
#[cfg(feature="bounded-current-string-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub struct CurrentQueryPreparation {inner:weft_runtime::CurrentQueryPreparation}
#[cfg(feature="bounded-current-string-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
impl CurrentQueryPreparation {
    pub fn lower_postgresql_bounded_current_rows_candidate_json(&self,binding:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{self.inner.lower_postgresql_bounded_current_rows_candidate_json(&strict_text(&binding,4_000_000)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
    pub fn check_postgresql_bounded_current_rows_candidate_json(&self,binding:js_sys::JsString,input:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{self.inner.check_postgresql_bounded_current_rows_candidate_json(&strict_text(&binding,4_000_000)?,&strict_text(&input,16_777_216)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
    pub fn lower_postgresql_bounded_current_contributors_candidate_json(&self,binding:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{self.inner.lower_postgresql_bounded_current_contributors_candidate_json(&strict_text(&binding,4_000_000)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
    pub fn check_postgresql_bounded_current_contributors_candidate_json(&self,binding:js_sys::JsString,input:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{self.inner.check_postgresql_bounded_current_contributors_candidate_json(&strict_text(&binding,4_000_000)?,&strict_text(&input,16_777_216)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
    pub fn lower_databricks_bounded_current_contributors_candidate_json(&self,binding:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{self.inner.lower_databricks_bounded_current_contributors_candidate_json(&strict_text(&binding,4_000_000)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
    pub fn check_databricks_bounded_current_contributors_candidate_json(&self,binding:js_sys::JsString,input:js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{self.inner.check_databricks_bounded_current_contributors_candidate_json(&strict_text(&binding,4_000_000)?,&strict_text(&input,16_777_216)?).map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
    pub fn is_from(&self,original:&ApplicationLineagePreparation)->bool{self.inner.is_from(&original.inner)}
    pub fn designation_json(&self)->String{self.inner.designation_json().to_owned()}
    pub fn native_request_json(&self)->Result<String,wasm_bindgen::JsValue>{self.inner.native_request_json().map_err(|d|wasm_bindgen::JsValue::from_str(&format!("{}: {}",d.code,d.message)))}
}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_engine_read_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(request,4_194_304)?;Ok(weft_runtime::engine_read::compile_json(&original))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_engine_related_read_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::engine_related_read::compile_json(&strict_text(request,4_194_304)?))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_engine_related_page_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::engine_related_read::compile_page_json(&strict_text(request,4_194_304)?))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_engine_read_json(program:&js_sys::JsString,current_request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let program=strict_text(program,4_194_304)?;let request=strict_text(current_request,4_194_304)?;Ok(weft_runtime::engine_read::check_json(&program,&request))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_engine_page_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::engine_read::compile_page_json(&strict_text(request,4_194_304)?))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_engine_page_json(program:&js_sys::JsString,current_request:&js_sys::JsString,after_json:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::engine_read::check_page_json(&strict_text(program,4_194_304)?,&strict_text(current_request,4_194_304)?,&strict_text(after_json,1_048_576)?))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_engine_export_json(program:&js_sys::JsString,current_request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::engine_export::compile_json(&strict_text(program,4_194_304)?,&strict_text(current_request,4_194_304)?))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_unity_search_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_unity_search_json(&original))}

#[cfg(feature="managed-delta-mutation-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_managed_action_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_managed_action_json(&original))}
#[cfg(feature="managed-delta-mutation-candidate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_managed_bulk_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_managed_bulk_json(&original))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_related_read_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let original=strict_text(request,4_194_304)?;Ok(weft_runtime::compile_related_read_json(&original))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_table_operation_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::compile_table_operation_json(&strict_text(request,4_194_304)?))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_table_operation_json(program:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::check_table_operation_json(&strict_text(program,33_554_432)?))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_table_seed_json(request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::compile_table_seed_json(&strict_text(request,16_777_216)?))}
#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_table_seed_json(program:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{Ok(weft_runtime::check_table_seed_json(&strict_text(program,33_554_432)?))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name=check_engine_temporal_read_shape_json)]
pub fn check_engine_temporal_read_shape_json(program:&js_sys::JsString,request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let program=strict_text(program,4_194_304)?;let request=strict_text(request,4_194_304)?;Ok(weft_runtime::engine_temporal::check_json(&program,&request,None,false,true))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name=check_engine_temporal_page_shape_json)]
pub fn check_engine_temporal_page_shape_json(program:&js_sys::JsString,request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let program=strict_text(program,4_194_304)?;let request=strict_text(request,4_194_304)?;Ok(weft_runtime::engine_temporal::check_json(&program,&request,None,true,true))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name=check_engine_temporal_read_json)]
pub fn check_engine_temporal_read_json(program:&js_sys::JsString,request:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let program=strict_text(program,4_194_304)?;let request=strict_text(request,4_194_304)?;Ok(weft_runtime::engine_temporal::check_json(&program,&request,None,false,false))}

#[cfg(feature="raw-postgresql-reads")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name=check_engine_temporal_page_json)]
pub fn check_engine_temporal_page_json(program:&js_sys::JsString,request:&js_sys::JsString,after_json:&js_sys::JsString)->Result<String,wasm_bindgen::JsValue>{let program=strict_text(program,4_194_304)?;let request=strict_text(request,4_194_304)?;let after=strict_text(after_json,1_048_576)?;Ok(weft_runtime::engine_temporal::check_json(&program,&request,Some(&after),true,false))}

/// Truss host operations (Truss CONTRACT-015). Pure JSON; no I/O or authority.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_installation_inspect_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_host::compile_truss_installation_inspect_json(&strict_text(&request, usize::MAX)?))
}

/// Truss host protocol advertised by this embedding.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn truss_host_protocol() -> String {
    weft_runtime::truss_host::PROTOCOL.to_owned()
}

/// Generic Truss host operation dispatcher used by protocol transcript harnesses.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn call_truss_host_json(name: js_sys::JsString, input: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_host::call_json(&strict_text(&name, usize::MAX)?, &strict_text(&input, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_installation_inspect_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_host::check_truss_installation_inspect_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
/// Truss graph operations (Truss CONTRACT-020). Pure JSON; no I/O or authority.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_object_read_by_key_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::object_read::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_object_read_by_key_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::object_read::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_edge_read_by_key_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::edge_read::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_edge_read_by_key_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::edge_read::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_graph_apply_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::apply::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_apply_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::apply::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_feed_read_after_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::feed::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_feed_read_after_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::feed::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_history_revisions_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::history::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_history_revisions_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::history::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_edges_neighborhood_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::neighborhood::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_edges_neighborhood_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::neighborhood::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_graph_closure_inspect_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::closure::compile_json(&strict_text(&request, usize::MAX)?))
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_closure_inspect_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::closure::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_graph_changes_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::copy::compile_changes_json(&strict_text(&request, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_changes_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::copy::check_changes_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_changes_row_json(program: js_sys::JsString, state: js_sys::JsString, row: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::copy::check_changes_row_json(&strict_text(&program, usize::MAX)?, &strict_text(&state, usize::MAX)?, &strict_text(&row, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_graph_reset_positions_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::copy::compile_reset_json(&strict_text(&request, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_reset_positions_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::copy::check_reset_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_graph_replace_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::replace::compile_json(&strict_text(&request, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_replace_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::replace::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_graph_apply_batch_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::apply_batch::compile_json(&strict_text(&request, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_graph_apply_batch_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::apply_batch::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[cfg(feature = "truss-admin")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_installation_install_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::install::compile_json(&strict_text(&request, usize::MAX)?))
}

#[cfg(feature = "truss-admin")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_installation_install_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::install::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[cfg(feature = "truss-admin")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_catalog_accept_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::accept::compile_json(&strict_text(&request, usize::MAX)?))
}

#[cfg(feature = "truss-admin")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_catalog_accept_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::accept::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}

#[cfg(feature = "truss-admin")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_module_access_grant_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::grant::compile_json(&strict_text(&request, usize::MAX)?))
}

#[cfg(feature = "truss-admin")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_module_access_grant_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::grant::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
