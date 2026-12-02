//! # renewcast
//!
//! Turn weather forecasts into wind and solar power forecasts.
//!
//! ```
//! use renewcast::{solar, wind, time::Timestamp};
//!
//! // Wind: a 10-turbine offshore farm at 9 m/s (100 m), 8 °C, 1012 hPa.
//! let farm = wind::WindFarm {
//!     curve: wind::PowerCurve::preset("offshore-15mw").unwrap(),
//!     turbines: 10,
//!     hub_height: 150.0,
//!     alpha: 0.11,
//!     losses: 0.10,
//! };
//! let step = farm.power(wind::WindInput {
//!     speed: 9.0, reference_height: 100.0, temp_c: Some(8.0), pressure_hpa: Some(1012.0),
//! });
//! assert!(step.power_kw > 80_000.0 && step.power_kw < 135_000.0);
//!
//! // Solar: a 1 MWp plant in Amsterdam at noon on midsummer, clear sky.
//! let t: Timestamp = "2026-06-21T11:40".parse().unwrap();
//! let sun = solar::position(52.37, 4.90, t);
//! let irr = solar::erbs(solar::clear_sky_ghi(sun.zenith), sun.zenith, solar::extraterrestrial(t));
//! let pv = solar::PvSystem::new(1000.0).ac_power(sun, irr, 22.0, 3.0);
//! assert!(pv.ac_kw > 650.0 && pv.ac_kw <= 1000.0 / 1.2);
//! ```
#![warn(missing_docs)]

pub mod forecast;
pub mod report;
pub mod solar;
pub mod time;
pub mod weather;
pub mod wind;
