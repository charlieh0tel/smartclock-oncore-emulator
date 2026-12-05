//! The Motorola M12+ binary messages the CNS Clock II's receiver takes and
//! sends, each encoded and decoded field by field: M12+ User's Guide rev
//! 6.X (09FEB05, `third_party/motorola/m12plus-users-guide.pdf`, cited by
//! printed page), and the CNS Clock II manual (2024, `third_party/cns/`)
//! for `@@Sm`.  Framing is smartclock-gps's.

use std::fmt;

use serde::{Deserialize, Serialize};
use smartclock_gps::oncore::{MessageId, OVERHEAD};
use smartclock_gps::units::{
    Centimeters, CentimetersPerSecond, Degrees, HundredNanoseconds, MilliArcSeconds, Nanoseconds,
    TenthDegrees, Tenths,
};

use crate::wire::{DecodeError, Reader, Writer};

/// The data byte a query repeats over a setting's width: out of range, so
/// the receiver answers with its current value.
pub(crate) const QUERY_BYTE: u8 = 0xFF;

pub(crate) const AY: MessageId = MessageId::new(*b"Ay");
pub(crate) const AZ: MessageId = MessageId::new(*b"Az");
pub(crate) const AW: MessageId = MessageId::new(*b"Aw");
pub(crate) const AG: MessageId = MessageId::new(*b"Ag");
pub(crate) const AQ: MessageId = MessageId::new(*b"Aq");
pub(crate) const AS: MessageId = MessageId::new(*b"As");
pub(crate) const GC: MessageId = MessageId::new(*b"Gc");
pub(crate) const GD: MessageId = MessageId::new(*b"Gd");
pub(crate) const GE: MessageId = MessageId::new(*b"Ge");
pub(crate) const GF: MessageId = MessageId::new(*b"Gf");
pub(crate) const HA: MessageId = MessageId::new(*b"Ha");
pub(crate) const HN: MessageId = MessageId::new(*b"Hn");
pub(crate) const CJ: MessageId = MessageId::new(*b"Cj");
pub(crate) const SM: MessageId = MessageId::new(*b"Sm");

const HA_LENGTH: usize = 154;
const HN_LENGTH: usize = 78;
const CJ_LENGTH: usize = 294;
const CHANNELS: usize = 12;

/// The whole frame's length of each message this tool reads, for the
/// deframer; the others the receiver streams (`@@Bb`, `@@Wo`, `@@Hr`) are
/// skipped.
pub(crate) fn frame_length(id: MessageId) -> Option<usize> {
    let data = match id {
        AW | AG | AQ | GC | GD | GE | SM => 1,
        GF => 2,
        AY | AZ => 4,
        AS => 13,
        HA => return Some(HA_LENGTH),
        HN => return Some(HN_LENGTH),
        CJ => return Some(CJ_LENGTH),
        _ => return None,
    };
    Some(OVERHEAD + data)
}

/// The longest frame [`frame_length`] knows.
pub(crate) const MAX_FRAME: usize = CJ_LENGTH;

/// A receiver setting: queried with [`QUERY_BYTE`] over its width, set
/// with its value, and answered with its value either way.
pub(crate) trait Setting: Sized + PartialEq + fmt::Display {
    const ID: MessageId;
    const WIDTH: usize;
    const MEANING: &'static str;

    fn write(&self, writer: &mut Writer);

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError>;

    fn encode(&self) -> Vec<u8> {
        let mut writer = Writer::default();
        self.write(&mut writer);
        writer.into_bytes()
    }

    fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut reader = Reader::new(Self::ID, data);
        let value = Self::read(&mut reader)?;
        reader.finish()?;
        Ok(value)
    }

    fn query() -> Vec<u8> {
        vec![QUERY_BYTE; Self::WIDTH]
    }
}

/// `@@Ay`, the 1 PPS time offset, 0 to 999,999,999 ns (p. 100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PulseOffset(pub(crate) Nanoseconds<u32>);

/// `@@Az`, the 1 PPS cable delay correction, 0 to 999,999 ns (p. 102).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CableDelay(pub(crate) Nanoseconds<u32>);

const PULSE_OFFSET_MAX_NS: u32 = 999_999_999;
const CABLE_DELAY_MAX_NS: u32 = 999_999;

impl Setting for PulseOffset {
    const ID: MessageId = AY;
    const WIDTH: usize = 4;
    const MEANING: &'static str = "1 PPS offset";

    fn write(&self, writer: &mut Writer) {
        writer.u32(self.0.0);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let ns = reader.u32("offset")?;
        if ns > PULSE_OFFSET_MAX_NS {
            return Err(reader.invalid("offset", ns));
        }
        Ok(Self(Nanoseconds(ns)))
    }
}

impl fmt::Display for PulseOffset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ns", self.0.0)
    }
}

impl Setting for CableDelay {
    const ID: MessageId = AZ;
    const WIDTH: usize = 4;
    const MEANING: &'static str = "1 PPS cable delay";

    fn write(&self, writer: &mut Writer) {
        writer.u32(self.0.0);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let ns = reader.u32("delay")?;
        if ns > CABLE_DELAY_MAX_NS {
            return Err(reader.invalid("delay", ns));
        }
        Ok(Self(Nanoseconds(ns)))
    }
}

impl fmt::Display for CableDelay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ns", self.0.0)
    }
}

/// Declares a one-byte setting whose values are named, each with its
/// byte, its config name and how it prints.
macro_rules! byte_setting {
    (
        $(#[$doc:meta])* $name:ident, $id:expr, $meaning:literal,
        { $($variant:ident = $value:literal, $text:literal;)+ }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub(crate) enum $name {
            $($variant,)+
        }

        impl Setting for $name {
            const ID: MessageId = $id;
            const WIDTH: usize = 1;
            const MEANING: &'static str = $meaning;

            fn write(&self, writer: &mut Writer) {
                writer.u8(match self { $(Self::$variant => $value,)+ });
            }

            fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
                match reader.u8("value")? {
                    $($value => Ok(Self::$variant),)+
                    other => Err(reader.invalid("value", other)),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $(Self::$variant => $text,)+ })
            }
        }
    };
}

byte_setting!(
    /// `@@Aw`, the time the 1 PPS and messages keep (p. 98).
    TimeMode, AW, "time mode",
    { Gps = 0, "GPS"; Utc = 1, "UTC"; }
);

byte_setting!(
    /// `@@Aq`, the ionospheric and tropospheric models (p. 90).
    AtmosphericCorrection, AQ, "atmospheric models",
    { None = 0, "none"; Ionospheric = 1, "ionospheric"; Tropospheric = 2, "tropospheric";
      Both = 3, "ionospheric and tropospheric"; }
);

byte_setting!(
    /// `@@Gc`, when the 1 PPS is put out (p. 144).
    PulseControl, GC, "1 PPS control",
    { Off = 0, "off"; Continuous = 1, "on continuously"; Tracking = 2, "on while tracking";
      Traim = 3, "on while Time RAIM's conditions are met"; }
);

byte_setting!(
    /// `@@Gd`, the position mode (p. 146).  The CNS's receiver answers
    /// `Navigate3d` even while it holds: read the hold from `@@Ha`.
    PositionControl, GD, "position control",
    { Navigate3d = 0, "3-D navigation"; Hold = 1, "position hold"; Navigate2d = 2, "2-D navigation";
      Survey = 3, "auto-survey"; }
);

byte_setting!(
    /// `@@Ge`, Time RAIM on or off (p. 148).
    Traim, GE, "Time RAIM",
    { Off = 0, "off"; On = 1, "on"; }
);

/// `@@Ag`, the satellite mask angle, 0 to 89 degrees (p. 74).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MaskAngle(pub(crate) Degrees<u8>);

const MASK_ANGLE_MAX_DEGREES: u8 = 89;

impl Setting for MaskAngle {
    const ID: MessageId = AG;
    const WIDTH: usize = 1;
    const MEANING: &'static str = "satellite mask angle";

    fn write(&self, writer: &mut Writer) {
        writer.u8(self.0.0);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let degrees = reader.u8("angle")?;
        if degrees > MASK_ANGLE_MAX_DEGREES {
            return Err(reader.invalid("angle", degrees));
        }
        Ok(Self(Degrees(degrees)))
    }
}

impl fmt::Display for MaskAngle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} degrees", self.0.0)
    }
}

/// `@@Gf`, the Time RAIM alarm limit, 3 to 10,000 hundreds of ns (p. 150).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TraimAlarmLimit(pub(crate) HundredNanoseconds);

const TRAIM_ALARM_RANGE: std::ops::RangeInclusive<u16> = 3..=10_000;
pub(crate) const NANOSECONDS_PER_HUNDRED: u32 = 100;

impl Setting for TraimAlarmLimit {
    const ID: MessageId = GF;
    const WIDTH: usize = 2;
    const MEANING: &'static str = "Time RAIM alarm limit";

    fn write(&self, writer: &mut Writer) {
        writer.u16(self.0.0);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let limit = reader.u16("limit")?;
        if !TRAIM_ALARM_RANGE.contains(&limit) {
            return Err(reader.invalid("limit", limit));
        }
        Ok(Self(HundredNanoseconds(limit)))
    }
}

impl fmt::Display for TraimAlarmLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ns", u32::from(self.0.0) * NANOSECONDS_PER_HUNDRED)
    }
}

/// A position as the receiver carries it: latitude and longitude in mas,
/// north and east positive, and GPS (ellipsoid) height (pp. 94, 157).
/// Its `Debug` and `Display` never show the coordinates.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Position {
    pub(crate) latitude: MilliArcSeconds,
    pub(crate) longitude: MilliArcSeconds,
    pub(crate) height: Centimeters,
}

impl fmt::Debug for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Position(withheld)")
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(position withheld)")
    }
}

const LATITUDE_MAX_MAS: i32 = 324_000_000;
const LONGITUDE_MAX_MAS: i32 = 648_000_000;
const HEIGHT_RANGE_CM: std::ops::RangeInclusive<i32> = -100_000..=1_800_000;

impl Position {
    fn write(&self, writer: &mut Writer) {
        writer.i32(self.latitude.0).i32(self.longitude.0).i32(self.height.0);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let latitude = reader.i32("latitude")?;
        let longitude = reader.i32("longitude")?;
        let height = reader.i32("height")?;
        Ok(Self {
            latitude: MilliArcSeconds(latitude),
            longitude: MilliArcSeconds(longitude),
            height: Centimeters(height),
        })
    }

    /// Whether every coordinate is within the receiver's ranges (p. 94).
    pub(crate) fn in_range(&self) -> bool {
        self.latitude.0.abs() <= LATITUDE_MAX_MAS
            && self.longitude.0.abs() <= LONGITUDE_MAX_MAS
            && HEIGHT_RANGE_CM.contains(&self.height.0)
    }
}

/// `@@As`, the position-hold position, GPS height (p. 94).  Taken only
/// while position hold is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HoldPosition(pub(crate) Position);

/// `@@As`'s height type: 0, GPS height, is the only one defined.
const HEIGHT_TYPE_GPS: u8 = 0;

impl Setting for HoldPosition {
    const ID: MessageId = AS;
    const WIDTH: usize = 13;
    const MEANING: &'static str = "position-hold position";

    fn write(&self, writer: &mut Writer) {
        self.0.write(writer);
        writer.u8(HEIGHT_TYPE_GPS);
    }

    fn read(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let position = Position::read(reader)?;
        match reader.u8("height type")? {
            HEIGHT_TYPE_GPS => Ok(Self(position)),
            other => Err(reader.invalid("height type", other)),
        }
    }
}

impl fmt::Display for HoldPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// `@@Sm`'s argument that saves every setting to nonvolatile memory, and
/// its answer when saved (CNS Clock II manual, p. 76).
pub(crate) const SAVE_ALL: u8 = 0x01;
pub(crate) const SAVED: u8 = 0x01;

/// `@@Ha`'s receiver status word (p. 159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReceiverStatus(pub(crate) u16);

/// `@@Ha`'s fix mode, the status word's bits 15-13 (p. 159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixMode {
    Fix3d,
    Fix2d,
    Propagate,
    Hold,
    Acquiring,
    BadGeometry,
    Reserved(u8),
}

/// `@@Ha`'s antenna sense, the status word's bits 2-1 (p. 159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Antenna {
    Ok,
    OverCurrent,
    UnderCurrent,
    NoVoltage,
}

const MODE_SHIFT: u16 = 13;
const MODE_MASK: u16 = 0b111;
const NARROW_BAND: u16 = 1 << 10;
const COLD_START: u16 = 1 << 7;
const POSITION_LOCK: u16 = 1 << 5;
const AUTO_SURVEY: u16 = 1 << 4;
const INSUFFICIENT_SATELLITES: u16 = 1 << 3;
const ANTENNA_SHIFT: u16 = 1;
const ANTENNA_MASK: u16 = 0b11;

impl ReceiverStatus {
    pub(crate) fn mode(self) -> FixMode {
        match (self.0 >> MODE_SHIFT) & MODE_MASK {
            0b111 => FixMode::Fix3d,
            0b110 => FixMode::Fix2d,
            0b101 => FixMode::Propagate,
            0b100 => FixMode::Hold,
            0b011 => FixMode::Acquiring,
            0b010 => FixMode::BadGeometry,
            other => FixMode::Reserved(u8::try_from(other).unwrap_or(u8::MAX)),
        }
    }

    pub(crate) fn position_lock(self) -> bool {
        self.0 & POSITION_LOCK != 0
    }

    pub(crate) fn surveying(self) -> bool {
        self.0 & AUTO_SURVEY != 0
    }

    pub(crate) fn cold_start(self) -> bool {
        self.0 & COLD_START != 0
    }

    pub(crate) fn narrow_band(self) -> bool {
        self.0 & NARROW_BAND != 0
    }

    pub(crate) fn insufficient_satellites(self) -> bool {
        self.0 & INSUFFICIENT_SATELLITES != 0
    }

    pub(crate) fn antenna(self) -> Antenna {
        match (self.0 >> ANTENNA_SHIFT) & ANTENNA_MASK {
            0b00 => Antenna::Ok,
            0b01 => Antenna::OverCurrent,
            0b10 => Antenna::UnderCurrent,
            _ => Antenna::NoVoltage,
        }
    }

    /// In position hold with position lock.
    pub(crate) fn holding(self) -> bool {
        self.mode() == FixMode::Hold && self.position_lock()
    }
}

impl fmt::Display for FixMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fix3d => f.write_str("3-D fix"),
            Self::Fix2d => f.write_str("2-D fix"),
            Self::Propagate => f.write_str("propagate"),
            Self::Hold => f.write_str("position hold"),
            Self::Acquiring => f.write_str("acquiring satellites"),
            Self::BadGeometry => f.write_str("bad geometry"),
            Self::Reserved(bits) => write!(f, "reserved mode {bits:03b}"),
        }
    }
}

impl fmt::Display for Antenna {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ok => "OK",
            Self::OverCurrent => "over current",
            Self::UnderCurrent => "under current",
            Self::NoVoltage => "no voltage",
        })
    }
}

/// One of `@@Ha`'s twelve channels (p. 158).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Channel {
    pub(crate) svid: u8,
    pub(crate) mode: u8,
    pub(crate) signal: u8,
    pub(crate) iode: u8,
    pub(crate) status: u16,
}

const CHANNEL_USED_FOR_TIME: u16 = 1 << 11;
const CHANNEL_USED_FOR_POSITION: u16 = 1 << 7;

impl Channel {
    pub(crate) fn used_for_time(&self) -> bool {
        self.status & CHANNEL_USED_FOR_TIME != 0
    }

    pub(crate) fn used_for_position(&self) -> bool {
        self.status & CHANNEL_USED_FOR_POSITION != 0
    }
}

/// The receiver's date and time of the message (p. 157).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReceiverTime {
    pub(crate) year: u16,
    pub(crate) month: u8,
    pub(crate) day: u8,
    pub(crate) hour: u8,
    pub(crate) minute: u8,
    pub(crate) second: u8,
    pub(crate) fraction: Nanoseconds<u32>,
}

/// `@@Ha`'s time mode and UTC offset byte (p. 159).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct UtcParameters(pub(crate) u8);

const UTC_MODE: u8 = 1 << 7;
const UTC_OFFSET_DECODED: u8 = 1 << 6;
const UTC_OFFSET_MASK: u8 = 0b11_1111;
const UTC_OFFSET_SIGN: u8 = 1 << 5;

impl UtcParameters {
    pub(crate) fn utc(self) -> bool {
        self.0 & UTC_MODE != 0
    }

    /// GPS less UTC, seconds, once decoded.
    pub(crate) fn offset(self) -> Option<i8> {
        if self.0 & UTC_OFFSET_DECODED == 0 {
            return None;
        }
        let bits = self.0 & UTC_OFFSET_MASK;
        let value =
            i16::from(bits) - if bits & UTC_OFFSET_SIGN != 0 { i16::from(UTC_OFFSET_MASK) + 1 } else { 0 };
        i8::try_from(value).ok()
    }
}

const OSCILLATOR_OFFSET_MAX_HZ: u32 = 250_000;
const OSCILLATOR_TEMPERATURE_RANGE: std::ops::RangeInclusive<i16> = -110..=250;

/// `@@Ha`, the 12-channel position, status and data message (pp. 156-160).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PositionStatus {
    pub(crate) time: ReceiverTime,
    pub(crate) filtered: Position,
    pub(crate) filtered_msl_height: Centimeters,
    pub(crate) unfiltered: Position,
    pub(crate) unfiltered_msl_height: Centimeters,
    pub(crate) speed_3d: CentimetersPerSecond,
    pub(crate) speed_2d: CentimetersPerSecond,
    pub(crate) heading: TenthDegrees,
    pub(crate) dop: Tenths,
    pub(crate) visible: u8,
    pub(crate) tracked: u8,
    pub(crate) channels: [Channel; CHANNELS],
    pub(crate) status: ReceiverStatus,
    pub(crate) reserved: u16,
    pub(crate) clock_bias: Nanoseconds<i16>,
    pub(crate) oscillator_offset_hz: u32,
    /// Half degrees Celsius.
    pub(crate) oscillator_temperature: i16,
    pub(crate) utc: UtcParameters,
    /// The GMT offset's sign (0x00 positive, 0xFF negative), hours, minutes.
    pub(crate) gmt_offset: (u8, u8, u8),
    pub(crate) id_tag: [u8; 6],
}

impl PositionStatus {
    pub(crate) fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(HA, data);
        let month = r.u8("month")?;
        let day = r.u8("day")?;
        let year = r.u16("year")?;
        let hour = r.u8("hour")?;
        let minute = r.u8("minute")?;
        let second = r.u8("second")?;
        let fraction = Nanoseconds(r.u32("fractional second")?);
        let filtered = Position::read(&mut r)?;
        let filtered_msl_height = Centimeters(r.i32("MSL height")?);
        let unfiltered = Position::read(&mut r)?;
        let unfiltered_msl_height = Centimeters(r.i32("unfiltered MSL height")?);
        let speed_3d = CentimetersPerSecond(r.u16("3-D speed")?);
        let speed_2d = CentimetersPerSecond(r.u16("2-D speed")?);
        let heading = TenthDegrees(r.u16("heading")?);
        let dop = Tenths(r.u16("DOP")?);
        let visible = r.u8("visible satellites")?;
        let tracked = r.u8("tracked satellites")?;
        let mut channels = [Channel::default(); CHANNELS];
        for channel in &mut channels {
            *channel = Channel {
                svid: r.u8("SVID")?,
                mode: r.u8("channel mode")?,
                signal: r.u8("signal strength")?,
                iode: r.u8("IODE")?,
                status: r.u16("channel status")?,
            };
        }
        let status = ReceiverStatus(r.u16("receiver status")?);
        let reserved = r.u16("reserved")?;
        let clock_bias = Nanoseconds(r.i16("clock bias")?);
        let oscillator_offset_hz = r.u32("oscillator offset")?;
        let oscillator_temperature = r.i16("oscillator temperature")?;
        let utc = UtcParameters(r.u8("UTC parameters")?);
        let gmt_offset = (r.u8("GMT offset sign")?, r.u8("GMT offset hours")?, r.u8("GMT offset minutes")?);
        let id_tag = r.bytes::<6>("ID tag")?;
        r.finish()?;
        Ok(Self {
            time: ReceiverTime { year, month, day, hour, minute, second, fraction },
            filtered,
            filtered_msl_height,
            unfiltered,
            unfiltered_msl_height,
            speed_3d,
            speed_2d,
            heading,
            dop,
            visible,
            tracked,
            channels,
            status,
            reserved,
            clock_bias,
            oscillator_offset_hz,
            oscillator_temperature,
            utc,
            gmt_offset,
            id_tag,
        })
    }

    /// Whether the oscillator offset is within the manual's 0 to 250,000 Hz;
    /// the CNS's receiver fills it with something else.
    pub(crate) fn oscillator_offset_in_range(&self) -> bool {
        self.oscillator_offset_hz <= OSCILLATOR_OFFSET_MAX_HZ
    }

    /// Whether the oscillator temperature is within the manual's -55 to
    /// +125 C; the CNS's receiver fills it with something else.
    pub(crate) fn temperature_in_range(&self) -> bool {
        OSCILLATOR_TEMPERATURE_RANGE.contains(&self.oscillator_temperature)
    }

    pub(crate) fn used_for_time(&self) -> usize {
        self.channels.iter().filter(|c| c.used_for_time()).count()
    }

    pub(crate) fn used_for_position(&self) -> usize {
        self.channels.iter().filter(|c| c.used_for_position()).count()
    }
}

/// `@@Hn`'s Time RAIM solution (p. 166).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TraimSolution {
    Ok,
    Alarm,
    Unknown,
}

/// `@@Hn`'s Time RAIM status (p. 166).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TraimDetection {
    DetectAndIsolate,
    DetectOnly,
    Neither,
}

/// `@@Hn`, the 12-channel Time RAIM status message (pp. 166-167).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TraimStatus {
    pub(crate) pulse_on: bool,
    pub(crate) pulse_gps: bool,
    pub(crate) solution: TraimSolution,
    pub(crate) detection: TraimDetection,
    /// A bit per SVID removed by Time RAIM.
    pub(crate) removed: u32,
    pub(crate) accuracy: Nanoseconds<u16>,
    pub(crate) sawtooth: Nanoseconds<i8>,
    /// Each channel's SVID and its fractional GPS time estimate.
    pub(crate) channels: [(u8, Nanoseconds<u32>); CHANNELS],
}

impl TraimStatus {
    pub(crate) fn decode(data: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::new(HN, data);
        let pulse_on = flag(&mut r, "pulse status")?;
        let pulse_gps = flag(&mut r, "pulse sync")?;
        let solution = match r.u8("Time RAIM solution")? {
            0 => TraimSolution::Ok,
            1 => TraimSolution::Alarm,
            2 => TraimSolution::Unknown,
            other => return Err(r.invalid("Time RAIM solution", other)),
        };
        let detection = match r.u8("Time RAIM status")? {
            0 => TraimDetection::DetectAndIsolate,
            1 => TraimDetection::DetectOnly,
            2 => TraimDetection::Neither,
            other => return Err(r.invalid("Time RAIM status", other)),
        };
        let removed = r.u32("removed SVIDs")?;
        let accuracy = Nanoseconds(r.u16("accuracy estimate")?);
        let sawtooth = Nanoseconds(r.i8("sawtooth")?);
        let mut channels = [(0, Nanoseconds(0)); CHANNELS];
        for channel in &mut channels {
            *channel = (r.u8("satellite ID")?, Nanoseconds(r.u32("fractional GPS time")?));
        }
        r.finish()?;
        Ok(Self { pulse_on, pulse_gps, solution, detection, removed, accuracy, sawtooth, channels })
    }

    /// The SVIDs Time RAIM removed, bit n for SVID n + 1.
    pub(crate) fn removed_svids(&self) -> Vec<u8> {
        (0..u32::BITS)
            .filter(|bit| self.removed & (1 << bit) != 0)
            .filter_map(|bit| u8::try_from(bit + 1).ok())
            .collect()
    }
}

fn flag(r: &mut Reader<'_>, field: &'static str) -> Result<bool, DecodeError> {
    match r.u8(field)? {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(r.invalid(field, other)),
    }
}

impl fmt::Display for TraimSolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ok => "within the alarm limit",
            Self::Alarm => "ALARM",
            Self::Unknown => "unknown",
        })
    }
}

impl fmt::Display for TraimDetection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DetectAndIsolate => "detection and isolation possible",
            Self::DetectOnly => "detection only",
            Self::Neither => "neither detection nor isolation",
        })
    }
}

/// `@@Cj`'s answer, the receiver's identity: lines of ASCII (p. 128).
pub(crate) fn receiver_id(data: &[u8]) -> String {
    String::from_utf8_lossy(data)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use smartclock_gps::oncore::encode;

    use super::{
        AG, AQ, AS, AW, AY, AZ, Antenna, AtmosphericCorrection, CHANNEL_USED_FOR_TIME, CableDelay,
        Centimeters, GC, GD, GE, GF, HA_LENGTH, HN_LENGTH, HoldPosition, HundredNanoseconds, MAX_FRAME,
        MaskAngle, MessageId, MilliArcSeconds, Nanoseconds, OVERHEAD, Position, PositionControl,
        PositionStatus, PulseControl, PulseOffset, ReceiverStatus, Setting, TimeMode, Traim, TraimAlarmLimit,
        TraimSolution, TraimStatus, Writer, receiver_id,
    };

    fn frame(id: MessageId, data: &[u8]) -> Vec<u8> {
        let mut out = vec![0; MAX_FRAME];
        let length = encode(id, data, &mut out).expect("fits");
        out.truncate(length);
        out
    }

    /// The manual's complete query strings; `@@Gc`'s with its 0xFF, which
    /// the manual's string leaves out (checked on the CNS).
    #[test]
    fn queries_match_the_manual() {
        assert_eq!(
            frame(AY, &PulseOffset::query()),
            [0x40, 0x40, 0x41, 0x79, 0xFF, 0xFF, 0xFF, 0xFF, 0x38, 0x0D, 0x0A]
        );
        assert_eq!(
            frame(AZ, &CableDelay::query()),
            [0x40, 0x40, 0x41, 0x7A, 0xFF, 0xFF, 0xFF, 0xFF, 0x3B, 0x0D, 0x0A]
        );
        assert_eq!(frame(AW, &TimeMode::query()), [0x40, 0x40, 0x41, 0x77, 0xFF, 0xC9, 0x0D, 0x0A]);
        assert_eq!(frame(AG, &MaskAngle::query()), [0x40, 0x40, 0x41, 0x67, 0xFF, 0xD9, 0x0D, 0x0A]);
        assert_eq!(
            frame(AQ, &AtmosphericCorrection::query()),
            [0x40, 0x40, 0x41, 0x71, 0xFF, 0xCF, 0x0D, 0x0A]
        );
        assert_eq!(frame(GC, &PulseControl::query()), [0x40, 0x40, 0x47, 0x63, 0xFF, 0xDB, 0x0D, 0x0A]);
        assert_eq!(frame(GD, &PositionControl::query()), [0x40, 0x40, 0x47, 0x64, 0xFF, 0xDC, 0x0D, 0x0A]);
        assert_eq!(frame(GE, &Traim::query()), [0x40, 0x40, 0x47, 0x65, 0xFF, 0xDD, 0x0D, 0x0A]);
        assert_eq!(
            frame(GF, &TraimAlarmLimit::query()),
            [0x40, 0x40, 0x47, 0x66, 0xFF, 0xFF, 0x21, 0x0D, 0x0A]
        );
        let mut hold = vec![0x40, 0x40, 0x41, 0x73];
        hold.extend([0xFF; 13]);
        hold.extend([0xCD, 0x0D, 0x0A]);
        assert_eq!(frame(AS, &HoldPosition::query()), hold);
    }

    #[test]
    fn settings_round_trip() {
        let offset = PulseOffset(Nanoseconds(999_999_000));
        assert_eq!(PulseOffset::decode(&offset.encode()), Ok(offset));
        assert_eq!(TraimAlarmLimit::decode(&[0, 5]), Ok(TraimAlarmLimit(HundredNanoseconds(5))));
        assert_eq!(AtmosphericCorrection::decode(&[3]), Ok(AtmosphericCorrection::Both));
        let position = Position {
            latitude: MilliArcSeconds(123_456_789),
            longitude: MilliArcSeconds(-98_765_432),
            height: Centimeters(4_321),
        };
        assert_eq!(HoldPosition::decode(&HoldPosition(position).encode()), Ok(HoldPosition(position)));
    }

    #[test]
    fn out_of_range_values_are_errors() {
        assert!(PulseOffset::decode(&1_000_000_000_u32.to_be_bytes()).is_err());
        assert!(MaskAngle::decode(&[90]).is_err());
        assert!(TraimAlarmLimit::decode(&[0, 2]).is_err());
        assert!(PulseControl::decode(&[4]).is_err());
        assert!(PositionControl::decode(&[2, 0]).is_err());
    }

    #[test]
    fn positions_never_print() {
        let position =
            Position { latitude: MilliArcSeconds(1), longitude: MilliArcSeconds(2), height: Centimeters(3) };
        assert_eq!(format!("{position:?} {position}"), "Position(withheld) (position withheld)");
    }

    pub(crate) fn ha_data(status: u16, position: Position) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(12).u8(5).u16(2026).u8(3).u8(15).u8(20).u32(0);
        for _ in 0..2 {
            position.write(&mut w);
            w.i32(0);
        }
        w.u16(0).u16(0).u16(0).u16(12).u8(11).u8(10);
        for svid in 1..=12_u8 {
            w.u8(svid).u8(8).u8(40).u8(0).u16(if svid <= 9 { CHANNEL_USED_FOR_TIME } else { 0 });
        }
        w.u16(status).u16(0).u16(0xFFF4).u32(12_345).u16(83).u8(0b1101_0010).u8(0).u8(0).u8(0);
        for _ in 0..6 {
            w.u8(b' ');
        }
        w.into_bytes()
    }

    #[test]
    fn decodes_position_status() {
        let position =
            Position { latitude: MilliArcSeconds(5), longitude: MilliArcSeconds(-6), height: Centimeters(7) };
        let data = ha_data(0x8020, position);
        assert_eq!(data.len() + OVERHEAD, HA_LENGTH);
        let status = PositionStatus::decode(&data).expect("decodes");
        assert_eq!(status.time.year, 2026);
        assert_eq!(status.unfiltered, position);
        assert!(status.status.holding());
        assert_eq!(status.status.antenna(), Antenna::Ok);
        assert_eq!(status.used_for_time(), 9);
        assert_eq!(status.clock_bias, Nanoseconds(-12));
        assert!(status.utc.utc());
        assert_eq!(status.utc.offset(), Some(18));
        assert!(!ReceiverStatus(0xE080).holding());
        assert!(ReceiverStatus(0xE080).cold_start());
    }

    #[test]
    fn decodes_traim_status() {
        let mut w = Writer::default();
        w.u8(1).u8(0).u8(1).u8(0).u32(0b101).u16(4).u8(0xFE);
        for svid in 1..=12_u8 {
            w.u8(svid).u32(999_999_990);
        }
        let data = w.into_bytes();
        assert_eq!(data.len() + OVERHEAD, HN_LENGTH);
        let traim = TraimStatus::decode(&data).expect("decodes");
        assert_eq!(traim.solution, TraimSolution::Alarm);
        assert_eq!(traim.sawtooth, Nanoseconds(-2));
        assert_eq!(traim.removed_svids(), [1, 3]);
    }

    #[test]
    fn receiver_id_lines() {
        let text = b"\r\nCOPYRIGHT 2021\r\nSFTW P/N # 160S1287-SW\r\n   \r\n";
        assert_eq!(receiver_id(text), "COPYRIGHT 2021\nSFTW P/N # 160S1287-SW");
    }
}
