//! Turn a weather series into a power series.

use crate::report::{Row, Series};
use crate::solar::{self, PvSystem};
use crate::time::Timestamp;
use crate::weather::Record;
use crate::wind::{WindFarm, WindInput};

/// How a radiation value relates to its timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RadiationTiming {
    /// Mean over the hour **before** the timestamp, as Open-Meteo and ERA5 report it.
    /// The sun position is taken in the middle of that hour.
    #[default]
    PrecedingHour,
    /// An instantaneous value at the timestamp.
    Instant,
}

/// Wind farm output for every record that has a wind speed.
///
/// Uses the 100 m wind speed when available, otherwise the 10 m speed.
pub fn wind(farm: &WindFarm, records: &[Record]) -> Series {
    let rows = records
        .iter()
        .filter_map(|r| {
            let (speed, reference_height) = match (r.wind_speed_100m, r.wind_speed_10m) {
                (Some(v), _) => (v, 100.0),
                (None, Some(v)) => (v, 10.0),
                (None, None) => return None,
            };
            let step = farm.power(WindInput {
                speed,
                reference_height,
                temp_c: r.temperature_2m,
                pressure_hpa: r.surface_pressure,
            });
            Some(Row {
                time: r.time,
                values: vec![step.hub_speed, step.density],
                power_kw: step.power_kw,
            })
        })
        .collect();
    Series {
        kind: "wind",
        title: format!(
            "{} × {} · hub {} m · shear α {} · losses {:.0}%",
            farm.turbines,
            farm.curve.name(),
            farm.hub_height,
            farm.alpha,
            farm.losses * 100.0
        ),
        capacity_kw: farm.capacity_kw(),
        max_output_kw: farm.capacity_kw() * (1.0 - farm.losses),
        interval_ending: false,
        columns: vec!["hub_wind_ms", "air_density"],
        rows,
    }
}

/// PV plant output for every record that has radiation.
pub fn solar(
    system: &PvSystem,
    lat: f64,
    lon: f64,
    records: &[Record],
    timing: RadiationTiming,
) -> Series {
    let rows = records
        .iter()
        .filter_map(|r| {
            let ghi = r.shortwave_radiation?;
            let t = match timing {
                RadiationTiming::PrecedingHour => r.time.plus_seconds(-1800),
                RadiationTiming::Instant => r.time,
            };
            let sun = solar::position(lat, lon, t);
            let irr = solar::erbs(ghi, sun.zenith, solar::extraterrestrial(t));
            let step = system.ac_power(
                sun,
                irr,
                r.temperature_2m.unwrap_or(15.0),
                r.wind_speed_10m.unwrap_or(2.0),
            );
            Some(Row {
                time: r.time,
                values: vec![sun.elevation().max(-90.0), ghi, step.poa, step.cell_temp],
                power_kw: step.ac_kw,
            })
        })
        .collect();
    Series {
        kind: "solar",
        title: format!(
            "{:.0} kWp · DC/AC {} · tilt {}° · azimuth {}° · losses {:.0}% · {lat:.3}, {lon:.3}",
            system.dc_capacity_kw,
            system.dc_ac_ratio,
            system.tilt,
            system.azimuth,
            system.losses * 100.0
        ),
        capacity_kw: system.ac_capacity_kw(),
        max_output_kw: system.ac_capacity_kw(),
        interval_ending: timing == RadiationTiming::PrecedingHour,
        columns: vec!["sun_elevation", "ghi", "poa", "cell_temp"],
        rows,
    }
}

/// Hourly clear-sky weather for one UTC day: Haurwitz GHI averaged over the preceding
/// hour, with a fixed air temperature and wind speed.
pub fn clear_sky_day(lat: f64, lon: f64, day: Timestamp, temp_c: f64, wind_ms: f64) -> Vec<Record> {
    let midnight = Timestamp(day.0 - day.0.rem_euclid(86_400));
    (1..=24)
        .map(|h| {
            let end = midnight.plus_seconds(h * 3600);
            // Mean over the preceding hour, sampled every 5 minutes.
            let ghi = (0..12)
                .map(|k| {
                    let t = end.plus_seconds(-3600 + 150 + k * 300);
                    solar::clear_sky_ghi(solar::position(lat, lon, t).zenith)
                })
                .sum::<f64>()
                / 12.0;
            Record {
                time: end,
                temperature_2m: Some(temp_c),
                surface_pressure: Some(1013.25),
                wind_speed_10m: Some(wind_ms),
                wind_speed_100m: None,
                shortwave_radiation: Some(ghi),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wind::PowerCurve;

    #[test]
    fn clear_sky_day_shape() {
        let day: Timestamp = "2026-06-21".parse().unwrap();
        let recs = clear_sky_day(52.37, 4.90, day, 20.0, 2.0);
        assert_eq!(recs.len(), 24);
        let ghi: Vec<f64> = recs
            .iter()
            .map(|r| r.shortwave_radiation.unwrap())
            .collect();
        assert_eq!(ghi[0], 0.0); // 00:00-01:00 UTC
        let (peak_hour, peak) =
            ghi.iter()
                .enumerate()
                .fold((0, 0.0), |a, (i, &g)| if g > a.1 { (i, g) } else { a });
        assert!((10..=12).contains(&peak_hour), "peak in hour {peak_hour}");
        assert!(peak > 750.0 && peak < 950.0, "peak {peak}");

        let series = solar(
            &PvSystem::new(1000.0),
            52.37,
            4.90,
            &recs,
            RadiationTiming::PrecedingHour,
        );
        let s = series.summary();
        // A clear midsummer day in the Netherlands: roughly 6-8 kWh per kWp.
        assert!(
            s.energy_kwh > 5_500.0 && s.energy_kwh < 8_500.0,
            "{} kWh",
            s.energy_kwh
        );
    }

    #[test]
    fn wind_prefers_100m() {
        let farm = WindFarm {
            curve: PowerCurve::preset("onshore-3mw").unwrap(),
            turbines: 1,
            hub_height: 100.0,
            alpha: 0.14,
            losses: 0.0,
        };
        let mut r = Record {
            time: Timestamp(0),
            temperature_2m: None,
            surface_pressure: None,
            wind_speed_10m: Some(3.0),
            wind_speed_100m: Some(8.0),
            shortwave_radiation: None,
        };
        let s = wind(&farm, &[r]);
        assert!((s.rows[0].values[0] - 8.0).abs() < 1e-9);
        r.wind_speed_100m = None;
        let s = wind(&farm, &[r]);
        assert!(s.rows[0].values[0] > 3.0 && s.rows[0].values[0] < 5.0);
        r.wind_speed_10m = None;
        assert!(wind(&farm, &[r]).rows.is_empty());
    }
}
