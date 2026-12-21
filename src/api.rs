use std::{fs::File, hint::black_box, io::ErrorKind, iter, time::Duration};

use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Number;
use ureq::{
    Agent, Body, Timeout,
    config::{AutoHeaderValue, ConfigBuilder},
    http::{Response, StatusCode},
    tls::{RootCerts, TlsConfig, TlsProvider},
    typestate::AgentScope,
};

use crate::{
    config::{self, Error, Paths, Session},
    stop::Stop,
};

pub(crate) const DEFAULT_BODY_LIMIT: u64 = 4 * 1024 * 1024;
const AUTH_TIMEOUT: Duration = Duration::from_secs(15);
const AUTH_PHASE_TIMEOUT: Duration = Duration::from_secs(5);
const API_TIMEOUT: Duration = Duration::from_secs(30);
const CONTENT_TYPE: &str = "application/json; charset=utf-8";
const TOKEN_FILE: &str = "token.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredToken {
    api_url: String,
    #[serde(deserialize_with = "config::explicit_option")]
    refresh_token: Option<String>,
    pending: bool,
}

impl StoredToken {
    fn read(paths: &Paths) -> Result<Option<Self>, Error> {
        let token = config::read_json::<Self>(&paths.state.join(TOKEN_FILE), Error::Storage)?;
        if let Some(token) = &token
            && (config::normalize_url(&token.api_url).ok().as_ref() != Some(&token.api_url)
                || token
                    .refresh_token
                    .as_ref()
                    .is_some_and(|value| value.trim().is_empty())
                || token.refresh_token.is_none() && token.pending)
        {
            return Err(Error::Storage);
        }
        Ok(token)
    }

    fn write(&self, paths: &Paths) -> Result<(), Error> {
        config::write_json(&paths.state.join(TOKEN_FILE), self)
    }

    fn session(&self, base: &str) -> Session {
        if self.api_url != base || self.refresh_token.is_none() {
            Session::Expired
        } else if self.pending {
            Session::Uncertain
        } else {
            Session::Stored
        }
    }

    fn expire(&mut self, paths: &Paths) -> Result<(), Error> {
        self.pending = false;
        self.refresh_token = None;
        self.write(paths)
    }
}

pub(crate) fn stored_session(paths: &Paths, base: &str) -> Result<Session, Error> {
    Ok(StoredToken::read(paths)?.map_or(Session::Missing, |token| token.session(base)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Login<'a> {
    username: &'a str,
    password: &'a str,
    client: &'static str,
    device_name: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Refresh<'a> {
    refresh_token: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    #[serde(alias = "AccessToken")]
    access_token: String,
    #[serde(alias = "RefreshToken")]
    refresh_token: String,
}

impl Tokens {
    fn read(response: Response<Body>) -> Result<Self, Error> {
        let tokens: Self = decode(response)?;
        if tokens.access_token.is_empty()
            || !tokens
                .access_token
                .bytes()
                .all(|byte| byte.is_ascii_graphic())
            || tokens.refresh_token.trim().is_empty()
        {
            return Err(Error::Api);
        }
        Ok(tokens)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Holding {
    #[serde(alias = "ItemId")]
    pub(crate) item_id: i32,
    #[serde(alias = "MarketHashName")]
    pub(crate) market_hash_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Price {
    pub(crate) item_id: i32,
    #[serde(serialize_with = "rust_decimal::serde::arbitrary_precision_option::serialize")]
    pub(crate) precio_steam: Option<Decimal>,
    #[serde(serialize_with = "rust_decimal::serde::arbitrary_precision_option::serialize")]
    pub(crate) precio_cs_float: Option<Decimal>,
    #[serde(serialize_with = "rust_decimal::serde::arbitrary_precision_option::serialize")]
    pub(crate) precio_buff: Option<Decimal>,
}

#[derive(Serialize)]
struct Prices<'a> {
    precios: &'a [Price],
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    #[serde(alias = "RegistroId")]
    registro_id: i64,
    #[serde(alias = "TotalSteam", deserialize_with = "config::explicit_option")]
    total_steam: Option<Number>,
    #[serde(alias = "TotalCsFloat", deserialize_with = "config::explicit_option")]
    total_cs_float: Option<Number>,
    #[serde(alias = "TotalBuff", deserialize_with = "config::explicit_option")]
    total_buff: Option<Number>,
}

pub(crate) fn json_decimal(number: &Number) -> Option<Decimal> {
    let text = number.as_str();
    Decimal::from_str_exact(text)
        .or_else(|_| Decimal::from_scientific(text))
        .ok()
}

fn exact_cents(total: Option<Number>) -> Result<Option<i64>, Error> {
    total
        .map(|total| {
            let cents = json_decimal(&total)
                .and_then(|total| total.checked_mul(Decimal::ONE_HUNDRED))
                .filter(|cents| cents.fract().is_zero())
                .ok_or(Error::Api)?;
            cents.to_i64().ok_or(Error::Api)
        })
        .transpose()
}

fn agent_config(timeout: Duration) -> ConfigBuilder<AgentScope> {
    Agent::config_builder()
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .proxy(None)
        .timeout_global(Some(timeout))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .root_certs(RootCerts::WebPki)
                .build(),
        )
}

pub(crate) fn agent(timeout: Duration, steam: bool) -> Agent {
    let config = agent_config(timeout);
    let config = if steam {
        config
            .user_agent(AutoHeaderValue::None)
            .accept(AutoHeaderValue::None)
            .accept_encoding(AutoHeaderValue::None)
    } else {
        config
    };
    config.build().into()
}

fn auth_agent() -> Agent {
    agent_config(AUTH_TIMEOUT)
        .timeout_resolve(Some(AUTH_PHASE_TIMEOUT))
        .timeout_connect(Some(AUTH_PHASE_TIMEOUT))
        .build()
        .into()
}

pub(crate) fn clear_secret(secret: &mut String) {
    secret.clear();
    let capacity = secret.capacity();
    secret.extend(iter::repeat_n('\0', capacity));
    black_box(secret.as_str());
    secret.clear();
}

pub(crate) fn check_stop(stop: &Stop) -> Result<(), Error> {
    if stop.requested() {
        return Err(Error::Cancelled);
    }
    Ok(())
}

pub(crate) fn read_body(mut response: Response<Body>, limit: u64) -> Result<Vec<u8>, ureq::Error> {
    response.body_mut().with_config().limit(limit).read_to_vec()
}

fn decode<T: DeserializeOwned>(response: Response<Body>) -> Result<T, Error> {
    let body = read_body(response, DEFAULT_BODY_LIMIT).map_err(network_error)?;
    serde_json::from_slice(&body).map_err(|_| Error::Api)
}

fn encode(value: &impl Serialize) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|_| Error::Api)
}

fn network_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::BodyExceedsLimit(_) | ureq::Error::Decompress(..) => Error::Api,
        _ => Error::Network,
    }
}

fn status_error(status: StatusCode) -> Error {
    if status == StatusCode::TOO_MANY_REQUESTS {
        Error::RateLimited
    } else {
        Error::Api
    }
}

#[cfg(target_os = "linux")]
fn host_name() -> Option<String> {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok()?;
    checked_host_name(name.trim_end_matches('\n').to_owned())
}

#[cfg(windows)]
fn host_name() -> Option<String> {
    checked_host_name(std::env::var("COMPUTERNAME").ok()?)
}

fn checked_host_name(name: String) -> Option<String> {
    if !config::safe_text(&name) {
        return None;
    }
    let mut units = 0;
    let limited: String = name
        .chars()
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 100
        })
        .collect();
    (!limited.trim().is_empty()).then_some(limited)
}

pub fn login(paths: &Paths, api_url: &str, username: &str, password: &str) -> Result<(), Error> {
    let base = config::normalize_url(api_url)?;
    let username = username.trim();
    if !(1..=30).contains(&username.encode_utf16().count())
        || !(1..=128).contains(&password.encode_utf16().count())
    {
        return Err(Error::Credentials);
    }
    let _run = config::try_run_lock(paths)?;
    let mut body = encode(&Login {
        username,
        password,
        client: "cli",
        device_name: host_name(),
    })?;
    let response = auth_agent()
        .post(format!("{base}/auth/login"))
        .header("Content-Type", CONTENT_TYPE)
        .send(body.as_bytes());
    clear_secret(&mut body);
    let response = response.map_err(network_error)?;
    match response.status() {
        StatusCode::OK => (),
        StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED => return Err(Error::Credentials),
        status => return Err(status_error(status)),
    }
    let tokens = Tokens::read(response)?;
    let _token = config::token_lock(paths)?;
    let mut settings = config::load(paths)?;
    settings.api_url = base.clone();
    config::write_settings(paths, &settings)?;
    StoredToken {
        api_url: base,
        refresh_token: Some(tokens.refresh_token),
        pending: false,
    }
    .write(paths)
}

pub(crate) struct Api<'a> {
    paths: &'a Paths,
    base: &'a str,
    stop: &'a Stop,
    auth: Agent,
    protected: Agent,
    access: String,
}

impl<'a> Api<'a> {
    pub(crate) fn connect(paths: &'a Paths, base: &'a str, stop: &'a Stop) -> Result<Self, Error> {
        let mut api = Self {
            paths,
            base,
            stop,
            auth: auth_agent(),
            protected: agent(API_TIMEOUT, false),
            access: String::new(),
        };
        api.renew()?;
        Ok(api)
    }

    fn bound_token(&self) -> Result<StoredToken, Error> {
        if config::load(self.paths)?.api_url != self.base {
            return Err(Error::Expired);
        }
        StoredToken::read(self.paths)?.ok_or(Error::Credentials)
    }

    fn renew(&mut self) -> Result<(), Error> {
        let _lock = self.lock_for_renewal()?;
        let mut token = self.bound_token()?;
        match token.session(self.base) {
            Session::Stored => (),
            Session::Uncertain => return Err(Error::Uncertain),
            Session::Expired => return Err(Error::Expired),
            Session::Missing => return Err(Error::Credentials),
        }
        let refresh_token = token.refresh_token.as_deref().ok_or(Error::Expired)?;
        let body = encode(&Refresh { refresh_token })?;
        check_stop(self.stop)?;
        token.pending = true;
        token.write(self.paths)?;
        if self.stop.requested() {
            token.pending = false;
            token.write(self.paths)?;
            return Err(Error::Cancelled);
        }
        let response = self
            .auth
            .post(format!("{}/auth/refresh", self.base))
            .header("Content-Type", CONTENT_TYPE)
            .send(body.as_bytes());
        match response {
            Ok(response) => match response.status() {
                StatusCode::OK => {
                    let tokens = Tokens::read(response).map_err(|_| Error::Uncertain)?;
                    if token.refresh_token.as_ref() == Some(&tokens.refresh_token) {
                        return Err(Error::Uncertain);
                    }
                    token.refresh_token = Some(tokens.refresh_token);
                    token.pending = false;
                    token.write(self.paths).map_err(|_| Error::Uncertain)?;
                    self.access = tokens.access_token;
                    Ok(())
                }
                StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED => {
                    token.expire(self.paths)?;
                    Err(Error::Expired)
                }
                StatusCode::TOO_MANY_REQUESTS => {
                    token.pending = false;
                    token.write(self.paths)?;
                    Err(Error::RateLimited)
                }
                _ => Err(Error::Uncertain),
            },
            Err(error) if proven_undelivered(&error) => {
                token.pending = false;
                token.write(self.paths)?;
                Err(Error::Network)
            }
            Err(_) => Err(Error::Uncertain),
        }
    }

    fn lock_for_renewal(&self) -> Result<File, Error> {
        loop {
            check_stop(self.stop)?;
            match config::try_token_lock(self.paths) {
                Err(Error::Busy) => {
                    if self.stop.wait(Duration::from_millis(50)) {
                        return Err(Error::Cancelled);
                    }
                }
                result => return result,
            }
        }
    }

    fn request(&mut self, path: &str, body: Option<&[u8]>) -> Result<Response<Body>, Error> {
        let response = self.send(path, body)?;
        if response.status() != StatusCode::UNAUTHORIZED {
            return Ok(response);
        }
        drop(response);
        self.renew()?;
        let response = self.send(path, body)?;
        if response.status() == StatusCode::UNAUTHORIZED {
            let _lock = config::token_lock(self.paths)?;
            self.bound_token()?.expire(self.paths)?;
            return Err(Error::Expired);
        }
        Ok(response)
    }

    fn send(&self, path: &str, body: Option<&[u8]>) -> Result<Response<Body>, Error> {
        let url = format!("{}{path}", self.base);
        let authorization = format!("Bearer {}", self.access);
        check_stop(self.stop)?;
        let response = match body {
            Some(body) => self
                .protected
                .post(url)
                .header("Authorization", authorization)
                .header("Content-Type", CONTENT_TYPE)
                .send(body),
            None => self
                .protected
                .get(url)
                .header("Authorization", authorization)
                .call(),
        };
        response.map_err(network_error)
    }

    pub(crate) fn items(&mut self) -> Result<Vec<Holding>, Error> {
        let response = self.request("/UserItems", None)?;
        if response.status() != StatusCode::OK {
            return Err(status_error(response.status()));
        }
        decode(response)
    }

    pub(crate) fn create(&mut self, prices: &[Price]) -> Result<Created, Error> {
        let body = encode(&Prices { precios: prices })?;
        let response = self.request("/Registros", Some(body.as_bytes()))?;
        if response.status() != StatusCode::CREATED {
            return Err(status_error(response.status()));
        }
        Ok(read_receipt(response).unwrap_or((None, [None; 3])))
    }
}

pub(crate) type Created = (Option<i64>, [Option<i64>; 3]);

fn read_receipt(response: Response<Body>) -> Result<Created, Error> {
    let receipt: Receipt = decode(response)?;
    Ok((
        Some(receipt.registro_id),
        [
            exact_cents(receipt.total_steam)?,
            exact_cents(receipt.total_cs_float)?,
            exact_cents(receipt.total_buff)?,
        ],
    ))
}

fn proven_undelivered(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::HostNotFound | ureq::Error::Timeout(Timeout::Resolve | Timeout::Connect) => {
            true
        }
        ureq::Error::Io(error) => matches!(
            error.kind(),
            ErrorKind::ConnectionRefused
                | ErrorKind::NetworkUnreachable
                | ErrorKind::HostUnreachable
                | ErrorKind::NetworkDown
                | ErrorKind::AddrNotAvailable
        ),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use ureq::Timeout;

    use super::{clear_secret, proven_undelivered};

    #[test]
    fn only_failures_before_the_request_is_written_prove_non_delivery() {
        let io = |kind| ureq::Error::Io(io::Error::from(kind));
        for error in [
            ureq::Error::HostNotFound,
            ureq::Error::Timeout(Timeout::Resolve),
            ureq::Error::Timeout(Timeout::Connect),
            io(io::ErrorKind::ConnectionRefused),
            io(io::ErrorKind::NetworkUnreachable),
            io(io::ErrorKind::HostUnreachable),
            io(io::ErrorKind::NetworkDown),
            io(io::ErrorKind::AddrNotAvailable),
        ] {
            assert!(proven_undelivered(&error), "{error:?}");
        }
        for error in [
            ureq::Error::Timeout(Timeout::Global),
            ureq::Error::Timeout(Timeout::SendRequest),
            ureq::Error::Timeout(Timeout::RecvResponse),
            io(io::ErrorKind::ConnectionReset),
            io(io::ErrorKind::BrokenPipe),
            io(io::ErrorKind::TimedOut),
            io(io::ErrorKind::UnexpectedEof),
            ureq::Error::ConnectionFailed,
        ] {
            assert!(!proven_undelivered(&error), "{error:?}");
        }
    }

    #[test]
    fn clearing_a_secret_keeps_its_buffer() {
        let mut secret = String::with_capacity(64);
        secret.push_str("contraseña");
        let buffer = secret.as_ptr();

        clear_secret(&mut secret);

        assert!(secret.is_empty());
        assert_eq!(secret.capacity(), 64);
        assert_eq!(secret.as_ptr(), buffer);
    }
}
