//! The current time, from whichever clock the target has.

use std::time::Duration;

/// Time since the Unix epoch. A clock set before 1970 reads as 1970.
#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
pub(crate) fn since_unix_epoch() -> Duration {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
}

/// Time since the Unix epoch. A clock set before 1970 reads as 1970.
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
pub(crate) fn since_unix_epoch() -> Duration {
    // `Date.now()` is a whole number of milliseconds well inside f64's exact
    // range, and a float-to-integer cast saturates, so a negative one reads 0.
    Duration::from_millis(js_sys::Date::now() as u64)
}
