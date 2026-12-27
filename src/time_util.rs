use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClockTime {
    pub hour: u8,
    pub minute: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTimeParts {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn format_duration_human(secs: u64) -> String {
    if secs == 0 {
        return "0s".to_string();
    }
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    let mins = (secs % 3_600) / 60;
    let rem_secs = secs % 60;

    let mut parts = Vec::with_capacity(4);
    if days > 0 {
        parts.push(format!("{}d", days));
    }
    if hours > 0 {
        parts.push(format!("{}h", hours));
    }
    if mins > 0 {
        parts.push(format!("{}m", mins));
    }
    if rem_secs > 0 || parts.is_empty() {
        parts.push(format!("{}s", rem_secs));
    }
    parts.join(" ")
}

/// Computes the next local occurrence of `target` (HH:MM:00) strictly after `now_unix`.
pub fn next_local_occurrence_unix(target: LocalClockTime) -> Result<u64, String> {
    let now = now_unix();
    let local_now = unix_to_local_parts(now)?;

    let today_candidate = DateTimeParts {
        year: local_now.year,
        month: local_now.month,
        day: local_now.day,
        hour: target.hour,
        minute: target.minute,
        second: 0,
    };

    if let Ok(ts) = local_parts_to_unix(today_candidate) {
        if ts > now {
            return Ok(ts);
        }
    }

    let (ny, nm, nd) = next_calendar_day(local_now.year, local_now.month, local_now.day);
    let tomorrow_candidate = DateTimeParts {
        year: ny,
        month: nm,
        day: nd,
        hour: target.hour,
        minute: target.minute,
        second: 0,
    };

    let ts = local_parts_to_unix(tomorrow_candidate)?;
    if ts <= now {
        // Fallback across extreme DST jumps: advance 24h from now and retry
        return Ok(now + 86_400);
    }
    Ok(ts)
}

pub fn format_local_timestamp(unix_secs: u64) -> String {
    match unix_to_local_parts(unix_secs) {
        Ok(p) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            p.year, p.month, p.day, p.hour, p.minute, p.second
        ),
        Err(_) => format!("unix:{}", unix_secs),
    }
}

/// Converts a UTC civil date/time to Unix epoch seconds using Howard Hinnant's algorithm.
pub fn utc_parts_to_unix(p: DateTimeParts) -> Option<u64> {
    if !(1..=12).contains(&p.month)
        || !(1..=31).contains(&p.day)
        || p.hour > 23
        || p.minute > 59
        || p.second > 59
    {
        return None;
    }
    let y = p.year as i64 - if p.month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = p.month as u64;
    let d = p.day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = days * 86_400 + p.hour as i64 * 3_600 + p.minute as i64 * 60 + p.second as i64;
    if secs < 0 {
        None
    } else {
        Some(secs as u64)
    }
}

/// Parses an ISO-8601 UTC timestamp like `2026-12-22T21:15:03.1234567Z` into Unix seconds.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn parse_iso8601_utc_to_unix(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let parts = DateTimeParts {
        year: s[0..4].parse().ok()?,
        month: s[5..7].parse().ok()?,
        day: s[8..10].parse().ok()?,
        hour: s[11..13].parse().ok()?,
        minute: s[14..16].parse().ok()?,
        second: s[17..19].parse().ok()?,
    };
    let mut unix = utc_parts_to_unix(parts)? as i64;

    // Handle optional timezone offset such as +0300, +03:00, -0500, or Z
    let rest = &s[19..];
    let tz_start = rest.find(['+', '-', 'Z', 'z']);
    if let Some(idx) = tz_start {
        let tz = &rest[idx..];
        if !tz.starts_with('Z') && !tz.starts_with('z') {
            let sign: i64 = if tz.starts_with('+') { 1 } else { -1 };
            let digits: String = tz[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() >= 4 {
                let off_h: i64 = digits[0..2].parse().ok()?;
                let off_m: i64 = digits[2..4].parse().ok()?;
                let offset_secs = sign * (off_h * 3600 + off_m * 60);
                unix -= offset_secs;
            }
        }
    }

    if unix < 0 {
        None
    } else {
        Some(unix as u64)
    }
}

pub fn next_calendar_day(year: i32, month: u8, day: u8) -> (i32, u8, u8) {
    let max_day = days_in_month(year, month);
    if day < max_day {
        (year, month, day + 1)
    } else if month < 12 {
        (year, month + 1, 1)
    } else {
        (year + 1, 1, 1)
    }
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

#[cfg(windows)]
pub fn unix_to_local_parts(unix_secs: u64) -> Result<DateTimeParts, String> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    // Windows FILETIME epoch is 1601-01-01; offset to 1970-01-01 is 11644473600 seconds.
    const UNIX_TO_FILETIME_SECS: u64 = 11_644_473_600;
    let ticks = unix_secs
        .checked_add(UNIX_TO_FILETIME_SECS)
        .and_then(|s| s.checked_mul(10_000_000))
        .ok_or_else(|| "timestamp overflow".to_string())?;
    let ft = FILETIME {
        dwLowDateTime: (ticks & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };

    unsafe {
        let mut utc_st: SYSTEMTIME = core::mem::zeroed();
        if FileTimeToSystemTime(&ft, &mut utc_st) == 0 {
            return Err("FileTimeToSystemTime failed".to_string());
        }
        let mut local_st: SYSTEMTIME = core::mem::zeroed();
        if SystemTimeToTzSpecificLocalTime(core::ptr::null(), &utc_st, &mut local_st) == 0 {
            return Err("SystemTimeToTzSpecificLocalTime failed".to_string());
        }
        Ok(DateTimeParts {
            year: local_st.wYear as i32,
            month: local_st.wMonth as u8,
            day: local_st.wDay as u8,
            hour: local_st.wHour as u8,
            minute: local_st.wMinute as u8,
            second: local_st.wSecond as u8,
        })
    }
}

#[cfg(windows)]
pub fn local_parts_to_unix(parts: DateTimeParts) -> Result<u64, String> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

    const UNIX_TO_FILETIME_SECS: u64 = 11_644_473_600;
    let local_st = SYSTEMTIME {
        wYear: parts.year as u16,
        wMonth: parts.month as u16,
        wDayOfWeek: 0,
        wDay: parts.day as u16,
        wHour: parts.hour as u16,
        wMinute: parts.minute as u16,
        wSecond: parts.second as u16,
        wMilliseconds: 0,
    };

    unsafe {
        let mut utc_st: SYSTEMTIME = core::mem::zeroed();
        if TzSpecificLocalTimeToSystemTime(core::ptr::null(), &local_st, &mut utc_st) == 0 {
            return Err("TzSpecificLocalTimeToSystemTime failed".to_string());
        }
        let mut ft: FILETIME = core::mem::zeroed();
        if SystemTimeToFileTime(&utc_st, &mut ft) == 0 {
            return Err("SystemTimeToFileTime failed".to_string());
        }
        let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
        let secs_since_1601 = ticks / 10_000_000;
        secs_since_1601
            .checked_sub(UNIX_TO_FILETIME_SECS)
            .ok_or_else(|| "timestamp before Unix epoch".to_string())
    }
}

#[cfg(unix)]
pub fn unix_to_local_parts(unix_secs: u64) -> Result<DateTimeParts, String> {
    unsafe {
        let t = unix_secs as libc::time_t;
        let mut tm: libc::tm = core::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return Err("localtime_r failed".to_string());
        }
        Ok(DateTimeParts {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u8,
            day: tm.tm_mday as u8,
            hour: tm.tm_hour as u8,
            minute: tm.tm_min as u8,
            second: tm.tm_sec as u8,
        })
    }
}

#[cfg(unix)]
pub fn local_parts_to_unix(parts: DateTimeParts) -> Result<u64, String> {
    unsafe {
        let mut tm: libc::tm = core::mem::zeroed();
        tm.tm_year = parts.year - 1900;
        tm.tm_mon = parts.month as libc::c_int - 1;
        tm.tm_mday = parts.day as libc::c_int;
        tm.tm_hour = parts.hour as libc::c_int;
        tm.tm_min = parts.minute as libc::c_int;
        tm.tm_sec = parts.second as libc::c_int;
        tm.tm_isdst = -1;
        let t = libc::mktime(&mut tm);
        if t < 0 {
            return Err("mktime failed".to_string());
        }
        Ok(t as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_durations() {
        assert_eq!(format_duration_human(0), "0s");
        assert_eq!(format_duration_human(45), "45s");
        assert_eq!(format_duration_human(60), "1m");
        assert_eq!(format_duration_human(90), "1m 30s");
        assert_eq!(format_duration_human(3600), "1h");
        assert_eq!(format_duration_human(5405), "1h 30m 5s");
        assert_eq!(format_duration_human(90_061), "1d 1h 1m 1s");
    }

    #[test]
    fn parses_iso8601_timestamps() {
        assert_eq!(parse_iso8601_utc_to_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601_utc_to_unix("2026-12-22T21:15:03.1234567Z"),
            Some(1_797_974_103)
        );
        // With timezone offset (+0300 -> 3 hours ahead of UTC)
        assert_eq!(
            parse_iso8601_utc_to_unix("2026-12-23 00:15:03 +0300"),
            Some(1_797_974_103)
        );
    }

    #[test]
    fn next_day_rolls_over_leap_and_year() {
        assert_eq!(next_calendar_day(2024, 2, 28), (2024, 2, 29));
        assert_eq!(next_calendar_day(2024, 2, 29), (2024, 3, 1));
        assert_eq!(next_calendar_day(2025, 2, 28), (2025, 3, 1));
        assert_eq!(next_calendar_day(2026, 12, 31), (2027, 1, 1));
    }

    #[test]
    fn next_local_occurrence_is_in_future_within_24h() {
        let now = now_unix();
        let local = unix_to_local_parts(now).unwrap();
        // Same minute -> must schedule tomorrow
        let same_min = LocalClockTime {
            hour: local.hour,
            minute: local.minute,
        };
        let ts = next_local_occurrence_unix(same_min).unwrap();
        assert!(ts > now);
        assert!(ts - now <= 25 * 3600);

        // Two minutes ahead -> today (within ~2 minutes)
        let future_min = (local.minute + 2) % 60;
        let future_hour = if local.minute + 2 >= 60 {
            (local.hour + 1) % 24
        } else {
            local.hour
        };
        let ts2 = next_local_occurrence_unix(LocalClockTime {
            hour: future_hour,
            minute: future_min,
        })
        .unwrap();
        assert!(ts2 > now);
        assert!(ts2 - now <= 180);
    }
}
