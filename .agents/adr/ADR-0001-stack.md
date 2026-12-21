# ADR-0001: Stack

## Status

Accepted

## Context

A small executable must serve both a terminal and a mostly sleeping service.
The only concurrent work is input, bounded network operations and stop handling.

## Decision

Use Rust 1.95, edition 2024, package `skinholder-cli` 1.0.0, publish false.
In Cargo.toml set `unsafe_code = "forbid"` and `warnings = "deny"` under
`[lints.rust]`. Use std for arguments, threads, channels, cancellation and
file locks. Keep the dependency list below. Disable default features for
ratatui, ureq, rustls, jiff and rust_decimal.

| Cargo dependency | Features | Purpose |
|---|---|---|
| ratatui 0.30.2 | crossterm | Rendering and TestBackend. Use its crossterm re-export for events and cursor. |
| ctrlc 3.5.4 | termination | Interrupts, Linux SIGTERM and SIGHUP, Windows console events |
| ureq 3.6.0 | rustls-no-provider, rustls-webpki-roots, gzip, brotli | Blocking HTTP with deadlines, verified HTTPS and compressed market feeds |
| rustls 0.23.49 | std, ring, tls12 | Explicit TLS provider shared with ureq |
| jiff 1.1.1 | std, serde, tzdb-bundle-always | Madrid calendar, instants and UTC serialization |
| serde 1 | derive | Typed DTOs and local schemas |
| serde_json 1 | arbitrary_precision | Preserve decimal numbers in bounded JSON bodies |
| rust_decimal 1.43.0 | std, serde-with-arbitrary-precision | Match Desktop decimal conversion and midpoint-to-even rounding without binary float drift |
| windows-service 0.8.1 | defaults | SCM dispatch, controls and installation, only under `[target.'cfg(windows)'.dependencies]` |

Use checked decimal arithmetic and numeric JSON adapters for prices. Use
serde_json directly with ureq byte bodies. Keep Cargo.lock under version
control. Changes to direct dependencies require an ADR.

## Consequences

No async runtime, reqwest, clap or handwritten protocol parsers. Native code
inside dependencies is covered by the [build decision](ADR-0005-tls-build.md).
