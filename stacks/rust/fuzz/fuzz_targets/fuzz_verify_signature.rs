#![no_main]

use libfuzzer_sys::fuzz_target;
use webhook_ingestor::security::{Verifier, compute_signature};

fuzz_target!(|data: &[u8]| {
    let verifier = Verifier::new("fuzz-secret", None, 300);
    let as_str = String::from_utf8_lossy(data);
    let _ = verifier.verify(&as_str, &as_str, data, 1_734_000_000);

    let valid_sig = compute_signature("fuzz-secret", "1734000000", data);
    assert!(
        verifier
            .verify("1734000000", &valid_sig, data, 1_734_000_000)
            .is_ok()
    );
});
