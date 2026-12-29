# HollowSend Shared Rust Core

The Rust workspace contains the protocol, security, discovery, network, and transfer logic shared by the platform clients:

- `hs-protocol`: Versioned JSON control messages, device metadata, frame/chunk limits, and relative-path validation.
- `hs-security`: Ed25519 device identities and fingerprints, channel-bound TLS peer authentication, trust-store implementations, single-use invitations, and streaming BLAKE3 hashing.
- `hs-discovery`: LAN discovery over mDNS/DNS-SD and UDP multicast/broadcast, plus manual peer registration.
- `hs-network`: Length-prefixed control frames, bounded chunk I/O, and authenticated TLS sessions.
- `hs-transfer`: Streaming multi-file transfers, receiver approval, progress, cancellation, resume offsets, and BLAKE3 integrity checks.
- `hs-core`: `HollowSendNode`, which coordinates discovery, pairing, sessions, and transfers.
- `hs-ffi`: C ABI and Android JNI entry points used by the Android app.

The Tauri backend and optional signaling server are also Rust workspace members, but live outside `core/crates/`.
