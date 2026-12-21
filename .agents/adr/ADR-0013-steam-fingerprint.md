# ADR-0013: Steam priceoverview client verification

## Status

Implemented and verified. On 2026-12-21 at 12:10 local time, from a home IP,
the client received HTTP 200 on three of three items. The rejections seen
earlier that day came from blocked IPs, not from the client fingerprint.

## Context

Steam priceoverview can respond with HTTP 429 and a JSON null body. The scripted sample uses the same request path and HTTP client as a recording.

## Decision

Keep the ADR-0007 configuration. ureq sends the required Host header over
HTTP/1.1 with rustls and WebPKI roots. User-Agent, Accept and Accept-Encoding
are disabled. Steam sends no application headers. Requests start at least
3,400 ms apart by a monotonic clock. The initial interval starts when the
recording already holds its exclusive lock, so consecutive recordings also
respect the interval.

## Consequences

On 2026-12-21, the Windows MSVC sample requested
`AK-47 | Redline (Field-Tested)`, `AWP | Asiimov (Field-Tested)` and
`USP-S | Cortex (Field-Tested)`. Each received HTTP 429 with a JSON null
body. The diagnostic waited 65 s after each 429 before moving to the next
item. The sample yielded zero HTTP 200 responses. The observed status and
body alone cannot identify the cause of the rejection.

The same build successfully parsed the CSFloat exchange rate, 28,636 valid
CSFloat price-list entries and 35,971 valid Buff csgotrader entries.

The integration repeated the comparison from the same IP the same night.
At 02:22 UTC a .NET `HttpClient` without headers, the client Desktop uses,
received 429. The Rust sample then received 429 on its three items, and the
.NET client received 429 again at 02:25. A full recording of 28 items from
02:31 to 04:04 UTC received only 429: four attempts per item with the 65 s
waits, 112 requests in total. A last .NET request at 04:05 UTC also received
429. On 2026-12-06 that same .NET client received 200. Rejecting both clients
points to a temporary block of the IP rather than the Rust fingerprint. As in
Desktop, each recording was saved with Steam prices set to null.

Reproduce the opt-in checks with
`cargo test --lib live_steam -- --ignored --nocapture` and
`cargo test --lib live_market_feeds -- --ignored --nocapture`.

At 12:10 local time on 2026-12-21, from the user's home IP, `live_steam`
received HTTP 200 on its three items, and the header-free .NET `HttpClient`
also received 200. The same morning the service on the VPS received only
429 with a null body for every attempt of every item. Steam accepts this
client and blocks the VPS IP. Recordings from a blocked IP stop querying
Steam after two fully rejected items and save without Steam prices, per
[ADR-0016](ADR-0016-steam-cutoff-and-progress.md).
