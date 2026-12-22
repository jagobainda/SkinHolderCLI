# ADR-0013: Steam priceoverview client verification

## Status

Implemented

## Context

On 2026-12-22, service v1.0.0 on the VPS omitted `Accept-Language` and
usually received HTTP 429. Tests from the same IP used the same URLs in
the same minutes, spacing requests 3.4 s apart. With
`Accept-Language: es-ES,es;q=0.9`, 108 of 108 requests returned a price.
Without it, 0 of 4 did. Adding `User-Agent` or `Accept` alone still gave 429.
Without the language header, prices were seen only briefly around 00:55
and 12:55. From a home IP, .NET `HttpClient` received HTTP 200 on 3 of 3
requests with the header and 3 of 3 without it. The reason for the
different responses is unknown.

## Decision

Send that language header only to Steam, including on retries. Keep
`User-Agent`, `Accept` and `Accept-Encoding` disabled. ureq supplies `Host`
over HTTP/1.1 with rustls and WebPKI roots. Start requests at least
3,400 ms apart by a monotonic clock. The initial interval starts under
the recording lock so consecutive recordings also respect it.

## Consequences

On 2026-12-22 at 15:06 Madrid time, the local Windows `live_steam` test
with the header received HTTP 200 and parsed a price for all three items.
Repeated 429 responses still trigger the [cutoff](ADR-0016-steam-cutoff-and-progress.md)
after two consecutive fully rejected items.

Earlier observations without the language header:

- On 2026-12-06, .NET `HttpClient` received HTTP 200.
- On 2026-12-21, the Windows MSVC sample received 429 with JSON `null`
  for `AK-47 | Redline (Field-Tested)`, `AWP | Asiimov (Field-Tested)`
  and `USP-S | Cortex (Field-Tested)`, waiting 65 s between items.
  The build parsed the CSFloat exchange rate, 28,636 CSFloat entries
  and 35,971 Buff entries.
- That night, from the same IP, .NET received 429 at 02:22 and 02:25 UTC
  and Rust received three 429s in between. From 02:31 to 04:04 UTC all
  112 attempts for 28 items returned 429, four per item with 65 s waits.
  The recording saved null Steam prices. .NET received 429 again at 04:05 UTC.
- That morning the VPS received only 429 with JSON `null`. At 12:10 local
  time, from a home IP, Rust received HTTP 200 on all three items and
  .NET also received 200.

Reproduce with `cargo test --lib live_steam -- --ignored --nocapture` and
`cargo test --lib live_market_feeds -- --ignored --nocapture`.
