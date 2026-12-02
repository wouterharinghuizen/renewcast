//! `renewcast`: weather forecasts in, wind and solar power forecasts out.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use renewcast::forecast::{self, RadiationTiming};
use renewcast::report::{sparkline, Series};
use renewcast::solar::PvSystem;
use renewcast::time::Timestamp;
use renewcast::weather::{self, Period, Record};
use renewcast::wind::{PowerCurve, WindFarm, PRESETS};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Turn weather forecasts into wind and solar power forecasts.
///
/// Weather comes from a CSV file or, with --lat/--lon, straight from Open-Meteo
/// (forecast or ERA5 reanalysis, free, no API key).
#[derive(Parser)]
#[command(name = "renewcast", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Forecast the output of a wind farm.
    Wind(WindArgs),
    /// Forecast the output of a PV plant.
    Solar(SolarArgs),
    /// Download hourly weather from Open-Meteo as CSV.
    Fetch {
        #[command(flatten)]
        source: Source,
        /// Write to this file instead of stdout.
        #[arg(short, long)]
        output: Option<PathBuf>,
    },
    /// List the built-in generic turbine classes.
    Turbines,
}

#[derive(Args)]
struct Source {
    /// Read weather from a CSV file (see `renewcast fetch` for the columns). `-` is stdin.
    #[arg(short, long, conflicts_with_all = ["days", "start"])]
    input: Option<PathBuf>,
    /// Latitude in degrees north.
    #[arg(long, allow_negative_numbers = true)]
    lat: Option<f64>,
    /// Longitude in degrees east.
    #[arg(long, allow_negative_numbers = true)]
    lon: Option<f64>,
    /// Download a forecast this many days ahead (1-16).
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=16))]
    days: Option<u8>,
    /// Download ERA5 reanalysis from this date (YYYY-MM-DD) instead of a forecast.
    #[arg(long, requires = "end")]
    start: Option<String>,
    /// Last date of the reanalysis period.
    #[arg(long, requires = "start")]
    end: Option<String>,
}

#[derive(Args)]
struct Output {
    /// Output format.
    #[arg(short, long, value_enum, default_value_t = Format::Table)]
    format: Format,
    /// Leave out the bar next to every row in table output.
    #[arg(long)]
    no_bars: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Table,
    Summary,
    Csv,
    Json,
}

#[derive(Args)]
struct WindArgs {
    #[command(flatten)]
    source: Source,
    /// Built-in turbine class, see `renewcast turbines`.
    #[arg(short, long, default_value = "onshore-5mw", conflicts_with = "curve")]
    turbine: String,
    /// Power curve CSV with `speed,power_kw` rows, instead of a built-in class.
    #[arg(long)]
    curve: Option<PathBuf>,
    /// Number of turbines.
    #[arg(short = 'n', long, conflicts_with = "capacity_mw")]
    turbines: Option<u32>,
    /// Farm capacity in MW; the number of turbines is rounded from it.
    #[arg(long)]
    capacity_mw: Option<f64>,
    /// Hub height in m (default: typical for the turbine class, or 100 m).
    #[arg(long)]
    hub_height: Option<f64>,
    /// Power-law shear exponent. 0.11 offshore, 0.14 open land, 0.2+ near forest or towns.
    #[arg(long, default_value_t = 0.14)]
    alpha: f64,
    /// Wake, availability and electrical losses together.
    #[arg(long, default_value_t = 0.10)]
    losses: f64,
    #[command(flatten)]
    output: Output,
}

#[derive(Args)]
struct SolarArgs {
    #[command(flatten)]
    source: Source,
    /// Use a clear sky for this UTC day (YYYY-MM-DD) instead of weather data.
    #[arg(long, conflicts_with_all = ["input", "days", "start"])]
    clear_sky: Option<String>,
    /// Air temperature for --clear-sky, °C.
    #[arg(long, default_value_t = 20.0, allow_negative_numbers = true)]
    temperature: f64,
    /// DC capacity in kWp.
    #[arg(short, long, default_value_t = 1000.0)]
    capacity_kwp: f64,
    /// DC/AC ratio (inverter loading).
    #[arg(long, default_value_t = 1.2)]
    dc_ac: f64,
    /// Panel tilt from horizontal, degrees.
    #[arg(long, default_value_t = 35.0)]
    tilt: f64,
    /// Panel azimuth, degrees clockwise from north (180 = south).
    #[arg(long, default_value_t = 180.0)]
    azimuth: f64,
    /// System losses before the inverter (soiling, mismatch, wiring).
    #[arg(long, default_value_t = 0.14)]
    losses: f64,
    /// Power temperature coefficient per °C.
    #[arg(long, default_value_t = -0.0037, allow_negative_numbers = true)]
    gamma: f64,
    /// Radiation values are instantaneous, not means over the preceding hour.
    #[arg(long)]
    instant: bool,
    #[command(flatten)]
    output: Output,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Turbines => print_turbines(),
        Command::Fetch { source, output } => {
            let records = load(&source)?;
            match output {
                Some(path) => weather::write_csv(&records, BufWriter::new(File::create(&path)?))?,
                None => weather::write_csv(&records, io::stdout().lock())?,
            }
            eprintln!("{} hourly records", records.len());
        }
        Command::Wind(args) => {
            let curve = match &args.curve {
                Some(path) => PowerCurve::from_csv(path)?,
                None => PowerCurve::preset(&args.turbine).ok_or_else(|| {
                    format!(
                        "unknown turbine `{}`; see `renewcast turbines`",
                        args.turbine
                    )
                })?,
            };
            let preset = PRESETS.iter().find(|p| p.name == curve.name());
            let turbines = match (args.turbines, args.capacity_mw) {
                (Some(n), _) => n,
                (None, Some(mw)) => ((mw * 1000.0 / curve.rated_kw()).round() as u32).max(1),
                (None, None) => 1,
            };
            let hub_height = args
                .hub_height
                .or(preset.map(|p| p.hub_height))
                .unwrap_or(100.0);
            let farm = WindFarm {
                curve,
                turbines,
                hub_height,
                alpha: args.alpha,
                losses: args.losses,
            };
            let records = load(&args.source)?;
            emit(&forecast::wind(&farm, &records), &args.output)?;
        }
        Command::Solar(args) => {
            let (lat, lon) = match (args.source.lat, args.source.lon) {
                (Some(lat), Some(lon)) => (lat, lon),
                _ => return Err("solar needs --lat and --lon for the sun position".into()),
            };
            let records = match &args.clear_sky {
                Some(day) => forecast::clear_sky_day(
                    lat,
                    lon,
                    day.parse::<Timestamp>()?,
                    args.temperature,
                    2.0,
                ),
                None => load(&args.source)?,
            };
            let system = PvSystem {
                dc_capacity_kw: args.capacity_kwp,
                dc_ac_ratio: args.dc_ac,
                tilt: args.tilt,
                azimuth: args.azimuth,
                gamma: args.gamma,
                losses: args.losses,
                ..PvSystem::new(args.capacity_kwp)
            };
            let timing = if args.instant {
                RadiationTiming::Instant
            } else {
                RadiationTiming::PrecedingHour
            };
            emit(
                &forecast::solar(&system, lat, lon, &records, timing),
                &args.output,
            )?;
        }
    }
    Ok(())
}

fn load(source: &Source) -> Result<Vec<Record>> {
    if let Some(path) = &source.input {
        let records = if path.as_os_str() == "-" {
            weather::read_csv(io::stdin().lock())?
        } else {
            weather::read_csv(BufReader::new(
                File::open(path).map_err(|e| format!("{}: {e}", path.display()))?,
            ))?
        };
        if records.is_empty() {
            return Err("the weather file has no rows".into());
        }
        return Ok(records);
    }
    let (Some(lat), Some(lon)) = (source.lat, source.lon) else {
        return Err("give weather with --input FILE, or a location with --lat and --lon".into());
    };
    let period = match (&source.start, &source.end) {
        (Some(start), Some(end)) => Period::Archive {
            start: start.clone(),
            end: end.clone(),
        },
        _ => Period::Forecast {
            days: source.days.unwrap_or(3),
        },
    };
    fetch(lat, lon, &period)
}

#[cfg(feature = "fetch")]
fn fetch(lat: f64, lon: f64, period: &Period) -> Result<Vec<Record>> {
    eprintln!("fetching {}", weather::open_meteo_url(lat, lon, period));
    weather::fetch_open_meteo(lat, lon, period)
}

#[cfg(not(feature = "fetch"))]
fn fetch(_: f64, _: f64, _: &Period) -> Result<Vec<Record>> {
    Err("built without the `fetch` feature; pass --input FILE".into())
}

fn emit(series: &Series, out: &Output) -> Result<()> {
    if series.rows.is_empty() {
        return Err(format!("no usable {} data in the weather input", series.kind).into());
    }
    let mut w = BufWriter::new(io::stdout().lock());
    match out.format {
        Format::Table => series.write_table(&mut w, !out.no_bars)?,
        Format::Summary => {
            writeln!(w, "renewcast · {} · {}", series.kind, series.title)?;
            series.write_summary(&mut w)?
        }
        Format::Csv => series.write_csv(&mut w)?,
        Format::Json => writeln!(w, "{}", serde_json::to_string_pretty(&series.to_json())?)?,
    }
    w.flush()?;
    Ok(())
}

fn print_turbines() {
    println!("Generic parametric turbine classes (not certified curves of a specific model).");
    println!("Power curve sparkline from 0 to 26 m/s.\n");
    for p in PRESETS {
        let c = PowerCurve::preset(p.name).expect("preset");
        let line = sparkline((0..=52).map(|i| c.power(f64::from(i) / 2.0)), c.rated_kw());
        println!(
            "{:<14} {:>5.1} MW  cut-in {:>3} m/s  rated {:>4} m/s  cut-out {} m/s  hub {:>3} m",
            p.name,
            p.rated_kw / 1000.0,
            p.cut_in,
            p.rated_speed,
            p.cut_out,
            p.hub_height
        );
        println!("               {}  {line}", p.description);
        println!();
    }
    println!("Use your own curve with --curve file.csv (rows of `speed,power_kw`).");
}
