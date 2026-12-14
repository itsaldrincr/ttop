//! Where the machines' data comes from: the real fleet over ssh, or `--demo`'s made-up machines.

use std::sync::mpsc::Receiver;
use std::time::Instant;

use ttop_core::protocol::SignalRequest;
use ttop_transport::fleet::{Fleet, LinkState, Update};
use ttop_transport::link::{Event, HostId};
use ttop_transport::seed::SeedHost;

use crate::app::PendingSignal;

/// What the session needs from a source of machine data.
pub trait Feed {
    /// Each machine, in host-id order.
    fn seeds(&self) -> Vec<SeedHost>;
    /// Each machine's link state, in host-id order.
    fn states(&self) -> Vec<LinkState>;
    /// Messages and state changes that arrived since the last call.
    fn poll(&mut self, now: Instant) -> Vec<Update>;
    /// Retries links whose backoff ran out; called about once a second.
    fn tick(&mut self, now: Instant);
    /// Puts `id` (or nothing) at the full tier.
    fn focus(&mut self, id: Option<HostId>);
    fn reconnect(&mut self, id: HostId);
    /// Sends a confirmed signal; returns the notice to show.
    fn signal(&mut self, p: &PendingSignal) -> String;
}

/// The real fleet: a probe on each machine over ssh.
pub struct Live {
    fleet: Fleet,
    events: Receiver<Event>,
}

impl Live {
    pub fn new(fleet: Fleet, events: Receiver<Event>) -> Self {
        Live { fleet, events }
    }
}

impl Feed for Live {
    fn seeds(&self) -> Vec<SeedHost> {
        self.fleet.hosts().map(|(s, _)| s.clone()).collect()
    }

    fn states(&self) -> Vec<LinkState> {
        self.fleet.hosts().map(|(_, st)| st.clone()).collect()
    }

    fn poll(&mut self, _now: Instant) -> Vec<Update> {
        let mut updates = Vec::new();
        while let Ok(ev) = self.events.try_recv() {
            updates.extend(self.fleet.handle(ev));
        }
        updates
    }

    fn tick(&mut self, now: Instant) {
        self.fleet.tick(now);
    }

    fn focus(&mut self, id: Option<HostId>) {
        self.fleet.focus(id);
    }

    fn reconnect(&mut self, id: HostId) {
        self.fleet.reconnect(id);
    }

    fn signal(&mut self, p: &PendingSignal) -> String {
        let req = SignalRequest {
            id: 0,
            pid: p.pid,
            start: p.start,
            signal: p.signal,
        };
        match self.fleet.signal(p.host, req) {
            Some(_) => format!(
                "{} sent to PID {}; waiting for the result",
                p.signal.name(),
                p.pid
            ),
            None => "not sent: the machine has no live link".into(),
        }
    }
}
