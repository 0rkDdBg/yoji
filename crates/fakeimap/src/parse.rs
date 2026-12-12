//! Parsing of client commands into tokens, sequence sets and dates.

/// Token of a command. Literals have already been read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tok {
    Atom(String),
    Str(Vec<u8>),
    List(Vec<Tok>),
}

impl Tok {
    pub fn atom_upper(&self) -> Option<String> {
        match self {
            Tok::Atom(a) => Some(a.to_ascii_uppercase()),
            _ => None,
        }
    }

    /// Returns the token as a string, whether it is an atom, a quoted
    /// string or a literal.
    pub fn text(&self) -> Option<String> {
        match self {
            Tok::Atom(a) => Some(a.clone()),
            Tok::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
            Tok::List(_) => None,
        }
    }
}

/// Marker for the position of a literal in a command line. NUL never
/// appears in a valid command.
pub const LITERAL_MARK: u8 = 0;

/// Tokenizes `line`, where each literal was replaced by
/// `LITERAL_MARK <index> LITERAL_MARK` and its bytes put in `literals`.
pub fn tokenize(line: &[u8], literals: &[Vec<u8>]) -> Result<Vec<Tok>, String> {
    let mut pos = 0;
    let toks = list_body(line, &mut pos, literals, false)?;
    if pos != line.len() {
        return Err("unbalanced parenthesis".into());
    }
    Ok(toks)
}

fn list_body(s: &[u8], pos: &mut usize, literals: &[Vec<u8>], nested: bool) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    while *pos < s.len() {
        match s[*pos] {
            b' ' => *pos += 1,
            b'(' => {
                *pos += 1;
                out.push(Tok::List(list_body(s, pos, literals, true)?));
            }
            b')' => {
                if !nested {
                    return Err("unexpected )".into());
                }
                *pos += 1;
                return Ok(out);
            }
            b'"' => {
                *pos += 1;
                let mut v = Vec::new();
                loop {
                    let Some(&c) = s.get(*pos) else { return Err("unterminated string".into()) };
                    *pos += 1;
                    match c {
                        b'\\' => {
                            let Some(&e) = s.get(*pos) else { return Err("bad escape".into()) };
                            v.push(e);
                            *pos += 1;
                        }
                        b'"' => break,
                        _ => v.push(c),
                    }
                }
                out.push(Tok::Str(v));
            }
            LITERAL_MARK => {
                let end = s[*pos + 1..].iter().position(|&b| b == LITERAL_MARK).ok_or("bad literal mark")? + *pos + 1;
                let index: usize = std::str::from_utf8(&s[*pos + 1..end])
                    .ok()
                    .and_then(|n| n.parse().ok())
                    .ok_or("bad literal index")?;
                out.push(Tok::Str(literals.get(index).ok_or("missing literal")?.clone()));
                *pos = end + 1;
            }
            _ => {
                let start = *pos;
                let mut depth = 0;
                while *pos < s.len() {
                    match s[*pos] {
                        b'[' => depth += 1,
                        b']' => depth -= 1,
                        b' ' | b')' | b'(' if depth == 0 => break,
                        _ => {}
                    }
                    *pos += 1;
                }
                out.push(Tok::Atom(String::from_utf8_lossy(&s[start..*pos]).into_owned()));
            }
        }
    }
    if nested {
        return Err("unterminated list".into());
    }
    Ok(out)
}

/// Parses a sequence set such as `1,3:5,7:*`, resolving `*` to `max`.
pub fn sequence_set(s: &str, max: u32) -> Option<Vec<(u32, u32)>> {
    let num = |p: &str| if p == "*" { Some(max) } else { p.parse::<u32>().ok() };
    s.split(',')
        .map(|part| match part.split_once(':') {
            Some((a, b)) => {
                let (a, b) = (num(a)?, num(b)?);
                Some((a.min(b), a.max(b)))
            }
            None => {
                let n = num(part)?;
                Some((n, n))
            }
        })
        .collect()
}

pub fn in_set(set: &[(u32, u32)], n: u32) -> bool {
    set.iter().any(|&(a, b)| (a..=b).contains(&n))
}

/// Formats a sorted list of numbers as a compact sequence set.
pub fn format_set(nums: &[u32]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < nums.len() {
        let start = nums[i];
        let mut end = start;
        while i + 1 < nums.len() && nums[i + 1] == end + 1 {
            i += 1;
            end = nums[i];
        }
        out.push(if start == end { start.to_string() } else { format!("{start}:{end}") });
        i += 1;
    }
    out.join(",")
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Formats a Unix time as INTERNALDATE, such as `17-Oct-2026 21:00:00 +0800`.
pub fn format_internal_date(unix: i64, offset_minutes: i64) -> String {
    let local = unix + offset_minutes * 60;
    let (y, m, d) = civil_from_days(local.div_euclid(86_400));
    let secs = local.rem_euclid(86_400);
    let sign = if offset_minutes < 0 { '-' } else { '+' };
    let off = offset_minutes.abs();
    format!(
        "{d:02}-{}-{y} {:02}:{:02}:{:02} {sign}{:02}{:02}",
        MONTHS[(m - 1) as usize],
        secs / 3600,
        secs / 60 % 60,
        secs % 60,
        off / 60,
        off % 60
    )
}

/// Parses a SEARCH date such as `1-Oct-2026` as the Unix time of its
/// midnight UTC.
pub fn parse_search_date(s: &str) -> Option<i64> {
    let mut it = s.split('-');
    let d: i64 = it.next()?.parse().ok()?;
    let month = it.next()?;
    let m = MONTHS.iter().position(|&n| n.eq_ignore_ascii_case(month))? as i64 + 1;
    let y: i64 = it.next()?.parse().ok()?;
    Some(days_from_civil(y, m, d) * 86_400)
}

/// Parses an APPEND date-time such as `17-Oct-2026 21:00:00 +0800` as Unix
/// time.
pub fn parse_internal_date(s: &str) -> Option<i64> {
    let (date, rest) = s.trim().split_once(' ')?;
    let (time, zone) = rest.split_once(' ')?;
    let day = parse_search_date(date.trim())?;
    let mut t = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, mi, se) = (t.next()??, t.next()??, t.next()??);
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    let z: i64 = zone[1..].parse().ok()?;
    Some(day + h * 3600 + mi * 60 + se - sign * ((z / 100) * 3600 + (z % 100) * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_with_sections_lists_and_literals() {
        let line = b"A1 UID FETCH 1:* (UID BODY.PEEK[HEADER.FIELDS (FROM TO)] FLAGS) \"a \\\"q\\\"\" \x000\x00";
        let toks = tokenize(line, &[b"lit".to_vec()]).unwrap();
        assert_eq!(toks[0], Tok::Atom("A1".into()));
        assert_eq!(
            toks[4],
            Tok::List(vec![
                Tok::Atom("UID".into()),
                Tok::Atom("BODY.PEEK[HEADER.FIELDS (FROM TO)]".into()),
                Tok::Atom("FLAGS".into())
            ])
        );
        assert_eq!(toks[5], Tok::Str(b"a \"q\"".to_vec()));
        assert_eq!(toks[6], Tok::Str(b"lit".to_vec()));
    }

    #[test]
    fn sets_and_dates() {
        assert_eq!(sequence_set("5:*,2", 9), Some(vec![(5, 9), (2, 2)]));
        assert_eq!(sequence_set("12:*", 9), Some(vec![(9, 12)]), "n:* above the maximum still includes it");
        assert_eq!(format_set(&[1, 2, 3, 5, 7, 8]), "1:3,5,7:8");
        let t = parse_internal_date("17-Oct-2026 21:00:00 +0800").unwrap();
        assert_eq!(format_internal_date(t, 480), "17-Oct-2026 21:00:00 +0800");
        assert_eq!(format_internal_date(t, 0), "17-Oct-2026 13:00:00 +0000");
        assert_eq!(parse_search_date("1-Oct-2026"), Some(1_790_812_800));
    }
}
