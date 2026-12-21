# Architecture

One Cargo package and library `skinholder_cli`. The binary only parses, dispatches,
prints safe messages and returns an exit code. This document fixes Rust interfaces
and local data. [API contract](api-contract.md) owns all wire types, requests,
timeouts, price conversion, retries, partial failure and save rules from Desktop.
Neither forms nor scheduling call a market or implement a second recording path.

## File ownership

C2 first creates the crate, including compiling stubs for these interfaces.
At handoff each stub passes exclusively to its row below. During parallel work
only that owner edits the file. Unit tests live beside the code they exercise.
Propose changes to shared contracts to the integrator before changing callers.

| Files relative to the repository | Owner after handoff |
|---|---|
| `AGENTS.md`, `.gitattributes`, `.gitignore`, `.agents/{architecture,ui,build-and-validation,no-comments-policy}.md`, `.agents/adr/ADR-0001…0012-*.md` | C1 architecture |
| `.agents/api-contract.md` | Orchestrator |
| `Cargo.toml`, `Cargo.lock`, `src/{lib,main,args,stop}.rs`, `tests/args.rs` | C2 skeleton |
| `src/{config,api,prices,registro}.rs`, `tests/{config,api,prices,registro}.rs`, `tests/fixtures/**` | C3 P-core |
| `src/{tui,ui,palette}.rs`, `tests/render.rs`, `docs/usage.md` | C4 P-tui |
| `src/{schedule,service,systemd,windows,log}.rs`, `tests/{schedule,service}.rs`, `docs/install.md`, `.github/workflows/{ci,release}.yml` | C5 P-service |
| `README.md` and integration after handoff | C6 integrator |

These are exclusive allocations, not a requirement to create empty tests or
fixtures. No other paths planned. C2 declares every module in `lib.rs` as
`pub mod` except private `prices`, `log`, Linux-only `systemd` and Windows-only
`windows`. Gate platform modules with target_os. No shared mutable globals.
Wire stubs through real callers to avoid dead code warnings. Core-only
private helpers can wait for C3. C2 installs TLS per ADR-0005.

## Frozen Rust interfaces

Each block names its file. Signatures omit bodies, imports and derives.
`Timestamp` is `jiff::Timestamp`, `Duration` is `std::time::Duration`.
All public value structs and enums implement Clone, Debug, PartialEq and Eq,
plus Copy where possible. Exceptions are Stop (Clone and Default only) and
borrowed UI inputs (no traits required). Secrets stay outside these types.

### args.rs and main.rs

```rust
pub enum Command { Tui, Run, Install, Uninstall, Status, RunOnce }
pub fn parse(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Command, &'static str>
```

Pass `args_os().skip(1)`. Empty opens `tui::run()`. Exactly one of `run`,
`install`, `uninstall`, `status`, `run-once` calls the corresponding service
function, with `status` mapped to `print_status`. Reject anything else without
echo, exit 2. Success exits 0, operational errors 1. No terminal setup in main.

### stop.rs

```rust
pub struct Stop(std::sync::Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>);
impl Stop {
    pub fn request(&self)
    pub fn requested(&self) -> bool
    pub fn wait(&self, timeout: Duration) -> bool
}
```

Default false. Set once under the mutex and notify all. Wait with
`wait_timeout_while` until stopped or elapsed. True means stop, including
requests before the wait. Every clone shares the flag.

### config.rs

```rust
pub const HOURS: [u8; 8] = [1, 4, 7, 10, 13, 16, 19, 22];
pub struct Paths { pub config: std::path::PathBuf, pub state: std::path::PathBuf }
pub struct Settings { pub api_url: String, pub hours: Vec<u8> }
pub enum Session { Missing, Stored, Expired, Uncertain }
pub enum Error {
    InvalidUrl, InvalidSettings, Storage, Busy, Credentials, RateLimited,
    Network, Api, Expired, Uncertain, Cancelled, Service, Terminal, Time,
    Holdings, Elevation
}
impl Error {
    pub fn message(self) -> &'static str
}
pub fn open() -> Result<Paths, Error>
pub fn load(paths: &Paths) -> Result<Settings, Error>
pub fn save_hours(paths: &Paths, hours: &[u8]) -> Result<Settings, Error>
pub fn session(paths: &Paths) -> Result<Session, Error>
pub(crate) fn settled_session(paths: &Paths) -> Result<(Settings, Session), Error>
pub(crate) fn try_run_lock(paths: &Paths) -> Result<std::fs::File, Error>
pub(crate) fn try_service_lock(paths: &Paths) -> Result<std::fs::File, Error>
pub(crate) fn token_lock(paths: &Paths) -> Result<std::fs::File, Error>
pub(crate) fn atomic_write(path: &std::path::Path, data: &[u8]) -> Result<(), Error>
```

Paths are directories. `open` resolves and secures them once per process entry.
Settings implements Default (wire contract base URL and no hours). `load` defaults
only on absence. `save_hours` validates, sorts and replaces just the hours in freshly
read settings under the token lock. Session reports local storage without HTTP
or exposing a secret, with try_lock. `settled_session` reads settings and session
under the blocking token lock for runs and the service reload. Error messages
are fixed Spanish strings usable everywhere. Holdings covers zero or more than
250 holdings and Elevation a Windows console without administrator rights.

### api.rs, prices.rs and registro.rs

Only `api` exposes login. It owns SkinHolder HTTP, session renewal and the
private token DTO. `prices` is internal to core and owns Steam priceoverview,
CSFloat, Buff via csgotrader and conversion. Determine their remaining internal
signatures and DTOs from `api-contract.md`. No stub wire types in C2.

```rust
pub fn login(paths: &Paths, api_url: &str, username: &str, password: &str) -> Result<(), Error>
```

The following belong to `registro`, which loads items, obtains prices, applies
the wire contract and submits the record. It alone writes execution state.

```rust
pub enum Stage { Session, Items, CsFloat, Buff, Steam, Saving }
pub struct Progress { pub stage: Stage, pub done: u32, pub total: u32 }
pub enum ResultCode { Saved, Partial, Failed, Expired, Cancelled }
pub struct MarketStats {
    pub priced: u32, pub missing: u32, pub warnings: u32, pub total_cents: Option<i64>,
}
pub struct RunOutcome {
    pub finished_at: Timestamp,
    pub last_saved_at: Option<Timestamp>,
    pub result: ResultCode,
    pub registro_id: Option<i64>,
    pub markets: [MarketStats; 3],
    pub error: Option<Error>,
}
pub struct Report { pub outcome: RunOutcome, pub state_saved: bool, pub logged: bool }
pub enum Owner { Service, RunOnce, Tui }
pub struct Running {
    pub owner: Owner, pub stage: Stage, pub done: u32, pub total: u32,
    pub started_at: Timestamp, pub steam_stopped: bool,
}
pub fn last(paths: &Paths) -> Result<Option<RunOutcome>, Error>
pub fn running(paths: &Paths) -> Option<Running>
pub fn run_once(
    paths: &Paths, stop: &Stop, owner: Owner, progress: &dyn Fn(Progress),
) -> Result<Report, Error>
```

`total == 0` means indeterminate. Use counters only, never item names.
`owner` names the caller: the service loop, `run-once` or the TUI worker.
`running` reports a recording held by another process, per
[ADR-0016](adr/ADR-0016-steam-cutoff-and-progress.md), and never fails.
`last` returns None on absence. Before starting, errors such as Busy, unreadable
settings or missing login return Err without changing state. Missing login maps
to Credentials, Expired and Uncertain to their namesake errors. After starting,
return a report even on failure. Saved and Partial mean confirmed creation with
error null, the latter with
price issues. Both set last_saved_at to finished_at. Otherwise preserve the
previous success if known and include the error. Markets always follow Steam,
CSFloat, Buff order. Count priced and missing positions and warning events
per market, including fallback prices and failed feeds. Zero counts before
collection. Copy the confirmed id and server totals in exact euro cents,
preserving null. Without confirmation use null id and totals. Use Failed with
Uncertain for ambiguous renewal. Surface storage or log failures separately
and never repeat a submission. `run-once` succeeds
only on confirmed creation with both writes successful.

### schedule.rs, service.rs and platform adapters

`schedule` supplies the only calendar calculation and local formatter.

```rust
pub fn next(now: Timestamp, hours: &[u8]) -> Result<Option<Timestamp>, Error>
pub fn madrid(at: Timestamp) -> Result<String, Error>
```

`next` returns the first strictly future active instant or None for zero hours.
`madrid` returns `DD/MM/YYYY HH:MM`. Fail closed on time zone errors.

`service` owns commands, snapshots for both displays and the blocking loop.

```rust
pub enum ServiceState { Absent, Stopped, Running, Unknown }
pub struct Snapshot {
    pub settings: Settings,
    pub session: Session,
    pub last: Option<RunOutcome>,
    pub next: Option<Timestamp>,
    pub service: ServiceState,
    pub running: Option<Running>,
}
pub fn snapshot(paths: &Paths, now: Timestamp) -> Result<Snapshot, Error>
pub fn run() -> Result<(), Error>
pub fn install() -> Result<(), Error>
pub fn uninstall() -> Result<(), Error>
pub fn print_status() -> Result<(), Error>
pub fn run_once() -> Result<(), Error>
pub(crate) fn run_loop(paths: &Paths, stop: &Stop) -> Result<(), Error>
```

A snapshot reads local files, schedule and service manager only. Unknown means
the manager could not be queried. Stopped includes installed but inactive.
Status prints session, last success and attempt with issues, next configured
slot, service state and, when present, the recording in progress. Unknown is visible and makes the command fail.
`run_once()` is the foreground wrapper for `registro::run_once`, independent
of enabled hours. It prints a safe summary. Neither command starts the service.

Both `systemd` and `windows` implement the same private boundary. `run` enters
the platform host, opens paths and calls `service::run_loop`. Install resolves
the target account before any path creation. Uninstall needs no settings.

```rust
pub(crate) fn run() -> Result<(), Error>
pub(crate) fn install() -> Result<(), Error>
pub(crate) fn uninstall() -> Result<(), Error>
pub(crate) fn status() -> ServiceState
```

`log` writes one safe summary per attempt inside the run lock and separate
service errors on transitions only. See [ADR-0012](adr/ADR-0012-logs.md).

```rust
pub(crate) fn record(paths: &Paths, outcome: &RunOutcome) -> Result<(), Error>
pub(crate) fn failure(paths: &Paths, error: Error) -> Result<(), Error>
pub(crate) fn started(paths: &Paths, owner: Owner) -> Result<(), Error>
pub(crate) fn steam_stopped(paths: &Paths, done: u32, total: u32) -> Result<(), Error>
```

### tui.rs, palette.rs and ui.rs

`tui` owns raw input, credentials and worker lifetime. Its only entry is
`pub fn run() -> Result<(), Error>`. `palette` owns all colors.

```rust
pub enum ColorMode { TrueColor, Ansi256, Monochrome }
pub fn detect() -> ColorMode
pub struct Palette {
    pub text: Color, pub muted: Color, pub border: Color, pub registro: Color,
    pub slots: Color, pub service: Color, pub focus: Color, pub success: Color,
    pub warning: Color, pub error: Color,
}
impl Palette {
    pub fn new(mode: ColorMode) -> Self
}
```

`Color` is ratatui::style::Color. `ui` renders immutable input with masked length.
Use [ui.md](ui.md) for all screens and keys. `ui` also owns the Spanish state
labels and the EUR format that `status` and `run-once` print.

```rust
pub enum Field { Url, Username, Password }
pub enum Screen<'a> {
    Status,
    Login { url: &'a str, username: &'a str, masked_len: usize, field: Field },
    Slots { selected: usize },
    LoggingIn,
    Stopping,
    Recording(Progress),
    Result(&'a Report),
}
pub struct View<'a> {
    pub snapshot: &'a Snapshot,
    pub screen: Screen<'a>,
    pub error: Option<Error>,
    pub colors: ColorMode,
}
pub fn draw(frame: &mut ratatui::Frame<'_>, view: &View<'_>)
```

## Processes and coordination

- TUI main thread owns the terminal and view. A blocking input reader and
  one worker send events over std mpsc. Worker handles login, hours changes,
  snapshots and immediate runs serially. Refresh on entry, after actions and
  every 60 s when idle, or every 2 s while the snapshot shows another
  process recording. Keep the last snapshot on errors. No background refresh
  of credentials. Exit requests stop and lets an in-flight rotation finish.
  The recording caller alone sends progress, joining the three parallel
  feed workers before sequential Steam requests.
- `run` owns one scheduler. Hold exclusive `service.lock` with try_lock for its
  lifetime. Linux and foreground commands register ctrlc with termination.
  Windows tries SCM dispatch first, falling back to console only on error 1063.
  SCM Stop and console signals call Stop::request. Never register two handlers.
- At startup and after each attempt compute next from real Madrid time.
  Wait interruptibly up to 60 s or the deadline. Reload changes and sample
  wall time at every wake. Only a previously armed, still enabled deadline
  may run, once. Skip missed slots, including time spent recording. With
  zero hours or any session other than Stored just recheck files every 60 s.
  See [ADR-0010](adr/ADR-0010-service-loop.md) for exact wake rules.
- Login and every recording first try exclusive `run.lock`. Busy returns
  immediately, never queues. Hold through final state and log writes. Only
  then may they nest `token.lock` to change the URL or rotate. Under that
  lock reread the bound token, refresh, atomically persist its replacement
  before exposing access in memory, then release. Never take locks in reverse.
  A protected 401 allows one renewal and one replay. Invalid refresh or a
  second 401 expires the session until login. See [ADR-0002](adr/ADR-0002-session.md).

## Local files

Linux config and state roots are respectively `$XDG_CONFIG_HOME/skinholder-cli`
and `$XDG_STATE_HOME/skinholder-cli` with defaults `~/.config/skinholder-cli`
and `~/.local/state/skinholder-cli`. Private directories 0700, files 0600.
Windows uses `%ProgramData%\SkinHolderCLI` for both, restricted to SYSTEM and
Administrators. See [ADR-0003](adr/ADR-0003-storage.md). Only settings live
in config. All others live in state. UTF-8 JSON uses exact snake_case keys
and enum values, UTC RFC 3339 timestamps with Z, explicit null for absent
options. Use [atomic replacement](adr/ADR-0009-settings.md).

`settings.json` contains a validated API base
and a sorted subset of HOURS without duplicates.

```json
{"api_url":"https://example.invalid","hours":[1,7,22]}
```

`token.json` binds the only persisted credential to its API. Absence means
Missing. Null refresh_token or a different URL means Expired. A non-null
token with pending true means Uncertain until login. See ADR-0002.

```json
{"api_url":"https://example.invalid","refresh_token":"<opaque>","pending":false}
```

`state.json` contains exactly RunOutcome. No identity, URLs, arbitrary messages,
tokens or individual positions. Login never changes execution history.

```json
{
  "finished_at":"2026-12-21T09:02:00Z",
  "last_saved_at":"2026-12-21T09:02:00Z",
  "result":"partial",
  "registro_id":42,
  "markets":[
    {"priced":2,"missing":0,"warnings":0,"total_cents":1350},
    {"priced":1,"missing":1,"warnings":0,"total_cents":510},
    {"priced":0,"missing":2,"warnings":1,"total_cents":null}
  ],
  "error":null
}
```

`progress.json` exists only while its writer holds `run.lock` and
`progress.lock`, per [ADR-0016](adr/ADR-0016-steam-cutoff-and-progress.md). Stage uses
the snake_case names of `Stage`, owner is `service`, `run_once` or `tui`,
`done` counts processed holdings of the stage out of `total` (0 when
indeterminate) and `started_at` is the start in whole seconds.

```json
{"owner":"service","stage":"steam","done":3,"total":28,"started_at":"2026-12-21T09:00:00Z","steam_stopped":false}
```

`run.lock`, `token.lock`, `progress.lock` and `service.lock` are permanent empty regular files,
opened read/write without truncation. Hold the File until release by drop.
Never rename or delete lock files. Linux logs go to stdout/stderr and journald.
Windows uses `service.log` and at most one `service.log.1`, 1 MiB each.
