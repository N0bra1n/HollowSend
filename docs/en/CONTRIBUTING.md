# Contributing to HollowSend

## Engineering Guidelines

1. **Core-first**: Place protocol, cryptography, discovery, and transfer logic in `core/crates/`, never duplicated in Kotlin or TypeScript.
2. **Bounded memory**: Stream files in chunks; never buffer whole files in RAM.
3. **Zero warnings**: Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `pnpm build`, and `./gradlew :app:testDebugUnitTest` before submitting changes.
4. **Bilingual docs**: Keep `docs/en/` and `docs/uk/` synchronized with actual implemented behavior.
