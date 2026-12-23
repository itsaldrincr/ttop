//! The CPU's temperature: cells for `overview`, and one line for `detail`.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use ttop_core::model::{CpuTemp, TempReading};

use super::theme::Role;
use super::{fit_segments, View};
use crate::fmt;

/// `100°C host`, `no sensor` or `old probe`.
pub(super) const TEMP_W: usize = 10;
const PEAK_W: usize = 5;
const LIMIT_W: usize = 5;
const SLOWED_W: usize = 6;
/// Peak, limit and slowed share, each after its gap.
pub(super) const HEAT_W: usize = 3 + PEAK_W + LIMIT_W + SLOWED_W;
/// A slowed share under this rounds to nothing.
const SLOWED_MIN: f32 = 0.05;

fn degrees(c: f32) -> String {
    format!("{c:.0}°C")
}

fn share(pct: f32) -> String {
    match pct {
        p if p < SLOWED_MIN => "0%".into(),
        p if p < 10.0 => format!("{p:.1}%"),
        p => format!("{p:.0}%"),
    }
}

/// `5 min`, or seconds while the window is still short.
fn span_text(seconds: u32) -> String {
    match seconds {
        s if s < 90 => format!("{s} s"),
        s => format!("{} min", (s + 30) / 60),
    }
}

/// Why there is no number.
fn absent(temp: &CpuTemp) -> &'static str {
    match temp {
        CpuTemp::NotReported => "old probe",
        CpuTemp::Starting => "reading…",
        CpuTemp::NoSensor | CpuTemp::Read(_) => "no sensor",
    }
}

pub(super) fn temp_header() -> String {
    fmt::left("temp", TEMP_W)
}

pub(super) fn heat_header() -> String {
    format!(
        " {} {} {}",
        fmt::right("peak", PEAK_W),
        fmt::right("limit", LIMIT_W),
        fmt::right("slowed", SLOWED_W)
    )
}

impl View<'_> {
    /// Coloured by how close it is to the CPU's own limit.
    fn heat_style(&self, celsius: f32, limit: Option<f32>) -> Style {
        match limit {
            Some(l) if l > 0.0 => self.theme.alarm(celsius * 100.0 / l),
            _ => self.theme.fg(Role::Text),
        }
    }

    fn slowed_style(&self, pct: f32) -> Style {
        self.theme.fg(if pct < SLOWED_MIN {
            Role::Label
        } else {
            Role::Warn
        })
    }

    /// The temperature, `host` after it when it is the host machine's.
    pub(super) fn temp_cell(&self, temp: &CpuTemp) -> Vec<Span<'static>> {
        let Some(r) = temp.reading() else {
            return vec![self.span(fmt::left(absent(temp), TEMP_W), Role::Label)];
        };
        let number = degrees(r.temp_c);
        let note = if r.from.is_some() { " host" } else { "" };
        let room = TEMP_W.saturating_sub(number.chars().count());
        vec![
            Span::styled(number, self.heat_style(r.temp_c, r.limit_c)),
            self.span(fmt::left(note, room), Role::Label),
        ]
    }

    /// Peak, limit and slowed share; blank where there is no temperature at all.
    pub(super) fn heat_cells(&self, temp: &CpuTemp) -> Vec<Span<'static>> {
        let Some(r) = temp.reading() else {
            return vec![Span::raw(" ".repeat(HEAT_W))];
        };
        let limit = r.limit_c.map_or("—".into(), degrees);
        let slowed = r.throttled_pct.map_or("—".into(), share);
        vec![
            Span::styled(
                format!(" {}", fmt::right(&degrees(r.peak_c), PEAK_W)),
                self.heat_style(r.peak_c, r.limit_c),
            ),
            self.span(format!(" {}", fmt::right(&limit, LIMIT_W)), Role::Label),
            Span::styled(
                format!(" {}", fmt::right(&slowed, SLOWED_W)),
                self.slowed_style(r.throttled_pct.unwrap_or(0.0)),
            ),
        ]
    }

    /// `temp 86°C · peak 100°C in 5 min · limit 100°C · slowed 1.3% · coretemp Package id`.
    pub(super) fn temp_line(&self, temp: &CpuTemp, width: usize) -> Line<'static> {
        let label = (0, self.span("temp ", Role::Label));
        let Some(r) = temp.reading() else {
            return Line::from(vec![label.1, self.span(absent(temp), Role::Label)]);
        };
        let mut segs = vec![label];
        segs.extend(self.temp_facts(r));
        Line::from(fit_segments(segs, width))
    }

    fn temp_facts(&self, r: &TempReading) -> Vec<(u8, Span<'static>)> {
        let plain = |text: String| self.span(text, Role::Label);
        let mut segs = vec![
            (
                0,
                Span::styled(degrees(r.temp_c), self.heat_style(r.temp_c, r.limit_c)),
            ),
            (1, plain(" · peak ".into())),
            (
                1,
                Span::styled(degrees(r.peak_c), self.heat_style(r.peak_c, r.limit_c)),
            ),
            (4, plain(format!(" in {}", span_text(r.window_s)))),
        ];
        if let Some(l) = r.limit_c {
            segs.push((2, plain(format!(" · limit {}", degrees(l)))));
        }
        if let Some(p) = r.throttled_pct {
            let text = format!(" · slowed {}", share(p));
            segs.push((3, Span::styled(text, self.slowed_style(p))));
        }
        segs.push((5, plain(format!(" · {}", r.sensor))));
        if let Some(host) = &r.from {
            segs.push((0, plain(format!(" · {host}'s"))));
        }
        segs
    }
}
