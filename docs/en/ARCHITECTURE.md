# HollowSend Architecture

## Core-First Design

HollowSend separates platform-independent networking, cryptography, discovery, and transfer state from platform UI layers:

- **`core/crates/hs-protocol`**: Versioned wire control messages, device metadata, file entries, and strict relative path validation.
- **`core/crates/hs-security`**: Ed25519 device identity, BLAKE3 fingerprints, trust store abstractions, short-lived invite tokens, and streaming BLAKE3 hashing.
- **`core/crates/hs-discovery`**: Discovery models and configuration (mDNS/DNS-SD, UDP multicast/broadcast fallback, manual IP:port, remembered peers).
- **`core/crates/hs-network`**: Bounded length-prefixed frame I/O and transport error types (TLS + TCP transport planned in Milestone 2).
- **`core/crates/hs-transfer`**: Transfer state machine, chunk/backpressure configuration, and progress reporting.
- **`core/crates/hs-core`**: `HollowSendNode` facade used by both Desktop and Android FFI.
- **`core/crates/hs-ffi`**: C-ABI FFI bridge for Android (and future iOS/macOS).

## Platform Layers

- **Android (`:app`)**: Kotlin, Jetpack Compose (Material 3), Storage Access Framework, foreground service, and thin FFI bindings to `hs-ffi`.
- **Desktop (`desktop/`)**: Tauri 2 Rust backend (`desktop/src-tauri`) + React/TypeScript frontend (`desktop/src`).

## Current Implementation Status

Milestone 1 (Foundation) is implemented: all crates, the Android `:app` module, and the Tauri 2 desktop app compile and pass their initial unit tests. Active discovery, TLS transport, and file streaming are implemented in Milestones 2–6.
