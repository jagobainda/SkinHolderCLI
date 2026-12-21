# ADR-0014: Integration details

## Status

Accepted

## Context

The parallel tracks left platform and build choices that the code alone does
not explain. Each one follows an earlier ADR under a constraint found later.

## Decision

- **Deprecated ring provider.** rustls 0.23.48 deprecated
  `rustls::crypto::ring::default_provider()` because ring lacks post-quantum
  key exchange. [ADR-0005](ADR-0005-tls-build.md) still requires ring, so
  each call site carries a narrowly scoped `#[expect(deprecated)]`: main and
  the opt-in live market tests. No other lint is relaxed. Revisit when a
  rustls release removes the function or ADR-0005 changes provider.
- **Linux log sink.** `log` writes to `systemd-cat` when stderr is a terminal
  in raw mode, because the TUI owns that screen. Otherwise a success goes to
  stdout only when `JOURNAL_STREAM` matches the device and inode of stdout,
  that is, under systemd. Everything else goes to stderr, so `run-once`
  keeps stdout for its summary.
- **Release reuses CI.** `release.yml` calls `ci.yml` through `workflow_call`.
  The tagged run builds, checks the static ELF and smoke-tests the service
  on both runners, then uploads those binaries. `publish` only renames and
  checksums them, so the release contains the tested bytes. The ELF check
  is not repeated there.
- **Windows service entry.** `windows-service`'s `define_windows_service!`
  expands to `unsafe` code, which `unsafe_code = "forbid"` rejects. The
  crate defines its own `extern "system" fn service_main` and passes it to
  `service_dispatcher::start`. The dispatcher falls back to the console loop
  only on error 1063.
- **Slot still enabled.** The loop reuses `schedule::next(at - 1 ns, hours)`
  and requires it to equal the armed instant, so there is a single calendar
  calculation.
- **Root check.** `install` and `uninstall` read the owner of `/proc/self`
  instead of calling libc, so no `unsafe` is needed on Linux.
- **Unlinked readers.** A reader may open a JSON file just before another
  process renames a replacement over it and then see a link count of zero.
  Private files are rejected only with more than one hard link.

## Consequences

A rustls upgrade can turn the `expect` into an error and force a decision.
A Linux log line written while the TUI runs appears in the journal under
the `skinholder-cli` tag. A release cannot be published without the same
smoke tests as a push to main.
