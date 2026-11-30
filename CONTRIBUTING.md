# Contributing to otp-tray

Thanks for helping. This file covers the build, the tests, and the one rule that matters most.

## Build and run

Requirements: Rust stable (MSVC toolchain), Node 20.19 or newer, Windows 11.

```sh
npm ci
npm run tauri dev
```

## Tests and checks

Run these before opening a pull request. They match CI.

```sh
npm run build
cargo fmt --all --check
cargo clippy --workspace -- -D warnings
cargo test --workspace -- --test-threads=1
```

The one real-Credential-Manager test is ignored by default. Run it only on your own machine, with `OTP_TRAY_KEYRING_TESTS=1` and `--ignored`.

## The zero-false-auto-copy rule

A detection may be copied automatically only when it has evidence: a code word nearby, emphasis (bold or large text), or digit boxes. A false auto-copy puts the wrong value on someone's clipboard, so the detector is held to a strict gate:

- `no_false_auto_copy` in `crates/otp-detector/tests/corpus.rs` fails the build if any negative fixture reaches high confidence.
- Do not weaken this test, and do not move a negative fixture to the positive set to make it pass.
- If a change causes a false auto-copy, fix the detector or the fixture expectation with a clear reason in the pull request.

## Adding fixtures

- Fixtures are **synthetic only**. Write the email yourself, with made-up names, addresses and codes.
- **Never add a real email**, including one you have redacted. Headers, timestamps and link tokens can identify a person.
- Put positives in `crates/otp-detector/tests/fixtures/positive/` and negatives in `.../negative/`.
- Add an entry to `crates/otp-detector/tests/fixtures/manifest.toml` with `file`, `expect` and `value` (for codes), and `min_confidence`.

## Pull requests

- Keep changes focused, and explain the user-visible effect in the description.
- Do not add dependencies without saying why in the description.
- Do not log email bodies, codes, or passwords, even at debug level.
