# renewcast

[![CI](https://github.com/wouterharinghuizen/renewcast/actions/workflows/ci.yml/badge.svg)](https://github.com/wouterharinghuizen/renewcast/actions/workflows/ci.yml)
![Rust](https://img.shields.io/badge/rust-1.75%2B-orange)
[![License: MIT](https://img.shields.io/badge/license-MIT-green)](LICENSE)
[![Weather data by Open-Meteo](https://img.shields.io/badge/weather-Open--Meteo-blue)](https://open-meteo.com/)

**Turn weather forecasts into wind and solar power forecasts.** `renewcast` is a fast Rust CLI and library
that takes hourly weather (from a CSV file, or straight from the free Open-Meteo forecast and ERA5 APIs)
and returns the expected output of a wind farm or a PV plant, using the physics that power traders and
grid operators use.

It grew out of my [MSc thesis on AI weather forecasting for renewable energy](https://github.com/wouterharinghuizen/weather-for-energy):
a weather model is only useful to the energy sector once its wind and radiation fields are turned into
megawatts. `renewcast` is that last step.

```console
$ renewcast wind --lat 51.70 --lon 3.05 --start 2026-10-05 --end 2026-10-11 \
                 --turbine offshore-15mw --capacity-mw 750 --alpha 0.11 --format summary
renewcast · wind · 50 × offshore-15mw · hub 150 m · shear α 0.11 · losses 10%
summary over 168 steps of 1 h
  energy           70387.0 MWh
  capacity factor  55.9 %
  peak             675.0 MW at 2026-10-11T10:00
  at max output    51 % of steps
  no output        8 % of steps
  profile          ▁▂▂▄▄▃▄▃▁▁    ▁▂▂▁▁▁▂█████████▆▅███████████████████▇▄▁▁▁
  per day
    2026-10-05     5578.0 MWh  █████████▎
    2026-10-06      819.9 MWh  █▍
    2026-10-07     7308.2 MWh  ████████████▏
    2026-10-08    14909.3 MWh  ████████████████████████▉
    2026-10-09    16200.0 MWh  ███████████████████████████
    2026-10-10    16200.0 MWh  ███████████████████████████
    2026-10-11     9371.6 MWh  ███████████████▋
```

*A hypothetical 750 MW offshore farm at the Borssele site in the North Sea, driven by ERA5 reanalysis.*

## Install

```console
cargo install --git https://github.com/wouterharinghuizen/renewcast
```

## What it models

```mermaid
flowchart LR
    subgraph Wind
        W1[wind speed<br/>10 m / 100 m] --> W2[power-law shear<br/>to hub height]
        W3[temperature +<br/>surface pressure] --> W4[air density<br/>at hub height]
        W2 --> W5[IEC 61400-12-1<br/>density correction]
        W4 --> W5
        W5 --> W6[turbine<br/>power curve]
        W6 --> W7[× turbines<br/>− wake, availability, electrical]
    end
    subgraph Solar
        S1[GHI, hourly mean] --> S3[Erbs<br/>GHI → DNI + DHI]
        S2[NOAA sun position<br/>mid-interval] --> S3
        S3 --> S4[plane of array<br/>isotropic sky + albedo + IAM]
        S4 --> S5[Faiman<br/>cell temperature]
        S5 --> S6[PVWatts DC<br/>− system losses]
        S6 --> S7[inverter efficiency<br/>+ clipping]
    end
```

| Step | Model | Notes |
|---|---|---|
| Sun position | NOAA solar calculator | ≈0.01°, with refraction; tested against NREL SPA's reference case |
| Radiation timing | interval-ending means | Open-Meteo and ERA5 report GHI as the **mean of the preceding hour**, so the sun is placed mid-interval. A common source of a 30-minute phase error |
| Diffuse split | Erbs et al. (1982) | clearness index from extraterrestrial irradiance |
| Transposition | isotropic sky, ground albedo 0.2, ASHRAE IAM (b₀ = 0.05) | |
| Cell temperature | Faiman (U₀ = 25, U₁ = 6.84) | uses the 10 m wind for module cooling |
| PV power | PVWatts: γ = −0.37 %/°C, 14 % losses, 96 % inverter, DC/AC 1.2 | all configurable |
| Wind shear | power law, α configurable | uses 100 m wind when available, else 10 m |
| Air density | ideal gas + barometric lift to hub height | cold, dense winter air gives a few percent more power |
| Power curve | generic parametric classes or your own CSV | |
| Clear sky | Haurwitz (1945) | `--clear-sky DATE` needs no weather data at all |

## Usage

### Wind

```console
$ renewcast turbines                      # built-in generic turbine classes
$ renewcast wind --lat 53.0 --lon 6.6 --days 7 --turbine onshore-5mw -n 12
$ renewcast wind -i weather.csv --curve my-turbine.csv --hub-height 135 --capacity-mw 48 -f csv
```

```text
time (UTC)         hub_wind_ms   air_density   power MW
2026-10-05T00:00          4.90          1.21      51.90  █▋
2026-10-05T01:00          5.18          1.21      63.71  ██
2026-10-05T02:00          6.22          1.21     121.96  ███▉
2026-10-05T03:00          6.72          1.21     157.98  █████
2026-10-05T04:00          7.00          1.21     179.67  █████▊
```

### Solar

```console
$ renewcast solar --clear-sky 2026-06-21 --lat 52.37 --lon 4.90 --capacity-kwp 1000
```

```text
time (UTC)       sun_elevation           ghi           poa     cell_temp   power kW
2026-06-21T07:00         25.57        413.03        286.79         27.41     234.66  ██████▊
2026-06-21T08:00         34.70        562.75        500.96         32.95     401.43  ███████████▌
2026-06-21T09:00         43.61        694.06        695.57         37.98     546.67  ███████████████▊
2026-06-21T10:00         51.69        797.73        851.26         42.01     658.58  ███████████████████
2026-06-21T11:00         57.96        866.56        955.22         44.70     731.16  █████████████████████
2026-06-21T12:00         60.98        895.79        999.47         45.84     761.54  █████████████████████▉
2026-06-21T13:00         59.67        883.42        980.74         45.36     748.72  █████████████████████▋
...
summary over 24 steps of 1 h
  energy           6471.7 kWh
  capacity factor  32.4 %
```

A real week of weather for a 20 MWp plant in Amsterdam:

```console
$ renewcast solar -i data/amsterdam-2026-06.csv --lat 52.37 --lon 4.90 -c 20000 -f summary
  energy           711.1 MWh
  capacity factor  25.4 %
  peak             14.7 MW at 2026-06-20T12:00
  profile           ▁▂▄▅▄▁  ▁▃▆▅▄▁  ▁▂▄▅▄▁  ▁▃▆▇▄▁  ▁▂▆▇▃▁  ▁▃▆▇▅▁  ▁▃▄▆▄▁
```

### Weather data

```console
$ renewcast fetch --lat 52.37 --lon 4.90 --days 7 -o forecast.csv               # live forecast
$ renewcast fetch --lat 52.37 --lon 4.90 --start 2025-01-01 --end 2025-12-31 -o 2025.csv   # ERA5
```

Every command takes `--input FILE` (or `-` for stdin) instead of `--lat/--lon`, and prints a table,
`--format summary`, `csv` or `json`. The CSV columns use Open-Meteo's names:
`time, temperature_2m, surface_pressure, wind_speed_10m, wind_speed_100m, shortwave_radiation`.

## Library

```rust
use renewcast::{forecast, weather, wind::{PowerCurve, WindFarm}};

let farm = WindFarm {
    curve: PowerCurve::preset("offshore-15mw").unwrap(),
    turbines: 50,
    hub_height: 150.0,
    alpha: 0.11,
    losses: 0.10,
};
let records = weather::read_csv(std::fs::File::open("data/borssele-2026-10.csv")?)?;
let series = forecast::wind(&farm, &records);
println!("{:.0} MWh", series.summary().energy_kwh / 1000.0);
```

## Limits

- The built-in turbines are **generic parametric curves**, not certified curves of a specific model.
  Use `--curve` with a manufacturer curve for real studies.
- Wake losses are a single factor; there is no layout-based wake model.
- The PV model is a PVWatts-style model with an isotropic sky. It is good for forecasts
  and screening, not for bankable yield assessments. Snow, shading and degradation are not modelled.
- Weather forecasts are the largest source of error by far, which is why my thesis is about them.

## Development

```console
cargo test
cargo clippy --all-targets -- -D warnings
```

The sample files in [`data/`](data) are hourly ERA5 reanalysis downloaded with `renewcast fetch`
([Open-Meteo](https://open-meteo.com/), CC BY 4.0; contains modified Copernicus Climate Change Service information).

## License

[MIT](LICENSE)
