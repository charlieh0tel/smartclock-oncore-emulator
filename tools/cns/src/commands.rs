//! What each subcommand does, on a [`Receiver`].  Output is ASCII, a line
//! per item; positions are shown only as distances.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use smartclock_gps::oncore::encode;

use crate::config::{Settings, SettingsTable, Wanted};
use crate::geo::offset_m;
use crate::m12::{
    AtmosphericCorrection, CableDelay, HoldPosition, MAX_FRAME, MaskAngle, Position, PositionControl,
    PositionStatus, PulseControl, PulseOffset, Setting, TimeMode, Traim, TraimAlarmLimit, TraimSolution,
    TraimStatus,
};
use crate::receiver::{Port, Receiver};

/// How long position hold may take to show in `@@Ha` after `@@Gd` 1.
const HOLD_TIMEOUT: Duration = Duration::from_secs(30);
/// An auto-survey's 10,000 fixes take slightly over 2.5 h (p. 13); this
/// allows for lost fixes.
const SURVEY_TIMEOUT: Duration = Duration::from_secs(4 * 3600);
const SURVEY_REPORT_EVERY: Duration = Duration::from_secs(60);
const HALF_DEGREES_PER_DEGREE: f64 = 2.0;
const MILLISECONDS_PER_SECOND: f64 = 1000.0;
const DOP_PER_TENTH: f64 = 0.1;

/// What to do with a setting that differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Apply {
    Report,
    Show,
    Send,
}

fn frame_hex(id: smartclock_gps::oncore::MessageId, data: &[u8]) -> String {
    let mut out = [0; MAX_FRAME];
    let length = encode(id, data, &mut out).unwrap_or(0);
    out[..length].iter().fold(String::new(), |mut text, byte| {
        if !text.is_empty() {
            text.push(' ');
        }
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// Checks one setting; returns 1 if it differs and was not set.
fn one<S: Setting, P: Port>(receiver: &mut Receiver<P>, wanted: S, apply: Apply) -> Result<usize> {
    let current = receiver.query::<S>()?;
    if current == wanted {
        println!("{} {}: {current} ok", S::ID, S::MEANING);
        return Ok(0);
    }
    println!("{} {}: {current} DIFFERS, want {wanted}", S::ID, S::MEANING);
    match apply {
        Apply::Report => Ok(1),
        Apply::Show => {
            println!("  would send {}", frame_hex(S::ID, &wanted.encode()));
            Ok(1)
        }
        Apply::Send => {
            let answer = receiver.set(&wanted)?;
            ensure!(answer == wanted, "{} answered {answer}, not {wanted}", S::ID);
            println!("  set to {answer}");
            Ok(0)
        }
    }
}

/// Every setting checked against `wanted`; the count left differing.
pub(crate) fn settings<P: Port>(receiver: &mut Receiver<P>, wanted: &Wanted, apply: Apply) -> Result<usize> {
    Ok(one(receiver, wanted.pulse_offset, apply)?
        + one(receiver, wanted.cable_delay, apply)?
        + one(receiver, wanted.time_mode, apply)?
        + one(receiver, wanted.mask_angle, apply)?
        + one(receiver, wanted.atmospheric_correction, apply)?
        + one(receiver, wanted.pulse_control, apply)?
        + one(receiver, wanted.traim, apply)?
        + one(receiver, wanted.traim_alarm_limit, apply)?)
}

fn print_offset(what: &str, a: Position, b: Position) {
    let (horizontal, vertical) = offset_m(a, b);
    println!("{what}: {horizontal:.3} m horizontally, {vertical:+.3} m vertically");
}

fn print_hold(status: &PositionStatus) {
    let s = status.status;
    let lock = if s.position_lock() { "position lock" } else { "no position lock" };
    let verdict = if s.holding() { "ok" } else { "NOT HOLDING" };
    println!("@@Ha {}, {lock}: {verdict}", s.mode());
}

/// `check`: every setting, the hold and, if configured, the position.
/// True if all are as wanted.
pub(crate) fn check<P: Port>(
    receiver: &mut Receiver<P>,
    wanted: &Wanted,
    position: Option<Position>,
) -> Result<bool> {
    let differ = settings(receiver, wanted, Apply::Report)?;
    let status = receiver.status()?;
    print_hold(&status);
    let mut position_ok = true;
    if let Some(position) = position {
        let hold = receiver.query::<HoldPosition>()?.0;
        position_ok = hold == position;
        println!(
            "@@As position-hold position: {}",
            if position_ok { "as configured" } else { "DIFFERS from the config" }
        );
        if !position_ok {
            print_offset("  @@As from the config", hold, position);
        }
        print_offset("held position from the config", status.unfiltered, position);
    }
    Ok(differ == 0 && status.status.holding() && position_ok)
}

/// `set`: the settings that differ, shown or sent; saved if any were sent.
pub(crate) fn set<P: Port>(receiver: &mut Receiver<P>, wanted: &Wanted, send: bool) -> Result<bool> {
    let apply = if send { Apply::Send } else { Apply::Show };
    let differ = settings(receiver, wanted, apply)?;
    if send {
        save(receiver)
    } else {
        if differ > 0 {
            println!("{differ} to set; --yes sends them and saves");
        }
        Ok(true)
    }
}

pub(crate) fn save<P: Port>(receiver: &mut Receiver<P>) -> Result<bool> {
    let saved = receiver.save()?;
    println!("@@Sm save: {}", if saved { "saved" } else { "NOT SAVED" });
    Ok(saved)
}

/// `dump`: the receiver's settings as the config's `[settings]` table.
pub(crate) fn dump<P: Port>(receiver: &mut Receiver<P>) -> Result<String> {
    let wanted = Wanted {
        pulse_offset: receiver.query::<PulseOffset>()?,
        cable_delay: receiver.query::<CableDelay>()?,
        time_mode: receiver.query::<TimeMode>()?,
        mask_angle: receiver.query::<MaskAngle>()?,
        atmospheric_correction: receiver.query::<AtmosphericCorrection>()?,
        pulse_control: receiver.query::<PulseControl>()?,
        traim: receiver.query::<Traim>()?,
        traim_alarm_limit: receiver.query::<TraimAlarmLimit>()?,
    };
    Ok(toml::to_string(&SettingsTable { settings: Settings::from_wanted(&wanted) })?)
}

/// `position show`: the mode, and distances between `@@As`, the held
/// position and the configured one.
pub(crate) fn position_show<P: Port>(receiver: &mut Receiver<P>, configured: Option<Position>) -> Result<()> {
    let status = receiver.status()?;
    print_hold(&status);
    let hold = receiver.query::<HoldPosition>()?.0;
    print_offset("held position from @@As", status.unfiltered, hold);
    if let Some(position) = configured {
        print_offset("@@As from the config", hold, position);
        print_offset("held position from the config", status.unfiltered, position);
    }
    Ok(())
}

/// `position set`: hold off, `@@As`, hold on, wait for the hold, save.
pub(crate) fn position_set<P: Port>(
    receiver: &mut Receiver<P>,
    position: Position,
    send: bool,
) -> Result<bool> {
    ensure!(position.in_range(), "position outside the receiver's ranges");
    if !send {
        println!(
            "would send @@Gd 0 (hold off; @@As is taken only then), @@As (the position, GPS height), @@Gd 1, then @@Sm 1"
        );
        println!("--yes sends them");
        return Ok(true);
    }
    let off = receiver.set(&PositionControl::Navigate3d)?;
    ensure!(off == PositionControl::Navigate3d, "@@Gd 0 answered {off}");
    let answer = receiver.set(&HoldPosition(position))?;
    ensure!(answer == HoldPosition(position), "@@As answered a different position");
    let on = receiver.set(&PositionControl::Hold)?;
    ensure!(on == PositionControl::Hold, "@@Gd 1 answered {on}");
    let status = await_hold(receiver, HOLD_TIMEOUT)?;
    print_hold(&status);
    print_offset("held position from @@As", status.unfiltered, position);
    save(receiver)
}

fn await_hold<P: Port>(receiver: &mut Receiver<P>, within: Duration) -> Result<PositionStatus> {
    let deadline = Instant::now() + within;
    loop {
        let status = receiver.status()?;
        if status.status.holding() && !status.status.surveying() {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            bail!("no hold within {within:?}: {}", status.status.mode());
        }
    }
}

/// `survey`: start an auto-survey; with `wait`, follow it to the hold and save.
pub(crate) fn survey<P: Port>(receiver: &mut Receiver<P>, send: bool, wait: bool) -> Result<bool> {
    if !send {
        println!(
            "would send @@Gd 3 (auto-survey: 10,000 fixes, about 2.8 h, then position hold){}",
            if wait { ", wait, then @@Sm 1" } else { "" }
        );
        println!("--yes sends it");
        return Ok(true);
    }
    let answer = receiver.set(&PositionControl::Survey)?;
    ensure!(answer == PositionControl::Survey, "@@Gd 3 answered {answer}");
    if !wait {
        println!("surveying; `status` follows it, `save --yes` once it holds");
        return Ok(true);
    }
    let start = Instant::now();
    let mut reported = start;
    loop {
        let status = receiver.status()?;
        if status.status.holding() && !status.status.surveying() {
            print_hold(&status);
            return save(receiver);
        }
        if start.elapsed() >= SURVEY_TIMEOUT {
            bail!("survey not finished after {SURVEY_TIMEOUT:?}");
        }
        if reported.elapsed() >= SURVEY_REPORT_EVERY {
            reported = Instant::now();
            println!(
                "{} min: {}, surveying {}",
                start.elapsed().as_secs() / 60,
                status.status.mode(),
                status.status.surveying()
            );
        }
    }
}

/// The receiver's time of a message less the host's, seconds; the message
/// comes after its second, so the receiver reads early by the delay.
fn receiver_less_host(status: &PositionStatus) -> Option<f64> {
    let t = status.time;
    let civil = jiff::civil::DateTime::new(
        i16::try_from(t.year).ok()?,
        i8::try_from(t.month).ok()?,
        i8::try_from(t.day).ok()?,
        i8::try_from(t.hour).ok()?,
        i8::try_from(t.minute).ok()?,
        i8::try_from(t.second).ok()?,
        i32::try_from(t.fraction.0).ok()?,
    )
    .ok()?;
    let receiver = jiff::tz::TimeZone::UTC.to_timestamp(civil).ok()?;
    let span = receiver.duration_since(jiff::Timestamp::now());
    Some(span.as_secs_f64())
}

fn describe(status: &PositionStatus, traim: &TraimStatus) -> String {
    let s = status.status;
    let mut lines = Vec::new();
    let t = status.time;
    let clock = receiver_less_host(status)
        .map_or_else(|| "?".to_owned(), |seconds| format!("{:+.0} ms", seconds * MILLISECONDS_PER_SECOND));
    let scale = if status.utc.utc() { "UTC" } else { "GPS" };
    lines.push(format!(
        "time      {:04}-{:02}-{:02} {:02}:{:02}:{:02} {scale}; receiver less host at receipt {clock}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    ));
    lines.push(format!(
        "mode      {}, {}{}{}",
        s.mode(),
        if s.position_lock() { "position lock" } else { "no position lock" },
        if s.surveying() { ", auto-survey" } else { "" },
        if s.cold_start() { ", cold start" } else { "" },
    ));
    lines.push(format!(
        "antenna   {}{}",
        s.antenna(),
        if s.insufficient_satellites() { "; insufficient visible satellites" } else { "" }
    ));
    lines.push(format!(
        "sats      {} visible, {} tracked, {} for time, {} for position, DOP {:.1}{}",
        status.visible,
        status.tracked,
        status.used_for_time(),
        status.used_for_position(),
        f64::from(status.dop.0) * DOP_PER_TENTH,
        if s.narrow_band() { ", narrow band" } else { "" }
    ));
    let removed = traim.removed_svids();
    lines.push(format!(
        "traim     {}, {}, accuracy {} ns, sawtooth {} ns, removed {}",
        traim.solution,
        traim.detection,
        traim.accuracy.0,
        traim.sawtooth.0,
        if removed.is_empty() { "none".to_owned() } else { format!("{removed:?}") }
    ));
    lines.push(format!(
        "pulse     {}, on {}",
        if traim.pulse_gps { "GPS" } else { "UTC" },
        if traim.pulse_on { "yes" } else { "NO" }
    ));
    let outside = |in_range: bool| if in_range { "" } else { " (outside the manual's range)" };
    lines.push(format!(
        "clock     bias {} ns, oscillator offset {} Hz{}, temperature {:.1} C{}",
        status.clock_bias.0,
        status.oscillator_offset_hz,
        outside(status.oscillator_offset_in_range()),
        f64::from(status.oscillator_temperature) / HALF_DEGREES_PER_DEGREE,
        outside(status.temperature_in_range()),
    ));
    lines.push(format!(
        "utc       offset {}",
        status.utc.offset().map_or_else(|| "not decoded".to_owned(), |seconds| format!("{seconds} s"))
    ));
    lines.join("\n")
}

/// `status`: one `@@Ha` and one `@@Hn`, described.
pub(crate) fn status<P: Port>(receiver: &mut Receiver<P>) -> Result<bool> {
    let (status, traim) = receiver.status_and_traim()?;
    println!("{}", describe(&status, &traim));
    Ok(status.status.holding() && traim.solution == TraimSolution::Ok)
}

/// `watch`: a line a second, flagging the hold lost or regained, a Time
/// RAIM alarm and an antenna fault.  Runs `count` seconds, or until stopped.
pub(crate) fn watch<P: Port>(receiver: &mut Receiver<P>, count: Option<u64>) -> Result<bool> {
    let mut last_holding = None;
    let mut seen = 0;
    let mut ok = true;
    while count.is_none_or(|n| seen < n) {
        let (status, traim) = receiver.status_and_traim()?;
        let s = status.status;
        let t = status.time;
        let mut flags = Vec::new();
        if last_holding.is_some_and(|was| was != s.holding()) {
            flags.push(if s.holding() { "HOLD REGAINED" } else { "HOLD LOST" });
        }
        if traim.solution == TraimSolution::Alarm {
            flags.push("TRAIM ALARM");
        }
        if s.antenna() != crate::m12::Antenna::Ok {
            flags.push("ANTENNA");
        }
        ok &= s.holding() && flags.is_empty();
        last_holding = Some(s.holding());
        println!(
            "{:02}:{:02}:{:02} {} lock {} sats {}/{} time {} traim {} acc {} ns saw {:+} ns{}",
            t.hour,
            t.minute,
            t.second,
            s.mode(),
            u8::from(s.position_lock()),
            status.tracked,
            status.visible,
            status.used_for_time(),
            traim.solution,
            traim.accuracy.0,
            traim.sawtooth.0,
            flags.iter().fold(String::new(), |line, flag| line + " " + flag)
        );
        seen += 1;
    }
    Ok(ok)
}

/// The config's position, converted, or why not.
pub(crate) fn configured_position(config: Option<&crate::config::Config>) -> Result<Option<Position>> {
    config
        .and_then(|c| c.position)
        .map(|geodetic| geodetic.to_position().context("the config's position"))
        .transpose()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use smartclock_gps::units::{Centimeters, MilliArcSeconds};

    use super::{
        Duration, Position, Receiver, Settings, SettingsTable, Wanted, check, dump, position_set, set,
        status, watch,
    };
    use crate::events::Events;
    use crate::m12::{AG, AQ, AS, AW, AY, AZ, GC, GD, GE, GF, SM};
    use crate::m12::{HoldPosition, Setting};
    use crate::receiver::fake::FakePort;

    const SHORT: Duration = Duration::from_millis(200);
    const HELD: Position = Position {
        latitude: MilliArcSeconds(123_456_789),
        longitude: MilliArcSeconds(-98_765_432),
        height: Centimeters(4_321),
    };

    fn wanted() -> Wanted {
        let text = r#"
            pulse_offset_ns = 999999000
            cable_delay_ns = 48
            time_mode = "utc"
            mask_angle_deg = 5
            atmospheric_correction = "both"
            pulse_control = "continuous"
            traim = "on"
            traim_alarm_limit_ns = 500
        "#;
        toml::from_str::<Settings>(text).expect("parses").wanted().expect("valid")
    }

    fn values(w: &Wanted) -> HashMap<smartclock_gps::oncore::MessageId, Vec<u8>> {
        HashMap::from([
            (AY, w.pulse_offset.encode()),
            (AZ, w.cable_delay.encode()),
            (AW, w.time_mode.encode()),
            (AG, w.mask_angle.encode()),
            (AQ, w.atmospheric_correction.encode()),
            (GC, w.pulse_control.encode()),
            (GE, w.traim.encode()),
            (GF, w.traim_alarm_limit.encode()),
            (GD, vec![0]),
            (AS, HoldPosition(HELD).encode()),
        ])
    }

    fn receiver(
        values: HashMap<smartclock_gps::oncore::MessageId, Vec<u8>>,
        holding: bool,
    ) -> Receiver<FakePort> {
        Receiver::new(FakePort::new(values, holding, HELD), Events::none()).with_timeout(SHORT)
    }

    #[test]
    fn check_passes_when_all_match_and_holding() {
        let w = wanted();
        assert!(check(&mut receiver(values(&w), true), &w, Some(HELD)).expect("runs"));
    }

    #[test]
    fn check_fails_on_a_difference_on_no_hold_or_another_position() {
        let w = wanted();
        let mut v = values(&w);
        v.insert(AZ, vec![0, 0, 0, 0]);
        assert!(!check(&mut receiver(v, true), &w, None).expect("runs"));
        assert!(!check(&mut receiver(values(&w), false), &w, None).expect("runs"));
        let elsewhere = Position { height: Centimeters(0), ..HELD };
        assert!(!check(&mut receiver(values(&w), true), &w, Some(elsewhere)).expect("runs"));
    }

    #[test]
    fn set_without_yes_changes_nothing() {
        let w = wanted();
        let mut v = values(&w);
        v.insert(AY, vec![0, 0, 0, 0]);
        let mut r = receiver(v, true);
        assert!(set(&mut r, &w, false).expect("runs"));
        assert!(r.port().commands.is_empty());
    }

    #[test]
    fn set_sends_only_what_differs_then_saves() {
        let w = wanted();
        let mut v = values(&w);
        v.insert(AY, vec![0, 0, 0, 0]);
        v.insert(GF, vec![0, 7]);
        let mut r = receiver(v, true);
        assert!(set(&mut r, &w, true).expect("runs"));
        assert_eq!(r.port().commands, [AY, GF, SM]);
        assert!(r.port().saved);
    }

    #[test]
    fn position_set_holds_there_and_saves() {
        let w = wanted();
        let target =
            Position { latitude: MilliArcSeconds(1), longitude: MilliArcSeconds(2), height: Centimeters(3) };
        let mut r = receiver(values(&w), false);
        assert!(position_set(&mut r, target, true).expect("runs"));
        assert_eq!(r.port().commands, [GD, AS, GD, SM]);
        assert_eq!(r.port().held, target);
        assert!(r.port().holding);
    }

    #[test]
    fn position_set_without_yes_sends_nothing() {
        let mut r = receiver(values(&wanted()), false);
        assert!(position_set(&mut r, HELD, false).expect("runs"));
        assert!(r.port().commands.is_empty());
    }

    #[test]
    fn dump_round_trips_through_the_config() {
        let w = wanted();
        let text = dump(&mut receiver(values(&w), true)).expect("runs");
        assert_eq!(
            toml::from_str::<SettingsTable>(&text).expect("parses").settings.wanted().expect("valid"),
            w
        );
    }

    #[test]
    fn status_and_watch_run() {
        let mut r = receiver(values(&wanted()), true);
        assert!(status(&mut r).expect("runs"));
        assert!(watch(&mut r, Some(2)).expect("runs"));
    }
}
