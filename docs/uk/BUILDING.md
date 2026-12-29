# Збірка HollowSend

## Передумови

- **Rust**: `rustc` та `cargo` (перевірено на Rust 1.101.0)
- **Node.js та pnpm**: Node 22+ і `pnpm` (для фронтенду Desktop)
- **Linux Desktop**: бібліотеки розробки `webkit2gtk-4.1` (`pkg-config --modversion webkit2gtk-4.1`)
- **Android**: Android SDK (compileSdk 37, minSdk 27) та JDK 17+

## Команди

### Запуск усіх перевірок (Linux)

```bash
./scripts/check-all.sh
```

### Ядро Rust і бекенд Desktop

```bash
cargo fmt --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### Фронтенд Desktop (Tauri 2)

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

Збірки для Windows можуть виконувати `cargo test --workspace` і `pnpm build` у `desktop/` з тулчейном MSVC Rust та WebView2. (Локально на Windows ще не тестувалося.)
