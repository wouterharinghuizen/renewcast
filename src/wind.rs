//! Wind turbines and wind farms.
//!
//! From a weather model's wind speed to farm output:
//!
//! 1. [`shear`]: extrapolate wind speed from the model level (10 m or 100 m) to hub height
//! 2. [`air_density`]: from temperature and pressure, lifted to hub height
//! 3. [`density_corrected_speed`]: IEC 61400-12-1 correction to the curve's reference density
//! 4. [`PowerCurve::power`]: interpolate the turbine's power curve
//! 5. [`WindFarm::power`]: scale to the farm and apply wake, availability and electrical losses

use std::fmt;
use std::path::Path;

/// Reference air density of most published power curves, kg/m³ (15 °C at sea level).
pub const REFERENCE_DENSITY: f64 = 1.225;
/// Specific gas constant of dry air, J/(kg·K).
pub const R_DRY_AIR: f64 = 287.05;
const G: f64 = 9.806_65;

/// Power-law wind shear: speed at `to_height` from a speed at `from_height`.
///
/// `alpha` is about 0.10-0.14 offshore and over open land, 0.2-0.3 over forest or towns.
pub fn shear(speed: f64, from_height: f64, to_height: f64, alpha: f64) -> f64 {
    speed.max(0.0) * (to_height / from_height).powf(alpha)
}

/// Air density in kg/m³ at `height_above_surface`, from temperature (°C) and surface pressure (hPa).
///
/// Uses the ideal gas law for dry air and an isothermal barometric correction to hub height.
pub fn air_density(temp_c: f64, surface_pressure_hpa: f64, height_above_surface: f64) -> f64 {
    let t = temp_c + 273.15;
    let p = surface_pressure_hpa * 100.0 * (-G * height_above_surface / (R_DRY_AIR * t)).exp();
    p / (R_DRY_AIR * t)
}

/// Correct a wind speed so a power curve made at [`REFERENCE_DENSITY`] can be used
/// at another density (IEC 61400-12-1, for pitch-regulated turbines).
pub fn density_corrected_speed(speed: f64, density: f64) -> f64 {
    speed * (density / REFERENCE_DENSITY).cbrt()
}

/// A turbine power curve: power (kW) against hub-height wind speed (m/s).
#[derive(Debug, Clone, PartialEq)]
pub struct PowerCurve {
    name: String,
    /// (speed m/s, power kW), sorted by speed.
    points: Vec<(f64, f64)>,
    cut_out: f64,
}

impl PowerCurve {
    /// A smooth parametric curve: cubic between cut-in and rated speed, flat to cut-out.
    ///
    /// Real curves round off near rated power, so this slightly over-predicts there;
    /// load a manufacturer curve with [`PowerCurve::from_csv`] for real studies.
    pub fn parametric(
        name: &str,
        rated_kw: f64,
        cut_in: f64,
        rated_speed: f64,
        cut_out: f64,
    ) -> Self {
        let mut points = vec![(0.0, 0.0)];
        let steps = 40;
        for i in 0..=steps {
            let v = cut_in + (rated_speed - cut_in) * f64::from(i) / f64::from(steps);
            let frac = (v.powi(3) - cut_in.powi(3)) / (rated_speed.powi(3) - cut_in.powi(3));
            points.push((v, rated_kw * frac));
        }
        points.push((cut_out, rated_kw));
        PowerCurve {
            name: name.to_owned(),
            points,
            cut_out,
        }
    }

    /// Load a curve from a CSV file with columns `speed,power_kw` (a header row is allowed).
    /// The cut-out speed is the last speed in the file.
    pub fn from_csv(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let mut rdr = csv::ReaderBuilder::new()
            .has_headers(false)
            .trim(csv::Trim::All)
            .from_path(path)?;
        let mut points = Vec::new();
        for rec in rdr.records() {
            let rec = rec?;
            let (Some(a), Some(b)) = (rec.get(0), rec.get(1)) else {
                continue;
            };
            if let (Ok(v), Ok(p)) = (a.parse::<f64>(), b.parse::<f64>()) {
                points.push((v, p));
            }
        }
        if points.len() < 2 {
            return Err(format!(
                "{}: need at least two `speed,power_kw` rows",
                path.display()
            )
            .into());
        }
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        let cut_out = points.last().map(|p| p.0).unwrap_or(25.0);
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(PowerCurve {
            name,
            points,
            cut_out,
        })
    }

    /// One of the built-in generic curves, see [`PRESETS`].
    pub fn preset(name: &str) -> Option<Self> {
        PRESETS
            .iter()
            .find(|p| p.name == name)
            .map(|p| PowerCurve::parametric(p.name, p.rated_kw, p.cut_in, p.rated_speed, p.cut_out))
    }

    /// Curve name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Highest power on the curve, kW.
    pub fn rated_kw(&self) -> f64 {
        self.points.iter().map(|p| p.1).fold(0.0, f64::max)
    }

    /// Wind speed above which the turbine shuts down, m/s.
    pub fn cut_out(&self) -> f64 {
        self.cut_out
    }

    /// Power in kW at a hub-height wind speed, by linear interpolation.
    pub fn power(&self, speed: f64) -> f64 {
        if speed.is_nan() || speed <= 0.0 || speed > self.cut_out {
            return 0.0;
        }
        let i = self.points.partition_point(|p| p.0 <= speed);
        if i == 0 {
            return self.points[0].1;
        }
        if i == self.points.len() {
            return self.points[i - 1].1;
        }
        let (v0, p0) = self.points[i - 1];
        let (v1, p1) = self.points[i];
        p0 + (p1 - p0) * (speed - v0) / (v1 - v0)
    }
}

impl fmt::Display for PowerCurve {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({:.1} MW, cut-out {} m/s)",
            self.name,
            self.rated_kw() / 1000.0,
            self.cut_out
        )
    }
}

/// A built-in generic turbine class.
#[derive(Debug, Clone, Copy)]
pub struct Preset {
    /// Name used on the command line.
    pub name: &'static str,
    /// Rated power, kW.
    pub rated_kw: f64,
    /// Cut-in speed, m/s.
    pub cut_in: f64,
    /// Speed at which rated power is reached, m/s.
    pub rated_speed: f64,
    /// Cut-out speed, m/s.
    pub cut_out: f64,
    /// Typical hub height, m.
    pub hub_height: f64,
    /// Short description.
    pub description: &'static str,
}

/// Generic turbine classes. These are **parametric approximations**, not certified
/// curves of any specific turbine model.
pub const PRESETS: &[Preset] = &[
    Preset {
        name: "onshore-3mw",
        rated_kw: 3000.0,
        cut_in: 3.0,
        rated_speed: 12.0,
        cut_out: 25.0,
        hub_height: 100.0,
        description: "generic 3 MW onshore, ~110 m rotor",
    },
    Preset {
        name: "onshore-5mw",
        rated_kw: 5000.0,
        cut_in: 3.0,
        rated_speed: 11.5,
        cut_out: 25.0,
        hub_height: 125.0,
        description: "generic 5 MW onshore, ~150 m rotor",
    },
    Preset {
        name: "offshore-8mw",
        rated_kw: 8000.0,
        cut_in: 3.5,
        rated_speed: 12.5,
        cut_out: 25.0,
        hub_height: 110.0,
        description: "generic 8 MW offshore, ~165 m rotor",
    },
    Preset {
        name: "offshore-15mw",
        rated_kw: 15_000.0,
        cut_in: 3.0,
        rated_speed: 10.6,
        cut_out: 25.0,
        hub_height: 150.0,
        description: "15 MW offshore class, ~240 m rotor",
    },
];

/// A wind farm of identical turbines.
#[derive(Debug, Clone)]
pub struct WindFarm {
    /// The turbine's power curve.
    pub curve: PowerCurve,
    /// Number of turbines.
    pub turbines: u32,
    /// Hub height, m.
    pub hub_height: f64,
    /// Power-law shear exponent.
    pub alpha: f64,
    /// Wake, availability and electrical losses together, as a fraction.
    pub losses: f64,
}

/// Inputs for one time step.
#[derive(Debug, Clone, Copy)]
pub struct WindInput {
    /// Wind speed at `reference_height`, m/s.
    pub speed: f64,
    /// Height of `speed` above the surface, m.
    pub reference_height: f64,
    /// Air temperature at 2 m, °C. Without it the reference density is used.
    pub temp_c: Option<f64>,
    /// Surface pressure, hPa.
    pub pressure_hpa: Option<f64>,
}

/// Result of [`WindFarm::power`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindStep {
    /// Wind speed at hub height, m/s.
    pub hub_speed: f64,
    /// Air density at hub height, kg/m³.
    pub density: f64,
    /// Farm output after losses, kW.
    pub power_kw: f64,
}

impl WindFarm {
    /// Installed capacity in kW.
    pub fn capacity_kw(&self) -> f64 {
        self.curve.rated_kw() * f64::from(self.turbines)
    }

    /// Farm output for one time step.
    pub fn power(&self, input: WindInput) -> WindStep {
        let hub_speed = shear(
            input.speed,
            input.reference_height,
            self.hub_height,
            self.alpha,
        );
        let density = match (input.temp_c, input.pressure_hpa) {
            (Some(t), Some(p)) => air_density(t, p, self.hub_height),
            _ => REFERENCE_DENSITY,
        };
        let v = density_corrected_speed(hub_speed, density);
        let power_kw = self.curve.power(v) * f64::from(self.turbines) * (1.0 - self.losses);
        WindStep {
            hub_speed,
            density,
            power_kw,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    #[test]
    fn standard_atmosphere_density() {
        assert_abs_diff_eq!(air_density(15.0, 1013.25, 0.0), 1.225, epsilon = 0.001);
        // Colder air is denser; air at hub height is thinner.
        assert!(air_density(-5.0, 1013.25, 0.0) > 1.3);
        assert!(air_density(15.0, 1013.25, 150.0) < air_density(15.0, 1013.25, 0.0));
    }

    #[test]
    fn shear_power_law() {
        assert_abs_diff_eq!(shear(8.0, 100.0, 100.0, 0.14), 8.0);
        assert_abs_diff_eq!(
            shear(5.0, 10.0, 100.0, 0.143),
            5.0 * 10f64.powf(0.143),
            epsilon = 1e-12
        );
    }

    #[test]
    fn curve_shape() {
        let c = PowerCurve::preset("onshore-3mw").unwrap();
        assert_eq!(c.power(2.0), 0.0);
        assert_eq!(c.power(30.0), 0.0);
        assert_eq!(c.power(f64::NAN), 0.0);
        assert_abs_diff_eq!(c.power(12.0), 3000.0, epsilon = 1e-9);
        assert_abs_diff_eq!(c.power(20.0), 3000.0, epsilon = 1e-9);
        // Monotonic up to cut-out.
        let mut last = 0.0;
        for i in 0..=250 {
            let p = c.power(f64::from(i) / 10.0);
            assert!(p >= last - 1e-9);
            last = p;
        }
        // Roughly cubic in the middle: doubling 4 → 8 m/s gives far more than double power.
        assert!(c.power(8.0) > 5.0 * c.power(4.0));
    }

    #[test]
    fn farm_scales_and_applies_losses() {
        let farm = WindFarm {
            curve: PowerCurve::preset("offshore-15mw").unwrap(),
            turbines: 10,
            hub_height: 150.0,
            alpha: 0.11,
            losses: 0.1,
        };
        assert_abs_diff_eq!(farm.capacity_kw(), 150_000.0);
        let step = farm.power(WindInput {
            speed: 14.0,
            reference_height: 100.0,
            temp_c: None,
            pressure_hpa: None,
        });
        assert_abs_diff_eq!(step.power_kw, 135_000.0, epsilon = 1e-6);
        assert!(step.hub_speed > 14.0);
    }

    #[test]
    fn all_presets_load() {
        for p in PRESETS {
            let c = PowerCurve::preset(p.name).unwrap();
            assert_abs_diff_eq!(c.rated_kw(), p.rated_kw, epsilon = 1e-9);
        }
        assert!(PowerCurve::preset("nope").is_none());
    }
}
