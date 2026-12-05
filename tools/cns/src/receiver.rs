//! The receiver on its serial port: queries and commands, each answered by
//! a message with the same ID, and the messages it streams.

use std::io;
use std::time::{Duration, Instant};

use smartclock_gps::oncore::{Deframer, Lengths, MessageId, encode};
use thiserror::Error;

use crate::events::Events;
use crate::m12::{self, CJ, HA, HN, MAX_FRAME, PositionStatus, SAVE_ALL, SAVED, SM, Setting, TraimStatus};
use crate::wire::DecodeError;

/// How long an answer, or a streamed message, may take.
pub(crate) const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);
const READ_SIZE: usize = 256;

/// The receiver's serial port.
pub(crate) trait Port {
    /// Bytes read, 0 if none came within the port's own timeout.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;

    fn write_all(&mut self, data: &[u8]) -> io::Result<()>;

    /// Drops what was received but not read, so the next answer is fresh.
    fn discard_input(&mut self) -> io::Result<()>;
}

impl Port for Box<dyn serialport::SerialPort> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match io::Read::read(self, buffer) {
            Err(error) if error.kind() == io::ErrorKind::TimedOut => Ok(0),
            other => other,
        }
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        io::Write::write_all(self, data)
    }

    fn discard_input(&mut self) -> io::Result<()> {
        self.clear(serialport::ClearBuffer::Input).map_err(io::Error::other)
    }
}

#[derive(Debug, Error)]
pub(crate) enum ReceiverError {
    #[error("serial port: {0}")]
    Io(#[from] io::Error),
    #[error("no {id} within {within:?}")]
    NoAnswer { id: MessageId, within: Duration },
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("events log: {0}")]
    Events(io::Error),
}

/// The receiver, with every command that changes it written to the events
/// log.
pub(crate) struct Receiver<P> {
    port: P,
    deframer: Deframer<MAX_FRAME, Lengths>,
    events: Events,
    timeout: Duration,
}

impl<P: Port> Receiver<P> {
    pub(crate) fn new(port: P, events: Events) -> Self {
        Self { port, deframer: Deframer::new(m12::frame_length), events, timeout: ANSWER_TIMEOUT }
    }

    #[cfg(test)]
    pub(crate) fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(crate) fn port(&self) -> &P {
        &self.port
    }

    /// The data of the next whole message `id`, waiting up to `within`.
    pub(crate) fn next(&mut self, id: MessageId, within: Duration) -> Result<Vec<u8>, ReceiverError> {
        let [data] = self.next_each([id], within)?;
        Ok(data)
    }

    /// The data of the next whole message of each of `ids`, in any order,
    /// waiting up to `within` for all of them.
    fn next_each<const N: usize>(
        &mut self,
        ids: [MessageId; N],
        within: Duration,
    ) -> Result<[Vec<u8>; N], ReceiverError> {
        let deadline = Instant::now() + within;
        let mut found: [Option<Vec<u8>>; N] = std::array::from_fn(|_| None);
        let mut buffer = [0; READ_SIZE];
        while Instant::now() < deadline {
            let count = self.port.read(&mut buffer)?;
            let mut chunk = &buffer[..count];
            while !chunk.is_empty() {
                let (taken, frame) = self.deframer.feed(chunk);
                chunk = &chunk[taken..];
                if let Some(Ok(frame)) = frame
                    && let Some(slot) = ids.iter().position(|&id| id == frame.id())
                {
                    found[slot] = Some(frame.data().to_vec());
                }
            }
            if found.iter().all(Option::is_some) {
                return Ok(found.map(Option::unwrap_or_default));
            }
        }
        let missing = ids.iter().zip(&found).find(|(_, data)| data.is_none()).map_or(ids[0], |(&id, _)| id);
        Err(ReceiverError::NoAnswer { id: missing, within })
    }

    fn transact(&mut self, id: MessageId, data: &[u8]) -> Result<Vec<u8>, ReceiverError> {
        let mut frame = [0; MAX_FRAME];
        let length = encode(id, data, &mut frame).map_err(io::Error::other)?;
        self.port.discard_input()?;
        self.deframer.reset();
        self.port.write_all(&frame[..length])?;
        self.next(id, self.timeout)
    }

    pub(crate) fn query<S: Setting>(&mut self) -> Result<S, ReceiverError> {
        let answer = self.transact(S::ID, &S::query())?;
        Ok(S::decode(&answer)?)
    }

    /// Sends `value` and returns the receiver's answer, logged with it.
    pub(crate) fn set<S: Setting>(&mut self, value: &S) -> Result<S, ReceiverError> {
        let answer = S::decode(&self.transact(S::ID, &value.encode())?)?;
        self.events
            .record(&format!("{} {} ({value}); answered {answer}", S::ID, S::MEANING))
            .map_err(ReceiverError::Events)?;
        Ok(answer)
    }

    /// `@@Sm` 1: every setting to nonvolatile memory.  True if saved.
    pub(crate) fn save(&mut self) -> Result<bool, ReceiverError> {
        let answer = self.transact(SM, &[SAVE_ALL])?;
        let saved = answer == [SAVED];
        self.events
            .record(&format!("{SM} save all; {}", if saved { "saved" } else { "NOT saved" }))
            .map_err(ReceiverError::Events)?;
        Ok(saved)
    }

    pub(crate) fn status(&mut self) -> Result<PositionStatus, ReceiverError> {
        Ok(PositionStatus::decode(&self.next(HA, self.timeout)?)?)
    }

    /// One second's `@@Ha` and `@@Hn`, which the receiver streams.
    pub(crate) fn status_and_traim(&mut self) -> Result<(PositionStatus, TraimStatus), ReceiverError> {
        let [ha, hn] = self.next_each([HA, HN], self.timeout)?;
        Ok((PositionStatus::decode(&ha)?, TraimStatus::decode(&hn)?))
    }

    pub(crate) fn identity(&mut self) -> Result<String, ReceiverError> {
        Ok(m12::receiver_id(&self.transact(CJ, &[])?))
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A scripted receiver: answers queries from its settings, applies
    //! commands, saves, and streams `@@Ha` and `@@Hn`.

    use std::collections::HashMap;

    use super::{CJ, HA, HN, MAX_FRAME, MessageId, Port, SAVE_ALL, SM, encode, io};
    use crate::m12::{AS, GD, HoldPosition, Position, QUERY_BYTE, Setting, tests::ha_data};

    const HELD: u16 = 0x8020;
    const NAVIGATING: u16 = 0xE080;

    pub(crate) struct FakePort {
        pub(crate) values: HashMap<MessageId, Vec<u8>>,
        pub(crate) holding: bool,
        pub(crate) held: Position,
        pub(crate) commands: Vec<MessageId>,
        pub(crate) saved: bool,
        pending: Vec<u8>,
    }

    impl FakePort {
        pub(crate) fn new(values: HashMap<MessageId, Vec<u8>>, holding: bool, held: Position) -> Self {
            Self { values, holding, held, commands: Vec::new(), saved: false, pending: Vec::new() }
        }

        fn push(&mut self, id: MessageId, data: &[u8]) {
            let mut out = [0; MAX_FRAME];
            let length = encode(id, data, &mut out).expect("fits");
            self.pending.extend_from_slice(&out[..length]);
        }
    }

    impl Port for FakePort {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if self.pending.is_empty() {
                let status = if self.holding { HELD } else { NAVIGATING };
                let held = self.held;
                self.push(HA, &ha_data(status, held));
                let mut hn = vec![1, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0];
                hn.extend([0; 60]);
                self.push(HN, &hn);
            }
            let count = buffer.len().min(self.pending.len());
            buffer[..count].copy_from_slice(&self.pending[..count]);
            self.pending.drain(..count);
            Ok(count)
        }

        fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
            let id = MessageId::new([data[2], data[3]]);
            let body = &data[4..data.len() - 3];
            let query = !body.is_empty() && body.iter().all(|&b| b == QUERY_BYTE);
            if id == SM {
                self.saved = body == [SAVE_ALL];
                self.commands.push(id);
                self.push(id, &[u8::from(self.saved)]);
            } else if id == CJ {
                self.push(id, &[b'X'; MAX_FRAME - 7]);
            } else {
                if !query {
                    self.commands.push(id);
                    if id == GD {
                        self.holding = body == [1];
                    }
                    if id == AS {
                        self.held = HoldPosition::decode(body).expect("good @@As").0;
                    }
                    self.values.insert(id, body.to_vec());
                }
                let answer = self.values[&id].clone();
                self.push(id, &answer);
            }
            Ok(())
        }

        fn discard_input(&mut self) -> io::Result<()> {
            self.pending.clear();
            Ok(())
        }
    }
}
