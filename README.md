# mcp-meteo

A small, local [MCP](https://modelcontextprotocol.io) server for **weather forecasts built on public data**. Instead of relaying one forecast, it asks several weather models about the same place and tells an AI assistant how much they agree: every figure comes with a range, every day with a confidence level.

- Forecasts: [Open-Meteo](https://open-meteo.com/), which serves the open data of the national weather services (Météo-France AROME and ARPEGE, DWD ICON, ECMWF IFS, NOAA GFS, UK Met Office…) as JSON, without an account.
- Alerts: the official [Météo-France vigilance](https://vigilance.meteofrance.fr/) of French départements, from the [Météo-France API portal](https://portail-api.meteofrance.fr/) (free key).

> 🚧 **Work in progress.** Every call has run against the real APIs, the vigilance on a département at yellow. Orange and red levels, coasts and most phenomena are read as documented: [`docs/weather-apis.md`](docs/weather-apis.md) marks what is verified (✅) and what is not (🔍).

## Tools

| Tool | What it returns |
|---|---|
| `get_forecast` | Current conditions, then one row per day (1 to 7): weather, min and max temperature, rain, gusts, chance of rain, cloud cover, hours of sunshine, solar energy on the ground, confidence, sunrise and sunset. With a Météo-France key and a place in France, the vigilance of the département comes along |
| `get_hourly` | The coming hours (1 to 168) in rows of 1 to 6 hours: temperature, rain, wind, gusts, weather, with the range of the models, cloud cover and solar irradiance |
| `get_solar` | Rough estimate of what solar panels will produce: kWh per day with the range between models, peak power and, on request, kW hour by hour. See [Solar panels](#solar-panels) |
| `get_alerts` | Vigilance level of a French département today and tomorrow, with the phenomena at yellow or above and their time slots. **Needs a Météo-France API key** |

A place is a name (`"Lyon"`, `"Lyon, FR"`) or coordinates (`"45.76, 4.84"`). Without one, the tools use the default place from the settings.

Example (`get_forecast`, one day shown, made-up figures):

```json
{"place":{"name":"Lyon","region":"Auvergne-Rhône-Alpes","country":"FR","lat":45.75,"lon":4.85,"elevation_m":173,"timezone":"Europe/Paris"},
 "now":{"time":"2026-03-02T17:15","temp_c":8.0,"feels_like_c":6.7,"humidity_pct":86.0,"rain_mm":0.0,"cloud_cover_pct":100.0,"wind_kmh":3.7,"wind_from_deg":151.0,"gusts_kmh":6.5,"weather":"drizzle"},
 "days":[{"date":"2026-03-03","weekday":"Tue","weather":"rain",
   "temp_min_c":{"value":4.1,"models":[1.9,7.1],"p10_p90":[2.4,6.0]},
   "temp_max_c":{"value":9.0,"models":[7.6,10.0],"p10_p90":[7.9,10.2]},
   "rain_mm":{"value":10.4,"models":[6.3,18.3],"p10_p90":[4.2,16.5]},"rain_chance_pct":97,
   "gusts_kmh":{"value":34.9,"models":[22.3,45.7],"p10_p90":[24.0,47.5]},
   "confidence":"medium","uncertain":["temperature","wind"],"models":5,"members":91,
   "sunrise":"07:16","sunset":"18:27"}],
 "sources":{"models":["meteofrance_seamless","icon_seamless","ecmwf_ifs025","gfs_seamless","ukmo_seamless"],
   "ensembles":[{"model":"ecmwf_ifs025_ensemble","members":51},{"model":"dwd_icon_seamless_eps","members":40}]}}
```

## How to read the figures

| Field | Meaning |
|---|---|
| `value` | Median of the deterministic models |
| `models` | Lowest and highest model |
| `p10_p90` | 10th and 90th percentiles of the ensemble members, all ensembles pooled (needs at least 10 members) |
| `rain_chance_pct` | Share of the members (of the models, without ensembles) giving at least 1 mm over the day |
| `cloud_cover_pct`, `sunshine_h`, `solar_kwh_m2` | Mean cloud cover, hours of sunshine and solar energy received by a horizontal surface over the day. Models only; not part of the confidence |
| `confidence` | `high`, `medium` or `low`: the day is as sure as its least sure element; `uncertain` names it |

The confidence is a **rule of thumb**, not a probability. It grades the spread of the sources (the members' p10–p90 when there are enough, else the models' range):

| | Good | Fair | Poor |
|---|---|---|---|
| Temperature (min or max) | ≤ 3 °C | ≤ 6 °C | beyond |
| Rain (chance of a wet day) | ≤ 15 % or ≥ 85 % | ≤ 30 % or ≥ 70 % | in between |
| Gusts | ≤ 15 km/h | ≤ 30 km/h | beyond |

What it does not do:

- **Ensembles are raw.** Their members are not calibrated against observations, and such ensembles are known to be under-dispersive: the real p10–p90 is wider than the one shown.
- **Agreement is not accuracy.** Models share observations and methods; they can be wrong together, especially for fog, thunderstorms and valley inversions.
- **A grid cell is not your garden.** The finest model here works on cells of 1.5 km (AROME, two days ahead); global models use cells of 10 to 25 km. Open-Meteo corrects temperatures for the elevation of the place, not for a frost hollow.
- Past three or four days, only global models and ensembles remain: read the trend, not the figure.

## Solar panels

`get_solar` answers "will the panels produce tomorrow?". Cloud cover is a poor guide for that (a full veil of high cloud lets half the light through, a full deck of low cloud almost none), so the estimate starts from the irradiance each model forecasts **on the plane of the panels**:

```
power [kW] = irradiance on the plane [W/m²] / 1000 × peak power [kWp] × performance ratio
```

Describe the panels once, one entry per orientation, as `[name:]kWp:tilt:azimuth`:

```sh
export METEO_SOLAR_ARRAYS="east:4.5:30:-90, west:4.5:30:90"
mcp-meteo --tool get_solar '{"place": "Lyon", "days": 3, "hourly": true}'
```

| | |
|---|---|
| `tilt` | Degrees from horizontal: 0 flat, 90 vertical |
| `azimuth` | Degrees from south: 0 south, -90 east, 90 west, 180 north; or `S`, `E`, `W`, `SE`, `SW`… |
| `METEO_SOLAR_PERFORMANCE_RATIO` | Share of the rated output that is really produced, all losses together. Default 0.8; compare a few clear days with the inverter's figures and adjust |
| `METEO_SOLAR_MAX_KW` | What the inverter lets through, if it is smaller than the panels |
| `METEO_SOLAR_MODEL` | The model the value comes from, instead of the median of all of them. The range still spans every model |

```json
{"arrays":[{"name":"east","kwp":4.5,"tilt":30.0,"azimuth":-90.0},{"name":"west","kwp":4.5,"tilt":30.0,"azimuth":90.0}],
 "performance_ratio":0.8,
 "days":[{"date":"2026-03-03","weekday":"Tue","kwh":{"value":21.4,"models":[14.9,24.0]},
   "by_array_kwh":{"east":11.2,"west":10.2},"peak_kw":4.31,"peak_time":"13:00","models":5}],
 "hourly":{"columns":["time","kw","kw_range"],"rows":[["2026-03-03T08:00",0.21,[0.1,0.3]]]}}
```

An hourly row is the mean power over the hour **ending** at `time`.

`past_days` (up to 90) adds the days before today, marked `past`: what the models computed for them, to set against what the inverter really measured and choose the performance ratio. They are not the forecasts as they were issued, and not measurements either. `by_model` adds each model's own figure (`by_model_kwh`, and one column per model in the hourly rows, which go back 30 days at most): the way to see which model fits a place, since they can differ by a factor of three on the same day.

```sh
mcp-meteo --tool get_solar '{"days": 1, "past_days": 30}'
```

`lead_days` (1 to 7) answers the other question: how good was the forecast as it was issued the day before, or three days before? Instead of the latest run, each hour comes from the run issued that many days earlier (Open-Meteo's [previous runs API](https://open-meteo.com/en/docs/previous-runs-api)). With `past_days`, set against the real production, it gives the error of a forecast made 1, 2 or 3 days ahead without having to record anything day after day. Not every model keeps every lead: UK Met Office only answers for 1 day, and is left out beyond.

```sh
mcp-meteo --tool get_solar '{"days": 1, "past_days": 30, "lead_days": 1, "by_model": true}'
```

It is a rough figure, on purpose:

- No shading, no horizon (a hill hiding the winter sun), no snow or frost on the panels.
- No effect of the panels' temperature: the performance ratio is the same in January and in July.
- Fog and low cloud in valleys are what weather models get most wrong, usually by forecasting sun that does not come. The range between models shows part of that doubt, not all of it.
- Count on ±20 % on a clear day, and much more on a changeable one.

Models are not equally good everywhere. Run `get_solar` with `past_days` and `by_model` against a few weeks of real production: on one hilly site in winter, one model was within 4 % over twenty days while another forecast 70 % too much, and the median did worse than the best model alone. `METEO_SOLAR_MODEL` names the one to trust; the range between all of them stays as the measure of doubt.

## Models

The models that are compared are distinct chains, so that agreement means something:

| Open-Meteo name | Chain |
|---|---|
| `meteofrance_seamless` | Météo-France AROME HD (1.5 km, 2 days) → ARPEGE (4 days) |
| `icon_seamless` | DWD ICON-D2 (2 km, 2 days) → ICON-EU → ICON global |
| `ecmwf_ifs025` | ECMWF IFS open data (0.25°) |
| `gfs_seamless` | NOAA GFS |
| `ukmo_seamless` | UK Met Office |

Ensembles: ECMWF IFS ENS (51 members, 0.25°) and DWD ICON-EPS (ICON-D2-EPS, 20 members over 2 days → ICON-EU-EPS, 40 members over 5 days → ICON-EPS).

`METEO_MODELS` and `METEO_ENSEMBLE_MODELS` change the lists, with any name Open-Meteo knows (`meteoswiss_icon_ch2` around the Alps, `knmi_seamless`…). Do not list both a `seamless` chain and one of its members: the same run would count twice.

## Privacy

- **Nothing personal is in this repository**, and nothing needs to be: the default place, the description of the solar panels and the API key come from the environment (in Claude Desktop, from the extension's settings).
- A forecast means sending coordinates to Open-Meteo. They are **rounded to 0.01°** (about a kilometre) first.
- A place name is sent to Open-Meteo's geocoder. For the vigilance, the rounded coordinates go to geo.api.gouv.fr to find the département; Météo-France only receives the key.

## Why it's light

- Single static Rust binary, no runtime to install.
- Single-threaded Tokio runtime, no background task, no polling: a handful of HTTPS requests when asked, cached in memory (10 minutes for forecasts and vigilance, 30 for ensembles).
- No GRIB decoding, no date or time-zone crate: Open-Meteo answers in JSON and in the place's local time.

## Install

Requires a Rust toolchain (`rustup`). From a clone:

```sh
cargo install --path .
# → ~/.cargo/bin/mcp-meteo
mcp-meteo --check Lyon
```

`--check` prints the settings and today's forecast; its `sources` say which models and ensembles answered.

### Météo-France API key (optional, for the vigilance)

1. Create an account on [portail-api.meteofrance.fr](https://portail-api.meteofrance.fr/).
2. Subscribe to the "Bulletin Vigilance" API.
3. On its page, choose the token type **API Key** (not OAuth2, which only lasts an hour), the longest validity, then "Générer Token", and copy the key.
4. Give it as `METEOFRANCE_API_KEY`, or in the extension's settings.

```sh
METEOFRANCE_API_KEY=… mcp-meteo --tool get_alerts '{"department": "69"}'
```

## Use it

### Claude Desktop: one-click extension (recommended)

```sh
./scripts/pack-mcpb.sh        # needs cargo + npx; builds target/mcp-meteo.mcpb
open target/mcp-meteo.mcpb
```

Claude Desktop shows an install dialog with optional settings: **Default place**, **Météo-France API key** and, for `get_solar`, **Solar panels**, **Performance ratio**, **Inverter limit** and **Solar model**. Update the extension by re-running the script and opening the new bundle.

### Claude Desktop: manual config

Quit Claude Desktop first (⌘Q): it rewrites this file itself. Then edit `~/Library/Application Support/Claude/claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "meteo": {
      "command": "/Users/you/.cargo/bin/mcp-meteo",
      "env": { "METEO_DEFAULT_PLACE": "Lyon, FR" }
    }
  }
}
```

Use an absolute path (no `~`).

### Claude Code

```sh
claude mcp add meteo -e METEO_DEFAULT_PLACE="Lyon, FR" -- ~/.cargo/bin/mcp-meteo
```

### From a terminal

```sh
mcp-meteo --tool get_forecast '{"place": "Lyon", "days": 5}'
mcp-meteo --tool get_hourly '{"place": "45.76, 4.84", "hours": 12}'
mcp-meteo --tool get_alerts '{"place": "Brest"}'
mcp-meteo --call forecast /v1/forecast latitude=48.85 longitude=2.35 current=temperature_2m
```

## Use it as a library

The crate is also a library (`mcp_meteo`): the same client and tools, without the stdio transport. A host such as an app builds the configuration itself and runs the tools by name:

```rust
use mcp_meteo::{client::Client, config::Config, server};

let client = Client::new(Config {
    default_place: Some("Lyon".into()),
    solar_arrays: Some("roof:6:30:S".into()),
    ..Config::default()
})?;
let json = server::run(&client, "get_solar", r#"{"days": 3, "hourly": true}"#).await?;
```

Nothing is read from the environment on that path.

## Configuration

| Variable | Default | |
|---|---|---|
| `METEO_DEFAULT_PLACE` | none | Place used when a tool gets none: a name or `lat,lon` |
| `METEOFRANCE_API_KEY` | none | Enables `get_alerts` and the `alerts` of `get_forecast` |
| `METEO_MODELS` | see [Models](#models) | Comma-separated Open-Meteo model names |
| `METEO_ENSEMBLE_MODELS` | `ecmwf_ifs025_ensemble\|ecmwf_ifs025,dwd_icon_seamless_eps\|icon_seamless` | Comma-separated ensembles; `a\|b` tries `a` then `b`; `none` disables them |
| `METEO_SOLAR_ARRAYS` | none | The panels `get_solar` estimates: `[name:]kWp:tilt:azimuth`, comma-separated |
| `METEO_SOLAR_PERFORMANCE_RATIO` | 0.8 | See [Solar panels](#solar-panels) |
| `METEO_SOLAR_MAX_KW` | none | Inverter limit, in kW |
| `METEO_SOLAR_MODEL` | none | Model `get_solar` takes its value from |
| `METEO_TIMEOUT_SECS` | 20 | HTTP timeout |

## Data and licences

- Weather data by [Open-Meteo.com](https://open-meteo.com/), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Its free API is for **non-commercial use**, below 10 000 calls a day. Underlying models: Météo-France, DWD, ECMWF, NOAA, UK Met Office, each under its own open licence.
- Vigilance: Météo-France, [Licence Ouverte / Open Licence 2.0](https://www.etalab.gouv.fr/licence-ouverte-open-licence/).
- Geocoding: Open-Meteo (GeoNames data); French administrative geography: [geo.api.gouv.fr](https://geo.api.gouv.fr/).

This server is not affiliated with any of them. A forecast is not a safety service: in a dangerous situation, follow the official vigilance and the authorities.

## Licence

MIT
