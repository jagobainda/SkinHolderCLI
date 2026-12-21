# ADR-0009: Atomic JSON files

## Status

Accepted

## Context

Readers may see changes while another process writes. A truncated token
could invalidate a session, and invalid settings must never enable slots.

## Decision

Use [the local schemas](../architecture.md) with serde and serde_json.
Require regular UTF-8 files of at most 64 KiB, enforce the limit while
reading and reject unknown keys, invalid enum values, invalid URLs and
invalid or duplicate hours. Missing settings start unconfigured, all off.
A missing state means no history. Leave corrupt settings untouched and
suspend scheduling until corrected. Surface any failure to the caller.

For each replacement create a unique sibling with create_new, PID and
counter, protected at creation. Never reuse an existing temporary path.
Write all bytes, sync_all, close, then std::fs::rename over the destination.
Sync the parent directory on Linux. Clean up only the writer's own temporary
file on failure. Never unlink the destination first. Use stable separate lock
files as specified in [ADR-0002](ADR-0002-session.md).

## Consequences

Readers see complete versions. Atomicity is per file. A URL mismatch between
files prevents forwarding a credential after an interrupted login. A failed
hours change keeps the last confirmed selection until reread.
