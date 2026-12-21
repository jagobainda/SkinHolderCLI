use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::TcpListener,
    process::Command,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use skinholder_cli::{
    api,
    config::{self, Error, Paths, Session},
    registro::{self, Owner, Progress, ResultCode, Stage},
    stop::Stop,
};

#[path = "fixtures/http.rs"]
mod http;
#[path = "fixtures/profile.rs"]
mod profile;

use http::{Request, Server, reply};
use profile::Profile;

fn token_response(access: &str, refresh: &str) -> String {
    json!({ "accessToken": access, "refreshToken": refresh }).to_string()
}

fn token_file(paths: &Paths) -> Value {
    serde_json::from_slice(&fs::read(paths.state.join("token.json")).unwrap()).unwrap()
}

fn login(paths: &Paths, base: &str) {
    api::login(paths, base, " name ", " keep spaces ").unwrap();
}

#[test]
fn login_preserves_hours_and_stores_only_the_bound_refresh_token() {
    let profile = Profile::new();
    config::save_hours(&profile.paths, &[22, 4]).unwrap();
    let server = Server::start(|request| {
        assert_eq!(request.line, "POST /nested/auth/login HTTP/1.1");
        assert_eq!(request.header("authorization"), None);
        assert_eq!(
            request.header("content-type"),
            Some("application/json; charset=utf-8")
        );
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body["username"], "name");
        assert_eq!(body["password"], " keep spaces ");
        assert_eq!(body["client"], "cli");
        assert!(body.get("deviceName").is_some());
        if let Some(name) = body["deviceName"].as_str() {
            assert!((1..=100).contains(&name.encode_utf16().count()));
        }
        Some(reply(200, &token_response("memory-only", "stored")))
    });

    login(&profile.paths, &format!("{}/nested///", server.base));

    let saved_base = format!("{}/nested", server.base);
    assert_eq!(config::load(&profile.paths).unwrap().api_url, saved_base);
    assert_eq!(config::load(&profile.paths).unwrap().hours, [4, 22]);
    assert_eq!(
        token_file(&profile.paths),
        json!({"api_url":saved_base,"refresh_token":"stored","pending":false})
    );
    assert_eq!(config::session(&profile.paths), Ok(Session::Stored));
    assert_eq!(registro::last(&profile.paths), Ok(None));
    assert_eq!(server.request_count(), 1);
}

#[test]
fn rejected_login_and_redirect_leave_storage_untouched() {
    let profile = Profile::new();
    let destination = Server::start(|_| panic!("login redirect forwarded"));
    let target = destination.base.clone();
    let server = Server::start(move |request| match request.line.as_str() {
        "POST /auth/login HTTP/1.1" => Some(reply(200, &token_response("access", "original"))),
        "POST /rejected/auth/login HTTP/1.1" => Some(reply(401, "\x1b[2Jhostile remote content")),
        "POST /redirect/auth/login HTTP/1.1" => Some(format!(
            "HTTP/1.1 307 Reply\r\nLocation: {target}/capture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )),
        _ => panic!("unexpected request"),
    });
    login(&profile.paths, &server.base);
    let original = token_file(&profile.paths);

    for (segment, expected) in [("rejected", Error::Credentials), ("redirect", Error::Api)] {
        assert_eq!(
            api::login(
                &profile.paths,
                &format!("{}/{segment}", server.base),
                "name",
                "password"
            ),
            Err(expected)
        );
        assert_eq!(token_file(&profile.paths), original);
        assert_eq!(config::load(&profile.paths).unwrap().api_url, server.base);
    }

    assert_eq!(server.request_count(), 3);
    assert_eq!(destination.request_count(), 0);
}

#[test]
fn only_https_or_literal_loopback_can_receive_credentials() {
    let profile = Profile::new();
    for base in [
        "http://localhost:82",
        "http://127.0.0.2:82",
        "http://127.1:82",
        "http://[0:0:0:0:0:0:0:1]:82",
        "http://127.0.0.1.evil.invalid",
        "http://127.0.0.1:",
        "http://127.0.0.1:65536",
        "http://127.0.0.1:0",
        "http://127.0.0.1@127.0.0.1",
        "https://[invalid]",
        "https://example.invalid/path?query",
        "https://example.invalid/path#fragment",
        "https://example.invalid\\path",
        "https://example.invalid/\u{202e}",
        "https://example.invalid/path\u{009b}",
        "https://example.invalid/ ",
        "//example.invalid",
        "https:///path",
        "ftp://example.invalid",
    ] {
        assert_eq!(
            api::login(&profile.paths, base, "name", "password"),
            Err(Error::InvalidUrl),
            "{base:?}"
        );
    }
    let held = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    assert_eq!(
        api::login(&profile.paths, &format!("http://[::1]:{port}"), "", ""),
        Err(Error::Credentials)
    );
}

#[test]
fn refresh_marks_pending_before_http_and_keeps_ambiguous_rotations() {
    for (status, body, expected, final_session) in [
        (None, "", Error::Uncertain, Session::Uncertain),
        (Some(500), "{}", Error::Uncertain, Session::Uncertain),
        (Some(200), "{}", Error::Uncertain, Session::Uncertain),
        (Some(429), "{}", Error::RateLimited, Session::Stored),
        (Some(401), "{}", Error::Expired, Session::Expired),
        (Some(400), "{}", Error::Expired, Session::Expired),
    ] {
        let profile = Profile::new();
        let paths = profile.paths.clone();
        let server = Server::start(move |request| match request.line.as_str() {
            "POST /auth/login HTTP/1.1" => {
                Some(reply(200, &token_response("initial", "refresh-0")))
            }
            "POST /auth/refresh HTTP/1.1" => {
                assert_eq!(config::session(&paths), Err(Error::Busy));
                assert_eq!(token_file(&paths)["pending"], true);
                assert_eq!(request.header("authorization"), None);
                assert_eq!(
                    serde_json::from_slice::<Value>(&request.body).unwrap(),
                    json!({"refreshToken":"refresh-0"})
                );
                status.map(|status| reply(status, body))
            }
            _ => panic!("renewal failure must stop the run"),
        });
        login(&profile.paths, &server.base);

        let first =
            registro::run_once(&profile.paths, &Stop::default(), Owner::RunOnce, &|_| {}).unwrap();
        assert_eq!(first.outcome.error, Some(expected));
        assert_eq!(
            first.outcome.result,
            if expected == Error::Expired {
                ResultCode::Expired
            } else {
                ResultCode::Failed
            }
        );
        assert_eq!(config::session(&profile.paths), Ok(final_session));
        let token = token_file(&profile.paths);
        assert_eq!(token["pending"], final_session == Session::Uncertain);
        if final_session == Session::Expired {
            assert!(token["refresh_token"].is_null());
        } else {
            assert_eq!(token["refresh_token"], "refresh-0");
        }
        if final_session != Session::Stored {
            assert_eq!(
                registro::run_once(&profile.paths, &Stop::default(), Owner::RunOnce, &|_| {}),
                Err(expected)
            );
        }
        assert_eq!(server.request_count(), 2);
    }
}

#[test]
fn refresh_to_a_closed_port_clears_pending_and_keeps_the_token() {
    let profile = Profile::new();
    let server = Server::start(|request| {
        assert_eq!(request.line, "POST /auth/login HTTP/1.1");
        Some(reply(200, &token_response("initial", "refresh-0")))
    });
    login(&profile.paths, &server.base);
    drop(server);

    let report =
        registro::run_once(&profile.paths, &Stop::default(), Owner::RunOnce, &|_| {}).unwrap();

    assert_eq!(report.outcome.result, ResultCode::Failed);
    assert_eq!(report.outcome.error, Some(Error::Network));
    assert_eq!(config::session(&profile.paths), Ok(Session::Stored));
    let token = token_file(&profile.paths);
    assert_eq!(token["pending"], false);
    assert_eq!(token["refresh_token"], "refresh-0");
}

#[test]
fn repeated_protected_401_expires_the_rotated_token_after_one_replay() {
    let profile = Profile::new();
    let paths = profile.paths.clone();
    let mut refreshes = 0;
    let mut gets = 0;
    let server = Server::start(move |request| match request.line.as_str() {
        "POST /auth/login HTTP/1.1" => Some(reply(200, &token_response("unused", "refresh-0"))),
        "POST /auth/refresh HTTP/1.1" => {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body["refreshToken"], format!("refresh-{refreshes}"));
            refreshes += 1;
            Some(reply(
                200,
                &token_response(
                    &format!("access-{refreshes}"),
                    &format!("refresh-{refreshes}"),
                ),
            ))
        }
        "GET /UserItems HTTP/1.1" => {
            gets += 1;
            assert_eq!(
                request.header("authorization"),
                Some(format!("Bearer access-{gets}").as_str())
            );
            let durable = token_file(&paths);
            assert_eq!(durable["refresh_token"], format!("refresh-{gets}"));
            assert_eq!(durable["pending"], false);
            Some(reply(401, "{}"))
        }
        _ => panic!("unexpected request"),
    });
    login(&profile.paths, &server.base);

    let report =
        registro::run_once(&profile.paths, &Stop::default(), Owner::RunOnce, &|_| {}).unwrap();

    assert_eq!(report.outcome.result, ResultCode::Expired);
    assert_eq!(report.outcome.error, Some(Error::Expired));
    assert_eq!(config::session(&profile.paths), Ok(Session::Expired));
    assert!(token_file(&profile.paths)["refresh_token"].is_null());
    assert_eq!(server.request_count(), 5);
}

#[test]
fn failed_token_replacement_leaves_the_original_token_pending() {
    let profile = Profile::new();
    let server = Server::start(|request| match request.line.as_str() {
        "POST /auth/login HTTP/1.1" => Some(reply(200, &token_response("initial", "refresh-0"))),
        "POST /auth/refresh HTTP/1.1" => {
            Some(reply(200, &token_response("new", &"r".repeat(64 * 1024))))
        }
        _ => panic!("access used before the rotated token was persisted"),
    });
    login(&profile.paths, &server.base);

    let report =
        registro::run_once(&profile.paths, &Stop::default(), Owner::RunOnce, &|_| {}).unwrap();

    assert_eq!(report.outcome.error, Some(Error::Uncertain));
    assert_eq!(config::session(&profile.paths), Ok(Session::Uncertain));
    let stored = token_file(&profile.paths);
    assert_eq!(stored["refresh_token"], "refresh-0");
    assert_eq!(stored["pending"], true);
    assert_eq!(server.request_count(), 2);
}

#[test]
fn cancellation_during_refresh_persists_rotation_before_finishing() {
    let profile = Profile::new();
    let stop = Stop::default();
    let shutdown = stop.clone();
    let server = Server::start(move |request| match request.line.as_str() {
        "POST /auth/login HTTP/1.1" => Some(reply(200, &token_response("initial", "refresh-0"))),
        "POST /auth/refresh HTTP/1.1" => {
            shutdown.request();
            Some(reply(200, &token_response("new", "refresh-1")))
        }
        _ => panic!("cancelled run made another request"),
    });
    login(&profile.paths, &server.base);

    let report = registro::run_once(&profile.paths, &stop, Owner::RunOnce, &|_| {}).unwrap();

    assert_eq!(report.outcome.result, ResultCode::Cancelled);
    assert_eq!(config::session(&profile.paths), Ok(Session::Stored));
    let stored = token_file(&profile.paths);
    assert_eq!(stored["refresh_token"], "refresh-1");
    assert_eq!(stored["pending"], false);
    assert_eq!(server.request_count(), 2);
}

#[test]
fn login_rejects_an_oversized_body_without_persisting_a_token() {
    let profile = Profile::new();
    let mut body = token_response("access", "refresh");
    body.extend(std::iter::repeat_n(' ', 4 * 1024 * 1024));
    let server = Server::start(move |_| Some(reply(200, &body)));
    assert_eq!(
        api::login(&profile.paths, &server.base, "name", "password"),
        Err(Error::Api)
    );
    assert_eq!(config::session(&profile.paths), Ok(Session::Missing));
}

#[test]
fn another_process_holding_the_run_lock_prevents_login_and_recording() {
    const CHILD_PROFILE: &str = "SKINHOLDER_TEST_LOCK_CHILD";
    if let Some(root) = std::env::var_os(CHILD_PROFILE) {
        let root = std::path::PathBuf::from(root);
        let paths = Paths {
            config: root.join("config"),
            state: root.join("state"),
        };
        assert_eq!(
            api::login(&paths, "http://127.0.0.1:1", "name", "password"),
            Err(Error::Busy)
        );
        assert_eq!(
            registro::run_once(&paths, &Stop::default(), Owner::RunOnce, &|_| {}),
            Err(Error::Busy)
        );
        return;
    }
    let profile = Profile::new();
    let mut lock = fs::OpenOptions::new();
    lock.read(true).write(true).create_new(true);
    #[cfg(unix)]
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(unix)]
    lock.mode(0o600);
    let lock = lock.open(profile.paths.state.join("run.lock")).unwrap();
    lock.lock().unwrap();

    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "another_process_holding_the_run_lock_prevents_login_and_recording",
        ])
        .env(CHILD_PROFILE, profile.paths.state.parent().unwrap())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
}

#[test]
fn api_connections_close_as_soon_as_each_response_is_read() {
    let profile = Profile::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let closed = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&closed);
    listener.set_nonblocking(true).unwrap();
    let server = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        for _ in 0..3 {
            let mut stream = loop {
                if Instant::now() >= deadline {
                    return;
                }
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => return,
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let request = Request::read(&mut stream);
            let body = match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => token_response("unused", "refresh-0"),
                "POST /auth/refresh HTTP/1.1" => token_response("access", "refresh-1"),
                "GET /UserItems HTTP/1.1" => {
                    r#"[{"itemId":42,"marketHashName":"item"}]"#.to_string()
                }
                _ => panic!("unexpected request"),
            };
            stream
                .write_all(
                    format!(
                        "HTTP/1.1 200 Reply\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let eof = matches!(stream.read(&mut [0; 1]), Ok(0));
            seen.lock().unwrap().push((request.line, eof));
        }
    });
    login(&profile.paths, &base);
    let stop = Stop::default();
    let before_feeds = |progress: Progress| {
        if progress.stage != Stage::CsFloat {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        while closed.lock().unwrap().len() < 3 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        stop.request();
    };

    let report = registro::run_once(&profile.paths, &stop, Owner::RunOnce, &before_feeds).unwrap();

    server.join().unwrap();
    assert_eq!(report.outcome.result, ResultCode::Cancelled);
    assert_eq!(
        *closed.lock().unwrap(),
        [
            ("POST /auth/login HTTP/1.1".to_string(), true),
            ("POST /auth/refresh HTTP/1.1".to_string(), true),
            ("GET /UserItems HTTP/1.1".to_string(), true),
        ]
    );
}
