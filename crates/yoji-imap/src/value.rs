//! Generic IMAP response data: atoms, strings, NIL and parenthesized
//! lists. Literals are read before tokenizing and are represented in the
//! line by a mark.

/// Marks a literal in a response line. NUL is not valid in IMAP text, and
/// any NUL the server sends is replaced before the mark is inserted.
pub(crate) const LITERAL_MARK: u8 = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Atom(String),
    Str(Vec<u8>),
    Nil,
    List(Vec<Value>),
}

impl Value {
    pub fn as_atom(&self) -> Option<&str> {
        match self {
            Value::Atom(a) => Some(a),
            _ => None,
        }
    }

    /// Returns an atom, quoted string or literal as text. NIL is `None`.
    pub fn as_text(&self) -> Option<String> {
        match self {
            Value::Atom(a) => Some(a.clone()),
            Value::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Atom(a) => Some(a.as_bytes()),
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Atom(a) => a.parse().ok(),
            Value::Str(s) => std::str::from_utf8(s).ok()?.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_u64().and_then(|v| u32::try_from(v).ok())
    }
}

/// Tokenizes response data. It never fails. An unbalanced `)` ends the
/// list, a missing `)` closes it at the end, and an unterminated string
/// takes the rest of the line. Servers do send such input, and losing one
/// response is better than losing the session.
pub fn tokenize(s: &[u8], literals: &[Vec<u8>]) -> Vec<Value> {
    let mut pos = 0;
    let mut out = Vec::new();
    while pos < s.len() {
        let mut list = items(s, &mut pos, literals, false);
        out.append(&mut list);
        // A stray ')' at the top level.
        pos += 1;
    }
    out
}

fn items(s: &[u8], pos: &mut usize, literals: &[Vec<u8>], nested: bool) -> Vec<Value> {
    let mut out = Vec::new();
    while *pos < s.len() {
        match s[*pos] {
            b' ' | b'\t' | b'\r' | b'\n' => *pos += 1,
            b'(' => {
                *pos += 1;
                let inner = items(s, pos, literals, true);
                out.push(Value::List(inner));
            }
            b')' => {
                if nested {
                    *pos += 1;
                }
                return out;
            }
            b'"' => {
                *pos += 1;
                let mut v = Vec::new();
                while *pos < s.len() {
                    let c = s[*pos];
                    *pos += 1;
                    match c {
                        b'\\' if *pos < s.len() => {
                            v.push(s[*pos]);
                            *pos += 1;
                        }
                        b'"' => break,
                        _ => v.push(c),
                    }
                }
                out.push(Value::Str(v));
            }
            LITERAL_MARK => {
                let start = *pos + 1;
                let end = s[start..].iter().position(|&b| b == LITERAL_MARK).map_or(s.len(), |e| start + e);
                let index: Option<usize> = std::str::from_utf8(&s[start..end]).ok().and_then(|n| n.parse().ok());
                out.push(index.and_then(|i| literals.get(i)).map_or(Value::Nil, |l| Value::Str(l.clone())));
                *pos = (end + 1).min(s.len());
            }
            _ => {
                let start = *pos;
                let mut depth = 0usize;
                while *pos < s.len() {
                    match s[*pos] {
                        b'[' => depth += 1,
                        b']' => depth = depth.saturating_sub(1),
                        b' ' | b')' | b'(' if depth == 0 => break,
                        LITERAL_MARK => break,
                        _ => {}
                    }
                    *pos += 1;
                }
                let atom = String::from_utf8_lossy(&s[start..*pos]).into_owned();
                out.push(if atom.eq_ignore_ascii_case("NIL") { Value::Nil } else { Value::Atom(atom) });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_fetch_sections_and_literals() {
        let line = b"(UID 7 FLAGS (\\Seen) BODY[HEADER.FIELDS (FROM)] \x000\x00 X NIL \"q\\\"\")";
        let v = tokenize(line, &[b"From: a\r\n".to_vec()]);
        let l = v[0].as_list().unwrap();
        assert_eq!(l[0], Value::Atom("UID".into()));
        assert_eq!(l[2], Value::Atom("FLAGS".into()));
        assert_eq!(l[3], Value::List(vec![Value::Atom("\\Seen".into())]));
        assert_eq!(l[4], Value::Atom("BODY[HEADER.FIELDS (FROM)]".into()));
        assert_eq!(l[5], Value::Str(b"From: a\r\n".to_vec()));
        assert_eq!(l[7], Value::Nil);
        assert_eq!(l[8], Value::Str(b"q\"".to_vec()));
    }

    #[test]
    fn broken_input_degrades_gracefully() {
        assert_eq!(
            tokenize(b"(a (b", &[]),
            vec![Value::List(vec![Value::Atom("a".into()), Value::List(vec![Value::Atom("b".into())])])]
        );
        assert_eq!(tokenize(b"a) b", &[]), vec![Value::Atom("a".into()), Value::Atom("b".into())]);
        assert_eq!(tokenize(b"\"open", &[]), vec![Value::Str(b"open".to_vec())]);
        assert_eq!(tokenize("中文 (é)".as_bytes(), &[]).len(), 2);
    }
}
