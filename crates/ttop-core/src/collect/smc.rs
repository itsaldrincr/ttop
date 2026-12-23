//! The hottest CPU sensor on a Mac, from the SMC through `macmon`'s reader, without sudo.

use macmon::sources::{SensorVal, SMC};

/// CPU sensors: `TC` for the whole die, `Tp` for the cores.
const CPU_KEYS: [&str; 2] = ["TC", "Tp"];

pub struct CpuDie {
    smc: SMC,
    keys: Vec<String>,
}

impl CpuDie {
    pub fn discover() -> Option<Self> {
        let mut smc = SMC::new().ok()?;
        let mut keys = smc.read_all_keys().ok()?;
        keys.retain(|k| CPU_KEYS.iter().any(|p| k.starts_with(p)) && read(&mut smc, k).is_some());
        (!keys.is_empty()).then_some(CpuDie { smc, keys })
    }

    /// The hottest sensor's name and reading.
    pub fn hottest(&mut self) -> Option<(&str, f32)> {
        let CpuDie { smc, keys } = self;
        keys.iter()
            .filter_map(|k| Some((k.as_str(), read(smc, k)?)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }
}

fn read(smc: &mut SMC, key: &str) -> Option<f32> {
    celsius(&smc.read_val(key).ok()?)
}

/// A 4-byte float, or an 8-byte fixed-point number with 16 fraction bits; unused sensors read near 0.
fn celsius(v: &SensorVal) -> Option<f32> {
    let c = match v.unit.as_str() {
        "flt " => f32::from_le_bytes(v.data.as_slice().try_into().ok()?),
        "ioft" => (u64::from_le_bytes(v.data.as_slice().try_into().ok()?) as f64 / 65536.0) as f32,
        _ => return None,
    };
    (10.0..150.0).contains(&c).then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(unit: &str, data: &[u8]) -> SensorVal {
        SensorVal {
            name: "TCMb".into(),
            unit: unit.into(),
            data: data.to_vec(),
        }
    }

    #[test]
    fn both_number_formats_decode_and_unused_sensors_are_dropped() {
        assert_eq!(celsius(&value("flt ", &79.5f32.to_le_bytes())), Some(79.5));
        let fixed = (90.25f64 * 65536.0) as u64;
        assert_eq!(celsius(&value("ioft", &fixed.to_le_bytes())), Some(90.25));
        assert_eq!(celsius(&value("flt ", &1.5f32.to_le_bytes())), None);
        assert_eq!(celsius(&value("ui8 ", &[80])), None);
        assert_eq!(celsius(&value("flt ", &[0, 0])), None);
    }
}
