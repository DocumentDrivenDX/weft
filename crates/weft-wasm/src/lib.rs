// SPDX-License-Identifier: MIT OR Apache-2.0

#[cfg(not(feature = "copy-only"))]
mod full;

/// Validate the primitive JS string before wasm-bindgen can replace unpaired
/// UTF-16 units. Work and allocation are bounded by the actual framed input.
fn strict_text(value:&js_sys::JsString,maximum:usize)->Result<String,wasm_bindgen::JsValue>{
    let fail=||wasm_bindgen::JsValue::from_str("WFT-CURRENT-QUERY-TEXT: Original Unicode text refused");
    let raw:&wasm_bindgen::JsValue=value.as_ref();if !raw.is_string(){return Err(fail());}
    let length=value.length();if length as usize>maximum{return Err(fail());}
    let mut i=0;let mut bytes=0usize;
    while i<length {
        let unit=value.char_code_at(i) as u16;
        let width=if (0xd800..=0xdbff).contains(&unit){
            if i+1>=length || !(0xdc00..=0xdfff).contains(&(value.char_code_at(i+1) as u16)){return Err(fail());}
            i+=1;4
        }else if (0xdc00..=0xdfff).contains(&unit){return Err(fail());}
        else if unit<=0x7f {1}else if unit<=0x7ff {2}else {3};
        bytes=bytes.checked_add(width).ok_or_else(fail)?;if bytes>maximum{return Err(fail());}i+=1;
    }
    let text=raw.as_string().ok_or_else(fail)?;if text.len()!=bytes{return Err(fail());}Ok(text)
}

/// Local PGlite replica operations (CONTRACT-020 §16). The core request bounds
/// stay authoritative, so the transport bound is open; bad text throws instead
/// of being silently replaced with U+FFFD by the binding layer.
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn compile_truss_copy_json(request: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::local::compile_json(&strict_text(&request, usize::MAX)?))
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn check_truss_copy_json(program: js_sys::JsString, results: js_sys::JsString) -> Result<String, wasm_bindgen::JsValue> {
    Ok(weft_runtime::truss_graph::local::check_json(&strict_text(&program, usize::MAX)?, &strict_text(&results, usize::MAX)?))
}
