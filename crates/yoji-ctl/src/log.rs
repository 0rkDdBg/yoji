//! The sync log in the data directory, `sync.log`. It records unusual server
//! behaviour for troubleshooting, and holds nothing secret: no passwords and
//! no message text.

use std::io::Write;
use std::path::Path;

use yoji_store::AccountId;

/// Formats a Unix time in UTC, as in `2026-10-18 01:02:03Z`.
pub fn utc(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Appends a line to the log at `path`, keeping one older file once the log
/// exceeds a megabyte.
pub fn note(path: &Path, account: AccountId, mailbox: Option<&str>, text: &str) {
    if std::fs::metadata(path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
    let line = format!(
        "{} 账号 {account} {}{text}\n",
        utc(yoji_store::now()),
        mailbox.map_or(String::new(), |m| format!("「{m}」"))
    );
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn utc_dates() {
        assert_eq!(super::utc(0), "1970-01-01 00:00:00Z");
        assert_eq!(super::utc(1_792_281_600 + 3_723), "2026-10-18 01:02:03Z");
        assert_eq!(super::utc(951_782_400), "2000-02-29 00:00:00Z");
    }
}
