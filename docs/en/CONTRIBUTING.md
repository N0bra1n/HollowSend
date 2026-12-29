# Contributing to HollowSend

## Engineering guidelines

1. Keep protocol, cryptography, discovery, and transfer logic in the shared Rust workspace; keep Kotlin and TypeScript focused on platform/UI responsibilities.
2. Stream files in bounded chunks, propagate cancellation, and validate every peer-provided path.
3. Keep the English and Ukrainian documentation synchronized with implemented behavior and known limitations.

## Before submitting

From the repository root, run:

```bash
./scripts/check-all.sh
```

This Linux-oriented script runs Rust formatting/tests/Clippy, the Desktop frontend build, and Android debug assembly/unit tests. If you change only one component, the corresponding individual commands are listed in [Building HollowSend](BUILDING.md). Windows desktop support has not been verified in this project.
