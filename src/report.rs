//! Power series, summaries and output formats.

use std::io::{self, Write};

use serde::Serialize;

use crate::time::Timestamp;

/// One output time step.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Timestamp of the input record.
    pub time: Timestamp,
    /// Extra values, named by [`Series::columns`].
    pub values: Vec<f64>,
    /// Output power, kW.
    pub power_kw: f64,
}

/// A power forecast.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    /// `wind` or `solar`.
    pub kind: &'static str,
    /// Human readable description of the plant.
    pub title: String,
    /// Maximum output, kW (AC limit for PV).
    pub capacity_kw: f64,
    /// Highest output the plant can reach after losses, kW.
    pub max_output_kw: f64,
    /// Whether a timestamp marks the **end** of its interval (hourly means), rather than an instant.
    pub interval_ending: bool,
    /// Names of [`Row::values`].
    pub columns: Vec<&'static str>,
    /// Time steps.
    pub rows: Vec<Row>,
}

/// Totals over a series.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    /// Number of time steps.
    pub steps: usize,
    /// Time step in hours (the most common gap between rows).
    pub step_hours: f64,
    /// Energy over the whole series, kWh.
    pub energy_kwh: f64,
    /// Mean output divided by capacity.
    pub capacity_factor: f64,
    /// Highest output, kW.
    pub peak_kw: f64,
    /// When the peak occurred.
    pub peak_time: Option<String>,
    /// Share of steps at 95 % or more of the highest output the plant can reach.
    pub share_at_max_output: f64,
    /// Share of steps with no output.
    pub share_idle: f64,
    /// Energy per UTC day, kWh.
    pub daily_kwh: Vec<(String, f64)>,
}

const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// A one-line sparkline of values scaled to `max`.
pub fn sparkline(values: impl IntoIterator<Item = f64>, max: f64) -> String {
    values
        .into_iter()
        .map(|v| {
            if max <= 0.0 || v <= 0.0 {
                ' '
            } else {
                let i = ((v / max) * 8.0).ceil() as usize;
                BLOCKS[i.clamp(1, 8) - 1]
            }
        })
        .collect()
}

/// A horizontal bar of `width` cells, with eighth-cell resolution.
pub fn bar(fraction: f64, width: usize) -> String {
    const PARTS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    let eighths = (fraction.clamp(0.0, 1.0) * (width * 8) as f64).round() as usize;
    let mut s = "█".repeat(eighths / 8);
    if !eighths.is_multiple_of(8) {
        s.push(PARTS[eighths % 8 - 1]);
    }
    s
}

impl Series {
    /// Compute totals.
    pub fn summary(&self) -> Summary {
        let step_hours = self.step_hours();
        let n = self.rows.len();
        let energy_kwh = self.rows.iter().map(|r| r.power_kw).sum::<f64>() * step_hours;
        let peak = self
            .rows
            .iter()
            .max_by(|a, b| a.power_kw.total_cmp(&b.power_kw));
        let share = |f: &dyn Fn(&Row) -> bool| {
            if n == 0 {
                0.0
            } else {
                self.rows.iter().filter(|r| f(r)).count() as f64 / n as f64
            }
        };
        let mut daily: Vec<(String, f64)> = Vec::new();
        for r in &self.rows {
            // Attribute each step to the day its interval mostly lies in.
            let t = if self.interval_ending {
                r.time.plus_seconds(-(step_hours * 1800.0) as i64)
            } else {
                r.time
            };
            let (y, m, d) = t.date();
            let day = format!("{y:04}-{m:02}-{d:02}");
            match daily.last_mut() {
                Some((last, e)) if *last == day => *e += r.power_kw * step_hours,
                _ => daily.push((day, r.power_kw * step_hours)),
            }
        }
        Summary {
            steps: n,
            step_hours,
            energy_kwh,
            capacity_factor: if n == 0 || self.capacity_kw <= 0.0 {
                0.0
            } else {
                energy_kwh / (self.capacity_kw * step_hours * n as f64)
            },
            peak_kw: peak.map_or(0.0, |r| r.power_kw),
            peak_time: peak.map(|r| r.time.to_string()),
            share_at_max_output: share(&|r| r.power_kw >= 0.95 * self.max_output_kw),
            share_idle: share(&|r| r.power_kw <= 0.0),
            daily_kwh: daily,
        }
    }

    fn step_hours(&self) -> f64 {
        let mut gaps: Vec<i64> = self
            .rows
            .windows(2)
            .map(|w| w[1].time.0 - w[0].time.0)
            .filter(|g| *g > 0)
            .collect();
        if gaps.is_empty() {
            return 1.0;
        }
        gaps.sort_unstable();
        gaps[gaps.len() / 2] as f64 / 3600.0
    }

    /// Print a table with a bar per row, followed by the summary.
    pub fn write_table(&self, mut w: impl Write, bars: bool) -> io::Result<()> {
        let unit = Unit::for_capacity(self.capacity_kw);
        writeln!(w, "renewcast · {} · {}", self.kind, self.title)?;
        writeln!(w, "capacity {}", unit.fmt(self.capacity_kw))?;
        writeln!(w)?;
        write!(w, "{:<16}", "time (UTC)")?;
        for c in &self.columns {
            write!(w, " {:>13}", c)?;
        }
        writeln!(w, " {:>10}", format!("power {}", unit.name))?;
        for r in &self.rows {
            write!(w, "{:<16}", r.time.to_string())?;
            for v in &r.values {
                write!(w, " {:>13.2}", v)?;
            }
            write!(w, " {:>10.2}", r.power_kw / unit.divisor)?;
            if bars {
                write!(w, "  {}", bar(r.power_kw / self.capacity_kw, 24))?;
            }
            writeln!(w)?;
        }
        writeln!(w)?;
        self.write_summary(&mut w)
    }

    /// Print only the summary.
    pub fn write_summary(&self, mut w: impl Write) -> io::Result<()> {
        let s = self.summary();
        let unit = Unit::for_capacity(self.capacity_kw);
        let e_unit = if s.energy_kwh >= 10_000.0 {
            ("MWh", 1000.0)
        } else {
            ("kWh", 1.0)
        };
        writeln!(w, "summary over {} steps of {} h", s.steps, s.step_hours)?;
        writeln!(
            w,
            "  energy           {:.1} {}",
            s.energy_kwh / e_unit.1,
            e_unit.0
        )?;
        writeln!(w, "  capacity factor  {:.1} %", s.capacity_factor * 100.0)?;
        if let Some(t) = &s.peak_time {
            writeln!(w, "  peak             {} at {t}", unit.fmt(s.peak_kw))?;
        }
        writeln!(
            w,
            "  at max output    {:.0} % of steps",
            s.share_at_max_output * 100.0
        )?;
        writeln!(
            w,
            "  no output        {:.0} % of steps",
            s.share_idle * 100.0
        )?;
        writeln!(
            w,
            "  profile          {}",
            sparkline(downsample(&self.rows, 72), self.capacity_kw)
        )?;
        if s.daily_kwh.len() > 1 {
            writeln!(w, "  per day")?;
            let max_day = self.capacity_kw * 24.0;
            for (day, e) in &s.daily_kwh {
                writeln!(
                    w,
                    "    {day}  {:>9.1} {}  {}",
                    e / e_unit.1,
                    e_unit.0,
                    bar(e / max_day, 30)
                )?;
            }
        }
        Ok(())
    }

    /// Write CSV: time, extra columns, power_kw.
    pub fn write_csv(&self, w: impl Write) -> csv::Result<()> {
        let mut out = csv::Writer::from_writer(w);
        let mut header = vec!["time"];
        header.extend(self.columns.iter().copied());
        header.push("power_kw");
        out.write_record(&header)?;
        for r in &self.rows {
            let mut rec = vec![r.time.to_string()];
            rec.extend(r.values.iter().map(|v| format!("{v:.3}")));
            rec.push(format!("{:.3}", r.power_kw));
            out.write_record(&rec)?;
        }
        out.flush()?;
        Ok(())
    }

    /// The series and summary as JSON.
    pub fn to_json(&self) -> serde_json::Value {
        let rows: Vec<_> = self
            .rows
            .iter()
            .map(|r| {
                let mut m = serde_json::Map::new();
                m.insert("time".into(), r.time.to_string().into());
                for (c, v) in self.columns.iter().zip(&r.values) {
                    m.insert((*c).into(), (*v).into());
                }
                m.insert("power_kw".into(), r.power_kw.into());
                serde_json::Value::Object(m)
            })
            .collect();
        serde_json::json!({
            "kind": self.kind,
            "plant": self.title,
            "capacity_kw": self.capacity_kw,
            "summary": self.summary(),
            "rows": rows,
        })
    }
}

/// Mean power in at most `max` equal buckets, so long series fit on one line.
fn downsample(rows: &[Row], max: usize) -> Vec<f64> {
    let per = rows.len().div_ceil(max).max(1);
    rows.chunks(per)
        .map(|c| c.iter().map(|r| r.power_kw).sum::<f64>() / c.len() as f64)
        .collect()
}

struct Unit {
    name: &'static str,
    divisor: f64,
}

impl Unit {
    fn for_capacity(kw: f64) -> Self {
        if kw >= 10_000.0 {
            Unit {
                name: "MW",
                divisor: 1000.0,
            }
        } else {
            Unit {
                name: "kW",
                divisor: 1.0,
            }
        }
    }

    fn fmt(&self, kw: f64) -> String {
        format!("{:.1} {}", kw / self.divisor, self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(powers: &[f64]) -> Series {
        Series {
            kind: "wind",
            title: "test".into(),
            capacity_kw: 100.0,
            max_output_kw: 100.0,
            interval_ending: false,
            columns: vec![],
            rows: powers
                .iter()
                .enumerate()
                .map(|(i, &p)| Row {
                    time: Timestamp(3600 * (i as i64 + 1)),
                    values: vec![],
                    power_kw: p,
                })
                .collect(),
        }
    }

    #[test]
    fn summary_numbers() {
        let s = series(&[0.0, 50.0, 100.0, 100.0]).summary();
        assert_eq!(s.step_hours, 1.0);
        assert_eq!(s.energy_kwh, 250.0);
        assert!((s.capacity_factor - 0.625).abs() < 1e-12);
        assert_eq!(s.peak_kw, 100.0);
        assert_eq!(s.share_at_max_output, 0.5);
        assert_eq!(s.share_idle, 0.25);
        assert_eq!(s.daily_kwh, vec![("1970-01-01".to_string(), 250.0)]);
    }

    #[test]
    fn bars_and_sparklines() {
        assert_eq!(bar(0.0, 10), "");
        assert_eq!(bar(1.0, 3), "███");
        assert_eq!(bar(0.5, 1), "▌");
        assert_eq!(sparkline([0.0, 1.0, 100.0], 100.0), " ▁█");
    }

    #[test]
    fn outputs_render() {
        let s = series(&[10.0, 20.0]);
        let mut buf = Vec::new();
        s.write_table(&mut buf, true).unwrap();
        assert!(String::from_utf8(buf)
            .unwrap()
            .contains("capacity factor  15.0 %"));
        let mut buf = Vec::new();
        s.write_csv(&mut buf).unwrap();
        assert_eq!(
            String::from_utf8(buf).unwrap().lines().next(),
            Some("time,power_kw")
        );
        assert_eq!(s.to_json()["summary"]["energy_kwh"], 30.0);
    }
}
