//! Turning Open-Meteo answers into a cross-checked forecast.
//!
//! Two kinds of spread are reported next to each value:
//!
//! - `models`: lowest and highest value among the deterministic models (AROME/ARPEGE,
//!   ICON, IFS, GFS, UKMO…). The value itself is their median.
//! - `p10_p90`: 10th and 90th percentiles of the ensemble members (IFS ENS, ICON-EPS),
//!   pooled. Raw members, not calibrated: such a range tends to be too narrow.
//!
//! In a multi-model answer every series is named `<variable>_<model>`; with one model the
//! name is the bare variable. Ensemble members are `<variable>_member01`…, the control
//! run is the bare variable.

use serde_json::{Map, Value, json};

use crate::util::{median, modal_weather, quantile, round1, sorted, weekday};

pub const DAILY: &str = "weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,\
                         wind_gusts_10m_max,sunrise,sunset,sunshine_duration,\
                         shortwave_radiation_sum,cloud_cover_mean";
pub const CURRENT: &str = "temperature_2m,relative_humidity_2m,apparent_temperature,\
                           precipitation,weather_code,cloud_cover,wind_speed_10m,\
                           wind_direction_10m,wind_gusts_10m";
pub const HOURLY: &str = "temperature_2m,precipitation,wind_speed_10m,wind_gusts_10m,weather_code,\
                          cloud_cover,shortwave_radiation";
pub const ENSEMBLE_HOURLY: &str = "temperature_2m,precipitation,wind_gusts_10m";

/// Members needed before percentiles mean anything.
const MIN_MEMBERS: usize = 10;
/// Hours a member must cover for its day to count.
const MIN_HOURS: usize = 18;
/// A day counts as wet from this much rain.
const WET_MM: f64 = 1.0;

/// The series of `var` in a `daily` or `hourly` block: one per model or member, with what
/// follows the variable in its name (empty for a bare one).
pub fn series<'a>(block: &'a Value, var: &str) -> Vec<(&'a str, &'a Vec<Value>)> {
    let Some(map) = block.as_object() else {
        return Vec::new();
    };
    map.iter()
        .filter_map(|(key, values)| {
            let rest = key.strip_prefix(var)?;
            let label = if rest.is_empty() {
                ""
            } else {
                rest.strip_prefix('_')?
            };
            Some((label, values.as_array()?))
        })
        .collect()
}

/// The values every series of `var` has at `index`, nulls left out.
fn column(block: &Value, var: &str, index: usize) -> Vec<f64> {
    series(block, var)
        .iter()
        .filter_map(|(_, values)| values.get(index)?.as_f64())
        .collect()
}

pub fn times(block: &Value) -> Vec<&str> {
    block
        .get("time")
        .and_then(Value::as_array)
        .map(|t| t.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// What the sources say of one day, one value per model or member.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Samples {
    pub temp_min: Vec<f64>,
    pub temp_max: Vec<f64>,
    pub rain: Vec<f64>,
    pub gusts: Vec<f64>,
}

impl Samples {
    fn extend(&mut self, other: &Samples) {
        self.temp_min.extend(&other.temp_min);
        self.temp_max.extend(&other.temp_max);
        self.rain.extend(&other.rain);
        self.gusts.extend(&other.gusts);
    }
}

/// An ensemble's members, summed up day by day (local days).
#[derive(Debug, Default)]
pub struct Ensemble {
    pub members: usize,
    pub days: Vec<(String, Samples)>,
}

impl Ensemble {
    /// From the `hourly` block of an ensemble answer.
    pub fn from_hourly(hourly: &Value) -> Self {
        // Hours of each local day, in order.
        let mut days: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, time) in times(hourly).iter().enumerate() {
            let Some(date) = time.get(..10) else { continue };
            match days.last_mut() {
                Some((d, hours)) if d == date => hours.push(i),
                _ => days.push((date.to_owned(), vec![i])),
            }
        }
        let per_day = |var: &str, fold: fn(&[f64]) -> f64| -> Vec<Vec<f64>> {
            let members = series(hourly, var);
            days.iter()
                .map(|(_, hours)| {
                    members
                        .iter()
                        .filter_map(|(_, values)| {
                            let v: Vec<f64> = hours
                                .iter()
                                .filter_map(|&i| values.get(i)?.as_f64())
                                .collect();
                            (v.len() >= MIN_HOURS.min(hours.len()) && !v.is_empty())
                                .then(|| fold(&v))
                        })
                        .collect()
                })
                .collect()
        };
        let max = |v: &[f64]| v.iter().copied().fold(f64::MIN, f64::max);
        let min = |v: &[f64]| v.iter().copied().fold(f64::MAX, f64::min);
        let sum = |v: &[f64]| v.iter().sum::<f64>();
        let mut temp_min = per_day("temperature_2m", min).into_iter();
        let mut temp_max = per_day("temperature_2m", max).into_iter();
        let mut rain = per_day("precipitation", sum).into_iter();
        let mut gusts = per_day("wind_gusts_10m", max).into_iter();
        Ensemble {
            members: series(hourly, "temperature_2m").len(),
            days: days
                .iter()
                // A day cut short by the end of the run (or by its start) would give
                // truncated minima, maxima and sums.
                .map(|(date, hours)| (date.clone(), hours.len() >= MIN_HOURS))
                .map(|(date, whole)| {
                    let samples = Samples {
                        temp_min: temp_min.next().unwrap_or_default(),
                        temp_max: temp_max.next().unwrap_or_default(),
                        rain: rain.next().unwrap_or_default(),
                        gusts: gusts.next().unwrap_or_default(),
                    };
                    (date, if whole { samples } else { Samples::default() })
                })
                .collect(),
        }
    }
}

/// Every ensemble's members for `date`, pooled.
fn pooled(ensembles: &[Ensemble], date: &str) -> Samples {
    let mut all = Samples::default();
    for ensemble in ensembles {
        if let Some((_, samples)) = ensemble.days.iter().find(|(d, _)| d == date) {
            all.extend(samples);
        }
    }
    all
}

/// `{"value": median, "models": [min, max], "p10_p90": [..]}`, or null without any value.
fn metric(models: &[f64], members: &[f64]) -> Value {
    let (det, ens) = (sorted(models), sorted(members));
    let mut m = Map::new();
    let value = match (det.is_empty(), ens.is_empty()) {
        (false, _) => median(&det),
        (true, false) => median(&ens),
        (true, true) => return Value::Null,
    };
    m.insert("value".into(), json!(round1(value)));
    if det.len() >= 2 {
        m.insert(
            "models".into(),
            json!([round1(det[0]), round1(det[det.len() - 1])]),
        );
    }
    if ens.len() >= MIN_MEMBERS {
        m.insert(
            "p10_p90".into(),
            json!([round1(quantile(&ens, 0.1)), round1(quantile(&ens, 0.9))]),
        );
    }
    Value::Object(m)
}

/// How far apart the sources are: the members' p10–p90 when there are enough of them,
/// else the models' range.
fn spread(models: &[f64], members: &[f64]) -> Option<f64> {
    let (det, ens) = (sorted(models), sorted(members));
    if ens.len() >= MIN_MEMBERS {
        Some(quantile(&ens, 0.9) - quantile(&ens, 0.1))
    } else if det.len() >= 2 {
        Some(det[det.len() - 1] - det[0])
    } else {
        None
    }
}

/// Share of the sources (members when there are enough, else models) with a wet day.
fn rain_chance(models: &[f64], members: &[f64]) -> Option<f64> {
    let from = if members.len() >= MIN_MEMBERS {
        members
    } else if models.len() >= 2 {
        models
    } else {
        return None;
    };
    Some(from.iter().filter(|&&mm| mm >= WET_MM).count() as f64 * 100.0 / from.len() as f64)
}

/// 2: the sources agree, 1: roughly, 0: they do not.
fn grade(value: Option<f64>, good: f64, fair: f64) -> Option<u8> {
    value.map(|v| {
        if v <= good {
            2
        } else if v <= fair {
            1
        } else {
            0
        }
    })
}

/// A rule of thumb, not a probability: the day is as sure as its least sure element.
/// Temperature: spread up to 3 °C is good, up to 6 °C fair. Rain: a chance below 15 % or
/// above 85 % is good, below 30 % or above 70 % fair. Gusts: 15 and 30 km/h.
fn confidence(det: &Samples, ens: &Samples) -> (&'static str, Vec<&'static str>) {
    let temp = [
        spread(&det.temp_min, &ens.temp_min),
        spread(&det.temp_max, &ens.temp_max),
    ]
    .into_iter()
    .flatten()
    .reduce(f64::max);
    let rain = rain_chance(&det.rain, &ens.rain).map(|pct| 50.0 - (pct - 50.0).abs());
    let grades = [
        ("temperature", grade(temp, 3.0, 6.0)),
        ("rain", grade(rain, 15.0, 30.0)),
        ("wind", grade(spread(&det.gusts, &ens.gusts), 15.0, 30.0)),
    ];
    let Some(worst) = grades.iter().filter_map(|(_, g)| *g).min() else {
        return ("unknown", Vec::new());
    };
    let label = ["low", "medium", "high"][worst as usize];
    let unsure = if worst < 2 {
        grades
            .iter()
            .filter(|(_, g)| *g == Some(worst))
            .map(|(name, _)| *name)
            .collect()
    } else {
        Vec::new()
    };
    (label, unsure)
}

/// The days of a forecast answer, each value with its spread.
pub fn days(daily: &Value, ensembles: &[Ensemble]) -> Vec<Value> {
    let first_text = |var: &str, i: usize| -> Option<String> {
        series(daily, var)
            .iter()
            .find_map(|(_, values)| values.get(i)?.as_str())
            // "2026-12-10T08:04" → "08:04"
            .map(|t| t.get(11..16).unwrap_or(t).to_owned())
    };
    times(daily)
        .iter()
        .enumerate()
        .map(|(i, date)| {
            let det = Samples {
                temp_min: column(daily, "temperature_2m_min", i),
                temp_max: column(daily, "temperature_2m_max", i),
                rain: column(daily, "precipitation_sum", i),
                gusts: column(daily, "wind_gusts_10m_max", i),
            };
            let ens = pooled(ensembles, date);
            let codes: Vec<i64> = column(daily, "weather_code", i)
                .iter()
                .map(|c| *c as i64)
                .collect();
            let mut day = Map::new();
            day.insert("date".into(), json!(date));
            if let Some(name) = weekday(date) {
                day.insert("weekday".into(), json!(name));
            }
            if let Some(weather) = modal_weather(&codes) {
                day.insert("weather".into(), json!(weather));
            }
            day.insert("temp_min_c".into(), metric(&det.temp_min, &ens.temp_min));
            day.insert("temp_max_c".into(), metric(&det.temp_max, &ens.temp_max));
            day.insert("rain_mm".into(), metric(&det.rain, &ens.rain));
            if let Some(pct) = rain_chance(&det.rain, &ens.rain) {
                day.insert("rain_chance_pct".into(), json!(pct.round() as i64));
            }
            day.insert("gusts_kmh".into(), metric(&det.gusts, &ens.gusts));
            // What the sky lets through: models only, the ensembles are not asked for it.
            let scaled = |var: &str, factor: f64| -> Vec<f64> {
                column(daily, var, i).iter().map(|v| v * factor).collect()
            };
            for (key, var, factor) in [
                ("cloud_cover_pct", "cloud_cover_mean", 1.0),
                // Seconds → hours.
                ("sunshine_h", "sunshine_duration", 1.0 / 3600.0),
                // MJ/m² → kWh/m², on a horizontal surface.
                ("solar_kwh_m2", "shortwave_radiation_sum", 1.0 / 3.6),
            ] {
                let value = metric(&scaled(var, factor), &[]);
                if !value.is_null() {
                    day.insert(key.into(), value);
                }
            }
            let (label, unsure) = confidence(&det, &ens);
            day.insert("confidence".into(), json!(label));
            if !unsure.is_empty() {
                day.insert("uncertain".into(), json!(unsure));
            }
            day.insert("models".into(), json!(det.temp_max.len()));
            if !ens.temp_max.is_empty() {
                day.insert("members".into(), json!(ens.temp_max.len()));
            }
            if let Some(sunrise) = first_text("sunrise", i) {
                day.insert("sunrise".into(), json!(sunrise));
            }
            if let Some(sunset) = first_text("sunset", i) {
                day.insert("sunset".into(), json!(sunset));
            }
            Value::Object(day)
        })
        .collect()
}

/// The `current` block of a forecast answer (Open-Meteo's own blend of models), renamed.
pub fn now(current: &Value) -> Option<Value> {
    let current = current.as_object()?;
    let mut m = Map::new();
    if let Some(time) = current.get("time") {
        m.insert("time".into(), time.clone());
    }
    for (from, to) in [
        ("temperature_2m", "temp_c"),
        ("apparent_temperature", "feels_like_c"),
        ("relative_humidity_2m", "humidity_pct"),
        ("precipitation", "rain_mm"),
        ("cloud_cover", "cloud_cover_pct"),
        ("wind_speed_10m", "wind_kmh"),
        ("wind_direction_10m", "wind_from_deg"),
        ("wind_gusts_10m", "gusts_kmh"),
    ] {
        if let Some(v) = current.get(from).and_then(Value::as_f64) {
            m.insert(to.into(), json!(round1(v)));
        }
    }
    if let Some(code) = current.get("weather_code").and_then(Value::as_i64) {
        m.insert("weather".into(), json!(crate::util::weather_label(code)));
    }
    Some(Value::Object(m))
}

pub const HOURLY_COLUMNS: [&str; 11] = [
    "time",
    "temp_c",
    "temp_range",
    "rain_mm",
    "rain_range",
    "wind_kmh",
    "gusts_kmh",
    "gusts_range",
    "weather",
    "cloud_pct",
    "sun_w_m2",
];

/// Rows of `step` hours out of the `hourly` block of a multi-model answer. Each model is
/// summed up over the row first (mean temperature and wind, rain total, strongest gust),
/// then the models are compared: median, and `[min, max]` as the range. `cloud_pct` and
/// `sun_w_m2` (irradiance on a horizontal surface, mean of the hour before) are medians.
pub fn hourly_rows(hourly: &Value, step: usize) -> Vec<Value> {
    let times = times(hourly);
    let step = step.max(1);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let sum = |v: &[f64]| v.iter().sum::<f64>();
    let max = |v: &[f64]| v.iter().copied().fold(f64::MIN, f64::max);
    (0..times.len())
        .step_by(step)
        .map(|start| {
            let hours = start..(start + step).min(times.len());
            // One value per model that covers the whole row.
            let per_model = |var: &str, fold: &dyn Fn(&[f64]) -> f64| -> Vec<f64> {
                series(hourly, var)
                    .iter()
                    .filter_map(|(_, values)| {
                        let v: Vec<f64> = hours
                            .clone()
                            .filter_map(|i| values.get(i)?.as_f64())
                            .collect();
                        (v.len() == hours.len()).then(|| fold(&v))
                    })
                    .collect()
            };
            let value = |v: &[f64]| {
                let s = sorted(v);
                if s.is_empty() {
                    Value::Null
                } else {
                    json!(round1(median(&s)))
                }
            };
            let range = |v: &[f64]| {
                let s = sorted(v);
                if s.len() < 2 {
                    Value::Null
                } else {
                    json!([round1(s[0]), round1(s[s.len() - 1])])
                }
            };
            let temp = per_model("temperature_2m", &mean);
            let rain = per_model("precipitation", &sum);
            let wind = per_model("wind_speed_10m", &mean);
            let gusts = per_model("wind_gusts_10m", &max);
            let codes: Vec<i64> = hours
                .clone()
                .flat_map(|i| column(hourly, "weather_code", i))
                .map(|c| c as i64)
                .collect();
            json!([
                times[start],
                value(&temp),
                range(&temp),
                value(&rain),
                range(&rain),
                value(&wind),
                value(&gusts),
                range(&gusts),
                modal_weather(&codes),
                value(&per_model("cloud_cover", &mean))
                    .as_f64()
                    .map(f64::round),
                value(&per_model("shortwave_radiation", &mean))
                    .as_f64()
                    .map(f64::round),
            ])
        })
        .collect()
}

/// The models that answered with at least one value, from the names of the series.
pub fn models_present(block: &Value, var: &str) -> Vec<String> {
    series(block, var)
        .iter()
        .filter(|(_, values)| values.iter().any(|v| !v.is_null()))
        .map(|(label, _)| (*label).to_owned())
        .filter(|label| !label.is_empty())
        .collect()
}

#[cfg(test)]
pub mod fixtures {
    use serde_json::{Value, json};

    /// A three-day, three-model answer of the forecast API; the last model stops after
    /// two days.
    pub fn forecast() -> Value {
        json!({
            "latitude": 48.86, "longitude": 2.35, "elevation": 38.0,
            "timezone": "Europe/Paris", "utc_offset_seconds": 3600,
            "current": {"time": "2026-03-02T17:15", "interval": 900, "temperature_2m": 8.0,
                "relative_humidity_2m": 86, "apparent_temperature": 6.7, "precipitation": 0.0,
                "weather_code": 51, "cloud_cover": 100, "wind_speed_10m": 3.7,
                "wind_direction_10m": 151, "wind_gusts_10m": 6.5},
            "daily": {
                "time": ["2026-03-02", "2026-03-03", "2026-03-04"],
                "weather_code_a": [63, 63, 3], "weather_code_b": [61, 63, 1],
                "weather_code_c": [63, 3, null],
                "temperature_2m_max_a": [8.0, 9.0, 7.1], "temperature_2m_max_b": [5.9, 7.6, 6.3],
                "temperature_2m_max_c": [8.6, 10.0, null],
                "temperature_2m_min_a": [3.5, 7.1, 2.8], "temperature_2m_min_b": [3.9, 1.9, -0.2],
                "temperature_2m_min_c": [4.6, 7.0, null],
                "precipitation_sum_a": [11.7, 10.4, 0.0], "precipitation_sum_b": [5.3, 0.4, 0.1],
                "precipitation_sum_c": [7.1, 6.3, null],
                "wind_gusts_10m_max_a": [9.4, 45.7, 43.6], "wind_gusts_10m_max_b": [19.4, 27.4, 22.3],
                "wind_gusts_10m_max_c": [10.8, 34.9, null],
                "sunrise_a": ["2026-03-02T07:28", "2026-03-03T07:26", "2026-03-04T07:24"],
                "sunset_a": ["2026-03-02T18:34", "2026-03-03T18:36", "2026-03-04T18:37"],
                "sunshine_duration_a": [3600.0, 18000.0, 27000.0],
                "sunshine_duration_b": [0.0, 7200.0, 30600.0],
                "shortwave_radiation_sum_a": [3.6, 9.0, 12.6],
                "shortwave_radiation_sum_b": [1.8, 5.4, 14.4],
                "cloud_cover_mean_a": [100, 69, 36], "cloud_cover_mean_b": [100, 94, 27]
            }
        })
    }

    /// An ensemble answer: `members` members over two local days, the second one cut
    /// short after six hours. Member `k` is `k` degrees warmer, and wet when `k` is odd.
    pub fn ensemble(members: usize) -> Value {
        let hours: Vec<String> = (0..30)
            .map(|h| format!("2026-03-{:02}T{:02}:00", 2 + h / 24, h % 24))
            .collect();
        let mut hourly = serde_json::Map::new();
        hourly.insert("time".into(), json!(hours));
        for k in 0..members {
            let suffix = if k == 0 {
                String::new()
            } else {
                format!("_member{k:02}")
            };
            let temp: Vec<f64> = (0..30).map(|h| k as f64 + (h % 24) as f64 / 10.0).collect();
            let rain: Vec<f64> = (0..30)
                .map(|_| if k % 2 == 1 { 0.5 } else { 0.0 })
                .collect();
            let gusts: Vec<f64> = (0..30).map(|_| 20.0 + k as f64).collect();
            hourly.insert(format!("temperature_2m{suffix}"), json!(temp));
            hourly.insert(format!("precipitation{suffix}"), json!(rain));
            hourly.insert(format!("wind_gusts_10m{suffix}"), json!(gusts));
        }
        json!({"hourly": hourly})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_series_by_model_and_member() {
        let block = json!({
            "time": ["a"], "temperature_2m_max_x": [1.0], "temperature_2m_max_y_z": [2.0],
            "temperature_2m_min_x": [0.0], "precipitation": [0.1], "precipitation_member01": [0.2],
            "precipitation_probability": "not a series"
        });
        let mut labels: Vec<&str> = series(&block, "temperature_2m_max")
            .iter()
            .map(|(l, _)| *l)
            .collect();
        labels.sort_unstable();
        assert_eq!(labels, ["x", "y_z"]);
        assert_eq!(series(&block, "precipitation").len(), 2);
        assert_eq!(column(&block, "precipitation", 0), [0.1, 0.2]);
        assert!(series(&json!(null), "x").is_empty());
    }

    #[test]
    fn days_carry_median_and_model_range() {
        let days = days(&fixtures::forecast()["daily"], &[]);
        assert_eq!(days.len(), 3);
        let d0 = &days[0];
        assert_eq!(d0["date"], "2026-03-02");
        assert_eq!(d0["weekday"], "Mon");
        assert_eq!(d0["weather"], "rain");
        assert_eq!(
            d0["temp_max_c"],
            json!({"value": 8.0, "models": [5.9, 8.6]})
        );
        assert_eq!(d0["rain_mm"]["value"], 7.1);
        assert_eq!(d0["rain_chance_pct"], 100);
        assert_eq!(d0["models"], 3);
        assert_eq!(d0["sunrise"], "07:28");
        assert_eq!(d0["confidence"], "high");
        assert_eq!(
            d0["cloud_cover_pct"],
            json!({"value": 100.0, "models": [100.0, 100.0]})
        );
        assert_eq!(
            d0["sunshine_h"],
            json!({"value": 0.5, "models": [0.0, 1.0]})
        );
        assert_eq!(
            d0["solar_kwh_m2"],
            json!({"value": 0.8, "models": [0.5, 1.0]})
        );
        assert!(d0.get("members").is_none());
        // Day 2: one model dry, two wet; minima 5 °C apart.
        let d1 = &days[1];
        assert_eq!(d1["rain_chance_pct"], 67);
        assert_eq!(d1["confidence"], "low");
        assert_eq!(d1["uncertain"], json!(["rain"]));
        // Day 3: the third model has run out.
        assert_eq!(days[2]["models"], 2);
        assert_eq!(days[2]["temp_max_c"]["models"], json!([6.3, 7.1]));
    }

    #[test]
    fn ensemble_days_skip_the_truncated_one() {
        let ens = Ensemble::from_hourly(&fixtures::ensemble(21)["hourly"]);
        assert_eq!(ens.members, 21);
        assert_eq!(ens.days.len(), 2);
        let (date, first) = &ens.days[0];
        assert_eq!(date, "2026-03-02");
        assert_eq!(first.temp_max.len(), 21);
        assert!((sorted(&first.temp_max)[0] - 2.3).abs() < 1e-9);
        assert!((sorted(&first.rain)[20] - 12.0).abs() < 1e-9);
        assert_eq!(ens.days[1].1, Samples::default());
    }

    #[test]
    fn members_give_percentiles_and_rain_chance() {
        let ens = [Ensemble::from_hourly(&fixtures::ensemble(21)["hourly"])];
        let days = days(&fixtures::forecast()["daily"], &ens);
        let d0 = &days[0];
        assert_eq!(d0["members"], 21);
        // Maxima are k + 2.3 for k in 0..=20.
        assert_eq!(d0["temp_max_c"]["p10_p90"], json!([4.3, 20.3]));
        assert_eq!(d0["temp_max_c"]["value"], 8.0);
        // 10 members out of 21 are wet.
        assert_eq!(d0["rain_chance_pct"], 48);
        assert_eq!(d0["confidence"], "low");
        assert_eq!(d0["uncertain"], json!(["temperature", "rain"]));
        // No member covers the next day: back to the models alone.
        assert!(days[1].get("members").is_none());
        assert!(days[1]["temp_max_c"].get("p10_p90").is_none());
    }

    #[test]
    fn few_members_are_not_percentiles() {
        let ens = [Ensemble::from_hourly(&fixtures::ensemble(3)["hourly"])];
        let days = days(&fixtures::forecast()["daily"], &ens);
        assert!(days[0]["temp_max_c"].get("p10_p90").is_none());
        assert_eq!(days[0]["rain_chance_pct"], 100);
    }

    #[test]
    fn current_conditions_are_renamed() {
        let now = now(&fixtures::forecast()["current"]).unwrap();
        assert_eq!(now["temp_c"], 8.0);
        assert_eq!(now["weather"], "drizzle");
        assert_eq!(now["wind_from_deg"], 151.0);
        assert!(now.get("interval").is_none());
    }

    #[test]
    fn hourly_rows_compare_models_per_step() {
        let hourly = json!({
            "time": ["2026-03-02T17:00", "2026-03-02T18:00", "2026-03-02T19:00"],
            "temperature_2m_a": [8.0, 7.0, 6.0], "temperature_2m_b": [6.0, 5.0, null],
            "precipitation_a": [0.0, 0.2, 0.0], "precipitation_b": [0.2, 0.2, null],
            "wind_speed_10m_a": [4.0, 6.0, 5.0], "wind_speed_10m_b": [2.0, 2.0, null],
            "wind_gusts_10m_a": [6.0, 16.0, 9.0], "wind_gusts_10m_b": [10.0, 9.0, null],
            "weather_code_a": [51, 51, 3], "weather_code_b": [51, 61, null],
            "cloud_cover_a": [100, 90, 40], "cloud_cover_b": [80, 70, null],
            "shortwave_radiation_a": [120.0, 60.0, 0.0], "shortwave_radiation_b": [80.0, 20.0, null]
        });
        let rows = hourly_rows(&hourly, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows[0],
            json!([
                "2026-03-02T17:00",
                6.5,
                [5.5, 7.5],
                0.3,
                [0.2, 0.4],
                3.5,
                13.0,
                [10.0, 16.0],
                "drizzle",
                85.0,
                70.0
            ])
        );
        // Only model `a` covers the last, shorter row.
        assert_eq!(
            rows[1],
            json!([
                "2026-03-02T19:00",
                6.0,
                null,
                0.0,
                null,
                5.0,
                9.0,
                null,
                "overcast",
                40.0,
                0.0
            ])
        );
        assert_eq!(hourly_rows(&hourly, 1).len(), 3);
        assert_eq!(models_present(&hourly, "temperature_2m"), ["a", "b"]);
    }
}
