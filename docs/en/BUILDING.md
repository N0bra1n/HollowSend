# Building HollowSend

## Prerequisites

- **Rust**: `rustc` and `cargo` (tested with Rust 1.101.0)
- **Node.js & pnpm**: Node 22+ and `pnpm` (for Desktop frontend)
- **Linux Desktop**: `webkit2gtk-4.1` development libraries (`pkg-config --modversion webkit2gtk-4.1`)
- **Android**: Android SDK (compileSdk 37, minSdk 27) and JDK 17+

## Commands

### Run All Checks (Linux)

```bash
./scripts/check-all.sh
```

### Rust Core & Desktop Backend

```bash
cargo fmt --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### Desktop Frontend (Tauri 2)

```bash
cd desktop
pnpm install
pnpm build
```

### Android (`:app`)

```bash
./gradlew :app:assembleDebug :app:testDebugUnitTest
```

### Windows

Windows builds can run `cargo test --workspace` and `pnpm build` in `desktop/` with the MSVC Rust toolchain and WebView2. (Not yet tested locally on Windows.)
