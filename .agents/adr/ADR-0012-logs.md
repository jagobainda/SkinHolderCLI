# ADR-0012: Bounded operational logs

## Status

Accepted

## Context

Service operators need to see partial market failures without exposing
credentials or growing a log indefinitely.

## Decision

Emit one UTF-8 JSON object per line. A completed attempt projects finished_at,
result, affected markets (missing or warnings) and error into
`{"at":"2026-12-21T09:02:00Z","result":"partial","issues":["cs_float","buff"],"error":null}`.
Use steam, cs_float, buff order. Omit totals and ids. Separate service failures
are transitions only, e.g. `{"at":"2026-12-21T09:00:00Z","error":"storage"}`.
Two progress events, added in [ADR-0016](ADR-0016-steam-cutoff-and-progress.md),
share the attempt sink and the run lock. When a recording starts, after the
session check, emit `{"at":"2026-12-21T09:00:00Z","event":"started","owner":"service"}`
as a success, with owner `service`, `run_once` or `tui`. When Steam is cut off,
emit `{"at":"2026-12-21T09:07:10Z","event":"steam_stopped","done":2,"total":28}`
as a problem, with the items already queried and the holdings. Event times
use whole seconds. A failed event write is ignored, because the attempt line
still reports the sink. Never include remote text, account details,
arguments or HTTP payloads.

On Linux use stdout for success and stderr for problems under systemd so
journald captures both. Foreground run-once keeps stdout for its summary
and sends logs to stderr. With a TUI and a terminal on stderr, pipe the
line to systemd-cat via stdin to avoid corrupting the display. Report an
unavailable sink separately from recording success.

On Windows append to state/service.log. Before exceeding 1 MiB replace
service.log.1 with the closed current file, then start a fresh log under the
same ACL. Serialize rotation and writes under run.lock. The caller of record
already owns it. A separate failure event tries that lock once and skips on
contention.

## Consequences

At most two MiB remain on Windows. Older entries roll off. state.json
is independent of log availability.
