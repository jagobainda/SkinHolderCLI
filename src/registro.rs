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

pub fn running(_paths: &Paths) -> Option<Running> {
    None
}

pub fn last(paths: &Paths) -> Result<Option<RunOutcome>, Error> {
    config::read_json(&paths.state.join(STATE_FILE), Error::Storage)
}

pub fn run_once(
    paths: &Paths,
    stop: &Stop,
    _owner: Owner,
    progress: &dyn Fn(Progress),
) -> Result<Report, Error> {
    run(paths, stop, progress, &MarketUrls::LIVE)
}

fn run(
    paths: &Paths,
    stop: &Stop,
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
    let mut markets = [MarketStats::EMPTY; 3];
    let created = record_prices(paths, &settings.api_url, stop, progress, urls, &mut markets);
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
    progress: &dyn Fn(Progress),
    urls: &MarketUrls<'_>,
    markets: &mut [MarketStats; 3],
) -> Result<Created, Error> {
    let mut steam = Steam::new(urls.steam);
    let report = |stage, done, total| progress(Progress { stage, done, total });
    report(Stage::Session, 0, 0);
    let mut api = Api::connect(paths, base, stop)?;
    report(Stage::Items, 0, 0);
    let holdings = api.items()?;
    api::check_stop(stop)?;
    if holdings.is_empty() || holdings.len() > HOLDINGS_LIMIT {
        return Err(Error::Holdings);
    }
    let total = holdings.len() as u32;
    report(Stage::CsFloat, 0, 0);
    report(Stage::Buff, 0, 0);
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
    report(Stage::CsFloat, total, total);
    report(Stage::Buff, total, total);
    report(Stage::Steam, 0, total);
    for (index, (holding, price)) in holdings.iter().zip(&mut prices).enumerate() {
        let quote = steam.price(&holding.market_hash_name, stop)?;
        steam_stats.count(quote.eur.is_some());
        steam_stats.warnings += u32::from(quote.warning);
        price.precio_steam = quote.eur;
        report(Stage::Steam, index as u32 + 1, total);
    }
    api::check_stop(stop)?;
    report(Stage::Saving, 0, 0);
    api.create(&prices)
}

#[cfg(test)]
#[path = "../tests/fixtures/http.rs"]
mod test_http;
#[cfg(test)]
#[path = "../tests/fixtures/profile.rs"]
mod test_profile;

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use serde_json::{Value, json};

    use super::test_http::{Server, reply};
    use super::test_profile::Profile;
    use super::*;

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
                "GET /steam?country=ES&currency=3&appid=730&market_hash_name=AK%20%2B%20%C3%A1 HTTP/1.1" =>
                {
                    for header in ["user-agent", "accept", "accept-encoding", "authorization"] {
                        assert_eq!(request.header(header), None);
                    }
                    assert!(request.header("host").is_some());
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

        let saved = run(&profile.paths, &stop, &|_| {}, &markets)
            .unwrap()
            .outcome;
        let failed = run(&profile.paths, &Stop::default(), &|_| {}, &markets)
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
        let holdings: Vec<Value> = (0..=HOLDINGS_LIMIT)
            .map(|id| json!({"itemId": id, "marketHashName": format!("item {id}")}))
            .collect();

        let (outcome, requests) = holdings_run(Value::from(holdings).to_string());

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

        let outcome = run(&profile.paths, &stop, &progress, &markets(&locations))
            .unwrap()
            .outcome;

        assert_eq!(outcome.result, ResultCode::Cancelled);
        assert_eq!(outcome.error, Some(Error::Cancelled));
        assert_eq!(outcome.markets[0], MarketStats::EMPTY);
        assert_eq!(last(&profile.paths), Ok(Some(outcome)));
        assert_eq!(server.request_count(), 6);
    }
}
