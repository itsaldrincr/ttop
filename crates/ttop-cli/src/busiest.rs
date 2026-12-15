//! The fleet-wide busiest-processes list, ranked calmly: numbers update with every
//! snapshot, positions only on a fixed tick, by smoothed CPU, and only past a clear margin.

use std::mem::take;
use std::time::{Duration, Instant};

use ttop_core::model::Proc;

/// Processes taken from each machine's snapshot (its busiest, already sorted).
pub const PER_HOST: usize = 5;
/// One re-rank for the whole fleet per summary-tier period.
const PERIOD: Duration = Duration::from_millis(2500);
/// Weight of the newest sample in the smoothed CPU: about a four-sample average.
const ALPHA: f32 = 0.4;
/// A row passes the one above only when ahead by this many points...
const MARGIN_POINTS: f32 = 5.0;
/// ...or by this share of the upper row's CPU, whichever is larger.
const MARGIN_SHARE: f32 = 0.15;

/// One process in the list: where it runs, its latest reading, and its smoothed CPU.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub host: usize,
    pub proc: Proc,
    pub smooth: f32,
    /// Still in its machine's latest top processes.
    present: bool,
}

impl Row {
    fn is(&self, host: usize, p: &Proc) -> bool {
        self.host == host && self.proc.pid == p.pid && self.proc.start == p.start
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Busiest {
    rows: Vec<Row>,
    /// Processes seen since the last tick; they join the list on the next one.
    arriving: Vec<Row>,
    ranked_at: Option<Instant>,
}

/// `upper` stays above `lower` unless `lower` leads by the margin.
fn clearly_above(lower: f32, upper: f32) -> bool {
    lower > upper + MARGIN_POINTS.max(upper * MARGIN_SHARE)
}

/// Swaps neighbours only where the lower one clearly leads; near-equal rows keep their places.
fn settle(rows: &mut [Row]) {
    let mut moved = true;
    while moved {
        moved = false;
        for i in 1..rows.len() {
            if clearly_above(rows[i].smooth, rows[i - 1].smooth) {
                rows.swap(i - 1, i);
                moved = true;
            }
        }
    }
}

/// Arrivals take the places of rows that left, the busiest arrival the highest place,
/// so the rows that stayed do not shift; any extra arrivals go last.
fn refill(rows: Vec<Row>, mut arriving: Vec<Row>) -> Vec<Row> {
    arriving.sort_by(|a, b| a.smooth.total_cmp(&b.smooth));
    let mut out: Vec<Row> = rows
        .into_iter()
        .filter_map(|r| if r.present { Some(r) } else { arriving.pop() })
        .collect();
    out.extend(arriving.into_iter().rev());
    out
}

impl Busiest {
    /// A machine's newest busiest processes: rows update in place, new ones wait for the tick.
    pub fn observe(&mut self, host: usize, top: &[Proc]) {
        for row in self.rows.iter_mut().chain(&mut self.arriving) {
            if row.host == host {
                row.present = false;
            }
        }
        for p in top.iter().take(PER_HOST) {
            let known = self.rows.iter_mut().chain(&mut self.arriving);
            match known.into_iter().find(|r| r.is(host, p)) {
                Some(row) => {
                    row.smooth += ALPHA * (p.cpu_pct - row.smooth);
                    row.proc = p.clone();
                    row.present = true;
                }
                None => self.arriving.push(Row {
                    host,
                    proc: p.clone(),
                    smooth: p.cpu_pct,
                    present: true,
                }),
            }
        }
        self.arriving.retain(|r| r.present);
    }

    /// Re-ranks once per period: rows gone from their machine or whose machine is not
    /// live give their places to arrivals, then the list settles. True when the order changed.
    pub fn tick(&mut self, now: Instant, live: &[bool]) -> bool {
        if self
            .ranked_at
            .is_some_and(|t| now.duration_since(t) < PERIOD)
        {
            return false;
        }
        self.ranked_at = Some(now);
        let before: Vec<(usize, u32)> = self.rows.iter().map(|r| (r.host, r.proc.pid)).collect();
        let is_live = |h: usize| live.get(h).copied().unwrap_or(false);
        for row in &mut self.rows {
            row.present &= is_live(row.host);
        }
        self.arriving.retain(|r| is_live(r.host));
        self.rows = refill(take(&mut self.rows), take(&mut self.arriving));
        settle(&mut self.rows);
        before
            != self
                .rows
                .iter()
                .map(|r| (r.host, r.proc.pid))
                .collect::<Vec<_>>()
    }

    /// The list in its ranked order.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, cpu: f32) -> Proc {
        Proc {
            pid,
            cpu_pct: cpu,
            ..Proc::default()
        }
    }

    fn order(b: &Busiest) -> Vec<u32> {
        b.rows().iter().map(|r| r.proc.pid).collect()
    }

    /// Readings for machine 0, one per period from `from`.
    struct Script {
        from: Instant,
        steps: Vec<Vec<Proc>>,
    }

    /// Observes each step and ticks after it; how many ticks changed the order.
    fn run(b: &mut Busiest, script: Script) -> u32 {
        let mut changes = 0;
        for (i, step) in (0..).zip(&script.steps) {
            b.observe(0, step);
            changes += u32::from(b.tick(script.from + PERIOD * i, &[true]));
        }
        changes
    }

    #[test]
    fn near_equal_rows_keep_their_order_under_jitter() {
        let mut b = Busiest::default();
        let t0 = Instant::now();
        let steps = (0..20)
            .map(|i| {
                let wobble = if i % 2 == 0 { 3.0 } else { -3.0 };
                vec![
                    proc(1, 50.0 + wobble),
                    proc(2, 50.0 - wobble),
                    proc(3, 20.0),
                ]
            })
            .collect();
        let changes = run(&mut b, Script { from: t0, steps });
        assert_eq!(changes, 1, "only the first ranking");
        assert_eq!(order(&b)[2], 3);
    }

    #[test]
    fn a_real_jump_still_moves_up() {
        let mut b = Busiest::default();
        let t0 = Instant::now();
        let calm = vec![proc(1, 60.0), proc(2, 40.0), proc(3, 5.0)];
        let steps = vec![calm; 3];
        run(&mut b, Script { from: t0, steps });
        assert_eq!(order(&b), vec![1, 2, 3]);
        let jump = vec![proc(3, 95.0), proc(1, 60.0), proc(2, 40.0)];
        let from = t0 + PERIOD * 3;
        let steps = vec![jump.clone(); 1];
        run(&mut b, Script { from, steps });
        assert_eq!(
            order(&b),
            vec![1, 2, 3],
            "one sample is not yet a clear lead"
        );
        let steps = vec![jump; 2];
        run(
            &mut b,
            Script {
                from: from + PERIOD,
                steps,
            },
        );
        assert_eq!(order(&b), vec![3, 1, 2]);
    }

    #[test]
    fn positions_wait_for_the_tick_while_numbers_update() {
        let mut b = Busiest::default();
        let t0 = Instant::now();
        b.observe(0, &[proc(1, 50.0), proc(2, 10.0)]);
        assert!(b.rows().is_empty(), "arrivals wait for the first tick");
        b.tick(t0, &[true]);
        b.observe(0, &[proc(2, 90.0), proc(4, 70.0)]);
        assert!(!b.tick(t0 + PERIOD / 2, &[true]), "not due yet");
        assert_eq!(
            order(&b),
            vec![1, 2],
            "pid 1 left and 4 arrived, but nothing moves"
        );
        assert_eq!(b.rows()[1].proc.cpu_pct, 90.0, "numbers update in place");
        assert!(b.tick(t0 + PERIOD, &[true]));
        assert_eq!(order(&b), vec![4, 2], "4 takes the place 1 left");
    }

    #[test]
    fn an_arrival_takes_the_place_of_a_row_that_left() {
        let mut b = Busiest::default();
        let t0 = Instant::now();
        b.observe(0, &[proc(1, 50.0), proc(2, 48.0), proc(3, 46.0)]);
        b.tick(t0, &[true]);
        b.observe(0, &[proc(1, 50.0), proc(5, 47.0), proc(3, 46.0)]);
        b.tick(t0 + PERIOD, &[true]);
        assert_eq!(
            order(&b),
            vec![1, 5, 3],
            "3 does not shift up and back down"
        );
    }

    #[test]
    fn rows_of_a_machine_that_is_no_longer_live_leave_on_the_tick() {
        let mut b = Busiest::default();
        let t0 = Instant::now();
        b.observe(0, &[proc(1, 50.0)]);
        b.observe(1, &[proc(9, 40.0)]);
        b.tick(t0, &[true, true]);
        assert_eq!(order(&b), vec![1, 9]);
        b.tick(t0 + PERIOD, &[true, false]);
        assert_eq!(order(&b), vec![1]);
    }
}
