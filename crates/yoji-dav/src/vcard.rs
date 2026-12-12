//! vCard files for the address book. Versions 2.1, 3.0 and 4.0 (RFC 6350)
//! are read. Cards are written as 3.0, which every address book accepts. A
//! card from a CardDAV server is rewritten only where yoji changed it and
//! kept as it was elsewhere.

use yoji_mime::charset;
use yoji_store::Person;

/// Parses the people in a .vcf file, including old GBK exports from phones.
/// Group cards (KIND:group, or Apple's X-ADDRESSBOOKSERVER-KIND) become
/// groups of their members.
pub fn parse(bytes: &[u8]) -> Vec<Person> {
    let (mut people, groups) = cards(bytes);
    for (name, members) in groups.into_iter().filter(|(n, _)| !n.trim().is_empty()) {
        for p in people.iter_mut().filter(|p| members.contains(&bare_uid(&p.uid))) {
            p.groups.push(name.clone());
        }
    }
    people
}

/// A single card from an address book on a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Card {
    Person(Person),
    /// A group card with its name and its members' bare UIDs.
    Group {
        name: String,
        members: Vec<String>,
    },
}

/// Parses the card a server stores at one href.
pub fn read(text: &str) -> Option<Card> {
    let (people, groups) = cards(text.as_bytes());
    if let Some((name, members)) = groups.into_iter().next() {
        return Some(Card::Group { name, members });
    }
    people.into_iter().next().map(Card::Person)
}

/// Returns the people and the group cards in a file.
fn cards(bytes: &[u8]) -> (Vec<Person>, Vec<(String, Vec<String>)>) {
    let text = charset::decode_unlabeled(bytes, None, Some(b"cn"));
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut people = Vec::new();
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut card: Option<Reading> = None;
    let mut depth = 0;
    for line in unfold(text) {
        let Some(prop) = Prop::parse(&line) else { continue };
        match prop.name.as_str() {
            "BEGIN" if prop.raw.eq_ignore_ascii_case("VCARD") => {
                depth += 1;
                if depth == 1 {
                    card = Some(Reading::default());
                }
                continue;
            }
            "END" if prop.raw.eq_ignore_ascii_case("VCARD") => {
                if depth > 0 {
                    depth -= 1;
                }
                if depth == 0
                    && let Some(c) = card.take()
                {
                    if c.group {
                        groups.push((c.person.name.clone(), c.members));
                    } else {
                        people.push(c.finish());
                    }
                }
                continue;
            }
            _ => {}
        }
        // A nested AGENT card is not a separate entry in the file.
        if depth != 1 {
            continue;
        }
        if let Some(c) = card.as_mut() {
            c.take(&prop);
        }
    }
    (people, groups)
}

#[derive(Default)]
struct Reading {
    person: Person,
    /// Taken from N, for a card without FN.
    family: String,
    given: String,
    group: bool,
    members: Vec<String>,
}

impl Reading {
    fn take(&mut self, prop: &Prop) {
        let p = &mut self.person;
        match prop.name.as_str() {
            "FN" => p.name = prop.text(),
            "N" => {
                let parts = prop.parts(';');
                self.family = parts.first().cloned().unwrap_or_default();
                self.given = parts.get(1).cloned().unwrap_or_default();
            }
            "EMAIL" => {
                let v = prop.text();
                let v = v.strip_prefix("mailto:").unwrap_or(&v).trim().to_owned();
                if prop.preferred() { p.emails.insert(0, v) } else { p.emails.push(v) }
            }
            "TEL" => {
                let v = prop.text();
                p.phones.push(v.strip_prefix("tel:").unwrap_or(&v).trim().to_owned());
            }
            "ORG" => {
                p.org = prop.parts(';').into_iter().filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join(" ");
            }
            "NOTE" => p.note = prop.text(),
            "CATEGORIES" => p.groups.extend(prop.parts(',')),
            "UID" => p.uid = prop.text(),
            "KIND" | "X-ADDRESSBOOKSERVER-KIND" => self.group = prop.text().eq_ignore_ascii_case("group"),
            "MEMBER" | "X-ADDRESSBOOKSERVER-MEMBER" => self.members.push(bare_uid(&prop.text())),
            _ => {}
        }
    }

    fn finish(self) -> Person {
        let mut p = self.person;
        if p.name.trim().is_empty() {
            let (family, given) = (self.family.trim(), self.given.trim());
            let cjk = |s: &str| {
                s.chars().any(|c| ('\u{2e80}'..='\u{9fff}').contains(&c) || ('\u{ac00}'..='\u{d7af}').contains(&c))
            };
            p.name = if cjk(family) || cjk(given) {
                format!("{family}{given}")
            } else {
                format!("{given} {family}").trim().to_owned()
            };
        }
        if p.name.trim().is_empty() {
            p.name = p.org.clone();
        }
        p
    }
}

/// Strips `urn:uuid:` from a UID, matching how group cards name their
/// members.
pub fn bare_uid(uid: &str) -> String {
    let u = uid.trim();
    u.get(..9).filter(|p| p.eq_ignore_ascii_case("urn:uuid:")).map_or(u, |_| &u[9..]).to_owned()
}

/// Splits text into logical lines, joining folded lines and vCard 2.1
/// quoted-printable soft breaks (a line ending in `=`).
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut soft = false;
    for line in text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)) {
        if let Some(last) = out.last_mut() {
            if soft {
                last.pop();
                last.push_str(line);
                soft = quoted_printable(last) && last.ends_with('=');
                continue;
            }
            if let Some(rest) = line.strip_prefix([' ', '\t']) {
                last.push_str(rest);
                continue;
            }
        }
        if line.is_empty() {
            continue;
        }
        out.push(line.to_owned());
        soft = quoted_printable(line) && line.ends_with('=');
    }
    out
}

fn quoted_printable(line: &str) -> bool {
    let head = line.split(':').next().unwrap_or_default();
    head.to_ascii_uppercase().contains("QUOTED-PRINTABLE")
}

/// A single property: its name without the group prefix, its parameters,
/// and its raw value with escapes intact.
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    raw: String,
}

impl Prop {
    fn parse(line: &str) -> Option<Prop> {
        // Find the first colon outside quotes.
        let mut quoted = false;
        let colon = line.char_indices().find_map(|(i, c)| {
            if c == '"' {
                quoted = !quoted;
            }
            (c == ':' && !quoted).then_some(i)
        })?;
        let (head, value) = (&line[..colon], &line[colon + 1..]);
        let mut fields = head.split(';');
        let name = fields.next()?;
        let name = name.rsplit('.').next().unwrap_or(name).trim().to_ascii_uppercase();
        let params = fields
            .map(|f| match f.split_once('=') {
                Some((k, v)) => (k.trim().to_ascii_uppercase(), v.trim().trim_matches('"').to_owned()),
                // 2.1 writes `TEL;WORK;QUOTED-PRINTABLE:`.
                None => (bare_param(f), f.trim().to_owned()),
            })
            .collect();
        let mut prop = Prop { name, params, raw: value.to_owned() };
        if prop.param("ENCODING").is_some_and(|e| e.eq_ignore_ascii_case("QUOTED-PRINTABLE")) {
            let bytes = decode_qp(&prop.raw);
            prop.raw = charset::decode_text(&bytes, prop.param("CHARSET"), Some(b"cn")).0;
        }
        Some(prop)
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn preferred(&self) -> bool {
        self.params.iter().any(|(k, v)| {
            (k == "TYPE" && v.split(',').any(|t| t.eq_ignore_ascii_case("pref"))) || (k == "PREF" && v.trim() == "1")
        })
    }

    fn text(&self) -> String {
        unescape(&self.raw)
    }

    /// Splits a structured value (N, ORG) or a list (CATEGORIES).
    fn parts(&self, sep: char) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut chars = self.raw.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                cur.push(c);
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            } else if c == sep {
                out.push(unescape(&std::mem::take(&mut cur)));
            } else {
                cur.push(c);
            }
        }
        out.push(unescape(&cur));
        out
    }
}

/// Returns the name implied by a vCard 2.1 parameter written without one.
fn bare_param(p: &str) -> String {
    let p = p.trim().to_ascii_uppercase();
    match p.as_str() {
        "QUOTED-PRINTABLE" | "BASE64" | "8BIT" | "7BIT" => "ENCODING".into(),
        _ => "TYPE".into(),
    }
}

fn decode_qp(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'='
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(v) = u8::from_str_radix(hex, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out.trim().to_owned()
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            c => out.push(c),
        }
    }
    out
}

/// Folds a line into lines of at most 75 bytes, continuation lines starting
/// with a space.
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

/// Properties that yoji edits, grouped by the data they hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    Emails,
    Phones,
    Org,
    Note,
    Groups,
}

const FIELDS: [Field; 6] = [Field::Name, Field::Emails, Field::Phones, Field::Org, Field::Note, Field::Groups];

impl Field {
    /// Returns the property names that hold this field.
    fn props(self) -> &'static [&'static str] {
        match self {
            Field::Name => &["FN", "N"],
            Field::Emails => &["EMAIL"],
            Field::Phones => &["TEL"],
            Field::Org => &["ORG"],
            Field::Note => &["NOTE"],
            Field::Groups => &["CATEGORIES"],
        }
    }

    fn same(self, a: &Person, b: &Person) -> bool {
        match self {
            Field::Name => a.name == b.name,
            Field::Emails => a.emails == b.emails,
            Field::Phones => a.phones == b.phones,
            Field::Org => a.org == b.org,
            Field::Note => a.note == b.note,
            Field::Groups => a.groups == b.groups,
        }
    }

    /// Returns this field's lines for `p`, in vCard 4.0 syntax if `v4` is
    /// set.
    fn lines(self, p: &Person, v4: bool) -> Vec<String> {
        match self {
            Field::Name => {
                let name = shown_name(p);
                let (family, given) = match name.trim().rsplit_once(' ') {
                    Some((given, family)) => (family.trim(), given.trim()),
                    None => (name.trim(), ""),
                };
                vec![format!("FN:{}", escape(&name)), format!("N:{};{};;;", escape(family), escape(given))]
            }
            Field::Emails => p
                .emails
                .iter()
                .enumerate()
                .map(|(i, e)| match (v4, i) {
                    (true, 0) => format!("EMAIL;PREF=1:{}", escape(e)),
                    (true, _) => format!("EMAIL:{}", escape(e)),
                    (false, 0) => format!("EMAIL;TYPE=INTERNET,PREF:{}", escape(e)),
                    (false, _) => format!("EMAIL;TYPE=INTERNET:{}", escape(e)),
                })
                .collect(),
            Field::Phones => p.phones.iter().map(|t| format!("TEL:{}", escape(t))).collect(),
            Field::Org => [&p.org].iter().filter(|o| !o.is_empty()).map(|o| format!("ORG:{}", escape(o))).collect(),
            Field::Note => [&p.note].iter().filter(|n| !n.is_empty()).map(|n| format!("NOTE:{}", escape(n))).collect(),
            Field::Groups if p.groups.is_empty() => Vec::new(),
            Field::Groups => {
                vec![format!("CATEGORIES:{}", p.groups.iter().map(|g| escape(g)).collect::<Vec<_>>().join(","))]
            }
        }
    }
}

fn shown_name(p: &Person) -> String {
    if p.name.trim().is_empty() { p.emails.first().cloned().unwrap_or_default() } else { p.name.clone() }
}

/// Writes the people as a .vcf file.
pub fn write(people: &[Person]) -> String {
    let mut out = String::new();
    for p in people {
        let mut lines = vec!["BEGIN:VCARD".to_owned(), "VERSION:3.0".to_owned()];
        if !p.uid.is_empty() {
            lines.push(format!("UID:{}", escape(&p.uid)));
        }
        for f in FIELDS {
            lines.extend(f.lines(p, false));
        }
        lines.push("END:VCARD".to_owned());
        for line in lines {
            fold(&line, &mut out);
        }
    }
    out
}

/// Updates `card` (as stored on a server) with `p`'s name, addresses,
/// phones, organization, note and groups. Changed fields are rewritten.
/// Everything else (photo, birthday, labels, parameters of unchanged
/// fields) is kept as it was. `implied` lists the groups `p` belongs to
/// through group cards, which are not written as CATEGORIES.
pub fn patch(card: &str, p: &Person, implied: &[String]) -> String {
    let p = Person { groups: p.groups.iter().filter(|g| !implied.contains(g)).cloned().collect(), ..p.clone() };
    let Some(Card::Person(was)) = read(card) else { return write(&[p]) };
    let changed: Vec<Field> = FIELDS.into_iter().filter(|f| !f.same(&was, &p)).collect();
    if changed.is_empty() && (!was.uid.is_empty() || p.uid.is_empty()) {
        return card.to_owned();
    }
    let v4 = card.lines().any(|l| l.trim().eq_ignore_ascii_case("VERSION:4.0"));
    let mut lines: Vec<String> = Vec::new();
    let mut uid = false;
    let mut depth = 0;
    for line in unfold(card) {
        let Some(prop) = Prop::parse(&line) else { continue };
        let is = |v: &str| prop.raw.trim().eq_ignore_ascii_case(v);
        match prop.name.as_str() {
            "BEGIN" if is("VCARD") => depth += 1,
            "END" if is("VCARD") => {
                depth -= 1;
                if depth == 0 {
                    if !uid && !p.uid.is_empty() {
                        lines.push(format!("UID:{}", escape(&p.uid)));
                    }
                    for f in &changed {
                        lines.extend(f.lines(&p, v4));
                    }
                    lines.push(line);
                    break;
                }
            }
            "UID" if depth == 1 => uid = true,
            name if depth == 1 && changed.iter().any(|f| f.props().contains(&name)) => continue,
            _ => {}
        }
        lines.push(line);
    }
    let mut out = String::new();
    for line in lines {
        fold(&line, &mut out);
    }
    out
}

/// Returns a UID for a new card: a random UUID, as vCard expects.
pub fn new_uid() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        return String::new();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_v4_card() {
        let file = "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:urn:uuid:a1\r\nFN:Jane Q. Public\r\nN:Public;Jane;Q.;;\r\n\
                    EMAIL;TYPE=work:jane@work.example\r\nEMAIL;PREF=1:jane@home.example\r\nTEL;TYPE=cell:+1 555\r\n\
                    ORG:Example\\, Inc.;Sales\r\nNOTE:line one\\nline two\\; still\r\n\
                    CATEGORIES:Friends,Work\\,ish\r\nPHOTO:data:image/png;base64,iVBOR\r\n AAAA\r\nitem1.X-ABLABEL:x\r\nEND:VCARD\r\n";
        let people = parse(file.as_bytes());
        assert_eq!(people.len(), 1);
        let p = &people[0];
        assert_eq!(p.name, "Jane Q. Public");
        assert_eq!(p.emails, ["jane@home.example", "jane@work.example"], "the preferred first");
        assert_eq!(p.phones, ["+1 555"]);
        assert_eq!(p.org, "Example, Inc. Sales");
        assert_eq!(p.note, "line one\nline two; still");
        assert_eq!(p.groups, ["Friends", "Work,ish"]);
        assert_eq!(p.uid, "urn:uuid:a1");
    }

    #[test]
    fn parses_old_phone_export() {
        // vCard 2.1, quoted-printable with a soft break, no FN.
        let file = "BEGIN:VCARD\nVERSION:2.1\nN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0;=E4=BC=\n=9F;;;\n\
                    TEL;CELL:13800000000\nEMAIL;INTERNET;PREF:zw@example.com\nEND:VCARD\n\
                    BEGIN:VCARD\nVERSION:3.0\nN:Doe;John;;;\nEMAIL:john@x.com\nEND:VCARD\n";
        let people = parse(file.as_bytes());
        assert_eq!(people.len(), 2);
        assert_eq!(people[0].name, "张伟");
        assert_eq!(people[0].phones, ["13800000000"]);
        assert_eq!(people[0].emails, ["zw@example.com"]);
        assert_eq!(people[1].name, "John Doe");
        // A GBK-encoded file, as old Windows tools write it.
        let gbk = b"BEGIN:VCARD\nFN:\xc0\xee\xc0\xd7\nNOTE:\xc8\xcb\xc3\xf1\xc2\xb7\xd2\xbb\xba\xc5\xa3\xac\xb5\xe7\xbb\xb0\xc1\xaa\xcf\xb5\nEMAIL:lilei@x.com\nEND:VCARD\n";
        let p = &parse(gbk)[0];
        assert_eq!((p.name.as_str(), p.note.as_str()), ("李雷", "人民路一号，电话联系"));
    }

    #[test]
    fn group_cards_set_member_groups() {
        let file = "BEGIN:VCARD\nVERSION:3.0\nUID:p1\nFN:A\nEMAIL:a@x.com\nEND:VCARD\n\
                    BEGIN:VCARD\nVERSION:3.0\nUID:p2\nFN:B\nEMAIL:b@x.com\nEND:VCARD\n\
                    BEGIN:VCARD\nVERSION:3.0\nX-ADDRESSBOOKSERVER-KIND:group\nFN:邻居\n\
                    X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:p2\nEND:VCARD\n";
        let people = parse(file.as_bytes());
        assert_eq!(people.len(), 2, "the group is not a person");
        assert!(people[0].groups.is_empty());
        assert_eq!(people[1].groups, ["邻居"]);
    }

    #[test]
    fn write_round_trips() {
        let p = Person {
            id: 7,
            uid: "u-1".into(),
            name: "Robert Smith".into(),
            emails: vec!["bob@x.com".into(), "rob@y.com".into()],
            phones: vec!["+86 138".into()],
            org: "A, B; C".into(),
            note: "多行\n备注，".repeat(10),
            groups: vec!["朋友".into(), "a,b".into()],
            book: None,
        };
        let cn =
            Person { uid: "u-2".into(), name: "张伟".into(), emails: vec!["zw@x.com".into()], ..Person::default() };
        let file = write(&[p.clone(), cn]);
        assert!(file.contains("N:Smith;Robert;;;\r\n"));
        assert!(file.contains("EMAIL;TYPE=INTERNET,PREF:bob@x.com\r\n"));
        assert!(file.lines().all(|l| l.len() <= 75), "folded");
        let back = parse(file.as_bytes());
        assert_eq!(back[0], Person { id: 0, ..p });
        assert_eq!(back[1].name, "张伟");
        assert!(file.contains("N:张伟;;;;\r\n"));
    }

    #[test]
    fn patch_rewrites_only_changed_fields() {
        let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Example//Contacts 1.0//EN\r\nN:张;伟;;;\r\nFN:张伟\r\n\
                    item1.EMAIL;type=INTERNET;type=pref:zw@x.com\r\nitem1.X-ABLabel:_$!<Work>!$_\r\n\
                    TEL;type=CELL:138\r\nPHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQ\r\n BBBB\r\nBDAY:2000-01-01\r\n\
                    UID:abc\r\nEND:VCARD\r\n";
        let Some(Card::Person(was)) = read(card) else { panic!("a person") };
        assert_eq!((was.name.as_str(), was.uid.as_str()), ("张伟", "abc"));
        // No changes leave the card untouched.
        assert_eq!(patch(card, &was, &[]), card);
        // A changed phone and group: only those lines are rewritten.
        let p = Person { phones: vec!["139".into()], groups: vec!["同事".into(), "邻居".into()], ..was.clone() };
        let out = patch(card, &p, &["邻居".to_owned()]);
        assert!(out.contains("N:张;伟;;;\r\nFN:张伟\r\n"), "{out}");
        assert!(out.contains("item1.EMAIL;type=INTERNET;type=pref:zw@x.com\r\n"));
        assert!(out.contains("PHOTO;ENCODING=b;TYPE=JPEG:/9j/4AAQBBBB\r\n") && out.contains("BDAY:2000-01-01"));
        assert!(!out.contains("TEL;type=CELL:138"));
        assert!(out.ends_with("TEL:139\r\nCATEGORIES:同事\r\nEND:VCARD\r\n"), "{out}");
        let Some(Card::Person(back)) = read(&out) else { panic!() };
        assert_eq!((back.phones, back.groups), (vec!["139".to_owned()], vec!["同事".to_owned()]));
        // A new name in a 4.0 card: FN and N are rewritten, and the address
        // uses 4.0 syntax.
        let v4 = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Bob\r\nEMAIL:b@x.com\r\nEND:VCARD\r\n";
        let p = Person {
            name: "Robert Smith".into(),
            emails: vec!["r@x.com".into()],
            uid: "u9".into(),
            ..Person::default()
        };
        let out = patch(v4, &p, &[]);
        assert_eq!(
            out,
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:u9\r\nFN:Robert Smith\r\nN:Smith;Robert;;;\r\nEMAIL;PREF=1:r@x.com\r\nEND:VCARD\r\n"
        );
    }

    #[test]
    fn reads_single_group_card() {
        let g = "BEGIN:VCARD\nVERSION:3.0\nX-ADDRESSBOOKSERVER-KIND:group\nFN:邻居\n\
                 X-ADDRESSBOOKSERVER-MEMBER:urn:uuid:p2\nX-ADDRESSBOOKSERVER-MEMBER:urn:uuid:p3\nEND:VCARD\n";
        assert_eq!(read(g), Some(Card::Group { name: "邻居".into(), members: vec!["p2".into(), "p3".into()] }));
        assert_eq!(read("not a card"), None);
    }

    #[test]
    fn uids_are_random_uuids() {
        let (a, b) = (new_uid(), new_uid());
        assert_ne!(a, b);
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "4");
    }
}
