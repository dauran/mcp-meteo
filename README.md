# mcp-meteo

A small, local [MCP](https://modelcontextprotocol.io) server for **weather forecasts built on public data**. Instead of relaying one forecast, it asks several weather models about the same place and tells an AI assistant how much they agree: every figure comes with a range, every day with a confidence level.

- Forecasts: [Open-Meteo](https://open-meteo.com/), which serves the open data of the national weather services (Météo-France AROME and ARPEGE, DWD ICON, ECMWF IFS, NOAA GFS, UK Met Office…) as JSON, without an account.
- Alerts: the official [Météo-France vigilance](https://vigilance.meteofrance.fr/) of French départements, from the [Météo-France API portal](https://portail-api.meteofrance.fr/) (free key).

> 🚧 **Work in progress.** Every call has run against the real APIs, the vigilance on a département at yellow. Orange and red levels, coasts and most phenomena are read as documented: [`docs/weather-apis.md`](docs/weather-apis.md) marks what is verified (✅) and what is not (🔍).

## Tools

| Tool | What it returns |
|---|---|
| `get_forecast` | Current conditions, then one row per day (1 to 7): weather, min and max temperature, rain, gusts, chance of rain, confidence, sunrise and sunset. With a Météo-France key and a place in France, the vigilance of the département comes along |
| `get_hourly` | The coming hours (1 to 72) in rows of 1 to 6 hours: temperature, rain, wind, gusts, weather, with the range of the models |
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

- **Nothing personal is in this repository**, and nothing needs to be: the default place and the API key come from the environment (in Claude Desktop, from the extension's settings).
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

Claude Desktop shows an install dialog with two optional settings: **Default place** and **Météo-France API key**. Update the extension by re-running the script and opening the new bundle.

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

## Configuration

| Variable | Default | |
|---|---|---|
| `METEO_DEFAULT_PLACE` | none | Place used when a tool gets none: a name or `lat,lon` |
| `METEOFRANCE_API_KEY` | none | Enables `get_alerts` and the `alerts` of `get_forecast` |
| `METEO_MODELS` | see [Models](#models) | Comma-separated Open-Meteo model names |
| `METEO_ENSEMBLE_MODELS` | `ecmwf_ifs025_ensemble\|ecmwf_ifs025,dwd_icon_seamless_eps\|icon_seamless` | Comma-separated ensembles; `a\|b` tries `a` then `b`; `none` disables them |
| `METEO_TIMEOUT_SECS` | 20 | HTTP timeout |

## Data and licences

- Weather data by [Open-Meteo.com](https://open-meteo.com/), under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Its free API is for **non-commercial use**, below 10 000 calls a day. Underlying models: Météo-France, DWD, ECMWF, NOAA, UK Met Office, each under its own open licence.
- Vigilance: Météo-France, [Licence Ouverte / Open Licence 2.0](https://www.etalab.gouv.fr/licence-ouverte-open-licence/).
- Geocoding: Open-Meteo (GeoNames data); French administrative geography: [geo.api.gouv.fr](https://geo.api.gouv.fr/).

This server is not affiliated with any of them. A forecast is not a safety service: in a dangerous situation, follow the official vigilance and the authorities.

## Licence

MIT
