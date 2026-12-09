//! `utc_time::DateTime` as a Postgres `timestamptz`.
//!
//! sqlx has codecs for `chrono` and `time` only. This one sends and reads the
//! same eight bytes as its `chrono` codec did: microseconds since 2000-01-01.

use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::postgres::types::Oid;
use sqlx::postgres::{PgArgumentBuffer, PgTypeInfo, PgValueFormat, PgValueRef};
use sqlx::{Decode, Encode, Postgres, Type};
use utc_time::DateTime;

/// `timestamptz` in `pg_type`. Built-in types have fixed OIDs, and naming the
/// type by OID costs no catalog query, unlike `PgTypeInfo::with_name`.
const TIMESTAMPTZ_OID: Oid = Oid(1184);

/// 2000-01-01T00:00:00Z in Unix microseconds.
const POSTGRES_EPOCH: i64 = 946_684_800_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Timestamptz(pub(super) DateTime);

impl Type<Postgres> for Timestamptz {
    fn type_info() -> PgTypeInfo {
        PgTypeInfo::with_oid(TIMESTAMPTZ_OID)
    }
}

impl Encode<'_, Postgres> for Timestamptz {
    fn encode_by_ref(&self, buf: &mut PgArgumentBuffer) -> Result<IsNull, BoxDynError> {
        <i64 as Encode<Postgres>>::encode(to_postgres(self.0), buf)
    }

    fn size_hint(&self) -> usize {
        size_of::<i64>()
    }
}

impl<'r> Decode<'r, Postgres> for Timestamptz {
    fn decode(value: PgValueRef<'r>) -> Result<Self, BoxDynError> {
        read(value.format(), value.as_bytes()?).map(Self)
    }
}

/// Apart from `decode` because a test cannot build a `PgValueRef`.
fn read(format: PgValueFormat, bytes: &[u8]) -> Result<DateTime, BoxDynError> {
    // Text comes only from unprepared queries, which this adapter never runs.
    if format != PgValueFormat::Binary {
        return Err("timestamptz is only read in the binary format".into());
    }
    let micros = i64::from_be_bytes(bytes.try_into()?);
    from_postgres(micros)
        .ok_or_else(|| format!("timestamptz out of range: {micros} µs from 2000-01-01").into())
}

fn to_postgres(instant: DateTime) -> i64 {
    instant.timestamp_micros() - POSTGRES_EPOCH
}

/// `None` for `infinity`, `-infinity` (the two ends of `i64`) and any year
/// `DateTime` does not hold.
fn from_postgres(micros: i64) -> Option<DateTime> {
    micros
        .checked_add(POSTGRES_EPOCH)
        .and_then(DateTime::from_timestamp_micros)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One second after the Postgres epoch, and its bytes on the wire.
    fn one_second_in() -> (DateTime, [u8; 8]) {
        let instant = DateTime::from_ymd_hms(2000, 1, 1, 0, 0, 1).expect("a real date");
        (instant, 1_000_000_i64.to_be_bytes())
    }

    #[test]
    fn the_type_is_timestamptz() {
        assert_eq!(Timestamptz::type_info().oid(), Some(Oid(1184)));
    }

    #[test]
    fn encodes_big_endian_microseconds_from_2000() {
        let (instant, bytes) = one_second_in();
        let mut buffer = PgArgumentBuffer::default();
        let is_null = Timestamptz(instant)
            .encode_by_ref(&mut buffer)
            .expect("encodes");
        assert!(!is_null.is_null());
        assert_eq!(buffer.as_slice(), bytes);
    }

    #[test]
    fn decodes_big_endian_microseconds_from_2000() {
        let (instant, bytes) = one_second_in();
        let read = read(PgValueFormat::Binary, &bytes).expect("decodes");
        assert_eq!(read, instant);
    }

    #[test]
    fn refuses_the_text_format_and_a_wrong_length() {
        let (_, bytes) = one_second_in();
        let error = |format, bytes| read(format, bytes).expect_err("refused").to_string();
        assert!(error(PgValueFormat::Text, &bytes).contains("binary format"));
        assert!(error(PgValueFormat::Binary, &bytes[..4]).contains("slice"));
    }

    #[test]
    fn instants_round_trip_to_the_microsecond() {
        for text in [
            "0000-01-01T00:00:00Z",
            "1969-12-31T23:59:59.999999Z",
            "2026-07-21T00:00:00.000001Z",
            "9999-12-31T23:59:59.999999Z",
        ] {
            let instant: DateTime = text.parse().expect("a valid date-time");
            assert_eq!(from_postgres(to_postgres(instant)), Some(instant), "{text}");
        }
    }

    #[test]
    fn infinity_is_out_of_range() {
        assert_eq!(from_postgres(i64::MAX), None);
        assert_eq!(from_postgres(i64::MIN), None);
    }
}
