use bc_blog::domain::model::PostStatus;
use utc_time::{DateTime, Format};

const LONG_DATE: Format = match Format::parse("%B %d, %Y") {
    Ok(format) => format,
    Err(_) => panic!("LONG_DATE is not a valid format"),
};

pub fn published_date(published_at: Option<i64>) -> String {
    published_at
        .and_then(|ts| DateTime::from_timestamp(ts, 0))
        .map(|date| date.format(LONG_DATE).to_string())
        .unwrap_or_else(|| PostStatus::Draft.to_string())
}

/// RFC 3339 form of a Unix-seconds timestamp, for machine-readable dates
/// (`<time datetime>`, Open Graph, JSON-LD). None when absent or out of range.
pub fn rfc3339(timestamp: Option<i64>) -> Option<String> {
    timestamp
        .and_then(|ts| DateTime::from_timestamp(ts, 0))
        .map(DateTime::to_rfc3339)
}

#[cfg(test)]
mod tests {
    use super::*;

    const POSTED: i64 = 1_783_242_187; // 2026-07-05T09:03:07Z

    #[test]
    fn a_published_post_shows_its_long_date() {
        assert_eq!(published_date(Some(POSTED)), "July 05, 2026");
    }

    #[test]
    fn a_post_without_a_date_shows_as_a_draft() {
        assert_eq!(published_date(None), PostStatus::Draft.to_string());
    }

    #[test]
    fn machine_readable_dates_keep_the_numeric_offset() {
        assert_eq!(
            rfc3339(Some(POSTED)).as_deref(),
            Some("2026-07-05T09:03:07+00:00")
        );
        assert_eq!(rfc3339(None), None);
    }
}
