# Terminal interface

Match nginx-monitor's rounded panels, terminal background, bold titles and
values, muted labels and one-row key hints. Use Spanish. Display times in
Europe/Madrid through schedule::madrid. Unknown values use `–`.

## Layout

The three-row header names `skinholder-cli`, the local session and validated
API base. Shorten the URL first. The last row contains only active shortcuts.
Fill the middle with Registro, Franjas and Servicio in that order.

| First matching condition in cells | Layout |
|---|---|
| Width under 26 or height under 6 | `Terminal demasiado pequeño`, permit exit and resize only |
| Width under 50 or height under 24 | One compact box with session, last result, next slot, service, keys on bottom border |
| Columns / rows ≥ 2.6 | Registro left, Franjas and Servicio stacked right |
| Columns / rows < 1.4 | Stack all three |
| Otherwise | Registro across upper 40%, two equal panels below |

Center overlays using Clear. At small sizes drop optional hints and keep
selection visible by scrolling. Clip by cell width, preserving Unicode.
Redraw on input, resize, worker messages or snapshot changes.

## Screens and keys

- **Estado** shows `Sin sesión`, `Sesión guardada`, `Renovación sin confirmar`
  or `Sesión caducada`.
  Local presence never implies server validation. Show the last confirmed
  record time, latest attempt and result with affected markets, next enabled
  slot or `Sin franjas`, active count out of eight, and service state
  `No instalado`, `Detenido`, `Activo` or `Desconocido`. The next slot is
  scheduled time even when the service is stopped. Use `l sesión`, `m franjas`,
  `r registrar`, `q salir`. Require a stored session for r. Zero hours is valid.
- **Iniciar sesión** opens with the saved or default URL, then Usuario and
  Contraseña. Tab and Shift+Tab move, Enter advances or submits on the last
  field. Backspace deletes one character. Mask the password with bullets.
  Treat printable shortcuts as text. Never trim the password. Move credentials
  to the worker on submit, clear the form on close and retain no password on
  rejection. Show `Iniciando sesión…` while pending. Return to status on success.
- **Franjas · Madrid** lists HOURS as HH:00 with `●` enabled, `○` disabled
  and `›` plus bold for focus. ↑↓ stop at the ends. Space or Enter toggles
  and saves immediately. Wait for save before another toggle. Permit all off.
  Show `No se pudo guardar` on failure and restore confirmed values. m closes.
- When the snapshot shows another process recording, Registro (and the
  compact box) shows `Registro en curso (servicio)`, `(run-once)` or
  `(otra TUI)` by owner, the stage label with done/total when known and,
  after a cutoff, `Steam cortado (429)`. r then starts nothing and shows
  `El servicio ya está registrando; espera a que termine`, or
  `Ya hay un registro en curso; espera a que termine` for other owners,
  also when a run returns Busy and the refreshed snapshot shows one.
  `status` prints the same owner, stage and counters. In the compact box
  these lines follow the session, and an error keeps the last row from five
  rows up. The Busy notice clears when the other recording ends.
- **Registro en curso** shows stage and done/total when known. Keep input
  responsive, block concurrent actions. **Resultado** distinguishes Guardado,
  Guardado parcial, Fallido, Sesión caducada and Cancelado. List affected
  markets, counts, server totals in EUR (– if missing), fixed error and
  separate state or log write warnings. Enter closes.
- Esc closes an editable overlay or result, and exits from status. Delay Esc
  by 100 ms and cancel on another key for split SSH sequences. Handle presses
  only. Ctrl+C exits anywhere. q exits outside text fields. During work request
  cooperative stop, show `Saliendo…` and let pending writes finish.

## Palette

Only palette.rs chooses colors. A nonempty NO_COLOR means Color::Reset.
Otherwise nonempty WT_SESSION or COLORTERM truecolor/24bit selects RGB, with
indexed fallback. Preserve symbols and labels without color.

| Role | RGB | Index |
|---|---|---|
| Text | c8d3f5 | 189 |
| Label | 7f88b0 | 103 |
| Header border | 545c7e | 60 |
| Registro | 82aaff | 111 |
| Franjas | c099ff | 141 |
| Servicio | 4fd6be | 79 |
| Overlay and focus | 86e1fc | 81 |
| Success | 7bd88f | 78 |
| Waiting or partial | f2cc60 | 221 |
| Error only | ff3b4e | 196 |

Use [safe display rules](adr/ADR-0007-http-safety.md) before drawing.
Never print to the active alternate screen outside ratatui. On every exit
attempt [terminal restoration](adr/ADR-0006-terminal-restoration.md), including
raw mode, alternate screen and cursor. Exercise TestBackend at 100×50, 80×24,
50×60, 30×8, 26×6 and smaller with every overlay and monochrome.
