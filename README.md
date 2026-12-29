# HollowSend

HollowSend is a cross-platform peer-to-peer file-transfer application with a shared Rust core, an Android client (Kotlin + Jetpack Compose), and a Tauri 2 desktop client (React + TypeScript).

## Project status

The current source tree includes LAN peer discovery, authenticated TLS sessions, pairing approval, streaming and resumable file transfers with BLAKE3 integrity checks, Android JNI bindings, and a Linux-oriented desktop client. An optional self-hosted signaling server supports one-time invitations and has a raw TCP relay endpoint.

The desktop invitation flow currently resolves a peer address and connects directly; it does not fall back to the signaling server's relay endpoint. Connections across restrictive NATs are therefore not guaranteed. Windows builds have not been verified in this project.

## Documentation

- **English:** [Architecture](docs/en/ARCHITECTURE.md) · [Security](docs/en/SECURITY.md) · [Protocol](docs/en/PROTOCOL.md) · [Building](docs/en/BUILDING.md) · [Contributing](docs/en/CONTRIBUTING.md) · [Roadmap](docs/en/DEVELOPMENT_ROADMAP.md)
- **Українська:** [Головна](docs/uk/README.md) · [Архітектура](docs/uk/ARCHITECTURE.md) · [Безпека](docs/uk/SECURITY.md) · [Протокол](docs/uk/PROTOCOL.md) · [Збірка](docs/uk/BUILDING.md) · [Участь у розробці](docs/uk/CONTRIBUTING.md) · [Дорожня карта](docs/uk/DEVELOPMENT_ROADMAP.md)
