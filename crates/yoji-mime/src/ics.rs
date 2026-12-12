//! Meeting invitations. Parses as much of a message's iCalendar data
//! (RFC 5545) as the reader's invitation card needs, and builds the reply
//! (iTIP REPLY, RFC 5546).

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::{Offset, TimeZone};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub addr: String,
    pub name: Option<String>,
    /// NEEDS-ACTION, ACCEPTED, TENTATIVE, DECLINED…, in upper case.
    pub partstat: Option<String>,
}

/// Start or end time, as seconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// An exact instant.
    At(i64),
    /// A wall-clock time in an unknown zone or in no zone. Read as UTC, it
    /// gives that wall-clock time.
    Floating(i64),
    /// A whole day, as its midnight read in UTC.
    Day(i64),
}

impl When {
    fn seconds(self) -> i64 {
        match self {
            When::At(s) | When::Floating(s) | When::Day(s) => s,
        }
    }

    fn plus(self, seconds: i64) -> When {
        match self {
            When::At(s) => When::At(s + seconds),
            When::Floating(s) => When::Floating(s + seconds),
            When::Day(s) => When::Day(s + seconds),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Invite {
    /// REQUEST, CANCEL, REPLY, PUBLISH…, in upper case. Empty when absent.
    pub method: String,
    pub uid: String,
    pub sequence: i64,
    pub summary: Option<String>,
    pub location: Option<String>,
    pub description: Option<String>,
    pub start: Option<When>,
    pub end: Option<When>,
    /// Whether the event has a recurrence rule.
    pub repeats: bool,
    /// Whether the event is cancelled (METHOD:CANCEL or STATUS:CANCELLED).
    pub cancelled: bool,
    pub organizer: Option<Person>,
    pub attendees: Vec<Person>,
    /// Unfolded lines that the reply repeats verbatim.
    organizer_line: Option<String>,
    recurrence_line: Option<String>,
}

/// A content line: `NAME;PARAM=value:value`.
#[derive(Debug, Clone)]
struct Line {
    raw: String,
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// Splits text into lines with folding undone.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        match line.chars().next() {
            Some(' ' | '\t') if !out.is_empty() => out.last_mut().expect("not empty").push_str(&line[1..]),
            _ if line.is_empty() => {}
            _ => out.push(line.to_owned()),
        }
    }
    out
}

fn parse_line(raw: &str) -> Option<Line> {
    let end = raw.find([';', ':'])?;
    let name = raw[..end].trim().to_ascii_uppercase();
    let mut params = Vec::new();
    let mut rest = &raw[end..];
    while let Some(after) = rest.strip_prefix(';') {
        let eq = after.find('=')?;
        let key = after[..eq].trim().to_ascii_uppercase();
        let tail = &after[eq + 1..];
        let (value, next) = if let Some(quoted) = tail.strip_prefix('"') {
            let close = quoted.find('"')?;
            (&quoted[..close], &quoted[close + 1..])
        } else {
            let stop = tail.find([';', ':']).unwrap_or(tail.len());
            (&tail[..stop], &tail[stop..])
        };
        params.push((key, value.to_owned()));
        rest = next;
    }
    let value = rest.strip_prefix(':')?.to_owned();
    Some(Line { raw: raw.to_owned(), name, params, value })
}

/// Unescapes a TEXT value.
fn text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}

fn escape(value: &str) -> String {
    value.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,").replace('\n', "\\n")
}

fn person(line: &Line) -> Person {
    let value = line.value.trim();
    let addr = value.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:")).map_or(value, |_| &value[7..]);
    Person {
        addr: addr.trim().to_owned(),
        name: line.param("CN").map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()),
        partstat: line.param("PARTSTAT").map(str::to_ascii_uppercase),
    }
}

/// A yearly time zone transition rule: `FREQ=YEARLY;BYMONTH=3;BYDAY=2SU`.
#[derive(Debug, Clone, Copy)]
struct Rule {
    month: i8,
    nth: i8,
    weekday: Weekday,
    until: Option<DateTime>,
}

impl Rule {
    fn parse(value: &str) -> Option<Rule> {
        let mut yearly = false;
        let (mut month, mut nth, mut weekday, mut until, mut setpos) = (None, None, None, None, None);
        for part in value.split(';') {
            let (k, v) = part.split_once('=')?;
            match k.trim().to_ascii_uppercase().as_str() {
                "FREQ" => yearly = v.eq_ignore_ascii_case("YEARLY"),
                "BYMONTH" => month = v.parse().ok(),
                "BYDAY" => {
                    let split = v.len().checked_sub(2)?;
                    let (n, day) = v.split_at(split);
                    weekday = Some(weekday_of(day)?);
                    nth = if n.is_empty() { None } else { Some(n.trim_start_matches('+').parse().ok()?) };
                }
                "BYSETPOS" => setpos = v.parse().ok(),
                "UNTIL" => until = date_time(v).map(|(dt, _)| dt),
                _ => {}
            }
        }
        if !yearly {
            return None;
        }
        Some(Rule { month: month?, nth: nth.or(setpos).unwrap_or(1), weekday: weekday?, until })
    }

    /// Returns when the rule takes effect in `year`, at wall-clock `time`.
    fn onset(&self, year: i16, time: Time) -> Option<DateTime> {
        let first = Date::new(year, self.month, 1).ok()?;
        Some(first.nth_weekday_of_month(self.nth, self.weekday).ok()?.to_datetime(time))
    }
}

fn weekday_of(code: &str) -> Option<Weekday> {
    Some(match code.to_ascii_uppercase().as_str() {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

/// A VTIMEZONE observance. From `start`, or by `rule` from then on, the
/// clock is `offset` seconds east of UTC.
#[derive(Debug, Clone)]
struct Observance {
    start: DateTime,
    offset: i32,
    rule: Option<Rule>,
}

#[derive(Debug, Clone, Default)]
struct Zone {
    id: String,
    observances: Vec<Observance>,
}

impl Zone {
    /// Returns the offset in effect at `local` on the zone's clock.
    fn offset_at(&self, local: DateTime) -> Option<i32> {
        let mut best: Option<(DateTime, i32)> = None;
        for o in &self.observances {
            let onsets: Vec<DateTime> = match &o.rule {
                None => vec![o.start],
                Some(r) => [local.year() - 1, local.year()]
                    .into_iter()
                    .filter_map(|y| r.onset(y, o.start.time()))
                    .filter(|d| *d >= o.start && r.until.is_none_or(|u| *d <= u))
                    .collect(),
            };
            for d in onsets.into_iter().filter(|d| *d <= local) {
                if best.is_none_or(|(b, _)| d > b) {
                    best = Some((d, o.offset));
                }
            }
        }
        best.map(|(_, o)| o).or_else(|| self.observances.first().map(|o| o.offset))
    }
}

/// Parses `+0800`, `-0500`, `+053000` as seconds east of UTC.
fn utc_offset(value: &str) -> Option<i32> {
    let v = value.trim();
    let (sign, digits) = match v.as_bytes().first()? {
        b'+' => (1, &v[1..]),
        b'-' => (-1, &v[1..]),
        _ => (1, v),
    };
    if !(digits.len() == 4 || digits.len() == 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| digits.get(r).map_or(0, |s| s.parse::<i32>().unwrap_or(0));
    Some(sign * (n(0..2) * 3600 + n(2..4) * 60 + n(4..6)))
}

/// Parses `20261205T150000` or `20261205T070000Z`, and returns whether it
/// is UTC.
fn date_time(value: &str) -> Option<(DateTime, bool)> {
    let v = value.trim();
    let (v, utc) = match v.strip_suffix(['Z', 'z']) {
        Some(v) => (v, true),
        None => (v, false),
    };
    let (date, time) = v.split_once(['T', 't'])?;
    let date = day(date)?;
    if time.len() < 4 || !time.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| time.get(r).map_or(Some(0), |s| s.parse::<i8>().ok());
    let time = Time::new(n(0..2)?, n(2..4)?, n(4..6)?.min(59), 0).ok()?;
    Some((date.to_datetime(time), utc))
}

fn day(value: &str) -> Option<Date> {
    let v = value.trim();
    if v.len() != 8 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Date::new(v[0..4].parse().ok()?, v[4..6].parse().ok()?, v[6..8].parse().ok()?).ok()
}

/// Windows names for the zones Outlook sends most often, for when it omits
/// the VTIMEZONE that defines them.
const WINDOWS_ZONES: &[(&str, &str)] = &[
    ("China Standard Time", "Asia/Shanghai"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("India Standard Time", "Asia/Kolkata"),
    ("GMT Standard Time", "Europe/London"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Eastern Standard Time", "America/New_York"),
    ("Central Standard Time", "America/Chicago"),
    ("Mountain Standard Time", "America/Denver"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("UTC", "UTC"),
];

/// Looks up a zone by name: IANA (`Asia/Shanghai`, also at the end of a
/// longer path such as `/mozilla.org/20050126_1/Asia/Shanghai`) or Windows.
fn zone_by_name(name: &str) -> Option<TimeZone> {
    let name = name.trim();
    if let Ok(tz) = TimeZone::get(name) {
        return Some(tz);
    }
    for (at, _) in name.match_indices('/') {
        if let Ok(tz) = TimeZone::get(&name[at + 1..]) {
            return Some(tz);
        }
    }
    let iana = WINDOWS_ZONES.iter().find(|(w, _)| w.eq_ignore_ascii_case(name))?.1;
    TimeZone::get(iana).ok()
}

fn seconds_in(tz: &TimeZone, dt: DateTime) -> Option<i64> {
    Some(tz.to_ambiguous_timestamp(dt).compatible().ok()?.as_second())
}

/// Parses DTSTART, DTEND and similar properties.
fn when(line: &Line, zones: &[Zone]) -> Option<When> {
    let date_only = line.param("VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE")) || line.value.trim().len() == 8;
    if date_only {
        return Some(When::Day(seconds_in(&TimeZone::UTC, day(&line.value)?.to_datetime(Time::midnight()))?));
    }
    let (dt, utc) = date_time(&line.value)?;
    if utc {
        return Some(When::At(seconds_in(&TimeZone::UTC, dt)?));
    }
    let floating = || seconds_in(&TimeZone::UTC, dt).map(When::Floating);
    let Some(tzid) = line.param("TZID") else { return floating() };
    if let Some(tz) = zone_by_name(tzid) {
        return seconds_in(&tz, dt).map(When::At);
    }
    if let Some(offset) = zones.iter().find(|z| z.id == tzid).and_then(|z| z.offset_at(dt)) {
        let tz = TimeZone::fixed(Offset::from_seconds(offset).ok()?);
        return seconds_in(&tz, dt).map(When::At);
    }
    floating()
}

/// Parses `PT1H30M`, `P1D`, `P2W` into seconds.
fn duration(value: &str) -> Option<i64> {
    let v = value.trim().trim_start_matches('+');
    let v = v.strip_prefix(['P', 'p'])?;
    let (mut total, mut n, mut in_time) = (0i64, String::new(), false);
    for c in v.chars() {
        match c.to_ascii_uppercase() {
            'T' => in_time = true,
            d if d.is_ascii_digit() => n.push(d),
            unit => {
                let k: i64 = n.parse().ok()?;
                n.clear();
                total += k * match (unit, in_time) {
                    ('W', false) => 7 * 86400,
                    ('D', false) => 86400,
                    ('H', true) => 3600,
                    ('M', true) => 60,
                    ('S', true) => 1,
                    _ => return None,
                };
            }
        }
    }
    Some(total)
}

/// Parses the main event of an iCalendar text: the first VEVENT that is not
/// a modified occurrence of a series, or else the first VEVENT.
pub fn parse(calendar: &str) -> Option<Invite> {
    let mut method = String::new();
    let mut zones: Vec<Zone> = Vec::new();
    let mut events: Vec<Vec<Line>> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut observance: Option<(Option<DateTime>, Option<i32>, Option<Rule>)> = None;
    for raw in unfold(calendar) {
        let Some(line) = parse_line(&raw) else { continue };
        match line.name.as_str() {
            "BEGIN" => {
                let what = line.value.trim().to_ascii_uppercase();
                match what.as_str() {
                    "VEVENT" if stack.last().is_some_and(|s| s == "VCALENDAR") => events.push(Vec::new()),
                    "VTIMEZONE" => zones.push(Zone::default()),
                    "STANDARD" | "DAYLIGHT" => observance = Some((None, None, None)),
                    _ => {}
                }
                stack.push(what);
                continue;
            }
            "END" => {
                if let Some(top) = stack.pop()
                    && matches!(top.as_str(), "STANDARD" | "DAYLIGHT")
                    && let Some((Some(start), Some(offset), rule)) = observance.take()
                    && let Some(zone) = zones.last_mut()
                {
                    zone.observances.push(Observance { start, offset, rule });
                }
                continue;
            }
            _ => {}
        }
        match stack.last().map(String::as_str) {
            Some("VCALENDAR") if line.name == "METHOD" => method = line.value.trim().to_ascii_uppercase(),
            Some("VTIMEZONE") if line.name == "TZID" => {
                if let Some(z) = zones.last_mut() {
                    z.id = line.value.trim().to_owned();
                }
            }
            Some("STANDARD" | "DAYLIGHT") => {
                if let Some(o) = observance.as_mut() {
                    match line.name.as_str() {
                        "DTSTART" => o.0 = date_time(&line.value).map(|(dt, _)| dt),
                        "TZOFFSETTO" => o.1 = utc_offset(&line.value),
                        "RRULE" => o.2 = Rule::parse(&line.value),
                        _ => {}
                    }
                }
            }
            Some("VEVENT") if stack.len() == 2 => {
                if let Some(e) = events.last_mut() {
                    e.push(line);
                }
            }
            _ => {}
        }
    }
    let event = events.iter().find(|e| !e.iter().any(|l| l.name == "RECURRENCE-ID")).or(events.first())?;
    let get = |name: &str| event.iter().find(|l| l.name == name);
    let mut invite = Invite {
        cancelled: method == "CANCEL"
            || get("STATUS").is_some_and(|l| l.value.trim().eq_ignore_ascii_case("CANCELLED")),
        method,
        uid: get("UID").map(|l| l.value.trim().to_owned()).unwrap_or_default(),
        sequence: get("SEQUENCE").and_then(|l| l.value.trim().parse().ok()).unwrap_or(0),
        summary: get("SUMMARY").map(|l| text(&l.value)).filter(|s| !s.trim().is_empty()),
        location: get("LOCATION").map(|l| text(&l.value)).filter(|s| !s.trim().is_empty()),
        description: get("DESCRIPTION").map(|l| text(&l.value)).filter(|s| !s.trim().is_empty()),
        start: get("DTSTART").and_then(|l| when(l, &zones)),
        end: get("DTEND").and_then(|l| when(l, &zones)),
        repeats: get("RRULE").is_some() || get("RDATE").is_some(),
        organizer: get("ORGANIZER").map(person),
        attendees: event.iter().filter(|l| l.name == "ATTENDEE").map(person).collect(),
        organizer_line: get("ORGANIZER").map(|l| l.raw.clone()),
        recurrence_line: get("RECURRENCE-ID").map(|l| l.raw.clone()),
    };
    if invite.end.is_none()
        && let (Some(start), Some(d)) = (invite.start, get("DURATION").and_then(|l| duration(&l.value)))
    {
        invite.end = Some(start.plus(d));
    }
    if invite.end.is_some_and(|e| e.seconds() < invite.start.map_or(i64::MIN, When::seconds)) {
        invite.end = None;
    }
    Some(invite)
}

/// Folds a line at 75 octets, as RFC 5545 recommends, never inside a
/// character.
fn fold(line: &str, out: &mut String) {
    let mut width = 0;
    for c in line.chars() {
        if width + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            width = 1;
        }
        out.push(c);
        width += c.len_utf8();
    }
    out.push_str("\r\n");
}

fn utc_stamp(seconds: i64) -> String {
    let dt = jiff::Timestamp::from_second(seconds).unwrap_or(jiff::Timestamp::UNIX_EPOCH).to_zoned(TimeZone::UTC);
    dt.strftime("%Y%m%dT%H%M%SZ").to_string()
}

/// Builds the reply to `invite` from `me` (address and name). `partstat` is
/// ACCEPTED, TENTATIVE or DECLINED. `now` is seconds since 1970, for
/// DTSTAMP.
pub fn reply(invite: &Invite, me: &str, my_name: Option<&str>, partstat: &str, now: i64) -> String {
    let mut out = String::new();
    let mut put = |line: &str| fold(line, &mut out);
    put("BEGIN:VCALENDAR");
    put("PRODID:-//Mail Client//EN");
    put("VERSION:2.0");
    put("METHOD:REPLY");
    put("BEGIN:VEVENT");
    put(&format!("UID:{}", invite.uid));
    put(&format!("DTSTAMP:{}", utc_stamp(now)));
    if invite.sequence != 0 {
        put(&format!("SEQUENCE:{}", invite.sequence));
    }
    if let Some(r) = &invite.recurrence_line {
        put(r);
    }
    match (&invite.organizer_line, &invite.organizer) {
        (Some(line), _) => put(line),
        (None, Some(o)) => put(&format!("ORGANIZER:mailto:{}", o.addr)),
        _ => {}
    }
    let cn = my_name.map(|n| format!(";CN=\"{}\"", n.replace('"', ""))).unwrap_or_default();
    put(&format!("ATTENDEE;PARTSTAT={partstat}{cn}:mailto:{me}"));
    if let Some(s) = &invite.summary {
        put(&format!("SUMMARY:{}", escape(s)));
    }
    match invite.start {
        Some(When::At(s)) => put(&format!("DTSTART:{}", utc_stamp(s))),
        Some(When::Day(s)) => put(&format!("DTSTART;VALUE=DATE:{}", &utc_stamp(s)[..8])),
        _ => {}
    }
    match invite.end {
        Some(When::At(s)) => put(&format!("DTEND:{}", utc_stamp(s))),
        Some(When::Day(s)) => put(&format!("DTEND;VALUE=DATE:{}", &utc_stamp(s)[..8])),
        _ => {}
    }
    put("END:VEVENT");
    put("END:VCALENDAR");
    out
}

/// Rebuilds a line from its parts, quoting parameter values that need it.
fn write_line(name: &str, params: &[(String, String)], value: &str) -> String {
    let mut out = name.to_owned();
    for (k, v) in params {
        let v = v.replace('"', "");
        if v.contains([':', ';', ',']) {
            out.push_str(&format!(";{k}=\"{v}\""));
        } else {
            out.push_str(&format!(";{k}={v}"));
        }
    }
    out.push(':');
    out.push_str(value);
    out
}

/// Converts the invitation into the form a server calendar stores (RFC 4791
/// §4.1). METHOD is removed, `me`'s answer (`partstat`) is set when given,
/// and the organizer is marked as reached by mail (SCHEDULE-AGENT=CLIENT,
/// RFC 6638 §7.1), so that the server does not reply on the user's behalf a
/// second time.
pub fn for_calendar(calendar: &str, me: Option<&str>, partstat: Option<&str>) -> String {
    let mut out = String::new();
    for raw in unfold(calendar) {
        let Some(line) = parse_line(&raw) else {
            fold(&raw, &mut out);
            continue;
        };
        let mine = line.name == "ATTENDEE" && me.is_some_and(|m| person(&line).addr.eq_ignore_ascii_case(m.trim()));
        match line.name.as_str() {
            "METHOD" => {}
            "ORGANIZER" if line.param("SCHEDULE-AGENT").is_none() => {
                let mut params = line.params.clone();
                params.push(("SCHEDULE-AGENT".into(), "CLIENT".into()));
                fold(&write_line(&line.name, &params, &line.value), &mut out);
            }
            "ATTENDEE" if mine && partstat.is_some() => {
                let mut params: Vec<(String, String)> =
                    line.params.iter().filter(|(k, _)| k != "PARTSTAT" && k != "RSVP").cloned().collect();
                params.push(("PARTSTAT".into(), partstat.unwrap_or_default().to_owned()));
                fold(&write_line(&line.name, &params, &line.value), &mut out);
            }
            _ => fold(&raw, &mut out),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_invitation_for_calendar() {
        let kept = for_calendar(OUTLOOK, Some("LiLei@163.com"), Some("ACCEPTED")).replace("\r\n ", "");
        assert!(!kept.contains("METHOD:"));
        assert!(kept.contains("ORGANIZER;CN=Zhang Wei;SCHEDULE-AGENT=CLIENT:mailto:zhangwei@example.com\r\n"));
        assert!(
            kept.contains("ATTENDEE;ROLE=REQ-PARTICIPANT;CN=Li Lei;PARTSTAT=ACCEPTED:mailto:lilei@163.com\r\n"),
            "{kept}"
        );
        assert!(kept.contains("CN=\"Han, Meimei\":mailto:hmm@example.com"), "others as they were");
        assert!(kept.contains("BEGIN:VTIMEZONE") && kept.contains("BEGIN:VALARM"));
        let i = parse(&kept).unwrap();
        assert_eq!(i.uid, "040000008200E00074C5B7101A82E008");
        assert_eq!(i.attendees[0].partstat.as_deref(), Some("ACCEPTED"));
        // Without an answer, attendees stay as they were.
        assert!(for_calendar(OUTLOOK, None, None).contains("PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=Li Lei"));
    }

    /// An Outlook invitation with a Windows zone name defined by its
    /// VTIMEZONE.
    const OUTLOOK: &str = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nPRODID:Microsoft Exchange Server 2010\r\nVERSION:2.0\r\n\
BEGIN:VTIMEZONE\r\nTZID:Pacific Time (custom)\r\nBEGIN:STANDARD\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:-0700\r\n\
TZOFFSETTO:-0800\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\n\
DTSTART:16010101T020000\r\nTZOFFSETFROM:-0800\r\nTZOFFSETTO:-0700\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3\r\n\
END:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nORGANIZER;CN=Zhang Wei:mailto:zhangwei@example.com\r\n\
ATTENDEE;ROLE=REQ-PARTICIPANT;PARTSTAT=NEEDS-ACTION;RSVP=TRUE;CN=Li Lei:mailto:lilei@163.com\r\n\
ATTENDEE;ROLE=OPT-PARTICIPANT;PARTSTAT=ACCEPTED;CN=\"Han, Meimei\":mailto:hmm@example.com\r\n\
DESCRIPTION;LANGUAGE=zh-CN:第一行\\n第二行\\, 还有逗号\r\nUID:040000008200E00074C5B7101A82E008\r\n\
SUMMARY;LANGUAGE=zh-CN:分享会\r\nDTSTART;TZID=Pacific Time (custom):20260711T200000\r\n\
DTEND;TZID=Pacific Time (custom):20261128T200000\r\nSEQUENCE:2\r\nLOCATION;LANGUAGE=zh-CN:3 号活动室\r\n\
BEGIN:VALARM\r\nDESCRIPTION:REMINDER\r\nTRIGGER;RELATED=START:-PT15M\r\nACTION:DISPLAY\r\nEND:VALARM\r\n\
END:VEVENT\r\nEND:VCALENDAR\r\n";

    #[test]
    fn parses_outlook_invitation() {
        let i = parse(OUTLOOK).unwrap();
        assert_eq!(i.method, "REQUEST");
        assert_eq!((i.uid.as_str(), i.sequence), ("040000008200E00074C5B7101A82E008", 2));
        assert_eq!(i.summary.as_deref(), Some("分享会"));
        assert_eq!(i.location.as_deref(), Some("3 号活动室"));
        assert_eq!(i.description.as_deref(), Some("第一行\n第二行, 还有逗号"), "not the alarm's");
        // 2026-07-11 20:00 in summer time, -7: 03:00 UTC the next day.
        assert_eq!(i.start, Some(When::At(1_783_825_200)));
        // 2026-11-28 20:00 in winter time, -8: 04:00 UTC the next day.
        assert_eq!(i.end, Some(When::At(1_795_924_800)));
        let o = i.organizer.as_ref().unwrap();
        assert_eq!((o.addr.as_str(), o.name.as_deref()), ("zhangwei@example.com", Some("Zhang Wei")));
        assert_eq!(i.attendees.len(), 2);
        assert_eq!(i.attendees[1].name.as_deref(), Some("Han, Meimei"));
        assert_eq!(i.attendees[0].partstat.as_deref(), Some("NEEDS-ACTION"));
        assert!(!i.cancelled && !i.repeats);
    }

    #[test]
    fn parses_zones_days_and_durations() {
        let cal = |body: &str| format!("BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:x\n{body}\nEND:VEVENT\nEND:VCALENDAR\n");
        // 2026-12-05 15:00 in Shanghai is 07:00 UTC.
        let i = parse(&cal("DTSTART;TZID=Asia/Shanghai:20261205T150000\nDURATION:PT1H30M")).unwrap();
        assert_eq!(i.start, Some(When::At(1_796_454_000)));
        assert_eq!(i.end, Some(When::At(1_796_454_000 + 5400)));
        let i = parse(&cal("DTSTART;TZID=\"China Standard Time\":20261205T150000")).unwrap();
        assert_eq!(i.start, Some(When::At(1_796_454_000)));
        let i = parse(&cal("DTSTART;TZID=/mozilla.org/20050126_1/Asia/Shanghai:20261205T150000")).unwrap();
        assert_eq!(i.start, Some(When::At(1_796_454_000)));
        let i = parse(&cal("DTSTART:20261205T070000Z\nRRULE:FREQ=WEEKLY")).unwrap();
        assert_eq!((i.start, i.repeats), (Some(When::At(1_796_454_000)), true));
        let i = parse(&cal("DTSTART;VALUE=DATE:20261205\nDTEND;VALUE=DATE:20261206")).unwrap();
        assert_eq!((i.start, i.end), (Some(When::Day(1_796_428_800)), Some(When::Day(1_796_515_200))));
        let i = parse(&cal("DTSTART;TZID=Nowhere/Special:20261205T150000")).unwrap();
        assert_eq!(i.start, Some(When::Floating(1_796_482_800)));
    }

    #[test]
    fn cancellation_picks_series_over_occurrence() {
        let cal = "BEGIN:VCALENDAR\r\nMETHOD:CANCEL\r\nBEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261128T070000Z\r\n\
SUMMARY:改过的一次\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:s\r\nSUMMARY:每周例会\r\nRRULE:FREQ=WEEKLY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let i = parse(cal).unwrap();
        assert!(i.cancelled);
        assert_eq!(i.summary.as_deref(), Some("每周例会"));
        assert!(parse("BEGIN:VCALENDAR\nEND:VCALENDAR\n").is_none());
    }

    #[test]
    fn reply_repeats_event_identity() {
        let i = parse(OUTLOOK).unwrap();
        let r = reply(&i, "lilei@163.com", Some("李雷"), "ACCEPTED", 1_796_454_000);
        assert!(r.contains("METHOD:REPLY\r\n"), "{r}");
        assert!(r.contains("UID:040000008200E00074C5B7101A82E008\r\n"), "{r}");
        assert!(r.contains("SEQUENCE:2\r\n"), "{r}");
        assert!(r.contains("DTSTAMP:20261205T070000Z\r\n"), "{r}");
        assert!(r.contains("ORGANIZER;CN=Zhang Wei:mailto:zhangwei@example.com\r\n"), "{r}");
        assert!(r.contains("ATTENDEE;PARTSTAT=ACCEPTED;CN=\"李雷\":mailto:lilei@163.com\r\n"), "{r}");
        assert!(r.contains("DTSTART:20260712T030000Z\r\n"), "{r}");
        assert!(r.lines().all(|l| l.len() <= 76), "folded: {r}");
        let back = parse(&r).unwrap();
        assert_eq!(back.method, "REPLY");
        assert_eq!(back.attendees[0].partstat.as_deref(), Some("ACCEPTED"));
        assert_eq!(back.summary.as_deref(), Some("分享会"));
    }
}
