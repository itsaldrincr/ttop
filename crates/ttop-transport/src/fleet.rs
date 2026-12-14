//! Owns every machine's link: when to connect, when to retry, which tier each
//! probe runs at, and where confirmed signals go.
//!
//! Retry policy (docs/architecture.md): a machine in maintenance, or one that can be
//! woken and did not answer, gets one attempt and no automatic retries; the
//! user can retry by hand. Others back off 2 s, 4 s, 8 s ... up to 60 s.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use ttop_core::model::Tier;
use ttop_core::protocol::{Control, ProbeMsg, SignalRequest, PROTOCOL_VERSION};

use crate::link::{
    Closed, Event, EventKind, EventSink, HostId, Link, LocalLink, ProbeTarget, RemoteCommand,
    RemoteLink,
};
use crate::probe::ProbeConfig;
use crate::seed::SeedHost;

const MAX_BACKOFF: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Live,
    /// Waiting to reconnect after `attempt` failures.
    Retrying {
        attempt: u32,
        at: Instant,
    },
    /// Did not answer and can be woken: left alone (no wake, no retries).
    Asleep,
    /// In maintenance and not answering: left alone.
    Maintenance,
    /// The machine answered but has no `ttop` on PATH.
    NotInstalled,
    /// The probe speaks another protocol version.
    Incompatible {
        probe: u32,
    },
    /// Unreachable by design: no ssh destination.
    Unreachable,
}

impl LinkState {
    pub fn label(&self) -> String {
        match self {
            LinkState::Connecting => "connecting".into(),
            LinkState::Live => "live".into(),
            LinkState::Retrying { attempt, at } => {
                format!(
                    "retry {} in {}s",
                    attempt,
                    at.saturating_duration_since(Instant::now()).as_secs()
                )
            }
            LinkState::Asleep => "asleep".into(),
            LinkState::Maintenance => "maint".into(),
            LinkState::NotInstalled => "no ttop".into(),
            LinkState::Incompatible { probe } => format!("probe v{probe}"),
            LinkState::Unreachable => "no ssh".into(),
        }
    }
}

pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2u64.saturating_pow(attempt.min(6))).min(MAX_BACKOFF)
}

struct Slot {
    host: SeedHost,
    local: bool,
    state: LinkState,
    link: Option<Link>,
    generation: u64,
    attempt: u32,
    last_close: Option<Closed>,
}

impl Slot {
    fn new(host: SeedHost, local: bool) -> Self {
        Slot {
            host,
            local,
            state: LinkState::Connecting,
            link: None,
            generation: 0,
            attempt: 0,
            last_close: None,
        }
    }

    /// What happens after this machine's link closes.
    fn state_after(&self, closed: &Closed) -> LinkState {
        let was_live = self.state == LinkState::Live;
        match closed.exit {
            Some(127) => LinkState::NotInstalled,
            _ if self.host.maint.is_some() => LinkState::Maintenance,
            Some(255) if self.host.wakeable && !was_live => LinkState::Asleep,
            _ => LinkState::Retrying {
                attempt: self.attempt + 1,
                at: Instant::now() + backoff(self.attempt + 1),
            },
        }
    }

    fn close(&mut self, closed: Closed) {
        self.link = None;
        self.state = self.state_after(&closed);
        if let LinkState::Retrying { attempt, .. } = self.state {
            self.attempt = attempt;
        }
        self.last_close = Some(closed);
    }
}

/// How `Fleet::start` reaches machines: this machine's name and the probes' sampling.
pub struct FleetOptions {
    pub local_name: String,
    pub probe: ProbeConfig,
    /// What to run on remote machines.
    pub remote_command: RemoteCommand,
}

pub struct Fleet {
    slots: Vec<Slot>,
    cfg: ProbeConfig,
    remote_command: RemoteCommand,
    tx: Sender<Event>,
    focus: Option<HostId>,
    /// Every machine at the full tier (`ttop measure --full`).
    all_full: bool,
    next_signal: u64,
}

/// What the caller should show after an event.
#[derive(Debug)]
pub enum Update {
    Msg(HostId, ProbeMsg),
    State(HostId),
}

impl Fleet {
    /// Starts a link to every machine; `local_name` is the machine this runs on.
    pub fn start(hosts: Vec<SeedHost>, opts: FleetOptions) -> (Fleet, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let slots = hosts
            .into_iter()
            .map(|host| {
                let local = host.answers_to(&opts.local_name);
                Slot::new(host, local)
            })
            .collect();
        let mut fleet = Fleet {
            slots,
            cfg: opts.probe,
            remote_command: opts.remote_command,
            tx,
            focus: None,
            all_full: false,
            next_signal: 1,
        };
        for id in 0..fleet.slots.len() {
            fleet.connect(id);
        }
        (fleet, rx)
    }

    pub fn hosts(&self) -> impl Iterator<Item = (&SeedHost, &LinkState)> {
        self.slots.iter().map(|s| (&s.host, &s.state))
    }

    pub fn last_close(&self, id: HostId) -> Option<&Closed> {
        self.slots.get(id)?.last_close.as_ref()
    }

    /// Applies one event; None when it came from a link already replaced.
    pub fn handle(&mut self, ev: Event) -> Option<Update> {
        let slot = self.slots.get_mut(ev.host)?;
        if ev.generation != slot.generation {
            return None;
        }
        match ev.kind {
            EventKind::Msg(ProbeMsg::Hello(h)) if h.protocol != PROTOCOL_VERSION => {
                slot.link = None;
                slot.state = LinkState::Incompatible { probe: h.protocol };
                Some(Update::State(ev.host))
            }
            EventKind::Msg(msg) => {
                if slot.state != LinkState::Live {
                    slot.state = LinkState::Live;
                    slot.attempt = 0;
                }
                Some(Update::Msg(ev.host, msg))
            }
            EventKind::Closed(closed) => {
                slot.close(closed);
                Some(Update::State(ev.host))
            }
        }
    }

    /// Reconnects machines whose backoff has run out. Call it about once a second.
    pub fn tick(&mut self, now: Instant) {
        let due: Vec<HostId> = (0..self.slots.len())
            .filter(
                |&id| matches!(self.slots[id].state, LinkState::Retrying { at, .. } if at <= now),
            )
            .collect();
        for id in due {
            self.connect(id);
        }
    }

    /// A retry the user asked for: the only way an asleep or maintenance machine is tried again.
    pub fn reconnect(&mut self, id: HostId) {
        if self.slots.get(id).is_some_and(|s| s.link.is_none()) {
            self.connect(id);
        }
    }

    /// Puts `id` (or nothing) at the full tier and every other machine at summary.
    pub fn focus(&mut self, id: Option<HostId>) {
        self.focus = id;
        for i in 0..self.slots.len() {
            let tier = if Some(i) == id {
                Tier::Full
            } else {
                Tier::Summary
            };
            if let Some(link) = &mut self.slots[i].link {
                link.send(&Control::SetTier { tier });
            }
        }
    }

    /// Puts every machine at the full tier: the most a probe can cost.
    pub fn focus_all(&mut self) {
        self.all_full = true;
        for slot in &mut self.slots {
            if let Some(link) = &mut slot.link {
                link.send(&Control::SetTier { tier: Tier::Full });
            }
        }
    }

    /// Sends a confirmed signal request; returns its id, or None when the machine has no live link.
    pub fn signal(&mut self, id: HostId, mut req: SignalRequest) -> Option<u64> {
        let sent_id = self.next_signal;
        req.id = sent_id;
        let link = self.slots.get_mut(id)?.link.as_mut()?;
        if !link.send(&Control::Signal(req)) {
            return None;
        }
        self.next_signal += 1;
        Some(sent_id)
    }

    fn connect(&mut self, id: HostId) {
        let tier = if self.all_full || self.focus == Some(id) {
            Tier::Full
        } else {
            Tier::Summary
        };
        let cfg = ProbeConfig { tier, ..self.cfg };
        let slot = &mut self.slots[id];
        slot.generation += 1;
        let sink = EventSink {
            tx: self.tx.clone(),
            host: id,
            generation: slot.generation,
        };
        if slot.local {
            slot.link = Some(Link::Local(LocalLink::spawn(cfg, sink)));
            slot.state = LinkState::Connecting;
            return;
        }
        let Some(ssh) = slot.host.ssh.clone() else {
            slot.state = LinkState::Unreachable;
            return;
        };
        match RemoteLink::spawn(
            &ProbeTarget {
                ssh,
                command: self.remote_command.clone(),
                cfg,
            },
            sink,
        ) {
            Ok(link) => {
                slot.link = Some(Link::Remote(link));
                slot.state = LinkState::Connecting;
            }
            Err(e) => slot.close(Closed {
                exit: None,
                stderr: format!("could not run ssh: {e}"),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(wakeable: bool, maint: bool, state: LinkState) -> Slot {
        let host = SeedHost {
            name: "h".into(),
            wakeable,
            maint: maint.then(|| "reboot".into()),
            ..SeedHost::default()
        };
        Slot {
            state,
            ..Slot::new(host, false)
        }
    }

    fn closed(exit: Option<i32>) -> Closed {
        Closed {
            exit,
            stderr: String::new(),
        }
    }

    #[test]
    fn never_retries_asleep_or_maintenance_machines() {
        assert_eq!(
            slot(true, false, LinkState::Connecting).state_after(&closed(Some(255))),
            LinkState::Asleep
        );
        assert_eq!(
            slot(false, true, LinkState::Live).state_after(&closed(Some(255))),
            LinkState::Maintenance
        );
        assert_eq!(
            slot(true, false, LinkState::Connecting).state_after(&closed(Some(127))),
            LinkState::NotInstalled
        );
    }

    #[test]
    fn a_live_link_that_drops_is_retried_with_backoff() {
        let mut s = slot(true, false, LinkState::Live);
        s.close(closed(Some(255)));
        assert!(matches!(s.state, LinkState::Retrying { attempt: 1, .. }));
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(20), MAX_BACKOFF);
    }
}
