//! A rough estimate of what solar panels will produce, from the irradiance each model
//! forecasts on the plane of the panels (Open-Meteo's `global_tilted_irradiance`).
//!
//! `power [kW] = irradiance [W/m²] / 1000 × peak power [kWp] × performance ratio`
//!
//! One figure, the performance ratio, stands for every loss (heat, wiring, inverter,
//! dirt). Shading, snow on the panels and the horizon are not modelled.

use serde_json::{Map, Value, json};

use crate::forecast::{series, times};
use crate::util::{median, round1, round2, sorted, weekday};

pub const DEFAULT_PERFORMANCE_RATIO: f64 = 0.8;
const MAX_ARRAYS: usize = 6;

/// A group of panels sharing one orientation.
#[derive(Debug, Clone, PartialEq)]
pub struct Array {
    pub name: String,
    pub kwp: f64,
    /// Degrees from horizontal: 0 flat, 90 vertical.
    pub tilt: f64,
    /// Degrees from south, as Open-Meteo counts them: 0 south, -90 east, 90 west.
    pub azimuth: f64,
}

impl Array {
    pub fn json(&self) -> Value {
        json!({"name": self.name, "kwp": self.kwp, "tilt": self.tilt, "azimuth": self.azimuth})
    }
}

fn azimuth(text: &str) -> Option<f64> {
    Some(match text.to_ascii_lowercase().as_str() {
        "s" | "south" => 0.0,
        "se" | "southeast" => -45.0,
        "e" | "east" => -90.0,
        "ne" | "northeast" => -135.0,
        "n" | "north" => 180.0,
        "nw" | "northwest" => 135.0,
        "w" | "west" => 90.0,
        "sw" | "southwest" => 45.0,
        number => number.parse().ok()?,
    })
}

/// `"east:10.5:30:-90, west:10.5:30:90"`: for each array an optional name, its peak power
/// in kWp, its tilt and its azimuth (degrees from south, east negative, or a compass
/// point).
pub fn parse_arrays(text: &str) -> Result<Vec<Array>, String> {
    let help = "expected \"[name:]kWp:tilt:azimuth\" for each array, comma-separated, e.g. \
                \"east:4.5:30:-90, west:4.5:30:90\" (azimuth: degrees from south, east \
                negative, or S, E, W, SE…)";
    let mut arrays = Vec::new();
    for (i, item) in text
        .split([',', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .enumerate()
    {
        let parts: Vec<&str> = item.split(':').map(str::trim).collect();
        let (name, numbers) = match parts.as_slice() {
            [kwp, tilt, az] => (format!("array{}", i + 1), [*kwp, *tilt, *az]),
            [name, kwp, tilt, az] if !name.is_empty() => ((*name).to_owned(), [*kwp, *tilt, *az]),
            _ => return Err(format!("solar arrays: '{item}': {help}")),
        };
        let kwp: f64 = numbers[0]
            .trim_end_matches("kWp")
            .trim_end_matches("kwp")
            .trim()
            .parse()
            .map_err(|_| format!("solar arrays: '{item}': {help}"))?;
        let tilt: f64 = numbers[1]
            .parse()
            .map_err(|_| format!("solar arrays: '{item}': {help}"))?;
        let az = azimuth(numbers[2]).ok_or_else(|| format!("solar arrays: '{item}': {help}"))?;
        if !(kwp > 0.0 && kwp <= 1000.0) {
            return Err(format!(
                "solar arrays: '{item}': peak power out of range (kWp)"
            ));
        }
        if !(0.0..=90.0).contains(&tilt) {
            return Err(format!(
                "solar arrays: '{item}': tilt out of range (0 to 90)"
            ));
        }
        if !(-180.0..=180.0).contains(&az) {
            return Err(format!(
                "solar arrays: '{item}': azimuth out of range (-180 to 180, 0 is south)"
            ));
        }
        arrays.push(Array {
            name,
            kwp,
            tilt,
            azimuth: az,
        });
    }
    if arrays.is_empty() {
        return Err(format!("solar arrays: none given: {help}"));
    }
    if arrays.len() > MAX_ARRAYS {
        return Err(format!("solar arrays: at most {MAX_ARRAYS}"));
    }
    Ok(arrays)
}

/// Power of every model, hour by hour, in kW. `None` where a model has no value.
type Power = Vec<(String, Vec<Option<f64>>)>;

/// The irradiance variable to ask for: the latest run, or with `lead_days` the run
/// issued that many days before each hour (Open-Meteo's previous runs API).
pub fn irradiance_variable(lead_days: u32) -> String {
    if lead_days == 0 {
        "global_tilted_irradiance".into()
    } else {
        format!("global_tilted_irradiance_previous_day{lead_days}")
    }
}

/// What one array gives according to each model, from the `hourly` block asked for with
/// its tilt and azimuth; `var` is the irradiance variable asked for.
pub fn array_power(hourly: &Value, var: &str, array: &Array, ratio: f64) -> Power {
    series(hourly, var)
        .into_iter()
        .map(|(model, values)| {
            let kw = values
                .iter()
                .map(|v| Some(v.as_f64()?.max(0.0) / 1000.0 * array.kwp * ratio))
                .collect();
            (model.to_owned(), kw)
        })
        .collect()
}

/// The arrays added up, model by model; `max_kw` is what the inverter lets through.
fn total(arrays: &[Power], max_kw: Option<f64>) -> Power {
    let Some(first) = arrays.first() else {
        return Vec::new();
    };
    first
        .iter()
        .filter_map(|(model, kw)| {
            let others: Vec<&Vec<Option<f64>>> = arrays[1..]
                .iter()
                .map(|a| a.iter().find(|(m, _)| m == model).map(|(_, kw)| kw))
                .collect::<Option<_>>()?;
            let sum = kw
                .iter()
                .enumerate()
                .map(|(i, own)| {
                    let mut sum = (*own)?;
                    for other in &others {
                        sum += (*other.get(i)?)?;
                    }
                    Some(max_kw.map_or(sum, |max| sum.min(max)))
                })
                .collect();
            Some((model.clone(), sum))
        })
        .collect()
}

/// Per model, the sum over `hours` when the model covers all of them.
fn sums(power: &Power, hours: &[usize]) -> Vec<f64> {
    power
        .iter()
        .filter_map(|(_, kw)| hours.iter().map(|&i| *kw.get(i)?).sum::<Option<f64>>())
        .collect()
}

fn range(values: &[f64]) -> Value {
    let s = sorted(values);
    if s.len() < 2 {
        Value::Null
    } else {
        json!([round1(s[0]), round1(s[s.len() - 1])])
    }
}

/// What `estimate` is asked for.
#[derive(Debug, Default, Clone, Copy)]
pub struct Options<'a> {
    /// What the inverter lets through at most, in kW.
    pub max_kw: Option<f64>,
    /// Also return the daylight hours.
    pub hourly: bool,
    /// The first `past` days are before today: what the models computed for them.
    pub past: usize,
    /// Also return each model's own figure, next to the median.
    pub by_model: bool,
    /// The model whose figure is given as the value, where it has one, instead of the
    /// median: the one that proved closest to the real production of the place.
    pub prefer: Option<&'a str>,
}

fn model_name(label: &str) -> &str {
    if label.is_empty() { "model" } else { label }
}

/// The estimate: one row per local day and, when asked, the daylight hours.
pub fn estimate(
    times: &[&str],
    arrays: &[Array],
    per_array: &[Power],
    options: Options<'_>,
) -> (Vec<Value>, Option<Value>) {
    let Options {
        max_kw,
        hourly,
        past,
        by_model,
        prefer,
    } = options;
    let all = total(per_array, max_kw);
    let preferred = prefer.and_then(|name| all.iter().find(|(model, _)| model == name));
    // Hours of each local day, in order.
    let mut days: Vec<(&str, Vec<usize>)> = Vec::new();
    for (i, time) in times.iter().enumerate() {
        let Some(date) = time.get(..10) else { continue };
        match days.last_mut() {
            Some((d, hours)) if *d == date => hours.push(i),
            _ => days.push((date, vec![i])),
        }
    }
    // The preferred model where it has a value, else the median one, hour by hour.
    let profile: Vec<Option<(f64, Vec<f64>)>> = (0..times.len())
        .map(|i| {
            let at: Vec<f64> = all.iter().filter_map(|(_, kw)| *kw.get(i)?).collect();
            let s = sorted(&at);
            let own = preferred.and_then(|(_, kw)| *kw.get(i)?);
            (!s.is_empty()).then(|| (own.unwrap_or_else(|| median(&s)), at))
        })
        .collect();

    let rows = days
        .iter()
        .enumerate()
        .map(|(n, (date, hours))| {
            let mut day = Map::new();
            day.insert("date".into(), json!(date));
            if n < past {
                day.insert("past".into(), json!(true));
            }
            if let Some(name) = weekday(date) {
                day.insert("weekday".into(), json!(name));
            }
            // Each irradiance is the mean of the hour before: kW over an hour are kWh.
            let kwh = sums(&all, hours);
            let s = sorted(&kwh);
            if s.is_empty() {
                day.insert("kwh".into(), Value::Null);
            } else {
                let own = preferred
                    .and_then(|(_, kw)| hours.iter().map(|&i| *kw.get(i)?).sum::<Option<f64>>());
                let mut m = Map::new();
                m.insert(
                    "value".into(),
                    json!(round1(own.unwrap_or_else(|| median(&s)))),
                );
                if s.len() >= 2 {
                    m.insert("models".into(), range(&kwh));
                }
                day.insert("kwh".into(), Value::Object(m));
            }
            if arrays.len() > 1 {
                let mut by = Map::new();
                for (array, power) in arrays.iter().zip(per_array) {
                    let s = sorted(&sums(power, hours));
                    if !s.is_empty() {
                        by.insert(array.name.clone(), json!(round1(median(&s))));
                    }
                }
                day.insert("by_array_kwh".into(), Value::Object(by));
            }
            let peak = hours
                .iter()
                .filter_map(|&i| Some((i, profile[i].as_ref()?.0)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((i, kw)) = peak.filter(|(_, kw)| *kw > 0.0) {
                day.insert("peak_kw".into(), json!(round2(kw)));
                day.insert("peak_time".into(), json!(times[i].get(11..16)));
            }
            day.insert("models".into(), json!(kwh.len()));
            if by_model {
                let mut by = Map::new();
                for (model, kw) in &all {
                    let sum = hours.iter().map(|&i| *kw.get(i)?).sum::<Option<f64>>();
                    by.insert(model_name(model).into(), json!(sum.map(round1)));
                }
                day.insert("by_model_kwh".into(), Value::Object(by));
            }
            Value::Object(day)
        })
        .collect();

    let table = hourly.then(|| {
        let rows: Vec<Value> = profile
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let (kw, at) = p.as_ref()?;
                // Nights are left out.
                at.iter().any(|v| *v >= 0.005).then(|| {
                    let mut row = vec![json!(times[i]), json!(round2(*kw)), range(at)];
                    if by_model {
                        row.extend(
                            all.iter()
                                .map(|(_, kw)| json!(kw.get(i).copied().flatten().map(round2))),
                        );
                    }
                    Value::Array(row)
                })
            })
            .collect();
        let mut columns = vec!["time", "kw", "kw_range"];
        if by_model {
            columns.extend(all.iter().map(|(model, _)| model_name(model)));
        }
        json!({"columns": columns, "rows": rows})
    });
    (rows, table)
}

/// The local times of an `hourly` block.
pub fn hours(hourly: &Value) -> Vec<&str> {
    times(hourly)
}

#[cfg(test)]
pub mod fixtures {
    use serde_json::{Value, json};

    /// Two days of irradiance on a plane from two models; the second model stops after
    /// the first day.
    pub fn irradiance(scale: f64) -> Value {
        irradiance_of("global_tilted_irradiance", scale)
    }

    /// The same, under another variable name.
    pub fn irradiance_of(var: &str, scale: f64) -> Value {
        let time: Vec<String> = (0..48)
            .map(|h| format!("2026-03-{:02}T{:02}:00", 2 + h / 24, h % 24))
            .collect();
        // A triangle from 08:00 to 16:00, peaking at 500 W/m² at noon.
        let shape = |h: usize| {
            let h = (h % 24) as f64;
            (500.0 - (h - 12.0).abs() * 125.0).max(0.0)
        };
        let a: Vec<f64> = (0..48).map(|h| shape(h) * scale).collect();
        let b: Vec<Value> = (0..48)
            .map(|h| {
                if h < 24 {
                    json!(shape(h) * scale * 0.5)
                } else {
                    Value::Null
                }
            })
            .collect();
        let mut hourly = serde_json::Map::new();
        hourly.insert("time".into(), json!(time));
        hourly.insert(format!("{var}_a"), json!(a));
        hourly.insert(format!("{var}_b"), json!(b));
        json!({"elevation": 38.0, "timezone": "Europe/Paris", "hourly": hourly})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_arrays() {
        let arrays = parse_arrays("east:4.5:30:-90, west:4.5kWp:30:W").unwrap();
        assert_eq!(arrays.len(), 2);
        assert_eq!(arrays[0].name, "east");
        assert_eq!(arrays[0].azimuth, -90.0);
        assert_eq!(arrays[1].azimuth, 90.0);
        assert_eq!(arrays[1].kwp, 4.5);
        let one = parse_arrays("3:35:south").unwrap();
        assert_eq!(one[0].name, "array1");
        assert_eq!(one[0].azimuth, 0.0);
        for bad in [
            "",
            "3:35",
            "x:35:0",
            "3:95:0",
            "3:35:200",
            "0:35:0",
            "a:b:c:d:e",
            "3:35:up",
        ] {
            assert!(parse_arrays(bad).is_err(), "{bad}");
        }
        assert!(parse_arrays("1:0:0,1:0:0,1:0:0,1:0:0,1:0:0,1:0:0,1:0:0").is_err());
    }

    fn setup(max_kw: Option<f64>, hourly: bool) -> (Vec<Value>, Option<Value>) {
        setup_with(Options {
            max_kw,
            hourly,
            ..Options::default()
        })
    }

    fn setup_with(options: Options) -> (Vec<Value>, Option<Value>) {
        let arrays = parse_arrays("east:2:30:E, west:2:30:W").unwrap();
        let answers = [fixtures::irradiance(1.0), fixtures::irradiance(0.5)];
        let power: Vec<Power> = arrays
            .iter()
            .zip(&answers)
            .map(|(a, answer)| array_power(&answer["hourly"], "global_tilted_irradiance", a, 0.8))
            .collect();
        let times = hours(&answers[0]["hourly"]);
        estimate(&times, &arrays, &power, options)
    }

    #[test]
    fn names_the_irradiance_of_a_previous_run() {
        assert_eq!(irradiance_variable(0), "global_tilted_irradiance");
        assert_eq!(
            irradiance_variable(3),
            "global_tilted_irradiance_previous_day3"
        );
        // The variable of a previous run is not read as a model of the latest one.
        let answer = fixtures::irradiance_of("global_tilted_irradiance_previous_day1", 1.0);
        let array = parse_arrays("2:30:S").unwrap().remove(0);
        let power = array_power(
            &answer["hourly"],
            "global_tilted_irradiance_previous_day1",
            &array,
            0.8,
        );
        let models: Vec<&str> = power.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(models, ["a", "b"]);
    }

    #[test]
    fn sums_arrays_and_compares_models() {
        let (days, table) = setup(None, false);
        assert!(table.is_none());
        assert_eq!(days.len(), 2);
        // Model a: the triangle is 2000 Wh/m² a day; east 2 kWp × 0.8 → 3.2 kWh, west
        // half of it → 4.8 kWh. Model b gives half of that: 2.4 kWh.
        assert_eq!(days[0]["kwh"], json!({"value": 3.6, "models": [2.4, 4.8]}));
        assert_eq!(days[0]["by_array_kwh"], json!({"east": 2.4, "west": 1.2}));
        assert_eq!(days[0]["weekday"], "Mon");
        assert_eq!(days[0]["models"], 2);
        // Noon: a gives 0.8 + 0.4 = 1.2 kW, b 0.6 kW.
        assert_eq!(days[0]["peak_kw"], 0.9);
        assert_eq!(days[0]["peak_time"], "12:00");
        // Only model a covers the second day.
        assert_eq!(days[1]["kwh"], json!({"value": 4.8}));
        assert_eq!(days[1]["models"], 1);
    }

    #[test]
    fn marks_the_days_before_today() {
        let (days, _) = setup_with(Options {
            past: 1,
            ..Options::default()
        });
        assert_eq!(days[0]["past"], true);
        assert!(days[1].get("past").is_none());
        assert!(setup(None, false).0[0].get("past").is_none());
    }

    #[test]
    fn shows_each_model() {
        let (days, table) = setup_with(Options {
            hourly: true,
            by_model: true,
            ..Options::default()
        });
        assert_eq!(days[0]["by_model_kwh"], json!({"a": 4.8, "b": 2.4}));
        // Model b has nothing for the second day.
        assert_eq!(days[1]["by_model_kwh"], json!({"a": 4.8, "b": null}));
        let table = table.unwrap();
        assert_eq!(
            table["columns"],
            json!(["time", "kw", "kw_range", "a", "b"])
        );
        assert_eq!(
            table["rows"][3],
            json!(["2026-03-02T12:00", 0.9, [0.6, 1.2], 1.2, 0.6])
        );
        assert_eq!(table["rows"][7][4], Value::Null);
        assert!(setup(None, false).0[0].get("by_model_kwh").is_none());
    }

    #[test]
    fn prefers_a_model_where_it_answers() {
        let (days, table) = setup_with(Options {
            hourly: true,
            prefer: Some("b"),
            ..Options::default()
        });
        // The value is model b's, the range still spans both.
        assert_eq!(days[0]["kwh"], json!({"value": 2.4, "models": [2.4, 4.8]}));
        assert_eq!(days[0]["peak_kw"], 0.6);
        // Model b has nothing for the second day: back to the median.
        assert_eq!(days[1]["kwh"], json!({"value": 4.8}));
        assert_eq!(
            table.unwrap()["rows"][3],
            json!(["2026-03-02T12:00", 0.6, [0.6, 1.2]])
        );
        // An unknown name changes nothing.
        let (days, _) = setup_with(Options {
            prefer: Some("zzz"),
            ..Options::default()
        });
        assert_eq!(days[0]["kwh"]["value"], 3.6);
    }

    #[test]
    fn inverter_limit_and_hourly_rows() {
        let (days, table) = setup(Some(1.0), true);
        // Model a is clipped at noon (1.2 → 1.0 kW): 4.8 − 0.2 kWh.
        assert_eq!(days[0]["kwh"]["models"], json!([2.4, 4.6]));
        let table = table.unwrap();
        let rows = table["rows"].as_array().unwrap();
        // 09:00 to 15:00 on both days: the night and the zero ends are left out.
        assert_eq!(rows.len(), 14);
        assert_eq!(rows[0], json!(["2026-03-02T09:00", 0.23, [0.2, 0.3]]));
        assert_eq!(rows[3], json!(["2026-03-02T12:00", 0.8, [0.6, 1.0]]));
        assert_eq!(rows[7][2], Value::Null);
    }
}
