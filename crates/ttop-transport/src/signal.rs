//! Confirmed signal delivery, in the probe, as the probe's own (SSH login) user.

use std::io::ErrorKind;

use ttop_core::collect;
use ttop_core::protocol::{SignalOutcome, SignalRequest};
use ttop_core::sys;

/// Sends the signal only if `pid` still names the process the user confirmed.
pub fn deliver(req: &SignalRequest) -> SignalOutcome {
    match collect::process_start(req.pid) {
        None => return SignalOutcome::Gone,
        Some(start) if start != req.start => return SignalOutcome::Reused,
        Some(_) => {}
    }
    match sys::kill(req.pid, req.signal.number()) {
        Ok(()) => SignalOutcome::Sent,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => SignalOutcome::NotPermitted,
        Err(e) if e.raw_os_error() == Some(libc::ESRCH) => SignalOutcome::Gone,
        Err(e) => SignalOutcome::Failed {
            message: e.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use ttop_core::protocol::Sig;

    #[test]
    fn refuses_a_reused_pid_and_signals_the_confirmed_one() {
        let mut child = Command::new("sleep").arg("30").spawn().expect("sleep runs");
        let pid = child.id();
        let start = collect::process_start(pid).expect("child is visible");
        let wrong = SignalRequest {
            id: 1,
            pid,
            start: start + 1,
            signal: Sig::Term,
        };
        assert_eq!(deliver(&wrong), SignalOutcome::Reused);
        let right = SignalRequest {
            id: 2,
            pid,
            start,
            signal: Sig::Term,
        };
        assert_eq!(deliver(&right), SignalOutcome::Sent);
        let status = child.wait().expect("child exits");
        assert!(!status.success());
    }
}
