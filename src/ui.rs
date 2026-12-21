use std::borrow::Cow;

use jiff::Timestamp;
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Padding, Paragraph, Wrap},
};

use crate::{
    config::{self, Error, HOURS, Session},
    palette::{ColorMode, Palette},
    registro::{MarketStats, Owner, Progress, Report, ResultCode, RunOutcome, Running, Stage},
    schedule,
    service::{ServiceState, Snapshot},
};

use Constraint::{Fill, Length};

pub(crate) const UNKNOWN: &str = "–";
pub(crate) const MARKETS: [&str; 3] = ["Steam", "CSFloat", "Buff"];
pub(crate) const MISSING_RECEIPT: &str = "Aviso: registro creado sin recibo de la API";
pub(crate) const STEAM_STOPPED: &str = "Steam cortado (429)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Url,
    Username,
    Password,
}

impl Field {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Url => Self::Username,
            Self::Username => Self::Password,
            Self::Password => Self::Url,
        }
    }

    pub(crate) fn prev(self) -> Self {
        match self {
            Self::Url => Self::Password,
            Self::Username => Self::Url,
            Self::Password => Self::Username,
        }
    }
}

pub enum Screen<'a> {
    Status,
    Login {
        url: &'a str,
        username: &'a str,
        masked_len: usize,
        field: Field,
    },
    Slots {
        selected: usize,
    },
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

pub fn draw(frame: &mut Frame<'_>, view: &View<'_>) {
    let area = frame.area();
    let palette = Palette::new(view.colors);
    if is_too_small(area) {
        let notice = Paragraph::new(Line::styled("Terminal demasiado pequeño", palette.text))
            .wrap(Wrap { trim: true });
        frame.render_widget(notice, area);
        return;
    }

    if area.width < 50 || area.height < 24 {
        draw_compact(frame, area, view, &palette);
    } else {
        draw_full(frame, area, view, &palette);
    }

    match view.screen {
        Screen::Status => {}
        Screen::Login {
            url,
            username,
            masked_len,
            field,
        } => draw_login(
            frame,
            area,
            LoginFields {
                url,
                username,
                masked_len,
                field,
            },
            view.error,
            &palette,
        ),
        Screen::Slots { selected } => {
            draw_slots(frame, area, view.snapshot, selected, view.error, &palette);
        }
        Screen::LoggingIn => draw_notice(
            frame,
            area,
            Notice {
                title: "Iniciar sesión",
                primary: "Iniciando sesión…",
                secondary: None,
                border: palette.focus,
                primary_color: palette.warning,
            },
            &palette,
        ),
        Screen::Stopping => draw_notice(
            frame,
            area,
            Notice {
                title: "skinholder-cli",
                primary: "Saliendo…",
                secondary: Some("Cerrando operación en curso"),
                border: palette.warning,
                primary_color: palette.warning,
            },
            &palette,
        ),
        Screen::Recording(progress) => draw_recording(frame, area, progress, &palette),
        Screen::Result(report) => draw_result(frame, area, report, &palette),
    }
}

pub(crate) fn sanitize_text(text: &str) -> String {
    text.chars().filter(|ch| config::safe_char(*ch)).collect()
}

fn is_too_small(area: Rect) -> bool {
    area.width < 26 || area.height < 6
}

fn draw_full(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, palette: &Palette) {
    let [top, middle, footer] = Layout::vertical([Length(3), Fill(1), Length(1)]).areas(area);
    draw_header(frame, top, view, palette);
    let footer = footer.inner(Margin::new(1, 0));
    frame.render_widget(footer_keys(view, footer.width, palette), footer);

    let [registro_area, slots_area, service_area] = panel_areas(area, middle);
    draw_registro_panel(frame, registro_area, view.snapshot, palette);
    draw_slots_panel(frame, slots_area, view.snapshot, palette);
    draw_service_panel(frame, service_area, view.snapshot, palette);
}

fn panel_areas(window: Rect, middle: Rect) -> [Rect; 3] {
    let ratio = f32::from(window.width) / f32::from(window.height);
    let upper = Length(window.height * 2 / 5);
    let (direction, main, rest_direction) = if ratio >= 2.6 {
        (Direction::Horizontal, Fill(1), Direction::Vertical)
    } else if ratio < 1.4 {
        (Direction::Vertical, upper, Direction::Vertical)
    } else {
        (Direction::Vertical, upper, Direction::Horizontal)
    };
    let [first, rest] = Layout::new(direction, [main, Fill(1)]).areas(middle);
    let [second, third] = Layout::new(rest_direction, [Fill(1), Fill(1)]).areas(rest);
    [first, second, third]
}

fn status_error(view: &View<'_>) -> Option<&'static str> {
    if !matches!(view.screen, Screen::Status) {
        return None;
    }
    let error = view.error?;
    Some(match (error, view.snapshot.running) {
        (Error::Busy, Some(running)) => busy_text(running.owner),
        _ => error.message(),
    })
}

fn draw_header(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, palette: &Palette) {
    let status_error = status_error(view);
    let border = if status_error.is_some() {
        palette.error
    } else {
        palette.border
    };
    let block = panel("skinholder-cli", border, palette.text);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let session = session_span(view.snapshot.session, palette);
    let session_width = session.width() as u16;
    let max_right = inner.width.saturating_sub(session_width + 2);
    let right = status_error
        .map(|message| Line::styled(clip_end(message, usize::from(max_right)), palette.error))
        .unwrap_or_default();
    let right_width = right.width() as u16;

    let url_room = if right_width > 0 {
        inner.width.saturating_sub(session_width + right_width + 4)
    } else {
        inner.width.saturating_sub(session_width + 2)
    };
    let clean_url = sanitize_text(&view.snapshot.settings.api_url);
    let url = if url_room >= 4 && !clean_url.is_empty() {
        clip_end(&clean_url, usize::from(url_room))
    } else {
        String::new()
    };

    let mut left_spans = vec![session];
    if !url.is_empty() {
        left_spans.push(Span::raw("  "));
        left_spans.push(label(url, palette));
    }
    frame.render_widget(Line::from(left_spans), inner);
    if right_width > 0 {
        frame.render_widget(right.right_aligned(), inner);
    }
}

fn draw_compact(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, palette: &Palette) {
    let status_error = status_error(view);
    let border = if status_error.is_some() {
        palette.error
    } else {
        palette.border
    };
    let hints = footer_keys(view, area.width.saturating_sub(2), palette);
    let block = panel("skinholder-cli", border, palette.text).title_bottom(hints.centered());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let width = usize::from(inner.width);
    let session = session_span(view.snapshot.session, palette);
    let mut lines = vec![Line::from(session)];
    if let Some(running) = view.snapshot.running {
        lines.extend(running_lines(running, width, palette));
    }

    let last_value = match view.snapshot.last {
        Some(outcome) => {
            let (text, color) = result_badge(outcome.result, palette);
            bold(clip_end(text, width.saturating_sub(8)), color)
        }
        None => label(clip_end("Sin registros", width.saturating_sub(8)), palette),
    };
    lines.push(Line::from(vec![label("Último  ", palette), last_value]));

    let next_text = next_slot_text(view.snapshot);
    let count_text = format!("{}/{}", view.snapshot.settings.hours.len(), HOURS.len());
    let next_room = width.saturating_sub(8);
    let combined = format!("{next_text} ({count_text})");
    let next_shown = if display_width(&combined) <= next_room {
        combined
    } else {
        clip_end(&next_text, next_room)
    };
    let next_span = if view.snapshot.settings.hours.is_empty() {
        label(next_shown, palette)
    } else {
        strong(next_shown, palette)
    };
    lines.push(Line::from(vec![label("Próxima ", palette), next_span]));

    let (svc_text, svc_color) = service_badge(view.snapshot.service, palette);
    lines.push(Line::from(vec![
        label("Servicio ", palette),
        bold(clip_end(svc_text, width.saturating_sub(9)), svc_color),
    ]));

    if let Some(message) = status_error
        && inner.height >= 5
    {
        lines.truncate(usize::from(inner.height) - 1);
        lines.push(Line::styled(clip_end(message, width), palette.error));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_registro_panel(frame: &mut Frame<'_>, area: Rect, snapshot: &Snapshot, palette: &Palette) {
    let block = panel("Registro", palette.registro, palette.registro);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let width = usize::from(inner.width);
    let mut lines = Vec::new();
    if let Some(running) = snapshot.running {
        lines.extend(running_lines(running, width, palette));
        lines.push(Line::default());
    }
    match snapshot.last {
        None => {
            lines.push(kv_line(
                "Resultado",
                label("Sin registros", palette),
                width,
                palette,
            ));
            lines.push(kv_line(
                "Último intento",
                label(UNKNOWN, palette),
                width,
                palette,
            ));
            lines.push(kv_line(
                "Último guardado",
                label(UNKNOWN, palette),
                width,
                palette,
            ));
            if inner.height >= 5 && snapshot.running.is_none() {
                lines.push(Line::default());
                let hint = if snapshot.session == Session::Stored {
                    "Pulsa r para crear un registro ahora"
                } else {
                    "Pulsa l para iniciar sesión"
                };
                lines.push(Line::from(label(clip_end(hint, width), palette)));
            }
        }
        Some(outcome) => {
            let (badge, color) = result_badge(outcome.result, palette);
            let id_text = outcome
                .registro_id
                .map(|id| format!(" #{id}"))
                .unwrap_or_default();
            let result_label = if 16 + display_width(badge) + display_width(&id_text) <= width {
                format!("{:<16}", "Resultado")
            } else {
                "Resultado  ".to_string()
            };
            let mut result_spans = vec![label(result_label, palette), bold(badge, color)];
            if !id_text.is_empty() {
                result_spans.push(label(id_text, palette));
            }
            lines.push(Line::from(result_spans));

            let attempt = format_madrid(outcome.finished_at);
            lines.push(kv_line(
                "Último intento",
                strong(attempt, palette),
                width,
                palette,
            ));

            let confirmed = outcome
                .last_saved_at
                .map_or_else(|| UNKNOWN.to_string(), format_madrid);
            let confirmed_span = if outcome.last_saved_at.is_some() {
                strong(confirmed, palette)
            } else {
                label(confirmed, palette)
            };
            lines.push(kv_line("Último guardado", confirmed_span, width, palette));

            if let Some(err) = outcome.error {
                lines.push(kv_line(
                    "Error",
                    Span::styled(
                        clip_end(err.message(), width.saturating_sub(16)),
                        palette.error,
                    ),
                    width,
                    palette,
                ));
            }

            let affected = affected_markets(&outcome.markets);
            if !affected.is_empty() {
                let text = affected.join(", ");
                lines.push(kv_line(
                    "Afectados",
                    bold(clip_end(&text, width.saturating_sub(16)), palette.warning),
                    width,
                    palette,
                ));
            }

            let remaining = usize::from(inner.height).saturating_sub(lines.len());
            if remaining >= 3 {
                if remaining >= 4 {
                    lines.push(Line::default());
                }
                for (name, stats) in MARKETS.into_iter().zip(outcome.markets) {
                    lines.push(market_line(name, stats, width, palette));
                }
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn running_lines(running: Running, width: usize, palette: &Palette) -> Vec<Line<'static>> {
    let owner = format!("Registro en curso ({})", owner_text(running.owner));
    let counter = progress_suffix(running.done, running.total);
    let stage = clip_end(
        stage_label(running.stage),
        width.saturating_sub(display_width(&counter)),
    );
    let mut lines = vec![
        Line::from(bold(clip_end(&owner, width), palette.warning)),
        Line::from(strong(format!("{stage}{counter}"), palette)),
    ];
    if running.steam_stopped {
        lines.push(Line::from(bold(
            clip_end(STEAM_STOPPED, width),
            palette.warning,
        )));
    }
    lines
}

fn draw_slots_panel(frame: &mut Frame<'_>, area: Rect, snapshot: &Snapshot, palette: &Palette) {
    let block = panel("Franjas", palette.slots, palette.slots);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let width = usize::from(inner.width);
    let enabled = &snapshot.settings.hours;
    let count = format!("{}/{}", enabled.len(), HOURS.len());
    let count_span = if enabled.is_empty() {
        label(count, palette)
    } else {
        strong(count, palette)
    };
    let mut lines = vec![Line::from(vec![label("Activas  ", palette), count_span])];

    let next_text = next_slot_text(snapshot);
    let next_span = if enabled.is_empty() {
        label(next_text.clone(), palette)
    } else {
        strong(next_text.clone(), palette)
    };
    if width >= 9 + display_width(&next_text) {
        lines.push(Line::from(vec![label("Próxima  ", palette), next_span]));
    } else {
        lines.push(Line::from(label("Próxima", palette)));
        lines.push(Line::from(vec![
            Span::raw("  "),
            if enabled.is_empty() {
                label(clip_end(&next_text, width.saturating_sub(2)), palette)
            } else {
                strong(clip_end(&next_text, width.saturating_sub(2)), palette)
            },
        ]));
    }

    let remaining = usize::from(inner.height).saturating_sub(lines.len());
    let per_row = if width >= 34 {
        4
    } else if width >= 16 {
        2
    } else {
        1
    };
    let rows_needed = HOURS.len().div_ceil(per_row);
    if remaining > rows_needed {
        lines.push(Line::default());
    }
    for chunk in HOURS.chunks(per_row) {
        let mut spans = Vec::new();
        for (index, hour) in chunk.iter().enumerate() {
            if index > 0 {
                spans.push(Span::raw("  "));
            }
            let active = enabled.contains(hour);
            let time = format!("{hour:02}:00");
            if active {
                spans.push(Span::styled("● ", palette.slots));
                spans.push(strong(time, palette));
            } else {
                spans.push(label("○ ", palette));
                spans.push(label(time, palette));
            }
        }
        lines.push(Line::from(spans));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_service_panel(frame: &mut Frame<'_>, area: Rect, snapshot: &Snapshot, palette: &Palette) {
    let block = panel("Servicio", palette.service, palette.service);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let width = usize::from(inner.width);
    let (svc_text, svc_color) = service_badge(snapshot.service, palette);
    let svc_symbol = match snapshot.service {
        ServiceState::Absent => "○ ",
        ServiceState::Stopped | ServiceState::Running | ServiceState::Unknown => "● ",
    };
    let mut lines = Vec::new();
    let status_width = display_width(svc_symbol) + display_width(svc_text);
    if width >= 8 + status_width {
        lines.push(Line::from(vec![
            label("Estado  ", palette),
            bold(format!("{svc_symbol}{svc_text}"), svc_color),
        ]));
    } else {
        lines.push(Line::from(label("Estado", palette)));
        lines.push(Line::from(vec![
            Span::raw("  "),
            bold(
                clip_end(&format!("{svc_symbol}{svc_text}"), width.saturating_sub(2)),
                svc_color,
            ),
        ]));
    }

    let (session_text, session_color) = session_label(snapshot.session, palette);
    if width >= 8 + display_width(session_text) {
        lines.push(Line::from(vec![
            label("Sesión  ", palette),
            Span::styled(session_text, session_color),
        ]));
    } else {
        lines.push(Line::from(label("Sesión", palette)));
        lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                clip_end(session_text, width.saturating_sub(2)),
                session_color,
            ),
        ]));
    }

    if usize::from(inner.height) > lines.len() + 1 {
        lines.push(Line::default());
        lines.push(Line::from(vec![
            label("Zona    ", palette),
            Span::styled(
                clip_end("Europe/Madrid", width.saturating_sub(8)),
                palette.text,
            ),
        ]));
    }

    if usize::from(inner.height) > lines.len() {
        let clean_url = sanitize_text(&snapshot.settings.api_url);
        let url = if clean_url.is_empty() {
            UNKNOWN.to_string()
        } else {
            clip_end(&clean_url, width.saturating_sub(8))
        };
        lines.push(Line::from(vec![
            label("API     ", palette),
            label(url, palette),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

struct LoginFields<'a> {
    url: &'a str,
    username: &'a str,
    masked_len: usize,
    field: Field,
}

fn draw_login(
    frame: &mut Frame<'_>,
    window: Rect,
    login: LoginFields<'_>,
    error: Option<Error>,
    palette: &Palette,
) {
    let LoginFields {
        url,
        username,
        masked_len,
        field,
    } = login;
    let width = window.width.min(54);
    let height = window.height.min(12);
    let area = window.centered(Length(width), Length(height));

    let mut block = panel("Iniciar sesión", palette.focus, palette.focus);
    let inner = block.inner(area);
    let compact = inner.height < 9;
    if let Some(err) = error
        && compact
        && inner.height < 5
    {
        let msg = clip_end(err.message(), usize::from(area.width.saturating_sub(4)));
        block = block.title_bottom(Line::styled(format!(" {msg} "), palette.error).centered());
    }

    let clean_url = sanitize_text(url);
    let clean_user = sanitize_text(username);
    let masked = "•".repeat(masked_len);
    let inner_width = usize::from(inner.width);

    let mut lines = Vec::new();
    if compact {
        let rows = [
            (Field::Url, "URL", clean_url.as_str()),
            (Field::Username, "Usu", clean_user.as_str()),
            (Field::Password, "Clv", masked.as_str()),
        ];
        for (current, name, value) in rows {
            let active = current == field;
            let prefix = if active { "› " } else { "  " };
            let value_room = inner_width.saturating_sub(7 + usize::from(active));
            let shown = if active {
                clip_start(value, value_room)
            } else {
                clip_end(value, value_room)
            };
            let mut spans = vec![
                bold(prefix, palette.focus),
                if active {
                    bold(format!("{name}: "), palette.focus)
                } else {
                    label(format!("{name}: "), palette)
                },
                if active {
                    strong(shown, palette)
                } else {
                    Span::styled(shown, palette.text)
                },
            ];
            if active {
                spans.push(bold("▏", palette.focus));
            }
            lines.push(Line::from(spans));
        }
        if let Some(err) = error
            && inner.height >= 4
        {
            lines.push(Line::styled(
                clip_end(err.message(), inner_width),
                palette.error,
            ));
        }
    } else {
        let rows = [
            (Field::Url, "URL de la API", clean_url.as_str()),
            (Field::Username, "Usuario", clean_user.as_str()),
            (Field::Password, "Contraseña", masked.as_str()),
        ];
        for (current, name, value) in rows {
            let active = current == field;
            let marker = if active { "› " } else { "  " };
            lines.push(Line::from(vec![
                bold(marker, palette.focus),
                if active {
                    bold(name, palette.focus)
                } else {
                    label(name, palette)
                },
            ]));
            let value_room = inner_width.saturating_sub(2 + usize::from(active));
            let shown = if active {
                clip_start(value, value_room)
            } else {
                clip_end(value, value_room)
            };
            let mut value_spans = vec![Span::raw("  ")];
            if shown.is_empty() && !active {
                value_spans.push(label(UNKNOWN, palette));
            } else if active {
                value_spans.push(strong(shown, palette));
                value_spans.push(bold("▏", palette.focus));
            } else {
                value_spans.push(Span::styled(shown, palette.text));
            }
            lines.push(Line::from(value_spans));
        }
        if let Some(err) = error {
            lines.push(Line::styled(
                clip_end(err.message(), inner_width),
                palette.error,
            ));
        } else {
            lines.push(Line::default());
        }
        if inner.height >= 10 {
            lines.push(Line::default());
        }
        let enter_label = if field == Field::Password {
            "enviar"
        } else {
            "seguir"
        };
        let hints = [("Tab", "campo"), ("Enter", enter_label), ("Esc", "cerrar")];
        lines.push(fit_hints(&hints, inner.width, palette));
    }

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_slots(
    frame: &mut Frame<'_>,
    window: Rect,
    snapshot: &Snapshot,
    selected: usize,
    error: Option<Error>,
    palette: &Palette,
) {
    let width = window.width.min(41);
    let height = window.height.min(12);
    let area = window.centered(Length(width), Length(height));

    let mut block = panel("Franjas · Madrid", palette.focus, palette.focus).padding(Padding::ZERO);
    if error.is_some() {
        let problem = Line::styled(" No se pudo guardar ", palette.error);
        block = block.title_bottom(problem.centered());
    }
    let inner = block.inner(area);
    let selected = selected.min(HOURS.len() - 1);
    let show_hints = inner.height >= 10;
    let visible = if show_hints {
        HOURS.len()
    } else {
        usize::from(inner.height).min(HOURS.len())
    };
    let offset = if selected >= visible {
        selected + 1 - visible
    } else {
        0
    };

    let mut lines = Vec::new();
    for (index, hour) in HOURS.iter().enumerate().skip(offset).take(visible) {
        let enabled = snapshot.settings.hours.contains(hour);
        let is_selected = index == selected;
        let dot = if enabled {
            Span::styled("● ", palette.slots)
        } else {
            label("○ ", palette)
        };
        let time = format!("{hour:02}:00");
        let (marker, name) = if is_selected {
            (" › ", bold(time, palette.focus))
        } else if enabled {
            ("   ", Span::styled(time, palette.text))
        } else {
            ("   ", label(time, palette))
        };
        lines.push(Line::from(vec![bold(marker, palette.focus), dot, name]));
    }
    if show_hints {
        lines.push(Line::default());
        let hints = [("↑↓", "mover"), ("Espacio", "cambiar"), ("m", "cerrar")];
        lines.push(fit_hints(&hints, inner.width, palette));
    }

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

struct Notice<'a> {
    title: &'a str,
    primary: &'a str,
    secondary: Option<&'a str>,
    border: Color,
    primary_color: Color,
}

fn draw_notice(frame: &mut Frame<'_>, window: Rect, notice: Notice<'_>, palette: &Palette) {
    let width = window.width.min(40);
    let height = window
        .height
        .min(if notice.secondary.is_some() { 6 } else { 5 });
    let area = window.centered(Length(width), Length(height));
    let block = panel(notice.title, notice.border, notice.border);
    let inner = block.inner(area);
    let inner_width = usize::from(inner.width);

    let mut lines = Vec::new();
    if inner.height >= 3 {
        lines.push(Line::default());
    }
    lines.push(Line::from(bold(
        clip_end(notice.primary, inner_width),
        notice.primary_color,
    )));
    if let Some(detail) = notice.secondary
        && usize::from(inner.height) > lines.len()
    {
        lines.push(Line::from(label(clip_end(detail, inner_width), palette)));
    }

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_recording(frame: &mut Frame<'_>, window: Rect, progress: Progress, palette: &Palette) {
    let width = window.width.min(44);
    let height = window.height.min(7);
    let area = window.centered(Length(width), Length(height));
    let block = panel("Registro en curso", palette.focus, palette.focus);
    let inner = block.inner(area);
    let inner_width = usize::from(inner.width);

    let mut lines = vec![Line::from(strong(
        clip_end(stage_label(progress.stage), inner_width),
        palette,
    ))];
    if progress.total > 0 {
        let counter = format!("{}/{}", progress.done, progress.total);
        lines.push(Line::from(vec![
            label("Progreso  ", palette),
            strong(counter, palette),
        ]));
        if inner.height >= 4 {
            lines.push(Line::default());
            lines.push(progress_bar(
                progress.done,
                progress.total,
                inner.width,
                palette,
            ));
        }
    } else {
        lines.push(Line::from(label("En progreso…", palette)));
    }

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_result(frame: &mut Frame<'_>, window: Rect, report: &Report, palette: &Palette) {
    let width = window.width.min(54);
    let height = window.height.min(13);
    let area = window.centered(Length(width), Length(height));
    let block = panel("Resultado", palette.focus, palette.focus);
    let inner = block.inner(area);
    let inner_width = usize::from(inner.width);

    let outcome = &report.outcome;
    let (badge, color) = result_badge(outcome.result, palette);
    let mut header_spans = vec![bold(badge, color)];
    if let Some(id) = outcome.registro_id {
        header_spans.push(label(format!("  #{id}"), palette));
    }
    let mut lines = vec![Line::from(header_spans)];

    if let Some(err) = outcome.error {
        lines.push(Line::styled(
            clip_end(err.message(), inner_width),
            palette.error,
        ));
    }

    let affected = affected_markets(&outcome.markets);
    if !affected.is_empty() {
        let text = format!("Afectados: {}", affected.join(", "));
        lines.push(Line::styled(clip_end(&text, inner_width), palette.warning));
    }

    let missing_receipt = missing_receipt(outcome);
    let warning_count = usize::from(missing_receipt)
        + usize::from(!report.state_saved)
        + usize::from(!report.logged);
    let space_for_markets = usize::from(inner.height).saturating_sub(lines.len() + warning_count);
    if space_for_markets >= 3 {
        if space_for_markets >= 5 {
            lines.push(Line::default());
        }
        for (name, stats) in MARKETS.into_iter().zip(outcome.markets) {
            lines.push(market_line(name, stats, inner_width, palette));
        }
    }

    if missing_receipt {
        lines.push(Line::styled(
            clip_end(MISSING_RECEIPT, inner_width),
            palette.warning,
        ));
    }
    if !report.state_saved {
        lines.push(Line::styled(
            clip_end("Aviso: estado local no guardado", inner_width),
            palette.warning,
        ));
    }
    if !report.logged {
        lines.push(Line::styled(
            clip_end("Aviso: registro de eventos no escrito", inner_width),
            palette.warning,
        ));
    }

    if usize::from(inner.height) > lines.len() {
        if usize::from(inner.height) > lines.len() + 1 {
            lines.push(Line::default());
        }
        lines.push(fit_hints(&[("Enter", "cerrar")], inner.width, palette));
    }

    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn footer_keys(view: &View<'_>, width: u16, palette: &Palette) -> Line<'static> {
    let hints: &[(&str, &str)] = match view.screen {
        Screen::Status if view.snapshot.session == Session::Stored => &[
            ("l", "sesión"),
            ("m", "franjas"),
            ("r", "registrar"),
            ("q", "salir"),
        ],
        Screen::Status => &[("l", "sesión"), ("m", "franjas"), ("q", "salir")],
        Screen::Login { .. } => &[("Tab", "campo"), ("Enter", "enviar"), ("Esc", "cerrar")],
        Screen::Slots { .. } => &[
            ("↑↓", "mover"),
            ("Espacio", "cambiar"),
            ("m", "cerrar"),
            ("q", "salir"),
        ],
        Screen::LoggingIn | Screen::Recording(_) => &[("q", "salir")],
        Screen::Stopping => &[],
        Screen::Result(_) => &[("Enter", "cerrar"), ("Esc", "cerrar"), ("q", "salir")],
    };
    fit_hints(hints, width, palette)
}

fn fit_hints(hints: &[(&str, &str)], width: u16, palette: &Palette) -> Line<'static> {
    if hints.is_empty() || width == 0 {
        return Line::default();
    }
    let mut candidates = vec![
        hint_line(hints, " ", palette),
        hint_line(hints, "", palette),
    ];
    if hints.len() >= 3 {
        let last = hints[hints.len() - 1];
        for prefix_len in (1..hints.len() - 1).rev() {
            let mut subset = hints[..prefix_len].to_vec();
            subset.push(last);
            candidates.push(hint_line(&subset, " ", palette));
            candidates.push(hint_line(&subset, "", palette));
        }
    }
    for count in (1..hints.len()).rev() {
        candidates.push(hint_line(&hints[..count], " ", palette));
    }
    candidates.push(hint_line(&[hints[hints.len() - 1]], "", palette));
    fitting(candidates, width)
}

fn hint_line(hints: &[(&str, &str)], gap: &'static str, palette: &Palette) -> Line<'static> {
    let items = hints.iter().map(|(key, action)| {
        vec![
            strong(format!(" {key}"), palette),
            label(format!(" {action} "), palette),
        ]
    });
    Line::from(items.collect::<Vec<_>>().join(&Span::raw(gap)))
}

fn panel(title: &str, border: Color, accent: Color) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title_top(Line::styled(
            format!(" {title} "),
            Style::new().fg(accent).bold(),
        ))
        .padding(Padding::horizontal(1))
}

fn kv_line(
    name: &'static str,
    value: Span<'static>,
    width: usize,
    palette: &Palette,
) -> Line<'static> {
    if width >= 22 {
        Line::from(vec![label(format!("{name:<16}"), palette), value])
    } else {
        Line::from(vec![label(format!("{name}: "), palette), value])
    }
}

fn market_line(
    name: &'static str,
    stats: MarketStats,
    width: usize,
    palette: &Palette,
) -> Line<'static> {
    let total_items = stats.priced.saturating_add(stats.missing);
    let eur = format_eur(stats.total_cents);
    let has_issue = stats.missing > 0 || stats.warnings > 0;
    let count_text = if stats.warnings > 0 {
        format!("{}/{total_items} ({} av.)", stats.priced, stats.warnings)
    } else {
        format!("{}/{total_items}", stats.priced)
    };
    let count_span = if has_issue {
        Span::styled(count_text.clone(), palette.warning)
    } else {
        Span::styled(count_text.clone(), palette.text)
    };
    let eur_span = if stats.total_cents.is_some() {
        strong(eur.clone(), palette)
    } else {
        label(eur.clone(), palette)
    };
    let left_len = 8 + display_width(&count_text);
    let right_len = display_width(&eur);
    let pad = width.saturating_sub(left_len + right_len).max(1);
    Line::from(vec![
        label(format!("{name:<8}"), palette),
        count_span,
        Span::raw(" ".repeat(pad)),
        eur_span,
    ])
}

fn progress_bar(done: u32, total: u32, width: u16, palette: &Palette) -> Line<'static> {
    let cells = usize::from(width);
    if cells == 0 || total == 0 {
        return Line::default();
    }
    let filled = ((u64::from(done.min(total)) * cells as u64) / u64::from(total)) as usize;
    let empty = cells.saturating_sub(filled);
    Line::from(vec![
        Span::styled("━".repeat(filled), palette.registro),
        Span::styled("─".repeat(empty), palette.muted),
    ])
}

fn session_span(session: Session, palette: &Palette) -> Span<'static> {
    let (text, color) = session_label(session, palette);
    bold(format!("● {text}"), color)
}

pub(crate) fn session_text(session: Session) -> &'static str {
    match session {
        Session::Missing => "Sin sesión",
        Session::Stored => "Sesión guardada",
        Session::Uncertain => "Renovación sin confirmar",
        Session::Expired => "Sesión caducada",
    }
}

pub(crate) fn service_text(state: ServiceState) -> &'static str {
    match state {
        ServiceState::Absent => "No instalado",
        ServiceState::Stopped => "Detenido",
        ServiceState::Running => "Activo",
        ServiceState::Unknown => "Desconocido",
    }
}

pub(crate) fn result_text(code: ResultCode) -> &'static str {
    match code {
        ResultCode::Saved => "Guardado",
        ResultCode::Partial => "Guardado parcial",
        ResultCode::Failed => "Fallido",
        ResultCode::Expired => "Sesión caducada",
        ResultCode::Cancelled => "Cancelado",
    }
}

fn session_label(session: Session, palette: &Palette) -> (&'static str, Color) {
    let color = match session {
        Session::Missing => palette.muted,
        Session::Stored => palette.success,
        Session::Uncertain => palette.warning,
        Session::Expired => palette.error,
    };
    (session_text(session), color)
}

fn service_badge(state: ServiceState, palette: &Palette) -> (&'static str, Color) {
    let color = match state {
        ServiceState::Absent => palette.muted,
        ServiceState::Stopped => palette.warning,
        ServiceState::Running => palette.success,
        ServiceState::Unknown => palette.error,
    };
    (service_text(state), color)
}

fn result_badge(code: ResultCode, palette: &Palette) -> (&'static str, Color) {
    let color = match code {
        ResultCode::Saved => palette.success,
        ResultCode::Partial | ResultCode::Cancelled => palette.warning,
        ResultCode::Failed | ResultCode::Expired => palette.error,
    };
    (result_text(code), color)
}

pub(crate) fn owner_text(owner: Owner) -> &'static str {
    match owner {
        Owner::Service => "servicio",
        Owner::RunOnce => "run-once",
        Owner::Tui => "otra TUI",
    }
}

fn busy_text(owner: Owner) -> &'static str {
    match owner {
        Owner::Service => "El servicio ya está registrando; espera a que termine",
        Owner::RunOnce | Owner::Tui => "Ya hay un registro en curso; espera a que termine",
    }
}

pub(crate) fn progress_suffix(done: u32, total: u32) -> String {
    if total > 0 {
        format!(" {done}/{total}")
    } else {
        String::new()
    }
}

pub(crate) fn stage_label(stage: Stage) -> &'static str {
    match stage {
        Stage::Session => "Verificando sesión",
        Stage::Items => "Cargando ítems",
        Stage::CsFloat => "Obteniendo precios de CSFloat",
        Stage::Buff => "Obteniendo precios de Buff",
        Stage::Steam => "Consultando precios de Steam",
        Stage::Saving => "Guardando registro",
    }
}

pub(crate) fn missing_receipt(outcome: &RunOutcome) -> bool {
    matches!(outcome.result, ResultCode::Saved | ResultCode::Partial)
        && outcome.registro_id.is_none()
}

pub(crate) fn affected_markets(markets: &[MarketStats; 3]) -> Vec<&'static str> {
    MARKETS
        .into_iter()
        .zip(markets)
        .filter(|(_, stats)| stats.missing > 0 || stats.warnings > 0)
        .map(|(name, _)| name)
        .collect()
}

fn next_slot_text(snapshot: &Snapshot) -> String {
    if snapshot.settings.hours.is_empty() {
        "Sin franjas".to_string()
    } else {
        snapshot
            .next
            .map_or_else(|| UNKNOWN.to_string(), format_madrid)
    }
}

fn format_madrid(at: Timestamp) -> String {
    schedule::madrid(at).unwrap_or_else(|_| UNKNOWN.to_string())
}

pub(crate) fn format_eur(total_cents: Option<i64>) -> String {
    let Some(cents) = total_cents else {
        return UNKNOWN.to_string();
    };
    let negative = cents < 0;
    let abs = cents.unsigned_abs();
    let euros = grouped_thousands(abs / 100);
    let decimals = abs % 100;
    let sign = if negative { "-" } else { "" };
    format!("{sign}{euros},{decimals:02} €")
}

fn grouped_thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push('.');
        }
        text.push(digit);
    }
    text
}

fn display_width(text: &str) -> usize {
    Span::raw(text).width()
}

fn char_width(ch: char) -> usize {
    let mut buf = [0u8; 4];
    display_width(ch.encode_utf8(&mut buf))
}

fn clip_end(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    let limit = max_width - 1;
    for ch in text.chars() {
        let w = char_width(ch);
        if used + w > limit {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

fn clip_start(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let mut reversed = Vec::new();
    let mut used = 0usize;
    let limit = max_width - 1;
    for ch in text.chars().rev() {
        let w = char_width(ch);
        if used + w > limit {
            break;
        }
        reversed.push(ch);
        used += w;
    }
    let mut out = String::from("…");
    out.extend(reversed.into_iter().rev());
    out
}

fn fitting<'a>(candidates: impl IntoIterator<Item = Line<'a>>, width: u16) -> Line<'a> {
    candidates
        .into_iter()
        .find(|line| line.width() <= usize::from(width))
        .unwrap_or_default()
}

fn label(text: impl Into<Cow<'static, str>>, palette: &Palette) -> Span<'static> {
    Span::styled(text, palette.muted)
}

fn strong(text: String, palette: &Palette) -> Span<'static> {
    bold(text, palette.text)
}

fn bold(text: impl Into<Cow<'static, str>>, color: Color) -> Span<'static> {
    Span::styled(text, Style::new().fg(color).bold())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_control_and_bidi_characters() {
        let hostile = "https://a.test/\x1b[31m\x07\x7f\u{0085}\u{2028}\u{202E}ok\u{2066}!";
        assert_eq!(sanitize_text(hostile), "https://a.test/[31mok!");
    }

    #[test]
    fn clips_unicode_by_display_width() {
        assert_eq!(clip_end("Sesión guardada", 6), "Sesió…");
        assert_eq!(clip_start("https://shapi.jagoba.dev", 10), "…agoba.dev");
        assert_eq!(clip_end("你好世界", 5), "你好…");
        assert_eq!(clip_start("你好世界", 5), "…世界");
        assert_eq!(clip_end("abc", 0), "");
        assert_eq!(clip_end("abc", 1), "…");
    }

    #[test]
    fn formats_eur_cents_in_spanish() {
        assert_eq!(format_eur(None), "–");
        assert_eq!(format_eur(Some(0)), "0,00 €");
        assert_eq!(format_eur(Some(5)), "0,05 €");
        assert_eq!(format_eur(Some(1350)), "13,50 €");
        assert_eq!(format_eur(Some(123456)), "1.234,56 €");
        assert_eq!(format_eur(Some(-50)), "-0,50 €");
    }
}
