# ADR-0016: Steam cutoff and shared progress

## Status

Accepted

## Context

On 2026-12-21 a service installed on a VPS whose IP Steam blocks spent more
than two hours in the Steam stage: four 429 answers per item, 65 s apart.
Meanwhile the process held `run.lock`, wrote no state and no log line, and
the TUI only answered `r` with the generic Busy message. The two API
connections opened at the start stayed in CLOSE-WAIT until the end.

## Decision

- **Steam cutoff.** An item is *rejected* when all four of its attempts got
  `429`. It *answers* when any attempt got another HTTP response, including
  `2xx` and unreadable bodies. Otherwise (only `429` and network errors or
  timeouts) it is *neutral*. Count consecutive rejected items. An answering
  item resets the count, a neutral one leaves it unchanged. At two, stop
  querying Steam: every remaining item keeps `precioSteam: null` and counts
  as missing without its own warning, and the cutoff adds one Steam warning.
  The record is saved as usual, so it ends Partial. The 3,400 ms interval and
  the 65 s waits of the [wire contract](../api-contract.md) are unchanged.
  A 2xx whose body then fails with a network error or timeout is neutral,
  as for retries. With the two rejected items last, nothing is skipped and
  no cutoff warning or event is emitted. A blocked IP now costs about
  7 min. Cutting after one item was rejected as too eager for a single
  transient rejection.
- **Shared progress.** The holder of `run.lock` (service, `run-once` or TUI)
  writes `progress.json` in the state directory, defined in
  [architecture](../architecture.md), with [atomic replacement](ADR-0009-settings.md)
  and [private permissions](ADR-0003-storage.md). Right after the session
  check it tries `progress.lock` once, without waiting, and keeps it to the
  end, so a stalled reader can never delay a recording. It writes the file
  then and on every progress event, removes it when a write fails, and removes it after the state and log writes, before
  releasing both locks. Without `progress.lock`, which only happens when a
  reader is removing a stale file at that moment, it publishes nothing.
  The start and cutoff events use the existing sink, including `systemd-cat`
  under a Linux TUI, which v1.0.0 already waits for under `run.lock` for
  the attempt line ([ADR-0014](ADR-0014-integration-details.md)). Write and
  removal failures are ignored, because progress is advisory and must never fail a recording.
  It holds counters, stage, owner, start time and the cutoff flag only, never
  URLs, item names, tokens or remote text.
- **Reading progress.** `registro::running` returns None when the file is
  absent. Only when it exists does it probe `progress.lock` with a shared
  try_lock, never `run.lock`, so a reader can never make a run, a login or a
  service slot fail with Busy, and readers never block each other. A free
  lock means a stale file from a killed process or a finished run: the
  reader removes it while it holds the shared lock and returns None. A writer that starts meanwhile only waits for that removal,
  and a login, which holds `run.lock` but not `progress.lock`, is never shown
  as a recording. Any read, validation or lock error also yields None, so an
  invalid file never fails a reader after the profile opened. Values with
  `done > total` or `total > 250` are invalid. Other impossible combinations
  of typed values are not rejected, since only the private profile can hold
  them and they change no record.
- **Session during a renewal.** When `token.lock` is busy and a recording is
  in progress, the snapshot reports the session as stored instead of failing:
  the recording only started with a stored session. This can show a stored
  session for one refresh after the recording expired it or after it ended
  and a login took the lock. The display is advisory and the next refresh
  corrects it, so a new session state is not worth adding. Without a
  recording, `status` keeps reporting Busy as in
  [ADR-0015](ADR-0015-review-hardening.md).
- **Refresh.** While another process records, the TUI refreshes its
  snapshot every 2 s instead of 60 s, and `r` explains who is recording
  instead of starting a run. A socket IPC or reading the journal were
  rejected as larger and platform specific.
- **API connections.** Both API agents keep no idle connections
  (`max_idle_connections(0)` in ureq 3.6.0), so each socket closes when its
  response has been read. This matches the no idle keepalive rule of
  [ADR-0002](ADR-0002-session.md). The Steam and feed agents are unchanged.

## Consequences

Each API request opens its own connection. A recording now leaves a start
line and, when it happens, a cutoff line in the [log](ADR-0012-logs.md).
A `progress.json` left by a killed process stays until a reader or the next
recording replaces it. On Windows `config::open` still verifies every child
of the profile, as before, so only an administrator could plant a file that
stops `status` or the TUI from opening. A Busy notice keeps the v1.0.0 rule
for action errors and only clears early when a seen recording ends.