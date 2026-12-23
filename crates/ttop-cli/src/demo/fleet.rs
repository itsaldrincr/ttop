//! The made-up fleet: what each machine is, and the kinds of process it runs.
//! Names, users, arguments and paths are invented; nothing here names a real machine.

use ttop_core::model::GpuVendor;

/// How a machine answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Live,
    /// Asleep: listed with its last reading, never sampled.
    Asleep,
    /// Answers, but has no `ttop` installed.
    NoTtop,
}

/// One kind of process a machine runs.
#[derive(Clone, Copy, Debug)]
pub struct Kind {
    pub name: &'static str,
    pub user: &'static str,
    /// Whole command lines; each new process takes one.
    pub commands: &'static [&'static str],
    /// Resting and peak CPU, percent of one core.
    pub cpu: (f32, f32),
    pub rss_mb: f32,
    /// Disk traffic at rest, MB/s.
    pub io_mbs: f32,
    /// Seconds a process of this kind lives, shortest and longest; daemons ignore it.
    pub life_s: (f32, f32),
    /// Runs on the machine's first GPU.
    pub gpu: bool,
}

#[derive(Debug)]
pub struct MountSpec {
    pub path: &'static str,
    pub fs: &'static str,
    pub gib: u64,
    pub used_pct: f32,
}

#[derive(Debug)]
pub struct GpuSpec {
    pub name: &'static str,
    pub vendor: GpuVendor,
    /// None for memory shared with the CPU.
    pub vram_gib: Option<u64>,
    /// Resting busy percent.
    pub busy: f32,
    /// Idle and flat-out watts.
    pub watts: (f32, f32),
    /// Idle and flat-out degrees Celsius.
    pub temp_c: (f32, f32),
    /// Runtime-suspended: listed, never read.
    pub asleep: bool,
}

#[derive(Debug)]
pub struct Profile {
    pub name: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub plan: Plan,
    pub cores: u16,
    /// Idle and flat-out degrees Celsius; None for a CPU without a sensor.
    pub cpu_temp_c: Option<(f32, f32)>,
    pub mem_gib: u64,
    pub swap_gib: u64,
    /// Resting memory use, percent.
    pub mem_pct: f32,
    pub mounts: &'static [MountSpec],
    pub gpus: &'static [GpuSpec],
    /// Always running.
    pub daemons: &'static [Kind],
    /// Come and go.
    pub jobs: &'static [Kind],
    /// Jobs running at once: resting count and the most.
    pub job_count: (f32, f32),
    /// Network and disk traffic at rest, MB/s.
    pub net_mbs: f32,
    pub disk_mbs: f32,
    pub uptime_h: u64,
}

const DAY: (f32, f32) = (86_400.0, 86_400.0);

/// The same kind of process, run by another user.
const fn by(user: &'static str, kind: Kind) -> Kind {
    Kind { user, ..kind }
}

const fn daemon(name: &'static str, commands: &'static [&'static str]) -> Kind {
    Kind {
        name,
        user: "root",
        commands,
        cpu: (0.3, 4.0),
        rss_mb: 24.0,
        io_mbs: 0.01,
        life_s: DAY,
        gpu: false,
    }
}

const LINUX_BASE: [Kind; 5] = [
    daemon("systemd", &["systemd --system --deserialize 31"]),
    daemon("systemd-journal", &["systemd-journald"]),
    daemon("sshd", &["sshd: listener 0 of 10-100 startups"]),
    daemon("cron", &["cron -f"]),
    daemon("chronyd", &["chronyd -F 1"]),
];

const RUSTC: Kind = Kind {
    name: "rustc",
    user: "build",
    commands: &[
        "rustc --crate-name serde_json --edition=2021 src/lib.rs --crate-type lib -C opt-level=3",
        "rustc --crate-name tokio --edition=2021 src/lib.rs --crate-type lib -C opt-level=3",
        "rustc --crate-name syn --edition=2021 src/lib.rs --crate-type lib -C debuginfo=0",
        "rustc --crate-name regex_automata --edition=2021 src/lib.rs -C opt-level=3",
        "rustc --crate-name hyper --edition=2021 src/lib.rs --crate-type lib -C opt-level=3",
        "rustc --crate-name image --edition=2021 src/lib.rs --crate-type lib -C opt-level=3",
        "rustc --crate-name tiler --edition=2021 src/main.rs --crate-type bin -C lto=thin",
    ],
    cpu: (140.0, 390.0),
    rss_mb: 420.0,
    io_mbs: 3.0,
    life_s: (6.0, 40.0),
    gpu: false,
};

const CC1PLUS: Kind = Kind {
    name: "cc1plus",
    user: "build",
    commands: &[
        "cc1plus -quiet -O2 -std=c++20 src/codec/encoder.cpp -o encoder.o",
        "cc1plus -quiet -O2 -std=c++20 src/net/session.cpp -o session.o",
        "cc1plus -quiet -O2 -std=c++20 src/render/raster.cpp -o raster.o",
    ],
    cpu: (90.0, 100.0),
    rss_mb: 310.0,
    io_mbs: 1.0,
    life_s: (4.0, 20.0),
    gpu: false,
};

const LINKER: Kind = Kind {
    name: "ld.lld",
    user: "build",
    commands: &["ld.lld --gc-sections -O1 -o tiler main.o libtiler.a"],
    cpu: (100.0, 260.0),
    rss_mb: 1900.0,
    io_mbs: 60.0,
    life_s: (5.0, 15.0),
    gpu: false,
};

const POSTGRES: Kind = Kind {
    name: "postgres",
    user: "postgres",
    commands: &[
        "postgres: checkpointer",
        "postgres: walwriter",
        "postgres: app orders [local] idle",
        "postgres: app orders [local] SELECT",
    ],
    cpu: (1.0, 35.0),
    rss_mb: 180.0,
    io_mbs: 2.0,
    life_s: DAY,
    gpu: false,
};

const NGINX: Kind = Kind {
    name: "nginx",
    user: "www-data",
    commands: &["nginx: worker process"],
    cpu: (0.5, 18.0),
    rss_mb: 14.0,
    io_mbs: 0.2,
    life_s: DAY,
    gpu: false,
};

const fn job(name: &'static str, commands: &'static [&'static str]) -> Kind {
    Kind {
        name,
        user: "root",
        commands,
        cpu: (20.0, 95.0),
        rss_mb: 120.0,
        io_mbs: 1.0,
        life_s: (8.0, 60.0),
        gpu: false,
    }
}

const TRAIN: Kind = Kind {
    name: "python3",
    user: "alice",
    commands: &["python3 train.py --model vit-b16 --epochs 40 --batch-size 128 --amp"],
    cpu: (120.0, 240.0),
    rss_mb: 9200.0,
    io_mbs: 45.0,
    life_s: (600.0, 2400.0),
    gpu: true,
};

/// A training run's data-loader worker: a fork with the same command line.
const DATALOADER: Kind = Kind {
    cpu: (40.0, 95.0),
    rss_mb: 2600.0,
    io_mbs: 25.0,
    gpu: false,
    ..TRAIN
};

/// People, whose long-running processes started hours ago rather than at boot.
pub const PEOPLE: [&str; 3] = ["alice", "bob", "carol"];

const FFMPEG_QSV: Kind = Kind {
    name: "ffmpeg",
    user: "bob",
    commands: &[
        "ffmpeg -hide_banner -i talk-day2.mkv -c:v hevc_qsv -b:v 6M -c:a copy talk-day2.mp4",
        "ffmpeg -hide_banner -i drone-0412.mov -c:v av1_qsv -preset slow drone-0412.mkv",
    ],
    cpu: (60.0, 140.0),
    rss_mb: 640.0,
    io_mbs: 18.0,
    life_s: (40.0, 160.0),
    gpu: true,
};

const BLENDER: Kind = Kind {
    name: "blender",
    user: "bob",
    commands: &["blender -b courtyard.blend -E CYCLES -a -- --cycles-device HIP"],
    cpu: (300.0, 1200.0),
    rss_mb: 5400.0,
    io_mbs: 2.0,
    life_s: (90.0, 300.0),
    gpu: false,
};

const DESKTOP: [Kind; 3] = [
    Kind {
        cpu: (2.0, 30.0),
        rss_mb: 380.0,
        ..daemon("gnome-shell", &["gnome-shell"])
    },
    Kind {
        cpu: (1.0, 12.0),
        rss_mb: 90.0,
        ..daemon("Xwayland", &["Xwayland :0 -rootless -noreset"])
    },
    Kind {
        cpu: (0.5, 6.0),
        rss_mb: 30.0,
        ..daemon("pipewire", &["pipewire"])
    },
];

const FIREFOX: Kind = Kind {
    name: "firefox",
    user: "alice",
    commands: &["firefox --new-window"],
    cpu: (3.0, 45.0),
    rss_mb: 1400.0,
    io_mbs: 0.3,
    life_s: DAY,
    gpu: false,
};

const IDLE: Profile = Profile {
    name: "",
    os: "linux",
    arch: "x86_64",
    plan: Plan::Live,
    cores: 4,
    cpu_temp_c: Some((38.0, 82.0)),
    mem_gib: 8,
    swap_gib: 2,
    mem_pct: 30.0,
    mounts: &[MountSpec {
        path: "/",
        fs: "ext4",
        gib: 238,
        used_pct: 40.0,
    }],
    gpus: &[],
    daemons: &LINUX_BASE,
    jobs: &[],
    job_count: (0.0, 0.0),
    net_mbs: 0.2,
    disk_mbs: 0.3,
    uptime_h: 300,
};

const FORGE: Profile = Profile {
    name: "forge",
    cores: 32,
    mem_gib: 64,
    swap_gib: 8,
    mem_pct: 58.0,
    mounts: &[
        MountSpec {
            path: "/",
            fs: "ext4",
            gib: 1863,
            used_pct: 61.0,
        },
        MountSpec {
            path: "/data",
            fs: "xfs",
            gib: 3726,
            used_pct: 74.0,
        },
    ],
    gpus: &[GpuSpec {
        name: "NVIDIA GeForce RTX 4090",
        vendor: GpuVendor::Nvidia,
        vram_gib: Some(24),
        busy: 90.0,
        watts: (28.0, 440.0),
        temp_c: (36.0, 78.0),
        asleep: false,
    }],
    daemons: &[
        LINUX_BASE[0],
        LINUX_BASE[1],
        LINUX_BASE[2],
        LINUX_BASE[3],
        DESKTOP[0],
        DESKTOP[1],
        FIREFOX,
        Kind {
            cpu: (1.0, 60.0),
            rss_mb: 2100.0,
            user: "alice",
            ..daemon("rust-analyzer", &["rust-analyzer"])
        },
        Kind {
            cpu: (0.5, 8.0),
            rss_mb: 160.0,
            user: "alice",
            ..daemon(
                "python3",
                &["python3 -m tensorboard.main --logdir runs --port 6006"],
            )
        },
        Kind {
            cpu: (1.0, 20.0),
            rss_mb: 300.0,
            ..daemon(
                "nvidia-persiste",
                &["nvidia-persistenced --user nvidia-persistenced"],
            )
        },
        TRAIN,
        DATALOADER,
        DATALOADER,
    ],
    jobs: &[
        by("alice", RUSTC),
        Kind {
            user: "alice",
            ..job(
                "cargo",
                &[
                    "cargo build --release -p tiler",
                    "cargo clippy --workspace --all-targets",
                    "cargo test -p tiler-core",
                ],
            )
        },
    ],
    job_count: (1.0, 4.0),
    net_mbs: 6.0,
    disk_mbs: 40.0,
    uptime_h: 190,
    ..IDLE
};

const ATELIER: Profile = Profile {
    name: "atelier",
    cores: 16,
    mem_gib: 32,
    swap_gib: 8,
    mem_pct: 46.0,
    mounts: &[
        MountSpec {
            path: "/",
            fs: "btrfs",
            gib: 931,
            used_pct: 52.0,
        },
        MountSpec {
            path: "/scratch",
            fs: "ext4",
            gib: 1863,
            used_pct: 33.0,
        },
    ],
    gpus: &[
        GpuSpec {
            name: "Intel Arc A770",
            vendor: GpuVendor::Intel,
            vram_gib: Some(16),
            busy: 55.0,
            watts: (34.0, 225.0),
            temp_c: (41.0, 72.0),
            asleep: false,
        },
        GpuSpec {
            name: "AMD Radeon RX 7800 XT",
            vendor: GpuVendor::Amd,
            vram_gib: Some(16),
            busy: 14.0,
            watts: (16.0, 263.0),
            temp_c: (35.0, 70.0),
            asleep: false,
        },
    ],
    daemons: &[
        LINUX_BASE[0],
        LINUX_BASE[1],
        LINUX_BASE[2],
        LINUX_BASE[4],
        DESKTOP[0],
        DESKTOP[1],
        DESKTOP[2],
        by("bob", FIREFOX),
        Kind {
            cpu: (1.0, 25.0),
            rss_mb: 700.0,
            user: "bob",
            ..daemon(
                "code",
                &["code --type=renderer --enable-features=WaylandWindowDecorations"],
            )
        },
        Kind {
            cpu: (1.0, 30.0),
            rss_mb: 1300.0,
            user: "bob",
            ..daemon("rust-analyzer", &["rust-analyzer"])
        },
    ],
    jobs: &[
        FFMPEG_QSV,
        BLENDER,
        Kind {
            user: "bob",
            ..job("python3", &["python3 make_proxies.py --size 1280 footage"])
        },
    ],
    job_count: (2.0, 4.0),
    net_mbs: 3.0,
    disk_mbs: 60.0,
    uptime_h: 52,
    ..IDLE
};

const MILL: Profile = Profile {
    name: "mill",
    cpu_temp_c: Some((46.0, 104.0)),
    cores: 64,
    mem_gib: 128,
    swap_gib: 0,
    mem_pct: 44.0,
    mounts: &[
        MountSpec {
            path: "/",
            fs: "ext4",
            gib: 465,
            used_pct: 37.0,
        },
        MountSpec {
            path: "/build",
            fs: "xfs",
            gib: 3726,
            used_pct: 68.0,
        },
    ],
    daemons: &[
        LINUX_BASE[0],
        LINUX_BASE[1],
        LINUX_BASE[2],
        LINUX_BASE[3],
        LINUX_BASE[4],
        Kind {
            cpu: (0.5, 6.0),
            rss_mb: 60.0,
            user: "ci",
            ..daemon("ci-runner", &["ci-runner run --working-directory builds"])
        },
        Kind {
            cpu: (1.0, 40.0),
            rss_mb: 900.0,
            user: "build",
            ..daemon("sccache", &["sccache --start-server"])
        },
        Kind {
            cpu: (0.5, 10.0),
            rss_mb: 120.0,
            ..daemon("containerd", &["containerd"])
        },
    ],
    jobs: &[
        RUSTC,
        RUSTC,
        RUSTC,
        CC1PLUS,
        CC1PLUS,
        LINKER,
        Kind {
            user: "build",
            cpu: (1.0, 6.0),
            ..job(
                "cargo",
                &[
                    "cargo build --release --workspace --locked",
                    "cargo test --workspace --no-run",
                ],
            )
        },
        Kind {
            user: "build",
            cpu: (0.5, 3.0),
            ..job("make", &["make -j64 all"])
        },
    ],
    job_count: (26.0, 64.0),
    net_mbs: 25.0,
    disk_mbs: 120.0,
    uptime_h: 610,
    ..IDLE
};

const LARK: Profile = Profile {
    name: "lark",
    os: "macos",
    arch: "aarch64",
    cores: 12,
    mem_gib: 36,
    swap_gib: 2,
    mem_pct: 71.0,
    mounts: &[MountSpec {
        path: "/",
        fs: "apfs",
        gib: 994,
        used_pct: 56.0,
    }],
    gpus: &[GpuSpec {
        name: "Apple M3 Pro",
        vendor: GpuVendor::Apple,
        vram_gib: None,
        busy: 8.0,
        watts: (0.2, 16.0),
        temp_c: (38.0, 66.0),
        asleep: false,
    }],
    daemons: &[
        Kind {
            cpu: (2.0, 14.0),
            ..daemon("kernel_task", &["kernel_task"])
        },
        daemon("launchd", &["launchd"]),
        Kind {
            cpu: (2.0, 25.0),
            rss_mb: 210.0,
            user: "_windowserver",
            ..daemon("WindowServer", &["WindowServer -daemon"])
        },
        Kind {
            cpu: (0.2, 30.0),
            rss_mb: 140.0,
            ..daemon("mds_stores", &["mds_stores"])
        },
        Kind {
            user: "alice",
            ..daemon("Finder", &["Finder"])
        },
        Kind {
            user: "alice",
            cpu: (0.5, 6.0),
            rss_mb: 80.0,
            ..daemon("Terminal", &["Terminal"])
        },
        by("alice", FIREFOX),
        Kind {
            cpu: (1.0, 35.0),
            rss_mb: 900.0,
            user: "alice",
            ..daemon(
                "Code Helper (Re",
                &["Code Helper (Renderer) --type=renderer"],
            )
        },
    ],
    jobs: &[
        Kind {
            user: "alice",
            ..job(
                "cargo",
                &["cargo test -p notes-sync", "cargo run --example sync"],
            )
        },
        by("alice", RUSTC),
        Kind {
            user: "alice",
            ..job("node", &["node vite --port 5173", "node eslint src --fix"])
        },
    ],
    job_count: (1.0, 3.0),
    net_mbs: 0.8,
    disk_mbs: 4.0,
    uptime_h: 75,
    ..IDLE
};

const WREN: Profile = Profile {
    name: "wren",
    cores: 8,
    mem_gib: 16,
    swap_gib: 4,
    mem_pct: 52.0,
    mounts: &[MountSpec {
        path: "/",
        fs: "ext4",
        gib: 476,
        used_pct: 68.0,
    }],
    gpus: &[
        GpuSpec {
            name: "Intel Iris Xe Graphics",
            vendor: GpuVendor::Intel,
            vram_gib: None,
            busy: 6.0,
            watts: (0.8, 14.0),
            temp_c: (40.0, 66.0),
            asleep: false,
        },
        GpuSpec {
            name: "NVIDIA GeForce MX450",
            vendor: GpuVendor::Nvidia,
            vram_gib: Some(2),
            busy: 0.0,
            watts: (0.0, 25.0),
            temp_c: (0.0, 0.0),
            asleep: true,
        },
    ],
    daemons: &[
        LINUX_BASE[0],
        LINUX_BASE[1],
        LINUX_BASE[3],
        DESKTOP[0],
        DESKTOP[1],
        DESKTOP[2],
        by("carol", FIREFOX),
        Kind {
            cpu: (0.5, 8.0),
            rss_mb: 50.0,
            ..daemon("NetworkManager", &["NetworkManager --no-daemon"])
        },
    ],
    jobs: &[Kind {
        user: "carol",
        ..job(
            "python3",
            &["python3 -m pytest -q tests", "python3 -m http.server 8000"],
        )
    }],
    job_count: (0.5, 2.0),
    net_mbs: 1.5,
    disk_mbs: 1.0,
    uptime_h: 9,
    ..IDLE
};

const CELLAR: Profile = Profile {
    name: "cellar",
    cores: 4,
    mem_gib: 16,
    swap_gib: 4,
    mem_pct: 63.0,
    mounts: &[
        MountSpec {
            path: "/",
            fs: "ext4",
            gib: 58,
            used_pct: 41.0,
        },
        MountSpec {
            path: "/tank",
            fs: "zfs",
            gib: 21_800,
            used_pct: 81.0,
        },
    ],
    daemons: &[
        LINUX_BASE[0],
        LINUX_BASE[1],
        LINUX_BASE[2],
        LINUX_BASE[3],
        Kind {
            cpu: (0.5, 25.0),
            rss_mb: 70.0,
            ..daemon("smbd", &["smbd --foreground --no-process-group"])
        },
        Kind {
            cpu: (0.5, 30.0),
            rss_mb: 0.0,
            io_mbs: 20.0,
            ..daemon("txg_sync", &["txg_sync"])
        },
        POSTGRES,
        POSTGRES,
        NGINX,
        NGINX,
    ],
    jobs: &[
        Kind {
            cpu: (15.0, 60.0),
            io_mbs: 35.0,
            ..job(
                "rsync",
                &[
                    "rsync --server -logDtpre.iLsfxCIvu . photos/2025",
                    "rsync --server -vlogDtpr . music",
                ],
            )
        },
        Kind {
            cpu: (30.0, 90.0),
            io_mbs: 20.0,
            life_s: (60.0, 240.0),
            ..job("restic", &["restic backup --tag nightly photos documents"])
        },
        Kind {
            user: "www-data",
            cpu: (60.0, 180.0),
            ..job(
                "ffmpeg",
                &["ffmpeg -i holiday.mov -vf scale=320:-1 -frames:v 1 thumb.jpg"],
            )
        },
    ],
    job_count: (1.0, 3.0),
    net_mbs: 18.0,
    disk_mbs: 45.0,
    uptime_h: 2100,
    ..IDLE
};

const SPROUT: Profile = Profile {
    name: "sprout",
    cpu_temp_c: None,
    arch: "aarch64",
    cores: 4,
    mem_gib: 8,
    swap_gib: 0,
    mem_pct: 34.0,
    mounts: &[MountSpec {
        path: "/",
        fs: "ext4",
        gib: 117,
        used_pct: 38.0,
    }],
    daemons: &[
        LINUX_BASE[0],
        LINUX_BASE[1],
        LINUX_BASE[2],
        LINUX_BASE[4],
        Kind {
            cpu: (0.5, 5.0),
            rss_mb: 12.0,
            user: "mosquitto",
            ..daemon("mosquitto", &["mosquitto -c mosquitto.conf"])
        },
        Kind {
            cpu: (1.0, 15.0),
            rss_mb: 160.0,
            user: "pi",
            ..daemon("node", &["node zigbee2mqtt"])
        },
        Kind {
            cpu: (0.5, 9.0),
            rss_mb: 90.0,
            user: "telegraf",
            ..daemon("telegraf", &["telegraf --config telegraf.conf"])
        },
    ],
    jobs: &[Kind {
        user: "pi",
        cpu: (4.0, 40.0),
        ..job(
            "python3",
            &[
                "python3 sensors.py --interval 5",
                "python3 snapshot.py --camera porch",
            ],
        )
    }],
    job_count: (1.0, 2.0),
    net_mbs: 0.3,
    disk_mbs: 0.2,
    uptime_h: 1400,
    ..IDLE
};

/// The demo fleet, in overview order.
pub static FLEET: [Profile; 9] = [
    FORGE,
    ATELIER,
    MILL,
    LARK,
    WREN,
    CELLAR,
    SPROUT,
    Profile {
        name: "dormouse",
        plan: Plan::Asleep,
        ..IDLE
    },
    Profile {
        name: "kiosk",
        plan: Plan::NoTtop,
        ..IDLE
    },
];
