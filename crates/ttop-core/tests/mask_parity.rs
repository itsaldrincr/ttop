//! `fixtures/mask_parity.json` holds argument lists and what the reference
//! masker (`procs`'s `mask_args`, 2026-12-12) made of them, each argument
//! UTF-8 XORed with 0x5A and hex-encoded, so secret scanners (which decode
//! plain hex) do not trip on the synthetic tokens.

use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    args: Vec<String>,
    masked: Vec<String>,
}

fn unhex(s: &str) -> String {
    let bytes: Vec<u8> = (0..s.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .map(|b| b ^ 0x5A)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn masks_exactly_like_procs() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("fixtures/mask_parity.json")).expect("fixture parses");
    let mismatches: Vec<String> = cases
        .iter()
        .filter_map(|c| {
            let args: Vec<String> = c.args.iter().map(|a| unhex(a)).collect();
            let want: Vec<String> = c.masked.iter().map(|a| unhex(a)).collect();
            let ours = ttop_core::mask::mask_args(&args);
            (ours != want).then(|| format!("{args:?}\n  procs: {want:?}\n  ttop:  {ours:?}"))
        })
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} of {} differ:\n{}",
        mismatches.len(),
        cases.len(),
        mismatches.join("\n")
    );
}
