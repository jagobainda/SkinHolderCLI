use std::{cell::Cell, fs};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::{
    api::{self, Api, Created, Price},
    config::{self, Error, Paths, Session},
    log,
    prices::{Feeds, MarketUrls, Steam},
    stop::Stop,
};

const STATE_FILE: &str = "state.json";
const PROGRESS_FILE: &str = "progress.json";
const HOLDINGS_LIMIT: usize = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Session,
    Items,
    CsFloat,
    Buff,
    Steam,
    Saving,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub stage: Stage,
    pub done: u32,
    pub total: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultCode {
    Saved,
    Partial,
    Failed,
    Expired,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketStats {
    pub priced: u32,
    pub missing: u32,
    pub warnings: u32,
    #[serde(deserialize_with = "config::explicit_option")]
    pub total_cents: Option<i64>,
}

impl MarketStats {
    const EMPTY: Self = Self {
        priced: 0,
        missing: 0,
        warnings: 0,
        total_cents: None,
    };

    fn count(&mut self, priced: bool) {
        if priced {
            self.priced += 1;
        } else {
            self.missing += 1;
        }
    }

    fn issues(&self) -> bool {
        self.missing != 0 || self.warnings != 0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunOutcome {
    pub finished_at: Timestamp,
    #[serde(deserialize_with = "config::explicit_option")]
    pub last_saved_at: Option<Timestamp>,
    pub result: ResultCode,
    #[serde(deserialize_with = "config::explicit_option")]
    pub registro_id: Option<i64>,
    pub markets: [MarketStats; 3],
    #[serde(deserialize_with = "config::explicit_option")]
    pub error: Option<Error>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub outcome: RunOutcome,
    pub state_saved: bool,
    pub logged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    Service,
    RunOnce,
    Tui,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Running {
    pub owner: Owner,
    pub stage: Stage,
    pub done: u32,
    pub total: u32,
    pub started_at: Timestamp,
    pub steam_stopped: bool,
}

pub fn running(paths: &Paths) -> Option<Running> {
    let path = paths.state.join(PROGRESS_FILE);
    fs::symlink_metadata(&path).ok()?;
    match config::try_shared_progress_lock(paths) {
        Ok(_stale) => {
            let _ = fs::remove_file(&path);
            return None;
        }
        Err(Error::Busy) => (),
        Err(_) => return None,
    }
    let running: Running = config::read_json(&path, Error::Storage).ok()??;
    (running.done <= running.total && running.total as usize <= HOLDINGS_LIMIT).then_some(running)
}

struct Tracker<'a> {
    paths: &'a Paths,
    published: bool,
    running: Cell<Running>,
    progress: &'a dyn Fn(Progress),
}

impl Tracker<'_> {
    fn report(&self, stage: Stage, done: u32, total: u32) {
        let running = Running {
            stage,
            done,
            total,
            ..self.running.get()
        };
        self.running.set(running);
        let file = self.paths.state.join(PROGRESS_FILE);
        if self.published && config::write_json(&file, &running).is_err() {
            let _ = fs::remove_file(&file);
        }
        (self.progress)(Progress { stage, done, total });
    }

    fn stop_steam(&self, done: u32, total: u32) {
        self.running.set(Running {
            steam_stopped: true,
            ..self.running.get()
        });
        let _ = log::steam_stopped(self.paths, done, total);
        self.report(Stage::Steam, total, total);
    }
}

pub fn last(paths: &Paths) -> Result<Option<RunOutcome>, Error> {
    config::read_json(&paths.state.join(STATE_FILE), Error::Storage)
}

pub fn run_once(
    paths: &Paths,
    stop: &Stop,
    owner: Owner,
    progress: &dyn Fn(Progress),
) -> Result<Report, Error> {
    run(paths, stop, owner, progress, &MarketUrls::LIVE)
}

fn run(
    paths: &Paths,
    stop: &Stop,
    owner: Owner,
    progress: &dyn Fn(Progress),
    urls: &MarketUrls<'_>,
) -> Result<Report, Error> {
    let _lock = config::try_run_lock(paths)?;
    api::check_stop(stop)?;
    let (settings, session) = config::settled_session(paths)?;
    match session {
        Session::Stored => (),
        Session::Missing => return Err(Error::Credentials),
        Session::Expired => return Err(Error::Expired),
        Session::Uncertain => return Err(Error::Uncertain),
    }
    let previous_success = last(paths)?.and_then(|outcome| outcome.last_saved_at);
    let now = Timestamp::now();
    let progress_lock = config::try_progress_lock(paths).ok();
    let tracker = Tracker {
        paths,
        published: progress_lock.is_some(),
        running: Cell::new(Running {
            owner,
            stage: Stage::Session,
            done: 0,
            total: 0,
            started_at: log::whole_seconds(now).unwrap_or(now),
            steam_stopped: false,
        }),
        progress,
    };
    tracker.report(Stage::Session, 0, 0);
    let _ = log::started(paths, owner);
    let mut markets = [MarketStats::EMPTY; 3];
    let created = record_prices(paths, &settings.api_url, stop, &tracker, urls, &mut markets);
    let finished_at = Timestamp::now();
    let outcome = match created {
        Ok((registro_id, totals)) => {
            for (market, total) in markets.iter_mut().zip(totals) {
                market.total_cents = total;
            }
            RunOutcome {
                finished_at,
                last_saved_at: Some(finished_at),
                result: if markets.iter().any(MarketStats::issues) {
                    ResultCode::Partial
                } else {
                    ResultCode::Saved
                },
                registro_id,
                markets,
                error: None,
            }
        }
        Err(error) => RunOutcome {
            finished_at,
            last_saved_at: previous_success,
            result: match error {
                Error::Expired => ResultCode::Expired,
                Error::Cancelled => ResultCode::Cancelled,
                _ => ResultCode::Failed,
            },
            registro_id: None,
            markets,
            error: Some(error),
        },
    };
    let state_saved = config::write_json(&paths.state.join(STATE_FILE), &outcome).is_ok();
    let logged = log::record(paths, &outcome).is_ok();
    if tracker.published {
        let _ = fs::remove_file(paths.state.join(PROGRESS_FILE));
    }
    Ok(Report {
        outcome,
        state_saved,
        logged,
    })
}

fn record_prices(
    paths: &Paths,
    base: &str,
    stop: &Stop,
    tracker: &Tracker<'_>,
    urls: &MarketUrls<'_>,
    markets: &mut [MarketStats; 3],
) -> Result<Created, Error> {
    let mut steam = Steam::new(urls.steam, urls.pacing);
    let mut api = Api::connect(paths, base, stop)?;
    tracker.report(Stage::Items, 0, 0);
    let holdings = api.items()?;
    api::check_stop(stop)?;
    if holdings.is_empty() || holdings.len() > HOLDINGS_LIMIT {
        return Err(Error::Holdings);
    }
    let total = holdings.len() as u32;
    tracker.report(Stage::CsFloat, 0, 0);
    tracker.report(Stage::Buff, 0, 0);
    let feeds = Feeds::fetch(urls, stop)?;
    let [steam_stats, cs_float_stats, buff_stats] = markets;
    [cs_float_stats.warnings, buff_stats.warnings] = feeds.warnings;
    let mut prices = Vec::with_capacity(holdings.len());
    for holding in &holdings {
        api::check_stop(stop)?;
        let [cs_float, buff] = feeds.prices(&holding.market_hash_name);
        cs_float_stats.count(cs_float.is_some());
        buff_stats.count(buff.is_some());
        prices.push(Price {
            item_id: holding.item_id,
            precio_steam: None,
            precio_cs_float: cs_float,
            precio_buff: buff,
        });
    }
    drop(feeds);
    tracker.report(Stage::CsFloat, total, total);
    tracker.report(Stage::Buff, total, total);
    tracker.report(Stage::Steam, 0, total);
    for (index, (holding, price)) in holdings.iter().zip(&mut prices).enumerate() {
        let done = index as u32;
        if steam.cut_off() {
            steam_stats.missing += total - done;
            steam_stats.warnings += 1;
            tracker.stop_steam(done, total);
            break;
        }
        let quote = steam.price(&holding.market_hash_name, stop)?;
        steam_stats.count(quote.eur.is_some());
        steam_stats.warnings += u32::from(quote.warning);
        price.precio_steam = quote.eur;
        tracker.report(Stage::Steam, done + 1, total);
    }
    api::check_stop(stop)?;
    tracker.report(Stage::Saving, 0, 0);
    api.create(&prices)
}

#[cfg(test)]
mod test_http {
    include!("../tests/fixtures/http.rs");

    impl Server {
        pub(super) fn assert_steam_headers(&self) {
            for request in self.requests.lock().unwrap().iter() {
                if !request.line.starts_with("GET /steam?") {
                    assert_eq!(request.header("accept-language"), None, "{}", request.line);
                    continue;
                }
                let languages: Vec<_> = request
                    .headers
                    .iter()
                    .filter(|(name, _)| name == "accept-language")
                    .map(|(_, value)| value.as_str())
                    .collect();
                assert_eq!(languages, ["es-ES,es;q=0.9"], "{}", request.line);
                for header in ["user-agent", "accept", "accept-encoding", "authorization"] {
                    assert_eq!(request.header(header), None, "{header}");
                }
                assert!(request.header("host").is_some());
            }
        }
    }
}
#[cfg(test)]
#[path = "../tests/fixtures/profile.rs"]
mod test_profile;

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        fs,
        sync::{Arc, Mutex},
        thread,
        time::{Duration, Instant},
    };

    use serde_json::{Value, json};

    use super::test_http::{Server, reply};
    use super::test_profile::Profile;
    use super::*;
    use crate::prices::Pacing;

    const ITEM: &str = r#"[{"userItemId":18,"itemId":42,"marketHashName":"AK + á","cantidad":2,"precioMedioCompra":null}]"#;

    fn setup(server: &Server) -> [String; 4] {
        ["/steam", "/rate", "/csfloat", "/buff"].map(|path| format!("{}{path}", server.base))
    }

    fn markets([steam, rate, cs_float, buff]: &[String; 4]) -> MarketUrls<'_> {
        MarketUrls {
            steam,
            rate,
            cs_float,
            buff,
            pacing: Pacing::LIVE,
        }
    }

    fn tokens(access: &str, refresh: &str) -> String {
        reply(
            200,
            &json!({"accessToken":access,"refreshToken":refresh}).to_string(),
        )
    }

    #[test]
    fn every_market_can_fail_and_the_row_still_saves_with_explicit_nulls() {
        let profile = Profile::new();
        let server = Server::start(|request| {
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("unused", "first"),
                "POST /auth/refresh HTTP/1.1" => tokens("usable", "second"),
                "GET /UserItems HTTP/1.1" => reply(200, ITEM),
                "GET /rate HTTP/1.1" => reply(200, r#"{"data":{"eur":"invalid"}}"#),
                "GET /csfloat HTTP/1.1" => reply(400, "{}"),
                "GET /buff HTTP/1.1" => reply(404, "{}"),
                "GET /steam?country=ES&currency=3&appid=730&market_hash_name=AK%20%2B%20%C3%A1 HTTP/1.1" => {
                    reply(200, "null")
                }
                "POST /Registros HTTP/1.1" => {
                    assert_eq!(request.header("authorization"), Some("Bearer usable"));
                    assert_eq!(
                        serde_json::from_slice::<Value>(&request.body).unwrap(),
                        json!({
                            "precios": [{"itemId":42,"precioSteam":null,"precioCsFloat":null,"precioBuff":null}]
                        })
                    );
                    reply(
                        201,
                        r#"{"registroId":1001,"fechaHora":"2026-12-21T13:03:00+01:00","totalSteam":null,"totalCsFloat":null,"totalBuff":null}"#,
                    )
                }
                _ => panic!("unexpected local request"),
            })
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();

        let locations = setup(&server);
        let report = run(
            &profile.paths,
            &Stop::default(),
            Owner::Tui,
            &|_| {},
            &markets(&locations),
        )
        .unwrap();

        assert_eq!(report.outcome.result, ResultCode::Partial);
        assert_eq!(
            report.outcome.last_saved_at,
            Some(report.outcome.finished_at)
        );
        assert_eq!(report.outcome.registro_id, Some(1001));
        assert_eq!(report.outcome.error, None);
        assert!(report.state_saved);
        assert_eq!(
            report.outcome.markets.map(|market| (
                market.priced,
                market.missing,
                market.warnings,
                market.total_cents
            )),
            [(0, 1, 1, None), (0, 1, 2, None), (0, 1, 2, None)]
        );
        assert_eq!(last(&profile.paths), Ok(Some(report.outcome)));
        let state: Value =
            serde_json::from_slice(&fs::read(profile.paths.state.join("state.json")).unwrap())
                .unwrap();
        assert_eq!(state.as_object().unwrap().len(), 6);
        assert_eq!(state["result"], "partial");
        assert_eq!(state["error"], Value::Null);
        assert_eq!(server.request_count(), 8);
        server.assert_steam_headers();
    }

    #[test]
    fn submission_replays_only_after_401_and_persists_confirmation_during_stop() {
        let profile = Profile::new();
        let stop = Stop::default();
        let shutdown = stop.clone();
        let mut refreshes = 0;
        let mut gets = 0;
        let mut submission = None;
        let server = Server::start(move |request| {
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("unused", "refresh-0"),
                "POST /auth/refresh HTTP/1.1" => {
                    refreshes += 1;
                    tokens(
                        &format!("access-{refreshes}"),
                        &format!("refresh-{refreshes}"),
                    )
                }
                "GET /UserItems HTTP/1.1" => {
                    gets += 1;
                    reply(200, if gets == 1 { ITEM } else { "[]" })
                }
                "GET /rate HTTP/1.1" => reply(200, r#"{"data":{"eur":0.92}}"#),
                "GET /csfloat HTTP/1.1" => {
                    reply(200, r#"[{"market_hash_name":" ak + á ","min_price":125}]"#)
                }
                "GET /buff HTTP/1.1" => reply(404, "{}"),
                line if line.starts_with("GET /steam?") => {
                    reply(200, r#"{"median_price":"1,50€"}"#)
                }
                "POST /Registros HTTP/1.1" => {
                    if let Some(first) = &submission {
                        assert_eq!(request.header("authorization"), Some("Bearer access-2"));
                        assert_eq!(first, &request.body);
                        shutdown.request();
                        reply(
                            201,
                            r#"{"registroId":32,"totalSteam":3.00,"totalCsFloat":2.30,"totalBuff":null}"#,
                        )
                    } else {
                        assert_eq!(request.header("authorization"), Some("Bearer access-1"));
                        let body: Value = serde_json::from_slice(&request.body).unwrap();
                        assert!(body["precios"][0]["precioSteam"].is_number());
                        assert_eq!(body["precios"][0]["precioCsFloat"], json!(1.15));
                        assert_eq!(body["precios"][0]["precioBuff"], Value::Null);
                        submission = Some(request.body.clone());
                        reply(401, "{}")
                    }
                }
                _ => panic!("unexpected local request"),
            })
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();
        let locations = setup(&server);
        let markets = markets(&locations);

        let saved = run(&profile.paths, &stop, Owner::Tui, &|_| {}, &markets)
            .unwrap()
            .outcome;
        let failed = run(
            &profile.paths,
            &Stop::default(),
            Owner::Tui,
            &|_| {},
            &markets,
        )
        .unwrap()
        .outcome;

        assert!(stop.requested());
        assert_eq!(saved.result, ResultCode::Partial);
        assert_eq!(saved.registro_id, Some(32));
        assert_eq!(
            saved.markets.map(|market| market.total_cents),
            [Some(300), Some(230), None]
        );
        assert_eq!(failed.result, ResultCode::Failed);
        assert_eq!(failed.error, Some(Error::Holdings));
        assert_eq!(failed.last_saved_at, Some(saved.finished_at));
        assert_eq!(failed.registro_id, None);
        assert_eq!(failed.markets, [MarketStats::EMPTY; 3]);
        assert_eq!(last(&profile.paths), Ok(Some(failed)));
        assert_eq!(server.request_count(), 12);
    }

    #[test]
    fn lost_submission_response_is_never_replayed() {
        let profile = Profile::new();
        let server = Server::start(|request| match request.line.as_str() {
            "POST /auth/login HTTP/1.1" => Some(tokens("initial", "refresh-0")),
            "POST /auth/refresh HTTP/1.1" => Some(tokens("access", "refresh-1")),
            "GET /UserItems HTTP/1.1" => Some(reply(200, ITEM)),
            "GET /rate HTTP/1.1" => Some(reply(200, r#"{"data":{"eur":0.92}}"#)),
            "GET /csfloat HTTP/1.1" => Some(reply(200, "[]")),
            "GET /buff HTTP/1.1" => Some(reply(200, "{}")),
            line if line.starts_with("GET /steam?") => Some(reply(200, "null")),
            "POST /Registros HTTP/1.1" => None,
            _ => panic!("unexpected local request"),
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();
        let locations = setup(&server);

        let outcome = run(
            &profile.paths,
            &Stop::default(),
            Owner::Tui,
            &|_| {},
            &markets(&locations),
        )
        .unwrap()
        .outcome;

        assert_eq!(outcome.result, ResultCode::Failed);
        assert_eq!(outcome.error, Some(Error::Network));
        assert_eq!(outcome.registro_id, None);
        assert_eq!(outcome.markets.map(|market| market.total_cents), [None; 3]);
        assert_eq!(server.request_count(), 8);
        assert!(!profile.paths.state.join(PROGRESS_FILE).exists());
    }

    fn portfolio(count: usize) -> String {
        let holdings: Vec<Value> = (0..count)
            .map(|id| json!({"itemId": id, "marketHashName": format!("item {id}")}))
            .collect();
        Value::from(holdings).to_string()
    }

    fn holdings_run(holdings: String) -> (RunOutcome, usize) {
        let profile = Profile::new();
        let server = Server::start(move |request| {
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("initial", "refresh-0"),
                "POST /auth/refresh HTTP/1.1" => tokens("access", "refresh-1"),
                "GET /UserItems HTTP/1.1" => reply(200, &holdings),
                _ => panic!("rejected holdings made another request"),
            })
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();
        let held = config::token_lock(&profile.paths).unwrap();
        let release = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let locations = setup(&server);

        let report = run(
            &profile.paths,
            &Stop::default(),
            Owner::Tui,
            &|_| {},
            &markets(&locations),
        );

        release.join().unwrap();
        (report.unwrap().outcome, server.request_count())
    }

    #[test]
    fn a_held_token_lock_delays_the_session_read_and_empty_holdings_fail_clearly() {
        let (outcome, requests) = holdings_run("[]".to_string());

        assert_eq!(outcome.result, ResultCode::Failed);
        assert_eq!(outcome.error, Some(Error::Holdings));
        assert_eq!(requests, 3);
    }

    #[test]
    fn more_than_250_holdings_fail_clearly_without_prices() {
        let (outcome, requests) = holdings_run(portfolio(HOLDINGS_LIMIT + 1));

        assert_eq!(outcome.error, Some(Error::Holdings));
        assert_eq!(outcome.markets, [MarketStats::EMPTY; 3]);
        assert_eq!(requests, 3);
    }

    #[test]
    fn created_registro_with_an_unreadable_receipt_still_counts_as_saved() {
        let profile = Profile::new();
        let server = Server::start(|request| {
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("initial", "refresh-0"),
                "POST /auth/refresh HTTP/1.1" => tokens("access", "refresh-1"),
                "GET /UserItems HTTP/1.1" => reply(200, ITEM),
                "GET /rate HTTP/1.1" => reply(200, r#"{"data":{"eur":0.92}}"#),
                "GET /csfloat HTTP/1.1" => reply(200, "[]"),
                "GET /buff HTTP/1.1" => reply(200, "{}"),
                line if line.starts_with("GET /steam?") => reply(200, "null"),
                "POST /Registros HTTP/1.1" => reply(201, "<html>"),
                _ => panic!("unexpected local request"),
            })
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();
        let locations = setup(&server);

        let outcome = run(
            &profile.paths,
            &Stop::default(),
            Owner::Tui,
            &|_| {},
            &markets(&locations),
        )
        .unwrap()
        .outcome;

        assert_eq!(outcome.result, ResultCode::Partial);
        assert_eq!(outcome.error, None);
        assert_eq!(outcome.registro_id, None);
        assert_eq!(outcome.last_saved_at, Some(outcome.finished_at));
        assert_eq!(outcome.markets.map(|market| market.total_cents), [None; 3]);
        assert_eq!(server.request_count(), 8);
    }

    #[test]
    fn cancelling_steam_pacing_prevents_prices_and_submission() {
        let profile = Profile::new();
        let stop = Stop::default();
        let server = Server::start(|request| {
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("initial", "refresh-0"),
                "POST /auth/refresh HTTP/1.1" => tokens("access", "refresh-1"),
                "GET /UserItems HTTP/1.1" => reply(200, ITEM),
                "GET /rate HTTP/1.1" => reply(200, r#"{"data":{"eur":0.92}}"#),
                "GET /csfloat HTTP/1.1" => reply(200, "[]"),
                "GET /buff HTTP/1.1" => reply(200, "{}"),
                _ => panic!("cancelled run made another request"),
            })
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();
        let locations = setup(&server);
        let progress = |event: Progress| {
            if event.stage == Stage::Steam {
                stop.request();
            }
        };

        let outcome = run(
            &profile.paths,
            &stop,
            Owner::Tui,
            &progress,
            &markets(&locations),
        )
        .unwrap()
        .outcome;

        assert_eq!(outcome.result, ResultCode::Cancelled);
        assert_eq!(outcome.error, Some(Error::Cancelled));
        assert_eq!(outcome.markets[0], MarketStats::EMPTY);
        assert_eq!(last(&profile.paths), Ok(Some(outcome)));
        assert_eq!(server.request_count(), 6);
    }

    const FAST: Pacing = Pacing {
        interval: Duration::from_millis(1),
        rate_delay: Duration::from_millis(1),
        retry_delay: Duration::from_millis(1),
    };
    const STEAM_ITEM: &str = "GET /steam?country=ES&currency=3&appid=730&market_hash_name=item%20";

    #[derive(Debug, Clone, Copy)]
    enum Item {
        Rejected,
        Recovered,
        Priced,
        Failing,
        Dropped,
        Mixed,
    }

    impl Item {
        fn answer(self, attempt: usize) -> Option<String> {
            let rejected = reply(429, "null");
            let priced = reply(200, r#"{"lowest_price":"1,00€"}"#);
            match self {
                Self::Rejected => Some(rejected),
                Self::Recovered => Some(if attempt < 3 { rejected } else { priced }),
                Self::Priced => Some(priced),
                Self::Failing => Some(reply(500, "null")),
                Self::Dropped => None,
                Self::Mixed => (attempt == 0).then_some(rejected),
            }
        }
    }

    fn scripted(items: &[Item]) -> impl FnMut(usize, usize) -> Option<String> + Send + 'static {
        let items = items.to_vec();
        move |item, attempt| items[item].answer(attempt)
    }

    struct SteamRun {
        report: Report,
        queried: Vec<usize>,
        submitted: Value,
    }

    fn steam_run(
        profile: &Profile,
        count: usize,
        pacing: Pacing,
        stop: &Stop,
        progress: &dyn Fn(Progress),
        mut answer: impl FnMut(usize, usize) -> Option<String> + Send + 'static,
    ) -> SteamRun {
        let queried = Arc::new(Mutex::new(Vec::new()));
        let submitted = Arc::new(Mutex::new(Value::Null));
        let (seen, body) = (Arc::clone(&queried), Arc::clone(&submitted));
        let server = Server::start(move |request| {
            if let Some(item) = request
                .line
                .strip_prefix(STEAM_ITEM)
                .and_then(|rest| rest.split_once(' '))
                .and_then(|(item, _)| item.parse::<usize>().ok())
            {
                let mut seen = seen.lock().unwrap();
                let attempt = seen.iter().filter(|&&earlier| earlier == item).count();
                seen.push(item);
                return answer(item, attempt);
            }
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("initial", "refresh-0"),
                "POST /auth/refresh HTTP/1.1" => tokens("access", "refresh-1"),
                "GET /UserItems HTTP/1.1" => reply(200, &portfolio(count)),
                "GET /rate HTTP/1.1" => reply(200, r#"{"data":{"eur":0.92}}"#),
                "GET /csfloat HTTP/1.1" => reply(200, "[]"),
                "GET /buff HTTP/1.1" => reply(200, "{}"),
                "POST /Registros HTTP/1.1" => {
                    *body.lock().unwrap() = serde_json::from_slice(&request.body).unwrap();
                    reply(
                        201,
                        r#"{"registroId":7,"totalSteam":null,"totalCsFloat":null,"totalBuff":null}"#,
                    )
                }
                _ => panic!("unexpected local request"),
            })
        });
        api::login(&profile.paths, &server.base, "name", "password").unwrap();
        let locations = setup(&server);
        let urls = MarketUrls {
            pacing,
            ..markets(&locations)
        };

        let report = run(&profile.paths, stop, Owner::Service, progress, &urls).unwrap();

        server.assert_steam_headers();
        let queried = queried.lock().unwrap().clone();
        let submitted = submitted.lock().unwrap().clone();
        SteamRun {
            report,
            queried,
            submitted,
        }
    }

    fn attempts(queried: &[usize], count: usize) -> Vec<usize> {
        (0..count)
            .map(|item| queried.iter().filter(|&&seen| seen == item).count())
            .collect()
    }

    fn steam_stats(priced: u32, missing: u32, warnings: u32) -> MarketStats {
        MarketStats {
            priced,
            missing,
            warnings,
            total_cents: None,
        }
    }

    #[test]
    fn two_fully_rejected_items_stop_steam_and_still_save_a_partial_registro() {
        let profile = Profile::new();
        let paths = profile.paths.clone();
        let seen = RefCell::new(Vec::new());
        let progress = |event: Progress| {
            let file = paths.state.join(PROGRESS_FILE);
            let written: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            let mut keys: Vec<&str> = written
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                [
                    "done",
                    "owner",
                    "stage",
                    "started_at",
                    "steam_stopped",
                    "total"
                ]
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
            let current = running(&paths).unwrap();
            assert_eq!(serde_json::from_value::<Running>(written).unwrap(), current);
            assert_eq!(current.owner, Owner::Service);
            assert_eq!(
                (current.stage, current.done, current.total),
                (event.stage, event.done, event.total)
            );
            assert_eq!(current.started_at.subsec_nanosecond(), 0);
            assert!(current.started_at <= Timestamp::now());
            seen.borrow_mut().push(current);
        };

        let steam = steam_run(
            &profile,
            5,
            FAST,
            &Stop::default(),
            &progress,
            scripted(&[Item::Rejected; 5]),
        );

        assert_eq!(steam.queried, [0, 0, 0, 0, 1, 1, 1, 1]);
        let outcome = steam.report.outcome;
        assert_eq!(outcome.result, ResultCode::Partial);
        assert_eq!(outcome.error, None);
        assert_eq!(outcome.registro_id, Some(7));
        assert_eq!(outcome.markets[0], steam_stats(0, 5, 3));
        let precios = steam.submitted["precios"].as_array().unwrap();
        assert_eq!(precios.len(), 5);
        assert!(precios.iter().all(|price| price["precioSteam"].is_null()));
        assert!(steam.report.state_saved);
        assert_eq!(last(&profile.paths), Ok(Some(outcome)));
        assert!(!profile.paths.state.join(PROGRESS_FILE).exists());
        assert_eq!(running(&profile.paths), None);
        let seen = seen.into_inner();
        assert!(
            seen.iter()
                .all(|event| event.started_at == seen[0].started_at)
        );
        let steam_events: Vec<_> = seen
            .iter()
            .filter(|event| event.stage == Stage::Steam)
            .map(|event| (event.done, event.total, event.steam_stopped))
            .collect();
        assert_eq!(
            steam_events,
            [(0, 5, false), (1, 5, false), (2, 5, false), (5, 5, true)]
        );
        assert_eq!(
            seen.last().map(|event| (event.stage, event.steam_stopped)),
            Some((Stage::Saving, true))
        );
        #[cfg(windows)]
        {
            let log = fs::read_to_string(profile.paths.state.join("service.log")).unwrap();
            let lines: Vec<Value> = log
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(lines.len(), 3);
            assert_eq!(lines[0]["event"], "started");
            assert_eq!(lines[0]["owner"], "service");
            assert_eq!(lines[0].as_object().unwrap().len(), 3);
            assert_eq!(lines[1]["event"], "steam_stopped");
            assert_eq!(
                (lines[1]["done"].as_u64(), lines[1]["total"].as_u64()),
                (Some(2), Some(5))
            );
            assert_eq!(lines[1].as_object().unwrap().len(), 4);
            assert_eq!(lines[2]["result"], "partial");
            for line in &lines[..2] {
                let at: Timestamp = line["at"].as_str().unwrap().parse().unwrap();
                assert_eq!(at.subsec_nanosecond(), 0);
            }
        }
    }

    #[test]
    fn answering_items_between_rejections_keep_steam_running() {
        let profile = Profile::new();
        let script = [
            Item::Rejected,
            Item::Recovered,
            Item::Rejected,
            Item::Failing,
            Item::Rejected,
            Item::Priced,
        ];

        let steam = steam_run(
            &profile,
            script.len(),
            FAST,
            &Stop::default(),
            &|_| {},
            scripted(&script),
        );

        assert_eq!(attempts(&steam.queried, script.len()), [4, 4, 4, 3, 4, 1]);
        assert_eq!(steam.report.outcome.result, ResultCode::Partial);
        assert_eq!(steam.report.outcome.markets[0], steam_stats(2, 4, 4));
        let steam_prices: Vec<String> = steam.submitted["precios"]
            .as_array()
            .unwrap()
            .iter()
            .map(|price| price["precioSteam"].to_string())
            .collect();
        assert_eq!(
            steam_prices,
            ["null", "1.00", "null", "null", "null", "1.00"]
        );
    }

    #[test]
    fn network_failures_neither_reset_nor_advance_the_cutoff() {
        let profile = Profile::new();
        let script = [
            Item::Rejected,
            Item::Dropped,
            Item::Priced,
            Item::Rejected,
            Item::Mixed,
            Item::Priced,
        ];

        let steam = steam_run(
            &profile,
            script.len(),
            FAST,
            &Stop::default(),
            &|_| {},
            scripted(&script),
        );

        assert_eq!(attempts(&steam.queried, script.len()), [4, 3, 1, 4, 4, 1]);
        assert_eq!(steam.report.outcome.markets[0], steam_stats(2, 4, 4));

        let profile = Profile::new();
        let script = [
            Item::Rejected,
            Item::Dropped,
            Item::Rejected,
            Item::Priced,
            Item::Priced,
        ];

        let steam = steam_run(
            &profile,
            script.len(),
            FAST,
            &Stop::default(),
            &|_| {},
            scripted(&script),
        );

        assert_eq!(attempts(&steam.queried, script.len()), [4, 3, 4, 0, 0]);
        assert_eq!(steam.report.outcome.result, ResultCode::Partial);
        assert_eq!(steam.report.outcome.markets[0], steam_stats(0, 5, 4));
    }

    #[test]
    fn two_rejected_items_at_the_end_skip_nothing() {
        let profile = Profile::new();
        let script = [Item::Priced, Item::Rejected, Item::Rejected];

        let steam = steam_run(
            &profile,
            script.len(),
            FAST,
            &Stop::default(),
            &|_| {},
            scripted(&script),
        );

        assert_eq!(attempts(&steam.queried, script.len()), [1, 4, 4]);
        assert_eq!(steam.report.outcome.result, ResultCode::Partial);
        assert_eq!(steam.report.outcome.markets[0], steam_stats(1, 2, 2));
    }

    #[test]
    fn stop_interrupts_the_production_wait_after_a_429() {
        let profile = Profile::new();
        let stop = Stop::default();
        let requester = stop.clone();
        let started = Instant::now();

        let steam = steam_run(&profile, 3, Pacing::LIVE, &stop, &|_| {}, move |_, _| {
            let requester = requester.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(500));
                requester.request();
            });
            Some(reply(429, "null"))
        });

        let elapsed = started.elapsed();
        assert_eq!(steam.report.outcome.result, ResultCode::Cancelled);
        assert_eq!(steam.report.outcome.error, Some(Error::Cancelled));
        assert_eq!(steam.queried, [0]);
        assert_eq!(steam.submitted, Value::Null);
        assert!(elapsed < Duration::from_secs(15), "{elapsed:?}");
        assert!(!profile.paths.state.join(PROGRESS_FILE).exists());
    }

    #[test]
    fn running_reports_only_a_valid_file_whose_writer_holds_the_progress_lock() {
        let profile = Profile::new();
        let paths = &profile.paths;
        let file = paths.state.join(PROGRESS_FILE);
        let progress = |done: u32, total: u32| {
            format!(
                r#"{{"owner":"service","stage":"steam","done":{done},"total":{total},"started_at":"2026-12-21T09:00:00Z","steam_stopped":false}}"#
            )
        };
        let write = |text: &str| config::atomic_write(&file, text.as_bytes()).unwrap();

        assert_eq!(running(paths), None);
        write(&progress(3, 28));
        assert_eq!(running(paths), None);
        assert!(!file.exists());
        let login = config::try_run_lock(paths).unwrap();
        write(&progress(3, 28));
        assert_eq!(running(paths), None);
        assert!(!file.exists());
        drop(login);
        let other_reader = config::try_shared_progress_lock(paths).unwrap();
        write(&progress(3, 28));
        assert_eq!(running(paths), None);
        assert!(!file.exists());
        drop(other_reader);
        write(&progress(3, 28));

        let held = config::try_progress_lock(paths).unwrap();
        assert_eq!(
            running(paths),
            Some(Running {
                owner: Owner::Service,
                stage: Stage::Steam,
                done: 3,
                total: 28,
                started_at: "2026-12-21T09:00:00Z".parse().unwrap(),
                steam_stopped: false,
            })
        );
        write(&progress(250, 250));
        assert!(running(paths).is_some());
        for invalid in [
            "{".to_string(),
            progress(29, 28),
            progress(0, 251),
            progress(3, 28).replace("}", r#","extra":1}"#),
            progress(3, 28).replace("service", "daemon"),
            progress(3, 28).replace(r#","steam_stopped":false"#, ""),
        ] {
            write(&invalid);
            assert_eq!(running(paths), None, "{invalid}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            write(&progress(3, 28));
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(running(paths), None);
        }
        drop(held);
    }

    #[test]
    fn a_reader_holding_the_progress_lock_never_delays_the_record() {
        let profile = Profile::new();
        let reader = config::try_shared_progress_lock(&profile.paths).unwrap();
        let script = [Item::Priced];

        let steam = steam_run(
            &profile,
            script.len(),
            FAST,
            &Stop::default(),
            &|_| {},
            scripted(&script),
        );

        assert_eq!(steam.report.outcome.error, None);
        assert_ne!(steam.submitted, Value::Null);
        assert!(!profile.paths.state.join(PROGRESS_FILE).exists());
        drop(reader);
    }

    #[test]
    fn snapshot_shows_a_recording_while_its_renewal_holds_the_token_lock() {
        let profile = Profile::new();
        let paths = &profile.paths;
        let server = Server::start(|request| {
            Some(match request.line.as_str() {
                "POST /auth/login HTTP/1.1" => tokens("unused", "first"),
                _ => panic!("unexpected local request"),
            })
        });
        api::login(paths, &server.base, "name", "password").unwrap();
        let renewal = config::token_lock(paths).unwrap();
        let session = |paths| crate::service::snapshot(paths, Timestamp::now()).map(|s| s.session);

        assert_eq!(session(paths), Err(Error::Busy));

        let writer = config::try_progress_lock(paths).unwrap();
        config::atomic_write(
            &paths.state.join(PROGRESS_FILE),
            br#"{"owner":"service","stage":"session","done":0,"total":0,"started_at":"2026-12-21T09:00:00Z","steam_stopped":false}"#,
        )
        .unwrap();
        let snapshot = crate::service::snapshot(paths, Timestamp::now()).unwrap();

        assert_eq!(snapshot.session, Session::Stored);
        assert_eq!(
            snapshot.running.map(|running| running.stage),
            Some(Stage::Session)
        );
        drop(writer);
        drop(renewal);
    }
}
