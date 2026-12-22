use std::{
    collections::{HashMap, hash_map::Entry},
    thread,
    time::{Duration, Instant},
};

use rust_decimal::{Decimal, RoundingStrategy};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

use crate::{
    api::{self, check_stop},
    config::Error,
    stop::Stop,
};

const STEAM_INTERVAL: Duration = Duration::from_millis(3400);
const STEAM_RATE_DELAY: Duration = Duration::from_secs(65);
const RETRY_DELAY: Duration = Duration::from_secs(5);
const FEED_TIMEOUT: Duration = Duration::from_secs(30);
const STEAM_TIMEOUT: Duration = Duration::from_secs(15);
const FEED_LIMIT: u64 = 32 * 1024 * 1024;
const ENTRY_LIMIT: usize = 200_000;
const STEAM_CUTOFF: u32 = 2;

#[derive(Clone, Copy)]
pub(crate) struct Pacing {
    pub(crate) interval: Duration,
    pub(crate) rate_delay: Duration,
    pub(crate) retry_delay: Duration,
}

impl Pacing {
    pub(crate) const LIVE: Self = Self {
        interval: STEAM_INTERVAL,
        rate_delay: STEAM_RATE_DELAY,
        retry_delay: RETRY_DELAY,
    };
}

pub(crate) struct MarketUrls<'a> {
    pub(crate) steam: &'a str,
    pub(crate) rate: &'a str,
    pub(crate) cs_float: &'a str,
    pub(crate) buff: &'a str,
    pub(crate) pacing: Pacing,
}

impl MarketUrls<'static> {
    pub(crate) const LIVE: Self = Self {
        steam: "https://steamcommunity.com/market/priceoverview/",
        rate: "https://csfloat.com/api/v1/meta/exchange-rates",
        cs_float: "https://csfloat.com/api/v1/listings/price-list",
        buff: "https://prices.csgotrader.app/latest/buff163.json",
        pacing: Pacing::LIVE,
    };
}

#[derive(Debug, PartialEq, Eq)]
enum FetchError {
    Cancelled,
    Status(u16),
    Network,
    Invalid,
}

impl FetchError {
    fn from_transport(error: ureq::Error) -> Self {
        match error {
            ureq::Error::BodyExceedsLimit(_) | ureq::Error::Decompress(..) => Self::Invalid,
            _ => Self::Network,
        }
    }

    fn buff_retry(&self) -> bool {
        matches!(self, Self::Network | Self::Status(500..=599))
    }
}

fn wait(stop: &Stop, duration: Duration) -> Result<(), Error> {
    if stop.wait(duration) {
        return Err(Error::Cancelled);
    }
    Ok(())
}

enum Reply {
    Answered,
    Rejected,
    Neutral,
}

impl Reply {
    fn of(answered: bool, failures: u32) -> Self {
        if answered {
            Self::Answered
        } else if failures == 0 {
            Self::Rejected
        } else {
            Self::Neutral
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SteamPrice {
    pub(crate) eur: Option<Decimal>,
    pub(crate) warning: bool,
}

impl SteamPrice {
    const MISSING: Self = Self {
        eur: None,
        warning: true,
    };
}

pub(crate) struct Steam<'a> {
    url: &'a str,
    pacing: Pacing,
    agent: ureq::Agent,
    last_start: Instant,
    rejected: u32,
}

impl<'a> Steam<'a> {
    pub(crate) fn new(url: &'a str, pacing: Pacing) -> Self {
        Self {
            url,
            pacing,
            agent: api::agent(STEAM_TIMEOUT, true),
            last_start: Instant::now(),
            rejected: 0,
        }
    }

    pub(crate) fn cut_off(&self) -> bool {
        self.rejected >= STEAM_CUTOFF
    }

    fn send(
        &mut self,
        name: &str,
        stop: &Stop,
    ) -> Result<ureq::http::Response<ureq::Body>, FetchError> {
        let request = self
            .agent
            .get(self.url)
            .header("Accept-Language", "es-ES,es;q=0.9")
            .query("country", "ES")
            .query("currency", "3")
            .query("appid", "730")
            .query("market_hash_name", name);
        wait(
            stop,
            self.pacing
                .interval
                .saturating_sub(self.last_start.elapsed()),
        )
        .map_err(|_| FetchError::Cancelled)?;
        check_stop(stop).map_err(|_| FetchError::Cancelled)?;
        self.last_start = Instant::now();
        request.call().map_err(FetchError::from_transport)
    }

    fn fetch(&mut self, name: &str, stop: &Stop) -> Result<Vec<u8>, FetchError> {
        let response = self.send(name, stop)?;
        if !response.status().is_success() {
            return Err(FetchError::Status(response.status().as_u16()));
        }
        api::read_body(response, api::DEFAULT_BODY_LIMIT).map_err(FetchError::from_transport)
    }

    pub(crate) fn price(&mut self, name: &str, stop: &Stop) -> Result<SteamPrice, Error> {
        let (price, reply) = self.attempts(name, stop)?;
        self.rejected = match reply {
            Reply::Answered => 0,
            Reply::Rejected => self.rejected + 1,
            Reply::Neutral => self.rejected,
        };
        Ok(price)
    }

    fn attempts(&mut self, name: &str, stop: &Stop) -> Result<(SteamPrice, Reply), Error> {
        let mut rate_waits = 0;
        let mut failures = 0;
        let mut answered = false;
        loop {
            let result = self.fetch(name, stop);
            check_stop(stop)?;
            match result {
                Ok(body) => return Ok((parse_steam(&body), Reply::Answered)),
                Err(FetchError::Cancelled) => return Err(Error::Cancelled),
                Err(FetchError::Invalid) => return Ok((SteamPrice::MISSING, Reply::Answered)),
                Err(FetchError::Status(429)) => {
                    if rate_waits == 3 {
                        return Ok((SteamPrice::MISSING, Reply::of(answered, failures)));
                    }
                    rate_waits += 1;
                    wait(stop, self.pacing.rate_delay)?;
                }
                Err(error @ (FetchError::Status(_) | FetchError::Network)) => {
                    answered |= error != FetchError::Network;
                    failures += 1;
                    if failures == 3 {
                        return Ok((SteamPrice::MISSING, Reply::of(answered, failures)));
                    }
                    wait(stop, self.pacing.retry_delay)?;
                }
            }
        }
    }
}

fn parse_steam(body: &[u8]) -> SteamPrice {
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return SteamPrice::MISSING;
    };
    if let Some(lowest) = steam_decimal(&value["lowest_price"]) {
        let eur = normalize(lowest);
        return SteamPrice {
            eur,
            warning: eur.is_none(),
        };
    }
    SteamPrice {
        eur: steam_decimal(&value["median_price"]).and_then(normalize),
        warning: true,
    }
}

fn steam_decimal(value: &Value) -> Option<Decimal> {
    let price: String = value
        .as_str()?
        .chars()
        .filter(|ch| ch.is_ascii_digit() || matches!(ch, ',' | '.' | '-'))
        .collect();
    let price = price.replace("--", "00").replace('.', "").replace(',', ".");
    if price.ends_with('-') {
        return None;
    }
    let price = Decimal::from_str_exact(&price).ok()?;
    (price > Decimal::ZERO).then_some(price)
}

fn normalize(price: Decimal) -> Option<Decimal> {
    let rounded = price.round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven);
    (Decimal::new(1, 2)..=Decimal::new(9_999_999_999, 2))
        .contains(&rounded)
        .then_some(rounded)
}

fn to_eur(usd: Decimal, eur: Decimal) -> Option<Decimal> {
    usd.checked_mul(eur).and_then(normalize)
}

fn download(url: &str, stop: &Stop) -> Result<Vec<u8>, FetchError> {
    let agent = api::agent(FEED_TIMEOUT, false);
    check_stop(stop).map_err(|_| FetchError::Cancelled)?;
    let response = agent.get(url).call().map_err(FetchError::from_transport)?;
    let status = response.status();
    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }
    api::read_body(response, FEED_LIMIT).map_err(FetchError::from_transport)
}

fn download_buff(url: &str, stop: &Stop) -> Result<Vec<u8>, FetchError> {
    match download(url, stop) {
        Err(error) if error.buff_retry() => {
            wait(stop, RETRY_DELAY).map_err(|_| FetchError::Cancelled)?;
            download(url, stop)
        }
        result => result,
    }
}

fn positive_number(value: &Value) -> Option<Decimal> {
    api::json_decimal(value.as_number()?).filter(|price| *price > Decimal::ZERO)
}

fn parse_rate(body: &[u8]) -> Result<Decimal, FetchError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| FetchError::Invalid)?;
    positive_number(&value["data"]["eur"]).ok_or(FetchError::Invalid)
}

type RawPrices = Vec<(String, Decimal)>;

enum FeedKind {
    CsFloat,
    Buff,
}

struct FeedParser<'a> {
    kind: FeedKind,
    stop: &'a Stop,
}

impl FeedParser<'_> {
    fn retain<E: de::Error>(
        &self,
        prices: &mut RawPrices,
        name: String,
        price: Decimal,
    ) -> Result<(), E> {
        if prices.len() == ENTRY_LIMIT {
            return Err(E::custom("feed entry limit"));
        }
        prices.push((name, price));
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for FeedParser<'_> {
    type Value = RawPrices;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<RawPrices, D::Error> {
        match self.kind {
            FeedKind::CsFloat => deserializer.deserialize_seq(self),
            FeedKind::Buff => deserializer.deserialize_map(self),
        }
    }
}

impl<'de> Visitor<'de> for FeedParser<'_> {
    type Value = RawPrices;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a market price list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<RawPrices, A::Error> {
        let mut prices = Vec::new();
        while let Some(value) = entries.next_element::<Value>()? {
            if self.stop.requested() {
                return Err(de::Error::custom("cancelled"));
            }
            if let Some(name) = value["market_hash_name"].as_str()
                && let Some(cents) = positive_number(&value["min_price"])
            {
                self.retain(&mut prices, name.to_owned(), cents / Decimal::ONE_HUNDRED)?;
            }
        }
        Ok(prices)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<RawPrices, A::Error> {
        let mut prices = Vec::new();
        while let Some((name, value)) = entries.next_entry::<String, Value>()? {
            if self.stop.requested() {
                return Err(de::Error::custom("cancelled"));
            }
            if let Some(price) = positive_number(&value["starting_at"]["price"]) {
                self.retain(&mut prices, name, price)?;
            }
        }
        Ok(prices)
    }
}

fn parse_list(body: &[u8], kind: FeedKind, stop: &Stop) -> Result<RawPrices, FetchError> {
    let mut deserializer = serde_json::Deserializer::from_slice(body);
    let result = FeedParser { kind, stop }
        .deserialize(&mut deserializer)
        .and_then(|prices| deserializer.end().map(|()| prices));
    check_stop(stop).map_err(|_| FetchError::Cancelled)?;
    result.map_err(|_| FetchError::Invalid)
}

fn folded_name(name: &str) -> String {
    name.chars()
        .map(|ch| {
            let mut uppercase = ch.to_uppercase();
            let first = uppercase.next().unwrap_or(ch);
            if uppercase.next().is_none() {
                first
            } else {
                ch
            }
        })
        .collect()
}

struct PriceIndex {
    exact: HashMap<String, Decimal>,
    folded: HashMap<String, Option<Decimal>>,
}

impl PriceIndex {
    fn new(raw_prices: RawPrices, rate: Decimal, stop: &Stop) -> Result<Self, Error> {
        let mut exact = HashMap::new();
        let mut folded = HashMap::new();
        for (name, usd) in raw_prices {
            check_stop(stop)?;
            let name = name.trim();
            if let Some(price) = to_eur(usd, rate)
                && !name.is_empty()
                && let Entry::Vacant(slot) = exact.entry(name.to_owned())
            {
                slot.insert(price);
                folded
                    .entry(folded_name(name))
                    .and_modify(|previous| *previous = None)
                    .or_insert(Some(price));
            }
        }
        Ok(Self { exact, folded })
    }

    fn find(&self, name: &str) -> Option<Decimal> {
        let name = name.trim();
        self.exact
            .get(name)
            .copied()
            .or_else(|| self.folded.get(&folded_name(name)).copied().flatten())
    }
}

pub(crate) struct Feeds {
    cs_float: Option<PriceIndex>,
    buff: Option<PriceIndex>,
    pub(crate) warnings: [u32; 2],
}

impl Feeds {
    pub(crate) fn fetch(urls: &MarketUrls<'_>, stop: &Stop) -> Result<Self, Error> {
        check_stop(stop)?;
        let (rate, cs_float, buff) = thread::scope(|scope| -> std::io::Result<_> {
            let rate = thread::Builder::new().spawn_scoped(scope, || {
                download(urls.rate, stop).and_then(|body| parse_rate(&body))
            })?;
            let cs_float = thread::Builder::new().spawn_scoped(scope, || {
                download(urls.cs_float, stop)
                    .and_then(|body| parse_list(&body, FeedKind::CsFloat, stop))
            })?;
            let buff = thread::Builder::new().spawn_scoped(scope, || {
                download_buff(urls.buff, stop)
                    .and_then(|body| parse_list(&body, FeedKind::Buff, stop))
            })?;
            Ok((rate.join(), cs_float.join(), buff.join()))
        })
        .map_err(|_| Error::Service)?;
        check_stop(stop)?;
        let rate = rate.map_err(|_| Error::Network)?.ok();
        let cs_float = cs_float.map_err(|_| Error::Network)?.ok();
        let buff = buff.map_err(|_| Error::Network)?.ok();
        let warnings = [
            u32::from(rate.is_none()) + u32::from(cs_float.is_none()),
            u32::from(rate.is_none()) + u32::from(buff.is_none()),
        ];
        let cs_float = cs_float
            .zip(rate)
            .map(|(raw, rate)| PriceIndex::new(raw, rate, stop))
            .transpose()?;
        let buff = buff
            .zip(rate)
            .map(|(raw, rate)| PriceIndex::new(raw, rate, stop))
            .transpose()?;
        Ok(Self {
            cs_float,
            buff,
            warnings,
        })
    }

    pub(crate) fn prices(&self, name: &str) -> [Option<Decimal>; 2] {
        [
            self.cs_float.as_ref().and_then(|index| index.find(name)),
            self.buff.as_ref().and_then(|index| index.find(name)),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(value: &str) -> Decimal {
        Decimal::from_str_exact(value).unwrap()
    }

    #[test]
    fn steam_lowest_price_controls_fallback_and_normalization() {
        for (body, expected, warning) in [
            (
                r#"{"success":false,"lowest_price":"1.234,56€","median_price":"8,00€"}"#,
                Some("1234.56"),
                false,
            ),
            (r#"{"lowest_price":"1,--€"}"#, Some("1.00"), false),
            (r#"{"lowest_price":"1,005 €"}"#, Some("1.00"), false),
            (r#"{"lowest_price":"1,015 €"}"#, Some("1.02"), false),
            (
                r#"{"lowest_price":"-1,22 €","median_price":"2,50 €"}"#,
                Some("2.50"),
                true,
            ),
            (
                r#"{"lowest_price":"1,22- €","median_price":"2,50 €"}"#,
                Some("2.50"),
                true,
            ),
            (
                r#"{"lowest_price":2.5,"median_price":"3,50 €"}"#,
                Some("3.50"),
                true,
            ),
            (
                r#"{"lowest_price":"0 €","median_price":"3,25 €"}"#,
                Some("3.25"),
                true,
            ),
            (
                r#"{"lowest_price":"0,005 €","median_price":"3,25 €"}"#,
                None,
                true,
            ),
            (r#"{"lowest_price":"100.000.000,00 €"}"#, None, true),
            (r#"{"median_price":null}"#, None, true),
            ("[]", None, true),
            ("null", None, true),
            ("{", None, true),
        ] {
            assert_eq!(
                parse_steam(body.as_bytes()),
                SteamPrice {
                    eur: expected.map(decimal),
                    warning
                }
            );
        }
    }

    #[test]
    fn decimal_conversion_uses_midpoint_to_even_and_eur_bounds() {
        for (usd, eur, expected) in [
            ("1", "0.925", Some("0.92")),
            ("1", "0.935", Some("0.94")),
            ("0.005", "1", None),
            ("0.0051", "1", Some("0.01")),
            ("99999999.994", "1", Some("99999999.99")),
            ("99999999.995", "1", None),
            ("79228162514264337593543950335", "2", None),
        ] {
            assert_eq!(to_eur(decimal(usd), decimal(eur)), expected.map(decimal));
        }
        assert_eq!(
            parse_rate(br#"{"data":{"eur":9.2e-1}}"#),
            Ok(decimal("0.92"))
        );
        assert_eq!(
            parse_rate(br#"{"data":{"eur":"0.92"}}"#),
            Err(FetchError::Invalid)
        );
        assert_eq!(
            parse_rate(br#"{"data":{"eur":0}}"#),
            Err(FetchError::Invalid)
        );
    }

    #[test]
    fn only_a_unique_folded_name_matches_after_exact_lookup() {
        let stop = Stop::default();
        let body = br#"[
            {"market_hash_name":" Sticker | NiKo ","min_price":1234},
            {"market_hash_name":"Sticker | NiKo","min_price":900},
            {"market_hash_name":"Sticker | niko","min_price":200},
            {"market_hash_name":"Other","min_price":"100"},
            {"market_hash_name":"Other ","min_price":250},
            {"market_hash_name":"ZERO","min_price":0},
            {"market_hash_name":"No  changes","min_price":300}
        ]"#;
        let raw = parse_list(body, FeedKind::CsFloat, &stop).unwrap();
        assert_eq!(raw.len(), 5);
        let index = PriceIndex::new(raw, decimal("0.92"), &stop).unwrap();
        assert_eq!(index.find("Sticker | NiKo"), Some(decimal("11.35")));
        assert_eq!(index.find("Sticker | niko"), Some(decimal("1.84")));
        assert_eq!(index.find("Sticker | NIKO"), None);
        assert_eq!(index.find(" OTHER "), Some(decimal("2.30")));
        assert_eq!(index.find("NO CHANGES"), None);
        assert_eq!(index.find("No  changes"), Some(decimal("2.76")));
    }

    #[test]
    fn buff_preserves_first_valid_duplicate_in_document_order() {
        let stop = Stop::default();
        let body = br#"{
            "Same":{"starting_at":{"price":"9"}},
            "Same":{"starting_at":{"price":0.001}},
            "Same":{"starting_at":{"price":12.345}},
            "Same":{"starting_at":{"price":8}}
        }"#;
        let raw = parse_list(body, FeedKind::Buff, &stop).unwrap();
        let index = PriceIndex::new(raw, Decimal::ONE, &stop).unwrap();
        assert_eq!(index.find("same"), Some(decimal("12.34")));
        assert_eq!(
            parse_list(b"[]", FeedKind::Buff, &stop),
            Err(FetchError::Invalid)
        );
        assert_eq!(
            parse_list(b"{} trailing", FeedKind::Buff, &stop),
            Err(FetchError::Invalid)
        );
    }

    #[test]
    fn rejects_feeds_that_exceed_the_valid_entry_limit() {
        let stop = Stop::default();
        let entry = r#"{"market_hash_name":"x","min_price":1},"#;
        let body = format!("[{}null]", entry.repeat(ENTRY_LIMIT));
        assert_eq!(
            parse_list(body.as_bytes(), FeedKind::CsFloat, &stop)
                .unwrap()
                .len(),
            ENTRY_LIMIT
        );
        let body = format!("[{}null]", entry.repeat(ENTRY_LIMIT + 1));
        assert_eq!(
            parse_list(body.as_bytes(), FeedKind::CsFloat, &stop),
            Err(FetchError::Invalid)
        );
    }

    #[expect(deprecated, reason = "ADR-0014 keeps the ring provider")]
    fn install_live_tls() {
        assert!(
            rustls::crypto::ring::default_provider()
                .install_default()
                .is_ok()
                || rustls::crypto::CryptoProvider::get_default().is_some()
        );
    }

    #[test]
    #[ignore]
    fn live_steam() {
        install_live_tls();
        let stop = Stop::default();
        let mut steam = Steam::new(MarketUrls::LIVE.steam, Pacing::LIVE);
        let mut successful = 0;
        for (index, item) in [
            "AK-47 | Redline (Field-Tested)",
            "AWP | Asiimov (Field-Tested)",
            "USP-S | Cortex (Field-Tested)",
        ]
        .into_iter()
        .enumerate()
        {
            match steam.send(item, &stop) {
                Ok(response) => {
                    let status = response.status();
                    let body = api::read_body(response, api::DEFAULT_BODY_LIMIT);
                    let parsed = body
                        .as_ref()
                        .is_ok_and(|body| parse_steam(body).eur.is_some());
                    let null = body.as_ref().is_ok_and(|body| {
                        serde_json::from_slice::<Value>(body).is_ok_and(|value| value.is_null())
                    });
                    eprintln!(
                        "Steam {} HTTP {} parsed={parsed} null={null}",
                        index + 1,
                        status.as_u16()
                    );
                    successful += usize::from(status.as_u16() == 200 && parsed);
                    if status.as_u16() == 429 && index < 2 {
                        wait(&stop, STEAM_RATE_DELAY).unwrap();
                    }
                }
                Err(error) => eprintln!("Steam {} {error:?}", index + 1),
            }
        }
        assert_eq!(successful, 3);
    }

    #[test]
    #[ignore]
    fn live_market_feeds() {
        install_live_tls();
        let stop = Stop::default();
        let urls = MarketUrls::LIVE;
        let rate = download(urls.rate, &stop).and_then(|body| parse_rate(&body));
        let cs_float = download(urls.cs_float, &stop)
            .and_then(|body| parse_list(&body, FeedKind::CsFloat, &stop));
        let buff =
            download(urls.buff, &stop).and_then(|body| parse_list(&body, FeedKind::Buff, &stop));
        for (source, outcome) in [
            ("CSFloat exchange-rates", rate.as_ref().map(|_| 1)),
            (
                "CSFloat price-list",
                cs_float.as_ref().map(|prices| prices.len()),
            ),
            ("Buff csgotrader", buff.as_ref().map(|prices| prices.len())),
        ] {
            eprintln!("{source} {outcome:?}");
        }
        assert!(rate.is_ok());
        assert!(cs_float.is_ok_and(|prices| !prices.is_empty()));
        assert!(buff.is_ok_and(|prices| !prices.is_empty()));
    }
}
