//! MCP tools. Outputs are compact JSON shaped for an LLM: readable key names, rounded
//! numbers, every value with the spread of its sources.

use std::sync::Arc;

use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::client::{Api, ApiError, Client};
use crate::forecast::{self, Ensemble};
use crate::place::{self, Place};
use crate::solar;
use crate::vigilance;

type ToolResult = Result<String, String>;

const INSTRUCTIONS: &str = "Weather forecasts cross-checked between several public models \
(Météo-France AROME/ARPEGE, DWD ICON, ECMWF IFS, NOAA GFS, UK Met Office, through \
Open-Meteo). get_forecast gives the current conditions and one row per day, up to 7 days; \
get_hourly gives the coming hours; get_alerts gives the official Météo-France vigilance \
level of a French département; get_solar estimates what the user's solar panels will \
produce (kWh per day, kW per hour), a rough figure that ignores shading and snow on the \
panels and is least reliable under fog or low cloud. Each daily value comes as `value` (median of the models), \
`models` (lowest and highest model) and, when ensembles answered, `p10_p90` (10th and 90th \
percentiles of the ensemble members: a raw, uncalibrated range, usually a bit too narrow). \
`rain_chance_pct` is the share of members (or models) giving at least 1 mm. `confidence` \
(high / medium / low) is a rule of thumb on how much the sources agree, and `uncertain` \
names what they disagree on: say so when it is not high, and give ranges rather than single \
figures. Beyond 3 days, trust the trend more than the figures. `place` is a name (\"City\" \
or \"City, CC\") or \"lat,lon\"; without one, the user's default place is used. Check \
`place` in the answer: a name may have matched another town (`other_matches`). Temperatures \
are in °C, rain in mm, wind in km/h, times local to the place, except the vigilance \
slots, which are in UTC (they end in Z).";

#[derive(Clone)]
pub struct MeteoServer {
    client: Arc<Client>,
    tool_router: ToolRouter<Self>,
}

impl MeteoServer {
    pub fn new(client: Client) -> Self {
        Self {
            client: Arc::new(client),
            tool_router: Self::tools(),
        }
    }
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForecastParams {
    /// A place name ("Lyon", "Lyon, FR") or coordinates "lat,lon" in decimal degrees.
    /// Default: the user's default place.
    #[serde(default)]
    pub place: Option<String>,
    /// Number of days, today included: 1 to 7. Default: 3.
    #[serde(default)]
    pub days: Option<u32>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HourlyParams {
    /// A place name ("Lyon", "Lyon, FR") or coordinates "lat,lon" in decimal degrees.
    /// Default: the user's default place.
    #[serde(default)]
    pub place: Option<String>,
    /// Number of hours from now: 1 to 168 (7 days). Default: 24.
    #[serde(default)]
    pub hours: Option<u32>,
    /// Size of a row in hours, 1 to 6. Default: 1 up to 24 hours, 2 up to 48, 3 beyond.
    #[serde(default)]
    pub step_hours: Option<u32>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SolarParams {
    /// A place name or coordinates "lat,lon". Default: the user's default place.
    #[serde(default)]
    pub place: Option<String>,
    /// Number of days, today included: 1 to 7. Default: 3.
    #[serde(default)]
    pub days: Option<u32>,
    /// Days before today to add in front, 0 to 90: what the models computed for them, to
    /// compare with what the panels really produced. Default: 0.
    #[serde(default)]
    pub past_days: Option<u32>,
    /// 1 to 7: instead of the models' latest run, the forecast each of them issued that
    /// many days before each hour (Open-Meteo's previous runs). With `past_days`, set
    /// against the real production, it shows how reliable a forecast made 1, 2 or 3 days
    /// ahead is. Not every model keeps every lead (UK Met Office: 1 day): those answer
    /// `null`. Default: 0, the latest run.
    #[serde(default)]
    pub lead_days: Option<u32>,
    /// When true, also return the daylight hours, one row per hour (at most 30 past
    /// days). Default: false.
    #[serde(default)]
    pub hourly: bool,
    /// When true, also return each model's own figure: `by_model_kwh` per day and one
    /// column per model in the hourly rows. To see which model fits the place best.
    /// Default: false.
    #[serde(default)]
    pub by_model: bool,
    /// The panels, when they are not the user's configured ones: "[name:]kWp:tilt:azimuth"
    /// for each array, comma-separated, e.g. "east:4.5:30:-90, west:4.5:30:90". Tilt in
    /// degrees from horizontal; azimuth in degrees from south (east negative, west
    /// positive) or a compass point (S, E, W, SE…). Default: the user's own panels.
    #[serde(default)]
    pub arrays: Option<String>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AlertsParams {
    /// A French département number ("38", "2A"). Takes precedence over `place`.
    #[serde(default)]
    pub department: Option<String>,
    /// A place in France (name or "lat,lon"), to find its département. Default: the
    /// user's default place.
    #[serde(default)]
    pub place: Option<String>,
}

#[tool_router(router = tools, vis = "pub")]
impl MeteoServer {
    /// Weather now and for the coming days at a place. `now`: current conditions.
    /// `days`: one row per local day with `weather`, `temp_min_c`, `temp_max_c`,
    /// `rain_mm`, `gusts_kmh` (each as `value`, `models` range and ensemble `p10_p90`),
    /// `rain_chance_pct`, `confidence` (high / medium / low) with `uncertain` naming what
    /// the sources disagree on, the number of `models` and ensemble `members` behind the
    /// row, `sunrise` and `sunset`. `alerts`: the Météo-France vigilance of the
    /// département, when a key is configured and the place is in France. `sources` lists
    /// the models and ensembles that answered, and what could not be reached.
    #[tool(annotations(
        title = "Weather forecast",
        read_only_hint = true,
        open_world_hint = true
    ))]
    async fn get_forecast(&self, Parameters(p): Parameters<ForecastParams>) -> ToolResult {
        forecast(&self.client, &p).await
    }

    /// The coming hours at a place, models compared row by row. `columns` names the cells
    /// of each row: `time` (start of the row, local), `temp_c` and `wind_kmh` (mean over
    /// the row), `rain_mm` (total), `gusts_kmh` (strongest), each the median of the
    /// models, with `*_range` as [lowest, highest] model, and the `weather` most models
    /// give.
    #[tool(annotations(
        title = "Hourly forecast",
        read_only_hint = true,
        open_world_hint = true
    ))]
    async fn get_hourly(&self, Parameters(p): Parameters<HourlyParams>) -> ToolResult {
        hourly(&self.client, &p).await
    }

    /// Estimated output of solar panels at a place. `days`: one row per local day with
    /// `kwh` (`value`: the model named by `value_from`, or the median of the models;
    /// `models`: lowest and highest), `by_array_kwh`,
    /// `peak_kw` and `peak_time`. With `hourly`, `hourly.rows` gives `kw` (mean power over
    /// the hour ending at `time`) and its range between models, daylight hours only.
    /// The estimate is irradiance on each array's plane × peak power × `performance_ratio`,
    /// capped at `max_kw` when the inverter's limit is configured. It ignores shading,
    /// snow on the panels and the horizon: expect ±20 % on a clear day, more on a
    /// changeable one, and too much sun under fog or low cloud. With `past_days`, the
    /// rows marked `past` are the models' latest computation of those days, not the
    /// forecast as it was issued, and not a measurement: set against the real production,
    /// they show the bias of the estimate and help choose the performance ratio. With
    /// `lead_days`, they are the forecast as it was issued that many days before.
    #[tool(annotations(
        title = "Solar production estimate",
        read_only_hint = true,
        open_world_hint = true
    ))]
    async fn get_solar(&self, Parameters(p): Parameters<SolarParams>) -> ToolResult {
        solar_estimate(&self.client, &p).await
    }

    /// Official Météo-France vigilance for a French département, `today` and `tomorrow`:
    /// `level` (green, yellow, orange, red) and, for each phenomenon at yellow or above
    /// (wind, rain_flood, thunderstorms, river_flood, snow_ice, heat_wave, extreme_cold,
    /// avalanches, coastal_waves), its level and time slots. `coast` is the same for the
    /// département's shoreline. Times are in UTC. Needs a Météo-France API key.
    #[tool(annotations(
        title = "Weather alerts (France)",
        read_only_hint = true,
        open_world_hint = true
    ))]
    async fn get_alerts(&self, Parameters(p): Parameters<AlertsParams>) -> ToolResult {
        alerts(&self.client, &p).await
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for MeteoServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("mcp-meteo", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// `--tool`: run a tool by name with its arguments as a JSON object, as an MCP client
/// would.
pub async fn run(client: &Client, name: &str, arguments: &str) -> ToolResult {
    fn parse<T: serde::de::DeserializeOwned>(arguments: &str) -> Result<T, String> {
        serde_json::from_str(arguments).map_err(|e| format!("arguments: {e}"))
    }
    match name {
        "get_forecast" => forecast(client, &parse(arguments)?).await,
        "get_hourly" => hourly(client, &parse(arguments)?).await,
        "get_alerts" => alerts(client, &parse(arguments)?).await,
        "get_solar" => solar_estimate(client, &parse(arguments)?).await,
        other => Err(format!(
            "unknown tool '{other}' (get_forecast, get_hourly, get_alerts, get_solar)"
        )),
    }
}

/// The place as the tools show it: what was asked for, and what the model grid says of it.
fn place_json(place: &Place, answer: &Value) -> Value {
    let mut m = place.json();
    if let Some(elevation) = answer.get("elevation").and_then(Value::as_f64) {
        m.insert("elevation_m".into(), json!(elevation.round() as i64));
    }
    if let Some(timezone) = answer.get("timezone") {
        m.insert("timezone".into(), timezone.clone());
    }
    Value::Object(m)
}

/// `get_forecast`, also what `--check` prints.
pub async fn forecast(client: &Client, p: &ForecastParams) -> ToolResult {
    let days = p.days.unwrap_or(3);
    if !(1..=7).contains(&days) {
        return Err(format!("days: {days} is out of range (1 to 7)"));
    }
    let place = place::resolve(client, p.place.as_deref()).await?;
    let (lat, lon, days) = (place.lat_text(), place.lon_text(), days.to_string());
    let models = client.config().models.join(",");
    let answer = client
        .get(
            Api::Forecast,
            "/v1/forecast",
            &[
                ("latitude", &lat),
                ("longitude", &lon),
                ("timezone", "auto"),
                ("forecast_days", &days),
                ("daily", forecast::DAILY),
                ("current", forecast::CURRENT),
                ("models", &models),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
    let daily = answer
        .get("daily")
        .ok_or("Open-Meteo forecast: unexpected answer (no `daily`)")?;

    let mut notes: Vec<String> = Vec::new();
    let mut used = Vec::new();
    let mut ensembles = Vec::new();
    for names in &client.config().ensembles {
        match ensemble(client, names, &lat, &lon, &days).await {
            Ok((name, ensemble)) => {
                used.push(json!({"model": name, "members": ensemble.members}));
                ensembles.push(ensemble);
            }
            Err(why) => notes.push(format!("ensemble {} unavailable: {why}", names[0])),
        }
    }

    let mut out = Map::new();
    out.insert("place".into(), place_json(&place, &answer));
    if let Some(now) = answer.get("current").and_then(forecast::now) {
        out.insert("now".into(), now);
    }
    out.insert("days".into(), json!(forecast::days(daily, &ensembles)));
    // The vigilance comes along when it can: a key, and a place in France.
    if client.config().meteofrance_api_key.is_some() {
        match department_of(client, &place).await {
            Ok(Some(department)) => match department_alerts(client, &department).await {
                Ok(alerts) => {
                    out.insert("alerts".into(), alerts);
                }
                Err(why) => notes.push(format!("alerts unavailable: {why}")),
            },
            Ok(None) => {}
            Err(why) => notes.push(format!("alerts unavailable: {why}")),
        }
    }
    let mut sources = Map::new();
    sources.insert(
        "models".into(),
        json!(forecast::models_present(daily, "temperature_2m_max")),
    );
    if !used.is_empty() {
        sources.insert("ensembles".into(), json!(used));
    }
    if !notes.is_empty() {
        sources.insert("notes".into(), json!(notes));
    }
    out.insert("sources".into(), Value::Object(sources));
    Ok(Value::Object(out).to_string())
}

/// One ensemble, under the first of its names the API knows.
async fn ensemble(
    client: &Client,
    names: &[String],
    lat: &str,
    lon: &str,
    days: &str,
) -> Result<(String, Ensemble), String> {
    let mut refused = String::from("no model name configured");
    for name in names {
        let answer = client
            .get(
                Api::Ensemble,
                "/v1/ensemble",
                &[
                    ("latitude", lat),
                    ("longitude", lon),
                    ("timezone", "auto"),
                    ("forecast_days", days),
                    ("hourly", forecast::ENSEMBLE_HOURLY),
                    ("models", name),
                ],
            )
            .await;
        match answer {
            Ok(answer) => {
                let ensemble = Ensemble::from_hourly(answer.get("hourly").unwrap_or(&Value::Null));
                return if ensemble.members == 0 {
                    Err(format!("no member in the answer for {name}"))
                } else {
                    Ok((name.clone(), ensemble))
                };
            }
            // An unknown model name: try the next one.
            Err(ApiError::Invalid(why)) => refused = why,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(refused)
}

/// `get_hourly`
pub async fn hourly(client: &Client, p: &HourlyParams) -> ToolResult {
    let hours = p.hours.unwrap_or(24);
    if !(1..=168).contains(&hours) {
        return Err(format!("hours: {hours} is out of range (1 to 168)"));
    }
    let step = p.step_hours.unwrap_or(match hours {
        ..=24 => 1,
        25..=48 => 2,
        _ => 3,
    });
    if !(1..=6).contains(&step) {
        return Err(format!("step_hours: {step} is out of range (1 to 6)"));
    }
    let place = place::resolve(client, p.place.as_deref()).await?;
    let (lat, lon, hours) = (place.lat_text(), place.lon_text(), hours.to_string());
    let models = client.config().models.join(",");
    let answer = client
        .get(
            Api::Forecast,
            "/v1/forecast",
            &[
                ("latitude", &lat),
                ("longitude", &lon),
                ("timezone", "auto"),
                ("forecast_hours", &hours),
                ("hourly", forecast::HOURLY),
                ("models", &models),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
    let block = answer
        .get("hourly")
        .ok_or("Open-Meteo forecast: unexpected answer (no `hourly`)")?;
    Ok(json!({
        "place": place_json(&place, &answer),
        "step_hours": step,
        "columns": forecast::HOURLY_COLUMNS,
        "rows": forecast::hourly_rows(block, step as usize),
        "sources": {"models": forecast::models_present(block, "temperature_2m")},
    })
    .to_string())
}

/// `get_solar`
pub async fn solar_estimate(client: &Client, p: &SolarParams) -> ToolResult {
    let days = p.days.unwrap_or(3);
    if !(1..=7).contains(&days) {
        return Err(format!("days: {days} is out of range (1 to 7)"));
    }
    let past = p.past_days.unwrap_or(0);
    if past > 90 {
        return Err(format!("past_days: {past} is out of range (0 to 90)"));
    }
    if p.hourly && past > 30 {
        return Err("hourly rows go back 30 days at most: lower past_days or drop hourly".into());
    }
    let lead = p.lead_days.unwrap_or(0);
    if lead > 7 {
        return Err(format!("lead_days: {lead} is out of range (0 to 7)"));
    }
    let (api, var) = if lead == 0 {
        (Api::Forecast, solar::irradiance_variable(0))
    } else {
        (Api::PreviousRuns, solar::irradiance_variable(lead))
    };
    let cfg = client.config();
    let text = p
        .arrays
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .or(cfg.solar_arrays.as_deref())
        .ok_or(
            "no solar panels described: pass `arrays` (\"[name:]kWp:tilt:azimuth, …\"), or set \
             METEO_SOLAR_ARRAYS (the extension's \"Solar panels\" setting)",
        )?;
    let arrays = solar::parse_arrays(text)?;
    let place = place::resolve(client, p.place.as_deref()).await?;
    let (lat, lon, days) = (place.lat_text(), place.lon_text(), days.to_string());
    let past_days = past.to_string();
    // The preferred model is asked for even when it is not among the compared ones.
    let mut wanted = cfg.models.clone();
    if let Some(model) = &cfg.solar_model
        && !wanted.contains(model)
    {
        wanted.push(model.clone());
    }
    let models = wanted.join(",");

    // The plane is a parameter of the request: one request per array.
    let mut answers = Vec::new();
    for array in &arrays {
        let (tilt, azimuth) = (array.tilt.to_string(), array.azimuth.to_string());
        let answer = client
            .get(
                api,
                "/v1/forecast",
                &[
                    ("latitude", &lat),
                    ("longitude", &lon),
                    ("timezone", "auto"),
                    ("forecast_days", &days),
                    ("past_days", &past_days),
                    ("hourly", &var),
                    ("tilt", &tilt),
                    ("azimuth", &azimuth),
                    ("models", &models),
                ],
            )
            .await
            .map_err(|e| e.to_string())?;
        if answer.get("hourly").is_none() {
            return Err("Open-Meteo: unexpected answer (no `hourly`)".into());
        }
        answers.push(answer);
    }
    let power: Vec<_> = arrays
        .iter()
        .zip(&answers)
        .map(|(array, answer)| solar::array_power(&answer["hourly"], &var, array, cfg.solar_ratio))
        .collect();
    let times = solar::hours(&answers[0]["hourly"]);
    let (rows, table) = solar::estimate(
        &times,
        &arrays,
        &power,
        solar::Options {
            max_kw: cfg.solar_max_kw,
            hourly: p.hourly,
            past: past as usize,
            by_model: p.by_model,
            prefer: cfg.solar_model.as_deref(),
        },
    );

    let mut out = Map::new();
    out.insert("place".into(), place_json(&place, &answers[0]));
    out.insert(
        "arrays".into(),
        json!(arrays.iter().map(solar::Array::json).collect::<Vec<_>>()),
    );
    if lead > 0 {
        out.insert("lead_days".into(), json!(lead));
    }
    out.insert("performance_ratio".into(), json!(cfg.solar_ratio));
    out.insert(
        "value_from".into(),
        json!(cfg.solar_model.as_deref().unwrap_or("median of the models")),
    );
    if let Some(max) = cfg.solar_max_kw {
        out.insert("max_kw".into(), json!(max));
    }
    out.insert("days".into(), json!(rows));
    if let Some(table) = table {
        out.insert("hourly".into(), table);
    }
    out.insert(
        "sources".into(),
        json!({"models": forecast::models_present(&answers[0]["hourly"], &var)}),
    );
    Ok(Value::Object(out).to_string())
}

/// The French département a place is in, `None` outside France.
async fn department_of(client: &Client, place: &Place) -> Result<Option<String>, String> {
    if place.country.as_deref().is_some_and(|c| c != "FR") {
        return Ok(None);
    }
    let communes = client
        .get(
            Api::GeoFr,
            "/communes",
            &[
                ("lat", &place.lat_text()),
                ("lon", &place.lon_text()),
                ("fields", "nom,codeDepartement"),
            ],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(communes
        .get(0)
        .and_then(|c| c.get("codeDepartement"))
        .and_then(Value::as_str)
        .map(str::to_owned))
}

async fn department_alerts(client: &Client, department: &str) -> Result<Value, String> {
    let map = client
        .get(Api::Vigilance, vigilance::MAP_PATH, &[])
        .await
        .map_err(|e| e.to_string())?;
    vigilance::alerts(&map, department)
}

/// `get_alerts`
pub async fn alerts(client: &Client, p: &AlertsParams) -> ToolResult {
    let department = match p
        .department
        .as_deref()
        .map(str::trim)
        .filter(|d| !d.is_empty())
    {
        Some(text) => vigilance::department(text).ok_or_else(|| {
            format!("department: '{text}' is not a département number (\"38\", \"2A\"…)")
        })?,
        None => {
            let place = place::resolve(client, p.place.as_deref()).await?;
            department_of(client, &place).await?.ok_or(
                "this place is not in France: the vigilance only covers French départements",
            )?
        }
    };
    Ok(department_alerts(client, &department).await?.to_string())
}

#[cfg(test)]
pub mod testing {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::client::Client;
    use crate::config::Config;
    use crate::mock::{self, Request, Response};
    use crate::{forecast, solar, vigilance};

    /// What the mock APIs answer, and what they were asked.
    pub struct Apis {
        pub forecast: Value,
        /// What the forecast API answers when asked for a tilted plane.
        pub irradiance: Value,
        /// Ensemble answers by model name; any other name is refused like Open-Meteo does.
        pub ensembles: Vec<(&'static str, Value)>,
        pub geocoding: Value,
        pub communes: Value,
        pub vigilance: Value,
        /// `path?query` of each request, in order.
        pub requests: Vec<String>,
        pub keys: Vec<Option<String>>,
    }

    impl Apis {
        pub fn asked(&self, path: &str) -> Vec<&String> {
            self.requests
                .iter()
                .filter(|r| r.starts_with(path))
                .collect()
        }

        fn answer(&mut self, request: &Request) -> Response {
            self.requests
                .push(format!("{}?{}", request.path, request.query));
            let ok = |v: &Value| Response::json(200, &v.to_string());
            match request.path.as_str() {
                "/v1/forecast" if request.param("tilt").is_some() => {
                    let var = request.param("hourly").unwrap_or_default();
                    if var == "global_tilted_irradiance" {
                        ok(&self.irradiance)
                    } else {
                        ok(&solar::fixtures::irradiance_of(&var, 0.5))
                    }
                }
                "/v1/forecast" => ok(&self.forecast),
                "/v1/ensemble" => {
                    let model = request.param("models").unwrap_or_default();
                    match self.ensembles.iter().find(|(name, _)| *name == model) {
                        Some((_, answer)) => ok(answer),
                        None => Response::json(
                            400,
                            &json!({"error": true, "reason": format!("Invalid value {model}")})
                                .to_string(),
                        ),
                    }
                }
                "/v1/search" => ok(&self.geocoding),
                "/communes" => ok(&self.communes),
                "/cartevigilance/encours" => {
                    self.keys.push(request.header("apikey").map(str::to_owned));
                    ok(&self.vigilance)
                }
                _ => Response::json(404, "{}"),
            }
        }
    }

    /// A client wired to mock APIs. `key`: whether a Météo-France key is configured.
    pub async fn fixture(key: bool, setup: impl FnOnce(&mut Apis)) -> (Arc<Mutex<Apis>>, Client) {
        let mut apis = Apis {
            forecast: forecast::fixtures::forecast(),
            irradiance: solar::fixtures::irradiance(1.0),
            ensembles: vec![("ens_b", forecast::fixtures::ensemble(21))],
            geocoding: json!({"results": [
                {"name": "Paris", "latitude": 48.85341, "longitude": 2.3488,
                 "country_code": "FR", "admin1": "Île-de-France"}]}),
            communes: json!([{"nom": "Paris", "codeDepartement": "75", "code": "75056"}]),
            vigilance: vigilance::fixtures::map(),
            requests: Vec::new(),
            keys: Vec::new(),
        };
        setup(&mut apis);
        let apis = Arc::new(Mutex::new(apis));
        let handle = apis.clone();
        let base = mock::serve(move |request| handle.lock().unwrap().answer(&request)).await;
        let cfg = Config {
            forecast_url: base.clone(),
            ensemble_url: base.clone(),
            previous_runs_url: base.clone(),
            geocoding_url: base.clone(),
            geo_fr_url: base.clone(),
            vigilance_url: base,
            meteofrance_api_key: key.then(|| "test-key".to_owned()),
            default_place: None,
            models: vec!["a".into(), "b".into(), "c".into()],
            ensembles: vec![vec!["ens_a".into(), "ens_b".into()]],
            solar_arrays: None,
            solar_ratio: 0.8,
            solar_max_kw: None,
            solar_model: None,
            user_agent: "mcp-meteo/test".into(),
            timeout_secs: 5,
        };
        (apis, Client::new(cfg).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::testing::fixture;
    use super::*;
    use crate::util::query_param;

    fn params<T: serde::de::DeserializeOwned>(json: &str) -> T {
        serde_json::from_str(json).unwrap()
    }

    #[tokio::test]
    async fn forecast_crosses_models_and_members() {
        let (apis, client) = fixture(false, |_| {}).await;
        let text = forecast(&client, &params(r#"{"place": "Paris"}"#))
            .await
            .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["place"]["name"], "Paris");
        assert_eq!(out["place"]["lat"], 48.85);
        assert_eq!(out["place"]["elevation_m"], 38);
        assert_eq!(out["now"]["temp_c"], 8.0);
        assert_eq!(out["days"].as_array().unwrap().len(), 3);
        assert_eq!(out["days"][0]["members"], 21);
        assert_eq!(out["sources"]["models"], json!(["a", "b", "c"]));
        // The first ensemble name is refused, the second one answers.
        assert_eq!(
            out["sources"]["ensembles"],
            json!([{"model": "ens_b", "members": 21}])
        );
        assert!(out["sources"].get("notes").is_none());
        assert!(out.get("alerts").is_none());

        let apis = apis.lock().unwrap();
        let asked = apis.asked("/v1/forecast");
        let query = asked[0].split_once('?').unwrap().1;
        // Coordinates leave rounded to about a kilometre.
        assert_eq!(query_param(query, "latitude").as_deref(), Some("48.85"));
        assert_eq!(query_param(query, "longitude").as_deref(), Some("2.35"));
        assert_eq!(query_param(query, "models").as_deref(), Some("a,b,c"));
        assert_eq!(query_param(query, "forecast_days").as_deref(), Some("3"));
        assert_eq!(apis.asked("/v1/ensemble").len(), 2);
        // No key: neither the département nor the vigilance is asked for.
        assert!(apis.asked("/communes").is_empty());
        assert!(apis.asked("/cartevigilance").is_empty());
    }

    #[tokio::test]
    async fn forecast_survives_without_ensembles() {
        let (_, client) = fixture(false, |apis| apis.ensembles.clear()).await;
        let text = forecast(
            &client,
            &params(r#"{"place": "48.8566, 2.3522", "days": 2}"#),
        )
        .await
        .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert!(out["place"].get("name").is_none());
        assert!(out["days"][0].get("members").is_none());
        assert_eq!(out["days"][0]["temp_max_c"]["models"], json!([5.9, 8.6]));
        let notes = out["sources"]["notes"].as_array().unwrap();
        assert!(
            notes[0]
                .as_str()
                .unwrap()
                .contains("ensemble ens_a unavailable")
        );
    }

    #[tokio::test]
    async fn forecast_carries_the_alerts_with_a_key() {
        let (apis, client) = fixture(true, |_| {}).await;
        let text = forecast(&client, &params(r#"{"place": "Paris, FR"}"#))
            .await
            .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["alerts"]["department"], "75");
        assert_eq!(out["alerts"]["tomorrow"]["level"], "yellow");
        let apis = apis.lock().unwrap();
        assert_eq!(apis.keys, [Some("test-key".to_owned())]);
        // The key is a header, never a parameter.
        assert!(apis.requests.iter().all(|r| !r.contains("test-key")));
        let search = apis.asked("/v1/search");
        let query = search[0].split_once('?').unwrap().1;
        assert_eq!(query_param(query, "countryCode").as_deref(), Some("FR"));
    }

    #[tokio::test]
    async fn answers_are_reused() {
        let (apis, client) = fixture(true, |_| {}).await;
        let p: ForecastParams = params(r#"{"place": "Paris"}"#);
        let first = forecast(&client, &p).await.unwrap();
        let count = apis.lock().unwrap().requests.len();
        assert_eq!(forecast(&client, &p).await.unwrap(), first);
        // Only the ensemble name that was refused is tried again.
        assert_eq!(apis.lock().unwrap().requests.len(), count + 1);
    }

    #[tokio::test]
    async fn needs_a_place_and_sane_ranges() {
        let (apis, client) = fixture(false, |_| {}).await;
        let err = forecast(&client, &params("{}")).await.unwrap_err();
        assert!(err.contains("no place given"), "{err}");
        let err = forecast(&client, &params(r#"{"place": "Paris", "days": 9}"#))
            .await
            .unwrap_err();
        assert!(err.contains("out of range"), "{err}");
        let err = hourly(&client, &params(r#"{"place": "Paris", "hours": 0}"#))
            .await
            .unwrap_err();
        assert!(err.contains("out of range"), "{err}");
        assert!(apis.lock().unwrap().requests.is_empty());
        assert!(serde_json::from_str::<ForecastParams>(r#"{"city": "Paris"}"#).is_err());
    }

    #[tokio::test]
    async fn unknown_place() {
        let (_, client) = fixture(false, |apis| apis.geocoding = json!({})).await;
        let err = forecast(&client, &params(r#"{"place": "Zzyzx"}"#))
            .await
            .unwrap_err();
        assert!(err.contains("no place found for 'Zzyzx'"), "{err}");
    }

    #[tokio::test]
    async fn hourly_shapes_rows() {
        let (apis, client) = fixture(false, |apis| {
            apis.forecast = json!({"elevation": 38.0, "timezone": "Europe/Paris", "hourly": {
                "time": ["2026-03-02T17:00", "2026-03-02T18:00"],
                "temperature_2m_a": [8.0, 7.0], "temperature_2m_b": [6.0, 5.0],
                "precipitation_a": [0.0, 0.2], "precipitation_b": [0.2, 0.2],
                "wind_speed_10m_a": [4.0, 6.0], "wind_speed_10m_b": [2.0, 2.0],
                "wind_gusts_10m_a": [6.0, 16.0], "wind_gusts_10m_b": [10.0, 9.0],
                "weather_code_a": [51, 51], "weather_code_b": [51, 61]}});
        })
        .await;
        let text = hourly(&client, &params(r#"{"place": "Paris", "hours": 2}"#))
            .await
            .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["step_hours"], 1);
        assert_eq!(out["columns"][1], "temp_c");
        assert_eq!(out["rows"].as_array().unwrap().len(), 2);
        assert_eq!(out["rows"][0][1], 7.0);
        assert_eq!(out["rows"][0][2], json!([6.0, 8.0]));
        let apis = apis.lock().unwrap();
        let query = apis.asked("/v1/forecast")[0].split_once('?').unwrap().1;
        assert_eq!(query_param(query, "forecast_hours").as_deref(), Some("2"));
    }

    #[tokio::test]
    async fn alerts_by_department_or_place() {
        let (apis, client) = fixture(true, |_| {}).await;
        let text = alerts(&client, &params(r#"{"department": "29"}"#))
            .await
            .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["today"]["level"], "orange");
        assert!(apis.lock().unwrap().asked("/communes").is_empty());

        let text = alerts(&client, &params(r#"{"place": "Paris"}"#))
            .await
            .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["department"], "75");
        // The map is asked for once, then reused.
        assert_eq!(apis.lock().unwrap().asked("/cartevigilance").len(), 1);

        let err = alerts(&client, &params(r#"{"department": "Paris"}"#))
            .await
            .unwrap_err();
        assert!(err.contains("not a département"), "{err}");
    }

    #[tokio::test]
    async fn alerts_outside_france_or_without_a_key() {
        let (_, client) = fixture(true, |apis| apis.communes = json!([])).await;
        let err = alerts(&client, &params(r#"{"place": "46.2, 6.14"}"#))
            .await
            .unwrap_err();
        assert!(err.contains("not in France"), "{err}");

        let (apis, client) = fixture(false, |_| {}).await;
        let err = alerts(&client, &params(r#"{"department": "75"}"#))
            .await
            .unwrap_err();
        assert!(err.contains("no Météo-France API key"), "{err}");
        assert!(apis.lock().unwrap().requests.is_empty());
    }

    #[tokio::test]
    async fn solar_asks_once_per_array() {
        let (apis, client) = fixture(false, |_| {}).await;
        let text = solar_estimate(
            &client,
            &params(r#"{"place": "Paris", "days": 2, "arrays": "east:2:30:E, west:2:30:W"}"#),
        )
        .await
        .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            out["arrays"][1],
            json!({"name": "west", "kwp": 2.0, "tilt": 30.0, "azimuth": 90.0})
        );
        assert_eq!(out["performance_ratio"], 0.8);
        assert_eq!(out["value_from"], "median of the models");
        // Both planes get the same irradiance from the mock: 3.2 kWh each for model a.
        assert_eq!(
            out["days"][0]["kwh"],
            json!({"value": 4.8, "models": [3.2, 6.4]})
        );
        assert_eq!(out["sources"]["models"], json!(["a", "b"]));
        assert!(out.get("hourly").is_none());
        let apis = apis.lock().unwrap();
        let asked = apis.asked("/v1/forecast");
        assert_eq!(asked.len(), 2);
        let azimuths: Vec<_> = asked
            .iter()
            .map(|r| query_param(r.split_once('?').unwrap().1, "azimuth").unwrap())
            .collect();
        assert_eq!(azimuths, ["-90", "90"]);
        let query = asked[0].split_once('?').unwrap().1;
        assert_eq!(query_param(query, "past_days").as_deref(), Some("0"));
    }

    #[tokio::test]
    async fn solar_goes_back_in_time() {
        let (apis, client) = fixture(false, |_| {}).await;
        let text = solar_estimate(
            &client,
            &params(r#"{"place": "Paris", "days": 1, "arrays": "3:30:S", "past_days": 1}"#),
        )
        .await
        .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert!(out["days"][0].get("by_model_kwh").is_none());
        assert_eq!(out["days"][0]["past"], true);
        assert!(out["days"][1].get("past").is_none());
        let apis = apis.lock().unwrap();
        let query = apis.asked("/v1/forecast")[0].split_once('?').unwrap().1;
        assert_eq!(query_param(query, "past_days").as_deref(), Some("1"));
    }

    #[tokio::test]
    async fn solar_reads_a_previous_run() {
        let (apis, client) = fixture(false, |_| {}).await;
        let text = solar_estimate(
            &client,
            &params(
                r#"{"place": "Paris", "days": 1, "arrays": "2:30:S", "past_days": 1,
                    "lead_days": 3, "by_model": true}"#,
            ),
        )
        .await
        .unwrap();
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["lead_days"], 3);
        // The mock's previous run is half the latest one: 1.6 kWh for model a.
        assert_eq!(out["days"][0]["by_model_kwh"], json!({"a": 1.6, "b": 0.8}));
        assert_eq!(out["days"][0]["past"], true);
        assert_eq!(out["sources"]["models"], json!(["a", "b"]));
        {
            let apis = apis.lock().unwrap();
            let query = apis.asked("/v1/forecast")[0].split_once('?').unwrap().1;
            assert_eq!(
                query_param(query, "hourly").as_deref(),
                Some("global_tilted_irradiance_previous_day3")
            );
            assert_eq!(query_param(query, "past_days").as_deref(), Some("1"));
        }
        // Without lead_days, nothing changes.
        let text = solar_estimate(
            &client,
            &params(r#"{"place": "Paris", "days": 1, "arrays": "2:30:S"}"#),
        )
        .await
        .unwrap();
        assert!(
            serde_json::from_str::<Value>(&text)
                .unwrap()
                .get("lead_days")
                .is_none()
        );
    }

    #[tokio::test]
    async fn solar_needs_panels() {
        let (apis, client) = fixture(false, |_| {}).await;
        let err = solar_estimate(&client, &params(r#"{"place": "Paris"}"#))
            .await
            .unwrap_err();
        assert!(err.contains("no solar panels described"), "{err}");
        let err = solar_estimate(
            &client,
            &params(r#"{"place": "Paris", "arrays": "3:95:0"}"#),
        )
        .await
        .unwrap_err();
        assert!(err.contains("tilt out of range"), "{err}");
        for bad in [
            r#"{"place": "Paris", "arrays": "3:30:0", "past_days": 91}"#,
            r#"{"place": "Paris", "arrays": "3:30:0", "past_days": 31, "hourly": true}"#,
            r#"{"place": "Paris", "arrays": "3:30:0", "lead_days": 8}"#,
        ] {
            assert!(
                solar_estimate(&client, &params(bad)).await.is_err(),
                "{bad}"
            );
        }
        assert!(apis.lock().unwrap().requests.is_empty());
    }

    #[tokio::test]
    async fn runs_tools_by_name() {
        let (_, client) = fixture(false, |_| {}).await;
        assert!(
            run(&client, "get_forecast", r#"{"place": "Paris"}"#)
                .await
                .is_ok()
        );
        assert!(
            run(&client, "nope", "{}")
                .await
                .unwrap_err()
                .contains("unknown tool")
        );
        assert!(
            run(&client, "get_hourly", "[")
                .await
                .unwrap_err()
                .contains("arguments")
        );
    }
}
