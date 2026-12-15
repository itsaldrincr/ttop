//! `ttop --demo`: the real interface fed by made-up machines through the same
//! messages a probe sends. No ssh, no sampling of this machine, nothing real shown.

mod fleet;
mod machine;
mod walk;

use std::time::{Duration, Instant};

use ttop_core::model::Tier;
use ttop_core::protocol::{Hello, ProbeMsg, PROTOCOL_VERSION};
use ttop_transport::fleet::{LinkState, Update};
use ttop_transport::link::HostId;
use ttop_transport::seed::{Reading, SeedHost};

use crate::app::{PendingSignal, HISTORY};
use crate::feed::Feed;
use fleet::{Plan, Profile, FLEET};
use machine::Machine;

/// The seed `ttop --demo` runs with, so every run shows the same story.
pub const SEED: u64 = 2026;
/// The real probe's summary and full-tier periods.
const SUMMARY: Duration = Duration::from_millis(2500);
const FULL: Duration = Duration::from_secs(1);

struct Slot {
    seed: SeedHost,
    state: LinkState,
    /// None for a machine that never sends.
    machine: Option<Machine>,
    /// When its next snapshot is due; None means now.
    due: Option<Instant>,
}

impl Slot {
    fn new(profile: &'static Profile, seed: u64) -> Self {
        let (state, machine) = match profile.plan {
            Plan::Live => (LinkState::Live, Some(Machine::new(profile, seed))),
            Plan::Asleep => (LinkState::Asleep, None),
            Plan::NoTtop => (LinkState::NotInstalled, None),
        };
        Slot {
            seed: seed_host(profile),
            state,
            machine,
            due: None,
        }
    }
}

fn seed_host(p: &Profile) -> SeedHost {
    let asleep = p.plan == Plan::Asleep;
    SeedHost {
        name: p.name.into(),
        os: p.os.into(),
        gpu: p.gpus.first().map(|g| g.name.into()),
        wakeable: asleep,
        reading: asleep.then(|| Reading {
            at: "yesterday".into(),
            cpu_pct: 2.0,
            mem_pct: 21.0,
            disk_pct: 47.0,
            load1: 0.05,
        }),
        ..SeedHost::default()
    }
}

pub struct Demo {
    slots: Vec<Slot>,
    focus: Option<HostId>,
    opened: bool,
}

impl Demo {
    pub fn new(seed: u64) -> Self {
        let slots = (0u64..)
            .zip(FLEET.iter())
            .map(|(i, p)| Slot::new(p, seed.wrapping_mul(31).wrapping_add(i)))
            .collect();
        Demo {
            slots,
            focus: None,
            opened: false,
        }
    }

    /// Each live machine's hello, then a backlog of snapshots so the graphs start full.
    fn opening(&mut self, now: Instant) -> Vec<Update> {
        let n = self.slots.len() as u32;
        let mut updates = Vec::new();
        for (id, (slot, i)) in self.slots.iter_mut().zip(0u32..).enumerate() {
            let Some(m) = &mut slot.machine else { continue };
            updates.push(Update::Msg(id, ProbeMsg::Hello(hello(m.profile))));
            for _ in 0..HISTORY {
                m.advance(SUMMARY.as_secs_f32());
                let snap = m.snapshot(Tier::Summary);
                updates.push(Update::Msg(id, ProbeMsg::Snapshot(Box::new(snap))));
            }
            slot.due = Some(now + SUMMARY * i / n);
        }
        updates
    }

    /// Snapshots that are due: every 2.5 s, or every second for the machine in focus.
    fn due(&mut self, now: Instant) -> Vec<Update> {
        let mut updates = Vec::new();
        for (id, slot) in self.slots.iter_mut().enumerate() {
            let Some(m) = &mut slot.machine else { continue };
            if slot.due.is_some_and(|d| d > now) {
                continue;
            }
            let (tier, period) = if self.focus == Some(id) {
                (Tier::Full, FULL)
            } else {
                (Tier::Summary, SUMMARY)
            };
            m.advance(period.as_secs_f32());
            let snap = m.snapshot(tier);
            updates.push(Update::Msg(id, ProbeMsg::Snapshot(Box::new(snap))));
            let next = slot.due.unwrap_or(now) + period;
            slot.due = Some(if next > now { next } else { now + period });
        }
        updates
    }
}

fn hello(p: &Profile) -> Hello {
    Hello {
        protocol: PROTOCOL_VERSION,
        version: env!("CARGO_PKG_VERSION").into(),
        host: p.name.into(),
        os: p.os.into(),
        arch: p.arch.into(),
    }
}

impl Feed for Demo {
    fn seeds(&self) -> Vec<SeedHost> {
        self.slots.iter().map(|s| s.seed.clone()).collect()
    }

    fn states(&self) -> Vec<LinkState> {
        self.slots.iter().map(|s| s.state.clone()).collect()
    }

    fn poll(&mut self, now: Instant) -> Vec<Update> {
        if !self.opened {
            self.opened = true;
            return self.opening(now);
        }
        self.due(now)
    }

    fn tick(&mut self, _now: Instant) {}

    /// The machine opened in `detail` sends a full snapshot at once, then every second.
    fn focus(&mut self, id: Option<HostId>) {
        self.focus = id;
        if let Some(slot) = id.and_then(|i| self.slots.get_mut(i)) {
            slot.due = None;
        }
    }

    fn reconnect(&mut self, _id: HostId) {}

    fn signal(&mut self, _p: &PendingSignal) -> String {
        "demo: not sent".into()
    }
}

#[cfg(test)]
mod tests;
