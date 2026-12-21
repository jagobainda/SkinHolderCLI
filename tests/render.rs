use jiff::Timestamp;
use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier},
};
use skinholder_cli::{
    config::{Error, HOURS, Session, Settings},
    palette::{ColorMode, Palette},
    registro::{MarketStats, Owner, Progress, Report, ResultCode, RunOutcome, Running, Stage},
    schedule,
    service::{ServiceState, Snapshot},
    ui::{self, Field, Screen, View},
};

const FULL_SIZES: [(u16, u16); 3] = [(100, 50), (80, 24), (50, 60)];
const COMPACT_SIZES: [(u16, u16); 2] = [(30, 8), (26, 6)];
const TOO_SMALL_SIZES: [(u16, u16); 4] = [(25, 40), (100, 5), (20, 5), (1, 1)];

fn sample_timestamp() -> Timestamp {
    Timestamp::from_second(1_797_847_200).unwrap()
}

fn base_snapshot() -> Snapshot {
    Snapshot {
        settings: Settings {
            api_url: "https://shapi.jagoba.dev".to_string(),
            hours: vec![1, 10, 22],
        },
        session: Session::Stored,
        last: Some(sample_outcome(ResultCode::Saved)),
        next: Some(sample_timestamp()),
        service: ServiceState::Running,
        running: None,
    }
}

fn running_snapshot(owner: Owner, steam_stopped: bool) -> Snapshot {
    Snapshot {
        running: Some(Running {
            owner,
            stage: Stage::Steam,
            done: 3,
            total: 28,
            started_at: sample_timestamp(),
            steam_stopped,
        }),
        ..base_snapshot()
    }
}

fn sample_outcome(result: ResultCode) -> RunOutcome {
    let ts = sample_timestamp();
    let (last_saved_at, registro_id, error, markets) = match result {
        ResultCode::Saved => (
            Some(ts),
            Some(42),
            None,
            [
                MarketStats {
                    priced: 10,
                    missing: 0,
                    warnings: 0,
                    total_cents: Some(12345),
                },
                MarketStats {
                    priced: 10,
                    missing: 0,
                    warnings: 0,
                    total_cents: Some(9850),
                },
                MarketStats {
                    priced: 10,
                    missing: 0,
                    warnings: 0,
                    total_cents: Some(10100),
                },
            ],
        ),
        ResultCode::Partial => (
            Some(ts),
            Some(43),
            None,
            [
                MarketStats {
                    priced: 8,
                    missing: 2,
                    warnings: 1,
                    total_cents: Some(8500),
                },
                MarketStats {
                    priced: 10,
                    missing: 0,
                    warnings: 0,
                    total_cents: Some(9000),
                },
                MarketStats {
                    priced: 0,
                    missing: 10,
                    warnings: 1,
                    total_cents: None,
                },
            ],
        ),
        ResultCode::Failed => (
            None,
            None,
            Some(Error::Network),
            [MarketStats {
                priced: 0,
                missing: 0,
                warnings: 0,
                total_cents: None,
            }; 3],
        ),
        ResultCode::Expired => (
            None,
            None,
            Some(Error::Expired),
            [MarketStats {
                priced: 0,
                missing: 0,
                warnings: 0,
                total_cents: None,
            }; 3],
        ),
        ResultCode::Cancelled => (
            None,
            None,
            Some(Error::Cancelled),
            [MarketStats {
                priced: 0,
                missing: 0,
                warnings: 0,
                total_cents: None,
            }; 3],
        ),
    };
    RunOutcome {
        finished_at: ts,
        last_saved_at,
        result,
        registro_id,
        markets,
        error,
    }
}

fn render(view: &View<'_>, (width, height): (u16, u16)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::draw(frame, view)).unwrap();
    terminal.backend().buffer().clone()
}

fn rows(buffer: &Buffer) -> Vec<String> {
    buffer
        .content
        .chunks(usize::from(buffer.area.width))
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect()
}

fn text(buffer: &Buffer) -> String {
    rows(buffer).join("\n")
}

fn boxes(buffer: &Buffer) -> Vec<Rect> {
    let symbol = |x, y| buffer[(x, y)].symbol();
    buffer
        .area
        .positions()
        .filter(|pos| symbol(pos.x, pos.y) == "╭")
        .map(|pos| {
            let right = (pos.x..buffer.area.width)
                .find(|x| symbol(*x, pos.y) == "╮")
                .unwrap();
            let bottom = (pos.y..buffer.area.height)
                .find(|y| symbol(pos.x, *y) == "╰")
                .unwrap();
            assert_eq!(symbol(right, bottom), "╯");
            Rect::new(pos.x, pos.y, right - pos.x + 1, bottom - pos.y + 1)
        })
        .collect()
}

fn assert_contains(content: &str, expected: &[&str], context: &str) {
    for needle in expected {
        assert!(
            content.contains(needle),
            "{context}: missing {needle:?} in\n{content}"
        );
    }
}

#[test]
fn responsive_layouts_match_geometry_rules() {
    let snapshot = base_snapshot();
    let view = View {
        snapshot: &snapshot,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };

    let square = boxes(&render(&view, (100, 50)));
    assert_eq!(square.len(), 4);
    let [_header, registro, franjas, servicio] = square[..] else {
        panic!("expected 4 boxes");
    };
    assert_eq!(registro.width, 100);
    assert_eq!(franjas.y, servicio.y);
    assert!(franjas.x < servicio.x);

    let wide = boxes(&render(&view, (80, 24)));
    assert_eq!(wide.len(), 4);
    let [_header, registro, franjas, servicio] = wide[..] else {
        panic!("expected 4 boxes");
    };
    assert_eq!(registro.y, franjas.y);
    assert!(registro.x < franjas.x);
    assert_eq!(franjas.x, servicio.x);
    assert!(franjas.y < servicio.y);

    let tall = boxes(&render(&view, (50, 60)));
    assert_eq!(tall.len(), 4);
    let [_header, registro, franjas, servicio] = tall[..] else {
        panic!("expected 4 boxes");
    };
    assert_eq!(registro.x, franjas.x);
    assert_eq!(franjas.x, servicio.x);
    assert!(registro.y < franjas.y && franjas.y < servicio.y);

    for size in COMPACT_SIZES {
        let compact = boxes(&render(&view, size));
        assert_eq!(compact.len(), 1, "{size:?}");
    }
}

#[test]
fn too_small_terminal_shows_notice_for_every_screen() {
    let snapshot = base_snapshot();
    let report = Report {
        outcome: sample_outcome(ResultCode::Saved),
        state_saved: true,
        logged: true,
    };
    let screens = [
        Screen::Status,
        Screen::Login {
            url: "https://shapi.jagoba.dev",
            username: "user",
            masked_len: 8,
            field: Field::Password,
        },
        Screen::Slots { selected: 2 },
        Screen::LoggingIn,
        Screen::Stopping,
        Screen::Recording(Progress {
            stage: Stage::Steam,
            done: 1,
            total: 5,
        }),
        Screen::Result(&report),
    ];

    for size in TOO_SMALL_SIZES {
        for screen in &screens {
            let view = View {
                snapshot: &snapshot,
                screen: match screen {
                    Screen::Status => Screen::Status,
                    Screen::Login {
                        url,
                        username,
                        masked_len,
                        field,
                    } => Screen::Login {
                        url,
                        username,
                        masked_len: *masked_len,
                        field: *field,
                    },
                    Screen::Slots { selected } => Screen::Slots {
                        selected: *selected,
                    },
                    Screen::LoggingIn => Screen::LoggingIn,
                    Screen::Stopping => Screen::Stopping,
                    Screen::Recording(p) => Screen::Recording(*p),
                    Screen::Result(r) => Screen::Result(r),
                },
                error: None,
                colors: ColorMode::TrueColor,
            };
            let words = text(&render(&view, size))
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if size.0 >= 10 && size.1 >= 3 {
                assert!(
                    words.contains("Terminal demasiado pequeño"),
                    "{size:?}: {words}"
                );
            }
        }
    }
}

#[test]
fn status_renders_every_session_and_service_state_and_shortcut_gating() {
    for (session, expected_session, expects_r) in [
        (Session::Missing, "Sin sesión", false),
        (Session::Stored, "Sesión guardada", true),
        (Session::Uncertain, "Renovación sin confirmar", false),
        (Session::Expired, "Sesión caducada", false),
    ] {
        for (service, expected_service) in [
            (ServiceState::Absent, "No instalado"),
            (ServiceState::Stopped, "Detenido"),
            (ServiceState::Running, "Activo"),
            (ServiceState::Unknown, "Desconocido"),
        ] {
            let mut snapshot = base_snapshot();
            snapshot.session = session;
            snapshot.service = service;
            let view = View {
                snapshot: &snapshot,
                screen: Screen::Status,
                error: None,
                colors: ColorMode::TrueColor,
            };

            for size in FULL_SIZES {
                let rendered = text(&render(&view, size));
                let ctx = format!("{session:?} {service:?} {size:?}");
                assert_contains(
                    &rendered,
                    &[
                        "skinholder-cli",
                        expected_session,
                        expected_service,
                        "Registro",
                        "Franjas",
                        "Servicio",
                        "l sesión",
                        "m franjas",
                        "q salir",
                    ],
                    &ctx,
                );
                assert_eq!(rendered.contains("r registrar"), expects_r, "{ctx}");
            }

            let compact = text(&render(&view, (30, 8)));
            assert_contains(&compact, &[expected_session, expected_service], "30x8");
        }
    }
}

#[test]
fn status_renders_zero_and_eight_slots_and_next_time_even_when_stopped() {
    let expected_next = schedule::madrid(sample_timestamp()).unwrap_or_else(|_| "–".to_string());

    let mut zero = base_snapshot();
    zero.settings.hours = Vec::new();
    zero.next = None;
    zero.service = ServiceState::Stopped;
    let zero_view = View {
        snapshot: &zero,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };
    for size in FULL_SIZES.into_iter().chain(COMPACT_SIZES) {
        let rendered = text(&render(&zero_view, size));
        assert_contains(&rendered, &["Sin franjas"], &format!("zero {size:?}"));
        if FULL_SIZES.contains(&size) {
            assert_contains(&rendered, &["0/8"], &format!("zero {size:?}"));
        }
    }

    let mut all = base_snapshot();
    all.settings.hours = HOURS.to_vec();
    all.service = ServiceState::Stopped;
    let all_view = View {
        snapshot: &all,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };
    for size in FULL_SIZES {
        let rendered = text(&render(&all_view, size));
        assert_contains(
            &rendered,
            &["8/8", &expected_next, "Detenido", "● 01:00", "● 22:00"],
            &format!("all {size:?}"),
        );
    }
}

#[test]
fn login_masks_password_and_sanitizes_untrusted_text() {
    let secret = "SuperSecretClave99!";
    let mut snapshot = base_snapshot();
    snapshot.settings.api_url = "https://shapi.jagoba.dev/\x1b[31m\u{202E}bad".to_string();

    for field in [Field::Url, Field::Username, Field::Password] {
        let view = View {
            snapshot: &snapshot,
            screen: Screen::Login {
                url: "https://shapi.jagoba.dev/\x1b[31m\u{202E}",
                username: "ana\x07\u{2066}",
                masked_len: secret.chars().count(),
                field,
            },
            error: Some(Error::Credentials),
            colors: ColorMode::TrueColor,
        };

        for size in FULL_SIZES.into_iter().chain(COMPACT_SIZES) {
            let rendered = text(&render(&view, size));
            let ctx = format!("{field:?} {size:?}");
            assert_contains(&rendered, &["Iniciar sesión", "•••"], &ctx);
            assert!(!rendered.contains(secret), "{ctx}: secret leaked");
            assert!(!rendered.contains("SuperSecret"), "{ctx}: secret leaked");
            assert!(!rendered.contains('\x1b'), "{ctx}: ESC leaked");
            assert!(!rendered.contains('\x07'), "{ctx}: BEL leaked");
            assert!(!rendered.contains('\u{202E}'), "{ctx}: RLO leaked");
            assert!(!rendered.contains('\u{2066}'), "{ctx}: LRI leaked");
        }
    }
}

#[test]
fn slots_overlay_scrolls_to_keep_selection_visible_and_shows_save_error() {
    let mut snapshot = base_snapshot();
    snapshot.settings.hours = vec![1, 22];

    for (selected, hour) in HOURS.iter().enumerate() {
        let hour_text = format!("{hour:02}:00");
        let view = View {
            snapshot: &snapshot,
            screen: Screen::Slots { selected },
            error: Some(Error::Storage),
            colors: ColorMode::TrueColor,
        };

        for size in FULL_SIZES.into_iter().chain(COMPACT_SIZES) {
            let rendered = text(&render(&view, size));
            let ctx = format!("selected={selected} {size:?}");
            assert_contains(
                &rendered,
                &["Franjas · Madrid", "No se pudo guardar", "›", &hour_text],
                &ctx,
            );
        }
    }
}

#[test]
fn recording_logging_in_and_stopping_overlays_render_cleanly() {
    let snapshot = base_snapshot();

    for (stage, label) in [
        (Stage::Session, "Verificando sesión"),
        (Stage::Items, "Cargando ítems"),
        (Stage::CsFloat, "Obteniendo precios de CSFloat"),
        (Stage::Buff, "Obteniendo precios de Buff"),
        (Stage::Steam, "Consultando precios de Steam"),
        (Stage::Saving, "Guardando registro"),
    ] {
        let det = View {
            snapshot: &snapshot,
            screen: Screen::Recording(Progress {
                stage,
                done: 4,
                total: 12,
            }),
            error: None,
            colors: ColorMode::TrueColor,
        };
        let rendered = text(&render(&det, (100, 50)));
        assert_contains(&rendered, &["Registro en curso", label, "4/12"], label);

        let indet = View {
            snapshot: &snapshot,
            screen: Screen::Recording(Progress {
                stage,
                done: 0,
                total: 0,
            }),
            error: None,
            colors: ColorMode::TrueColor,
        };
        let rendered = text(&render(&indet, (80, 24)));
        assert_contains(&rendered, &["Registro en curso", "En progreso…"], label);
        assert!(!rendered.contains("0/0"), "{label}: unexpected 0/0");
    }

    let logging_in = View {
        snapshot: &snapshot,
        screen: Screen::LoggingIn,
        error: None,
        colors: ColorMode::TrueColor,
    };
    assert_contains(
        &text(&render(&logging_in, (80, 24))),
        &["Iniciando sesión…"],
        "logging in",
    );

    let stopping = View {
        snapshot: &snapshot,
        screen: Screen::Stopping,
        error: None,
        colors: ColorMode::TrueColor,
    };
    assert_contains(
        &text(&render(&stopping, (80, 24))),
        &["Saliendo…"],
        "stopping",
    );
}

#[test]
fn result_overlay_renders_all_outcomes_totals_and_write_warnings() {
    let snapshot = base_snapshot();
    for (code, expected) in [
        (ResultCode::Saved, "Guardado"),
        (ResultCode::Partial, "Guardado parcial"),
        (ResultCode::Failed, "Fallido"),
        (ResultCode::Expired, "Sesión caducada"),
        (ResultCode::Cancelled, "Cancelado"),
    ] {
        let report = Report {
            outcome: sample_outcome(code),
            state_saved: false,
            logged: false,
        };
        let view = View {
            snapshot: &snapshot,
            screen: Screen::Result(&report),
            error: None,
            colors: ColorMode::TrueColor,
        };

        let rendered = text(&render(&view, (100, 50)));
        assert_contains(
            &rendered,
            &[
                "Resultado",
                expected,
                "Steam",
                "CSFloat",
                "Buff",
                "Aviso: estado local no guardado",
                "Aviso: registro de eventos no escrito",
            ],
            expected,
        );
        if code == ResultCode::Saved {
            assert_contains(&rendered, &["123,45 €", "98,50 €", "101,00 €"], "saved eur");
        }
        if code == ResultCode::Partial {
            assert_contains(
                &rendered,
                &["Afectados: Steam, Buff", "85,00 €", "–"],
                "partial",
            );
        }
        if code == ResultCode::Failed {
            assert_contains(&rendered, &[Error::Network.message()], "failed error");
        }
    }
}

#[test]
fn result_overlay_warns_about_a_missing_receipt_with_the_other_warnings() {
    let snapshot = base_snapshot();
    let report = Report {
        outcome: RunOutcome {
            registro_id: None,
            ..sample_outcome(ResultCode::Saved)
        },
        state_saved: false,
        logged: false,
    };
    let view = View {
        snapshot: &snapshot,
        screen: Screen::Result(&report),
        error: None,
        colors: ColorMode::TrueColor,
    };

    assert_contains(
        &text(&render(&view, (100, 50))),
        &[
            "Guardado",
            "Aviso: registro creado sin recibo de la API",
            "Aviso: estado local no guardado",
            "Aviso: registro de eventos no escrito",
        ],
        "missing receipt",
    );
}

#[test]
fn narrow_header_shortens_url_first_without_dropping_session() {
    let mut snapshot = base_snapshot();
    snapshot.session = Session::Uncertain;
    snapshot.settings.api_url =
        "https://very-long-subdomain.example.invalid/custom/prefix/v1/api".to_string();
    let view = View {
        snapshot: &snapshot,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };

    let top_rows = rows(&render(&view, (50, 24)));
    assert!(top_rows[1].contains("● Renovación sin confirmar"));
    assert!(top_rows[1].contains("https://"));
    assert!(top_rows[1].contains('…'));
}

#[test]
fn monochrome_uses_reset_color_and_preserves_symbols_and_bold() {
    let snapshot = base_snapshot();
    let report = Report {
        outcome: sample_outcome(ResultCode::Partial),
        state_saved: false,
        logged: true,
    };

    for screen in [
        Screen::Status,
        Screen::Slots { selected: 1 },
        Screen::Login {
            url: "https://shapi.jagoba.dev",
            username: "user",
            masked_len: 5,
            field: Field::Username,
        },
        Screen::Result(&report),
    ] {
        let view = View {
            snapshot: &snapshot,
            screen,
            error: Some(Error::Network),
            colors: ColorMode::Monochrome,
        };
        let buffer = render(&view, (100, 50));
        for cell in &buffer.content {
            assert_eq!(cell.fg, Color::Reset);
            assert_eq!(cell.bg, Color::Reset);
        }
        assert!(
            buffer
                .content
                .iter()
                .any(|cell| cell.modifier.contains(Modifier::BOLD))
        );
        let rendered = text(&buffer);
        assert!(rendered.contains('●'));
    }
}

#[test]
fn error_color_only_appears_for_errors_and_panels_use_distinct_accents() {
    let palette = Palette::new(ColorMode::TrueColor);
    let snapshot = base_snapshot();
    let ok_view = View {
        snapshot: &snapshot,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };
    let buffer = render(&ok_view, (100, 50));
    assert!(buffer.content.iter().all(|cell| cell.fg != palette.error));
    assert!(
        buffer
            .content
            .iter()
            .any(|cell| cell.fg == palette.registro)
    );
    assert!(buffer.content.iter().any(|cell| cell.fg == palette.slots));
    assert!(buffer.content.iter().any(|cell| cell.fg == palette.service));

    let err_view = View {
        snapshot: &snapshot,
        screen: Screen::Status,
        error: Some(Error::Api),
        colors: ColorMode::TrueColor,
    };
    let err_buffer = render(&err_view, (100, 50));
    assert_eq!(err_buffer[(0, 0)].fg, palette.error);
    assert!(text(&err_buffer).contains(Error::Api.message()));
}

#[test]
fn no_size_panics_across_screens() {
    let snapshot = base_snapshot();
    let report = Report {
        outcome: sample_outcome(ResultCode::Partial),
        state_saved: false,
        logged: false,
    };

    for width in [1, 5, 25, 26, 30, 49, 50, 80, 100, 160] {
        for height in [1, 5, 6, 8, 12, 23, 24, 50, 60] {
            for screen in [
                Screen::Status,
                Screen::Login {
                    url: "https://shapi.jagoba.dev",
                    username: "usuario_largo_de_prueba",
                    masked_len: 32,
                    field: Field::Password,
                },
                Screen::Slots { selected: 7 },
                Screen::LoggingIn,
                Screen::Stopping,
                Screen::Recording(Progress {
                    stage: Stage::Steam,
                    done: 5,
                    total: 20,
                }),
                Screen::Result(&report),
            ] {
                let view = View {
                    snapshot: &snapshot,
                    screen,
                    error: Some(Error::RateLimited),
                    colors: ColorMode::Ansi256,
                };
                let _ = render(&view, (width, height));
            }
        }
    }
}

#[test]
fn foreign_recording_shows_owner_stage_and_cutoff_at_every_size() {
    for steam_stopped in [false, true] {
        let snapshot = running_snapshot(Owner::Service, steam_stopped);
        for colors in [ColorMode::TrueColor, ColorMode::Monochrome] {
            let view = View {
                snapshot: &snapshot,
                screen: Screen::Status,
                error: None,
                colors,
            };

            for size in FULL_SIZES {
                let buffer = render(&view, size);
                let rendered = text(&buffer);
                let ctx = format!("stopped={steam_stopped} {colors:?} {size:?}");
                assert_eq!(boxes(&buffer).len(), 4, "{ctx}");
                assert_contains(
                    &rendered,
                    &[
                        "Registro en curso (servicio)",
                        "Consultando precios de Steam 3/28",
                        "Guardado",
                        "Último intento",
                        "r registrar",
                    ],
                    &ctx,
                );
                assert_eq!(
                    rendered.contains("Steam cortado (429)"),
                    steam_stopped,
                    "{ctx}"
                );
            }

            for size in COMPACT_SIZES {
                let buffer = render(&view, size);
                let rendered = text(&buffer);
                let ctx = format!("stopped={steam_stopped} {colors:?} {size:?}");
                assert_eq!(boxes(&buffer).len(), 1, "{ctx}");
                assert_contains(&rendered, &["Registro en curso", "3/28"], &ctx);
                assert_eq!(
                    rendered.contains("Steam cortado (429)"),
                    steam_stopped,
                    "{ctx}"
                );
            }

            if colors == ColorMode::Monochrome {
                for size in FULL_SIZES.into_iter().chain(COMPACT_SIZES) {
                    let buffer = render(&view, size);
                    assert!(buffer.content.iter().all(|cell| cell.fg == Color::Reset));
                    assert!(buffer.content.iter().all(|cell| cell.bg == Color::Reset));
                }
            }
        }
    }
}

#[test]
fn foreign_recording_names_every_owner() {
    for (owner, expected) in [
        (Owner::Service, "Registro en curso (servicio)"),
        (Owner::RunOnce, "Registro en curso (run-once)"),
        (Owner::Tui, "Registro en curso (otra TUI)"),
    ] {
        let snapshot = running_snapshot(owner, false);
        let view = View {
            snapshot: &snapshot,
            screen: Screen::Status,
            error: None,
            colors: ColorMode::TrueColor,
        };

        assert_contains(&text(&render(&view, (100, 50))), &[expected], expected);
    }
}

#[test]
fn foreign_recording_hides_the_record_hint() {
    let mut snapshot = running_snapshot(Owner::RunOnce, false);
    snapshot.last = None;
    let view = View {
        snapshot: &snapshot,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };

    let rendered = text(&render(&view, (100, 50)));
    assert_contains(&rendered, &["Registro en curso (run-once)"], "running");
    assert!(!rendered.contains("Pulsa r"), "{rendered}");

    let idle = Snapshot {
        running: None,
        ..snapshot.clone()
    };
    let view = View {
        snapshot: &idle,
        screen: Screen::Status,
        error: None,
        colors: ColorMode::TrueColor,
    };
    assert_contains(&text(&render(&view, (100, 50))), &["Pulsa r"], "idle");
}

#[test]
fn busy_record_key_explains_who_is_recording() {
    let service_message = "El servicio ya está registrando; espera a que termine";
    let other_message = "Ya hay un registro en curso; espera a que termine";
    for (snapshot, expected) in [
        (running_snapshot(Owner::Service, false), service_message),
        (running_snapshot(Owner::RunOnce, false), other_message),
        (running_snapshot(Owner::Tui, true), other_message),
        (base_snapshot(), Error::Busy.message()),
    ] {
        let view = View {
            snapshot: &snapshot,
            screen: Screen::Status,
            error: Some(Error::Busy),
            colors: ColorMode::TrueColor,
        };

        for size in [(100, 50), (80, 24)] {
            assert_contains(&text(&render(&view, size)), &[expected], expected);
        }
        let prefix = expected.chars().take(14).collect::<String>();
        for size in [(50, 60), (30, 8)] {
            let rendered = text(&render(&view, size));
            assert_contains(&rendered, &[&prefix], &format!("{expected} {size:?}"));
        }
    }

    let generic = base_snapshot();
    let view = View {
        snapshot: &generic,
        screen: Screen::Status,
        error: Some(Error::Busy),
        colors: ColorMode::TrueColor,
    };
    let rendered = text(&render(&view, (100, 50)));
    assert!(!rendered.contains(service_message));
    assert!(!rendered.contains(other_message));
}

#[test]
fn foreign_recording_never_panics_at_any_size() {
    let snapshot = running_snapshot(Owner::Service, true);
    for width in [1, 5, 25, 26, 30, 49, 50, 80, 100, 160] {
        for height in [1, 5, 6, 8, 12, 23, 24, 50, 60] {
            let view = View {
                snapshot: &snapshot,
                screen: Screen::Status,
                error: Some(Error::Busy),
                colors: ColorMode::Ansi256,
            };
            let _ = render(&view, (width, height));
        }
    }
}
