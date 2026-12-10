//! Météo-France vigilance: the official warning level of each French département, for
//! today and tomorrow, per phenomenon.
//!
//! `GET /cartevigilance/encours` answers
//! `product.periods[].timelaps.domain_ids[].phenomenon_items[].timelaps_items[]`, with
//! colours as ids (1 green … 4 red). A département is a `domain_id` ("38"); its coast, when
//! it has one, is a second domain ("3410").

use serde_json::{Map, Value, json};

pub const MAP_PATH: &str = "/cartevigilance/encours";

fn level(id: i64) -> &'static str {
    match id {
        1 => "green",
        2 => "yellow",
        3 => "orange",
        4 => "red",
        _ => "unknown",
    }
}

fn phenomenon(id: &str) -> &'static str {
    match id {
        "1" => "wind",
        "2" => "rain_flood",
        "3" => "thunderstorms",
        "4" => "river_flood",
        "5" => "snow_ice",
        "6" => "heat_wave",
        "7" => "extreme_cold",
        "8" => "avalanches",
        "9" => "coastal_waves",
        _ => "other",
    }
}

/// Ids come as numbers or as strings depending on the field.
fn id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn int(v: Option<&Value>) -> Option<i64> {
    id(v)?.parse().ok()
}

/// "1" → "01", "2a" → "2A". `None` when it does not look like a département.
pub fn department(text: &str) -> Option<String> {
    let t = text.trim().to_ascii_uppercase();
    let t = if t.len() == 1 { format!("0{t}") } else { t };
    let ok = match t.len() {
        2 => t == "2A" || t == "2B" || t.chars().all(|c| c.is_ascii_digit()),
        3 => t.starts_with("97") && t.chars().all(|c| c.is_ascii_digit()),
        _ => false,
    };
    (ok && t != "00").then_some(t)
}

/// What one domain (a département or its coast) is warned of over one period: its level,
/// and the phenomena at yellow or above with their time slots.
fn domain(domain: &Value) -> Value {
    let mut phenomena = Vec::new();
    for item in domain
        .get("phenomenon_items")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let max = int(item.get("phenomenon_max_color_id")).unwrap_or(0);
        if max < 2 {
            continue;
        }
        let slots: Vec<Value> = item
            .get("timelaps_items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(|slot| {
                let colour = int(slot.get("color_id"))?;
                (colour >= 2).then(|| {
                    json!({
                        "from": slot.get("begin_time"),
                        "to": slot.get("end_time"),
                        "level": level(colour),
                    })
                })
            })
            .collect();
        phenomena.push(json!({
            "phenomenon": phenomenon(&id(item.get("phenomenon_id")).unwrap_or_default()),
            "level": level(max),
            "periods": slots,
        }));
    }
    let mut m = Map::new();
    m.insert(
        "level".into(),
        json!(level(int(domain.get("max_color_id")).unwrap_or(0))),
    );
    if !phenomena.is_empty() {
        m.insert("phenomena".into(), json!(phenomena));
    }
    Value::Object(m)
}

/// The warnings of one département out of the whole map.
pub fn alerts(map: &Value, department: &str) -> Result<Value, String> {
    let product = map
        .get("product")
        .ok_or("Météo-France vigilance: unexpected answer (no `product`)")?;
    let coast = format!("{department}10");
    let mut out = Map::new();
    out.insert("department".into(), json!(department));
    if let Some(updated) = product.get("update_time") {
        out.insert("updated".into(), updated.clone());
    }
    let mut found = false;
    for period in product
        .get("periods")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let key = match period.get("echeance").and_then(Value::as_str) {
            Some("J") => "today",
            Some("J1") => "tomorrow",
            _ => continue,
        };
        let domains = period
            .pointer("/timelaps/domain_ids")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let find = |wanted: &str| {
            domains
                .iter()
                .find(|d| id(d.get("domain_id")).as_deref() == Some(wanted))
        };
        let Some(land) = find(department) else {
            continue;
        };
        found = true;
        let mut day = domain(land);
        if let Some(m) = day.as_object_mut() {
            m.insert(
                "valid".into(),
                json!([
                    period.get("begin_validity_time"),
                    period.get("end_validity_time")
                ]),
            );
            if let Some(sea) = find(&coast) {
                m.insert("coast".into(), domain(sea));
            }
        }
        out.insert(key.into(), day);
    }
    if !found {
        return Err(format!(
            "no vigilance for département '{department}': the map covers mainland France and \
             Corsica"
        ));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
pub mod fixtures {
    use serde_json::{Value, json};

    /// A map with two départements, in the shape Météo-France documents.
    pub fn map() -> Value {
        let slot = |from: &str, to: &str, colour: i64| json!({"begin_time": from, "end_time": to, "color_id": colour});
        json!({"product": {
        "warning_type": "vigilance", "update_time": "2026-03-02T15:00:00Z",
        "domain_id": "FRA",
        "periods": [
            {"echeance": "J", "begin_validity_time": "2026-03-02T15:00:00Z",
             "end_validity_time": "2026-03-02T23:00:00Z",
             "timelaps": {"domain_ids": [
                {"domain_id": "75", "max_color_id": 1, "phenomenon_items": [
                    {"phenomenon_id": "1", "phenomenon_max_color_id": 1, "timelaps_items": [
                        slot("2026-03-02T15:00:00Z", "2026-03-02T23:00:00Z", 1)]}]},
                {"domain_id": "29", "max_color_id": 3, "phenomenon_items": [
                    {"phenomenon_id": "1", "phenomenon_max_color_id": 3, "timelaps_items": [
                        slot("2026-03-02T15:00:00Z", "2026-03-02T18:00:00Z", 2),
                        slot("2026-03-02T18:00:00Z", "2026-03-02T23:00:00Z", 3)]},
                    {"phenomenon_id": 5, "phenomenon_max_color_id": "1", "timelaps_items": []}]},
                {"domain_id": "2910", "max_color_id": 2, "phenomenon_items": [
                    {"phenomenon_id": "9", "phenomenon_max_color_id": 2, "timelaps_items": [
                        slot("2026-03-02T15:00:00Z", "2026-03-02T23:00:00Z", 2)]}]}
             ]}},
            {"echeance": "J1", "begin_validity_time": "2026-03-02T23:00:00Z",
             "end_validity_time": "2026-03-03T23:00:00Z",
             "timelaps": {"domain_ids": [
                {"domain_id": "75", "max_color_id": 2, "phenomenon_items": [
                    {"phenomenon_id": "2", "phenomenon_max_color_id": 2, "timelaps_items": [
                        slot("2026-03-03T05:00:00Z", "2026-03-03T11:00:00Z", 2)]}]},
                {"domain_id": "29", "max_color_id": 1, "phenomenon_items": []}
             ]}}
        ]}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_departments() {
        assert_eq!(department("1").as_deref(), Some("01"));
        assert_eq!(department(" 2a ").as_deref(), Some("2A"));
        assert_eq!(department("75").as_deref(), Some("75"));
        assert_eq!(department("974").as_deref(), Some("974"));
        for no in ["", "0", "2C", "750", "Paris", "7510"] {
            assert_eq!(department(no), None, "{no}");
        }
    }

    #[test]
    fn keeps_what_is_yellow_or_above() {
        let out = alerts(&fixtures::map(), "29").unwrap();
        assert_eq!(out["today"]["level"], "orange");
        let wind = &out["today"]["phenomena"][0];
        assert_eq!(wind["phenomenon"], "wind");
        assert_eq!(wind["level"], "orange");
        assert_eq!(wind["periods"].as_array().unwrap().len(), 2);
        assert_eq!(wind["periods"][1]["level"], "orange");
        assert_eq!(out["today"]["phenomena"].as_array().unwrap().len(), 1);
        assert_eq!(
            out["today"]["coast"]["phenomena"][0]["phenomenon"],
            "coastal_waves"
        );
        assert_eq!(out["tomorrow"]["level"], "green");
        assert!(out["tomorrow"].get("phenomena").is_none());
        assert_eq!(out["updated"], "2026-03-02T15:00:00Z");
    }

    #[test]
    fn green_today_yellow_tomorrow() {
        let out = alerts(&fixtures::map(), "75").unwrap();
        assert_eq!(out["today"]["level"], "green");
        assert!(out["today"].get("phenomena").is_none());
        assert!(out["today"].get("coast").is_none());
        assert_eq!(out["tomorrow"]["phenomena"][0]["phenomenon"], "rain_flood");
    }

    #[test]
    fn unknown_department_or_shape() {
        assert!(
            alerts(&fixtures::map(), "974")
                .unwrap_err()
                .contains("'974'")
        );
        assert!(alerts(&json!({}), "75").unwrap_err().contains("product"));
    }
}
