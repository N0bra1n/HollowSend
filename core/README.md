# HollowSend Shared Rust Core

Contains the platform-independent Rust crates:

- `hs-protocol`: Wire protocol messages, versioned control frames, and path traversal validation.
- `hs-security`: Ed25519 device identity, trust store traits, invitation tokens, and streaming BLAKE3 hashing.
- `hs-discovery`: Discovery types and configuration for mDNS, UDP multicast/broadcast fallback, and manual/remembered peers.
- `hs-network`: Transport errors and bounded length-prefixed frame I/O.
- `hs-transfer`: Transfer state, progress snapshots, and chunk/backpressure configuration.
- `hs-core`: High-level `HollowSendNode` facade.
- `hs-ffi`: C-ABI FFI bridge for Android and future mobile targets.
