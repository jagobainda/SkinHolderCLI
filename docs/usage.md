# Usage

`skinholder-cli` is a single executable with an interactive terminal interface and
a headless background service mode.

## Commands

| Command | Action |
|---|---|
| `skinholder-cli` | Open the interactive TUI |
| `skinholder-cli run` | Run the scheduled service loop (used by systemd and Windows Service) |
| `skinholder-cli run-once` | Run one immediate price recording in the foreground, regardless of enabled slots |
| `skinholder-cli status` | Print local session state, last attempt and confirmation, next slot and service state |
| `skinholder-cli install` | Register and start the system service (requires `sudo` on Linux or Administrator on Windows) |
| `skinholder-cli uninstall` | Stop and remove the system service while keeping local settings and session files |

Exit codes: `0` on success, `1` on operational errors and `2` on invalid arguments.
Invalid arguments are rejected without echoing them back.

## Terminal interface

Running `skinholder-cli` with no arguments opens the status view, showing the
local session state, the validated API base URL and three panels:

- **Registro**: last confirmed record time, latest attempt, outcome, affected
  markets and per-market totals in EUR (`–` when unavailable).
- **Franjas**: enabled count out of eight, next scheduled slot in
  `Europe/Madrid` time (or `Sin franjas` when all eight are off) and the state
  of every slot.
- **Servicio**: local service status (`No instalado`, `Detenido`, `Activo` or
  `Desconocido`).

The status view refreshes on entry, after actions and every 60 seconds while
idle. At compact terminal sizes (narrower than 50 columns or shorter than 24
rows) it collapses to a single box; below 26×6 it displays a size notice and
permits exit and resize only.

### Keys

| Screen | Key | Action |
|---|---|---|
| Status | `l` | Open **Iniciar sesión** |
| Status | `m` | Open **Franjas · Madrid** |
| Status | `r` | Start an immediate recording (requires a stored session) |
| Status | `q`, `Esc`, `Ctrl+C` | Quit |
| Iniciar sesión | `Tab`, `Shift+Tab` | Move between API URL, username and password |
| Iniciar sesión | `Enter` | Advance to the next field, or submit on the password field |
| Iniciar sesión | `Backspace` | Delete one character |
| Iniciar sesión | `Esc` | Clear the form and close |
| Iniciar sesión | `Ctrl+C` | Clear the form and quit |
| Franjas · Madrid | `↑` `↓` | Move across the eight fixed hours |
| Franjas · Madrid | `Space`, `Enter` | Toggle the selected hour and save immediately |
| Franjas · Madrid | `m`, `Esc` | Close |
| Franjas · Madrid | `q`, `Ctrl+C` | Quit |
| Registro en curso | `q`, `Ctrl+C` | Request cooperative stop (`Saliendo…`) |
| Resultado | `Enter`, `Esc` | Close and return to status |
| Resultado | `q`, `Ctrl+C` | Quit |

Inside **Iniciar sesión**, printable shortcut letters (`l`, `m`, `r`, `q`) and
spaces are entered as text. Passwords are masked with bullets, never trimmed,
never retained after rejection or close, and never written to disk or logs.

## Schedule

Eight fixed slots are available every day in `Europe/Madrid` time, spaced three
hours apart: `01:00`, `04:00`, `07:00`, `10:00`, `13:00`, `16:00`, `19:00` and
`22:00`. Any subset from zero to all eight may be enabled.

Daylight saving time transitions are handled automatically using bundled
`Europe/Madrid` time zone rules. If the host is powered off, suspended or the
service is stopped during an enabled slot, that slot is skipped rather than
replayed; the service waits for the next active slot.

## Session and local files

Authentication uses the `cli` client type (30 days idle, 365 days absolute).
Only the rotating refresh token is persisted locally; usernames, passwords and
access tokens are never saved. If a renewal cannot be confirmed (`Renovación sin
confirmar`) or the session expires (`Sesión caducada`), sign in again with `l`.

- **Linux**: settings live in `$XDG_CONFIG_HOME/skinholder-cli` (default
  `~/.config/skinholder-cli`) and token, locks and status live in
  `$XDG_STATE_HOME/skinholder-cli` (default `~/.local/state/skinholder-cli`),
  with `0700` directories and `0600` files. Service logs are written to stdout
  and stderr for `journald`.
- **Windows**: all files live in `%ProgramData%\SkinHolderCLI`, restricted to
  `SYSTEM` and `Administrators`. Interactive commands require an elevated
  console. Service logs are written to `service.log` with one rotated backup
  (`service.log.1`), up to 1 MiB each.

## Colors

- Setting a non-empty `NO_COLOR` disables all colors while keeping symbols and
  bold emphasis.
- Setting `WT_SESSION` or `COLORTERM=truecolor` / `COLORTERM=24bit` enables
  24-bit RGB colors.
- All other terminals default to a 256-color palette suited for SSH sessions.
