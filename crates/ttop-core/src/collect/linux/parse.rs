//! Pure parsers for Linux `/proc` and DRM `fdinfo` text. No file access here.

use std::collections::HashMap;

/// Jiffies a CPU (or all CPUs) spent busy and in total, from one `/proc/stat` line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuTicks {
    pub busy: u64,
    pub total: u64,
}

impl CpuTicks {
    /// Busy percent between `prev` and `self`.
    pub fn busy_pct_since(self, prev: CpuTicks) -> f32 {
        let total = self.total.saturating_sub(prev.total);
        if total == 0 {
            return 0.0;
        }
        (self.busy.saturating_sub(prev.busy) as f64 * 100.0 / total as f64) as f32
    }
}

/// The aggregate line first, then one entry per core, from `/proc/stat`.
pub fn proc_stat_cpus(text: &str) -> Vec<CpuTicks> {
    text.lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            let v: Vec<u64> = l
                .split_whitespace()
                .skip(1)
                .filter_map(|x| x.parse().ok())
                .collect();
            // user nice system idle iowait irq softirq steal; guest is inside user.
            let at = |i: usize| v.get(i).copied().unwrap_or(0);
            let idle = at(3) + at(4);
            let total: u64 = (0..8).map(at).sum();
            CpuTicks {
                busy: total - idle,
                total,
            }
        })
        .collect()
}

/// Values in bytes for the `/proc/meminfo` keys asked for.
pub fn meminfo(text: &str) -> HashMap<&str, u64> {
    text.lines()
        .filter_map(|l| {
            let (key, rest) = l.split_once(':')?;
            let kib: u64 = rest.split_whitespace().next()?.parse().ok()?;
            Some((key, kib * 1024))
        })
        .collect()
}

pub fn loadavg(text: &str) -> [f32; 3] {
    let mut it = text.split_whitespace().map(|x| x.parse().unwrap_or(0.0));
    [
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
        it.next().unwrap_or(0.0),
    ]
}

/// `some avg10` from a `/proc/pressure/*` file.
pub fn pressure_some_avg10(text: &str) -> Option<f32> {
    let line = text.lines().find(|l| l.starts_with("some"))?;
    line.split_whitespace()
        .find_map(|f| f.strip_prefix("avg10=")?.parse().ok())
}

/// The fields of `/proc/<pid>/stat` ttop reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PidStat {
    pub comm: String,
    pub state: char,
    pub ppid: u32,
    /// utime + stime, in clock ticks.
    pub ticks: u64,
    /// Start time, clock ticks since boot.
    pub start: u64,
    pub rss_pages: u64,
}

/// Parses `/proc/<pid>/stat`. `comm` may hold spaces and parentheses, so the
/// fields are counted from the last `)`.
pub fn pid_stat(text: &str) -> Option<PidStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text.get(open + 1..close)?.to_string();
    let f: Vec<&str> = text.get(close + 2..)?.split_whitespace().collect();
    let num = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok());
    Some(PidStat {
        comm,
        state: f.first()?.chars().next()?,
        ppid: num(1)? as u32,
        ticks: num(11)? + num(12)?,
        start: num(19)?,
        rss_pages: num(21)?,
    })
}

/// `read_bytes` and `write_bytes` from `/proc/<pid>/io`.
pub fn pid_io(text: &str) -> Option<(u64, u64)> {
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.trim().parse::<u64>().ok())
    };
    Some((field("read_bytes:")?, field("write_bytes:")?))
}

/// NUL-separated arguments from `/proc/<pid>/cmdline`.
pub fn cmdline(raw: &[u8]) -> Vec<String> {
    raw.split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

/// Bytes read and written by whole disks, from `/proc/diskstats`.
pub fn diskstats(text: &str, is_disk: impl Fn(&str) -> bool) -> (u64, u64) {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let name = *f.get(2)?;
            if !is_disk(name) {
                return None;
            }
            let sectors = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            Some((sectors(5) * 512, sectors(9) * 512))
        })
        .fold((0, 0), |(r, w), (a, b)| (r + a, w + b))
}

/// Bytes received and sent by the interfaces `keep` accepts, from `/proc/net/dev`.
pub fn net_dev(text: &str, keep: impl Fn(&str) -> bool) -> (u64, u64) {
    text.lines()
        .skip(2)
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            if !keep(name.trim()) {
                return None;
            }
            let f: Vec<u64> = rest
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            Some((*f.first()?, *f.get(8)?))
        })
        .fold((0, 0), |(r, t), (a, b)| (r + a, t + b))
}

/// One line of `/proc/self/mounts`: mount point and filesystem type.
pub struct MountLine {
    pub path: String,
    pub fs: String,
}

/// Mount points backed by a local block filesystem. Network and FUSE mounts are
/// left out: a `statvfs` on a hung NFS or sshfs mount blocks the probe.
pub fn local_mounts(text: &str) -> Vec<MountLine> {
    const LOCAL: &[&str] = &[
        "ext4", "ext3", "ext2", "xfs", "btrfs", "zfs", "f2fs", "bcachefs", "vfat", "exfat", "ntfs3",
    ];
    let mut seen_devices = Vec::new();
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (device, path, fs) = (*f.first()?, unescape_octal(f.get(1)?), *f.get(2)?);
            if !LOCAL.contains(&fs) || seen_devices.contains(&device) {
                return None;
            }
            seen_devices.push(device);
            Some(MountLine {
                path,
                fs: fs.to_string(),
            })
        })
        .collect()
}

/// `/proc/mounts` writes a space in a path as `\040`.
fn unescape_octal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('\\') {
        out.push_str(&rest[..i]);
        let code = rest
            .get(i + 1..i + 4)
            .and_then(|o| u8::from_str_radix(o, 8).ok());
        match code {
            Some(c) => {
                out.push(c as char);
                rest = &rest[i + 4..];
            }
            None => {
                out.push('\\');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What one DRM client (one open device file) has used, from its `fdinfo`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmClient {
    /// `drm-pdev`: the PCI address of the device.
    pub pdev: String,
    pub client_id: u64,
    /// Cumulative busy nanoseconds per engine (`drm-engine-<name>`).
    pub engine_ns: Vec<(String, u64)>,
    /// Busy and total GPU cycles per engine class (`drm-cycles-*`, xe).
    pub cycles: Vec<(String, u64, u64)>,
    /// Bytes resident in device memory.
    pub vram: u64,
}

/// Parses a DRM `fdinfo`; None when the file is not a DRM client.
pub fn drm_fdinfo(text: &str) -> Option<DrmClient> {
    let mut c = DrmClient::default();
    let mut is_drm = false;
    let mut total_cycles: HashMap<&str, u64> = HashMap::new();
    let mut busy_cycles: Vec<(&str, u64)> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key {
            "drm-driver" => is_drm = true,
            "drm-pdev" => c.pdev = value.to_string(),
            "drm-client-id" => c.client_id = value.parse().unwrap_or(0),
            _ => {}
        }
        if let Some(engine) = key.strip_prefix("drm-engine-") {
            if !engine.starts_with("capacity") {
                c.engine_ns
                    .push((engine.to_string(), leading_number(value)));
            }
        } else if let Some(class) = key.strip_prefix("drm-total-cycles-") {
            total_cycles.insert(class, leading_number(value));
        } else if let Some(class) = key.strip_prefix("drm-cycles-") {
            busy_cycles.push((class, leading_number(value)));
        } else if is_vram_key(key) {
            c.vram += with_unit(value);
        }
    }
    c.cycles = busy_cycles
        .into_iter()
        .map(|(class, busy)| {
            (
                class.to_string(),
                busy,
                total_cycles.get(class).copied().unwrap_or(0),
            )
        })
        .collect();
    is_drm.then_some(c)
}

/// amdgpu writes `drm-memory-vram`; xe and i915 write `drm-resident-vram0` (or `-local0`).
fn is_vram_key(key: &str) -> bool {
    key == "drm-memory-vram"
        || (key.starts_with("drm-resident-") && (key.contains("vram") || key.contains("local")))
}

fn leading_number(s: &str) -> u64 {
    s.split_whitespace()
        .next()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0)
}

/// `123 KiB` and the like, in bytes.
fn with_unit(s: &str) -> u64 {
    let mut it = s.split_whitespace();
    let n: u64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
    match it.next() {
        Some("KiB") => n * 1024,
        Some("MiB") => n * 1024 * 1024,
        Some("GiB") => n * 1024 * 1024 * 1024,
        _ => n,
    }
}

/// User names by uid, from `/etc/passwd` text.
pub fn passwd(text: &str) -> HashMap<u32, String> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(':');
            let name = f.next()?;
            let uid = f.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_lines_and_busy_percent() {
        let a = proc_stat_cpus(
            "cpu  100 0 100 700 100 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\nintr 1\n",
        );
        let b =
            proc_stat_cpus("cpu  200 0 200 1300 300 0 0 0 0 0\ncpu0 50 0 50 350 50 0 0 0 0 0\n");
        assert_eq!(a.len(), 2);
        assert!((b[0].busy_pct_since(a[0]) - 20.0).abs() < 0.01);
        assert_eq!(b[1].busy_pct_since(a[1]), 0.0);
    }

    #[test]
    fn pid_stat_with_spaces_and_parens_in_comm() {
        let s = "123 (tmux: server) (x) S 1 123 123 0 -1 4194560 0 0 0 0 7 3 0 0 20 0 1 0 555 1000 42 0";
        let p = pid_stat(s).unwrap();
        assert_eq!(p.comm, "tmux: server) (x");
        assert_eq!(
            (p.state, p.ppid, p.ticks, p.start, p.rss_pages),
            ('S', 1, 10, 555, 42)
        );
    }

    #[test]
    fn meminfo_in_bytes() {
        let m = meminfo("MemTotal:       16 kB\nMemAvailable:    4 kB\n");
        assert_eq!(m["MemTotal"], 16384);
        assert_eq!(m["MemAvailable"], 4096);
    }

    #[test]
    fn pressure_and_load() {
        assert_eq!(
            pressure_some_avg10("some avg10=14.47 avg60=9.35 avg300=3.85 total=1\n"),
            Some(14.47)
        );
        assert_eq!(loadavg("0.50 1.00 2.25 1/100 99"), [0.5, 1.0, 2.25]);
    }

    #[test]
    fn diskstats_whole_disks_only() {
        let t = " 259 0 nvme0n1 1 0 10 0 2 0 20 0\n 259 1 nvme0n1p1 1 0 99 0 2 0 99 0\n";
        assert_eq!(diskstats(t, |n| n == "nvme0n1"), (5120, 10240));
    }

    #[test]
    fn net_dev_skips_filtered() {
        let t = "h1\nh2\n  lo: 5 0 0 0 0 0 0 0 5 0 0 0 0 0 0 0\n eth0: 100 1 0 0 0 0 0 0 200 1 0 0 0 0 0 0\n";
        assert_eq!(net_dev(t, |n| n != "lo"), (100, 200));
    }

    #[test]
    fn mounts_local_deduplicated_and_unescaped() {
        let t = "/dev/sda1 / ext4 rw 0 0\nproc /proc proc rw 0 0\n/dev/sda1 /nix/store ext4 ro 0 0\n/dev/sdb1 /mnt/my\\040disk btrfs rw 0 0\nsrv:/x /net nfs4 rw 0 0\n";
        let m = local_mounts(t);
        assert_eq!(
            m.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(),
            ["/", "/mnt/my disk"]
        );
    }

    #[test]
    fn amdgpu_fdinfo() {
        let t = "pos:\t0\ndrm-driver:\tamdgpu\ndrm-pdev:\t0000:0d:00.0\ndrm-client-id:\t12\ndrm-memory-vram:\t2048 KiB\ndrm-engine-gfx:\t5000 ns\ndrm-engine-compute:\t100 ns\n";
        let c = drm_fdinfo(t).unwrap();
        assert_eq!(
            (c.pdev.as_str(), c.client_id, c.vram),
            ("0000:0d:00.0", 12, 2048 * 1024)
        );
        assert_eq!(
            c.engine_ns,
            vec![("gfx".to_string(), 5000), ("compute".to_string(), 100)]
        );
    }

    #[test]
    fn xe_fdinfo_cycles_and_resident_vram() {
        let t = "drm-driver:\txe\ndrm-pdev:\t0000:06:00.0\ndrm-client-id:\t3\ndrm-resident-vram0:\t1 MiB\ndrm-total-vram0:\t9 MiB\ndrm-cycles-rcs:\t50\ndrm-total-cycles-rcs:\t1000\ndrm-engine-capacity-ccs:\t4\n";
        let c = drm_fdinfo(t).unwrap();
        assert_eq!(c.vram, 1024 * 1024);
        assert_eq!(c.cycles, vec![("rcs".to_string(), 50, 1000)]);
        assert!(c.engine_ns.is_empty());
    }

    #[test]
    fn non_drm_fdinfo_is_none() {
        assert_eq!(drm_fdinfo("pos:\t0\nflags:\t02\n"), None);
    }

    #[test]
    fn passwd_names() {
        assert_eq!(
            passwd("root:x:0:0::/root:/bin/sh\nalice:x:990:990::/h:/bin/sh\n")[&990],
            "alice"
        );
    }
}
