<p align="center">
  <img src="docs/images/logo.svg" alt="HollowSend logo" width="128" />
</p>

<h1 align="center">HollowSend</h1>

<p align="center">
  Private, peer-to-peer file transfers across Android and desktop, powered by a shared <strong>Rust core</strong>.
</p>

<p align="center">
  <strong>English</strong> · <a href="README.uk.md">Українська</a>
</p>

## Project Status

HollowSend is under active development. The repository currently includes an Android app, a Tauri 2 desktop app, shared Rust networking/transfer crates, and an optional self-hosted signaling server.

QR/link invitations include all available local IPv4 addresses and an optional signaling server address (`&sig=`). Pairing and file transfers try direct candidates in sequence with per-address timeouts, and automatically fall back to the signaling server's end-to-end encrypted relay when peers are on different networks. On Android 17+, the app requests the `ACCESS_LOCAL_NETWORK` runtime permission at startup because the OS blocks LAN sockets without it. Windows builds have not been verified in this project.

## Releases

Prebuilt artifacts are published on the [GitHub Releases](https://github.com/N0bra1n/HollowSend/releases) page:

- **Linux:** AppImage bundle with desktop launcher icon, tray icon, and bundled runtime libraries.
- **Android:** APK for testing. Published APKs are currently signed with the Android debug key; build and sign with your own release key before production distribution.

## Features

- **Peer discovery:** LAN discovery using mDNS/DNS-SD and UDP multicast/broadcast, with manual address entry.
- **Authenticated pairing:** TLS sessions with channel-bound Ed25519 device authentication, explicit pairing approval, and a 120-second pairing response timeout.
- **Remote invitations & relay:** QR codes, `hollowsend://` links, and short codes (`XXXX-YYYY`) work both on LAN and remotely through the optional signaling/relay server, with CameraX QR scanning on Android and customizable device names in Settings.
- **Streaming transfers:** Bounded chunks, progress events, cancellation, resume offsets, and BLAKE3 integrity verification.
- **Android app:** Kotlin, Jetpack Compose, foreground transfer service, Storage Access Framework, CameraX + ML Kit QR scanner, Android 17+ local-network permission handling, and JNI bindings to the Rust core.
- **Desktop app:** Tauri 2 backend with a React/TypeScript UI, native file dialogs, tray integration, notifications, Linux AppImage packaging, and application/tray icons.
- **Optional signaling:** A self-hostable TCP service for expiring, single-use invitation codes and end-to-end encrypted TCP relay bridging when direct connections fail.

## Requirements

- Rust toolchain for the edition 2024 workspace (developed with Rust 1.101.0).
- Node.js and pnpm for the Desktop frontend.
- Android SDK platform/build tools for API 37; the app targets API 37 and supports API 27+. Gradle resolves its configured Java 25 daemon through the Foojay toolchain resolver. On Android 17+, allow the local-network permission prompt to enable LAN discovery and connections.
- Linux Tauri builds need WebKitGTK 4.1 development libraries and the other Tauri prerequisites for your distribution. Building the AppImage also downloads Tauri's Linux bundle tools on first use.

The repository includes Android native libraries for `arm64-v8a` and `x86_64`. Rebuilding them requires Android NDK and `cargo-ndk`.

## Tech Stack

- **Core:** Rust, Tokio, rustls, Ed25519, BLAKE3
- **Android:** Kotlin 2.2.10, Jetpack Compose, Material 3, JNI
- **Desktop:** Tauri 2, React 19, TypeScript, Vite
- **Build:** Gradle 9.6.0, Android Gradle Plugin 9.5.3, pnpm

## Build & Checks

Install the Desktop frontend dependencies, then run the Linux-oriented project check script:

```bash
(cd desktop && pnpm install --frozen-lockfile)
./scripts/check-all.sh
```

The script runs Rust formatting, workspace tests and Clippy, the Desktop frontend build, and Android debug assembly/unit tests. To build distributable packages, use `(cd desktop && pnpm tauri build --bundles appimage)` for Linux and `./gradlew :app:assembleRelease` for an unsigned Android release APK. For component-specific commands and platform prerequisites, see [Building HollowSend](docs/en/BUILDING.md).

## Documentation

- [Architecture](docs/en/ARCHITECTURE.md) · [Security](docs/en/SECURITY.md) · [Protocol](docs/en/PROTOCOL.md) · [Building](docs/en/BUILDING.md) · [Contributing](docs/en/CONTRIBUTING.md) · [Roadmap](docs/en/DEVELOPMENT_ROADMAP.md)
- Українською: [README](README.uk.md) · [Архітектура](docs/uk/ARCHITECTURE.md) · [Безпека](docs/uk/SECURITY.md) · [Протокол](docs/uk/PROTOCOL.md) · [Збірка](docs/uk/BUILDING.md) · [Участь у розробці](docs/uk/CONTRIBUTING.md) · [Дорожня карта](docs/uk/DEVELOPMENT_ROADMAP.md)

## Security Notes

Device identity keys and the file-backed trust store are stored locally without application-level encryption. Signaling uses plain TCP and exposes invitation codes and connection metadata to the signaling server. Review [Security](docs/en/SECURITY.md) before deploying or exposing the optional server.
