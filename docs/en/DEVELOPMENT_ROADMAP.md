# HollowSend Development Roadmap

## Implemented in the current source tree

- Shared Rust workspace with versioned protocol messages, path validation, Ed25519 device identities, channel-bound TLS authentication, peer discovery, TCP transport, and streaming/resumable transfers with BLAKE3 verification.
- QR/link invitations include all available local IPv4 addresses and an optional signaling server address (`&sig=`). Pairing and file transfers try direct candidates in sequence with per-address timeouts and automatically fall back to the signaling server's end-to-end TLS-authenticated TCP relay when direct connections fail.
- Both Android and Desktop allow changing the advertised device name and configuring the optional signaling/relay server address in Settings, and persist remembered remote relay routes across restarts.
- Android app with Compose UI, foreground service, storage integration, CameraX + ML Kit QR scanner, short-code/link/relay connection support, JNI bridge, Android 17+ `ACCESS_LOCAL_NETWORK` runtime-permission flow, and checked-in `arm64-v8a`/`x86_64` native libraries.
- Tauri 2 desktop app with peer/pairing and transfer UI, file dialogs, tray integration, notifications, invitation/relay handling, and a Linux AppImage bundle with launcher/tray icons.
- Optional signaling server with short-lived invitation registration/resolution and an opaque TCP relay bridge with keepalives and stale-waiter cleanup.
- GitHub releases with a Linux AppImage and a test-signed Android APK.

## Remaining work and limits

- Add TLS protection for signaling control frames and optional direct NAT traversal (for example ICE/STUN/TURN) for networks that block direct peer connections without a relay server.
- Verify and document Windows desktop builds; Linux is the current desktop development target.
- Continue hardening and testing platform-specific identity/trust storage, lifecycle behavior, and network error handling before treating the project as release-ready.

The roadmap describes the checked-in implementation, not a release guarantee. See [Building](BUILDING.md) for the checks available in this repository.
