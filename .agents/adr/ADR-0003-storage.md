# ADR-0003: Shared paths and permissions

## Status

Accepted

## Context

The interactive process and service run in different environments. Both must
see the same locks and private credential, including temporary files.

## Decision

Use the directories in [architecture](../architecture.md). Linux accepts only
absolute XDG roots, falling back independently to the target user's home.
Create private application directories as that user, with mode 0700. Use
OpenOptionsExt mode 0600 at file creation. Reject foreign ownership or broader
permissions on private files, links and non-regular files. Use local storage.

Windows uses one machine profile. Run interactive access elevated. Use Windows
PowerShell from System32 via std::process::Command with a fixed, noninteractive
NoProfile script and a separate path argument. Use .NET DirectorySecurity with
protected inheritance, owner Administrators and exactly two inheritable full
control grants, SYSTEM (S-1-5-18) and Administrators (S-1-5-32-544). Create the
directory with that descriptor before writing anything. Verify existing owner,
DACL and child inheritance, reject untrusted pre-existing paths, reparse points
and unexpected grants. Fail closed on any error. Never pass secrets to a child.
Check once on open, never launch PowerShell from the idle loop.

## Consequences

Any local administrator on Windows can use this profile. Ordinary users
cannot read it. Credentials rely on filesystem protection. Uninstall preserves
the private data so upgrades keep the session.
