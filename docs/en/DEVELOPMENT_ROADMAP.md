# HollowSend Development Roadmap

## Implemented in the current source tree

- Shared Rust workspace with versioned protocol messages, path validation, Ed25519 device identities, channel-bound TLS authentication, peer discovery, TCP transport, and streaming/resumable transfers with BLAKE3 verification.
- QR/link invitations include all available local IPv4 addresses, and pairing and file transfers try the candidates in sequence with per-address timeouts. This supports networks with multiple interfaces.
- Android app with Compose UI, foreground service, storage integration, JNI bridge, Android 17+ `ACCESS_LOCAL_NETWORK` runtime-permission flow, and checked-in `arm64-v8a`/`x86_64` native libraries.
- Tauri 2 desktop app with peer/pairing and transfer UI, file dialogs, tray integration, notifications, invitation handling, and a Linux AppImage bundle with launcher/tray icons.
- Optional signaling server with short-lived invitation registration/resolution and a raw TCP relay endpoint.
- GitHub releases with a Linux AppImage and a test-signed Android APK.

## Remaining work and limits

- Connect client invitation flows to the server relay endpoint; QR/links still require at least one directly reachable advertised address. Android does not yet support short-code resolution.
- Add robust NAT traversal (for example ICE/STUN/TURN) and verify behavior across networks that block direct peer connections.
- Verify and document Windows desktop builds; Linux is the current desktop development target.
- Continue hardening and testing platform-specific identity/trust storage, lifecycle behavior, and network error handling before treating the project as release-ready.

The roadmap describes the checked-in implementation, not a release guarantee. See [Building](BUILDING.md) for the checks available in this repository.
