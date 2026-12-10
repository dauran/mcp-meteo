//! HTTP client for the public weather APIs the server reads:
//!
//! - Open-Meteo forecast, ensemble, previous runs and geocoding APIs (no key, JSON);
//! - geo.api.gouv.fr, to find the French département of a point (no key);
//! - the Météo-France vigilance API (`apikey` header).
//!
//! Only `GET`s. Answers are kept in memory for a few minutes: the models behind them are
//! refreshed every one to six hours, asking again sooner brings nothing.

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::{StatusCode, header};
use serde_json::Value;

use crate::config::Config;
use crate::util::{query, snippet};

#[derive(Debug)]
pub enum ApiError {
    /// The API refused the request itself (HTTP 400): a parameter or a model name it does
    /// not know.
    Invalid(String),
    /// A missing or refused API key.
    Auth(String),
    /// Anything else (network, unavailable service, unexpected payload).
    Other(String),
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Invalid(m) | ApiError::Auth(m) | ApiError::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ApiError {}

pub type Result<T> = std::result::Result<T, ApiError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    Forecast,
    Ensemble,
    PreviousRuns,
    Geocoding,
    GeoFr,
    Vigilance,
}

impl Api {
    pub const NAMES: &str = "forecast, ensemble, previous-runs, geocoding, geo-fr, vigilance";

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "forecast" => Api::Forecast,
            "ensemble" => Api::Ensemble,
            "previous-runs" => Api::PreviousRuns,
            "geocoding" => Api::Geocoding,
            "geo-fr" => Api::GeoFr,
            "vigilance" => Api::Vigilance,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Api::Forecast => "Open-Meteo forecast",
            Api::Ensemble => "Open-Meteo ensemble",
            Api::PreviousRuns => "Open-Meteo previous runs",
            Api::Geocoding => "Open-Meteo geocoding",
            Api::GeoFr => "geo.api.gouv.fr",
            Api::Vigilance => "Météo-France vigilance",
        }
    }

    /// How long an answer is reused.
    fn ttl(self) -> Duration {
        Duration::from_secs(match self {
            Api::Forecast | Api::PreviousRuns | Api::Vigilance => 10 * 60,
            Api::Ensemble => 30 * 60,
            Api::Geocoding | Api::GeoFr => 24 * 3600,
        })
    }
}

/// Entries kept at most; the oldest ones go first.
const CACHE_MAX: usize = 64;

pub struct Client {
    cfg: Config,
    http: reqwest::Client,
    /// Answers by URL. Never held across a request.
    cache: Mutex<HashMap<String, (Instant, Value)>>,
}

impl Client {
    pub fn new(cfg: Config) -> Result<Self> {
        let http = reqwest::Client::builder()
            // None of these APIs has any business redirecting a request (or a key) elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ApiError::Other(format!("cannot build the HTTP client: {e}")))?;
        Ok(Self {
            cfg,
            http,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    fn base(&self, api: Api) -> &str {
        match api {
            Api::Forecast => &self.cfg.forecast_url,
            Api::Ensemble => &self.cfg.ensemble_url,
            Api::PreviousRuns => &self.cfg.previous_runs_url,
            Api::Geocoding => &self.cfg.geocoding_url,
            Api::GeoFr => &self.cfg.geo_fr_url,
            Api::Vigilance => &self.cfg.vigilance_url,
        }
    }

    /// `GET <base><path>?<params>`, answered in JSON.
    pub async fn get(&self, api: Api, path: &str, params: &[(&str, &str)]) -> Result<Value> {
        let mut url = format!("{}{path}", self.base(api));
        if !params.is_empty() {
            url.push('?');
            url.push_str(&query(params));
        }
        if let Some(value) = self.cached(&url, api.ttl()) {
            return Ok(value);
        }

        let label = api.label();
        let mut request = self
            .http
            .get(&url)
            .timeout(Duration::from_secs(self.cfg.timeout_secs))
            .header(header::ACCEPT, "application/json")
            .header(header::USER_AGENT, &self.cfg.user_agent);
        if api == Api::Vigilance {
            let key = self.cfg.meteofrance_api_key.as_deref().ok_or_else(|| {
                ApiError::Auth(
                    "no Météo-France API key: the vigilance alerts need one (free, see the \
                     README), given as METEOFRANCE_API_KEY or in the extension's settings"
                        .into(),
                )
            })?;
            // The key travels in a header, never in the URL.
            request = request.header("apikey", key);
        }
        let resp = request
            .send()
            .await
            .map_err(|e| ApiError::Other(format!("{label} request: {}", e.without_url())))?;
        let status = resp.status();
        let text = resp
            .text()
            .await
            .map_err(|e| ApiError::Other(format!("{label} response: {}", e.without_url())))?;
        let value = interpret(label, status, &text)?;
        self.store(url, value.clone());
        Ok(value)
    }

    fn cached(&self, url: &str, ttl: Duration) -> Option<Value> {
        let cache = self.cache.lock().ok()?;
        let (at, value) = cache.get(url)?;
        (at.elapsed() < ttl).then(|| value.clone())
    }

    fn store(&self, url: String, value: Value) {
        let Ok(mut cache) = self.cache.lock() else {
            return;
        };
        if cache.len() >= CACHE_MAX
            && let Some(oldest) = cache
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone())
        {
            cache.remove(&oldest);
        }
        cache.insert(url, (Instant::now(), value));
    }
}

/// What one answer means.
fn interpret(label: &str, status: StatusCode, text: &str) -> Result<Value> {
    let json: Option<Value> = serde_json::from_str(text).ok();
    // Open-Meteo: `{"error": true, "reason": "…"}`.
    let reason = json
        .as_ref()
        .and_then(|v| v.get("reason").or_else(|| v.get("message")))
        .and_then(Value::as_str)
        .map(|r| snippet(r, 200));
    match status {
        s if s.is_success() => json
            .ok_or_else(|| ApiError::Other(format!("{label}: not JSON ({})", snippet(text, 120)))),
        StatusCode::BAD_REQUEST => Err(ApiError::Invalid(format!(
            "{label} refused the request: {}",
            reason.unwrap_or_else(|| snippet(text, 200))
        ))),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ApiError::Auth(format!(
            "{label} refused the API key (HTTP {}): check it, and that it is subscribed to \
             this API",
            status.as_u16()
        ))),
        StatusCode::TOO_MANY_REQUESTS => Err(ApiError::Other(format!(
            "{label}: too many requests, try again later"
        ))),
        s => Err(ApiError::Other(format!(
            "{label}: HTTP {}{}",
            s.as_u16(),
            reason.map(|r| format!(" ({r})")).unwrap_or_default()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_answers() {
        let ok = interpret("X", StatusCode::OK, r#"{"a":1}"#).unwrap();
        assert_eq!(ok["a"], 1);
        let e = interpret("X", StatusCode::OK, "<html>").unwrap_err();
        assert!(matches!(e, ApiError::Other(_)));
        let e = interpret(
            "X",
            StatusCode::BAD_REQUEST,
            r#"{"error":true,"reason":"Invalid value nope"}"#,
        )
        .unwrap_err();
        assert!(matches!(&e, ApiError::Invalid(m) if m.contains("Invalid value nope")));
        let e = interpret("X", StatusCode::UNAUTHORIZED, "").unwrap_err();
        assert!(matches!(e, ApiError::Auth(_)));
        let e = interpret("X", StatusCode::BAD_GATEWAY, "oops").unwrap_err();
        assert!(e.to_string().contains("HTTP 502"));
    }
}
