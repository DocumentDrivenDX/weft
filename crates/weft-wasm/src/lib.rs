// SPDX-License-Identifier: MIT OR Apache-2.0

#[cfg(not(feature = "copy-only"))]
mod full;

/// Local PGlite replica operations (CONTRACT-020 §16).
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_copy_json(request: &str) -> String {
    weft_runtime::truss_graph::local::compile_json(request)
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_copy_json(program: &str, results: &str) -> String {
    weft_runtime::truss_graph::local::check_json(program, results)
}
