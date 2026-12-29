# HollowSend

Відкритий, орієнтований на приватність кросплатформний застосунок для швидкої P2P-передачі файлів на базі спільного ядра Rust, нативного клієнта Android (Kotlin + Jetpack Compose) та десктопного клієнта Tauri 2 (React + TypeScript).

> **Поточний стан:** Етап 1 (Фундамент) — монорепозиторій, робочий простір Rust (`hs-protocol`, `hs-security`, `hs-discovery`, `hs-network`, `hs-transfer`, `hs-core`, `hs-ffi`), модуль Android `:app` та каркас Tauri 2 Desktop ініціалізовані та успішно збираються. Мережева взаємодія, виявлення пристроїв і потокова передача файлів заплановані на етапи 2–6.

## Документація

- [Архітектура](ARCHITECTURE.md)
- [Безпека](SECURITY.md)
- [Протокол](PROTOCOL.md)
- [Збірка](BUILDING.md)
- [Участь у розробці](CONTRIBUTING.md)
- [Дорожня карта розробки](DEVELOPMENT_ROADMAP.md)
