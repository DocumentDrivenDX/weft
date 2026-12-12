// SPDX-License-Identifier: MIT OR Apache-2.0
//! Weft C ABI (see `include/weft.h`). JSON in, JSON out, no callbacks.

use std::alloc::{alloc, dealloc, Layout};
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

static PROTOCOL: std::sync::OnceLock<CString> = std::sync::OnceLock::new();

fn error_envelope(message: &str) -> String {
    format!(r#"{{"outcome":"error","class":"execution_obligation","message":"{message}"}}"#)
}

fn into_raw(text: String) -> *mut c_char {
    // Interior NULs cannot occur in serde_json output; fall back to an envelope.
    CString::new(text)
        .unwrap_or_else(|_| CString::new(error_envelope("Output contained NUL")).unwrap())
        .into_raw()
}

/// # Safety
/// `name` and `input` must be NULL or valid NUL-terminated strings.
/// With panic-abort builds (including WebAssembly), a panic traps instead of
/// returning the error envelope handled by `catch_unwind` below.
#[no_mangle]
pub unsafe extern "C" fn weft_call(name: *const c_char, input: *const c_char) -> *mut c_char {
    if name.is_null() || input.is_null() {
        return into_raw(error_envelope("Name and input required"));
    }
    let (Ok(name), Ok(input)) = (CStr::from_ptr(name).to_str(), CStr::from_ptr(input).to_str()) else {
        return into_raw(error_envelope("UTF-8 name and input required"));
    };
    let output = catch_unwind(AssertUnwindSafe(|| weft_runtime::truss_host::call_json(name, input)))
        .unwrap_or_else(|_| error_envelope("Weft operation panicked"));
    into_raw(output)
}

/// # Safety
/// `output` must be NULL or a pointer returned by `weft_call` not yet freed.
#[no_mangle]
pub unsafe extern "C" fn weft_free(output: *mut c_char) {
    if !output.is_null() {
        drop(CString::from_raw(output));
    }
}

/// Reserve `size` bytes for a caller that cannot pass native pointers.
///
/// # Safety
/// The returned pointer must be released with `weft_dealloc` and the same size.
#[no_mangle]
pub extern "C" fn weft_alloc(size: usize) -> *mut u8 {
    let Some(layout) = Layout::from_size_align(size.max(1), 1).ok() else {
        return std::ptr::null_mut();
    };
    // SAFETY: layout has a non-zero size and alignment one.
    unsafe { alloc(layout) }
}

/// Release memory returned by `weft_alloc`.
///
/// # Safety
/// `ptr` must be NULL or have been returned by `weft_alloc(size)` and not freed.
#[no_mangle]
pub unsafe extern "C" fn weft_dealloc(ptr: *mut u8, size: usize) {
    if !ptr.is_null() {
        if let Ok(layout) = Layout::from_size_align(size.max(1), 1) {
            // SAFETY: the caller guarantees this pointer/layout came from weft_alloc.
            unsafe { dealloc(ptr, layout) };
        }
    }
}

#[no_mangle]
pub extern "C" fn weft_truss_host_protocol() -> *const c_char {
    PROTOCOL
        .get_or_init(|| CString::new(weft_runtime::truss_host::PROTOCOL).unwrap())
        .as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, input: &str) -> String {
        let name = CString::new(name).unwrap();
        let input = CString::new(input).unwrap();
        unsafe {
            let raw = weft_call(name.as_ptr(), input.as_ptr());
            let text = CStr::from_ptr(raw).to_str().unwrap().to_owned();
            weft_free(raw);
            text
        }
    }

    #[test]
    fn round_trips_through_the_c_abi() {
        let output = call(
            "compile_truss_installation_inspect_json",
            r#"{"protocol":"truss-host/0.1","operation":"installation.inspect","input":{}}"#,
        );
        assert!(output.starts_with(r#"{"program":"#), "{output}");
        assert!(call("nope", "{}").contains("unknown_operation"));
        unsafe {
            assert!(weft_call(std::ptr::null(), std::ptr::null()).is_null() == false);
            assert_eq!(
                CStr::from_ptr(weft_truss_host_protocol())
                    .to_str()
                    .unwrap(),
                "truss-host/0.3"
            );
        }
    }

    #[test]
    fn shared_protocol_transcript_through_c_abi() {
        let transcript: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tests/truss-host/protocol-transcript.json"
        ))
        .unwrap();
        assert_eq!(weft_runtime::truss_host::PROTOCOL, transcript["protocol"]);
        for case in transcript["cases"].as_array().unwrap() {
            let output: serde_json::Value = serde_json::from_str(&call(
                case["name"].as_str().unwrap(),
                &case["input"].to_string(),
            ))
            .unwrap();
            if let Some(protocol) = case.get("programProtocol").and_then(serde_json::Value::as_str) {
                assert_eq!(output["program"]["protocol"], protocol, "{}", case["id"]);
            }
            if case["programProtocol"].is_string() && case["name"] == "compile_truss_installation_inspect_json" {
                let checked = call(
                    "check_truss_installation_inspect_json",
                    &serde_json::json!({
                        "program": output["program"],
                        "results": {"statements":[{"rows":[["false",null,null,null,null,null,null]]}]}
                    })
                    .to_string(),
                );
                let checked: serde_json::Value = serde_json::from_str(&checked).unwrap();
                assert_eq!(checked["outcome"], "ok", "{}", case["id"]);
            }
            for (key, field) in [
                ("expectedOutcome", "outcome"),
                ("expectedCode", "code"),
                ("expectedClass", "class"),
            ] {
                if let Some(expected) = case.get(key).and_then(serde_json::Value::as_str) {
                    assert_eq!(output[field], expected, "{}", case["id"]);
                }
            }
        }
    }

    #[test]
    fn every_listed_operation_dispatches() {
        for name in weft_runtime::truss_host::OPERATIONS {
            let output = call(name, "{}");
            assert!(!output.contains("unknown_operation"), "{name}: {output}");
        }
    }
}
