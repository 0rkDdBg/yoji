//! Date formatting for the Date header and for human-readable text.

/// Converts days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

struct Local {
    year: i64,
    month: u32,
    day: u32,
    hour: i64,
    minute: i64,
    second: i64,
    weekday: usize,
}

fn local(unix: i64, tz_offset: i32) -> Local {
    let t = unix + i64::from(tz_offset) * 60;
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    Local {
        year,
        month,
        day,
        hour: secs / 3600,
        minute: secs / 60 % 60,
        second: secs % 60,
        // 1970-01-01 was a Thursday.
        weekday: (days + 4).rem_euclid(7) as usize,
    }
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Formats an RFC 5322 date such as `Sun, 18 Oct 2026 15:30:00 +0800`.
/// `tz_offset` is in minutes east of UTC.
pub fn rfc5322_date(unix: i64, tz_offset: i32) -> String {
    let l = local(unix, tz_offset);
    let sign = if tz_offset < 0 { '-' } else { '+' };
    let off = tz_offset.unsigned_abs();
    format!(
        "{}, {} {} {} {:02}:{:02}:{:02} {sign}{:02}{:02}",
        DAYS[l.weekday],
        l.day,
        MONTHS[l.month as usize - 1],
        l.year,
        l.hour,
        l.minute,
        l.second,
        off / 60,
        off % 60
    )
}

/// Formats a Chinese date such as `2026年10月18日 15:30`, used in reply and
/// forward headers.
pub fn chinese_date(unix: i64, tz_offset: i32) -> String {
    let l = local(unix, tz_offset);
    format!("{}年{}月{}日 {:02}:{:02}", l.year, l.month, l.day, l.hour, l.minute)
}

/// Formats an English date such as `Sun, Oct 18, 2026 at 15:30`. This is the
/// English counterpart of `chinese_date`.
pub fn english_date(unix: i64, tz_offset: i32) -> String {
    let l = local(unix, tz_offset);
    let (day, month) = (DAYS[l.weekday], MONTHS[l.month as usize - 1]);
    format!("{day}, {month} {}, {} at {:02}:{:02}", l.day, l.year, l.hour, l.minute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        // 2026-10-18 07:30:00 UTC, a Sunday.
        let t = 1_792_281_600 + 7 * 3600 + 30 * 60;
        assert_eq!(rfc5322_date(t, 480), "Sun, 18 Oct 2026 15:30:00 +0800");
        assert_eq!(rfc5322_date(t, 0), "Sun, 18 Oct 2026 07:30:00 +0000");
        assert_eq!(rfc5322_date(t, -330), "Sun, 18 Oct 2026 02:00:00 -0530");
        assert_eq!(chinese_date(t, 480), "2026年10月18日 15:30");
        assert_eq!(english_date(t, 480), "Sun, Oct 18, 2026 at 15:30");
        assert_eq!(rfc5322_date(951_782_400, 0), "Tue, 29 Feb 2000 00:00:00 +0000");
    }
}
