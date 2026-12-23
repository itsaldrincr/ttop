//! `~/.config/ttop/config.toml`: the machines to watch, and optional
//! overrides. Every key but `[[machine]]` has a default.

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use ttop_transport::link::RemoteCommand;
use ttop_transport::probe::ProbeConfig;
use ttop_transport::seed::SeedHost;

#[derive(Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub machine: Vec<Machine>,
    pub sampling: Sampling,
    pub hosts: Hosts,
    pub probe: Probe,
}

/// One `[[machine]]` table.
#[derive(Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    /// What ttop shows. A machine named as this one's hostname is read in-process.
    pub name: String,
    /// The ssh destination; the name when absent.
    pub ssh: Option<String>,
    /// The machine sleeps and wakes, so silence shows as asleep, not down.
    #[serde(default)]
    pub wakeable: bool,
    /// For a virtual machine, the `name` of the machine it runs on.
    pub guest_of: Option<String>,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Probe {
    /// What `ttop` runs over ssh: `ttop` on the remote PATH, or a path to it.
    pub remote_command: String,
    /// A copy installed as `ttop-probe` with read-only access to other users'
    /// process counters, run instead where it exists.
    pub privileged_command: Option<String>,
}

impl Default for Probe {
    fn default() -> Self {
        Probe {
            remote_command: "ttop".into(),
            privileged_command: None,
        }
    }
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Sampling {
    pub summary_interval_ms: u64,
    pub full_interval_ms: u64,
    pub summary_top_processes: usize,
}

impl Default for Sampling {
    fn default() -> Self {
        Sampling {
            summary_interval_ms: 2500,
            full_interval_ms: 1000,
            summary_top_processes: 5,
        }
    }
}

#[derive(Deserialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Hosts {
    /// Machines to leave out, by name.
    pub exclude: Vec<String>,
    /// When set, only these machines.
    pub only: Vec<String>,
}

impl Config {
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("ttop/config.toml"))
    }

    /// Reads `path`; a missing file is the defaults, a malformed one is an error.
    pub fn load(path: Option<PathBuf>) -> Result<Config, String> {
        let Some(path) = path.or_else(Config::default_path) else {
            return Ok(Config::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn probe(&self) -> ProbeConfig {
        ProbeConfig {
            summary_every: Duration::from_millis(self.sampling.summary_interval_ms.max(250)),
            full_every: Duration::from_millis(self.sampling.full_interval_ms.max(250)),
            top: self.sampling.summary_top_processes,
            ..ProbeConfig::default()
        }
    }

    pub fn remote_command(&self) -> RemoteCommand {
        RemoteCommand {
            program: self.probe.remote_command.clone(),
            privileged: self.probe.privileged_command.clone(),
        }
    }

    pub fn seed_hosts(&self) -> Vec<SeedHost> {
        self.machine
            .iter()
            .map(|m| SeedHost {
                name: m.name.clone(),
                ssh: Some(m.ssh.clone().unwrap_or_else(|| m.name.clone())),
                wakeable: m.wakeable,
                guest_of: m.guest_of.clone(),
                ..SeedHost::default()
            })
            .collect()
    }

    pub fn keeps(&self, name: &str, alias: Option<&str>) -> bool {
        let is = |n: &String| n == name || Some(n.as_str()) == alias;
        (self.hosts.only.is_empty() || self.hosts.only.iter().any(is))
            && !self.hosts.exclude.iter().any(is)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_parses() {
        let c: Config = toml::from_str(include_str!("../../../config/ttop.example.toml"))
            .expect("example parses");
        assert_eq!(c.sampling, Sampling::default());
    }

    #[test]
    fn host_selection() {
        let c = Config {
            hosts: Hosts {
                exclude: vec!["host-c".into()],
                only: vec![],
            },
            ..Config::default()
        };
        assert!(c.keeps("host-a", None) && !c.keeps("host-c", None));
        let c = Config {
            hosts: Hosts {
                exclude: vec![],
                only: vec!["arm".into()],
            },
            ..Config::default()
        };
        assert!(c.keeps("arm-box", Some("arm")) && !c.keeps("host-a", None));
    }

    #[test]
    fn machines_default_their_ssh_destination_to_the_name() {
        let c: Config = toml::from_str(
            "[[machine]]\nname = \"web\"\n\n[[machine]]\nname = \"nas\"\nssh = \"admin@nas.lan\"\nwakeable = true\n\n[[machine]]\nname = \"vm\"\nguest_of = \"nas\"\n",
        )
        .expect("parses");
        let hosts = c.seed_hosts();
        assert_eq!(hosts[0].ssh.as_deref(), Some("web"));
        assert_eq!(hosts[1].ssh.as_deref(), Some("admin@nas.lan"));
        assert!(hosts[1].wakeable && !hosts[0].wakeable);
        assert_eq!(hosts[2].guest_of.as_deref(), Some("nas"));
    }
}
