//! The seed: which machines exist, how to reach each, and any last known
//! reading, so `overview` fills before a probe answers. It comes from the
//! config file's `[[machine]]` tables.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeedHost {
    pub name: String,
    pub alias: Option<String>,
    /// The ssh destination; None for a machine reached only locally.
    pub ssh: Option<String>,
    pub os: String,
    pub gpu: Option<String>,
    /// For a virtual machine, the machine it runs on.
    pub guest_of: Option<String>,
    /// The machine sleeps and can be woken, so silence means asleep, not down.
    pub wakeable: bool,
    /// Why the machine is in maintenance, when it is.
    pub maint: Option<String>,
    /// No probe can run here, so the machine is listed but never connected.
    pub no_probe: bool,
    pub reading: Option<Reading>,
}

/// A coarse reading of a machine from before ttop started.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub at: String,
    pub cpu_pct: f32,
    pub mem_pct: f32,
    pub disk_pct: f32,
    pub load1: f32,
}

impl SeedHost {
    pub fn answers_to(&self, name: &str) -> bool {
        self.name == name || self.alias.as_deref() == Some(name)
    }
}
