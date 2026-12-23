//! Messages between `ttop` and `ttop probe`: one JSON object per line.

use serde::{Deserialize, Serialize};

use crate::model::{Snapshot, Tier};

/// Bumped when a message changes shape; `ttop` refuses a probe that differs.
pub const PROTOCOL_VERSION: u32 = 1;

/// Probe to `ttop`, on the probe's stdout.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProbeMsg {
    Hello(Hello),
    Snapshot(Box<Snapshot>),
    SignalDone(SignalDone),
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
    pub host: String,
    pub os: String,
    pub arch: String,
}

/// `ttop` to probe, on the probe's stdin. EOF ends the probe.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Control {
    SetTier { tier: Tier },
    Signal(SignalRequest),
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "UPPERCASE")]
pub enum Sig {
    Term,
    Kill,
}

impl Sig {
    pub fn number(self) -> i32 {
        match self {
            Sig::Term => libc::SIGTERM,
            Sig::Kill => libc::SIGKILL,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Sig::Term => "SIGTERM",
            Sig::Kill => "SIGKILL",
        }
    }
}

/// A confirmed signal. `start` pins the process: if the PID now belongs to a
/// different process, the probe refuses instead of signalling it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SignalRequest {
    pub id: u64,
    pub pid: u32,
    pub start: u64,
    pub signal: Sig,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SignalDone {
    pub id: u64,
    pub pid: u32,
    pub signal: Sig,
    pub outcome: SignalOutcome,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum SignalOutcome {
    Sent,
    /// No process has this PID any more.
    Gone,
    /// The PID now names a different process than the one confirmed.
    Reused,
    /// The kernel refused: the process belongs to another user.
    NotPermitted,
    Failed {
        message: String,
    },
}

impl SignalOutcome {
    pub fn describe(&self) -> String {
        match self {
            SignalOutcome::Sent => "sent".into(),
            SignalOutcome::Gone => "process already exited".into(),
            SignalOutcome::Reused => "PID now names another process; nothing sent".into(),
            SignalOutcome::NotPermitted => {
                "not permitted: the process belongs to another user".into()
            }
            SignalOutcome::Failed { message } => format!("failed: {message}"),
        }
    }
}

pub fn encode<T: Serialize>(msg: &T) -> String {
    // Our message types hold only strings, numbers and enums.
    serde_json::to_string(msg).expect("protocol message serializes")
}

pub fn decode_probe(line: &str) -> Result<ProbeMsg, serde_json::Error> {
    serde_json::from_str(line)
}

pub fn decode_control(line: &str) -> Result<Control, serde_json::Error> {
    serde_json::from_str(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_round_trips_as_one_line() {
        let msg = Control::Signal(SignalRequest {
            id: 7,
            pid: 42,
            start: 1234,
            signal: Sig::Term,
        });
        let line = encode(&msg);
        assert!(!line.contains('\n'));
        assert_eq!(decode_control(&line).unwrap(), msg);
        assert_eq!(
            encode(&Control::SetTier { tier: Tier::Full }),
            r#"{"type":"set_tier","tier":"full"}"#
        );
    }

    #[test]
    fn a_probe_from_before_temperatures_still_decodes() {
        let line = encode(&ProbeMsg::Snapshot(Box::default()));
        let mut v: serde_json::Value = serde_json::from_str(&line).unwrap();
        let cpu = v.pointer_mut("/cpu").and_then(|c| c.as_object_mut());
        assert!(cpu.unwrap().remove("temp").is_some());
        assert_eq!(
            decode_probe(&v.to_string()).unwrap(),
            ProbeMsg::Snapshot(Box::default())
        );
    }

    #[test]
    fn snapshot_round_trips() {
        let snap = Snapshot {
            host: "host-a".into(),
            ..Snapshot::default()
        };
        let line = encode(&ProbeMsg::Snapshot(Box::new(snap.clone())));
        assert_eq!(
            decode_probe(&line).unwrap(),
            ProbeMsg::Snapshot(Box::new(snap))
        );
    }
}
