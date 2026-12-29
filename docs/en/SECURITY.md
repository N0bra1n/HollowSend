# HollowSend Security

## Security Principles

- **End-to-end encryption & authentication (planned Milestone 2)**: All transfers will run over mutually authenticated encrypted channels; unknown devices require explicit receiver confirmation.
- **Path traversal protection (implemented in `hs-protocol`)**: `validate_relative_path` rejects absolute paths, `..`, `.`, empty segments, backslashes, Windows drive prefixes, and null bytes.
- **Streaming integrity verification (implemented in `hs-security`)**: `StreamingHasher` computes BLAKE3 digests incrementally without loading entire files into RAM.
- **Short-lived invitations (implemented in `hs-security`)**: `InviteToken` uses OS CSPRNG bytes, expiration timestamps, and single-use consumption flags.

## Encrypted Content vs. Network Metadata

- **Encrypted content**: File payloads, file names, and transfer control messages inside an established session are encrypted end-to-end.
- **Network metadata**: Peer IP addresses, ports, packet timing, and LAN discovery announcements (mDNS / UDP) are visible to the local network or network intermediaries. HollowSend does **not** claim anonymity against network observers.

## Known Limitations (Milestone 1)

- TLS transport and session handshake are not yet wired into `hs-network` (scheduled for Milestone 2).
- `InMemoryTrustStore` is currently in-memory only; persistent secure storage will be added in Milestone 2/4/5.
