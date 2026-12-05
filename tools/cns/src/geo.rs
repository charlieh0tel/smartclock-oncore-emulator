//! Positions in degrees and meters, as a person writes them, converted to
//! the receiver's units, and distances between two positions.

use serde::{Deserialize, Serialize};
use smartclock_gps::units::{Centimeters, MilliArcSeconds};
use thiserror::Error;

use crate::m12::Position;

const MAS_PER_DEGREE: f64 = 3_600_000.0;
const CENTIMETERS_PER_METER: f64 = 100.0;
/// The mean Earth radius, for distances of meters between near positions.
const EARTH_RADIUS_M: f64 = 6_371_000.0;

/// A position as written in the config or on the command line: degrees
/// north and east, and height above the WGS 84 ellipsoid in meters.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) struct Geodetic {
    pub(crate) latitude_deg: f64,
    pub(crate) longitude_deg: f64,
    pub(crate) ellipsoid_height_m: f64,
}

impl std::fmt::Debug for Geodetic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Geodetic(withheld)")
    }
}

#[derive(Debug, Error, PartialEq)]
#[error(
    "the position is outside the receiver's ranges (latitude 90, longitude 180 degrees, height -1000 to 18000 m)"
)]
pub(crate) struct OutOfRange;

impl Geodetic {
    /// The receiver's position, rounded to its units.
    pub(crate) fn to_position(self) -> Result<Position, OutOfRange> {
        let mas = |degrees: f64| round_to_i32(degrees * MAS_PER_DEGREE).map(MilliArcSeconds);
        let position = Position {
            latitude: mas(self.latitude_deg)?,
            longitude: mas(self.longitude_deg)?,
            height: Centimeters(round_to_i32(self.ellipsoid_height_m * CENTIMETERS_PER_METER)?),
        };
        if position.in_range() { Ok(position) } else { Err(OutOfRange) }
    }
}

fn round_to_i32(value: f64) -> Result<i32, OutOfRange> {
    let rounded = value.round();
    if rounded.is_finite() && rounded >= f64::from(i32::MIN) && rounded <= f64::from(i32::MAX) {
        #[expect(clippy::cast_possible_truncation, reason = "checked to be within i32 just above")]
        Ok(rounded as i32)
    } else {
        Err(OutOfRange)
    }
}

/// How far `a` is from `b`: horizontal and vertical (up positive), meters.
pub(crate) fn offset_m(a: Position, b: Position) -> (f64, f64) {
    let radians_per_mas = 1.0_f64.to_radians() / MAS_PER_DEGREE;
    let north = f64::from(a.latitude.0 - b.latitude.0) * radians_per_mas * EARTH_RADIUS_M;
    let east = f64::from(a.longitude.0 - b.longitude.0)
        * radians_per_mas
        * EARTH_RADIUS_M
        * (f64::from(b.latitude.0) * radians_per_mas).cos();
    (north.hypot(east), f64::from(a.height.0 - b.height.0) / CENTIMETERS_PER_METER)
}

#[cfg(test)]
mod tests {
    use super::{Centimeters, Geodetic, MilliArcSeconds, OutOfRange, Position, offset_m};

    #[test]
    fn converts_degrees_and_meters_to_receiver_units() {
        let position = Geodetic { latitude_deg: 37.5, longitude_deg: -122.25, ellipsoid_height_m: -12.345 }
            .to_position();
        assert_eq!(
            position,
            Ok(Position {
                latitude: MilliArcSeconds(135_000_000),
                longitude: MilliArcSeconds(-440_100_000),
                height: Centimeters(-1_235),
            })
        );
    }

    #[test]
    fn rejects_out_of_range() {
        let bad = Geodetic { latitude_deg: 91.0, longitude_deg: 0.0, ellipsoid_height_m: 0.0 };
        assert_eq!(bad.to_position(), Err(OutOfRange));
        let nan = Geodetic { latitude_deg: f64::NAN, longitude_deg: 0.0, ellipsoid_height_m: 0.0 };
        assert_eq!(nan.to_position(), Err(OutOfRange));
    }

    #[test]
    fn offsets_in_meters() {
        let b =
            Position { latitude: MilliArcSeconds(0), longitude: MilliArcSeconds(0), height: Centimeters(0) };
        let a = Position {
            latitude: MilliArcSeconds(1_000),
            longitude: MilliArcSeconds(0),
            height: Centimeters(-19),
        };
        let (horizontal, vertical) = offset_m(a, b);
        assert!((horizontal - 30.887).abs() < 0.001, "{horizontal}");
        assert!((vertical + 0.19).abs() < 1e-9);
    }
}
