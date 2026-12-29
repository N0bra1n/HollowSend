# HollowSend Security

## Implemented protections

- Peer sessions use TLS over TCP. After the TLS handshake, each peer proves possession of its Ed25519 device key with a signature bound to the session certificate. The peer fingerprint is the BLAKE3 digest of its public key.
- Pairing requests and incoming file transfers require receiver approval. A successfully paired peer is recorded in the configured trust store.
- `hs-protocol` rejects unsafe relative paths, including absolute paths and traversal segments.
- Transfers stream bounded chunks and verify BLAKE3 digests; cancellation and resume offsets are supported.
- Invitation tokens expire and are single-use.

## Important storage and signaling limitations

- Device identity private keys are serialized as hex in the configured identity file; the application does not encrypt that file. Protect the device account and its application data directory.
- The file-backed trust store is JSON and is not encrypted by the application. Android stores these files under app-associated storage; the desktop uses its application configuration directory.
- On Linux with `firewalld`, Desktop may request administrator approval once to add permanent TCP `48722` and LAN discovery rules. These firewall rules remain after the app exits so later launches do not require another password; remove them from `firewalld` if you no longer want HollowSend's ports allowed.
- Signaling requests use plain TCP, not TLS. The signaling service can see invitation codes, device metadata, and reachable addresses. Do not send sensitive signaling traffic over an untrusted network without adding a protected transport.
- The server's relay endpoint forwards raw TCP bytes and does not enforce that they are encrypted. The current desktop invitation flow does not use this relay endpoint. If relay support is integrated, clients must establish and authenticate the encrypted peer session through it.
- Transfer chunk framing, bounded buffers, cancellation, resume offsets, and BLAKE3 integrity verification are implemented in the shared Rust core. Android 17+ requires the `ACCESS_LOCAL_NETWORK` runtime permission for LAN sockets; HollowSend requests it before starting its core service and stays off the network if the user denies it.
- The repository contains no release signing keys or personal credentials. Published Android test APKs are signed with the Android debug key and are not suitable for production distribution.
- The invitation resolver currently returns an address for direct connection. There is no ICE/STUN/TURN traversal, and remote connections may fail behind restrictive NATs or firewalls.

## Network visibility

Even when the peer session is encrypted, IP addresses, ports, connection timing, and LAN discovery announcements can be visible to local networks or network intermediaries. HollowSend does not provide network anonymity.
