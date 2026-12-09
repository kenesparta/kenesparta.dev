//! RFC 3339 date-times, section 5.6 of the RFC.

use std::fmt;

use thiserror::Error;

use crate::DateTime;

/// Why a text is not an RFC 3339 date-time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ParseError {
    /// The text does not have the RFC's shape.
    #[error("expected {expected} at byte {at}")]
    Unexpected {
        /// What the RFC has in this place.
        expected: &'static str,
        /// The offset of the first byte that does not fit, or the length of the
        /// text when it ends too soon.
        at: usize,
    },
    /// The shape is right, but the value does not exist or cannot be held.
    #[error("the {0} is out of range")]
    OutOfRange(Component),
}

/// The part of a date-time that a [`ParseError::OutOfRange`] is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Component {
    /// No such day, or an instant that falls outside the years 0000 to 9999 once
    /// it is converted to UTC.
    Date,
    /// No such time of day. Second 60 exists only at 23:59 UTC.
    Time,
    /// More than 23 hours or 59 minutes.
    Offset,
}

impl fmt::Display for Component {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(match self {
            Self::Date => "date",
            Self::Time => "time",
            Self::Offset => "offset",
        })
    }
}

pub(crate) fn parse(text: &str) -> Result<DateTime, ParseError> {
    let mut cursor = Cursor {
        bytes: text.as_bytes(),
        at: 0,
    };

    let year = cursor.number(4)?;
    cursor.expect("`-`", |byte| byte == b'-')?;
    let month = cursor.number(2)?;
    cursor.expect("`-`", |byte| byte == b'-')?;
    let day = cursor.number(2)?;
    cursor.expect("`T`", |byte| matches!(byte, b'T' | b't' | b' '))?;
    let hour = cursor.number(2)?;
    cursor.expect("`:`", |byte| byte == b':')?;
    let minute = cursor.number(2)?;
    cursor.expect("`:`", |byte| byte == b':')?;
    let second = cursor.number(2)?;
    let nanosecond = cursor.fraction()?;
    let offset = cursor.offset()?;
    if cursor.at < cursor.bytes.len() {
        return Err(cursor.unexpected("the end"));
    }

    // Values are checked only now, so that a wrong shape is always reported as
    // one, whatever the numbers before it say.
    let midnight = DateTime::from_ymd_hms(year, month, day, 0, 0, 0)
        .ok_or(ParseError::OutOfRange(Component::Date))?;
    if hour > 23 || minute > 59 || second > 60 {
        return Err(ParseError::OutOfRange(Component::Time));
    }
    let offset = offset
        .seconds()
        .ok_or(ParseError::OutOfRange(Component::Offset))?;
    let seconds = midnight.timestamp() + i64::from(hour * 3_600 + minute * 60 + second.min(59));
    let instant = DateTime::from_timestamp(seconds - offset, nanosecond)
        .ok_or(ParseError::OutOfRange(Component::Date))?;
    if second == 60 && (instant.hour(), instant.minute()) != (23, 59) {
        return Err(ParseError::OutOfRange(Component::Time));
    }
    Ok(instant)
}

pub(crate) fn write(instant: DateTime, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let date = instant.date();
    write!(
        f,
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        date.year,
        date.month,
        date.day,
        instant.hour(),
        instant.minute(),
        instant.second(),
    )?;
    match instant.nanosecond() {
        0 => {}
        nanos if nanos.is_multiple_of(1_000_000) => write!(f, ".{:03}", nanos / 1_000_000)?,
        nanos if nanos.is_multiple_of(1_000) => write!(f, ".{:06}", nanos / 1_000)?,
        nanos => write!(f, ".{nanos:09}")?,
    }
    f.write_str("+00:00")
}

/// Reads bytes, not chars: everything the RFC allows is ASCII, so a byte of a
/// longer character never matches.
struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn unexpected(&self, expected: &'static str) -> ParseError {
        ParseError::Unexpected {
            expected,
            at: self.at,
        }
    }

    fn next_if(&mut self, accept: impl FnOnce(u8) -> bool) -> Option<u8> {
        let byte = self
            .bytes
            .get(self.at)
            .copied()
            .filter(|byte| accept(*byte))?;
        self.at += 1;
        Some(byte)
    }

    fn expect(
        &mut self,
        expected: &'static str,
        accept: impl FnOnce(u8) -> bool,
    ) -> Result<u8, ParseError> {
        self.next_if(accept)
            .ok_or_else(|| self.unexpected(expected))
    }

    fn digit(&mut self) -> Result<u32, ParseError> {
        let byte = self.expect("a digit", |byte| byte.is_ascii_digit())?;
        Ok(u32::from(byte - b'0'))
    }

    /// `width` is at most 4, so the number fits.
    fn number(&mut self, width: usize) -> Result<u32, ParseError> {
        let mut number = 0;
        for _ in 0..width {
            number = number * 10 + self.digit()?;
        }
        Ok(number)
    }

    /// The nanoseconds of an optional `.` and one or more digits.
    fn fraction(&mut self) -> Result<u32, ParseError> {
        if self.next_if(|byte| byte == b'.').is_none() {
            return Ok(0);
        }
        let mut place = 100_000_000;
        let mut nanosecond = self.digit()? * place;
        while let Some(byte) = self.next_if(|byte| byte.is_ascii_digit()) {
            // Zero from the tenth digit on, which drops the rest.
            place /= 10;
            nanosecond += u32::from(byte - b'0') * place;
        }
        Ok(nanosecond)
    }

    fn offset(&mut self) -> Result<Offset, ParseError> {
        let sign = match self.expect("`Z`, `+` or `-`", |byte| {
            matches!(byte, b'Z' | b'z' | b'+' | b'-')
        })? {
            b'+' => 1,
            b'-' => -1,
            _ => return Ok(Offset::default()),
        };
        let hours = self.number(2)?;
        self.expect("`:`", |byte| byte == b':')?;
        let minutes = self.number(2)?;
        Ok(Offset {
            sign,
            hours,
            minutes,
        })
    }
}

/// An offset as written, its range not checked yet. The default is UTC.
#[derive(Default)]
struct Offset {
    sign: i64,
    hours: u32,
    minutes: u32,
}

impl Offset {
    /// Seconds to subtract from the local time to get UTC.
    fn seconds(&self) -> Option<i64> {
        (self.hours <= 23 && self.minutes <= 59)
            .then(|| self.sign * i64::from(self.hours * 3_600 + self.minutes * 60))
    }
}
