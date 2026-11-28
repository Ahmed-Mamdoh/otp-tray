//! Robustness: hostile or damaged input must never make the parser or the
//! detector panic, and a truncated big mail must still yield its code.
//!
//! Mutations come from a fixed-seed PRNG, so a failure reproduces exactly.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use otp_detector::{Confidence, DetectionKind, detect, parse_rfc822};

const MUTATIONS_PER_FIXTURE: u64 = 50;

/// xorshift64*: tiny, deterministic, good enough for fuzzing.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform-ish value in `0..n` (`n` must be above zero).
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn all_fixtures() -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for dir in ["positive", "negative"] {
        let mut entries: Vec<_> = fs::read_dir(fixtures().join(dir))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "eml"))
            .collect();
        entries.sort();
        for p in entries {
            let name = format!("{dir}/{}", p.file_name().unwrap().to_string_lossy());
            out.push((name, fs::read(&p).unwrap()));
        }
    }
    out
}

/// Byte offsets of every line that starts with `--` (MIME boundaries).
fn boundary_lines(raw: &[u8]) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    let mut start = 0;
    while start < raw.len() {
        let end = raw[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(raw.len(), |i| start + i + 1);
        if raw[start..end].starts_with(b"--") {
            lines.push((start, end));
        }
        start = end;
    }
    lines
}

fn mutate(raw: &[u8], kind: u64, rng: &mut Rng) -> Vec<u8> {
    let mut m = raw.to_vec();
    match kind % 5 {
        // Truncate at a random offset.
        0 => m.truncate(rng.below(raw.len() + 1)),
        // Flip a handful of bytes.
        1 => {
            for _ in 0..=rng.below(16) {
                let i = rng.below(m.len());
                m[i] = rng.next() as u8;
            }
        }
        // Repeat a MIME boundary line somewhere else.
        2 => {
            let lines = boundary_lines(raw);
            if !lines.is_empty() {
                let (s, e) = lines[rng.below(lines.len())];
                let line = raw[s..e].to_vec();
                let at = rng.below(m.len() + 1);
                m.splice(at..at, line);
            }
        }
        // Insert NUL bytes.
        3 => {
            for _ in 0..=rng.below(8) {
                let at = rng.below(m.len() + 1);
                m.insert(at, 0);
            }
        }
        // Insert one huge header line near the top.
        _ => {
            let at = raw.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
            let mut line = b"X-Junk: ".to_vec();
            line.extend(std::iter::repeat_n(b'a', 16 * 1024 + rng.below(16 * 1024)));
            line.extend_from_slice(b"\r\n");
            m.splice(at..at, line);
        }
    }
    m
}

fn run(raw: &[u8]) {
    if let Some(email) = parse_rfc822(raw) {
        let _ = detect(&email);
    }
}

#[test]
fn mutated_fixtures_never_panic() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut runs = 0;
    for (name, raw) in all_fixtures() {
        assert!(!raw.is_empty(), "{name}: empty fixture");
        for i in 0..MUTATIONS_PER_FIXTURE {
            let mutated = mutate(&raw, i, &mut rng);
            let outcome = catch_unwind(AssertUnwindSafe(|| run(&mutated)));
            if outcome.is_err() {
                let path = std::env::temp_dir().join("otp-detector-panic-input.eml");
                let _ = fs::write(&path, &mutated);
                panic!(
                    "{name}: mutation {i} (kind {}) panicked; input saved to {}",
                    i % 5,
                    path.display()
                );
            }
            runs += 1;
        }
    }
    assert!(runs >= 50, "ran {runs} mutations");
}

/// The watcher downloads only the first 512 KiB. A code in the text part
/// must survive a cut inside a big base64 attachment that follows it.
#[test]
fn truncated_large_mail_still_detects_the_code() {
    const CAP: usize = 512 * 1024;
    let mut mail = String::new();
    mail.push_str("From: \"Acme\" <no-reply@acme.example>\r\n");
    mail.push_str("To: user@example.com\r\n");
    mail.push_str("Subject: Your Acme verification code\r\n");
    mail.push_str("MIME-Version: 1.0\r\n");
    mail.push_str("Content-Type: multipart/mixed; boundary=\"=_big_boundary\"\r\n\r\n");
    mail.push_str("--=_big_boundary\r\n");
    mail.push_str("Content-Type: text/plain; charset=utf-8\r\n\r\n");
    mail.push_str("Your Acme verification code is:\r\n\r\n482913\r\n\r\n");
    mail.push_str("It expires in 10 minutes. If you did not request it, ignore this email.\r\n");
    mail.push_str("--=_big_boundary\r\n");
    mail.push_str("Content-Type: application/octet-stream\r\n");
    mail.push_str("Content-Transfer-Encoding: base64\r\n");
    mail.push_str("Content-Disposition: attachment; filename=\"big.bin\"\r\n\r\n");
    let mut rng = Rng(42);
    const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    while mail.len() < 3 * CAP {
        let line: String = (0..76).map(|_| B64[rng.below(64)] as char).collect();
        mail.push_str(&line);
        mail.push_str("\r\n");
    }
    mail.push_str("\r\n--=_big_boundary--\r\n");
    let raw = mail.as_bytes();
    assert!(raw.len() > 2 * CAP);

    let truncated = &raw[..CAP];
    let email = parse_rfc822(truncated).expect("truncated mail parses");
    let det = detect(&email).expect("code still detected");
    assert_eq!(det.kind, DetectionKind::Code("482913".into()));
    assert_eq!(det.confidence, Confidence::High);
}
