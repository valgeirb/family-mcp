//! Tool arguments, checked as strict objects with zod 4's issue texts (mcp-runtime's `input`).

use chrono::{DateTime, NaiveDateTime, Utc};
use mcp_runtime::input::{Parse, object, optional};
use rmcp::model::JsonObject;
use serde_json::Value;

pub const STATION_ID: (i64, i64) = (1, 99_999_999);

pub const DAYS: (i64, i64) = (1, 10);

pub const AREA_ID: (i64, i64) = (1, 99);

pub const WATCH_LIMIT: (i64, i64) = (1, 20);

pub const QUERY_LENGTH: (usize, usize) = (1, 100);

pub const LATITUDE: (f64, f64) = (-90.0, 90.0);

pub const LONGITUDE: (f64, f64) = (-180.0, 180.0);

pub const RADIUS_KM: (i64, i64) = (1, 90);

pub const LABEL_LENGTH: (usize, usize) = (1, 100);

#[derive(Debug, PartialEq)]
pub enum Call {
    SearchStations {
        query: String,
        active: bool,
    },
    Forecast {
        station_id: i64,
        days: i64,
    },
    Observations {
        station_id: i64,
    },
    Alerts {
        area_id: Option<i64>,
        english: bool,
    },
    Watch {
        limit: i64,
    },
    RadarNowcast {
        latitude: f64,
        longitude: f64,
        label: Option<String>,
        radius_km: i64,
        at: Option<DateTime<Utc>>,
    },
}

/// `z.number().int().min(min).max(max)`.
fn integer(parse: &mut Parse, value: Option<&Value>, (min, max): (i64, i64)) -> Option<i64> {
    let Some(number) = value.and_then(Value::as_f64) else {
        parse.wrong_type("number", value);
        return None;
    };

    if number.fract() != 0.0 || !number.is_finite() || number.abs() > 9_007_199_254_740_991.0 {
        parse.issue("Invalid input: expected int, received number".into(), true);
        return None;
    }
    let mut valid = true;

    if number < min as f64 {
        parse.issue(format!("Too small: expected number to be >={min}"), true);
        valid = false;
    }

    if number > max as f64 {
        parse.issue(format!("Too big: expected number to be <={max}"), true);
        valid = false;
    }
    // In range, so the cast is exact.
    valid.then_some(number as i64)
}

fn boolean(parse: &mut Parse, value: Option<&Value>) -> Option<bool> {
    let flag = value.and_then(Value::as_bool);

    if flag.is_none() {
        parse.wrong_type("boolean", value);
    }
    flag
}

/// `z.number().min(min).max(max)` for a coordinate. JSON numbers are finite.
fn coordinate(parse: &mut Parse, value: Option<&Value>, (min, max): (f64, f64)) -> Option<f64> {
    let Some(number) = value.and_then(Value::as_f64) else {
        parse.wrong_type("number", value);
        return None;
    };
    let mut valid = true;

    if number < min {
        parse.issue(format!("Too small: expected number to be >={min}"), true);
        valid = false;
    }

    if number > max {
        parse.issue(format!("Too big: expected number to be <={max}"), true);
        valid = false;
    }
    valid.then_some(number)
}

/// `YYYY-MM-DDTHH:MM` in UTC, with no suffix.
fn at_timestamp(parse: &mut Parse, value: Option<&Value>) -> Option<DateTime<Utc>> {
    let Some(text) = value.and_then(Value::as_str) else {
        parse.wrong_type("string", value);
        return None;
    };

    match NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M") {
        Ok(time) if text.len() == 16 => Some(time.and_utc()),
        _ => {
            parse.issue("expected a UTC timestamp YYYY-MM-DDTHH:MM".into(), true);
            None
        }
    }
}

/// `z.enum(["is", "en"])`: whether English was chosen.
fn language(parse: &mut Parse, value: Option<&Value>) -> Option<bool> {
    match value.and_then(Value::as_str) {
        Some("is") => Some(false),
        Some("en") => Some(true),
        _ => {
            parse.issue(r#"Invalid option: expected one of "is"|"en""#.into(), false);
            None
        }
    }
}

/// The checked arguments of a listed tool, or zod's issue text.
pub fn parse(name: &str, arguments: &JsonObject) -> Result<Call, String> {
    match name {
        "search_stations" => {
            let (query, active) = object(
                arguments,
                &["query", "active"],
                |parse, args| {
                    let query = parse.at("query").string(args.get("query"), QUERY_LENGTH);
                    let active = optional(parse, args, "active", boolean);
                    (query, active)
                },
                |(query, _)| {
                    query
                        .as_deref()
                        .is_some_and(|query| !query.is_empty() && query.trim().is_empty())
                        .then_some("query: must contain a character other than whitespace")
                },
            )?;
            Ok(Call::SearchStations {
                query: query.ok_or_else(String::new)?.trim().to_owned(),
                active: active.unwrap_or(true),
            })
        }
        "get_forecast" => {
            let (station_id, days) = object(
                arguments,
                &["station_id", "days"],
                |parse, args| {
                    let station = integer(
                        &mut parse.at("station_id"),
                        args.get("station_id"),
                        STATION_ID,
                    );
                    let days = optional(parse, args, "days", |parse, value| {
                        integer(parse, value, DAYS)
                    });
                    (station, days)
                },
                |_| None,
            )?;
            Ok(Call::Forecast {
                station_id: station_id.ok_or_else(String::new)?,
                days: days.unwrap_or(DAYS.1),
            })
        }
        "get_observations" => {
            let station_id = object(
                arguments,
                &["station_id"],
                |parse, args| {
                    integer(
                        &mut parse.at("station_id"),
                        args.get("station_id"),
                        STATION_ID,
                    )
                },
                |_| None,
            )?;
            Ok(Call::Observations {
                station_id: station_id.ok_or_else(String::new)?,
            })
        }
        "get_weather_alerts" => {
            let (area_id, english) = object(
                arguments,
                &["area_id", "language"],
                |parse, args| {
                    let area = optional(parse, args, "area_id", |parse, value| {
                        integer(parse, value, AREA_ID)
                    });
                    let english = optional(parse, args, "language", language);
                    (area, english)
                },
                |_| None,
            )?;
            Ok(Call::Alerts {
                area_id,
                english: english.unwrap_or(false),
            })
        }
        "get_weather_watch" => {
            let limit = object(
                arguments,
                &["limit"],
                |parse, args| {
                    optional(parse, args, "limit", |parse, value| {
                        integer(parse, value, WATCH_LIMIT)
                    })
                },
                |_| None,
            )?;
            Ok(Call::Watch {
                limit: limit.unwrap_or(5),
            })
        }
        "get_radar_nowcast" => {
            let (latitude, longitude, label, radius_km, at) = object(
                arguments,
                &["latitude", "longitude", "label", "radius_km", "at"],
                |parse, args| {
                    let latitude =
                        coordinate(&mut parse.at("latitude"), args.get("latitude"), LATITUDE);
                    let longitude =
                        coordinate(&mut parse.at("longitude"), args.get("longitude"), LONGITUDE);
                    let label = optional(parse, args, "label", |parse, value| {
                        parse.string(value, LABEL_LENGTH)
                    });
                    let radius_km = optional(parse, args, "radius_km", |parse, value| {
                        integer(parse, value, RADIUS_KM)
                    });
                    let at = optional(parse, args, "at", at_timestamp);
                    (latitude, longitude, label, radius_km, at)
                },
                |(_, _, label, _, _)| {
                    label
                        .as_deref()
                        .is_some_and(|label| !label.is_empty() && label.trim().is_empty())
                        .then_some("label: must contain a character other than whitespace")
                },
            )?;
            Ok(Call::RadarNowcast {
                latitude: latitude.ok_or_else(String::new)?,
                longitude: longitude.ok_or_else(String::new)?,
                label: label.map(|label| label.trim().to_owned()),
                radius_km: radius_km.unwrap_or(30),
                at,
            })
        }
        _ => Err(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(name: &str, arguments: Value) -> Result<Call, String> {
        parse(name, arguments.as_object().unwrap())
    }

    #[test]
    fn valid_calls_get_their_defaults() {
        assert_eq!(
            call("search_stations", json!({"query": " Reykjavík "})),
            Ok(Call::SearchStations {
                query: "Reykjavík".into(),
                active: true
            })
        );
        assert_eq!(
            call(
                "search_stations",
                json!({"query": "Akureyri", "active": false})
            ),
            Ok(Call::SearchStations {
                query: "Akureyri".into(),
                active: false
            })
        );
        assert_eq!(
            call("get_forecast", json!({"station_id": 1})),
            Ok(Call::Forecast {
                station_id: 1,
                days: 10
            })
        );
        assert_eq!(
            call("get_forecast", json!({"station_id": 1.0, "days": 3})),
            Ok(Call::Forecast {
                station_id: 1,
                days: 3
            })
        );
        assert_eq!(
            call("get_observations", json!({"station_id": 1475})),
            Ok(Call::Observations { station_id: 1475 })
        );
        assert_eq!(
            call("get_weather_alerts", json!({})),
            Ok(Call::Alerts {
                area_id: None,
                english: false
            })
        );
        assert_eq!(
            call(
                "get_weather_alerts",
                json!({"area_id": 3, "language": "en"})
            ),
            Ok(Call::Alerts {
                area_id: Some(3),
                english: true
            })
        );
        assert_eq!(
            call("get_weather_watch", json!({})),
            Ok(Call::Watch { limit: 5 })
        );
        assert_eq!(
            call("get_weather_watch", json!({"limit": 20})),
            Ok(Call::Watch { limit: 20 })
        );
        assert_eq!(
            call(
                "get_radar_nowcast",
                json!({"latitude": 64.1417, "longitude": -21.9266})
            ),
            Ok(Call::RadarNowcast {
                latitude: 64.1417,
                longitude: -21.9266,
                label: None,
                radius_km: 30,
                at: None,
            })
        );
        assert_eq!(
            call(
                "get_radar_nowcast",
                json!({
                    "latitude": 64.068,
                    "longitude": -21.958,
                    "label": " Hafnarfjörður ",
                    "radius_km": 90,
                    "at": "2026-12-10T13:30",
                })
            ),
            Ok(Call::RadarNowcast {
                latitude: 64.068,
                longitude: -21.958,
                label: Some("Hafnarfjörður".into()),
                radius_km: 90,
                at: Some(
                    NaiveDateTime::parse_from_str("2026-12-10T13:30", "%Y-%m-%dT%H:%M")
                        .unwrap()
                        .and_utc()
                ),
            })
        );
    }

    #[test]
    fn bounds_and_types_are_enforced_with_zod_texts() {
        let cases = [
            (
                "search_stations",
                json!({}),
                "query: Invalid input: expected string, received undefined",
            ),
            (
                "search_stations",
                json!({"query": ""}),
                "query: Too small: expected string to have >=1 characters",
            ),
            (
                "search_stations",
                json!({"query": "x".repeat(101)}),
                "query: Too big: expected string to have <=100 characters",
            ),
            (
                "search_stations",
                json!({"query": "   "}),
                "query: must contain a character other than whitespace",
            ),
            (
                "search_stations",
                json!({"query": "a", "active": "yes"}),
                "active: Invalid input: expected boolean, received string",
            ),
            (
                "get_forecast",
                json!({}),
                "station_id: Invalid input: expected number, received undefined",
            ),
            (
                "get_forecast",
                json!({"station_id": "1"}),
                "station_id: Invalid input: expected number, received string",
            ),
            (
                "get_forecast",
                json!({"station_id": 1.5}),
                "station_id: Invalid input: expected int, received number",
            ),
            (
                "get_forecast",
                json!({"station_id": 0}),
                "station_id: Too small: expected number to be >=1",
            ),
            (
                "get_forecast",
                json!({"station_id": 100_000_000}),
                "station_id: Too big: expected number to be <=99999999",
            ),
            (
                "get_forecast",
                json!({"station_id": 1, "days": 0}),
                "days: Too small: expected number to be >=1",
            ),
            (
                "get_forecast",
                json!({"station_id": 1, "days": 11}),
                "days: Too big: expected number to be <=10",
            ),
            (
                "get_observations",
                json!({"station_id": -1}),
                "station_id: Too small: expected number to be >=1",
            ),
            (
                "get_weather_alerts",
                json!({"area_id": 100}),
                "area_id: Too big: expected number to be <=99",
            ),
            (
                "get_weather_alerts",
                json!({"language": "de"}),
                r#"language: Invalid option: expected one of "is"|"en""#,
            ),
            (
                "get_weather_watch",
                json!({"limit": 21}),
                "limit: Too big: expected number to be <=20",
            ),
            (
                "get_weather_watch",
                json!({"limit": 0}),
                "limit: Too small: expected number to be >=1",
            ),
            (
                "get_weather_watch",
                json!({"limit": 5, "x": 1}),
                r#"Unrecognized key: "x""#,
            ),
            (
                "get_radar_nowcast",
                json!({}),
                "latitude: Invalid input: expected number, received undefined, longitude: Invalid input: expected number, received undefined",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64.1, "longitude": "x"}),
                "longitude: Invalid input: expected number, received string",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 91, "longitude": 0}),
                "latitude: Too big: expected number to be <=90",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64, "longitude": -181}),
                "longitude: Too small: expected number to be >=-180",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64.1, "longitude": -21.9, "radius_km": 0}),
                "radius_km: Too small: expected number to be >=1",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64.1, "longitude": -21.9, "radius_km": 91}),
                "radius_km: Too big: expected number to be <=90",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64.1, "longitude": -21.9, "label": "   "}),
                "label: must contain a character other than whitespace",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64.1, "longitude": -21.9, "at": "2026-12-10 13:30"}),
                "at: expected a UTC timestamp YYYY-MM-DDTHH:MM",
            ),
            (
                "get_radar_nowcast",
                json!({"latitude": 64.1, "longitude": -21.9, "at": "2026-13-10T13:30"}),
                "at: expected a UTC timestamp YYYY-MM-DDTHH:MM",
            ),
        ];

        for (name, arguments, issues) in cases {
            assert_eq!(
                call(name, arguments.clone()),
                Err(issues.to_owned()),
                "{name} {arguments}"
            );
        }
    }
}
