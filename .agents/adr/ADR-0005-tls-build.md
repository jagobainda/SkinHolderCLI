# ADR-0005: TLS and release builds

## Status

Accepted

## Context

All external services require HTTPS. Minimal Linux hosts can lack a CA bundle.
The [ureq 3.6 features](https://docs.rs/crate/ureq/3.6.0/features) select
aws-lc-rs through the convenience rustls feature.

## Decision

Use the exact feature selection in [ADR-0001](ADR-0001-stack.md).
C2 installs `rustls::crypto::ring::default_provider().install_default()`
once in main before dispatch, failing closed on error. Test binaries using
HTTPS install it once per process too. Use Rustls with RootCerts::WebPki
and full certificate and host verification. No bypass or system-root fallback.

Build natively on GitHub Actions. Use Ubuntu with musl-tools and musl-gcc
for x86_64-unknown-linux-musl, Windows with MSVC for x86_64-pc-windows-msvc.
Local Windows development targets MSVC. Use release settings
`opt-level = "s"`, `lto = true`, `codegen-units = 1`, `strip = true`,
`panic = "abort"`.

## Consequences

ring needs a C toolchain. Do not copy the template's rust-lld override.
Check for a static ELF before publication. Root updates require a rebuilt
binary. Private CA installations are outside this trust set.
