//! Day counts to Gregorian dates and back, in `u32` throughout.
//!
//! The two conversions are Howard Hinnant's `days_from_civil` and
//! `civil_from_days` (<https://howardhinnant.github.io/date_algorithms.html>).
//! They count years from March, which puts the leap day last, and group them in
//! 400-year eras, after which the calendar repeats.

use std::fmt;

/// Days from 0000-01-01 to 1970-01-01.
pub(crate) const UNIX_EPOCH_DAY: u32 = 719_528;

/// Days in the years 0000 to 9999: the first day number out of range.
pub(crate) const DAY_COUNT: u32 = 3_652_425;

const DAYS_PER_ERA: u32 = 146_097;
const YEARS_PER_ERA: u32 = 400;

/// Days from 1 March of the year -400 to 0000-01-01. Counting from there keeps
/// January and February of the year 0 from going negative.
const ERA_SHIFT: u32 = DAYS_PER_ERA - 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Date {
    pub(crate) year: u32,
    pub(crate) month: u32,
    pub(crate) day: u32,
}

impl Date {
    /// `day_number` counts from 0000-01-01 and must be below [`DAY_COUNT`].
    pub(crate) const fn from_day_number(day_number: u32) -> Self {
        let shifted = day_number + ERA_SHIFT;
        let era = shifted / DAYS_PER_ERA;
        let day_of_era = shifted % DAYS_PER_ERA;
        let year_of_era =
            (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_from_march = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
        let (month, next_year) = if month_from_march < 10 {
            (month_from_march + 3, 0)
        } else {
            (month_from_march - 9, 1)
        };
        Self {
            year: era * YEARS_PER_ERA + year_of_era + next_year - YEARS_PER_ERA,
            month,
            day,
        }
    }

    /// `None` when the date does not exist or its year is past 9999.
    pub(crate) const fn to_day_number(self) -> Option<u32> {
        let Self { year, month, day } = self;
        if year > 9999 || month < 1 || month > 12 || day < 1 || day > days_in_month(year, month) {
            return None;
        }
        let before_march = if month > 2 { 0 } else { 1 };
        let march_year = year + YEARS_PER_ERA - before_march;
        let era = march_year / YEARS_PER_ERA;
        let year_of_era = march_year % YEARS_PER_ERA;
        let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        Some(era * DAYS_PER_ERA + day_of_era - ERA_SHIFT)
    }

    pub(crate) const fn month_name(self) -> &'static str {
        match self.month {
            1 => "January",
            2 => "February",
            3 => "March",
            4 => "April",
            5 => "May",
            6 => "June",
            7 => "July",
            8 => "August",
            9 => "September",
            10 => "October",
            11 => "November",
            _ => "December",
        }
    }
}

const fn is_leap_year(year: u32) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

const fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A day of the week. [`Display`](fmt::Display) writes the English name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(missing_docs, reason = "the variants are their own documentation")]
pub enum Weekday {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl Weekday {
    pub(crate) const fn from_day_number(day_number: u32) -> Self {
        // 0000-01-01 was a Saturday.
        match day_number % 7 {
            0 => Self::Saturday,
            1 => Self::Sunday,
            2 => Self::Monday,
            3 => Self::Tuesday,
            4 => Self::Wednesday,
            5 => Self::Thursday,
            _ => Self::Friday,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Monday => "Monday",
            Self::Tuesday => "Tuesday",
            Self::Wednesday => "Wednesday",
            Self::Thursday => "Thursday",
            Self::Friday => "Friday",
            Self::Saturday => "Saturday",
            Self::Sunday => "Sunday",
        }
    }
}

impl fmt::Display for Weekday {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walks the calendar one day at a time by the rules a person would use, and
    /// checks both conversions against it on every day in range.
    #[test]
    fn every_day_in_range_converts_both_ways() {
        let mut expected = Date {
            year: 0,
            month: 1,
            day: 1,
        };
        for day_number in 0..DAY_COUNT {
            assert_eq!(Date::from_day_number(day_number), expected);
            assert_eq!(expected.to_day_number(), Some(day_number), "{expected:?}");

            expected.day += 1;
            if expected.day > days_in_month(expected.year, expected.month) {
                expected.day = 1;
                expected.month += 1;
            }
            if expected.month > 12 {
                expected.month = 1;
                expected.year += 1;
            }
        }
        assert_eq!(
            expected,
            Date {
                year: 10_000,
                month: 1,
                day: 1
            }
        );
    }

    #[test]
    fn the_unix_epoch_is_its_own_day_number() {
        let epoch = Date {
            year: 1970,
            month: 1,
            day: 1,
        };
        assert_eq!(epoch.to_day_number(), Some(UNIX_EPOCH_DAY));
    }

    #[test]
    fn century_years_are_leap_only_every_400() {
        assert_eq!(days_in_month(2000, 2), 29);
        assert_eq!(days_in_month(1900, 2), 28);
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
    }

    #[test]
    fn dates_that_do_not_exist_have_no_day_number() {
        for (year, month, day) in [
            (2026, 0, 1),
            (2026, 13, 1),
            (2026, 1, 0),
            (2026, 1, 32),
            (2026, 2, 29),
            (2026, 4, 31),
            (10_000, 1, 1),
        ] {
            let date = Date { year, month, day };
            assert_eq!(date.to_day_number(), None, "{date:?}");
        }
    }
}
