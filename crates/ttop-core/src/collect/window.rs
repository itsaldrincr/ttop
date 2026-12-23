//! The CPU's recent past: its peak temperature, and how long it slowed itself down.

use std::collections::VecDeque;

/// How far back the peak and the slowed share reach.
const WINDOW_S: f64 = 300.0;

/// One reading; `at_s` is any clock that only moves forward.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempPoint {
    pub at_s: f64,
    pub temp_c: f32,
    /// Milliseconds spent slowed by heat since boot, where the CPU counts them.
    pub throttled_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Recent {
    pub peak_c: f32,
    pub window_s: u32,
    pub throttled_pct: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct TempWindow(VecDeque<TempPoint>);

impl TempWindow {
    pub fn push(&mut self, point: TempPoint) {
        self.0.push_back(point);
        while self
            .0
            .front()
            .is_some_and(|p| point.at_s - p.at_s > WINDOW_S)
        {
            self.0.pop_front();
        }
    }

    pub fn recent(&self) -> Recent {
        let (Some(first), Some(last)) = (self.0.front(), self.0.back()) else {
            return Recent::default();
        };
        Recent {
            peak_c: self.0.iter().map(|p| p.temp_c).fold(f32::MIN, f32::max),
            window_s: (last.at_s - first.at_s).round() as u32,
            throttled_pct: throttled_share(first, last),
        }
    }
}

fn throttled_share(first: &TempPoint, last: &TempPoint) -> Option<f32> {
    let slowed = last.throttled_ms?.saturating_sub(first.throttled_ms?) as f64;
    let wall_ms = (last.at_s - first.at_s) * 1000.0;
    (wall_ms > 0.0).then(|| (slowed * 100.0 / wall_ms).min(100.0) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(at_s: f64, temp_c: f32, throttled_ms: u64) -> TempPoint {
        TempPoint {
            at_s,
            temp_c,
            throttled_ms: Some(throttled_ms),
        }
    }

    #[test]
    fn a_peak_is_kept_for_five_minutes_and_then_forgotten() {
        let mut w = TempWindow::default();
        w.push(point(0.0, 99.0, 0));
        w.push(point(200.0, 70.0, 0));
        assert_eq!((w.recent().peak_c, w.recent().window_s), (99.0, 200));
        w.push(point(301.0, 71.0, 0));
        assert_eq!((w.recent().peak_c, w.recent().window_s), (71.0, 101));
    }

    #[test]
    fn the_slowed_share_is_measured_between_readings_not_since_boot() {
        let mut w = TempWindow::default();
        w.push(point(10.0, 90.0, 870_000));
        assert_eq!(w.recent().throttled_pct, None, "one reading has no span");
        w.push(point(130.0, 90.0, 871_560));
        let pct = w.recent().throttled_pct.expect("a span");
        assert!((pct - 1.3).abs() < 0.001, "{pct}");
    }

    #[test]
    fn a_cpu_without_the_counter_has_no_slowed_share() {
        let mut w = TempWindow::default();
        for at_s in [0.0, 10.0] {
            w.push(TempPoint {
                at_s,
                temp_c: 50.0,
                throttled_ms: None,
            });
        }
        assert_eq!(w.recent().throttled_pct, None);
    }
}
