# SkinHolderCLI

One Rust executable, `skinholder-cli`, records prices on demand or on a Madrid schedule.
Keep changes small. Never add comments to code, tests, configuration or scripts.
Remove existing comments from code you touch. Record non-obvious decisions in short ADRs.

| When | Read |
|---|---|
| Every task | [No comments](.agents/no-comments-policy.md), [architecture, interfaces and file ownership](.agents/architecture.md) |
| Building, testing or releasing | [Build and validation](.agents/build-and-validation.md) |
| Changing dependencies or targets | [Stack](.agents/adr/ADR-0001-stack.md), [TLS and builds](.agents/adr/ADR-0005-tls-build.md) |
| Changing API calls, prices or recording | [Wire contract](.agents/api-contract.md), [HTTP safety](.agents/adr/ADR-0007-http-safety.md), [Steam client](.agents/adr/ADR-0013-steam-fingerprint.md), [Steam cutoff and progress](.agents/adr/ADR-0016-steam-cutoff-and-progress.md) |
| Changing authentication | Wire contract, [session rotation](.agents/adr/ADR-0002-session.md), [review hardening](.agents/adr/ADR-0015-review-hardening.md) |
| Changing storage | [Paths and permissions](.agents/adr/ADR-0003-storage.md), [atomic settings](.agents/adr/ADR-0009-settings.md) |
| Changing the TUI | [Interface](.agents/ui.md), [layout](.agents/adr/ADR-0004-interface-design.md), [restoration](.agents/adr/ADR-0006-terminal-restoration.md), [shared progress](.agents/adr/ADR-0016-steam-cutoff-and-progress.md) |
| Changing scheduling or cancellation | [Madrid time](.agents/adr/ADR-0008-madrid.md), [service loop](.agents/adr/ADR-0010-service-loop.md) |
| Changing services, logs, TLS setup or workflows | [Installation](.agents/adr/ADR-0011-installation.md), [logging](.agents/adr/ADR-0012-logs.md), [integration details](.agents/adr/ADR-0014-integration-details.md), [review hardening](.agents/adr/ADR-0015-review-hardening.md) |
| Installing or using the program | `docs/install.md`, `docs/usage.md` |

Keep identifiers and technical documentation in English. Use Spanish for terminal text.
Never infer endpoints, DTOs or price rules from local file formats. Resolve gaps in
the wire contract before implementing dependent calls.
