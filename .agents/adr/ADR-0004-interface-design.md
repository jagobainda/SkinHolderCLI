# ADR-0004: Interface design

## Status

Accepted

## Context

The TUI must work over SSH and Windows Terminal at widely varying sizes.

## Decision

Follow [ui.md](../ui.md). Keep a responsive status view with rounded panels,
one accent per panel, bright values, muted labels and a contextual key row.
Use centered overlays with visible keyboard selection. Render only immutable
snapshots, progress counters and fixed messages. Mirror all color distinctions
with text or symbols.

## Consequences

The same drawing function supports monochrome, compact terminals and
TestBackend. Credentials never enter the render model except for the typed
username and a count of password characters.
