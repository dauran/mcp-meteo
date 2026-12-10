//! Small helpers: statistics over a handful of values, weekdays, WMO weather codes.

/// One decimal: what a forecast is worth.
pub fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Two decimals of a degree, about a kilometre: finer coordinates would not change which
/// grid cell answers, and need not be sent to anyone.
pub fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

pub fn sorted(values: &[f64]) -> Vec<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    v.sort_by(f64::total_cmp);
    v
}

/// Quantile of a sorted, non-empty slice, linearly interpolated.
pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    let pos = q.clamp(0.0, 1.0) * (sorted.len() - 1) as f64;
    let low = pos.floor() as usize;
    let high = pos.ceil() as usize;
    sorted[low] + (sorted[high] - sorted[low]) * (pos - low as f64)
}

pub fn median(sorted: &[f64]) -> f64 {
    quantile(sorted, 0.5)
}

/// Day of the week of a `YYYY-MM-DD` date.
pub fn weekday(date: &str) -> Option<&'static str> {
    let mut parts = date.get(..10)?.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days since 1970-01-01 (a Thursday), proleptic Gregorian calendar.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize])
}

/// WMO weather interpretation code (table 4677, as Open-Meteo serves it) in words.
pub fn weather_label(code: i64) -> &'static str {
    match code {
        0 => "clear",
        1 => "mainly clear",
        2 => "partly cloudy",
        3 => "overcast",
        45 | 48 => "fog",
        51 | 53 | 55 => "drizzle",
        56 | 57 => "freezing drizzle",
        61 => "light rain",
        63 => "rain",
        65 => "heavy rain",
        66 | 67 => "freezing rain",
        71 => "light snow",
        73 => "snow",
        75 => "heavy snow",
        77 => "snow grains",
        80 | 81 => "rain showers",
        82 => "violent rain showers",
        85 | 86 => "snow showers",
        95 => "thunderstorm",
        96 | 99 => "thunderstorm with hail",
        _ => "unknown",
    }
}

/// The weather most of `codes` agree on; between equals, the worst one.
pub fn modal_weather(codes: &[i64]) -> Option<&'static str> {
    let mut tally: Vec<(&'static str, usize, i64)> = Vec::new();
    for &code in codes {
        let label = weather_label(code);
        match tally.iter_mut().find(|(l, _, _)| *l == label) {
            Some(entry) => {
                entry.1 += 1;
                entry.2 = entry.2.max(code);
            }
            None => tally.push((label, 1, code)),
        }
    }
    tally
        .into_iter()
        .max_by_key(|&(_, count, code)| (count, code))
        .map(|(label, _, _)| label)
}

/// At most `max` characters of `text`, on one line: for error messages.
pub fn snippet(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let cut: String = flat.chars().take(max).collect();
        format!("{cut}…")
    }
}

/// `a=1&b=x%20y`
pub fn query(params: &[(&str, &str)]) -> String {
    let mut s = form_urlencoded::Serializer::new(String::new());
    for (k, v) in params {
        s.append_pair(k, v);
    }
    s.finish()
}

/// A parameter of a query string, decoded.
#[cfg(test)]
pub fn query_param(query: &str, key: &str) -> Option<String> {
    form_urlencoded::parse(query.as_bytes())
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantiles_interpolate() {
        let v = sorted(&[4.0, 1.0, 3.0, 2.0, f64::NAN]);
        assert_eq!(v, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(median(&v), 2.5);
        assert_eq!(quantile(&v, 0.0), 1.0);
        assert_eq!(quantile(&v, 1.0), 4.0);
        assert_eq!(median(&[7.0]), 7.0);
        assert!((quantile(&v, 0.1) - 1.3).abs() < 1e-9);
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday("1970-01-01"), Some("Thu"));
        assert_eq!(weekday("2000-02-29"), Some("Tue"));
        assert_eq!(weekday("2026-12-10"), Some("Thu"));
        assert_eq!(weekday("2027-01-01T08:00"), Some("Fri"));
        assert_eq!(weekday("2026-13-01"), None);
        assert_eq!(weekday("soon"), None);
    }

    #[test]
    fn weather_majority_then_worst() {
        assert_eq!(modal_weather(&[63, 63, 3]), Some("rain"));
        assert_eq!(modal_weather(&[3, 63]), Some("rain"));
        assert_eq!(modal_weather(&[80, 81, 3]), Some("rain showers"));
        assert_eq!(modal_weather(&[]), None);
    }

    #[test]
    fn rounding() {
        assert_eq!(round1(7.449), 7.4);
        assert_eq!(round2(48.85661), 48.86);
        assert_eq!(snippet("a  b\nc", 10), "a b c");
        assert_eq!(snippet("abcdef", 3), "abc…");
        assert_eq!(query(&[("a", "1"), ("b", "x y")]), "a=1&b=x+y");
    }
}
