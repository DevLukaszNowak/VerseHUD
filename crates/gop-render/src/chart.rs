use super::*;
use gop_core::metrics::Interval;

impl Canvas<'_> {
    pub fn bars(&mut self, e: &Element, v: &Value) {
        let s = &e.style;
        let paired = v["changes"].is_object();
        let n = if paired { 2 } else { 1 };
        let row = e.height / e.metrics.len() as f64;
        let w = e.width;
        let value = |key: &str, i: usize| {
            if paired {
                v[["a", "b"][i]]["metrics"][key]["mean"].as_f64()
            } else {
                v["metrics"][key].as_f64()
            }
        };
        let mut max = 0_f64;
        for m in &e.metrics {
            for i in 0..n {
                if let Some(x) = value(&m.key, i) {
                    max = max.max(x)
                }
            }
        }
        let length = if paired { w * 0.40 } else { w * 0.62 };
        for (r, m) in e.metrics.iter().enumerate() {
            let y = r as f64 * row;
            self.text(
                s,
                [0., y, w * 0.21, row * 0.98],
                s.align,
                &s.color,
                &m.label,
            );
            for (i, col) in [&s.series, &s.series_b].into_iter().take(n).enumerate() {
                let dy = row * 0.84 / n as f64;
                let top = y + 0.08 * row + i as f64 * dy;
                let x = w * 0.23;
                let d = value(&m.key, i);
                let mut bar = |len: f64, fill: &str| {
                    write!(
                        self.body,
                        r#"<rect x="{x}" y="{}" width="{len}" height="{}" rx="{}" fill="{fill}"/>"#,
                        top + dy * 0.19,
                        dy * 0.62,
                        s.radius
                    )
                    .unwrap()
                };
                bar(length, &s.grid);
                if let Some(num) = d.filter(|_| max > 0.) {
                    bar(length * num / max, col)
                }
                self.text(
                    s,
                    [x + length + 0.01 * w, top, w * 0.11, dy],
                    Align::Right,
                    &s.color,
                    &d.map_or("–".into(), |x| format!("{x:.1}")),
                );
            }
            if paired {
                let change = &v["changes"][&m.key];
                let label = match (
                    change["difference_pct"].as_f64(),
                    change["confident"].as_bool(),
                ) {
                    (None, _) => "–".into(),
                    (Some(p), Some(true)) => format!("{p:+.1}%"),
                    _ => "within run-to-run variation".into(),
                };
                self.text(
                    s,
                    [w * 0.77, y, w * 0.23, row],
                    Align::Right,
                    &s.secondary,
                    &label,
                );
            }
        }
    }

    pub fn chart(&mut self, e: &Element, v: &Value, session: &Session) -> Result<()> {
        let s = &e.style;
        let fs = s.font_size.min(e.height / 6.).min(e.width / 18.);
        let left = fs * 4.;
        let top = fs * 0.8;
        let w = e.width - left - fs * 2.;
        let h = e.height - top - fs * 2.;
        let columns = (w * self.scale).ceil().max(1.) as usize;
        let end = session.frames.last().map_or(1, |f| f.present_ns.max(1));
        let target = e.target_ms.unwrap_or(1000. / 60.);
        let top_ms = e.max_ms.unwrap_or_else(|| {
            let peak = session
                .intervals(0..=end)
                .map(|d| d.ns)
                .max()
                .unwrap_or_default() as f64
                / 1e6;
            peak.max(target) * 1.05
        });
        let ticks = (h / (fs * 1.6)).clamp(2., 6.).floor();
        let step = nice(top_ms / ticks);
        let max = e.max_ms.unwrap_or_else(|| (top_ms / step).ceil() * step);
        let x = |t: u64| left + w * t as f64 / end as f64;
        let y = |ms: f64| top + h * (1. - (ms / max).min(1.));
        for i in 0..=(max / step + 1e-6) as usize {
            let val = step * i as f64;
            let at = y(val);
            write!(
                self.body,
                r#"<path d="M{left} {at}h{w}" stroke="{}"/>"#,
                s.grid
            )
            .unwrap();
            self.text(
                s,
                [0., at - fs * 0.72, left - fs * 0.35, fs * 1.44],
                Align::Right,
                &s.secondary,
                &format!("{} ms", tick(val, step)),
            );
        }
        let seconds = end as f64 / 1e9;
        let step = nice(seconds / (w / (fs * 5.)).clamp(1., 8.).floor());
        // 29.9998 s still gets its 30 s label
        for i in 0..=(seconds / step + 0.01) as usize {
            let t = step * i as f64;
            let at = left + w * (t / seconds).min(1.);
            self.text(
                s,
                [at - fs * 2., top + h + fs * 0.4, fs * 4., fs * 1.5],
                Align::Center,
                &s.secondary,
                &format!("{} s", tick(t, step)),
            );
        }
        if target <= max {
            write!(self.body,r#"<path d="M{left} {}h{w}" stroke="{}" stroke-width="{}" stroke-dasharray="8 6"/>"#,y(target),s.series_b,s.stroke_width).unwrap();
        }
        let mut path = String::new();
        let mut marks = String::new();
        let mut stutters = v["stutters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["frame"].as_u64())
            .peekable();
        let mut last_marker = None;
        let mut run_start = true;
        let mut data = session.intervals(0..=end).peekable();
        let column =
            |d: Interval| ((d.time_ns as u128 * columns as u128) / (end as u128 + 1)) as usize;
        while let Some(first) = data.next() {
            let col = column(first);
            let (mut lo, mut hi, mut last) = (first, first, first);
            while let Some(d) = data.next_if(|d| column(*d) == col && d.frame == last.frame + 1) {
                if d.ns < lo.ns {
                    lo = d
                }
                if d.ns > hi.ns {
                    hi = d
                }
                last = d;
            }
            let mut spike = false;
            while stutters
                .next_if(|&frame| frame <= last.frame as u64)
                .is_some()
            {
                spike = true
            }
            let peak = hi.ns as f64 / 1e6;
            if (peak > max || spike) && last_marker != Some(col) {
                let (px, py) = (x(hi.time_ns), y(peak));
                let r = (fs * 0.19).max(1. / self.scale);
                if peak > max {
                    write!(
                        marks,
                        r#"<path d="M{px} {py}l-{r} {}h{}Z"/>"#,
                        2. * r,
                        2. * r
                    )
                    .unwrap();
                } else {
                    write!(marks, r#"<circle cx="{px:.3}" cy="{py:.3}" r="{r}"/>"#).unwrap();
                }
                last_marker = Some(col);
            }
            if lo.frame > hi.frame {
                std::mem::swap(&mut lo, &mut hi)
            }
            let mut point = |cmd: char, d: Interval| {
                write!(path, "{cmd}{:.3} {:.3}", x(d.time_ns), y(d.ns as f64 / 1e6)).unwrap()
            };
            point(if run_start { 'M' } else { 'L' }, lo);
            if hi.frame != lo.frame || run_start {
                point('L', hi)
            }
            run_start = data.peek().is_some_and(|d| d.frame != last.frame + 1);
            if path.len() > 16 << 20 {
                return Err(Error::other("too many disconnected intervals"));
            }
        }
        write!(self.body,r#"<path d="{path}" stroke="{}" stroke-linecap="round" stroke-linejoin="round" stroke-width="{}" fill="none"/><g fill="{}">{marks}</g>"#,s.series,s.stroke_width,s.marker).unwrap();
        Ok(())
    }
}
// smallest 1, 2, 2.5 or 5 times a power of ten that is not below raw
fn nice(raw: f64) -> f64 {
    let unit = 10f64.powf(raw.log10().floor());
    [1., 2., 2.5, 5., 10.]
        .into_iter()
        .map(|m| m * unit)
        .find(|&v| v >= raw * 0.999999)
        .unwrap_or(raw)
}
fn tick(n: f64, step: f64) -> String {
    if n >= 1e6 || step < 1e-6 {
        return format!("{n:.1e}");
    }
    let digits = (0..9)
        .find(|&d| {
            let scaled = step * 10f64.powi(d);
            (scaled - scaled.round()).abs() < 1e-6
        })
        .unwrap_or(9) as usize;
    format!("{n:.digits$}")
}

#[cfg(test)]
mod tests {
    use super::{nice, tick};
    #[test]
    fn round_axis_steps() {
        assert_eq!([nice(3.5), nice(2.1), nice(0.03)], [5., 2.5, 0.05]);
        assert_eq!(nice(10.), 10.);
        assert_eq!(tick(7.5, 2.5), "7.5");
        assert_eq!(tick(20., 5.), "20");
        assert_eq!(tick(0.15, 0.05), "0.15");
    }
}
