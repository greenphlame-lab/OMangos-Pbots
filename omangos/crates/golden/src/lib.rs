//! Golden packet-capture fixtures and parity comparison for protocol tests.
//!
//! The faithful port is verified against the C++ reference server's wire output: a scenario is
//! captured once from the reference (via its `PacketLog`), stored as a fixture, then replayed against
//! the Rust server and compared byte-for-byte. Some fields are *volatile* — random SRP keys, session
//! tokens, timestamps, RNG-seeded values — and must not be compared; in a fixture those bytes are
//! written as `??` wildcards.
//!
//! This crate is the storage-and-comparison core: a [`Capture`] of directional [`ExpectedFrame`]s,
//! parsed from a human-readable (git-diffable) text format, and [`Capture::compare`] against the
//! [`ActualFrame`]s a replay produced. The capture-from-reference and replay-against-server *drivers*
//! live with the servers that own them (realmd first), since they need running processes.
//!
//! ## Fixture format
//!
//! One frame per line: a direction token (`c2s` or `s2c`) followed by space-separated bytes, each a
//! two-digit hex pair or `??` for a volatile byte. Blank lines and `#` comments are ignored.
//!
//! ```text
//! # logon challenge: server B (32 bytes) and salt are deterministic here, but B would be ?? in
//! # a real SRP capture.
//! c2s 00 03 1f 00 57 6f 57 00
//! s2c 00 00 ?? ?? ?? ??
//! ```

#![warn(missing_docs)]

use std::fmt;

/// The direction a frame travels in a captured exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Client → server (a request the harness replays).
    ClientToServer,
    /// Server → client (a response the harness compares against the golden bytes).
    ServerToClient,
}

impl Direction {
    /// The lower-case fixture token for this direction.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::ClientToServer => "c2s",
            Self::ServerToClient => "s2c",
        }
    }

    /// Parses a direction token (case-insensitive), or `None` if unrecognized.
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token.to_ascii_lowercase().as_str() {
            "c2s" => Some(Self::ClientToServer),
            "s2c" => Some(Self::ServerToClient),
            _ => None,
        }
    }
}

/// One byte of an expected frame: `Some(byte)` must match exactly, `None` is a volatile wildcard.
pub type MaskedByte = Option<u8>;

/// One frame of a golden capture: a direction and its expected (possibly wildcarded) bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedFrame {
    /// Which way the frame travels.
    pub direction: Direction,
    /// Expected bytes; `None` entries are volatile wildcards.
    pub bytes: Vec<MaskedByte>,
}

/// One frame actually produced during a replay (fully concrete bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActualFrame {
    /// Which way the frame travelled.
    pub direction: Direction,
    /// The concrete bytes observed.
    pub bytes: Vec<u8>,
}

impl ActualFrame {
    /// Convenience constructor.
    #[must_use]
    pub fn new(direction: Direction, bytes: Vec<u8>) -> Self {
        Self { direction, bytes }
    }
}

/// A golden capture: the expected sequence of frames for one scenario.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Capture {
    /// The expected frames, in order.
    pub frames: Vec<ExpectedFrame>,
}

/// Error parsing a fixture's text format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    /// A line's first token was not a valid direction.
    #[error("line {line}: `{token}` is not a direction (expected `c2s` or `s2c`)")]
    Direction {
        /// 1-based line number.
        line: usize,
        /// The offending token.
        token: String,
    },
    /// A byte token was neither a two-digit hex pair nor `??`.
    #[error("line {line}: `{token}` is not a hex byte or `??`")]
    Byte {
        /// 1-based line number.
        line: usize,
        /// The offending token.
        token: String,
    },
}

/// A way in which a replay's frames differed from the golden capture.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Mismatch {
    /// The replay produced a different number of frames than expected.
    #[error("frame count mismatch: expected {expected}, got {actual}")]
    FrameCount {
        /// Expected frame count.
        expected: usize,
        /// Actual frame count.
        actual: usize,
    },
    /// A frame travelled in the wrong direction.
    #[error("frame {frame}: direction mismatch: expected {expected}, got {actual}", expected = expected.token(), actual = actual.token())]
    Direction {
        /// 0-based frame index.
        frame: usize,
        /// Expected direction.
        expected: Direction,
        /// Actual direction.
        actual: Direction,
    },
    /// A frame had a different length than expected.
    #[error("frame {frame}: length mismatch: expected {expected} byte(s), got {actual}")]
    Length {
        /// 0-based frame index.
        frame: usize,
        /// Expected length.
        expected: usize,
        /// Actual length.
        actual: usize,
    },
    /// A non-wildcard byte differed.
    #[error("frame {frame} byte {offset}: expected {expected:#04x}, got {actual:#04x}")]
    Byte {
        /// 0-based frame index.
        frame: usize,
        /// 0-based byte offset within the frame.
        offset: usize,
        /// Expected byte.
        expected: u8,
        /// Actual byte.
        actual: u8,
    },
}

impl Capture {
    /// Parses a capture from the fixture text format.
    ///
    /// # Errors
    /// Returns [`ParseError`] if a line has an invalid direction or byte token.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut frames = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            let mut tokens = line.split_whitespace();
            // `line` is non-empty, so there is at least one token.
            let direction_token = tokens.next().unwrap_or_default();
            let direction =
                Direction::parse(direction_token).ok_or_else(|| ParseError::Direction {
                    line: index + 1,
                    token: direction_token.to_owned(),
                })?;
            let mut bytes = Vec::new();
            for token in tokens {
                bytes.push(parse_byte(token).ok_or_else(|| ParseError::Byte {
                    line: index + 1,
                    token: token.to_owned(),
                })?);
            }
            frames.push(ExpectedFrame { direction, bytes });
        }
        Ok(Self { frames })
    }

    /// Compares the replay's `actual` frames against this golden capture, ignoring wildcard bytes.
    ///
    /// # Errors
    /// Returns the first [`Mismatch`] found (frame count, direction, length, or a differing byte).
    pub fn compare(&self, actual: &[ActualFrame]) -> Result<(), Mismatch> {
        if self.frames.len() != actual.len() {
            return Err(Mismatch::FrameCount {
                expected: self.frames.len(),
                actual: actual.len(),
            });
        }
        for (frame, (expected, got)) in self.frames.iter().zip(actual).enumerate() {
            if expected.direction != got.direction {
                return Err(Mismatch::Direction {
                    frame,
                    expected: expected.direction,
                    actual: got.direction,
                });
            }
            if expected.bytes.len() != got.bytes.len() {
                return Err(Mismatch::Length {
                    frame,
                    expected: expected.bytes.len(),
                    actual: got.bytes.len(),
                });
            }
            for (offset, (expected_byte, actual_byte)) in
                expected.bytes.iter().zip(&got.bytes).enumerate()
            {
                if let Some(expected_byte) = expected_byte
                    && expected_byte != actual_byte
                {
                    return Err(Mismatch::Byte {
                        frame,
                        offset,
                        expected: *expected_byte,
                        actual: *actual_byte,
                    });
                }
            }
        }
        Ok(())
    }
}

impl fmt::Display for Capture {
    /// Renders the capture back to the fixture text format (round-trips with [`Capture::parse`]).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for frame in &self.frames {
            f.write_str(frame.direction.token())?;
            for byte in &frame.bytes {
                match byte {
                    Some(byte) => write!(f, " {byte:02x}")?,
                    None => f.write_str(" ??")?,
                }
            }
            writeln!(f)?;
        }
        Ok(())
    }
}

/// Removes a trailing `#` comment from a line.
fn strip_comment(line: &str) -> &str {
    line.split_once('#').map_or(line, |(before, _)| before)
}

/// Parses a single fixture byte token: a two-hex-digit pair or `??` (wildcard).
fn parse_byte(token: &str) -> Option<MaskedByte> {
    if token == "??" {
        Some(None)
    } else if token.len() == 2 {
        u8::from_str_radix(token, 16).ok().map(Some)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{ActualFrame, Capture, Direction, Mismatch, ParseError};

    fn actual(direction: Direction, bytes: &[u8]) -> ActualFrame {
        ActualFrame::new(direction, bytes.to_vec())
    }

    #[test]
    fn parses_and_round_trips_the_fixture_format() {
        // Arrange
        let fixture = "# a scenario\nc2s 00 03 1f\ns2c 00 ?? ff\n";

        // Act
        let capture = Capture::parse(fixture).expect("valid fixture");

        // Assert: two frames, the wildcard preserved, and Display round-trips (minus the comment).
        assert_eq!(capture.frames.len(), 2);
        let second = capture.frames.get(1).expect("two frames");
        assert_eq!(second.bytes.get(1).copied(), Some(None), "?? is a wildcard");
        assert_eq!(capture.to_string(), "c2s 00 03 1f\ns2c 00 ?? ff\n");
    }

    #[test]
    fn parse_rejects_a_bad_direction() {
        let error = Capture::parse("xyz 00").expect_err("bad direction");
        assert!(matches!(error, ParseError::Direction { line: 1, .. }));
    }

    #[test]
    fn parse_rejects_a_bad_byte_token() {
        let error = Capture::parse("c2s 00 zz").expect_err("bad byte");
        assert!(matches!(error, ParseError::Byte { line: 1, .. }));
    }

    #[test]
    fn identical_frames_compare_equal() {
        let capture = Capture::parse("c2s 01 02\ns2c 0a 0b").expect("valid");
        let replay = [
            actual(Direction::ClientToServer, &[0x01, 0x02]),
            actual(Direction::ServerToClient, &[0x0a, 0x0b]),
        ];
        assert_eq!(capture.compare(&replay), Ok(()));
    }

    #[test]
    fn wildcard_byte_is_ignored() {
        // The middle byte differs but is masked, so the comparison still passes.
        let capture = Capture::parse("s2c 01 ?? 03").expect("valid");
        let replay = [actual(Direction::ServerToClient, &[0x01, 0xff, 0x03])];
        assert_eq!(capture.compare(&replay), Ok(()));
    }

    #[test]
    fn a_differing_non_wildcard_byte_is_reported() {
        let capture = Capture::parse("s2c 01 02 03").expect("valid");
        let replay = [actual(Direction::ServerToClient, &[0x01, 0x99, 0x03])];
        assert_eq!(
            capture.compare(&replay),
            Err(Mismatch::Byte {
                frame: 0,
                offset: 1,
                expected: 0x02,
                actual: 0x99,
            })
        );
    }

    #[test]
    fn a_wrong_length_is_reported() {
        let capture = Capture::parse("s2c 01 02 03").expect("valid");
        let replay = [actual(Direction::ServerToClient, &[0x01, 0x02])];
        assert_eq!(
            capture.compare(&replay),
            Err(Mismatch::Length {
                frame: 0,
                expected: 3,
                actual: 2,
            })
        );
    }

    #[test]
    fn a_wrong_direction_is_reported() {
        let capture = Capture::parse("s2c 01").expect("valid");
        let replay = [actual(Direction::ClientToServer, &[0x01])];
        assert!(matches!(
            capture.compare(&replay),
            Err(Mismatch::Direction { frame: 0, .. })
        ));
    }

    #[test]
    fn a_wrong_frame_count_is_reported() {
        let capture = Capture::parse("s2c 01").expect("valid");
        assert_eq!(
            capture.compare(&[]),
            Err(Mismatch::FrameCount {
                expected: 1,
                actual: 0,
            })
        );
    }
}
