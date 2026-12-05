//! Field-by-field reading and writing of a message's data, big-endian as
//! the Oncore sends it (M12+ User's Guide rev 6.X, chapter 5).

use smartclock_gps::oncore::MessageId;
use thiserror::Error;

/// Why a message's data could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub(crate) enum DecodeError {
    /// The data ended before its last field.
    #[error("{id}: data ends before its {field}")]
    Short { id: MessageId, field: &'static str },
    /// Bytes are left after the last field.
    #[error("{id}: {extra} bytes after its last field")]
    Long { id: MessageId, extra: usize },
    /// A field holds a value the manual does not define.
    #[error("{id}: {field} {value} is not a defined value")]
    Value { id: MessageId, field: &'static str, value: i64 },
}

/// Reads one message's fields in order.
#[derive(Debug)]
pub(crate) struct Reader<'a> {
    id: MessageId,
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(id: MessageId, data: &'a [u8]) -> Self {
        Self { id, data }
    }

    pub(crate) fn bytes<const N: usize>(&mut self, field: &'static str) -> Result<[u8; N], DecodeError> {
        let (head, rest) =
            self.data.split_first_chunk::<N>().ok_or(DecodeError::Short { id: self.id, field })?;
        self.data = rest;
        Ok(*head)
    }

    pub(crate) fn u8(&mut self, field: &'static str) -> Result<u8, DecodeError> {
        self.bytes::<1>(field).map(u8::from_be_bytes)
    }

    pub(crate) fn i8(&mut self, field: &'static str) -> Result<i8, DecodeError> {
        self.bytes::<1>(field).map(i8::from_be_bytes)
    }

    pub(crate) fn u16(&mut self, field: &'static str) -> Result<u16, DecodeError> {
        self.bytes::<2>(field).map(u16::from_be_bytes)
    }

    pub(crate) fn i16(&mut self, field: &'static str) -> Result<i16, DecodeError> {
        self.bytes::<2>(field).map(i16::from_be_bytes)
    }

    pub(crate) fn u32(&mut self, field: &'static str) -> Result<u32, DecodeError> {
        self.bytes::<4>(field).map(u32::from_be_bytes)
    }

    pub(crate) fn i32(&mut self, field: &'static str) -> Result<i32, DecodeError> {
        self.bytes::<4>(field).map(i32::from_be_bytes)
    }

    pub(crate) fn invalid(&self, field: &'static str, value: impl Into<i64>) -> DecodeError {
        DecodeError::Value { id: self.id, field, value: value.into() }
    }

    /// Ends the message: an error if bytes are left.
    pub(crate) fn finish(self) -> Result<(), DecodeError> {
        if self.data.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Long { id: self.id, extra: self.data.len() })
        }
    }
}

/// Writes one message's fields in order.
#[derive(Debug, Default)]
pub(crate) struct Writer(Vec<u8>);

impl Writer {
    pub(crate) fn u8(&mut self, value: u8) -> &mut Self {
        self.0.push(value);
        self
    }

    pub(crate) fn u16(&mut self, value: u16) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub(crate) fn u32(&mut self, value: u32) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub(crate) fn i32(&mut self, value: i32) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{DecodeError, MessageId, Reader, Writer};

    const ID: MessageId = MessageId::new(*b"Zz");

    #[test]
    fn reads_fields_in_order_and_requires_the_end() {
        let data = [0x01, 0xFF, 0xFE, 0x00, 0x00, 0x01, 0x00, 0x09];
        let mut reader = Reader::new(ID, &data);
        assert_eq!(reader.u8("a"), Ok(1));
        assert_eq!(reader.i16("b"), Ok(-2));
        assert_eq!(reader.u32("c"), Ok(256));
        assert_eq!(reader.u8("d"), Ok(9));
        assert_eq!(reader.finish(), Ok(()));
    }

    #[test]
    fn short_and_long_data_are_errors() {
        assert_eq!(Reader::new(ID, &[1]).u16("x"), Err(DecodeError::Short { id: ID, field: "x" }));
        assert_eq!(Reader::new(ID, &[1, 2]).finish(), Err(DecodeError::Long { id: ID, extra: 2 }));
    }

    #[test]
    fn writes_big_endian() {
        let mut writer = Writer::default();
        writer.u8(1).u16(0x0203).u32(0x0405_0607).i32(-1);
        assert_eq!(writer.into_bytes(), [1, 2, 3, 4, 5, 6, 7, 0xFF, 0xFF, 0xFF, 0xFF]);
    }
}
