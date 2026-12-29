# Optional Signaling Server

`server/signaling` is the `hs-signaling` workspace crate and a small self-hostable TCP signaling service. It supports:

- Registering and resolving expiring, single-use invitation codes with peer metadata and reachable addresses.
- Pairing two outbound TCP connections with the same relay session ID and forwarding their byte streams.

Run it from the repository root with:

```bash
cargo run -p hs-signaling
```

It listens on `0.0.0.0:48730` by default. Set `HOLLOWSEND_SIGNAL_BIND` to use a different socket address.

**Security and integration status:** Signaling control frames use plain TCP and have no client authentication or TLS, so the server can observe invitation codes and registered metadata. The relay forwards raw bytes and does not enforce TLS on its own, though both Desktop and Android clients now fall back to it automatically and establish the full end-to-end TLS + Ed25519 authenticated session inside the relayed stream. Do not expose this service to untrusted networks as a production service without adding transport protection, access controls, resource limits, and operational hardening.
