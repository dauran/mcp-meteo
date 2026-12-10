//! Where: coordinates given as such, or a place name looked up with Open-Meteo's geocoder.

use serde_json::{Map, Value, json};

use crate::client::{Api, Client};
use crate::util::round2;

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub name: Option<String>,
    pub region: Option<String>,
    pub country: Option<String>,
    pub lat: f64,
    pub lon: f64,
    /// Other places the name could have meant.
    pub also: Vec<String>,
}

impl Place {
    pub fn lat_text(&self) -> String {
        format!("{:.2}", self.lat)
    }

    pub fn lon_text(&self) -> String {
        format!("{:.2}", self.lon)
    }

    pub fn json(&self) -> Map<String, Value> {
        let mut m = Map::new();
        if let Some(name) = &self.name {
            m.insert("name".into(), json!(name));
        }
        if let Some(region) = &self.region {
            m.insert("region".into(), json!(region));
        }
        if let Some(country) = &self.country {
            m.insert("country".into(), json!(country));
        }
        m.insert("lat".into(), json!(self.lat));
        m.insert("lon".into(), json!(self.lon));
        if !self.also.is_empty() {
            m.insert("other_matches".into(), json!(self.also));
        }
        m
    }
}

/// `"48.86, 2.35"` or `"48.86 2.35"`: latitude then longitude, in decimal degrees.
pub fn parse_coords(text: &str) -> Option<Result<(f64, f64), String>> {
    let parts: Vec<&str> = text
        .split([',', ';', ' '])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let [lat, lon] = parts.as_slice() else {
        return None;
    };
    let (lat, lon) = (lat.parse::<f64>().ok()?, lon.parse::<f64>().ok()?);
    Some(
        if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
            Ok((round2(lat), round2(lon)))
        } else {
            Err(format!(
                "'{text}': expected latitude (-90 to 90) then longitude (-180 to 180)"
            ))
        },
    )
}

/// `"Paris, FR"` → the name and the country code.
fn split_country(text: &str) -> (&str, Option<String>) {
    match text.split_once(',') {
        Some((name, rest)) => {
            let rest = rest.trim();
            let code = (rest.len() == 2 && rest.chars().all(|c| c.is_ascii_alphabetic()))
                .then(|| rest.to_ascii_uppercase());
            (name.trim(), code)
        }
        None => (text.trim(), None),
    }
}

/// The place a tool was asked about, or the configured default one.
pub async fn resolve(client: &Client, place: Option<&str>) -> Result<Place, String> {
    let text = place
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .or(client.config().default_place.as_deref())
        .ok_or(
            "no place given and no default one: pass `place` (a name or \"lat,lon\"), or set \
             METEO_DEFAULT_PLACE (the extension's \"Default place\" setting)",
        )?;
    if let Some(coords) = parse_coords(text) {
        let (lat, lon) = coords?;
        return Ok(Place {
            name: None,
            region: None,
            country: None,
            lat,
            lon,
            also: Vec::new(),
        });
    }

    let (name, country) = split_country(text);
    let mut params = vec![
        ("name", name),
        ("count", "5"),
        ("language", "en"),
        ("format", "json"),
    ];
    if let Some(code) = &country {
        params.push(("countryCode", code));
    }
    let answer = client
        .get(Api::Geocoding, "/v1/search", &params)
        .await
        .map_err(|e| e.to_string())?;
    from_geocoding(&answer).ok_or_else(|| {
        format!("no place found for '{text}': try another spelling, \"Name, CC\" or \"lat,lon\"")
    })
}

/// The first match of a geocoding answer (they come by relevance, then population).
pub fn from_geocoding(answer: &Value) -> Option<Place> {
    let results = answer.get("results")?.as_array()?;
    let text = |r: &Value, key: &str| r.get(key).and_then(Value::as_str).map(str::to_owned);
    let label = |r: &Value| {
        [text(r, "name"), text(r, "admin1"), text(r, "country_code")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ")
    };
    let first = results.first()?;
    Some(Place {
        name: text(first, "name"),
        region: text(first, "admin1"),
        country: text(first, "country_code"),
        lat: round2(first.get("latitude")?.as_f64()?),
        lon: round2(first.get("longitude")?.as_f64()?),
        also: results.iter().skip(1).take(3).map(label).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_coordinates() {
        assert_eq!(parse_coords("48.8566, 2.3522"), Some(Ok((48.86, 2.35))));
        assert_eq!(parse_coords("-33.87 151.21"), Some(Ok((-33.87, 151.21))));
        assert!(parse_coords("91, 0").unwrap().is_err());
        assert_eq!(parse_coords("Paris"), None);
        assert_eq!(parse_coords("Paris, FR"), None);
        assert_eq!(parse_coords("1, 2, 3"), None);
    }

    #[test]
    fn splits_the_country() {
        assert_eq!(split_country("Paris, fr"), ("Paris", Some("FR".into())));
        assert_eq!(split_country("Paris, France"), ("Paris", None));
        assert_eq!(split_country(" Paris "), ("Paris", None));
    }

    #[test]
    fn takes_the_first_match() {
        let answer = json!({"results": [
            {"name": "Paris", "latitude": 48.85341, "longitude": 2.3488, "country_code": "FR",
             "admin1": "Île-de-France"},
            {"name": "Paris", "latitude": 33.66, "longitude": -95.55, "country_code": "US",
             "admin1": "Texas"}
        ]});
        let place = from_geocoding(&answer).unwrap();
        assert_eq!((place.lat, place.lon), (48.85, 2.35));
        assert_eq!(place.also, ["Paris, Texas, US"]);
        assert_eq!(place.json()["country"], "FR");
        assert_eq!(from_geocoding(&json!({"generationtime_ms": 0.2})), None);
    }
}
