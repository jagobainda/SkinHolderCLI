# ADR-0011: System service installation

## Status

Accepted

## Context

The two managers need a stable executable and the same paths as the TUI.
Installation and removal require elevation.

## Decision

Use the canonical current executable at a durable administrator-controlled
location. Keep it in place. Reject unsafe paths and existing unrelated services.
Never interpolate arguments into a shell. Start on install. Stop and wait before
removal, preserving binary and user files. Check each manager operation.

Linux root resolves SUDO_USER via getent passwd, matching SUDO_UID and rejecting
UID 0. With no non-root installer refuse and explain how to run sudo from the
intended account. Use its home and absolute XDG overrides passed through sudo.
Create application directories as that user, never as root. Freeze HOME and both
XDG roots in the unit. Quote and escape unit values including specifiers and
reject newlines. Write root-owned 0644 `/etc/systemd/system/skinholder-cli.service`.

Use Type=simple, User=<resolved user>, ExecStart=<absolute executable> run,
WantedBy=multi-user.target, Restart=on-failure, RestartSec=30s, UMask=0077,
NoNewPrivileges=yes, PrivateTmp=yes, ProtectSystem=strict and ReadWritePaths
for both private directories. Keep home accessible. Use systemctl daemon-reload
and enable --now. For removal disable --now, remove only this unit and reload.
Query LoadState and ActiveState for status.

Windows uses windows-service and the SCM name `SkinHolderCLI`. Install from
an admin-controlled Program Files directory. Use own process, LocalSystem,
Automatic, quoted executable path and separate argument `run`. Use the shared
[ProgramData ACL](ADR-0003-storage.md). Register Stop and Interrogate promptly.
Report StartPending, Running, StopPending with wait hint and checkpoints, then
Stopped. Query SCM for status. Delete the stopped registration and close handles.

## Consequences

Linux installation must preserve custom XDG roots explicitly. Windows needs
elevated interactive access. CI must place executables in protected locations
and test the installed services without credentials.
