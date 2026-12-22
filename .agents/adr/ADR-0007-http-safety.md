# ADR-0007: HTTP safety and terminal text

## Status

Accepted

## Context

The login destination is configurable. Market responses and API failures
can contain arbitrary terminal control sequences or unbounded data.

## Decision

Parse with ureq::http::Uri and check the raw input too. Require an absolute
HTTPS base with nonempty host and valid port if present. Reject userinfo,
backslashes, whitespace, controls, query and fragment. Preserve any base path
and trim trailing slashes consistently. Only for local integration allow HTTP
on the literal authorities 127.0.0.1 or [::1] with optional valid port.
Validate again on load. Bind the token to that exact normalized base.

Separate API, anonymous auth and market agents. Bearer goes only to protected
calls on the configured base. Disable redirects and environment proxies.
Enforce global deadlines through body reading, cap decompressed bytes and
retained entries per wire contract. Where unspecified use 30 s and 4 MiB.
Use ureq query encoding. Disable auto User-Agent, Accept and Accept-Encoding
on Steam with AutoHeaderValue::None. The only application header on Steam
requests is `Accept-Language: es-ES,es;q=0.9`. Omit it on all other requests.
Never imitate a browser.

Map remote failures to closed local enums. Never render, log or echo headers,
bodies, remote names, server messages, raw library errors, command output or
malformed inputs. For editable local text reject controls, including ESC,
C0, DEL, C1, line separators and bidi overrides or isolates before display.
Format only validated values and fixed labels.

## Consequences

A redirect or private CA requires correcting the installation. Tests must
include hostile bodies, redirected auth, invalid URLs and secret redaction.
