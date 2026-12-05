//! The private config: the receiver's port, the events log, the settings
//! it should have and, if it is to be held anywhere, its position.  It is
//! kept outside every repository (default `~/.config/bench/cns.toml`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use smartclock_gps::units::{Degrees, HundredNanoseconds, Nanoseconds};

use crate::geo::Geodetic;
use crate::m12::{
    AtmosphericCorrection, CableDelay, MaskAngle, NANOSECONDS_PER_HUNDRED, PulseControl, PulseOffset,
    TimeMode, Traim, TraimAlarmLimit,
};

/// The config file, as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    /// The receiver's serial port.
    pub(crate) device: PathBuf,
    /// Where each command that changes the receiver is logged; none if left out.
    pub(crate) events: Option<PathBuf>,
    pub(crate) settings: Settings,
    /// The position-hold position; left out, the receiver's is left alone.
    pub(crate) position: Option<Geodetic>,
}

/// The receiver settings, in a person's units.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) pulse_offset_ns: u32,
    pub(crate) cable_delay_ns: u32,
    pub(crate) time_mode: TimeMode,
    pub(crate) mask_angle_deg: u8,
    pub(crate) atmospheric_correction: AtmosphericCorrection,
    pub(crate) pulse_control: PulseControl,
    pub(crate) traim: Traim,
    /// A multiple of 100 ns, 300 to 1,000,000.
    pub(crate) traim_alarm_limit_ns: u32,
}

/// A file holding only `[settings]`: what `dump` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SettingsTable {
    pub(crate) settings: Settings,
}

/// The settings as the receiver's messages carry them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub(crate) pulse_offset: PulseOffset,
    pub(crate) cable_delay: CableDelay,
    pub(crate) time_mode: TimeMode,
    pub(crate) mask_angle: MaskAngle,
    pub(crate) atmospheric_correction: AtmosphericCorrection,
    pub(crate) pulse_control: PulseControl,
    pub(crate) traim: Traim,
    pub(crate) traim_alarm_limit: TraimAlarmLimit,
}

impl Settings {
    pub(crate) fn wanted(&self) -> Result<Wanted> {
        anyhow::ensure!(
            self.traim_alarm_limit_ns.is_multiple_of(NANOSECONDS_PER_HUNDRED),
            "traim_alarm_limit_ns {} is not a multiple of 100",
            self.traim_alarm_limit_ns
        );
        let hundreds = u16::try_from(self.traim_alarm_limit_ns / NANOSECONDS_PER_HUNDRED)
            .context("traim_alarm_limit_ns out of range")?;
        Ok(Wanted {
            pulse_offset: PulseOffset(Nanoseconds(self.pulse_offset_ns)),
            cable_delay: CableDelay(Nanoseconds(self.cable_delay_ns)),
            time_mode: self.time_mode,
            mask_angle: MaskAngle(Degrees(self.mask_angle_deg)),
            atmospheric_correction: self.atmospheric_correction,
            pulse_control: self.pulse_control,
            traim: self.traim,
            traim_alarm_limit: TraimAlarmLimit(HundredNanoseconds(hundreds)),
        })
    }

    pub(crate) fn from_wanted(wanted: &Wanted) -> Self {
        Self {
            pulse_offset_ns: wanted.pulse_offset.0.0,
            cable_delay_ns: wanted.cable_delay.0.0,
            time_mode: wanted.time_mode,
            mask_angle_deg: wanted.mask_angle.0.0,
            atmospheric_correction: wanted.atmospheric_correction,
            pulse_control: wanted.pulse_control,
            traim: wanted.traim,
            traim_alarm_limit_ns: u32::from(wanted.traim_alarm_limit.0.0) * NANOSECONDS_PER_HUNDRED,
        }
    }
}

/// `$XDG_CONFIG_HOME/bench/cns.toml`, else `~/.config/bench/cns.toml`.
pub(crate) fn default_path() -> Result<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".config"),
    };
    Ok(base.join("bench").join("cns.toml"))
}

pub(crate) fn load(path: &Path) -> Result<Config> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let config: Config = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    config.settings.wanted().with_context(|| format!("checking {}", path.display()))?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::{
        AtmosphericCorrection, Config, HundredNanoseconds, Nanoseconds, PulseOffset, Settings,
        TraimAlarmLimit,
    };

    const EXAMPLE: &str = r#"
device = "/dev/tty_cnsclockii"
events = "/var/tmp/cns-events.log"

[settings]
pulse_offset_ns = 999999000
cable_delay_ns = 48
time_mode = "utc"
mask_angle_deg = 5
atmospheric_correction = "both"
pulse_control = "continuous"
traim = "on"
traim_alarm_limit_ns = 500

[position]
latitude_deg = 10.0
longitude_deg = 20.0
ellipsoid_height_m = 30.0
"#;

    #[test]
    fn parses_the_example() {
        let config: Config = toml::from_str(EXAMPLE).expect("parses");
        let wanted = config.settings.wanted().expect("valid");
        assert_eq!(wanted.pulse_offset, PulseOffset(Nanoseconds(999_999_000)));
        assert_eq!(wanted.traim_alarm_limit, TraimAlarmLimit(HundredNanoseconds(5)));
        assert_eq!(wanted.atmospheric_correction, AtmosphericCorrection::Both);
        assert!(config.position.is_some());
        assert_eq!(Settings::from_wanted(&wanted), config.settings);
    }

    #[test]
    fn position_may_be_left_out() {
        let text = EXAMPLE.split("[position]").next().expect("has settings");
        let config: Config = toml::from_str(text).expect("parses");
        assert!(config.position.is_none());
    }

    #[test]
    fn rejects_unknown_keys_and_odd_alarm_limits() {
        assert!(toml::from_str::<Config>(&EXAMPLE.replace("cable_delay_ns", "cable_delay")).is_err());
        let config: Config = toml::from_str(&EXAMPLE.replace("= 500", "= 550")).expect("parses");
        assert!(config.settings.wanted().is_err());
    }
}
