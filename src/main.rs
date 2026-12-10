//! mcp-meteo: a small local MCP server (stdio) for weather forecasts from public data.

mod client;
mod config;
mod forecast;
#[cfg(test)]
mod mock;
mod place;
mod server;
mod solar;
mod util;
mod vigilance;

use rmcp::{ServiceExt, transport::stdio};

use crate::{
    client::{Api, Client},
    config::Config,
    server::{ForecastParams, MeteoServer},
};

const HELP: &str = concat!(
    "mcp-meteo ",
    env!("CARGO_PKG_VERSION"),
    "\n\n",
    "Local MCP server (stdio) for weather forecasts: several public models cross-checked\n",
    "through Open-Meteo, ensemble spreads, Météo-France vigilance alerts.\n",
    "Without options, speaks the Model Context Protocol on stdin/stdout.\n\n",
    "Options:\n",
    "  --check [place]        print the settings and today's forecast for the place (or the\n",
    "                         default one): shows which models and ensembles answer\n",
    "  --tool <name> [json]   run a tool as an MCP client would, e.g.\n",
    "                         --tool get_forecast '{\"place\":\"Lyon\",\"days\":5}'\n",
    "  --call <api> <path> [k=v]…  raw GET on one of the APIs, prints the JSON, e.g.\n",
    "                         --call forecast /v1/forecast latitude=48.85 longitude=2.35 \\\n",
    "                                current=temperature_2m\n",
    "                         apis: forecast, ensemble, geocoding, geo-fr, vigilance\n",
    "  --version              print version\n\n",
    "Environment (all optional):\n",
    "  METEO_DEFAULT_PLACE    place used when a tool gets none: a name or \"lat,lon\"\n",
    "  METEOFRANCE_API_KEY    Météo-France API key, for the vigilance alerts only\n",
    "  METEO_MODELS           models to cross-check, comma-separated Open-Meteo names\n",
    "  METEO_ENSEMBLE_MODELS  ensembles, comma-separated; a|b tries a then b; none disables\n",
    "  METEO_SOLAR_ARRAYS     solar panels for get_solar: \"[name:]kWp:tilt:azimuth, …\",\n",
    "                         azimuth in degrees from south (east negative) or S, E, W…\n",
    "  METEO_SOLAR_PERFORMANCE_RATIO  share of the rated output that is produced (0.8)\n",
    "  METEO_SOLAR_MAX_KW     inverter limit, in kW (default: none)\n",
    "  METEO_SOLAR_MODEL      model get_solar takes its value from, one of METEO_MODELS\n",
    "                         (default: the median of all of them)\n",
    "  METEO_TIMEOUT_SECS     HTTP timeout (default: 20)\n",
    "  METEO_USER_AGENT       User-Agent (default: mcp-meteo/<version>)\n",
    "  METEO_FORECAST_URL, METEO_ENSEMBLE_URL, METEO_PREVIOUS_RUNS_URL,\n",
    "  METEO_GEOCODING_URL, METEO_GEO_FR_URL,\n",
    "  METEO_VIGILANCE_URL    base URLs of the APIs\n",
);

fn main() {
    if let Err(e) = run() {
        eprintln!("mcp-meteo: {e}");
        std::process::exit(1);
    }
}

type CliResult = Result<(), Box<dyn std::error::Error>>;

fn run() -> CliResult {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("-h" | "--help") => {
            print!("{HELP}");
            return Ok(());
        }
        Some("-V" | "--version") => {
            println!("mcp-meteo {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--check" | "--tool" | "--call") | None => {}
        Some(a) => return Err(format!("unknown option {a} (see --help)").into()),
    }

    if !args.is_empty() {
        // CLI modes: die quietly on a closed pipe (`… | head`) like any Unix tool, instead
        // of panicking in println! (which aborts with panic = "abort"). Server mode keeps
        // Rust's default (SIGPIPE ignored, write errors handled).
        // SAFETY: called before any thread is spawned; only resets a signal disposition.
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }

    // Single-threaded runtime: the server mostly waits on stdin and on the weather APIs.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let client = Client::new(Config::from_env())?;
        match args.first().map(String::as_str) {
            Some("--check") => check(&client, args.get(1).map(String::as_str)).await,
            Some("--tool") => tool(&client, &args[1..]).await,
            Some("--call") => call(&client, &args[1..]).await,
            _ => {
                // Nothing is fetched before the first tool call.
                let service = MeteoServer::new(client).serve(stdio()).await?;
                service.waiting().await?;
                Ok(())
            }
        }
    })
}

/// `--check`: sanity test from a terminal, before wiring the server into a client. The
/// `sources` of the forecast say which models and ensembles answered.
async fn check(client: &Client, place: Option<&str>) -> CliResult {
    let cfg = client.config();
    eprintln!(
        "default place: {}",
        if cfg.default_place.is_some() {
            "set (METEO_DEFAULT_PLACE)"
        } else {
            "none"
        }
    );
    eprintln!(
        "Météo-France API key: {}",
        if cfg.meteofrance_api_key.is_some() {
            "set (vigilance alerts enabled)"
        } else {
            "none (no vigilance alerts)"
        }
    );
    eprintln!("models: {}", cfg.models.join(", "));
    let ensembles: Vec<String> = cfg.ensembles.iter().map(|n| n.join("|")).collect();
    eprintln!("ensembles: {}", ensembles.join(", "));
    let params = ForecastParams {
        place: place.map(str::to_owned),
        days: Some(1),
    };
    println!("{}", server::forecast(client, &params).await?);
    Ok(())
}

/// `--tool <name> [json]`: what a tool returns, without an MCP client in between.
async fn tool(client: &Client, args: &[String]) -> CliResult {
    let name = args
        .first()
        .ok_or("usage: --tool <name> ['{\"argument\": \"value\"}']")?;
    let arguments = args.get(1).map_or("{}", String::as_str);
    println!("{}", server::run(client, name, arguments).await?);
    Ok(())
}

/// `--call <api> <path> k=v…`: one raw `GET`, pretty-printed. How the shape of an answer
/// is checked before a tool is built on it.
async fn call(client: &Client, args: &[String]) -> CliResult {
    let usage = "usage: --call <api> <path> [key=value]…";
    let api = args.first().ok_or(usage)?;
    let api = Api::from_name(api).ok_or_else(|| format!("unknown api '{api}' ({})", Api::NAMES))?;
    let path = args.get(1).ok_or(usage)?;
    if !path.starts_with('/') || path.contains(['?', '#']) || path.contains("..") {
        return Err(format!("'{path}': expected a path like /v1/forecast").into());
    }
    let mut params = Vec::new();
    for a in &args[2..] {
        let pair = a
            .split_once('=')
            .ok_or_else(|| format!("expected key=value, got '{a}'"))?;
        params.push(pair);
    }
    let v = client.get(api, path, &params).await?;
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}
