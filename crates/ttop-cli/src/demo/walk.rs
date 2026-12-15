//! Seeded randomness and the smooth wandering values the made-up machines are built from.

/// SplitMix64: a small generator, so one seed always replays the same demo.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Uniform in [lo, hi).
    pub fn range(&mut self, (lo, hi): (f32, f32)) -> f32 {
        lo + (hi - lo) * self.unit()
    }

    pub fn chance(&mut self, odds: f32) -> bool {
        self.unit() < odds
    }

    /// Uniform in 0..n; 0 when n is 0.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n.max(1) as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

/// A burst in progress: the level it heads for, and how many more steps it lasts.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Burst {
    peak: f32,
    steps: u32,
}

/// A value that wanders near its resting level and now and then bursts toward a peak.
#[derive(Clone, Debug, PartialEq)]
pub struct Walk {
    pub value: f32,
    rest: f32,
    bounds: (f32, f32),
    /// Chance per second that a burst starts.
    burst_odds: f32,
    burst: Option<Burst>,
}

impl Walk {
    pub fn new(rest: f32, bounds: (f32, f32)) -> Self {
        Walk {
            value: rest.clamp(bounds.0, bounds.1),
            rest,
            bounds,
            burst_odds: 0.02,
            burst: None,
        }
    }

    pub fn bursty(self, odds: f32) -> Self {
        Walk {
            burst_odds: odds,
            ..self
        }
    }

    /// Moves the level the value rests at.
    pub fn rest_at(&mut self, rest: f32) {
        self.rest = rest;
    }

    /// Moves `dt` seconds on: eases toward the rest level (or a burst's peak) with a little noise.
    pub fn step(&mut self, rng: &mut Rng, dt: f32) -> f32 {
        let (lo, hi) = self.bounds;
        let target = self.target(rng, dt);
        let pull = 1.0 - (-0.3 * dt).exp();
        let noise = rng.range((-1.0, 1.0)) * (hi - lo) * 0.03 * dt.sqrt();
        self.value = (self.value + (target - self.value) * pull + noise).clamp(lo, hi);
        self.value
    }

    fn target(&mut self, rng: &mut Rng, dt: f32) -> f32 {
        match &mut self.burst {
            Some(b) if b.steps > 0 => {
                b.steps -= 1;
                return b.peak;
            }
            _ => self.burst = None,
        }
        if rng.chance(self.burst_odds * dt) {
            let floor = self.value.max(self.rest);
            self.burst = Some(Burst {
                peak: rng.range((floor, self.bounds.1)),
                steps: 2 + rng.below(6) as u32,
            });
        }
        self.rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_numbers() {
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        let xs: Vec<u64> = (0..5).map(|_| a.next_u64()).collect();
        let ys: Vec<u64> = (0..5).map(|_| b.next_u64()).collect();
        assert_eq!(xs, ys);
        assert_ne!(Rng::new(8).next_u64(), xs[0]);
    }

    #[test]
    fn a_walk_stays_in_bounds_and_moves_smoothly() {
        let mut rng = Rng::new(1);
        let mut w = Walk::new(30.0, (0.0, 100.0)).bursty(0.2);
        let mut prev = w.value;
        for _ in 0..2000 {
            let v = w.step(&mut rng, 1.0);
            assert!((0.0..=100.0).contains(&v));
            assert!((v - prev).abs() < 40.0, "jumped from {prev} to {v}");
            prev = v;
        }
    }
}
