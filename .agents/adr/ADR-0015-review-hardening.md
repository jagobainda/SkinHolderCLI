# ADR-0015: Review hardening

## Status

Accepted

## Context

The cross review of the core, TUI, service and installers found failure
paths that the code alone does not justify. Each decision below depends on
the behavior of a pinned dependency or of the operating system.

## Decision

- **Proven non-delivery.** The auth agent sets 5 s resolve and connect
  timeouts below the 15 s global one, so ureq 3.6.0 reports `Timeout::Resolve`
  or `Timeout::Connect` instead of `Global`. The connect budget includes the
  TLS handshake, which precedes the request. ureq wraps every socket error in
  `Error::Io` without its phase, so only the kinds that a send or receive on
  an established socket cannot produce count as proof: `ConnectionRefused`
  and `AddrNotAvailable`. `NetworkUnreachable`, `HostUnreachable` and
  `NetworkDown` can also come from `send`/`recv` (Winsock documents them,
  and Linux reports them early with a lowered `tcp_retries2`), so they stay
  uncertain. Resolver failures without a specific kind stay uncertain too.
- **Receipt after 201.** A `201` means the registro exists. An unreadable or
  inexact body yields a saved outcome with null id and totals, and
  `run-once` and the result screen warn about the missing receipt.
- **Panic restoration.** The panic hook runs on the panicking thread, which
  may hold the terminal gate inside `draw`. It uses `try_lock` and restores
  without the state when the gate is busy, because the process exits next.
- **Password buffer.** The field reserves 256 four-byte characters, so typing
  never reallocates. `api::clear_secret` overwrites the whole capacity with
  NUL characters, passes it to `black_box` and keeps the allocation. The login
  body is a `String` cleared the same way after sending.
- **Blocking session read.** A run and the service reload take `token.lock`
  with a blocking lock, after `run.lock`, so a TUI holding it delays a slot
  instead of skipping it. `status` keeps `try_lock` and reports Busy.
- **Windows elevation.** The profile script exits with 2 when the console is
  not elevated, and `config::open` maps it to `Error::Elevation`.
- **Supplementary groups.** `create_dirs` sets the account uid and gid.
  Without explicit groups, std calls `setgroups(0, NULL)` before `setuid` in
  the child, so root's supplementary groups are dropped.
  `CommandExt::groups` is unstable and cannot be used on stable Rust.
- **Created directories.** After `mkdir -p`, install requires both
  `skinholder-cli` directories to be real directories owned by the account
  with mode bits `& 0o7077 == 0`, the same rule `config::open` applies, so a
  pre-existing symlink or open directory fails install instead of the service.
  Roots with `..` are rejected because systemd refuses them in
  `ReadWritePaths`.
- **Windows launch command.** The Program Files root comes from
  `[Environment]::GetFolderPath('ProgramFiles')`, launched like the profile
  script. windows-service 0.8.1 quotes `lpBinaryPathName` only when the path
  contains a space, tab, newline, vertical tab or quote. A canonical
  executable path cannot contain quotes or end in a backslash, so wrapping it
  in quotes under the same condition reproduces that escaping exactly.
- **Service removal identity.** Windows reuses the full SCM identity from
  installation, including the exact canonical executable path and `run`
  argument. A replacement at that path still matches. After a move, removal
  requires running the binary from its registered path.
- **Systemd removal identity.** Both commands match the escaped `ExecStart`
  for the current executable in a regular, root-controlled unit file.
  Removal can run without the installer account or its XDG environment.
  Installation also keeps the full unit comparison for idempotency.
  A loaded unit must come from the expected fragment with no drop-ins or
  pending reload, since either can make the effective command differ.

## Consequences

An auth endpoint that needs more than 5 s to resolve or connect fails as a
network error with the token kept. Copies left by reallocation while the
login body is serialized are not wiped. A ureq upgrade must recheck which errors
occur before the request is written. A stable `CommandExt::groups` would
allow stating the empty group list explicitly.
