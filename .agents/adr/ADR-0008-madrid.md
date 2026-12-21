# ADR-0008: Fixed Madrid hours

## Status

Accepted

## Context

The server clock may use UTC and a minimal system may lack zoneinfo. Users
select civil hours in Europe/Madrid.

## Decision

Bundle jiff's tzdb on both targets and disable system discovery. Convert
the supplied instant to Europe/Madrid. Enumerate enabled HOURS at minute,
second and fraction zero on that date and the next civil date. Resolve with
jiff in that zone and compare instants. Use the same rule for all displays
and the scheduler. No fixed UTC offset or recurring elapsed duration.

## Consequences

None of 01, 04, 07, 10, 13, 16, 19 or 22 falls in Madrid's DST gap or fold.
01:00 to 04:00 takes two real hours on 29 March 2026 and four on 25 October
2026. Preserve both slots. Updated zone rules require a rebuild.
