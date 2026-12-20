use jiff::civil::DateTime;
use jiff::tz::{self, AmbiguousOffset, Offset, TimeZone, TimeZoneDatabase};
use jiff::{Timestamp, ZonedDateTime};

const MILLIS_THRESHOLD: i64 = 1_000_000_000_000;

/// Fixed offsets must stay strictly within one day, as they did with chrono.
/// jiff itself accepts up to ±25:59:59.
const MAX_OFFSET_SECS: i32 = 24 * 3600;

pub fn convert(input: &str, tz: Option<&str>) -> Result<String, String> {
    let trimmed = input.trim();
    if let Ok(ts) = trimmed.parse::<i64>() {
        return timestamp_to_datetime(ts, tz);
    }
    datetime_to_timestamp(trimmed, tz)
}

// ─── internal ────────────────────────────────────────────────────────────────

fn timestamp_to_datetime(ts: i64, tz: Option<&str>) -> Result<String, String> {
    let (secs, millis) = if ts >= MILLIS_THRESHOLD {
        (ts / 1000, ts % 1000)
    } else {
        (ts, 0)
    };

    let instant = Timestamp::new(secs, (millis * 1_000_000) as i32)
        .map_err(|_| "Invalid timestamp".to_string())?;

    let zone = match tz {
        None => TimeZone::system(),
        Some(name) => resolve_tz(name)?,
    };
    let (date_str, tz_str) = fmt_zoned(&instant.to_zoned_datetime(zone));

    Ok(if millis == 0 {
        format!("{}{}", date_str, tz_str)
    } else {
        format!("{}.{:03}{}", date_str, millis, tz_str)
    })
}

fn datetime_to_timestamp(input: &str, tz: Option<&str>) -> Result<String, String> {
    // RFC3339 carries its own timezone — ignore `tz` argument.
    if let Ok(instant) = input.parse::<Timestamp>() {
        return Ok(floor_second(instant).to_string());
    }

    for fmt in &["%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(civil) = DateTime::strptime(fmt, input) {
            let zone = match tz {
                None => TimeZone::system(),
                Some(name) => resolve_tz(name)?,
            };
            return civil_to_ts(civil, &zone).map(|ts| ts.to_string());
        }
    }

    Err(format!("Cannot parse: {}", input))
}

/// Whole seconds since the epoch, rounded down. `as_second` truncates toward
/// zero, which is one second late for fractional datetimes before 1970.
fn floor_second(instant: Timestamp) -> i128 {
    instant.as_nanosecond().div_euclid(1_000_000_000)
}

// ─── timezone helpers ─────────────────────────────────────────────────────────

/// An IANA name first, then a `+HH:MM` / `-HH:MM` fixed offset.
fn resolve_tz(name: &str) -> Result<TimeZone, String> {
    if let Some(zone) = lookup_iana(tz::db(), name) {
        Ok(zone)
    } else if let Some(fixed) = parse_fixed_offset(name) {
        Ok(TimeZone::fixed(fixed))
    } else {
        Err(tz_error(name))
    }
}

/// Look `name` up in `db`, then in the copy built into the binary. Some systems
/// ship a partial database, e.g. without legacy names such as `US/Pacific`.
fn lookup_iana(db: &TimeZoneDatabase, name: &str) -> Option<TimeZone> {
    db.get(name)
        .or_else(|_| TimeZoneDatabase::bundled().get(name))
        .ok()
}

fn fmt_zoned(dt: &ZonedDateTime) -> (String, String) {
    (
        dt.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
        fmt_offset(dt.offset()),
    )
}

/// `+HH:MM`, rounded to the nearest minute. jiff's `%:z` appends seconds for
/// historical offsets such as LMT; chrono never did, so keep that output.
fn fmt_offset(offset: Offset) -> String {
    let secs = offset.seconds();
    let sign = if secs < 0 { '-' } else { '+' };
    let mins = ((secs.abs() + 30) / 60).min(24 * 60 - 1);
    format!("{}{:02}:{:02}", sign, mins / 60, mins % 60)
}

fn civil_to_ts(civil: DateTime, zone: &TimeZone) -> Result<i64, String> {
    match zone.to_ambiguous_timestamp(civil).offset() {
        AmbiguousOffset::Unambiguous { offset } => offset
            .to_timestamp(civil)
            .map(|ts| ts.as_second())
            .map_err(|_| "Datetime out of range".to_string()),
        AmbiguousOffset::Gap { .. } | AmbiguousOffset::Fold { .. } => {
            Err("Ambiguous datetime in specified timezone".to_string())
        }
    }
}

pub(crate) fn parse_fixed_offset(s: &str) -> Option<Offset> {
    let s = s.trim();
    if s.len() < 6 {
        return None;
    }
    let (sign, rest) = match s.chars().next()? {
        '+' => (1i32, &s[1..]),
        '-' => (-1i32, &s[1..]),
        _ => return None,
    };
    let mut parts = rest.splitn(2, ':');
    let hours: i32 = parts.next()?.parse().ok()?;
    let mins: i32 = parts.next()?.parse().ok()?;
    let secs = sign * (hours * 3600 + mins * 60);
    if secs.abs() >= MAX_OFFSET_SECS {
        return None;
    }
    Offset::from_seconds(secs).ok()
}

fn tz_error(name: &str) -> String {
    format!(
        "Unknown timezone: '{}'. Use IANA name (e.g. Asia/Tokyo, UTC) or UTC offset (e.g. +09:00)",
        name
    )
}

// ─── tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ── routing ──────────────────────────────────────────────────────────────

    #[test]
    fn numeric_input_routes_to_timestamp_to_datetime() {
        let r = convert("1749812345", Some("UTC")).unwrap();
        assert!(r.contains('T'), "should contain T separator");
    }

    #[test]
    fn nonnumeric_input_routes_to_datetime_to_timestamp() {
        let r = convert("2025-06-13T10:59:05+00:00", None).unwrap();
        assert_eq!(r, "1749812345");
    }

    // ── timestamp → datetime ─────────────────────────────────────────────────

    #[test]
    fn seconds_to_utc() {
        assert_eq!(
            convert("1749812345", Some("UTC")).unwrap(),
            "2025-06-13T10:59:05+00:00"
        );
    }

    #[test]
    fn millis_exact_to_utc() {
        // 1749812345000 ms == 1749812345 s, zero fractional part
        assert_eq!(
            convert("1749812345000", Some("UTC")).unwrap(),
            "2025-06-13T10:59:05+00:00"
        );
    }

    #[test]
    fn millis_fractional_to_utc() {
        assert_eq!(
            convert("1749812345678", Some("UTC")).unwrap(),
            "2025-06-13T10:59:05.678+00:00"
        );
    }

    #[test]
    fn millis_threshold_boundary() {
        // MILLIS_THRESHOLD itself is treated as ms → 1_000_000_000 s (2001-09-09)
        assert_eq!(
            convert("1000000000000", Some("UTC")).unwrap(),
            "2001-09-09T01:46:40+00:00"
        );
    }

    #[test]
    fn timestamp_with_iana_tz() {
        assert_eq!(
            convert("1749812345", Some("Asia/Tokyo")).unwrap(),
            "2025-06-13T19:59:05+09:00"
        );
    }

    #[test]
    fn timestamp_with_fixed_offset_positive() {
        assert_eq!(
            convert("1749812345", Some("+05:30")).unwrap(),
            "2025-06-13T16:29:05+05:30"
        );
    }

    #[test]
    fn timestamp_with_fixed_offset_negative() {
        assert_eq!(
            convert("1749812345", Some("-05:00")).unwrap(),
            "2025-06-13T05:59:05-05:00"
        );
    }

    #[test]
    fn timestamp_with_invalid_tz_returns_error() {
        let e = convert("1749812345", Some("Nowhere")).unwrap_err();
        assert!(e.contains("Unknown timezone"));
    }

    #[test]
    fn timestamp_local_tz_returns_valid_format() {
        // Local timezone is non-deterministic; just verify shape.
        let r = convert("1749812345", None).unwrap();
        assert_eq!(&r[10..11], "T");
        assert!(r.len() >= 25);
    }

    // ── datetime → timestamp ─────────────────────────────────────────────────

    #[test]
    fn rfc3339_to_timestamp() {
        assert_eq!(
            convert("2025-06-13T10:59:05+00:00", None).unwrap(),
            "1749812345"
        );
    }

    #[test]
    fn rfc3339_ignores_tz_argument() {
        // RFC3339 carries its own offset; --tz should not override it.
        assert_eq!(
            convert("2025-06-13T10:59:05+00:00", Some("Asia/Tokyo")).unwrap(),
            "1749812345"
        );
    }

    #[test]
    fn space_datetime_with_utc() {
        // 2025-06-13 10:59:05 UTC == 1749812345
        assert_eq!(
            convert("2025-06-13 10:59:05", Some("UTC")).unwrap(),
            "1749812345"
        );
    }

    #[test]
    fn slash_datetime_with_utc() {
        assert_eq!(
            convert("2025/06/13 10:59:05", Some("UTC")).unwrap(),
            "1749812345"
        );
    }

    #[test]
    fn space_datetime_with_iana_tz() {
        // 2025-06-13 19:59:05 Asia/Tokyo == UTC 10:59:05 == 1749812345
        assert_eq!(
            convert("2025-06-13 19:59:05", Some("Asia/Tokyo")).unwrap(),
            "1749812345"
        );
    }

    #[test]
    fn space_datetime_with_fixed_offset() {
        assert_eq!(
            convert("2025-06-13 19:59:05", Some("+09:00")).unwrap(),
            "1749812345"
        );
    }

    #[test]
    fn space_datetime_with_invalid_tz_returns_error() {
        let e = convert("2025-06-13 10:59:05", Some("Nowhere")).unwrap_err();
        assert!(e.contains("Unknown timezone"));
    }

    #[test]
    fn space_datetime_local_tz_returns_ok() {
        // Local TZ is non-deterministic; just verify it succeeds.
        assert!(convert("2025-06-13 10:59:05", None).is_ok());
    }

    #[test]
    fn unparseable_input_returns_error() {
        let e = convert("not-a-date", None).unwrap_err();
        assert!(e.contains("Cannot parse"));
    }

    #[test]
    fn rfc3339_fraction_rounds_down() {
        assert_eq!(convert("1969-12-31T23:59:59.5Z", None).unwrap(), "-1");
        assert_eq!(
            convert("1960-01-01T00:00:00.25+09:00", None).unwrap(),
            "-315651600"
        );
        assert_eq!(convert("2025-01-01T00:00:00.5Z", None).unwrap(), "1735689600");
    }

    #[test]
    fn iso8601_variants_are_accepted() {
        for input in [
            "2025-01-01T00:00Z",
            "20250101T000000Z",
            "2025-01-01T09:00:00+0900",
            "2025-01-01T09:00:00+09:00[Asia/Tokyo]",
        ] {
            assert_eq!(convert(input, None).unwrap(), "1735689600", "{input}");
        }
    }

    // ── lookup_iana ──────────────────────────────────────────────────────────

    #[test]
    fn iana_name_missing_from_database_uses_bundled_copy() {
        let empty = TimeZoneDatabase::none();
        let zone = lookup_iana(&empty, "US/Pacific").unwrap();
        assert_eq!(
            zone.to_offset(Timestamp::UNIX_EPOCH).seconds(),
            -8 * 3600
        );
        assert!(lookup_iana(&empty, "Nope/Zone").is_none());
    }

    // ── parse_fixed_offset ───────────────────────────────────────────────────

    #[test]
    fn fixed_offset_positive() {
        assert_eq!(parse_fixed_offset("+09:00").unwrap().seconds(), 9 * 3600);
    }

    #[test]
    fn fixed_offset_negative() {
        assert_eq!(parse_fixed_offset("-05:00").unwrap().seconds(), -5 * 3600);
    }

    #[test]
    fn fixed_offset_zero() {
        assert_eq!(parse_fixed_offset("+00:00").unwrap().seconds(), 0);
    }

    #[test]
    fn fixed_offset_fractional_hour() {
        assert_eq!(
            parse_fixed_offset("+05:30").unwrap().seconds(),
            5 * 3600 + 30 * 60
        );
    }

    #[test]
    fn fixed_offset_too_short_returns_none() {
        assert!(parse_fixed_offset("+9:0").is_none());
    }

    #[test]
    fn fixed_offset_no_sign_returns_none() {
        assert!(parse_fixed_offset("09:00").is_none());
    }

    #[test]
    fn fixed_offset_no_colon_returns_none() {
        assert!(parse_fixed_offset("+0900").is_none());
    }

    #[test]
    fn fixed_offset_non_numeric_returns_none() {
        assert!(parse_fixed_offset("+ab:cd").is_none());
    }

    #[test]
    fn fixed_offset_out_of_range_returns_none() {
        assert!(parse_fixed_offset("+25:00").is_none());
    }

    #[test]
    fn fixed_offset_full_day_returns_none() {
        // jiff allows up to ±25:59:59; dev-forge keeps offsets under 24 hours.
        assert!(parse_fixed_offset("+24:00").is_none());
        assert!(parse_fixed_offset("-24:00").is_none());
    }

    #[test]
    fn fixed_offset_just_under_a_day() {
        assert_eq!(
            parse_fixed_offset("+23:59").unwrap().seconds(),
            23 * 3600 + 59 * 60
        );
    }

    // ── range and offset formatting ──────────────────────────────────────────

    #[test]
    fn timestamp_beyond_year_9999_returns_error() {
        // 300_000_000_000 s is in the year 11476, past jiff's range.
        let e = convert("300000000000", Some("UTC")).unwrap_err();
        assert_eq!(e, "Invalid timestamp");
    }

    #[test]
    fn datetime_beyond_year_9999_returns_error() {
        // Valid as a wall-clock time, but lands in the year 10000 in UTC.
        let e = convert("9999-12-31 23:00:00", Some("-05:00")).unwrap_err();
        assert_eq!(e, "Datetime out of range");
    }

    #[test]
    fn dst_gap_returns_ambiguous_error() {
        // 02:30 did not exist in New York on 2025-03-09.
        let e = convert("2025-03-09 02:30:00", Some("America/New_York")).unwrap_err();
        assert!(e.contains("Ambiguous datetime"));
    }

    #[test]
    fn dst_fold_returns_ambiguous_error() {
        // 01:30 happened twice in New York on 2025-11-02.
        let e = convert("2025-11-02 01:30:00", Some("America/New_York")).unwrap_err();
        assert!(e.contains("Ambiguous datetime"));
    }

    #[test]
    fn historical_offset_is_rounded_to_minutes() {
        // Tokyo used LMT (+09:18:59) before 1888; output stays +HH:MM.
        assert_eq!(
            convert("-3000000000", Some("Asia/Tokyo")).unwrap(),
            "1874-12-08T03:58:59+09:19"
        );
    }

    #[test]
    fn fmt_offset_negative_and_zero() {
        assert_eq!(fmt_offset(Offset::from_seconds(-5 * 3600 - 30 * 60).unwrap()), "-05:30");
        assert_eq!(fmt_offset(Offset::UTC), "+00:00");
    }
}
