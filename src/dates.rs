//! Dates without a date library: RFC 3339 in and out, and local wall-clock
//! stamps for reset times.

/// `2026-11-16T15:47:13.515Z` (or with an offset) -> Unix seconds.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let bytes = text.trim().as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let num = |from: usize, len: usize| -> Option<i64> { text.get(from..from + len)?.parse().ok() };
    let (year, month, day) = (num(0, 4)?, num(5, 2)? as u32, num(8, 2)? as u32);
    let (hour, minute, second) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut rest = 19;
    if text.get(rest..rest + 1) == Some(".") {
        rest += 1;
        while text
            .as_bytes()
            .get(rest)
            .is_some_and(|b| b.is_ascii_digit())
        {
            rest += 1;
        }
    }
    let offset = match text.get(rest..)? {
        "Z" | "z" => 0,
        rest => {
            let body = rest.trim_start_matches(['T', ' ']);
            let sign = if body.starts_with('+') { 1 } else { -1 };
            let (hh, mm) = body.get(1..)?.split_once(':')?;
            sign * (hh.parse::<i64>().ok()? * 3600 + mm.parse::<i64>().ok()? * 60)
        }
    };
    Some(days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Unix milliseconds -> `2026-11-16T15:47:13.515000Z`.
pub fn rfc3339_ms(ms: u64) -> String {
    let seconds = (ms / 1000) as i64;
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}000Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        ms % 1000
    )
}

/// A Unix timestamp in seconds -> `11-16 08:00`.
pub fn local_stamp_secs(seconds: i64) -> String {
    let offset = local_offset_seconds();
    let shifted = seconds + offset;
    let days = shifted.div_euclid(86_400);
    let rem = shifted.rem_euclid(86_400);
    let (_, month, day) = civil_from_days(days);
    format!(
        "{:02}-{:02} {:02}:{:02}",
        month,
        day,
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// The machine's current offset from UTC in seconds. Asked of the C library
/// on every call (no subprocess, no cache), so daylight saving and travel
/// never leave the reset times an hour off. Safe on any thread.
fn local_offset_seconds() -> i64 {
    unsafe extern "C" {
        // POSIX; the `libc` crate does not export it on every target.
        fn tzset();
    }
    // SAFETY: `time` and `localtime_r` only write to the locals passed in;
    // `tzset` re-reads the zone so a changed TZ is noticed.
    unsafe {
        tzset();
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: u64 = 1_800_000_000_000;

    #[test]
    fn rfc3339_handles_fractions_and_offsets() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_rfc3339("2026-11-16T15:47:13.515Z"),
            Some(1_794_844_033)
        );
        assert_eq!(
            parse_rfc3339("2026-11-16T23:47:13+08:00"),
            parse_rfc3339("2026-11-16T15:47:13Z")
        );
        assert_eq!(
            parse_rfc3339("2026-11-13T03:41:51.334138+00:00"),
            parse_rfc3339("2026-11-13T03:41:51Z")
        );
        assert_eq!(
            parse_rfc3339("2026-11-16T10:47:13-05:00"),
            parse_rfc3339("2026-11-16T15:47:13Z")
        );
        assert_eq!(parse_rfc3339("not a time"), None);
        assert_eq!(parse_rfc3339("2026-13-01T00:00:00Z"), None);
        // What `rfc3339_ms` writes reads back.
        assert_eq!(
            parse_rfc3339(&rfc3339_ms(NOW_MS)),
            Some((NOW_MS / 1000) as i64)
        );
    }

    #[test]
    fn local_offset_matches_the_system_clock() {
        let text = String::from_utf8(
            std::process::Command::new("date")
                .arg("+%z")
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let text = text.trim();
        let sign = if text.starts_with('-') { -1 } else { 1 };
        let (hh, mm) = text[1..].split_at(2);
        let expected = sign * (hh.parse::<i64>().unwrap() * 3600 + mm.parse::<i64>().unwrap() * 60);
        assert_eq!(local_offset_seconds(), expected);
    }
}
