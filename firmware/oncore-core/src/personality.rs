//! Which Oncore a board presents, its personality (PLAN.md), and the
//! record of it `bench/stm32boot.py` writes in the last page of flash.

use crate::emulator::Configuration;
use crate::identity::Identities;

/// The Oncores a board can present, each with how it powers up; each
/// one's value is its code in a record (`bench/stm32boot.py`, `Model`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Personality {
    /// The VP: six channels, and eight from the first `@@Ea`.
    #[default]
    Vp = 0,
    /// The Z3817A's: the eight-channel VP from power-up, as a 58503A
    /// leaves its engine, and deaf.
    Z3817a = 1,
    /// The UT Plus.
    UtPlus = 2,
    /// The six-channel VP alone.
    VpSix = 3,
}

/// What a record starts with.
const TAG: [u8; 12] = *b"ONCORE-MODEL";
/// Where a record's code is, and the code's complement, its check.
const CODE: usize = TAG.len();
const CHECK: usize = CODE + 1;
/// A record's length: [`TAG`], the code and its complement, and erased
/// bytes to a whole number of flash's double words.
pub const RECORD_LEN: usize = 16;

impl Personality {
    const ALL: [Self; 4] = [Self::Vp, Self::Z3817a, Self::UtPlus, Self::VpSix];

    /// What `record` says; the VP if it is erased, damaged or names none
    /// here.
    pub fn from_record(record: &[u8; RECORD_LEN]) -> Self {
        let code = record[CODE];
        if !record.starts_with(&TAG) || record[CHECK] != !code {
            return Self::default();
        }
        Self::ALL.into_iter().find(|personality| *personality as u8 == code).unwrap_or_default()
    }

    pub const fn identities(self) -> Identities {
        match self {
            Self::Vp => Identities::VP,
            Self::Z3817a => Identities::Z3817A,
            Self::UtPlus => Identities::UT_PLUS,
            Self::VpSix => Identities::VP_SIX,
        }
    }

    pub const fn configuration(self) -> Configuration {
        match self {
            Self::Z3817a => Configuration::Z3817A,
            Self::Vp | Self::UtPlus | Self::VpSix => Configuration::FACTORY,
        }
    }
}

#[cfg(test)]
mod tests {
    use smartclock_gps::engine::ReceiverControl;

    use super::CHECK;
    use super::CODE;
    use super::Personality;
    use super::RECORD_LEN;
    use crate::emulator::Emulator;

    const ERASED: u8 = 0xff;
    /// The records as `bench/test_stm32boot.py` has them written.
    const RECORDS: [(&[u8; RECORD_LEN], Personality); 4] = [
        (b"ONCORE-MODEL\x00\xff\xff\xff", Personality::Vp),
        (b"ONCORE-MODEL\x01\xfe\xff\xff", Personality::Z3817a),
        (b"ONCORE-MODEL\x02\xfd\xff\xff", Personality::UtPlus),
        (b"ONCORE-MODEL\x03\xfc\xff\xff", Personality::VpSix),
    ];

    #[test]
    fn each_record_names_its_personality() {
        for (record, personality) in RECORDS {
            assert_eq!(Personality::from_record(record), personality);
        }
    }

    #[test]
    fn an_erased_page_is_the_vp() {
        assert_eq!(Personality::from_record(&[ERASED; RECORD_LEN]), Personality::Vp);
    }

    #[test]
    fn a_damaged_record_is_the_vp() {
        let (whole, _) = RECORDS[1];
        for at in 0..=CHECK {
            let mut record = *whole;
            record[at] ^= 1;
            assert_eq!(Personality::from_record(&record), Personality::Vp, "byte {at}");
        }
    }

    #[test]
    fn a_code_not_known_is_the_vp() {
        let (mut record, code) = (*RECORDS[0].0, RECORDS.len() as u8);
        record[CODE] = code;
        record[CHECK] = !code;
        assert_eq!(Personality::from_record(&record), Personality::Vp);
    }

    /// The engine takes each: `Emulator::start` panics on identities and
    /// a configuration that disagree.
    #[test]
    fn every_personality_starts() {
        let vp = Personality::Vp;
        let mut e = Box::new(Emulator::new(vp.identities(), vp.configuration(), ReceiverControl::Commanded));
        for (_, personality) in RECORDS {
            e.start(personality.identities(), personality.configuration(), ReceiverControl::Commanded);
        }
    }
}
