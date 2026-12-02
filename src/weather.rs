//! Weather input: CSV files and the Open-Meteo API.
//!
//! The CSV columns use Open-Meteo's hourly variable names, so a file written by
//! `renewcast fetch` can be read back directly:
//!
//! | column | unit | needed for |
//! |---|---|---|
//! | `time` | ISO 8601, UTC | both |
//! | `temperature_2m` | °C | air density, cell temperature |
//! | `surface_pressure` | hPa | air density |
//! | `wind_speed_10m` | m/s | wind (if no 100 m speed), module cooling |
//! | `wind_speed_100m` | m/s | wind |
//! | `shortwave_radiation` | W/m², mean over the **preceding** hour | solar |

use std::io::{Read, Write};

use serde::{Deserialize, Serialize};

use crate::time::Timestamp;

/// One hour of weather.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Record {
    /// End of the averaging interval for radiation; instant for the other variables.
    #[serde(with = "ts")]
    pub time: Timestamp,
    /// Air temperature at 2 m, °C.
    pub temperature_2m: Option<f64>,
    /// Surface pressure, hPa.
    pub surface_pressure: Option<f64>,
    /// Wind speed at 10 m, m/s.
    pub wind_speed_10m: Option<f64>,
    /// Wind speed at 100 m, m/s.
    pub wind_speed_100m: Option<f64>,
    /// Global horizontal irradiance, W/m², mean over the preceding hour.
    pub shortwave_radiation: Option<f64>,
}

mod ts {
    use super::Timestamp;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(t: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(t)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Timestamp, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Read records from CSV.
pub fn read_csv(input: impl Read) -> Result<Vec<Record>, csv::Error> {
    csv::ReaderBuilder::new()
        .trim(csv::Trim::All)
        .from_reader(input)
        .deserialize()
        .collect()
}

/// Write records as CSV.
pub fn write_csv(records: &[Record], out: impl Write) -> Result<(), csv::Error> {
    let mut w = csv::Writer::from_writer(out);
    for r in records {
        w.serialize(r)?;
    }
    w.flush()?;
    Ok(())
}

/// The hourly variables requested from Open-Meteo.
pub const OPEN_METEO_VARIABLES: &str =
    "temperature_2m,surface_pressure,wind_speed_10m,wind_speed_100m,shortwave_radiation";

#[derive(Deserialize)]
struct OpenMeteoResponse {
    hourly: OpenMeteoHourly,
}

#[derive(Deserialize)]
struct OpenMeteoHourly {
    time: Vec<String>,
    #[serde(default)]
    temperature_2m: Vec<Option<f64>>,
    #[serde(default)]
    surface_pressure: Vec<Option<f64>>,
    #[serde(default)]
    wind_speed_10m: Vec<Option<f64>>,
    #[serde(default)]
    wind_speed_100m: Vec<Option<f64>>,
    #[serde(default)]
    shortwave_radiation: Vec<Option<f64>>,
}

/// Parse an Open-Meteo JSON response (requested with `timezone=UTC` and `wind_speed_unit=ms`).
pub fn parse_open_meteo(json: &str) -> Result<Vec<Record>, Box<dyn std::error::Error>> {
    let resp: OpenMeteoResponse = serde_json::from_str(json)?;
    let h = resp.hourly;
    let at = |v: &Vec<Option<f64>>, i: usize| v.get(i).copied().flatten();
    h.time
        .iter()
        .enumerate()
        .map(|(i, t)| {
            Ok(Record {
                time: t.parse()?,
                temperature_2m: at(&h.temperature_2m, i),
                surface_pressure: at(&h.surface_pressure, i),
                wind_speed_10m: at(&h.wind_speed_10m, i),
                wind_speed_100m: at(&h.wind_speed_100m, i),
                shortwave_radiation: at(&h.shortwave_radiation, i),
            })
        })
        .collect()
}

/// What to download.
#[derive(Debug, Clone)]
pub enum Period {
    /// The live forecast, up to 16 days ahead.
    Forecast {
        /// Days ahead, 1-16.
        days: u8,
    },
    /// ERA5 reanalysis between two dates (inclusive), `YYYY-MM-DD`.
    Archive {
        /// First day.
        start: String,
        /// Last day.
        end: String,
    },
}

/// The Open-Meteo URL for a location and period.
pub fn open_meteo_url(lat: f64, lon: f64, period: &Period) -> String {
    let common = format!(
        "latitude={lat:.4}&longitude={lon:.4}&hourly={OPEN_METEO_VARIABLES}&wind_speed_unit=ms&timezone=UTC"
    );
    match period {
        Period::Forecast { days } => {
            format!("https://api.open-meteo.com/v1/forecast?{common}&forecast_days={days}")
        }
        Period::Archive { start, end } => format!(
            "https://archive-api.open-meteo.com/v1/archive?{common}&start_date={start}&end_date={end}"
        ),
    }
}

/// Download hourly weather from Open-Meteo (free, no API key, CC BY 4.0).
#[cfg(feature = "fetch")]
pub fn fetch_open_meteo(
    lat: f64,
    lon: f64,
    period: &Period,
) -> Result<Vec<Record>, Box<dyn std::error::Error>> {
    let url = open_meteo_url(lat, lon, period);
    let body = ureq::get(&url)
        .set(
            "User-Agent",
            concat!("renewcast/", env!("CARGO_PKG_VERSION")),
        )
        .call()?
        .into_string()?;
    parse_open_meteo(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"latitude":52.36,"longitude":4.9,"hourly_units":{"time":"iso8601"},
        "hourly":{"time":["2026-06-21T11:00","2026-06-21T12:00"],
        "temperature_2m":[19.5,null],"surface_pressure":[1015.2,1015.0],
        "wind_speed_10m":[4.1,4.4],"wind_speed_100m":[7.9,8.2],"shortwave_radiation":[812.0,830.0]}}"#;

    #[test]
    fn parses_open_meteo_with_nulls() {
        let recs = parse_open_meteo(SAMPLE).unwrap();
        assert_eq!(recs.len(), 2);
        assert_eq!(recs[0].temperature_2m, Some(19.5));
        assert_eq!(recs[1].temperature_2m, None);
        assert_eq!(recs[1].time.to_string(), "2026-06-21T12:00");
    }

    #[test]
    fn csv_round_trip() {
        let recs = parse_open_meteo(SAMPLE).unwrap();
        let mut buf = Vec::new();
        write_csv(&recs, &mut buf).unwrap();
        let text = String::from_utf8(buf.clone()).unwrap();
        assert!(text.starts_with("time,temperature_2m,surface_pressure"));
        assert_eq!(read_csv(buf.as_slice()).unwrap(), recs);
    }

    #[test]
    fn urls() {
        let u = open_meteo_url(52.0, 4.0, &Period::Forecast { days: 3 });
        assert!(u.starts_with("https://api.open-meteo.com/v1/forecast?latitude=52.0000"));
        assert!(u.ends_with("forecast_days=3"));
        let u = open_meteo_url(
            52.0,
            4.0,
            &Period::Archive {
                start: "2026-01-01".into(),
                end: "2026-01-07".into(),
            },
        );
        assert!(u.contains("archive-api") && u.contains("end_date=2026-01-07"));
    }
}
