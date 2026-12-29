# HollowSend Development Roadmap

## Implemented in the current source tree

- Shared Rust workspace with versioned protocol messages, path validation, Ed25519 device identities, channel-bound TLS authentication, peer discovery, TCP transport, and streaming/resumable transfers with BLAKE3 verification.
- Android app with Compose UI, foreground service, storage integration, JNI bridge, and checked-in `arm64-v8a`/`x86_64` native libraries.
- Tauri 2 desktop app with peer/pairing and transfer UI, file dialogs, tray integration, notifications, and invitation handling.
- Optional signaling server with short-lived invitation registration/resolution and a raw TCP relay endpoint.

## Remaining work and limits

- Connect the desktop client's invitation flow to the server relay endpoint; it currently resolves an invitation to an address and attempts a direct connection.
- Add robust NAT traversal (for example ICE/STUN/TURN) and verify behavior across networks that block direct peer connections.
- Verify and document Windows desktop builds; Linux is the current desktop development target.
- Continue hardening and testing platform-specific identity/trust storage, lifecycle behavior, and network error handling before treating the project as release-ready.

The roadmap describes the checked-in implementation, not a release guarantee. See [Building](BUILDING.md) for the checks available in this repository.
