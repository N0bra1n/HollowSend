# HollowSend Protocol

## Peer session framing

Control messages are JSON encoded and sent after a four-byte unsigned big-endian length prefix. The control payload limit is `MAX_CONTROL_FRAME_BYTES` (1 MiB). File data is sent as bounded raw chunks after its control header; `MAX_CHUNK_BYTES` is 4 MiB and the default chunk size is 256 KiB. Peer control and file data travel inside the authenticated TLS session.

The current protocol version is `PROTOCOL_VERSION = 1`. Control messages include:

- `Hello`, `HelloAck`, and `HelloConfirm` for device metadata and channel-bound Ed25519 identity authentication.
- `PairRequest`, `PairAccept`, and `PairDecline` for explicit device pairing.
- `TransferOffer`, `TransferAccept`, and `TransferDecline` for receiver-approved transfers and resume offsets.
- `ChunkHeader` and `ChunkAck` for bounded streaming and per-chunk BLAKE3 verification.
- `FileComplete`, `TransferComplete`, `TransferCancel`, and `Error` for final integrity checks and transfer lifecycle.

Unsafe relative paths in peer-supplied file entries are rejected before files are written.

## Optional signaling service

The signaling service uses a separate four-byte length-prefixed JSON protocol with a 64 KiB frame limit. By default it listens on `0.0.0.0:48730`; `HOLLOWSEND_SIGNAL_BIND` changes the bind address. It supports registering and resolving short-lived, single-use invitations (`Registered` / `Resolved` include a `relay_session_id`) and a raw TCP relay operation (`RelayConnect`) that bridges two outbound peers. Signaling control frames are not TLS-protected. Both Desktop and Android clients try direct candidate addresses first and automatically fall back to the relay route when direct attempts fail; the peer session over the relay still runs the full TLS + channel-bound Ed25519 handshake.
