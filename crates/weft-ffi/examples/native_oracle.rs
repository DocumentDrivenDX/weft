use std::ffi::{CStr, CString};
use std::io::{self, BufRead};

fn main() {
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    while let Some(name) = lines.next() {
        let name = CString::new(name.expect("operation name line")).expect("valid operation");
        let input = CString::new(lines.next().expect("JSON input line").expect("input line"))
            .expect("valid JSON input");
        // SAFETY: both arguments are valid NUL-terminated strings; the returned
        // C string is owned by the ABI and is released after copying it.
        unsafe {
            let output = weft_ffi::weft_call(name.as_ptr(), input.as_ptr());
            println!(
                "{}",
                CStr::from_ptr(output).to_str().expect("UTF-8 response")
            );
            weft_ffi::weft_free(output);
        }
    }
}
