use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use crate::calendar::{DAY_COUNT, Date, UNIX_EPOCH_DAY, Weekday};
use crate::clock;
use crate::format::{self, Format};
use crate::rfc3339::{self, ParseError};

const SECONDS_PER_DAY: u32 = 86_400;
const NANOS_PER_SECOND: u32 = 1_000_000_000;
const MICROS_PER_SECOND: i64 = 1_000_000;

/// An instant in UTC, from 0000-01-01T00:00:00 to 9999-12-31T23:59:59.999999999.
///
/// [`Display`](fmt::Display) writes RFC 3339 and [`FromStr`] reads it.
// The field order is the chronological order, which the derived `Ord` relies on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DateTime {
    /// Days since 0000-01-01, below `DAY_COUNT`.
    day_number: u32,
    /// Below `SECONDS_PER_DAY`.
    second_of_day: u32,
    /// Below `NANOS_PER_SECOND`.
    nanosecond: u32,
}

impl DateTime {
    /// 1970-01-01T00:00:00.
    pub const UNIX_EPOCH: Self = Self {
        day_number: UNIX_EPOCH_DAY,
        second_of_day: 0,
        nanosecond: 0,
    };

    /// The earliest instant: 0000-01-01T00:00:00.
    pub const MIN: Self = Self {
        day_number: 0,
        second_of_day: 0,
        nanosecond: 0,
    };

    /// The latest instant: 9999-12-31T23:59:59.999999999.
    pub const MAX: Self = Self {
        day_number: DAY_COUNT - 1,
        second_of_day: SECONDS_PER_DAY - 1,
        nanosecond: NANOS_PER_SECOND - 1,
    };

    /// The current time, from the system clock or, in a browser, from
    /// `Date.now()`. A clock set outside 1970 to 9999 reads as the nearer end.
    #[must_use]
    pub fn now() -> Self {
        Self::UNIX_EPOCH
            .checked_add(clock::since_unix_epoch())
            .unwrap_or(Self::MAX)
    }

    /// The instant `seconds` after the Unix epoch, plus `nanosecond`. Negative
    /// seconds are before 1970, and the nanoseconds still count forward.
    ///
    /// `None` when the instant is outside the years 0000 to 9999 or `nanosecond`
    /// is a whole second or more.
    #[must_use]
    pub fn from_timestamp(seconds: i64, nanosecond: u32) -> Option<Self> {
        let days = seconds.div_euclid(i64::from(SECONDS_PER_DAY));
        let second_of_day = seconds.rem_euclid(i64::from(SECONDS_PER_DAY));
        let day_number = u32::try_from(days + i64::from(UNIX_EPOCH_DAY)).ok()?;
        if day_number >= DAY_COUNT || nanosecond >= NANOS_PER_SECOND {
            return None;
        }
        Some(Self {
            day_number,
            second_of_day: u32::try_from(second_of_day).ok()?,
            nanosecond,
        })
    }

    /// The instant `micros` microseconds after the Unix epoch, or before it when
    /// negative. `None` outside the years 0000 to 9999.
    #[must_use]
    pub fn from_timestamp_micros(micros: i64) -> Option<Self> {
        let nanosecond = u32::try_from(micros.rem_euclid(MICROS_PER_SECOND)).ok()? * 1_000;
        Self::from_timestamp(micros.div_euclid(MICROS_PER_SECOND), nanosecond)
    }

    /// The instant at this date and time of day in UTC. `None` when the date
    /// does not exist, the year is past 9999 or the time is past 23:59:59.
    #[must_use]
    pub fn from_ymd_hms(
        year: u32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Option<Self> {
        let day_number = Date { year, month, day }.to_day_number()?;
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        Some(Self {
            day_number,
            second_of_day: hour * 3_600 + minute * 60 + second,
            nanosecond: 0,
        })
    }

    /// Reads an RFC 3339 date-time and converts it to UTC.
    ///
    /// The date and time may be separated by `T`, `t` or a space. Digits of the
    /// fraction past the ninth are dropped. A leap second (`23:59:60` in UTC)
    /// reads as the second before it, as Unix time has no room for it.
    ///
    /// # Errors
    ///
    /// [`ParseError::Unexpected`] when the text does not have the RFC's shape, and
    /// [`ParseError::OutOfRange`] when it names a date, time or offset that does
    /// not exist, or an instant outside the years 0000 to 9999.
    pub fn parse_from_rfc3339(text: &str) -> Result<Self, ParseError> {
        rfc3339::parse(text)
    }

    /// Whole seconds since the Unix epoch, rounded down; negative before 1970.
    #[must_use]
    pub fn timestamp(self) -> i64 {
        (i64::from(self.day_number) - i64::from(UNIX_EPOCH_DAY)) * i64::from(SECONDS_PER_DAY)
            + i64::from(self.second_of_day)
    }

    /// Whole microseconds since the Unix epoch, rounded down; negative before
    /// 1970.
    #[must_use]
    pub fn timestamp_micros(self) -> i64 {
        self.timestamp() * MICROS_PER_SECOND + i64::from(self.nanosecond / 1_000)
    }

    /// The year, 0 to 9999.
    #[must_use]
    pub fn year(self) -> u32 {
        self.date().year
    }

    /// The month, 1 to 12.
    #[must_use]
    pub fn month(self) -> u32 {
        self.date().month
    }

    /// The day of the month, from 1.
    #[must_use]
    pub fn day(self) -> u32 {
        self.date().day
    }

    /// The day of the year, from 1.
    #[must_use]
    pub fn ordinal(self) -> u32 {
        let new_year = Date {
            year: self.year(),
            month: 1,
            day: 1,
        };
        self.day_number - new_year.to_day_number().unwrap_or_default() + 1
    }

    /// The day of the week.
    #[must_use]
    pub fn weekday(self) -> Weekday {
        Weekday::from_day_number(self.day_number)
    }

    /// The hour, 0 to 23.
    #[must_use]
    pub fn hour(self) -> u32 {
        self.second_of_day / 3_600
    }

    /// The minute, 0 to 59.
    #[must_use]
    pub fn minute(self) -> u32 {
        self.second_of_day / 60 % 60
    }

    /// The second, 0 to 59.
    #[must_use]
    pub fn second(self) -> u32 {
        self.second_of_day % 60
    }

    /// The nanoseconds since the last whole second.
    #[must_use]
    pub fn nanosecond(self) -> u32 {
        self.nanosecond
    }

    /// `None` when the result is past the year 9999.
    #[must_use]
    pub fn checked_add(self, duration: Duration) -> Option<Self> {
        let nanos = self.nanosecond + duration.subsec_nanos();
        let seconds = self
            .timestamp()
            .checked_add_unsigned(duration.as_secs())?
            .checked_add(i64::from(nanos / NANOS_PER_SECOND))?;
        Self::from_timestamp(seconds, nanos % NANOS_PER_SECOND)
    }

    /// `None` when the result is before the year 0000.
    #[must_use]
    pub fn checked_sub(self, duration: Duration) -> Option<Self> {
        let nanos = self.nanosecond + NANOS_PER_SECOND - duration.subsec_nanos();
        let borrowed = 1 - i64::from(nanos / NANOS_PER_SECOND);
        let seconds = self
            .timestamp()
            .checked_sub_unsigned(duration.as_secs())?
            .checked_sub(borrowed)?;
        Self::from_timestamp(seconds, nanos % NANOS_PER_SECOND)
    }

    /// The time elapsed from `earlier` to `self`. `None` when `earlier` is the
    /// later of the two.
    #[must_use]
    pub fn duration_since(self, earlier: Self) -> Option<Duration> {
        let nanos = self.nanosecond + NANOS_PER_SECOND - earlier.nanosecond;
        let borrowed = 1 - i64::from(nanos / NANOS_PER_SECOND);
        let seconds = u64::try_from(self.timestamp() - earlier.timestamp() - borrowed).ok()?;
        Some(Duration::new(seconds, nanos % NANOS_PER_SECOND))
    }

    /// RFC 3339 with the offset written `+00:00`, e.g.
    /// `2026-07-21T00:00:00+00:00`. A fraction appears only when there is one,
    /// with 3, 6 or 9 digits.
    #[must_use]
    pub fn to_rfc3339(self) -> String {
        self.to_string()
    }

    /// RFC 2822, the date format of email and RSS, e.g.
    /// `Tue, 21 Jul 2026 00:00:00 +0000`. The fraction of a second is dropped.
    #[must_use]
    pub fn to_rfc2822(self) -> String {
        format::rfc2822(self)
    }

    /// The text of this instant in a [`Format`], written when displayed.
    #[must_use]
    pub fn format(self, format: Format<'_>) -> impl fmt::Display {
        fmt::from_fn(move |f| format.write(self, f))
    }

    pub(crate) fn date(self) -> Date {
        Date::from_day_number(self.day_number)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        rfc3339::write(*self, f)
    }
}

impl fmt::Debug for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DateTime({self})")
    }
}

impl FromStr for DateTime {
    type Err = ParseError;

    /// The same as [`DateTime::parse_from_rfc3339`].
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse_from_rfc3339(text)
    }
}
