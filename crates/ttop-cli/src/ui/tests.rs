//! Whole-screen renders at the sizes ttop promises, from synthetic snapshots.

use std::time::{Duration, Instant};

use ratatui::backend::TestBackend;
use ratatui::layout::{Position, Rect};
use ratatui::Terminal;

use ttop_core::model::{
    Cpu, CpuTemp, Gpu, GpuPower, GpuVendor, Memory, Mount, Proc, Rate, Snapshot, TempReading,
};
use ttop_core::protocol::{Hello, ProbeMsg};
use ttop_transport::fleet::LinkState;
use ttop_transport::seed::SeedHost;

use super::theme::Paint;
use super::{draw, fit_segments, ListArea, Regions, Theme, View, Window};
use crate::app::{App, HostView, Key, Target};

const SIZES: [(u16, u16); 4] = [(80, 24), (120, 40), (160, 44), (220, 60)];
const HASH: &str = "h0wkqzimc67ca88xml3qmsysmclqcpcd";

fn procs() -> Vec<Proc> {
    (0..40)
        .map(|i| Proc {
            pid: 1000 + i,
            user: "alicia".into(),
            name: format!("worker{i}"),
            command: format!("/nix/store/{HASH}-w/bin/worker{i} --conf /nix/store/{HASH}-conf/x"),
            cpu_pct: 90.0 - i as f32,
            rss: 1 << 28,
            state: 'S',
            age_s: 3600,
            ..Proc::default()
        })
        .collect()
}

fn gpus() -> Vec<Gpu> {
    let arc = Gpu {
        name: "Intel GPU xe 06:00.0".into(),
        vendor: GpuVendor::Intel,
        busy_pct: Some(45.0),
        vram_used: Some(1 << 30),
        vram_total: Some(8 << 30),
        temp_c: Some(41.0),
        power_w: Some(3.0),
        ..Gpu::default()
    };
    let radeon = Gpu {
        name: "Amd GPU amdgpu 0d:00.0".into(),
        vendor: GpuVendor::Amd,
        power_state: GpuPower::Suspended,
        ..Gpu::default()
    };
    vec![arc, radeon]
}

fn snapshot() -> Snapshot {
    let mount = |path: &str| Mount {
        path: path.into(),
        fs: "ext4".into(),
        total: 900 << 30,
        used: 600 << 30,
    };
    Snapshot {
        uptime_s: 5 * 86400,
        cpu: Cpu {
            usage_pct: 62.0,
            cores: (0..12).map(|i| i as f32 * 8.0).collect(),
            count: 12,
            load: [2.7, 2.5, 2.1],
            pressure_pct: Some(0.4),
            temp: CpuTemp::Read(TempReading {
                temp_c: 86.0,
                peak_c: 99.0,
                window_s: 300,
                limit_c: Some(100.0),
                throttled_pct: Some(1.3),
                throttled_ms: Some(870_000),
                sensor: "coretemp Package id".into(),
                from: None,
            }),
        },
        mem: Memory {
            total: 32 << 30,
            used: 4 << 30,
            swap_total: 16 << 30,
            swap_used: 1 << 30,
        },
        gpus: gpus(),
        mounts: vec![mount("/"), mount("/boot"), mount("/srv")],
        disk_io: Rate {
            read_bps: 0,
            write_bps: 1 << 20,
        },
        net: Rate {
            read_bps: 10 << 10,
            write_bps: 110 << 10,
        },
        procs: procs(),
        proc_count: 369,
        unreadable: 295,
        ..Snapshot::default()
    }
}

fn host(name: &str, state: LinkState) -> HostView {
    let seed = SeedHost {
        name: name.into(),
        ..SeedHost::default()
    };
    HostView::new(seed, state)
}

fn fleet() -> App {
    let retry = LinkState::Retrying {
        attempt: 2,
        at: Instant::now() + Duration::from_secs(8),
    };
    let mut app = App::new(vec![
        host("workstn1", LinkState::Live),
        host("storage-nas03", LinkState::Live),
        host("oldie", LinkState::Asleep),
        host("vm1", LinkState::Maintenance),
        host("vmx", LinkState::NotInstalled),
        host("desk", retry),
    ]);
    let hello = Hello {
        protocol: 1,
        version: "0.1.0".into(),
        host: "workstn1".into(),
        os: "linux".into(),
        arch: "x86_64".into(),
    };
    app.on_message(0, ProbeMsg::Hello(hello));
    for h in 0..2 {
        for _ in 0..3 {
            app.on_message(h, ProbeMsg::Snapshot(Box::new(snapshot())));
        }
    }
    app.tick(Instant::now());
    app
}

/// The screen as text, and what it drew where.
fn render(view: &View, (w, h): (u16, u16)) -> (String, Regions) {
    let mut term = Terminal::new(TestBackend::new(w, h)).expect("a test terminal");
    let mut regions = Regions::default();
    term.draw(|f| regions = draw(f, view)).expect("a frame");
    let text = term
        .backend()
        .buffer()
        .content()
        .chunks(w as usize)
        .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    (text, regions)
}

fn screen(app: &App, size: (u16, u16)) -> String {
    render(&View::new(app, Theme::new(Paint::TrueColor)), size).0
}

fn assert_has(text: &str, needles: &[&str]) {
    for n in needles {
        assert!(text.contains(n), "missing {n:?} in\n{text}");
    }
}

#[test]
fn overview_renders_at_every_promised_size() {
    let app = fleet();
    for size in SIZES {
        let text = screen(&app, size);
        assert_has(
            &text,
            &[
                "workstn1",
                "storage-nas03",
                "asleep",
                "maintenance",
                "no ttop",
                "retry",
                "? help",
            ],
        );
        assert_has(
            &text,
            &["busiest processes", "worker0", "45%", "2 of 6 live"],
        );
        assert!(!text.contains("REVERSED"));
    }
}

#[test]
fn detail_renders_at_every_promised_size() {
    let mut app = fleet();
    app.on_key(Key::Enter);
    for size in SIZES {
        let text = screen(&app, size);
        assert_has(
            &text,
            &[
                "workstn1",
                "processes 1/40",
                "CPU%▼",
                "worker0",
                "Intel Arc (xe)",
            ],
        );
        assert_has(
            &text,
            &[
                "asleep · not read",
                "295 others' disk/GPU hidden",
                "fleet",
                "mem",
            ],
        );
        assert!(!text.contains(HASH), "store hashes are cut");
    }
    assert_has(
        &screen(&app, (160, 44)),
        &[
            "linux x86_64",
            "(ttop doctor)",
            "--conf …/conf/x",
            "storage-nas03",
            "oldie",
        ],
    );
}

/// `fleet()` with one more live machine, whose snapshot carries `temp`.
fn fleet_with(name: &str, guest_of: Option<&str>, temp: CpuTemp) -> App {
    let mut app = fleet();
    let mut extra = host(name, LinkState::Live);
    extra.seed.guest_of = guest_of.map(String::from);
    app.hosts.push(extra);
    let mut snap = snapshot();
    snap.cpu.temp = temp;
    app.on_message(app.hosts.len() - 1, ProbeMsg::Snapshot(Box::new(snap)));
    app
}

/// The `overview` row of the machine called `name`.
fn row_of(text: &str, name: &str) -> String {
    let row = text.lines().find(|l| l.contains(name));
    row.unwrap_or_else(|| panic!("no {name} in\n{text}")).into()
}

#[test]
fn the_cpu_temperature_shows_at_every_promised_size() {
    let mut app = fleet();
    for size in SIZES {
        assert_has(&row_of(&screen(&app, size), "workstn1"), &["86°C"]);
    }
    let wide = screen(&app, (160, 44));
    assert_has(&wide, &["peak limit slowed"]);
    assert_has(&row_of(&wide, "workstn1"), &["99°C", "100°C", "1.3%"]);
    app.on_key(Key::Enter);
    for size in SIZES {
        assert_has(&screen(&app, size), &["temp 86°C"]);
    }
    assert_has(
        &screen(&app, (160, 44)),
        &["temp 86°C · peak 99°C in 5 min · limit 100°C · slowed 1.3%"],
    );
    assert_has(
        &screen(&app, (220, 60)),
        &["slowed 1.3% · coretemp Package id"],
    );
}

#[test]
fn a_missing_temperature_says_why() {
    for (temp, word) in [
        (CpuTemp::NoSensor, "no sensor"),
        (CpuTemp::NotReported, "old probe"),
        (CpuTemp::Starting, "reading…"),
    ] {
        let mut app = fleet_with("plain", None, temp);
        for size in SIZES {
            assert_has(&row_of(&screen(&app, size), "plain"), &[word]);
        }
        app.selected = app.hosts.len() - 1;
        app.on_key(Key::Enter);
        assert_has(&screen(&app, (120, 40)), &[&format!("temp {word}")]);
    }
}

#[test]
fn a_virtual_machine_shows_its_hosts_temperature_marked_as_the_hosts() {
    let mut app = fleet_with("guest", Some("workstn1"), CpuTemp::NoSensor);
    for size in SIZES {
        assert_has(&row_of(&screen(&app, size), "guest"), &["86°C host"]);
    }
    app.selected = app.hosts.len() - 1;
    app.on_key(Key::Enter);
    assert_has(&screen(&app, (160, 44)), &["workstn1's"]);
    app.hosts[0].state = LinkState::Asleep;
    assert_has(&screen(&app, (160, 44)), &["temp no sensor"]);
}

#[test]
fn help_and_the_kill_dialog_render_at_the_smallest_size() {
    let mut app = fleet();
    app.on_key(Key::Enter);
    app.on_key(Key::Char('?'));
    assert_has(
        &screen(&app, (80, 24)),
        &["SIGTERM / SIGKILL", "probe on workstn1", "maintenance"],
    );
    app.on_key(Key::Esc);
    app.on_key(Key::Char('K'));
    assert_has(
        &screen(&app, (80, 24)),
        &["Send SIGKILL to PID 1000 on workstn1?", "y send"],
    );
}

#[test]
fn a_small_terminal_gets_one_centred_line() {
    let text = screen(&fleet(), (60, 20));
    assert_has(&text, &["ttop needs at least 80×24 (now 60×20)"]);
}

#[test]
fn no_color_keeps_meters_readable() {
    let theme = Theme::from_env(Some("1"), None);
    let (text, _) = render(&View::new(&fleet(), theme), (160, 44));
    assert_has(&text, &["██", "····", "⣤"]);
}

#[test]
fn clicks_land_on_what_was_drawn() {
    let mut app = fleet();
    let truecolor = Theme::new(Paint::TrueColor);
    let (_, regions) = render(&View::new(&app, truecolor), (160, 44));
    let hosts = regions.hosts.expect("the machine list");
    let row = |i: u16| Position::new(hosts.rows.x + 3, hosts.rows.y + i);
    assert_eq!(regions.target_at(row(2)), Some(Target::Host(2)));
    assert_eq!(regions.target_at(row(6)), None, "below the last machine");
    app.on_key(Key::Enter);
    let (_, regions) = render(&View::new(&app, truecolor), (160, 44));
    let procs = regions.procs.expect("the process table");
    assert_eq!(
        regions.target_at(Position::new(procs.rows.x + 5, procs.rows.y)),
        Some(Target::Proc(0))
    );
    let (cell, i) = regions.strip[1];
    assert_eq!(
        (regions.target_at(Position::new(cell.x, cell.y)), i),
        (Some(Target::Strip(1)), 1)
    );
}

#[test]
fn lists_scroll_only_as_far_as_the_selection_needs() {
    let w = |selected| Window {
        selected,
        rows: 10,
        total: 40,
    };
    assert_eq!(w(5).offset_from(0), 0);
    assert_eq!(w(12).offset_from(0), 3);
    assert_eq!(w(12).offset_from(8), 8, "still on screen: no jump");
    assert_eq!(w(2).offset_from(8), 2);
    let shrunk = Window {
        selected: 3,
        rows: 10,
        total: 5,
    };
    assert_eq!(shrunk.offset_from(20), 0);
    let list = ListArea {
        rows: Rect::new(0, 5, 10, 3),
        offset: 4,
        count: 6,
    };
    let at = |y| {
        Regions {
            hosts: Some(list),
            ..Regions::default()
        }
        .target_at(Position::new(1, y))
    };
    assert_eq!(
        (at(5), at(6), at(7), at(4)),
        (Some(Target::Host(4)), Some(Target::Host(5)), None, None)
    );
}

#[test]
fn narrow_lines_drop_the_least_useful_parts_first() {
    let seg = |p, t: &str| (p, ratatui::text::Span::raw(t.to_string()));
    let segs = || vec![seg(0, "aaaa"), seg(2, "bb"), seg(1, "cc"), seg(3, "dd")];
    let text = |w| {
        fit_segments(segs(), w)
            .iter()
            .map(|s| s.content.to_string())
            .collect::<String>()
    };
    assert_eq!(text(10), "aaaabbccdd");
    assert_eq!(text(8), "aaaabbcc");
    assert_eq!(text(6), "aaaacc");
    assert_eq!(text(2), "aaaa");
}

#[test]
fn thirteen_machines_at_80x24_still_show_the_busiest_processes() {
    let mut app = fleet();
    for i in 0..7 {
        app.hosts
            .push(host(&format!("spare{i}"), LinkState::Asleep));
    }
    let text = screen(&app, (80, 24));
    assert_has(
        &text,
        &["spare6", "busiest processes", "worker0", "worker1"],
    );
}

#[test]
fn a_narrow_strip_names_every_machine_instead_of_counting_them() {
    let mut app = fleet();
    for name in [
        "storage-nas1",
        "storage-nas2",
        "winlapt1",
        "build-box",
        "server",
        "studio01",
        "vm9",
    ] {
        app.hosts.push(host(name, LinkState::Live));
    }
    app.on_key(Key::Enter);
    let (text, regions) = render(&View::new(&app, Theme::new(Paint::TrueColor)), (80, 24));
    assert_has(&text, &["coloured by cpu", "vm9", "studio01", "vmx"]);
    assert_eq!(regions.strip.len(), 13, "all 13 machines, no +N");
    assert!(!text.contains("+"), "{text}");
}
