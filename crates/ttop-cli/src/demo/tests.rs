use std::collections::HashSet;

use ttop_core::model::{GpuPower, GpuVendor, Snapshot};

use super::*;

/// Every message in `updates`, as (machine, message).
fn messages(updates: Vec<Update>) -> Vec<(HostId, ProbeMsg)> {
    updates
        .into_iter()
        .filter_map(|u| match u {
            Update::Msg(id, msg) => Some((id, msg)),
            Update::State(_) => None,
        })
        .collect()
}

fn snapshots(updates: Vec<Update>) -> Vec<(HostId, Snapshot)> {
    messages(updates)
        .into_iter()
        .filter_map(|(id, m)| match m {
            ProbeMsg::Snapshot(s) => Some((id, *s)),
            _ => None,
        })
        .collect()
}

/// The opening backlog and then `seconds` of polling every 100 ms.
fn run(demo: &mut Demo, seconds: u32) -> Vec<(HostId, Snapshot)> {
    let t0 = Instant::now();
    let mut all = snapshots(demo.poll(t0));
    for tenth in 1..=seconds * 10 {
        all.extend(snapshots(
            demo.poll(t0 + Duration::from_millis(100) * tenth),
        ));
    }
    all
}

#[test]
fn the_same_seed_replays_the_same_demo() {
    let (mut a, mut b) = (Demo::new(5), Demo::new(5));
    let t0 = Instant::now();
    let later = t0 + Duration::from_secs(3);
    assert_eq!(messages(a.poll(t0)), messages(b.poll(t0)));
    assert_eq!(messages(a.poll(later)), messages(b.poll(later)));
    let other = messages(Demo::new(6).poll(t0));
    assert_ne!(messages(Demo::new(5).poll(t0)), other);
}

#[test]
fn the_opening_fills_every_live_machines_history() {
    let mut demo = Demo::new(SEED);
    let snaps = run(&mut demo, 0);
    let live = demo
        .states()
        .iter()
        .filter(|s| **s == LinkState::Live)
        .count();
    assert_eq!(snaps.len(), live * HISTORY);
    assert_eq!(live, 7);
}

#[test]
fn the_fleet_has_one_of_each_story() {
    let demo = Demo::new(SEED);
    let states = demo.states();
    assert!(states.contains(&LinkState::Asleep));
    assert!(states.contains(&LinkState::NotInstalled));
    let vendors: Vec<GpuVendor> = FLEET
        .iter()
        .flat_map(|p| p.gpus)
        .map(|g| g.vendor)
        .collect();
    for v in [
        GpuVendor::Nvidia,
        GpuVendor::Amd,
        GpuVendor::Intel,
        GpuVendor::Apple,
    ] {
        assert!(vendors.contains(&v), "no {v:?} GPU");
    }
    assert!(FLEET.iter().any(|p| p.os == "macos"));
    assert!(FLEET.iter().any(|p| p.arch == "aarch64" && p.os == "linux"));
    assert_eq!(
        FLEET
            .iter()
            .flat_map(|p| p.gpus)
            .filter(|g| g.asleep)
            .count(),
        1
    );
}

fn assert_sane(s: &Snapshot) {
    let c = &s.cpu;
    assert!(
        (0.0..=100.0).contains(&c.usage_pct),
        "{} cpu {}",
        s.host,
        c.usage_pct
    );
    if let Some(t) = c.temp.reading() {
        assert!((20.0..=100.0).contains(&t.temp_c) && t.peak_c >= t.temp_c);
    }
    assert!(c.cores.iter().all(|v| (0.0..=100.0).contains(v)));
    assert!(s.mem.used <= s.mem.total && s.mem.swap_used <= s.mem.swap_total);
    assert!(s.mounts.iter().all(|m| m.used <= m.total));
    for g in &s.gpus {
        if g.power_state == GpuPower::Suspended {
            assert_eq!((g.busy_pct, g.temp_c, g.power_w), (None, None, None));
            continue;
        }
        assert!(g.busy_pct.is_some_and(|b| (0.0..=100.0).contains(&b)));
        assert!(g.temp_c.is_some_and(|t| (20.0..=95.0).contains(&t)));
        assert!(g.power_w.is_some_and(|w| (0.0..=600.0).contains(&w)));
        assert!(g.vram_used.unwrap_or(0) <= g.vram_total.unwrap_or(0));
    }
    assert!(s.procs.windows(2).all(|w| w[0].cpu_pct >= w[1].cpu_pct));
    let pids: HashSet<u32> = s.procs.iter().map(|p| p.pid).collect();
    assert_eq!(pids.len(), s.procs.len(), "{}: a PID twice", s.host);
    assert!(s.procs.iter().all(|p| (0.0..=1600.0).contains(&p.cpu_pct)));
}

#[test]
fn every_reading_stays_in_range() {
    let mut demo = Demo::new(SEED);
    demo.focus(Some(2));
    for (_, s) in run(&mut demo, 60) {
        assert_sane(&s);
        if s.tier == Tier::Summary {
            assert!(s.procs.len() <= machine::TOP && s.cpu.cores.is_empty());
        }
    }
}

#[test]
fn nothing_real_is_shown() {
    let mut demo = Demo::new(SEED);
    let snaps = run(&mut demo, 5);
    let real = ["/home", "/Users", "/nix", "/root", "@", "token", "password"];
    for (_, s) in &snaps {
        for p in &s.procs {
            assert!(!real.iter().any(|r| p.command.contains(r)), "{}", p.command);
        }
    }
    let local = ttop_core::sys::short_hostname();
    assert!(demo
        .seeds()
        .iter()
        .all(|h| h.name != local && h.ssh.is_none()));
}

#[test]
fn the_focused_machine_sends_every_process_each_second() {
    let mut demo = Demo::new(SEED);
    run(&mut demo, 0);
    demo.focus(Some(0));
    let t = Instant::now() + Duration::from_secs(10);
    let first = snapshots(demo.poll(t));
    let full: Vec<_> = first.iter().filter(|(id, _)| *id == 0).collect();
    assert_eq!(full.len(), 1);
    let s = &full[0].1;
    assert_eq!(s.tier, Tier::Full);
    assert_eq!(s.cpu.cores.len(), usize::from(s.cpu.count));
    assert_eq!(s.procs.len() as u32, s.proc_count);
    assert!(
        s.procs.iter().any(|p| p.gpu_pct.is_some()),
        "the GPU job shows its GPU use"
    );
    let next = snapshots(demo.poll(t + Duration::from_millis(1000)));
    assert!(next.iter().any(|(id, _)| *id == 0));
}

#[test]
fn processes_come_and_go_on_the_build_server() {
    let mut demo = Demo::new(SEED);
    let pids = |s: &Snapshot| s.procs.iter().map(|p| p.pid).collect::<HashSet<_>>();
    let mill: Vec<HashSet<u32>> = run(&mut demo, 30)
        .iter()
        .filter(|(id, _)| *id == 2)
        .map(|(_, s)| pids(s))
        .collect();
    let changed = mill.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(
        changed > mill.len() / 4,
        "{changed} of {} changed",
        mill.len()
    );
}

#[test]
fn values_move_smoothly() {
    let mut demo = Demo::new(SEED);
    let forge: Vec<f32> = run(&mut demo, 0)
        .iter()
        .filter(|(id, _)| *id == 0)
        .map(|(_, s)| s.mem.used_pct())
        .collect();
    let jumps = forge
        .windows(2)
        .filter(|w| (w[0] - w[1]).abs() > 10.0)
        .count();
    assert_eq!(jumps, 0);
    let spread =
        forge.iter().copied().fold(0.0_f32, f32::max) - forge.iter().copied().fold(100.0, f32::min);
    assert!(spread > 1.0, "memory never moved");
}

#[test]
fn signals_are_never_sent() {
    let mut demo = Demo::new(SEED);
    let p = PendingSignal {
        host: 0,
        pid: 1,
        start: 0,
        user: "alice".into(),
        name: "python3".into(),
        command: "python3 train.py".into(),
        signal: ttop_core::protocol::Sig::Kill,
    };
    assert_eq!(demo.signal(&p), "demo: not sent");
}
