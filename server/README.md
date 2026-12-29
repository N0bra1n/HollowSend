# Optional Signaling Server

`server/signaling` is the `hs-signaling` workspace crate and a small self-hostable TCP signaling service. It supports:

- Registering and resolving expiring, single-use invitation codes with peer metadata and reachable addresses.
- Pairing two outbound TCP connections with the same relay session ID and forwarding their byte streams.

Run it from the repository root with:

```bash
cargo run -p hs-signaling
```

It listens on `0.0.0.0:48730` by default. Set `HOLLOWSEND_SIGNAL_BIND` to use a different socket address.

**Security and integration status:** Signaling uses plain TCP and has no client authentication or TLS. It can observe invitation codes and registered metadata. The relay forwards raw bytes and does not require TLS; clients must provide an authenticated encrypted session themselves. The current desktop invitation flow resolves addresses and connects directly—it does not use relay fallback. Do not expose this service to untrusted networks as a production service without adding transport protection, access controls, resource limits, and operational hardening.
