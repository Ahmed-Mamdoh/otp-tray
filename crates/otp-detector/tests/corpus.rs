//! Fixture corpus: every `.eml` under `tests/fixtures` is run through the
//! parser and detector and compared with `manifest.toml`.
//!
//! `no_false_auto_copy` is the product gate: no negative may ever be `High`.

use std::fs;
use std::path::{Path, PathBuf};

use otp_detector::{Confidence, Detection, DetectionKind, detect, parse_rfc822};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Manifest {
    case: Vec<Case>,
}

#[derive(Debug, Deserialize)]
struct Case {
    file: String,
    expect: String,
    value: Option<String>,
    min_confidence: Option<String>,
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn manifest() -> Manifest {
    let raw = fs::read_to_string(fixtures().join("manifest.toml")).expect("manifest.toml");
    toml::from_str(&raw).expect("valid manifest")
}

fn run(file: &str) -> Option<Detection> {
    let bytes = fs::read(fixtures().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
    let email = parse_rfc822(&bytes).unwrap_or_else(|| panic!("{file}: unparseable"));
    detect(&email)
}

fn describe(d: &Option<Detection>) -> String {
    match d {
        None => "none".into(),
        Some(d) => {
            let (kind, value) = match &d.kind {
                DetectionKind::Code(v) => ("code", v),
                DetectionKind::Link(v) => ("link", v),
            };
            format!("{kind} {value} ({:?})", d.confidence)
        }
    }
}

/// Why `got` does not satisfy `case`, if it does not.
fn failure(case: &Case, got: &Option<Detection>) -> Option<String> {
    let min = match case.min_confidence.as_deref() {
        Some("high") => Confidence::High,
        _ => Confidence::Medium,
    };
    match (case.expect.as_str(), got) {
        ("none", None) => None,
        ("none", Some(_)) => Some("expected no detection".into()),
        (_, None) => Some("nothing detected".into()),
        (expect, Some(d)) => {
            let (kind, value) = match &d.kind {
                DetectionKind::Code(v) => ("code", v),
                DetectionKind::Link(v) => ("link", v),
            };
            if kind != expect {
                Some(format!("expected a {expect}"))
            } else if Some(value) != case.value.as_ref() {
                Some(format!("expected value {:?}", case.value))
            } else if d.confidence < min {
                Some(format!("expected at least {min:?}"))
            } else {
                None
            }
        }
    }
}

#[test]
fn corpus_matches_manifest() {
    let manifest = manifest();
    let mut failures = Vec::new();
    let (mut high_total, mut high_hit) = (0, 0);
    for case in &manifest.case {
        let got = run(&case.file);
        if case.expect != "none" && case.min_confidence.as_deref() == Some("high") {
            high_total += 1;
            let hit = got
                .as_ref()
                .is_some_and(|d| d.confidence == Confidence::High && failure(case, &got).is_none());
            high_hit += usize::from(hit);
        }
        if let Some(why) = failure(case, &got) {
            failures.push(format!(
                "{:<44} {:<28} got: {}",
                case.file,
                why,
                describe(&got)
            ));
        }
    }
    let percent = 100.0 * high_hit as f64 / high_total.max(1) as f64;
    eprintln!("High recall: {high_hit}/{high_total} positives ({percent:.1}%)");
    assert!(
        failures.is_empty(),
        "{} corpus failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(percent >= 85.0, "High recall {percent:.1}% is below 85%");
}

#[test]
fn no_false_auto_copy() {
    let mut count = 0;
    let mut bad = Vec::new();
    for entry in fs::read_dir(fixtures().join("negative")).expect("negative dir") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "eml") {
            continue;
        }
        count += 1;
        let file = format!("negative/{}", path.file_name().unwrap().to_string_lossy());
        let got = run(&file);
        if got
            .as_ref()
            .is_some_and(|d| d.confidence == Confidence::High)
        {
            bad.push(format!("{file}: {}", describe(&got)));
        }
    }
    assert!(count >= 40, "only {count} negative fixtures");
    assert!(bad.is_empty(), "auto-copied non-codes:\n{}", bad.join("\n"));
}
