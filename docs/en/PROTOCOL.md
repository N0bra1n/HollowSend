# HollowSend Protocol

## Wire Framing

Control frames use a 4-byte big-endian unsigned length prefix followed by a UTF-8 JSON-encoded `ControlMessage` (bounded by `MAX_CONTROL_FRAME_BYTES = 1 MiB` in `hs-protocol` and enforced in `hs-network::read_control_frame`).

## Control Messages (`PROTOCOL_VERSION = 1`)

- `Hello`: Exchanges `DeviceInfo` and a 32-byte nonce.
- `TransferOffer`: Proposes a transfer with `transfer_id`, validated `FileEntry` list, and `total_bytes`.
- `TransferAccept` / `TransferDecline`: Explicit receiver decision with optional `resume_offsets`.
- `ChunkHeader` / `ChunkAck`: Streaming chunk metadata with per-chunk BLAKE3 digest and acknowledgement offset.
- `FileComplete` / `TransferComplete`: Final per-file BLAKE3 verification and transfer completion.
- `TransferCancel` / `Error`: Cancellation and typed protocol errors.

## Current Implementation Status

Frame serialization, path validation, and bounded frame read/write over async streams are implemented and unit-tested. Live TCP/TLS session orchestration is scheduled for Milestone 2.
