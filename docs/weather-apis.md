# Weather APIs behind mcp-meteo

What the server knows about the APIs it reads. ✅ = seen in a real answer (with the date), 🔍 = from documentation or other clients, not checked yet. Check with `mcp-meteo --call <api> <path> key=value…` and update this file.

## Why these sources

| Source | Kept | Why / why not |
|---|---|---|
| Open-Meteo forecast API | yes | One JSON call returns several national models for a point, no key |
| Open-Meteo ensemble API | yes | Individual members of IFS ENS, ICON-EPS…: percentiles |
| Météo-France `DPVigilance` | yes | The official warning, per département |
| Météo-France AROME/ARPEGE (API portal, data.gouv packages) | no | Same runs as through Open-Meteo, but as GRIB2 grids: a decoder and large downloads for one point |
| Météo-France PE-AROME (fine-scale ensemble) | not yet | What Open-Meteo lacks for the first two days; GRIB2 only |
| Météo-France `DPObs` (stations, 6 min) | not yet | Would give "what is really happening" next to the forecast |
| Infoclimat open data | no | Observations only, key needed, 7 days per request |
| MET Norway Locationforecast | no | Outside the Nordics it is mostly ECMWF again: another API, not another model |

Cross-checking is about **models**, not APIs: two providers relaying the same run agree by construction.

## Open-Meteo forecast API

`GET https://api.open-meteo.com/v1/forecast`

| | |
|---|---|
| ✅ 2026-12-10 | No key. Parameters used: `latitude`, `longitude`, `timezone=auto`, `forecast_days` or `forecast_hours`, `daily`, `hourly`, `current`, `models` |
| ✅ 2026-12-10 | With several `models`, every series of `daily` and `hourly` is named `<variable>_<model>` (`temperature_2m_max_meteofrance_seamless`), `sunrise` and `sunset` included (`forecast::series`) |
| ✅ 2026-12-10 | With one model, series keep the bare variable name |
| ✅ 2026-12-10 | A model past its horizon answers `null` for that day (AROME HD on day 3), it does not fail the request |
| ✅ 2026-12-10 | A model outside its fine domain is not an error either: `meteofrance_seamless` answers worldwide (ARPEGE) |
| ✅ 2026-12-10 | `current` is not suffixed even with several models; its values match the first model listed (`forecast::now`) |
| ✅ 2026-12-10 | `timezone=auto`: times are local to the place, `"2026-12-10T17:00"`, daily `time` is `"2026-12-10"`. The answer carries `timezone`, `utc_offset_seconds` and `elevation` (m) |
| ✅ 2026-12-10 | `icon_seamless` equals `icon_d2` while ICON-D2 runs, `meteofrance_seamless` is close to AROME HD on its first two days: listing both counts a run twice |
| ✅ 2026-12-10 | `precipitation_probability` is `null` for `meteofrance_seamless`: not used, the chance of rain comes from the ensembles |
| ✅ 2026-12-10 | Daily `sunshine_duration` is in seconds, `shortwave_radiation_sum` in MJ/m² (horizontal surface), `cloud_cover_mean` in %. Models disagree a lot on sunshine (7 h against 2 h for the same day): shown with its range |
| ✅ 2026-12-10 | Hourly `cloud_cover` (%) and `shortwave_radiation` (W/m², mean of the hour before) come for every model |
| ✅ 2026-12-10 | Hourly `global_tilted_irradiance` (W/m², mean of the hour before) is computed for the plane given by the request's `tilt` (0 flat to 90) and `azimuth` (0 south, -90 east, 90 west), for every model: an east plane peaks in the morning, a west one in the afternoon. One plane per request (`solar.rs`) |
| ✅ 2026-12-10 | First run of `get_solar` (two arrays, three days): every model answers for both planes; on the third day one of the five does not cover every hour and is left out of that day (`models: 4`). On a changeable day the models spread from 1 to 3.5 (12.6 to 42.9 kWh), on a clear one they agree within 20 % |
| ✅ 2026-12-10 | `past_days=90` puts 90 whole days in front of today in the `hourly` block, for all five models and for `global_tilted_irradiance` too. These are the models' latest computation of each hour, not measurements: on the same past day they still differ by a factor of 1 to 3 |
| ✅ 2026-12-10 | Unknown model: HTTP 400 `{"error": true, "reason": "Invalid value: …"}` (`ApiError::Invalid`) |
| 🔍 | Free tier: non-commercial use, fewer than 10 000 calls a day, 5 000 an hour, 600 a minute; a call with many models or variables counts for more than one |

Units by default: °C, mm, km/h, WMO weather codes (`util::weather_label`).

## Open-Meteo previous runs API

`GET https://previous-runs-api.open-meteo.com/v1/forecast`

| | |
|---|---|
| ✅ 2026-12-10 | Same parameters as the forecast API (`latitude`, `longitude`, `timezone=auto`, `forecast_days`, `past_days`, `hourly`, `models`, `tilt`, `azimuth`). A variable asked as `<variable>_previous_dayN` (N = 1 to 7) gives each hour as forecast by the run issued N days before it; with several models the series are named `<variable>_previous_dayN_<model>` |
| ✅ 2026-12-10 | `global_tilted_irradiance_previous_dayN` is computed for the requested plane, like the bare variable. The bare variable on this API equals the forecast API's latest run (same daily sums in `get_solar`) |
| ✅ 2026-12-10 | `past_days=60` with `previous_day3`: every hour answered for `icon_seamless` |
| ✅ 2026-12-10 | `ukmo_seamless` answers `previous_day1` but only `null` for `previous_day2` and beyond; `icon_seamless`, `meteofrance_seamless`, `ecmwf_ifs025` and `gfs_seamless` answer up to `previous_day3` at least |
| 🔍 | How far back the archive goes for each model (documented from 2024 for most of them) |

To check:

```sh
mcp-meteo --call previous-runs /v1/forecast latitude=45.76 longitude=4.84 timezone=auto \
  past_days=1 forecast_days=1 hourly=global_tilted_irradiance_previous_day2 tilt=30 azimuth=0 \
  models=icon_seamless,ukmo_seamless | head -40
```

## Open-Meteo ensemble API

`GET https://ensemble-api.open-meteo.com/v1/ensemble`

| | |
|---|---|
| ✅ 2026-12-10 | Same parameters as the forecast API: `latitude`, `longitude`, `timezone=auto`, `forecast_days`, `hourly`, `models` |
| ✅ 2026-12-10 | `models=ecmwf_ifs025_ensemble` answers with 51 series per variable, `models=dwd_icon_seamless_eps` with 40 (first run of `--check`). These are the first names of `METEO_ENSEMBLE_MODELS`; the older ones (`ecmwf_ifs025`, `icon_seamless`) stay as fallbacks, tried only after an HTTP 400 |
| ✅ 2026-12-10 | Every member is its own `hourly` series whose name starts with the variable (`forecast::series` finds all of them); summed up per local day by the server, they give percentiles consistent with the deterministic models |
| 🔍 | Exact names of the series: the bare variable for the control run, `<variable>_member01`… for the perturbed ones (read by prefix, so not relied upon) |
| 🔍 | `daily` on this API: the documentation describes it in one place and not in another, hence the `hourly` values and the server's own daily sums (`forecast::Ensemble`) |
| 🔍 | IFS ENS is 3-hourly at the source; Open-Meteo interpolates to hourly |

Each ensemble is asked for separately, so an unknown name or an outage only costs that ensemble: the forecast still comes, with a note in `sources.notes`.

To check:

```sh
mcp-meteo --call ensemble /v1/ensemble latitude=48.85 longitude=2.35 timezone=auto \
  forecast_days=1 hourly=temperature_2m models=dwd_icon_seamless_eps | head -40
```

## Open-Meteo geocoding API

`GET https://geocoding-api.open-meteo.com/v1/search?name=…&count=5&language=en&format=json[&countryCode=FR]`

| | |
|---|---|
| ✅ 2026-12-10 | `results[]`: `name`, `latitude`, `longitude`, `elevation`, `country_code`, `admin1` (region), `admin2`, `timezone`, `population`, `postcodes[]`. Ordered by relevance; the first one is taken, the next three are returned as `other_matches` |
| ✅ 2026-12-10 | No match: HTTP 200 without a `results` key |
| ✅ 2026-12-10 | A French postcode works as `name` |

## geo.api.gouv.fr

`GET https://geo.api.gouv.fr/communes?lat=…&lon=…&fields=nom,codeDepartement`

| | |
|---|---|
| ✅ 2026-12-10 | An array with the commune containing the point: `[{"nom": "Paris", "codeDepartement": "75", "code": "75056"}]` |
| ✅ 2026-12-10 | Outside France: an empty array |

## Météo-France vigilance

`GET https://public-api.meteofrance.fr/public/DPVigilance/v1/cartevigilance/encours`, header `apikey: <key>`

| | |
|---|---|
| ✅ 2026-12-10 | The key comes from portail-api.meteofrance.fr: an account, a subscription to the "Bulletin Vigilance" API, then "Générer Token" with the token type **API Key** (the default, OAuth2, only lasts an hour and is not what the `apikey` header takes) |
| ✅ 2026-12-10 | Answer: `product.update_time`, `product.periods[]` with `echeance` (`"J"` today, `"J1"` tomorrow), `begin_validity_time`, `end_validity_time` and `timelaps.domain_ids[]`, where a département is found by its number as `domain_id` and carries `max_color_id` (first run of `get_alerts`, a département at green on both days) |
| ✅ 2026-12-10 | Times are UTC, `"2026-12-10T15:00:00Z"`; "today" runs until 23:00 UTC, "tomorrow" over the next 24 hours |
| ✅ 2026-12-10 | A phenomenon at yellow or above: `phenomenon_items[]` with `phenomenon_id`, `phenomenon_max_color_id`, `timelaps_items[]` of `begin_time`, `end_time`, `color_id`. Seen on a département at yellow for avalanches (phenomenon 8, colour 2), one slot per period |
| 🔍 | Coasts as a second domain, département + `"10"` |
| 🔍 | Other colours and phenomena, as documented (only green, yellow and avalanches were seen). Colours: 1 green, 2 yellow, 3 orange, 4 red. Phenomena: 1 wind, 2 rain-flood, 3 thunderstorms, 4 river flood, 5 snow-ice, 6 heat wave, 7 extreme cold, 8 avalanches, 9 coastal waves |

Ids are read whether they come as strings or numbers (`vigilance::id`). Another product of the same API, not used: `/textesvigilance/encours` (the text of the bulletins).

To check:

```sh
METEOFRANCE_API_KEY=… mcp-meteo --call vigilance /cartevigilance/encours | head -60
```
