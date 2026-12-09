//! `strftime`-style formats, checked once and then infallible.

use std::fmt::{self, Write};

use thiserror::Error;

use crate::DateTime;

/// A checked `strftime`-style pattern for [`DateTime::format`].
///
/// | Specifier | Writes | Example |
/// |---|---|---|
/// | `%Y` | year, 4 digits | `2026` |
/// | `%m` `%d` | month, day, 2 digits | `07` `05` |
/// | `%e` | day, padded with a space | ` 5` |
/// | `%j` | day of the year, 3 digits | `186` |
/// | `%B` `%b` | month name, full or 3 letters | `July` `Jul` |
/// | `%A` `%a` | weekday name, full or 3 letters | `Sunday` `Sun` |
/// | `%H` `%M` `%S` | hour, minute, second, 2 digits | `09` `03` `07` |
/// | `%F` | `%Y-%m-%d` | `2026-07-05` |
/// | `%T` | `%H:%M:%S` | `09:03:07` |
/// | `%%` | a percent sign | `%` |
///
/// Names are in English. A specifier writes what it does in `chrono`.
///
/// A constant pattern is checked by the compiler:
///
/// ```
/// use utc_time::{DateTime, Format};
///
/// const LONG_DATE: Format = match Format::parse("%B %d, %Y") {
///     Ok(format) => format,
///     Err(_) => panic!("LONG_DATE is not a valid format"),
/// };
/// assert_eq!(DateTime::UNIX_EPOCH.format(LONG_DATE).to_string(), "January 01, 1970");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format<'a> {
    pattern: &'a str,
}

/// Why a pattern is not a [`Format`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FormatError {
    /// A `%` is followed by something that is not in the table of [`Format`].
    #[error("unknown specifier at byte {at}")]
    UnknownSpecifier {
        /// The offset of the `%`.
        at: usize,
    },
    /// The pattern ends in a lone `%`. A literal one is written `%%`.
    #[error("the pattern ends in a lone `%`")]
    TrailingPercent,
}

impl<'a> Format<'a> {
    /// Checks `pattern`, so that formatting with it cannot fail.
    ///
    /// # Errors
    ///
    /// [`FormatError::UnknownSpecifier`] for a `%` followed by anything that is
    /// not in the table above, and [`FormatError::TrailingPercent`] for one
    /// followed by nothing.
    pub const fn parse(pattern: &'a str) -> Result<Self, FormatError> {
        let bytes = pattern.as_bytes();
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] != b'%' {
                at += 1;
                continue;
            }
            if at + 1 == bytes.len() {
                return Err(FormatError::TrailingPercent);
            }
            if Specifier::from_byte(bytes[at + 1]).is_none() {
                return Err(FormatError::UnknownSpecifier { at });
            }
            at += 2;
        }
        Ok(Self { pattern })
    }

    pub(crate) fn write(self, instant: DateTime, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut rest = self.pattern;
        while let Some((literal, specifier)) = rest.split_once('%') {
            f.write_str(literal)?;
            let mut chars = specifier.chars();
            // `parse` let only known specifiers through, all of them ASCII.
            if let Some(specifier) = chars
                .next()
                .and_then(|letter| u8::try_from(letter).ok())
                .and_then(Specifier::from_byte)
            {
                specifier.write(instant, f)?;
            }
            rest = chars.as_str();
        }
        f.write_str(rest)
    }
}

#[derive(Clone, Copy)]
enum Specifier {
    Year,
    Month,
    Day,
    SpacePaddedDay,
    DayOfYear,
    MonthName,
    ShortMonthName,
    WeekdayName,
    ShortWeekdayName,
    Hour,
    Minute,
    Second,
    IsoDate,
    IsoTime,
    Percent,
}

impl Specifier {
    const fn from_byte(letter: u8) -> Option<Self> {
        Some(match letter {
            b'Y' => Self::Year,
            b'm' => Self::Month,
            b'd' => Self::Day,
            b'e' => Self::SpacePaddedDay,
            b'j' => Self::DayOfYear,
            b'B' => Self::MonthName,
            b'b' => Self::ShortMonthName,
            b'A' => Self::WeekdayName,
            b'a' => Self::ShortWeekdayName,
            b'H' => Self::Hour,
            b'M' => Self::Minute,
            b'S' => Self::Second,
            b'F' => Self::IsoDate,
            b'T' => Self::IsoTime,
            b'%' => Self::Percent,
            _ => return None,
        })
    }

    fn write(self, instant: DateTime, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let date = instant.date();
        match self {
            Self::Year => write!(f, "{:04}", date.year),
            Self::Month => write!(f, "{:02}", date.month),
            Self::Day => write!(f, "{:02}", date.day),
            Self::SpacePaddedDay => write!(f, "{:2}", date.day),
            Self::DayOfYear => write!(f, "{:03}", instant.ordinal()),
            Self::MonthName => f.write_str(date.month_name()),
            Self::ShortMonthName => f.write_str(abbreviated(date.month_name())),
            Self::WeekdayName => f.write_str(instant.weekday().name()),
            Self::ShortWeekdayName => f.write_str(abbreviated(instant.weekday().name())),
            Self::Hour => write!(f, "{:02}", instant.hour()),
            Self::Minute => write!(f, "{:02}", instant.minute()),
            Self::Second => write!(f, "{:02}", instant.second()),
            Self::IsoDate => write!(f, "{:04}-{:02}-{:02}", date.year, date.month, date.day),
            Self::IsoTime => write!(
                f,
                "{:02}:{:02}:{:02}",
                instant.hour(),
                instant.minute(),
                instant.second()
            ),
            Self::Percent => f.write_char('%'),
        }
    }
}

/// Every English month and weekday name abbreviates to its first three letters.
fn abbreviated(name: &'static str) -> &'static str {
    name.get(..3).unwrap_or(name)
}

pub(crate) fn rfc2822(instant: DateTime) -> String {
    let date = instant.date();
    format!(
        "{}, {} {} {:04} {:02}:{:02}:{:02} +0000",
        abbreviated(instant.weekday().name()),
        date.day,
        abbreviated(date.month_name()),
        date.year,
        instant.hour(),
        instant.minute(),
        instant.second(),
    )
}
