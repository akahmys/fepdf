//! A `.p12`/`.pfx` file read with a password (RFC 7292; ROADMAP AD-3, AE-6).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = fepdf_syntax::pkcs12::open(data, "fuzz");
});
