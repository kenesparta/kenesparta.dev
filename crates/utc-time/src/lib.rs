//! UTC instants: what this workspace needed from `chrono`, which is
//! unmaintained (RUSTSEC-2026-0543).
//!
//! One type, [`DateTime`], holds an instant in UTC with nanosecond precision.
//! It covers the years 0000 to 9999 of the proleptic Gregorian calendar, the
//! range RFC 3339 can write, so every value has a valid text form. Method names
//! follow `chrono` where the meaning is the same.
//!
//! There are no time zones, no locales and no leap seconds. An offset in parsed
//! text is applied and then forgotten. Database and serialization formats stay
//! out too: they belong to the adapter that needs them.
//!
//! ```
//! use utc_time::{DateTime, Format};
//!
//! let posted: DateTime = "2026-07-20T19:00:00-05:00".parse()?;
//! assert_eq!(posted.timestamp(), 1_784_592_000);
//! assert_eq!(posted.to_rfc3339(), "2026-07-21T00:00:00+00:00");
//! assert_eq!(posted.to_rfc2822(), "Tue, 21 Jul 2026 00:00:00 +0000");
//! assert_eq!(posted.format(Format::parse("%B %d, %Y")?).to_string(), "July 21, 2026");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod calendar;
mod clock;
mod datetime;
mod format;
mod rfc3339;

pub use calendar::Weekday;
pub use datetime::DateTime;
pub use format::{Format, FormatError};
pub use rfc3339::{Component, ParseError};
