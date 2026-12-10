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
| ✅ 2026-12-10 | Unknown model: HTTP 400 `{"error": true, "reason": "Invalid value: …"}` (`ApiError::Invalid`) |
| 🔍 | Free tier: non-commercial use, fewer than 10 000 calls a day, 5 000 an hour, 600 a minute; a call with many models or variables counts for more than one |

Units by default: °C, mm, km/h, WMO weather codes (`util::weather_label`).

## Open-Meteo ensemble API

`GET https://ensemble-api.open-meteo.com/v1/ensemble`

| | |
|---|---|
| 🔍 | Same parameters as the forecast API. The documentation's example uses `models=dwd_icon_seamless_eps` |
| 🔍 | Model names changed over time (`icon_seamless` → `dwd_icon_seamless_eps`; for ECMWF, `ecmwf_ifs025` or `ecmwf_ifs025_ensemble`). The server tries the names of `METEO_ENSEMBLE_MODELS` in order and keeps the first one that is not refused with HTTP 400. `--check` shows in `sources.ensembles` which one answered: once known, set the variable to it to save a request |
| 🔍 | Members are separate series: the bare variable is the control run, `<variable>_member01`… the perturbed ones |
| 🔍 | The server asks for `hourly` values (`temperature_2m`, `precipitation`, `wind_gusts_10m`) and sums each member up per local day itself (`forecast::Ensemble`), rather than relying on `daily`, which the documentation describes in one place and not in another |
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
| 🔍 | The key comes from portail-api.meteofrance.fr: an account, a subscription to the vigilance API, then a token of the "API key" type |
| 🔍 | Answer: `product.update_time`, `product.periods[]` with `echeance` (`"J"` today, `"J1"` tomorrow), `begin_validity_time`, `end_validity_time` and `timelaps.domain_ids[]` |
| 🔍 | A domain: `domain_id` (département number as a string, `"FRA"` for the country, département + `"10"` for a coast), `max_color_id`, `phenomenon_items[]` |
| 🔍 | A phenomenon: `phenomenon_id`, `phenomenon_max_color_id`, `timelaps_items[]` of `begin_time`, `end_time`, `color_id` |
| 🔍 | Colours: 1 green, 2 yellow, 3 orange, 4 red. Phenomena: 1 wind, 2 rain-flood, 3 thunderstorms, 4 river flood, 5 snow-ice, 6 heat wave, 7 extreme cold, 8 avalanches, 9 coastal waves |

Ids are read whether they come as strings or numbers (`vigilance::id`). Another product of the same API, not used: `/textesvigilance/encours` (the text of the bulletins).

To check:

```sh
METEOFRANCE_API_KEY=… mcp-meteo --call vigilance /cartevigilance/encours | head -60
```
