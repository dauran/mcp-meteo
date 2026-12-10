//! Runtime configuration. The binary reads it once from the environment
//! (`Config::from_env`); a host that embeds the library starts from `Config::default()`
//! and sets the fields itself.
//!
//! Nothing is required. A default place and a Météo-France API key are optional, and both
//! stay out of the repository: they come from the environment (in Claude Desktop, from the
//! extension's settings).

use std::env;

pub const DEFAULT_FORECAST_URL: &str = "https://api.open-meteo.com";
pub const DEFAULT_ENSEMBLE_URL: &str = "https://ensemble-api.open-meteo.com";
/// Forecasts as they were issued one to seven days before (Open-Meteo "previous runs").
pub const DEFAULT_PREVIOUS_RUNS_URL: &str = "https://previous-runs-api.open-meteo.com";
pub const DEFAULT_GEOCODING_URL: &str = "https://geocoding-api.open-meteo.com";
/// The French administrative geography API: which département a point is in.
pub const DEFAULT_GEO_FR_URL: &str = "https://geo.api.gouv.fr";
pub const DEFAULT_VIGILANCE_URL: &str = "https://public-api.meteofrance.fr/public/DPVigilance/v1";

/// Deterministic models that are cross-checked, as Open-Meteo names them. Each one is a
/// different model chain: listing both a `seamless` chain and one of its members would
/// count the same run twice.
pub const DEFAULT_MODELS: &str =
    "meteofrance_seamless,icon_seamless,ecmwf_ifs025,gfs_seamless,ukmo_seamless";
/// Ensembles whose members give the percentiles. `a|b` lists the names to try for one
/// ensemble, in order: Open-Meteo renamed its ensemble models over time.
pub const DEFAULT_ENSEMBLES: &str =
    "ecmwf_ifs025_ensemble|ecmwf_ifs025,dwd_icon_seamless_eps|icon_seamless";

#[derive(Debug, Clone)]
pub struct Config {
    pub forecast_url: String,
    pub ensemble_url: String,
    pub previous_runs_url: String,
    pub geocoding_url: String,
    pub geo_fr_url: String,
    pub vigilance_url: String,
    /// `METEOFRANCE_API_KEY`: needed by the vigilance alerts only.
    pub meteofrance_api_key: Option<String>,
    /// `METEO_DEFAULT_PLACE`: the place used when a tool is called without one.
    pub default_place: Option<String>,
    pub models: Vec<String>,
    /// For each ensemble, the model names to try.
    pub ensembles: Vec<Vec<String>>,
    /// `METEO_SOLAR_ARRAYS`: the user's solar panels, as `solar::parse_arrays` reads them.
    pub solar_arrays: Option<String>,
    /// `METEO_SOLAR_PERFORMANCE_RATIO`: share of the panels' rated output that reaches
    /// the meter.
    pub solar_ratio: f64,
    /// `METEO_SOLAR_MAX_KW`: what the inverter lets through at most.
    pub solar_max_kw: Option<f64>,
    /// `METEO_SOLAR_MODEL`: the model `get_solar` takes its value from, instead of the
    /// median of all of them.
    pub solar_model: Option<String>,
    pub user_agent: String,
    pub timeout_secs: u64,
}

impl Default for Config {
    /// The settings of a server started with an empty environment: no default place, no
    /// key, no panels.
    fn default() -> Self {
        Self {
            forecast_url: DEFAULT_FORECAST_URL.to_owned(),
            ensemble_url: DEFAULT_ENSEMBLE_URL.to_owned(),
            previous_runs_url: DEFAULT_PREVIOUS_RUNS_URL.to_owned(),
            geocoding_url: DEFAULT_GEOCODING_URL.to_owned(),
            geo_fr_url: DEFAULT_GEO_FR_URL.to_owned(),
            vigilance_url: DEFAULT_VIGILANCE_URL.to_owned(),
            meteofrance_api_key: None,
            default_place: None,
            models: list(DEFAULT_MODELS),
            ensembles: ensembles(DEFAULT_ENSEMBLES),
            solar_arrays: None,
            solar_ratio: crate::solar::DEFAULT_PERFORMANCE_RATIO,
            solar_max_kw: None,
            solar_model: None,
            user_agent: concat!("mcp-meteo/", env!("CARGO_PKG_VERSION")).into(),
            timeout_secs: 20,
        }
    }
}

impl Config {
    pub fn from_env() -> Self {
        let url = |name: &str, default: &str| {
            var(name)
                .unwrap_or_else(|| default.to_owned())
                .trim_end_matches('/')
                .to_owned()
        };
        Self {
            forecast_url: url("METEO_FORECAST_URL", DEFAULT_FORECAST_URL),
            ensemble_url: url("METEO_ENSEMBLE_URL", DEFAULT_ENSEMBLE_URL),
            previous_runs_url: url("METEO_PREVIOUS_RUNS_URL", DEFAULT_PREVIOUS_RUNS_URL),
            geocoding_url: url("METEO_GEOCODING_URL", DEFAULT_GEOCODING_URL),
            geo_fr_url: url("METEO_GEO_FR_URL", DEFAULT_GEO_FR_URL),
            vigilance_url: url("METEO_VIGILANCE_URL", DEFAULT_VIGILANCE_URL),
            meteofrance_api_key: var("METEOFRANCE_API_KEY"),
            default_place: var("METEO_DEFAULT_PLACE"),
            models: list(&var("METEO_MODELS").unwrap_or_else(|| DEFAULT_MODELS.to_owned())),
            ensembles: ensembles(
                &var("METEO_ENSEMBLE_MODELS").unwrap_or_else(|| DEFAULT_ENSEMBLES.to_owned()),
            ),
            solar_arrays: var("METEO_SOLAR_ARRAYS"),
            solar_ratio: var("METEO_SOLAR_PERFORMANCE_RATIO")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|r| (0.1..=1.0).contains(r))
                .unwrap_or(crate::solar::DEFAULT_PERFORMANCE_RATIO),
            solar_max_kw: var("METEO_SOLAR_MAX_KW")
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|kw| *kw > 0.0),
            solar_model: var("METEO_SOLAR_MODEL"),
            user_agent: var("METEO_USER_AGENT")
                .unwrap_or_else(|| concat!("mcp-meteo/", env!("CARGO_PKG_VERSION")).into()),
            timeout_secs: var("METEO_TIMEOUT_SECS")
                .and_then(|v| v.parse().ok())
                .unwrap_or(20),
        }
    }
}

fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `a|b,c`: two ensembles, the first one under two possible names. `none` disables them.
pub fn ensembles(text: &str) -> Vec<Vec<String>> {
    if matches!(text.trim().to_ascii_lowercase().as_str(), "none" | "off") {
        return Vec::new();
    }
    list(text)
        .iter()
        .map(|names| {
            names
                .split('|')
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|names| !names.is_empty())
        .collect()
}

fn var(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        // An unset optional field of a Claude Desktop extension may arrive as the raw
        // `${user_config.x}` placeholder: treat it as unset.
        .filter(|v| !v.is_empty() && !v.starts_with("${"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_the_empty_environment() {
        let cfg = Config::default();
        assert_eq!(cfg.models.len(), 5);
        assert_eq!(cfg.ensembles.len(), 2);
        assert!(cfg.default_place.is_none() && cfg.meteofrance_api_key.is_none());
        assert_eq!(cfg.forecast_url, DEFAULT_FORECAST_URL);
    }

    #[test]
    fn parses_ensemble_alternatives() {
        assert_eq!(
            ensembles("a|b, c"),
            vec![vec!["a".to_owned(), "b".to_owned()], vec!["c".to_owned()]]
        );
        assert!(ensembles("none").is_empty());
        assert_eq!(ensembles(DEFAULT_ENSEMBLES).len(), 2);
    }
}
