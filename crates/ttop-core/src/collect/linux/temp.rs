//! The CPU's temperature: hwmon on a real machine, Windows' thermal zone under WSL.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::gpu::{class_entries, read_num, read_trim};
use super::windows::Zone;
use crate::collect::window::{TempPoint, TempWindow};
use crate::model::{CpuTemp, TempReading};

/// hwmon drivers that read a CPU, best first, and the label of the whole-package value.
const DRIVERS: [(&str, &str); 5] = [
    ("coretemp", "Package id"),
    ("k10temp", "Tctl"),
    ("zenpower", "Tctl"),
    ("cpu_thermal", ""),
    ("soc_thermal", ""),
];

/// Makers' published limits, for CPUs whose sensor states none.
const PUBLISHED_C: [(&str, f32); 3] = [
    ("Ryzen 5 5600 ", 90.0),
    ("RYZEN AI MAX+ 395", 100.0),
    ("i5-8350U", 100.0),
];

const THROTTLED_MS: &str =
    "devices/system/cpu/cpu0/thermal_throttle/package_throttle_total_time_ms";

/// An hwmon device's package values, highest wins.
#[derive(Debug, PartialEq)]
struct Hwmon {
    name: String,
    inputs: Vec<PathBuf>,
    limit_c: Option<f32>,
}

enum Source {
    Hwmon(Hwmon),
    Windows(Zone),
    Absent,
}

/// One value from a source, or why there is none.
enum Read {
    Celsius(f32),
    Starting,
    Failed,
}

pub struct CpuSensor {
    source: Source,
    limit_c: Option<f32>,
    throttled: PathBuf,
    window: TempWindow,
    since: Instant,
}

impl CpuSensor {
    pub fn discover(sys: &Path, cpuinfo: &str) -> Self {
        let source = find_hwmon(sys)
            .map(Source::Hwmon)
            .or_else(|| Zone::start().map(Source::Windows))
            .unwrap_or(Source::Absent);
        let stated = match &source {
            Source::Hwmon(h) => h.limit_c,
            _ => None,
        };
        CpuSensor {
            source,
            limit_c: stated.or_else(|| published_limit(cpuinfo)),
            throttled: sys.join(THROTTLED_MS),
            window: TempWindow::default(),
            since: Instant::now(),
        }
    }

    pub fn sample(&mut self) -> CpuTemp {
        let (read, sensor) = match &self.source {
            Source::Hwmon(h) => (h.read(), h.name.as_str()),
            Source::Windows(z) => (z.read(), "Windows thermal zone"),
            Source::Absent => (Read::Failed, ""),
        };
        let temp_c = match read {
            Read::Celsius(c) => c,
            Read::Starting => return CpuTemp::Starting,
            Read::Failed => return CpuTemp::NoSensor,
        };
        let throttled_ms = read_num(&self.throttled);
        self.window.push(TempPoint {
            at_s: self.since.elapsed().as_secs_f64(),
            temp_c,
            throttled_ms,
        });
        let recent = self.window.recent();
        CpuTemp::Read(TempReading {
            temp_c,
            peak_c: recent.peak_c,
            window_s: recent.window_s,
            limit_c: self.limit_c,
            throttled_pct: recent.throttled_pct,
            throttled_ms,
            sensor: sensor.into(),
            from: None,
        })
    }
}

impl Hwmon {
    fn read(&self) -> Read {
        let hottest = self
            .inputs
            .iter()
            .filter_map(|p| celsius(p))
            .reduce(f32::max);
        hottest.map_or(Read::Failed, Read::Celsius)
    }
}

impl From<Option<f32>> for Read {
    fn from(value: Option<f32>) -> Self {
        value.map_or(Read::Failed, Read::Celsius)
    }
}

impl Zone {
    fn read(&self) -> Read {
        if self.is_starting() {
            return Read::Starting;
        }
        self.celsius().into()
    }
}

fn celsius(path: &Path) -> Option<f32> {
    read_num(path).map(|milli| milli as f32 / 1000.0)
}

fn find_hwmon(sys: &Path) -> Option<Hwmon> {
    let devices: Vec<(PathBuf, String)> =
        class_entries(&sys.join("class/hwmon").to_string_lossy(), "hwmon")
            .into_iter()
            .map(|dir| {
                let name = read_trim(&dir.join("name"));
                (dir, name)
            })
            .collect();
    DRIVERS.iter().find_map(|(driver, label)| {
        let inputs: Vec<PathBuf> = devices
            .iter()
            .filter(|(_, name)| name == driver)
            .flat_map(|(dir, _)| package_inputs(dir, label))
            .collect();
        (!inputs.is_empty()).then(|| Hwmon {
            name: format!("{driver} {label}").trim_end().to_string(),
            limit_c: inputs
                .iter()
                .filter_map(|i| stated_limit(i))
                .reduce(f32::min),
            inputs,
        })
    })
}

/// The inputs labelled as the whole package, else every input the device has.
fn package_inputs(dir: &Path, label: &str) -> Vec<PathBuf> {
    let all: Vec<PathBuf> = (1..=32)
        .map(|i| dir.join(format!("temp{i}_input")))
        .filter(|p| p.exists())
        .collect();
    let labelled: Vec<PathBuf> = all
        .iter()
        .filter(|p| !label.is_empty() && read_trim(&beside(p, "label")).starts_with(label))
        .cloned()
        .collect();
    if labelled.is_empty() {
        all
    } else {
        labelled
    }
}

/// `temp1_input` to `temp1_<part>`.
fn beside(input: &Path, part: &str) -> PathBuf {
    let name = input.file_name().unwrap_or_default().to_string_lossy();
    input.with_file_name(name.replace("_input", &format!("_{part}")))
}

/// Where the kernel starts slowing the chip, else the sensor's critical value.
fn stated_limit(input: &Path) -> Option<f32> {
    let zone = input.parent()?.join("device");
    let slows_at = (0..16)
        .map(|i| zone.join(format!("trip_point_{i}_type")))
        .filter(|p| read_trim(p) == "passive")
        .filter_map(|p| {
            let name = p.file_name()?.to_string_lossy().replace("_type", "_temp");
            celsius(&p.with_file_name(name))
        })
        .reduce(f32::max);
    slows_at.or_else(|| celsius(&beside(input, "crit")))
}

fn published_limit(cpuinfo: &str) -> Option<f32> {
    let model = cpuinfo.lines().find(|l| l.starts_with("model name"))?;
    PUBLISHED_C
        .iter()
        .find(|(name, _)| model.contains(name))
        .map(|(_, limit)| *limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A made-up `/sys` holding `files`, removed when dropped.
    struct Sys(PathBuf);

    impl Sys {
        fn with(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("ttop-{name}-{}", std::process::id()));
            for (path, text) in files {
                let path = root.join(path);
                fs::create_dir_all(path.parent().expect("a parent")).expect("a directory");
                fs::write(path, text).expect("a file");
            }
            Sys(root)
        }

        fn sample(&self, cpuinfo: &str) -> CpuTemp {
            CpuSensor::discover(&self.0, cpuinfo).sample()
        }
    }

    impl Drop for Sys {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn reading(t: CpuTemp) -> TempReading {
        match t {
            CpuTemp::Read(r) => r,
            other => panic!("no reading: {other:?}"),
        }
    }

    #[test]
    fn the_intel_package_wins_over_the_board_and_single_cores() {
        let sys = Sys::with(
            "intel",
            &[
                ("class/hwmon/hwmon0/name", "acpitz\n"),
                ("class/hwmon/hwmon0/temp1_input", "27800\n"),
                ("class/hwmon/hwmon4/name", "coretemp\n"),
                ("class/hwmon/hwmon4/temp1_input", "86000\n"),
                ("class/hwmon/hwmon4/temp1_label", "Package id 0\n"),
                ("class/hwmon/hwmon4/temp1_crit", "100000\n"),
                ("class/hwmon/hwmon4/temp2_input", "91000\n"),
                ("class/hwmon/hwmon4/temp2_label", "Core 0\n"),
                (THROTTLED_MS, "870000\n"),
            ],
        );
        let r = reading(sys.sample(""));
        assert_eq!((r.temp_c, r.peak_c, r.limit_c), (86.0, 86.0, Some(100.0)));
        assert_eq!(
            (r.sensor.as_str(), r.throttled_ms),
            ("coretemp Package id", Some(870_000))
        );
        assert_eq!(r.throttled_pct, None);
    }

    #[test]
    fn amd_reads_tctl_and_takes_the_makers_limit() {
        let sys = Sys::with(
            "amd",
            &[
                ("class/hwmon/hwmon2/name", "k10temp\n"),
                ("class/hwmon/hwmon2/temp1_input", "66875\n"),
                ("class/hwmon/hwmon2/temp1_label", "Tctl\n"),
                ("class/hwmon/hwmon2/temp3_input", "70000\n"),
                ("class/hwmon/hwmon2/temp3_label", "Tccd1\n"),
            ],
        );
        let named = |m: &str| format!("processor\t: 0\nmodel name\t: {m}\n");
        let r = reading(sys.sample(&named("AMD Ryzen 5 5600 6-Core Processor")));
        assert_eq!((r.temp_c, r.limit_c), (66.875, Some(90.0)));
        assert_eq!(r.throttled_ms, None);
        let other = reading(sys.sample(&named("AMD Ryzen 5 5600HS with Radeon Graphics")));
        assert_eq!(
            other.limit_c, None,
            "a different chip's limit is not borrowed"
        );
    }

    #[test]
    fn an_arm_board_is_limited_where_the_kernel_starts_slowing_it() {
        let sys = Sys::with(
            "arm",
            &[
                ("class/hwmon/hwmon0/name", "soc_thermal\n"),
                ("class/hwmon/hwmon0/temp1_input", "52692\n"),
                ("class/hwmon/hwmon0/temp1_crit", "115000\n"),
                ("class/hwmon/hwmon0/device/trip_point_0_type", "passive\n"),
                ("class/hwmon/hwmon0/device/trip_point_0_temp", "75000\n"),
                ("class/hwmon/hwmon0/device/trip_point_1_type", "passive\n"),
                ("class/hwmon/hwmon0/device/trip_point_1_temp", "85000\n"),
                ("class/hwmon/hwmon0/device/trip_point_2_type", "critical\n"),
                ("class/hwmon/hwmon0/device/trip_point_2_temp", "115000\n"),
            ],
        );
        assert_eq!(reading(sys.sample("")).limit_c, Some(85.0));
    }

    #[test]
    fn a_board_sensor_alone_is_no_cpu_sensor() {
        let sys = Sys::with(
            "board",
            &[
                ("class/hwmon/hwmon0/name", "acpitz\n"),
                ("class/hwmon/hwmon0/temp1_input", "27800\n"),
            ],
        );
        assert!(find_hwmon(&sys.0).is_none());
    }
}
