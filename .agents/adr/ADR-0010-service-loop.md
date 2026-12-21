# ADR-0010: Interruptible scheduling

## Status

Accepted

## Context

A persistent service should consume 0% CPU at rest, respond to stop immediately
and skip missed slots after suspension, edits or a clock adjustment.

## Decision

Use one blocking scheduler with [Stop](../architecture.md). Read settings and
local session at entry. Arm only the next future active instant. Sleep via
Stop::wait for min(time remaining, 60 s), or 60 s if unarmed. No network,
process launch or periodic log line at rest.

At each wake check stop first. Recheck file metadata and reload on change,
always rereading before dispatch. Compare fresh wall and monotonic readings.
Run only if the previous deadline is still enabled for the same base, session
is Stored, now lies in [deadline, deadline + 1 s) and the difference between
wall and monotonic elapsed time is below 1 s. This second allows timer jitter.
On early wake recalculate. On a jump, late wake, Busy or disabled slot discard
the old deadline. Never recover earlier hours. Track the greatest consumed
deadline in the loop and schedule strictly after max(now, that deadline).
Recompute after every attempt. Transient errors never trigger immediate retry.

SIGINT, SIGTERM and SCM Stop notify the same flag. Check before requests and
submission. Use interruptible waits for pacing and all backoffs, including
65 s. Finish bounded in-flight HTTP and persist any rotation or confirmed
submission, then stop. Report StopPending during SCM shutdown.

## Consequences

Settings are discovered within a minute at rest. A newly enabled slot already
passed at discovery is skipped. Subsecond clock changes within the tolerance
are indistinguishable from normal jitter. A blocking call can delay exit.
