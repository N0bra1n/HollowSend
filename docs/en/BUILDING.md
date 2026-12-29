# Building HollowSend

## Prerequisites

- **Rust**: `rustc` and `cargo` (the workspace is on edition 2024; the current development environment uses Rust 1.101.0).
- **Desktop frontend**: Node.js and pnpm.
- **Linux Tauri build**: WebKitGTK 4.1 development libraries and the other Tauri Linux prerequisites for your distribution. Check `pkg-config --modversion webkit2gtk-4.1`.
- **Android**: Android SDK with platform/build tools for API 37. The app uses `minSdk 27`, `targetSdk 37`, and Java 11 bytecode. Gradle is configured to run its daemon on Java 25 through the Foojay toolchain resolver.

The repository includes Android native libraries for `arm64-v8a` and `x86_64`. Rebuilding those Rust libraries requires the Android NDK and `cargo-ndk`; the Gradle build does not compile them automatically.

## Checks

Run the project check script from the repository root on Linux:

```bash
(cd desktop && pnpm install --frozen-lockfile)
./scripts/check-all.sh
```

It runs Rust formatting, workspace tests and Clippy, the Desktop frontend build, and Android debug assembly/unit tests.

The individual commands are:

```bash
cargo fmt --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
(cd desktop && pnpm install --frozen-lockfile && pnpm build)
./gradlew :app:assembleDebug :app:testDebugUnitTest
```

The full Tauri desktop bundle can be built from `desktop/` with `pnpm tauri build` after installing the platform prerequisites. Windows builds require the MSVC Rust toolchain and WebView2; Windows has not been verified in this project.
