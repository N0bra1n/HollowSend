# HollowSend Architecture

## Core-first design

The Rust workspace owns protocol, identity/authentication, discovery, transport, and transfer behavior. Platform code handles UI, OS integration, storage locations, and lifecycle:

- **`hs-protocol`**: Versioned control messages, device/file metadata, frame limits, and validation of peer-provided relative paths.
- **`hs-security`**: Ed25519 device identities, BLAKE3 fingerprints, channel-bound TLS authentication, trust stores, expiring invitations, and streaming hashing.
- **`hs-discovery`**: mDNS/DNS-SD, UDP multicast/broadcast fallback, and manual peer registration.
- **`hs-network`**: Bounded length-prefixed control frames, chunk I/O, and authenticated TLS sessions over TCP.
- **`hs-transfer`**: Streaming transfers, receiver approval, progress, cancellation, resume offsets, and integrity checks.
- **`hs-core`**: `HollowSendNode`, the shared runtime used by the clients.
- **`hs-ffi`**: C ABI and Android JNI bridge.

## Platform clients and services

- **Android (`app/`)**: Kotlin and Jetpack Compose UI, Storage Access Framework integration, foreground service, Android 17+ `ACCESS_LOCAL_NETWORK` runtime-permission gate, and JNI calls into the Rust core. Prebuilt native libraries are checked in for `arm64-v8a` and `x86_64`.
- **Desktop (`desktop/`)**: Tauri 2 Rust backend and React/TypeScript UI. The backend exposes pairing, transfer, trust-management, and invitation commands. Linux bundles include AppImage packaging and application/tray icon assets.
- **Signaling server (`server/signaling/`)**: Optional self-hosted TCP service for short-lived invitation registration/resolution. It also has a raw TCP relay endpoint; the current desktop invitation flow does not use that endpoint as a fallback.

Both clients retry pairing and file transfers across every advertised candidate address in sequence, with a connect/authentication timeout per address.

## Current limitations

Direct LAN or reachable-address connections are implemented. The signaling invite flow returns a peer address and then attempts a direct connection; it does not provide ICE/STUN/TURN traversal, and relay integration into the clients remains unfinished. Linux is the primary desktop target in the current project; Windows has not been verified here.
