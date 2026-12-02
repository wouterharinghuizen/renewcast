//! Solar geometry and a PVWatts-style photovoltaic model.
//!
//! The chain from a weather model to AC power:
//!
//! 1. [`position`]: sun zenith and azimuth (NOAA solar calculator equations)
//! 2. [`erbs`]: split global horizontal irradiance (GHI) into direct (DNI) and diffuse (DHI)
//! 3. [`plane_of_array`]: irradiance on a tilted panel (isotropic sky, ASHRAE incidence loss)
//! 4. [`cell_temperature`]: Faiman model
//! 5. [`PvSystem::ac_power`]: PVWatts DC model, system losses and inverter clipping

use crate::time::Timestamp;

/// Solar constant in W/m².
pub const SOLAR_CONSTANT: f64 = 1361.0;

/// Where the sun is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SunPosition {
    /// Angle from straight up, degrees. Above 90 the sun is below the horizon.
    pub zenith: f64,
    /// Compass bearing, degrees clockwise from north.
    pub azimuth: f64,
}

impl SunPosition {
    /// Elevation above the horizon in degrees.
    pub fn elevation(&self) -> f64 {
        90.0 - self.zenith
    }
}

/// Sun position for a place and time, using the NOAA solar calculator equations.
///
/// Accurate to about 0.01° between 1800 and 2100, which is far better than any
/// weather input. Atmospheric refraction is included for elevations above -0.575°.
pub fn position(lat: f64, lon: f64, t: Timestamp) -> SunPosition {
    let jc = (t.julian_day() - 2_451_545.0) / 36_525.0;
    let l0 = (280.466_46 + jc * (36_000.769_83 + jc * 0.000_303_2)).rem_euclid(360.0);
    let m = 357.529_11 + jc * (35_999.050_29 - 0.000_153_7 * jc);
    let e = 0.016_708_634 - jc * (0.000_042_037 + 0.000_000_126_7 * jc);
    let mr = m.to_radians();
    let center = mr.sin() * (1.914_602 - jc * (0.004_817 + 0.000_014 * jc))
        + (2.0 * mr).sin() * (0.019_993 - 0.000_101 * jc)
        + (3.0 * mr).sin() * 0.000_289;
    let omega = (125.04 - 1934.136 * jc).to_radians();
    let apparent_long = (l0 + center - 0.005_69 - 0.004_78 * omega.sin()).to_radians();
    let mean_obliq =
        23.0 + (26.0 + (21.448 - jc * (46.815 + jc * (0.000_59 - jc * 0.001_813))) / 60.0) / 60.0;
    let obliq = (mean_obliq + 0.002_56 * omega.cos()).to_radians();
    let decl = (obliq.sin() * apparent_long.sin()).asin();

    let y = (obliq / 2.0).tan().powi(2);
    let l0r = l0.to_radians();
    let eq_time = 4.0
        * (y * (2.0 * l0r).sin() - 2.0 * e * mr.sin() + 4.0 * e * y * mr.sin() * (2.0 * l0r).cos()
            - 0.5 * y * y * (4.0 * l0r).sin()
            - 1.25 * e * e * (2.0 * mr).sin())
        .to_degrees();

    let true_solar_time = (t.minutes_of_day() + eq_time + 4.0 * lon).rem_euclid(1440.0);
    let hour_angle = true_solar_time / 4.0 - 180.0;
    let (latr, har) = (lat.to_radians(), hour_angle.to_radians());
    let cos_zen = (latr.sin() * decl.sin() + latr.cos() * decl.cos() * har.cos()).clamp(-1.0, 1.0);
    let zenith = cos_zen.acos();

    let denom = latr.cos() * zenith.sin();
    let azimuth = if denom.abs() < 1e-12 {
        180.0
    } else {
        let a = ((latr.sin() * zenith.cos() - decl.sin()) / denom)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        if hour_angle > 0.0 {
            (a + 180.0).rem_euclid(360.0)
        } else {
            (540.0 - a).rem_euclid(360.0)
        }
    };

    let elevation = 90.0 - zenith.to_degrees();
    SunPosition {
        zenith: 90.0 - (elevation + refraction(elevation)),
        azimuth,
    }
}

/// Atmospheric refraction correction in degrees (NOAA approximation).
fn refraction(elevation: f64) -> f64 {
    if elevation > 85.0 {
        return 0.0;
    }
    let te = elevation.to_radians().tan();
    let arcsec = if elevation > 5.0 {
        58.1 / te - 0.07 / te.powi(3) + 0.000_086 / te.powi(5)
    } else if elevation > -0.575 {
        1735.0
            + elevation * (-518.2 + elevation * (103.4 + elevation * (-12.79 + elevation * 0.711)))
    } else {
        -20.772 / te
    };
    arcsec / 3600.0
}

/// Extraterrestrial irradiance on a plane facing the sun, W/m² (Spencer-style
/// eccentricity correction).
pub fn extraterrestrial(t: Timestamp) -> f64 {
    let b = 2.0 * std::f64::consts::PI * f64::from(t.day_of_year()) / 365.0;
    SOLAR_CONSTANT
        * (1.000_11
            + 0.034_221 * b.cos()
            + 0.001_28 * b.sin()
            + 0.000_719 * (2.0 * b).cos()
            + 0.000_077 * (2.0 * b).sin())
}

/// Clear-sky GHI in W/m² (Haurwitz 1945). Needs only the zenith angle.
pub fn clear_sky_ghi(zenith: f64) -> f64 {
    let cz = zenith.to_radians().cos();
    if cz <= 0.0 {
        0.0
    } else {
        1098.0 * cz * (-0.059 / cz).exp()
    }
}

/// Irradiance components in W/m².
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Irradiance {
    /// Global horizontal.
    pub ghi: f64,
    /// Direct normal.
    pub dni: f64,
    /// Diffuse horizontal.
    pub dhi: f64,
}

/// Split GHI into direct and diffuse with the Erbs et al. (1982) correlation.
pub fn erbs(ghi: f64, zenith: f64, extraterrestrial: f64) -> Irradiance {
    let ghi = ghi.max(0.0);
    let cz = zenith.to_radians().cos();
    // Below ~3° elevation the clearness index is meaningless: treat everything as diffuse.
    if cz < 0.052 || ghi == 0.0 {
        return Irradiance {
            ghi,
            dni: 0.0,
            dhi: ghi,
        };
    }
    let kt = (ghi / (extraterrestrial * cz)).clamp(0.0, 1.0);
    let diffuse_fraction = if kt <= 0.22 {
        1.0 - 0.09 * kt
    } else if kt <= 0.80 {
        0.9511 - 0.1604 * kt + 4.388 * kt.powi(2) - 16.638 * kt.powi(3) + 12.336 * kt.powi(4)
    } else {
        0.165
    };
    let dhi = diffuse_fraction * ghi;
    let dni = ((ghi - dhi) / cz).min(extraterrestrial);
    Irradiance { ghi, dni, dhi }
}

/// Cosine of the angle of incidence between the sun and the panel normal.
pub fn cos_incidence(sun: SunPosition, tilt: f64, panel_azimuth: f64) -> f64 {
    let (z, t) = (sun.zenith.to_radians(), tilt.to_radians());
    z.cos() * t.cos() + z.sin() * t.sin() * (sun.azimuth - panel_azimuth).to_radians().cos()
}

/// Plane-of-array irradiance in W/m² for an isotropic sky, with ground reflection
/// and the ASHRAE incidence angle modifier (b0 = 0.05) on the direct part.
pub fn plane_of_array(
    irr: Irradiance,
    sun: SunPosition,
    tilt: f64,
    panel_azimuth: f64,
    albedo: f64,
) -> f64 {
    let cos_aoi = cos_incidence(sun, tilt, panel_azimuth);
    let iam = if cos_aoi <= 0.0 {
        0.0
    } else {
        (1.0 - 0.05 * (1.0 / cos_aoi - 1.0)).clamp(0.0, 1.0)
    };
    let beam = if sun.zenith < 90.0 {
        irr.dni * cos_aoi.max(0.0) * iam
    } else {
        0.0
    };
    let ct = tilt.to_radians().cos();
    let sky = irr.dhi * (1.0 + ct) / 2.0;
    let ground = irr.ghi * albedo * (1.0 - ct) / 2.0;
    (beam + sky + ground).max(0.0)
}

/// Cell temperature in °C with the Faiman model (U0 = 25, U1 = 6.84, as in PVsyst/pvlib defaults).
pub fn cell_temperature(poa: f64, air_temp: f64, wind_speed: f64) -> f64 {
    air_temp + poa / (25.0 + 6.84 * wind_speed.max(0.0))
}

/// A PV plant.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PvSystem {
    /// DC nameplate at standard test conditions, kWp.
    pub dc_capacity_kw: f64,
    /// DC/AC ratio; the inverter limit is `dc_capacity_kw / dc_ac_ratio`.
    pub dc_ac_ratio: f64,
    /// Panel tilt from horizontal, degrees.
    pub tilt: f64,
    /// Panel azimuth, degrees clockwise from north (180 = south).
    pub azimuth: f64,
    /// Power temperature coefficient per °C, e.g. -0.0037.
    pub gamma: f64,
    /// Soiling, mismatch, wiring, degradation etc., as a fraction (PVWatts default 0.14).
    pub losses: f64,
    /// Nominal inverter efficiency.
    pub inverter_efficiency: f64,
    /// Ground reflectance.
    pub albedo: f64,
}

impl PvSystem {
    /// A south-facing, 35° tilted system with typical crystalline silicon parameters.
    pub fn new(dc_capacity_kw: f64) -> Self {
        PvSystem {
            dc_capacity_kw,
            dc_ac_ratio: 1.2,
            tilt: 35.0,
            azimuth: 180.0,
            gamma: -0.0037,
            losses: 0.14,
            inverter_efficiency: 0.96,
            albedo: 0.2,
        }
    }

    /// Inverter AC limit in kW.
    pub fn ac_capacity_kw(&self) -> f64 {
        self.dc_capacity_kw / self.dc_ac_ratio
    }

    /// DC power in kW for a plane-of-array irradiance and cell temperature.
    pub fn dc_power(&self, poa: f64, cell_temp: f64) -> f64 {
        (self.dc_capacity_kw * poa / 1000.0 * (1.0 + self.gamma * (cell_temp - 25.0))).max(0.0)
    }

    /// AC power in kW and the intermediate values, from weather at one time step.
    pub fn ac_power(
        &self,
        sun: SunPosition,
        irr: Irradiance,
        air_temp: f64,
        wind_speed: f64,
    ) -> PvStep {
        let poa = plane_of_array(irr, sun, self.tilt, self.azimuth, self.albedo);
        let cell = cell_temperature(poa, air_temp, wind_speed);
        let dc = self.dc_power(poa, cell) * (1.0 - self.losses);
        let ac = (dc * self.inverter_efficiency).min(self.ac_capacity_kw());
        PvStep {
            poa,
            cell_temp: cell,
            dc_kw: dc,
            ac_kw: ac,
            clipped: dc * self.inverter_efficiency > self.ac_capacity_kw(),
        }
    }
}

/// Result of [`PvSystem::ac_power`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PvStep {
    /// Plane-of-array irradiance, W/m².
    pub poa: f64,
    /// Cell temperature, °C.
    pub cell_temp: f64,
    /// DC power after losses, kW.
    pub dc_kw: f64,
    /// AC power, kW.
    pub ac_kw: f64,
    /// Whether the inverter limit was hit.
    pub clipped: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use approx::assert_abs_diff_eq;

    #[test]
    fn matches_nrel_spa_reference() {
        // Reda & Andreas (2004) example: Golden, CO, 2003-10-17 12:30:30 local (UTC-7).
        // SPA gives zenith 50.11162°, azimuth 194.34024°.
        let t: Timestamp = "2003-10-17T19:30:30".parse().unwrap();
        let p = position(39.742_476, -105.1786, t);
        assert_abs_diff_eq!(p.zenith, 50.111_62, epsilon = 0.05);
        assert_abs_diff_eq!(p.azimuth, 194.340_24, epsilon = 0.05);
    }

    #[test]
    fn solstice_noon_in_amsterdam() {
        // Solar noon in Amsterdam (4.9° E) on 21 June is around 11:40 UTC;
        // the elevation there is 90 - 52.37 + 23.44 ≈ 61.07°.
        let mut best = (0.0, 0);
        for minute in 0..24 * 60 {
            let t = Timestamp::from_utc(2026, 6, 21, 0, 0, 0).plus_seconds(minute * 60);
            let e = position(52.37, 4.90, t).elevation();
            if e > best.0 {
                best = (e, minute);
            }
        }
        assert_abs_diff_eq!(best.0, 61.07, epsilon = 0.1);
        assert!(
            (695..=705).contains(&best.1),
            "solar noon at minute {}",
            best.1
        );
        let p = position(52.37, 4.90, Timestamp::from_utc(2026, 6, 21, 11, 40, 0));
        assert_abs_diff_eq!(p.azimuth, 180.0, epsilon = 1.5);
    }

    #[test]
    fn night_and_erbs_limits() {
        let p = position(52.37, 4.90, Timestamp::from_utc(2026, 12, 21, 0, 0, 0));
        assert!(p.zenith > 100.0);
        assert_eq!(clear_sky_ghi(p.zenith), 0.0);
        let irr = erbs(0.0, p.zenith, 1361.0);
        assert_eq!(irr, Irradiance::default());
        // Overcast: almost all diffuse.
        let overcast = erbs(80.0, 50.0, 1361.0);
        assert!(overcast.dhi / overcast.ghi > 0.95);
        // Clear: mostly direct, and the components close the balance.
        let clear = erbs(850.0, 30.0, 1361.0);
        assert!(clear.dni > 600.0);
        assert_abs_diff_eq!(
            clear.dhi + clear.dni * 30f64.to_radians().cos(),
            850.0,
            epsilon = 1e-9
        );
    }

    #[test]
    fn pv_at_standard_test_conditions() {
        let sys = PvSystem {
            losses: 0.0,
            inverter_efficiency: 1.0,
            dc_ac_ratio: 1.0,
            ..PvSystem::new(100.0)
        };
        assert_abs_diff_eq!(sys.dc_power(1000.0, 25.0), 100.0, epsilon = 1e-9);
        // Hot cells produce less.
        assert!(sys.dc_power(1000.0, 60.0) < 88.0);
    }

    #[test]
    fn inverter_clips() {
        let sys = PvSystem {
            dc_ac_ratio: 1.5,
            ..PvSystem::new(150.0)
        };
        let sun = SunPosition {
            zenith: 20.0,
            azimuth: 180.0,
        };
        let irr = Irradiance {
            ghi: 1000.0,
            dni: 900.0,
            dhi: 100.0,
        };
        let step = sys.ac_power(sun, irr, 5.0, 5.0);
        assert!(step.clipped);
        assert_abs_diff_eq!(step.ac_kw, 100.0, epsilon = 1e-9);
    }

    #[test]
    fn tilted_panel_gets_more_in_winter() {
        let t = Timestamp::from_utc(2026, 12, 21, 11, 40, 0);
        let sun = position(52.37, 4.90, t);
        let irr = erbs(clear_sky_ghi(sun.zenith), sun.zenith, extraterrestrial(t));
        let flat = plane_of_array(irr, sun, 0.0, 180.0, 0.2);
        let tilted = plane_of_array(irr, sun, 60.0, 180.0, 0.2);
        // A flat panel sees GHI, minus the incidence loss on the low winter sun.
        assert!(
            flat <= irr.ghi && flat > 0.85 * irr.ghi,
            "flat {flat} vs ghi {}",
            irr.ghi
        );
        assert!(tilted > 1.5 * flat, "tilted {tilted} vs flat {flat}");
    }
}
