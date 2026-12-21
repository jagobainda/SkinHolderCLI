# ADR-0006: Terminal restoration

## Status

Accepted

## Context

An SSH hangup can stall terminal I/O. Release panics abort without unwinding.
A raw terminal with a hidden cursor is unusable after exit.

## Decision

In tui.rs check interactive input and output and register the termination
handler before entering raw mode. Use ratatui::try_init and install the
application panic hook over ratatui's hook. Centralize best-effort cleanup
with ratatui::try_restore and crossterm Show. Ignore restoration errors.

Run cleanup on normal return, partial setup failure, input or drawing error,
panic in any thread and signals. Serialize restoration with output and prevent
further drawing. On signal start a 500 ms watchdog before touching terminal I/O,
disarm it once restored, then finish cooperative shutdown. On panic restore and
exit with a fixed diagnostic. Never print panic payloads or credentials.

## Consequences

A stalled terminal can force exit before restoration or token replacement.
The persisted marker prevents replay. The blocking input thread is never
joined. The application exits when main returns.
