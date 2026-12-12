//! mbox files, as other mail programs export and import them. Messages
//! follow one another, each starting with a `From ` line. Files are written
//! as mboxrd: a body line that starts with `From ` after any number of `>`
//! gets one more `>`, which is removed on reading.

/// Returns whether `bytes` are an mbox rather than a single message, that
/// is, whether they start with a `From ` line.
pub fn is_mbox(bytes: &[u8]) -> bool {
    bytes.starts_with(b"From ")
}

/// Splits an mbox into messages, with CRLF line endings as IMAP expects. A
/// `From ` line starts a message at the top of the file or after an empty
/// line. Quoted `From ` lines are unquoted.
pub fn split(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut current: Option<Vec<u8>> = None;
    let mut blank_before = true;
    for line in bytes.split_inclusive(|&b| b == b'\n') {
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        if blank_before && text.starts_with(b"From ") {
            if let Some(m) = current.take() {
                out.push(finish(m));
            }
            current = Some(Vec::new());
            blank_before = false;
            continue;
        }
        blank_before = text.is_empty();
        let Some(m) = current.as_mut() else { continue };
        let quoted = text.iter().take_while(|&&b| b == b'>').count();
        let text = if quoted > 0 && text[quoted..].starts_with(b"From ") { &text[1..] } else { text };
        m.extend_from_slice(text);
        m.extend_from_slice(b"\r\n");
    }
    if let Some(m) = current {
        out.push(finish(m));
    }
    out.retain(|m| !m.is_empty());
    out
}

/// Strips the empty line that preceded the next `From ` line from a split
/// message.
fn finish(mut m: Vec<u8>) -> Vec<u8> {
    if m.ends_with(b"\r\n\r\n") {
        m.truncate(m.len() - 2);
    }
    m
}

/// Formats one message as an mbox entry: the `From ` line (`sender`, and
/// `date` in Unix seconds, UTC), the message with LF line endings and
/// `From ` lines quoted, and a terminating empty line.
pub fn entry(raw: &[u8], sender: &str, date: i64) -> Vec<u8> {
    let sender = sender.trim();
    let sender = if sender.is_empty() || sender.contains(char::is_whitespace) { "MAILER-DAEMON" } else { sender };
    let mut out = format!("From {sender} {}\n", asctime(date)).into_bytes();
    out.reserve(raw.len() + 64);
    for line in raw.split_inclusive(|&b| b == b'\n') {
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        let quoted = text.iter().take_while(|&&b| b == b'>').count();
        if text[quoted..].starts_with(b"From ") {
            out.push(b'>');
        }
        out.extend_from_slice(text);
        out.push(b'\n');
    }
    out.push(b'\n');
    out
}

/// Formats a time as the `From ` line does: "Sat Oct  3 20:00:00 2026".
fn asctime(unix: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{} {} {:>2} {:02}:{:02}:{:02} {}",
        DAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        day,
        secs / 3600,
        secs % 3600 / 60,
        secs % 60,
        year
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_from_line_dates() {
        assert_eq!(asctime(0), "Thu Jan  1 00:00:00 1970");
        assert_eq!(asctime(1_792_281_600), "Sun Oct 18 00:00:00 2026");
        assert_eq!(asctime(951_782_400 + 3661), "Tue Feb 29 01:01:01 2000");
    }

    #[test]
    fn entries_round_trip() {
        let one = b"From: a@b.c\r\nSubject: one\r\n\r\nFrom here on\r\n>From quoted\r\nend\r\n".to_vec();
        let two = b"From: d@e.f\r\nSubject: two\r\n\r\nno newline at the end".to_vec();
        let mut file = entry(&one, "a@b.c", 0);
        file.extend(entry(&two, "", 1_792_281_600));
        let text = String::from_utf8(file.clone()).unwrap();
        assert!(text.starts_with("From a@b.c Thu Jan  1 00:00:00 1970\nFrom: a@b.c\n"), "{text}");
        assert!(text.contains("\n\n>From here on\n>>From quoted\nend\n\nFrom MAILER-DAEMON Sun Oct 18"), "{text}");
        assert!(text.ends_with("no newline at the end\n\n"));
        assert!(is_mbox(&file));
        let back = split(&file);
        assert_eq!(back, [one, [two, b"\r\n".to_vec()].concat()]);
    }

    #[test]
    fn from_line_inside_paragraph_is_text() {
        let file = b"From x Thu Jan  1 00:00:00 1970\nSubject: a\n\nline\nFrom inside, not after a blank line\n\nFrom y Thu Jan  1 00:00:00 1970\nSubject: b\n\nb\n";
        let back = split(file);
        assert_eq!(back.len(), 2);
        assert!(String::from_utf8_lossy(&back[0]).contains("line\r\nFrom inside"));
        assert_eq!(back[1], b"Subject: b\r\n\r\nb\r\n");
        assert!(split(b"Subject: not an mbox\r\n\r\nx").is_empty());
        assert!(!is_mbox(b"Subject: x\r\n"));
    }
}
