## What and why

## Checks

- [ ] `npm run build`, `cargo fmt --all --check`, `cargo clippy --workspace -- -D warnings` and `cargo test --workspace -- --test-threads=1` pass
- [ ] Detector changes come with a synthetic fixture (no real emails) and a manifest entry
- [ ] `no_false_auto_copy` is untouched and still passes
