//! The public contract of `DateTime`, from outside the crate.

use std::time::Duration;

use utc_time::{Component, DateTime, Format, FormatError, ParseError, Weekday};

/// 2026-07-05T09:03:07.089, a Sunday: the month, day and time are single digits,
/// so a missing pad shows.
fn sample() -> DateTime {
    DateTime::from_timestamp(1_783_242_187, 89_000_000).expect("in range")
}

fn parse(text: &str) -> Result<DateTime, ParseError> {
    DateTime::parse_from_rfc3339(text)
}

fn formatted(instant: DateTime, pattern: &str) -> String {
    let format = Format::parse(pattern).expect("a valid pattern");
    instant.format(format).to_string()
}

#[test]
fn fields_of_an_instant() {
    let instant = sample();
    assert_eq!(
        (instant.year(), instant.month(), instant.day()),
        (2026, 7, 5)
    );
    assert_eq!(
        (instant.hour(), instant.minute(), instant.second()),
        (9, 3, 7)
    );
    assert_eq!(instant.nanosecond(), 89_000_000);
    assert_eq!(instant.weekday(), Weekday::Sunday);
    assert_eq!(instant.weekday().to_string(), "Sunday");
    assert_eq!(instant.ordinal(), 186);
}

#[test]
fn an_exact_hour_belongs_to_itself() {
    let eleven = DateTime::from_ymd_hms(2026, 7, 5, 23, 0, 0);
    assert_eq!(eleven.map(DateTime::hour), Some(23));
}

#[test]
fn ordinal_counts_the_leap_day() {
    let last_day = |year| DateTime::from_ymd_hms(year, 12, 31, 0, 0, 0).map(DateTime::ordinal);
    assert_eq!(last_day(2024), Some(366));
    assert_eq!(last_day(2026), Some(365));
}

#[test]
fn timestamps_before_1970_round_down() {
    let instant = DateTime::from_timestamp_micros(-1).expect("in range");
    assert_eq!(instant.to_rfc3339(), "1969-12-31T23:59:59.999999+00:00");
    assert_eq!(instant.timestamp(), -1);
    assert_eq!(instant.timestamp_micros(), -1);

    let below_a_microsecond = DateTime::from_timestamp(-1, 999_999_999);
    assert_eq!(
        below_a_microsecond.map(DateTime::timestamp_micros),
        Some(-1)
    );
}

#[test]
fn the_range_ends_at_the_years_0000_and_9999() {
    let first = DateTime::MIN.timestamp();
    let last = DateTime::MAX.timestamp();
    assert_eq!(DateTime::MIN.to_rfc3339(), "0000-01-01T00:00:00+00:00");
    assert_eq!(
        DateTime::MAX.to_rfc3339(),
        "9999-12-31T23:59:59.999999999+00:00"
    );

    assert_eq!(DateTime::from_timestamp(first, 0), Some(DateTime::MIN));
    assert_eq!(DateTime::from_timestamp(first - 1, 999_999_999), None);
    assert_eq!(
        DateTime::from_timestamp(last, 999_999_999),
        Some(DateTime::MAX)
    );
    assert_eq!(DateTime::from_timestamp(last + 1, 0), None);

    for extreme in [i64::MIN, i64::MAX] {
        assert_eq!(DateTime::from_timestamp(extreme, 0), None);
        assert_eq!(DateTime::from_timestamp_micros(extreme), None);
    }
}

#[test]
fn a_whole_second_of_nanoseconds_is_refused() {
    assert!(DateTime::from_timestamp(0, 999_999_999).is_some());
    assert_eq!(DateTime::from_timestamp(0, 1_000_000_000), None);
}

#[test]
fn from_ymd_hms_refuses_each_field_past_its_limit() {
    let at = DateTime::from_ymd_hms;
    assert_eq!(
        at(2026, 12, 31, 23, 59, 59).map(DateTime::timestamp),
        Some(1_798_761_599)
    );
    assert_eq!(at(10_000, 12, 31, 23, 59, 59), None);
    assert_eq!(at(2026, 13, 31, 23, 59, 59), None);
    assert_eq!(at(2026, 12, 32, 23, 59, 59), None);
    assert_eq!(at(2026, 12, 31, 24, 59, 59), None);
    assert_eq!(at(2026, 12, 31, 23, 60, 59), None);
    assert_eq!(at(2026, 12, 31, 23, 59, 60), None);
}

#[test]
fn now_is_the_system_clock() {
    let seconds = || {
        std::time::UNIX_EPOCH
            .elapsed()
            .expect("the clock is past 1970")
            .as_secs()
    };
    let before = seconds();
    let now = u64::try_from(DateTime::now().timestamp()).expect("past 1970");
    let after = seconds();
    assert!((before..=after).contains(&now), "{before} {now} {after}");
}

#[test]
fn instants_order_by_time() {
    let second = DateTime::from_timestamp(1, 0);
    assert!(DateTime::from_timestamp(0, 999_999_999) < second);
    assert!(DateTime::from_timestamp(-1, 0) < DateTime::from_timestamp(-1, 1));
    assert!(second < DateTime::from_timestamp(86_400, 0));
}

#[test]
fn arithmetic_carries_the_nanoseconds() {
    let step = Duration::new(86_399, 950_000_000);
    let later = sample().checked_add(step).expect("in range");
    assert_eq!(later.to_rfc3339(), "2026-07-06T09:03:07.039+00:00");
    assert_eq!(later.checked_sub(step), Some(sample()));
    assert_eq!(later.duration_since(sample()), Some(step));
}

#[test]
fn arithmetic_stops_at_the_ends_of_the_range() {
    let tick = Duration::from_nanos(1);
    assert_eq!(DateTime::MAX.checked_add(tick), None);
    assert_eq!(DateTime::MIN.checked_sub(tick), None);
    assert_eq!(DateTime::UNIX_EPOCH.checked_add(Duration::MAX), None);
    assert_eq!(DateTime::UNIX_EPOCH.checked_sub(Duration::MAX), None);

    let whole_range = DateTime::MAX
        .duration_since(DateTime::MIN)
        .expect("MAX is later");
    assert_eq!(DateTime::MIN.checked_add(whole_range), Some(DateTime::MAX));
}

#[test]
fn duration_since_a_later_instant_is_none() {
    let tick = Duration::from_nanos(1);
    let later = sample().checked_add(tick).expect("in range");
    assert_eq!(later.duration_since(sample()), Some(tick));
    assert_eq!(sample().duration_since(sample()), Some(Duration::ZERO));
    assert_eq!(sample().duration_since(later), None);
}

#[test]
fn rfc3339_writes_the_shortest_si_fraction() {
    let with_nanos = |nanos| DateTime::from_timestamp(0, nanos).map(DateTime::to_rfc3339);
    for (nanos, expected) in [
        (0, "1970-01-01T00:00:00+00:00"),
        (120_000_000, "1970-01-01T00:00:00.120+00:00"),
        (120_000, "1970-01-01T00:00:00.000120+00:00"),
        (120, "1970-01-01T00:00:00.000000120+00:00"),
    ] {
        assert_eq!(with_nanos(nanos).as_deref(), Some(expected));
    }
}

#[test]
fn rfc2822_does_not_pad_the_day() {
    assert_eq!(sample().to_rfc2822(), "Sun, 5 Jul 2026 09:03:07 +0000");
}

#[test]
fn every_specifier() {
    for (pattern, expected) in [
        ("%Y|%m|%d", "2026|07|05"),
        ("%e|%j", " 5|186"),
        ("%B|%b", "July|Jul"),
        ("%A|%a", "Sunday|Sun"),
        ("%H|%M|%S", "09|03|07"),
        ("%F|%T", "2026-07-05|09:03:07"),
        ("100%% %%d", "100% %d"),
        ("día %d · %Y", "día 05 · 2026"),
        ("", ""),
    ] {
        assert_eq!(formatted(sample(), pattern), expected, "{pattern}");
    }
}

#[test]
fn years_and_ordinals_keep_their_width() {
    let early = DateTime::from_ymd_hms(5, 1, 2, 0, 0, 0).expect("a real date");
    assert_eq!(formatted(early, "%Y|%F|%j"), "0005|0005-01-02|002");
    assert_eq!(early.to_rfc2822(), "Sun, 2 Jan 0005 00:00:00 +0000");
}

#[test]
fn every_month_and_weekday_has_its_name() {
    let names = |dates: &[(u32, u32)], pattern: &str| {
        dates
            .iter()
            .map(|(month, day)| {
                let date = DateTime::from_ymd_hms(2024, *month, *day, 0, 0, 0);
                formatted(date.expect("a real date"), pattern)
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    // 2024-01-01 was a Monday.
    let first_week: Vec<_> = (1..=7).map(|day| (1, day)).collect();
    let months: Vec<_> = (1..=12).map(|month| (month, 1)).collect();
    assert_eq!(
        names(&first_week, "%A"),
        "Monday Tuesday Wednesday Thursday Friday Saturday Sunday"
    );
    assert_eq!(names(&first_week, "%a"), "Mon Tue Wed Thu Fri Sat Sun");
    assert_eq!(
        names(&months, "%B"),
        "January February March April May June July August September October November December"
    );
    assert_eq!(
        names(&months, "%b"),
        "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec"
    );
}

#[test]
fn bad_patterns_say_where() {
    assert_eq!(
        Format::parse("%Y %Q"),
        Err(FormatError::UnknownSpecifier { at: 3 })
    );
    assert_eq!(
        Format::parse("%Y%Q"),
        Err(FormatError::UnknownSpecifier { at: 2 })
    );
    assert_eq!(
        Format::parse("é%é"),
        Err(FormatError::UnknownSpecifier { at: 2 })
    );
    assert_eq!(Format::parse("%Y %"), Err(FormatError::TrailingPercent));
}

#[test]
fn parsing_applies_the_offset() {
    let expected = DateTime::from_ymd_hms(2026, 7, 21, 0, 0, 0).expect("a real date");
    for text in [
        "2026-07-21T00:00:00Z",
        "2026-07-21t00:00:00z",
        "2026-07-21 00:00:00+00:00",
        "2026-07-21T00:00:00-00:00",
        "2026-07-20T19:00:00-05:00",
        "2026-07-21T05:45:00+05:45",
        "2026-07-21T23:59:00+23:59",
    ] {
        assert_eq!(parse(text), Ok(expected), "{text}");
    }
}

#[test]
fn parsing_keeps_nine_digits_of_fraction() {
    for (text, nanos) in [
        ("1970-01-01T00:00:00.5Z", 500_000_000),
        ("1970-01-01T00:00:00.000000001Z", 1),
        ("1970-01-01T00:00:00.9999999999999999999999Z", 999_999_999),
    ] {
        assert_eq!(parse(text).map(DateTime::nanosecond), Ok(nanos), "{text}");
    }
}

#[test]
fn a_leap_second_reads_as_the_second_before() {
    let last_second = parse("2016-12-31T23:59:59Z");
    assert!(last_second.is_ok());
    assert_eq!(parse("2016-12-31T23:59:60Z"), last_second);
    assert_eq!(parse("2017-01-01T05:29:60+05:30"), last_second);
    for text in [
        "2016-12-31T23:58:60Z",
        "2016-12-31T23:58:60.5Z",
        "2016-12-31T22:59:60Z",
        "2016-12-31T23:59:61Z",
    ] {
        assert_eq!(
            parse(text),
            Err(ParseError::OutOfRange(Component::Time)),
            "{text}"
        );
    }
}

#[test]
fn values_that_do_not_exist_name_the_component() {
    for (text, component) in [
        ("2026-02-29T00:00:00Z", Component::Date),
        ("2026-13-01T00:00:00Z", Component::Date),
        ("2026-07-00T00:00:00Z", Component::Date),
        ("2026-07-21T24:00:00Z", Component::Time),
        ("2026-07-21T00:60:00Z", Component::Time),
        ("2026-07-21T00:00:00+24:00", Component::Offset),
        ("2026-07-21T00:00:00+00:60", Component::Offset),
        // One minute outside the range once converted to UTC.
        ("0000-01-01T00:00:00+00:01", Component::Date),
        ("9999-12-31T23:59:00-00:01", Component::Date),
    ] {
        assert_eq!(
            parse(text),
            Err(ParseError::OutOfRange(component)),
            "{text}"
        );
    }
}

#[test]
fn the_wrong_shape_says_what_was_expected_and_where() {
    for (text, expected, at) in [
        ("", "a digit", 0),
        ("2026-7-21T00:00:00Z", "a digit", 6),
        ("2026/07/21T00:00:00Z", "`-`", 4),
        ("2026-07/21T00:00:00Z", "`-`", 7),
        ("2026-07-21", "`T`", 10),
        ("2026-07-21_00:00:00Z", "`T`", 10),
        ("2026-07-21T00.00:00Z", "`:`", 13),
        ("2026-07-21T00:00Z", "`:`", 16),
        ("2026-07-21T00:00.00Z", "`:`", 16),
        ("2026-07-21T00:00:00", "`Z`, `+` or `-`", 19),
        ("2026-07-21T00:00:00X", "`Z`, `+` or `-`", 19),
        ("2026-07-21T00:00:00,5Z", "`Z`, `+` or `-`", 19),
        ("2026-07-21T00:00:00\u{2212}05:00", "`Z`, `+` or `-`", 19),
        ("2026-07-21T00:00:00.Z", "a digit", 20),
        ("2026-07-21T00:00:00+0000", "`:`", 22),
        ("2026-07-21T00:00:00Z ", "the end", 20),
        ("2026-07-21T00:00:00+24:00 ", "the end", 25),
        ("+2026-07-21T00:00:00Z", "a digit", 0),
        ("２026-07-21T00:00:00Z", "a digit", 0),
    ] {
        assert_eq!(
            parse(text),
            Err(ParseError::Unexpected { expected, at }),
            "{text}"
        );
    }
}

/// Every truncation of a valid date-time, and every single-character change to
/// it, either parses or is refused: nothing panics. What parses is written back
/// as a text that parses to the same instant.
#[test]
fn damaged_input_never_panics_and_accepted_input_round_trips() {
    let valid = "9999-12-31T23:59:59.123456789-23:59";
    let mut accepted = 0;
    let mut check = |text: &str| {
        if let Ok(instant) = parse(text) {
            assert_eq!(parse(&instant.to_rfc3339()), Ok(instant), "{text}");
            accepted += 1;
        }
    };
    for at in 0..valid.len() {
        let (head, tail) = valid.split_at(at);
        check(head);
        for code in (0..=0x2FF).chain([0x2212, 0xFF10, 0x1F600]) {
            let Some(replacement) = char::from_u32(code) else {
                continue;
            };
            check(&format!("{head}{replacement}{tail}"));
            check(&format!("{head}{replacement}{}", &tail[1..]));
        }
    }
    assert!(accepted > 0, "the sweep never reached a valid date-time");
}

#[test]
fn display_and_from_str_are_rfc3339() {
    assert_eq!(sample().to_string(), sample().to_rfc3339());
    assert_eq!(sample().to_string().parse(), Ok(sample()));
    assert_eq!(
        format!("{:?}", sample()),
        "DateTime(2026-07-05T09:03:07.089+00:00)"
    );
}
