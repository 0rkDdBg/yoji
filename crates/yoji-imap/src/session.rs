//! A single IMAP connection that sends commands and reads responses.

use std::collections::VecDeque;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};

use crate::fetch::Fetch;
use crate::response::{self, Code, ListEntry, Response, Status, Untagged};
use crate::value::LITERAL_MARK;
use crate::{Error, Result};

/// Maximum accepted length of a response line or literal.
const MAX_CHUNK: u64 = 128 * 1024 * 1024;
/// Number of transcript lines kept for diagnostics.
const TRANSCRIPT_LINES: usize = 200;

/// Part of a command: plain text, or bytes to send as a literal.
enum Part {
    Text(String),
    Literal(Vec<u8>),
}

/// Encodes a string argument: quoted if it is printable ASCII, a literal
/// otherwise.
fn string(bytes: &[u8]) -> Part {
    if bytes.iter().all(|b| (0x20..0x7f).contains(b)) {
        let mut s = String::with_capacity(bytes.len() + 2);
        s.push('"');
        for &b in bytes {
            if b == b'"' || b == b'\\' {
                s.push('\\');
            }
            s.push(b as char);
        }
        s.push('"');
        Part::Text(s)
    } else {
        Part::Literal(bytes.to_vec())
    }
}

/// Part of a SEARCH command: a key (or a date or number) sent verbatim, or
/// search text sent quoted or as a literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchPart {
    Key(String),
    Text(String),
}

/// Mailbox state reported by SELECT or EXAMINE.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selected {
    pub exists: u32,
    pub uidvalidity: Option<u32>,
    pub uidnext: Option<u32>,
    pub highestmodseq: Option<u64>,
    pub permanent_flags: Option<Vec<String>>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MailboxStatus {
    pub messages: Option<u32>,
    pub uidnext: Option<u32>,
    pub uidvalidity: Option<u32>,
    pub unseen: Option<u32>,
}

/// COPYUID result: the destination's UIDVALIDITY and (source, new) UID
/// pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyUid {
    pub uidvalidity: u32,
    pub pairs: Vec<(u32, u32)>,
}

struct Done {
    untagged: Vec<Untagged>,
    code: Option<Code>,
}

pub struct Session<S> {
    r: BufReader<ReadHalf<S>>,
    w: WriteHalf<S>,
    next_tag: u32,
    caps: Vec<String>,
    unsolicited: Vec<Untagged>,
    transcript: VecDeque<String>,
    timeout: Duration,
    closed: bool,
    bye: Option<String>,
}

impl<S: AsyncRead + AsyncWrite> Session<S> {
    /// Takes over a connected stream and reads the greeting.
    pub async fn start(stream: S, timeout: Duration) -> Result<Session<S>> {
        let (r, w) = tokio::io::split(stream);
        let mut s = Session {
            r: BufReader::new(r),
            w,
            next_tag: 1,
            caps: vec![],
            unsolicited: vec![],
            transcript: VecDeque::new(),
            timeout,
            closed: false,
            bye: None,
        };
        match s.read().await? {
            Response::Untagged(Untagged::Status { status: Status::Ok | Status::PreAuth, code, .. }) => {
                if let Some(Code::Capability(caps)) = code {
                    s.caps = caps;
                }
                Ok(s)
            }
            Response::Untagged(Untagged::Status { status: Status::Bye, text, .. }) => Err(Error::Bye(text)),
            other => Err(Error::Protocol(format!("unexpected greeting: {other:?}"))),
        }
    }

    /// Issues STARTTLS and returns the session over TLS. Bytes that arrive
    /// after the OK but before the handshake end the session, since they
    /// could have been injected. Capabilities are requested again because the
    /// plain-text ones could have been altered in transit.
    pub async fn starttls(self, host: &str) -> Result<Session<tokio_rustls::client::TlsStream<S>>>
    where
        S: Unpin,
    {
        let timeout = self.timeout;
        Session::after_starttls(self.into_tls(host).await?, timeout).await
    }

    /// Runs the plain-text half of [`Session::starttls`] and returns the
    /// encrypted connection, for a caller that wraps it before continuing.
    pub async fn into_tls(mut self, host: &str) -> Result<tokio_rustls::client::TlsStream<S>>
    where
        S: Unpin,
    {
        if self.caps.is_empty() {
            self.capability().await?;
        }
        if !self.has_capability("STARTTLS") {
            return Err(Error::Tls("the server does not offer STARTTLS".into()));
        }
        self.simple("STARTTLS").await?;
        if !self.r.buffer().is_empty() {
            return Err(Error::Protocol("data between STARTTLS and the TLS handshake".into()));
        }
        let Session { r, w, timeout, .. } = self;
        crate::handshake(r.into_inner().unsplit(w), host, timeout).await
    }

    /// Starts a session over a connection encrypted by
    /// [`Session::into_tls`]. No greeting follows, so it starts by requesting
    /// the capabilities.
    pub async fn after_starttls(stream: S, timeout: Duration) -> Result<Session<S>> {
        let (r, w) = tokio::io::split(stream);
        let mut s = Session {
            r: BufReader::new(r),
            w,
            next_tag: 1,
            caps: vec![],
            unsolicited: vec![],
            transcript: VecDeque::new(),
            timeout,
            closed: false,
            bye: None,
        };
        s.capability().await?;
        Ok(s)
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn capabilities(&self) -> &[String] {
        &self.caps
    }

    pub fn has_capability(&self, cap: &str) -> bool {
        self.caps.iter().any(|c| c.eq_ignore_ascii_case(cap))
    }

    /// Returns the last lines sent and received, with literals shown by size
    /// and the password hidden.
    pub fn transcript(&self) -> Vec<String> {
        self.transcript.iter().cloned().collect()
    }

    /// Returns the unsolicited responses (EXISTS, EXPUNGE, FETCH FLAGS…)
    /// received since the last call.
    pub fn take_unsolicited(&mut self) -> Vec<Untagged> {
        std::mem::take(&mut self.unsolicited)
    }

    fn note(&mut self, line: String) {
        if self.transcript.len() == TRANSCRIPT_LINES {
            self.transcript.pop_front();
        }
        let mut line = line;
        if line.len() > 500 {
            let cut = (0..=500).rev().find(|&i| line.is_char_boundary(i)).unwrap_or(0);
            line.truncate(cut);
            line.push('…');
        }
        self.transcript.push_back(line);
    }

    async fn read(&mut self) -> Result<Response> {
        let raw = match tokio::time::timeout(self.timeout, read_raw(&mut self.r)).await {
            Ok(Ok(Some(raw))) => raw,
            Ok(Ok(None)) => {
                self.closed = true;
                return Err(self.bye.clone().map_or(Error::Closed, Error::Bye));
            }
            Ok(Err(e)) => {
                self.closed = true;
                return Err(Error::Io(e));
            }
            Err(_) => {
                self.closed = true;
                return Err(Error::Timeout);
            }
        };
        let (line, literals) = raw;
        self.note(format!("S: {}", response::printable(&line, &literals)));
        let response = response::parse(&line, &literals);
        if let Response::Untagged(Untagged::Status { status: Status::Bye, text, .. }) = &response {
            self.bye = Some(text.clone());
        }
        Ok(response)
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let write = async {
            self.w.write_all(bytes).await?;
            self.w.flush().await
        };
        match tokio::time::timeout(self.timeout, write).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.closed = true;
                Err(Error::Io(e))
            }
            Err(_) => {
                self.closed = true;
                Err(Error::Timeout)
            }
        }
    }

    /// Sends a command and reads up to its tagged response. `shown` replaces
    /// the command in the transcript (for LOGIN).
    async fn run(&mut self, parts: Vec<Part>, shown: Option<String>) -> Result<Done> {
        if self.closed {
            return Err(Error::Closed);
        }
        let tag = format!("Y{}", self.next_tag);
        self.next_tag += 1;
        let literal_plus = self.has_capability("LITERAL+");
        let mut untagged = Vec::new();
        let mut buf = format!("{tag} ").into_bytes();
        let mut log = buf.clone();
        let command_name: String = match parts.first() {
            Some(Part::Text(t)) => {
                t.split(' ').take(if t.starts_with("UID ") { 2 } else { 1 }).collect::<Vec<_>>().join(" ")
            }
            _ => String::new(),
        };
        for part in parts {
            match part {
                Part::Text(t) => {
                    buf.extend_from_slice(t.as_bytes());
                    log.extend_from_slice(t.as_bytes());
                }
                Part::Literal(bytes) => {
                    log.extend_from_slice(format!("{{{} bytes}}", bytes.len()).as_bytes());
                    if literal_plus {
                        buf.extend_from_slice(format!("{{{}+}}\r\n", bytes.len()).as_bytes());
                    } else {
                        buf.extend_from_slice(format!("{{{}}}\r\n", bytes.len()).as_bytes());
                        self.write(&buf).await?;
                        buf.clear();
                        loop {
                            match self.read().await? {
                                Response::Continue(_) => break,
                                Response::Tagged { tag: t, status, code, text } if t == tag => {
                                    return Err(tagged_error(&command_name, status, code, text));
                                }
                                Response::Untagged(u) => untagged.push(u),
                                Response::Tagged { .. } => {}
                            }
                        }
                    }
                    buf.extend_from_slice(&bytes);
                }
            }
        }
        buf.extend_from_slice(b"\r\n");
        self.note(format!("C: {}", shown.unwrap_or_else(|| String::from_utf8_lossy(&log).into_owned())));
        self.write(&buf).await?;
        loop {
            match self.read().await? {
                Response::Tagged { tag: t, status, code, text } if t == tag => {
                    return match status {
                        Status::Ok => Ok(Done { untagged, code }),
                        _ => {
                            self.unsolicited.append(&mut untagged);
                            Err(tagged_error(&command_name, status, code, text))
                        }
                    };
                }
                Response::Untagged(u) => untagged.push(u),
                // Another command's tag or a stray continuation.
                _ => {}
            }
        }
    }

    async fn simple(&mut self, command: &str) -> Result<Vec<Untagged>> {
        let done = self.run(vec![Part::Text(command.into())], None).await?;
        Ok(done.untagged)
    }

    pub async fn capability(&mut self) -> Result<&[String]> {
        let untagged = self.simple("CAPABILITY").await?;
        let mut rest = Vec::new();
        for u in untagged {
            match u {
                Untagged::Capability(caps) => self.caps = caps,
                other => rest.push(other),
            }
        }
        self.unsolicited.append(&mut rest);
        Ok(&self.caps)
    }

    /// Sends RFC 2971 ID. Coremail rejects SELECT without it.
    pub async fn id(&mut self, fields: &[(&str, &str)]) -> Result<()> {
        let mut parts = vec![Part::Text("ID (".into())];
        for (i, (k, v)) in fields.iter().enumerate() {
            if i > 0 {
                parts.push(Part::Text(" ".into()));
            }
            parts.push(string(k.as_bytes()));
            parts.push(Part::Text(" ".into()));
            parts.push(string(v.as_bytes()));
        }
        parts.push(Part::Text(")".into()));
        let done = self.run(merge(parts), None).await?;
        self.keep_unsolicited(done.untagged, |u| matches!(u, Untagged::Other(_)));
        Ok(())
    }

    /// Logs in with LOGIN and quoted strings, since some servers do not accept
    /// literals here.
    pub async fn login(&mut self, user: &str, password: &str) -> Result<()> {
        let parts = vec![
            Part::Text("LOGIN ".into()),
            string(user.as_bytes()),
            Part::Text(" ".into()),
            string(password.as_bytes()),
        ];
        let shown = format!("LOGIN \"{user}\" <password>");
        let done = self.run(merge(parts), Some(shown)).await?;
        self.logged_in(done).await
    }

    /// Logs in with AUTHENTICATE XOAUTH2, the OAuth 2 mechanism Gmail and
    /// Outlook use. `token` is an access token. The initial response is sent
    /// with the command when the server supports it (SASL-IR). A server that
    /// rejects the token first explains why in a challenge, then answers the
    /// empty reply to it with NO.
    pub async fn authenticate_xoauth2(&mut self, user: &str, token: &str) -> Result<()> {
        if self.closed {
            return Err(Error::Closed);
        }
        let tag = format!("Y{}", self.next_tag);
        self.next_tag += 1;
        let initial = base64(format!("user={user}\x01auth=Bearer {token}\x01\x01").as_bytes());
        let mut untagged = Vec::new();
        self.note(format!("C: {tag} AUTHENTICATE XOAUTH2 <token for {user}>"));
        if self.has_capability("SASL-IR") {
            self.write(format!("{tag} AUTHENTICATE XOAUTH2 {initial}\r\n").as_bytes()).await?;
        } else {
            self.write(format!("{tag} AUTHENTICATE XOAUTH2\r\n").as_bytes()).await?;
            loop {
                match self.read().await? {
                    Response::Continue(_) => break,
                    Response::Tagged { tag: t, status, code, text } if t == tag => {
                        return Err(tagged_error("AUTHENTICATE", status, code, text));
                    }
                    Response::Untagged(u) => untagged.push(u),
                    Response::Tagged { .. } => {}
                }
            }
            self.write(format!("{initial}\r\n").as_bytes()).await?;
        }
        loop {
            match self.read().await? {
                Response::Continue(_) => self.write(b"\r\n").await?,
                Response::Tagged { tag: t, status, code, text } if t == tag => {
                    if status == Status::Ok {
                        return self.logged_in(Done { untagged, code }).await;
                    }
                    self.unsolicited.append(&mut untagged);
                    return Err(tagged_error("AUTHENTICATE", status, code, text));
                }
                Response::Untagged(u) => untagged.push(u),
                Response::Tagged { .. } => {}
            }
        }
    }

    /// Updates the capabilities after login, from the response or by
    /// requesting them.
    async fn logged_in(&mut self, done: Done) -> Result<()> {
        let mut caps = None;
        for u in &done.untagged {
            if let Untagged::Capability(c) = u {
                caps = Some(c.clone());
            }
        }
        if let Some(Code::Capability(c)) = done.code {
            caps = Some(c);
        }
        match caps {
            Some(c) => self.caps = c,
            None => {
                self.capability().await?;
            }
        }
        Ok(())
    }

    pub async fn list(&mut self) -> Result<Vec<ListEntry>> {
        self.list_command("LIST \"\" \"*\"").await
    }

    /// Runs XLIST, the older LIST variant of Gmail and Coremail, with \Inbox
    /// and \Spam.
    pub async fn xlist(&mut self) -> Result<Vec<ListEntry>> {
        self.list_command("XLIST \"\" \"*\"").await
    }

    async fn list_command(&mut self, command: &str) -> Result<Vec<ListEntry>> {
        let untagged = self.simple(command).await?;
        let mut out = Vec::new();
        let mut rest = Vec::new();
        for u in untagged {
            match u {
                Untagged::List(l) => out.push(l),
                other => rest.push(other),
            }
        }
        self.unsolicited.append(&mut rest);
        Ok(out)
    }

    pub async fn status(&mut self, wire: &str, items: &[&str]) -> Result<MailboxStatus> {
        let parts =
            vec![Part::Text("STATUS ".into()), string(wire.as_bytes()), Part::Text(format!(" ({})", items.join(" ")))];
        let done = self.run(merge(parts), None).await?;
        let mut status = MailboxStatus::default();
        let mut rest = Vec::new();
        for u in done.untagged {
            match u {
                Untagged::MailboxStatus { items, .. } => {
                    for (k, v) in items {
                        let v = u32::try_from(v).ok();
                        match k.as_str() {
                            "MESSAGES" => status.messages = v,
                            "UIDNEXT" => status.uidnext = v,
                            "UIDVALIDITY" => status.uidvalidity = v,
                            "UNSEEN" => status.unseen = v,
                            _ => {}
                        }
                    }
                }
                other => rest.push(other),
            }
        }
        self.unsolicited.append(&mut rest);
        Ok(status)
    }

    pub async fn select(&mut self, wire: &str) -> Result<Selected> {
        self.select_command("SELECT ", wire).await
    }

    pub async fn examine(&mut self, wire: &str) -> Result<Selected> {
        self.select_command("EXAMINE ", wire).await
    }

    async fn select_command(&mut self, verb: &str, wire: &str) -> Result<Selected> {
        // Anything pending belongs to the previous mailbox.
        self.unsolicited.clear();
        let done = self.run(merge(vec![Part::Text(verb.into()), string(wire.as_bytes())]), None).await?;
        let mut s = Selected { read_only: verb.starts_with("EXAMINE"), ..Default::default() };
        for u in done.untagged {
            match u {
                Untagged::Exists(n) => s.exists = n,
                Untagged::Status { code: Some(code), .. } => match code {
                    Code::UidValidity(v) => s.uidvalidity = Some(v),
                    Code::UidNext(v) => s.uidnext = Some(v),
                    Code::HighestModSeq(v) => s.highestmodseq = Some(v),
                    Code::PermanentFlags(f) => s.permanent_flags = Some(f),
                    _ => {}
                },
                _ => {}
            }
        }
        match done.code {
            Some(Code::ReadOnly) => s.read_only = true,
            Some(Code::ReadWrite) => s.read_only = false,
            _ => {}
        }
        Ok(s)
    }

    /// UID SEARCH with ASCII criteria, e.g. `UID 100:*` or `SINCE 1-Oct-2026`.
    pub async fn uid_search(&mut self, criteria: &str) -> Result<Vec<u32>> {
        let untagged = self.simple(&format!("UID SEARCH {criteria}")).await?;
        Ok(self.collect_search(untagged))
    }

    /// UID SEARCH `<key> <text>` where the text may be non-ASCII. CHARSET
    /// UTF-8 is sent only in that case, since Outlook rejects it on ASCII
    /// searches.
    pub async fn uid_search_text(&mut self, key: &str, text: &str) -> Result<Vec<u32>> {
        let charset = if text.is_ascii() { "" } else { "CHARSET UTF-8 " };
        let parts = vec![Part::Text(format!("UID SEARCH {charset}{key} ")), string(text.as_bytes())];
        let done = self.run(merge(parts), None).await?;
        Ok(self.collect_search(done.untagged))
    }

    /// UID SEARCH with the keys and texts of `parts` in order, separated by
    /// spaces. CHARSET UTF-8 is sent only when a text needs it.
    pub async fn uid_search_parts(&mut self, parts: &[SearchPart]) -> Result<Vec<u32>> {
        let utf8 = parts.iter().any(|p| matches!(p, SearchPart::Text(t) if !t.is_ascii()));
        let mut command = vec![Part::Text(format!("UID SEARCH{}", if utf8 { " CHARSET UTF-8" } else { "" }))];
        for p in parts {
            command.push(Part::Text(" ".into()));
            command.push(match p {
                SearchPart::Key(k) => Part::Text(k.clone()),
                SearchPart::Text(t) => string(t.as_bytes()),
            });
        }
        let done = self.run(merge(command), None).await?;
        Ok(self.collect_search(done.untagged))
    }

    fn collect_search(&mut self, untagged: Vec<Untagged>) -> Vec<u32> {
        let mut out = Vec::new();
        let mut rest = Vec::new();
        for u in untagged {
            match u {
                Untagged::Search(mut n) => out.append(&mut n),
                other => rest.push(other),
            }
        }
        self.unsolicited.append(&mut rest);
        out.sort_unstable();
        out.dedup();
        out
    }

    /// UID FETCH. Results come back in the server's order. FETCH responses
    /// without a UID (unsolicited flag changes) go to the unsolicited list.
    pub async fn uid_fetch(&mut self, set: &str, items: &str) -> Result<Vec<Fetch>> {
        let untagged = self.simple(&format!("UID FETCH {set} {items}")).await?;
        let mut out = Vec::new();
        let mut rest = Vec::new();
        for u in untagged {
            match u {
                Untagged::Fetch(f) if f.uid.is_some() => out.push(*f),
                other => rest.push(other),
            }
        }
        self.unsolicited.append(&mut rest);
        Ok(out)
    }

    /// Returns the highest UID in the selected mailbox, for servers whose
    /// SELECT and STATUS omit UIDNEXT (163). Returns `None` for an empty
    /// mailbox.
    pub async fn last_uid(&mut self, exists: u32) -> Result<Option<u32>> {
        if exists == 0 {
            return Ok(None);
        }
        let fetched = self.uid_fetch("*", "(UID)").await?;
        Ok(fetched.iter().filter_map(|f| f.uid).max())
    }

    /// UID STORE +FLAGS.SILENT / -FLAGS.SILENT.
    pub async fn uid_store(&mut self, set: &str, add: bool, flags: &[&str]) -> Result<()> {
        let sign = if add { '+' } else { '-' };
        let untagged = self.simple(&format!("UID STORE {set} {sign}FLAGS.SILENT ({})", flags.join(" "))).await?;
        self.keep_unsolicited(untagged, |_| false);
        Ok(())
    }

    pub async fn uid_copy(&mut self, set: &str, dest: &str) -> Result<Option<CopyUid>> {
        let done = self.run(merge(vec![Part::Text(format!("UID COPY {set} ")), string(dest.as_bytes())]), None).await?;
        self.keep_unsolicited(done.untagged, |_| false);
        Ok(copyuid(done.code))
    }

    /// UID MOVE (RFC 6851). COPYUID arrives untagged before the EXPUNGEs.
    pub async fn uid_move(&mut self, set: &str, dest: &str) -> Result<Option<CopyUid>> {
        let done = self.run(merge(vec![Part::Text(format!("UID MOVE {set} ")), string(dest.as_bytes())]), None).await?;
        let mut found = copyuid(done.code);
        let mut rest = Vec::new();
        for u in done.untagged {
            match u {
                Untagged::Status { code: Some(Code::CopyUid(v, pairs)), .. } => {
                    found = Some(CopyUid { uidvalidity: v, pairs });
                }
                other => rest.push(other),
            }
        }
        self.unsolicited.append(&mut rest);
        Ok(found)
    }

    /// UID EXPUNGE (UIDPLUS). Removes only these UIDs, never messages that
    /// other clients merely marked deleted.
    pub async fn uid_expunge(&mut self, set: &str) -> Result<()> {
        let untagged = self.simple(&format!("UID EXPUNGE {set}")).await?;
        self.keep_unsolicited(untagged, |_| false);
        Ok(())
    }

    /// APPEND. Returns (UIDVALIDITY, UID) when the server reports them
    /// (UIDPLUS).
    pub async fn append(&mut self, wire: &str, flags: &[&str], message: &[u8]) -> Result<Option<(u32, u32)>> {
        let parts = vec![
            Part::Text("APPEND ".into()),
            string(wire.as_bytes()),
            Part::Text(format!(" ({}) ", flags.join(" "))),
            Part::Literal(message.to_vec()),
        ];
        let done = self.run(merge(parts), None).await?;
        self.keep_unsolicited(done.untagged, |_| false);
        Ok(match done.code {
            Some(Code::AppendUid(v, u)) => Some((v, u)),
            _ => None,
        })
    }

    pub async fn create(&mut self, wire: &str) -> Result<()> {
        let done = self.run(merge(vec![Part::Text("CREATE ".into()), string(wire.as_bytes())]), None).await?;
        self.keep_unsolicited(done.untagged, |_| false);
        Ok(())
    }

    /// RENAME. Subfolders move along with the folder.
    pub async fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        let line = merge(vec![
            Part::Text("RENAME ".into()),
            string(from.as_bytes()),
            Part::Text(" ".into()),
            string(to.as_bytes()),
        ]);
        let done = self.run(line, None).await?;
        self.keep_unsolicited(done.untagged, |_| false);
        Ok(())
    }

    /// DELETE. Removes the folder and the mail in it.
    pub async fn delete(&mut self, wire: &str) -> Result<()> {
        let done = self.run(merge(vec![Part::Text("DELETE ".into()), string(wire.as_bytes())]), None).await?;
        self.keep_unsolicited(done.untagged, |_| false);
        Ok(())
    }

    /// SUBSCRIBE, for clients that only show subscribed folders.
    pub async fn subscribe(&mut self, wire: &str) -> Result<()> {
        let done = self.run(merge(vec![Part::Text("SUBSCRIBE ".into()), string(wire.as_bytes())]), None).await?;
        self.keep_unsolicited(done.untagged, |_| false);
        Ok(())
    }

    /// EXPUNGE. Removes everything marked `\Deleted` in the selected mailbox,
    /// by any client. Use it only to empty a folder. A single delete goes
    /// through [`uid_expunge`].
    ///
    /// [`uid_expunge`]: Session::uid_expunge
    pub async fn expunge(&mut self) -> Result<()> {
        let untagged = self.simple("EXPUNGE").await?;
        self.keep_unsolicited(untagged, |_| false);
        Ok(())
    }

    /// NOOP. Whatever the server reports is available through
    /// [`take_unsolicited`].
    ///
    /// [`take_unsolicited`]: Session::take_unsolicited
    pub async fn noop(&mut self) -> Result<()> {
        let untagged = self.simple("NOOP").await?;
        self.keep_unsolicited(untagged, |_| false);
        Ok(())
    }

    pub async fn logout(&mut self) -> Result<()> {
        let result = self.simple("LOGOUT").await.map(|_| ());
        self.closed = true;
        match result {
            Err(Error::Closed | Error::Bye(_)) => Ok(()),
            other => other,
        }
    }

    /// Idles until the server reports a change, `max` elapses, or `wake`
    /// completes. Returns the responses the server sent.
    pub async fn idle(&mut self, max: Duration, wake: impl std::future::Future<Output = ()>) -> Result<Vec<Untagged>> {
        if self.closed {
            return Err(Error::Closed);
        }
        let tag = format!("Y{}", self.next_tag);
        self.next_tag += 1;
        self.note(format!("C: {tag} IDLE"));
        self.write(format!("{tag} IDLE\r\n").as_bytes()).await?;
        let mut seen = Vec::new();
        loop {
            match self.read().await? {
                Response::Continue(_) => break,
                Response::Tagged { tag: t, status, code, text } if t == tag => {
                    return Err(tagged_error("IDLE", status, code, text));
                }
                Response::Untagged(u) => seen.push(u),
                Response::Tagged { .. } => {}
            }
        }
        let saved = self.timeout;
        // Servers drop IDLE after 30 minutes, so it is re-issued before
        // that. Allow two minutes of silence beyond the wait.
        self.timeout = max + Duration::from_secs(120);
        tokio::pin!(wake);
        let deadline = tokio::time::sleep(max);
        tokio::pin!(deadline);
        let mut result = Ok(());
        while seen.iter().all(|u| !matches!(u, Untagged::Exists(_) | Untagged::Expunge(_) | Untagged::Fetch(_))) {
            tokio::select! {
                r = self.read() => match r {
                    Ok(Response::Untagged(u)) => seen.push(u),
                    Ok(_) => {}
                    Err(e) => { result = Err(e); break; }
                },
                _ = &mut deadline => break,
                _ = &mut wake => break,
            }
        }
        self.timeout = saved;
        result?;
        self.note("C: DONE".into());
        self.write(b"DONE\r\n").await?;
        loop {
            match self.read().await? {
                Response::Tagged { tag: t, status, code, text } if t == tag => {
                    if status != Status::Ok {
                        return Err(tagged_error("IDLE", status, code, text));
                    }
                    break;
                }
                Response::Untagged(u) => seen.push(u),
                _ => {}
            }
        }
        Ok(seen)
    }

    /// Moves unrequested responses to the unsolicited list, dropping those
    /// that `drop` matches.
    fn keep_unsolicited(&mut self, untagged: Vec<Untagged>, drop: impl Fn(&Untagged) -> bool) {
        self.unsolicited.extend(untagged.into_iter().filter(|u| !drop(u)));
    }
}

fn copyuid(code: Option<Code>) -> Option<CopyUid> {
    match code {
        Some(Code::CopyUid(uidvalidity, pairs)) => Some(CopyUid { uidvalidity, pairs }),
        _ => None,
    }
}

fn tagged_error(command: &str, status: Status, code: Option<Code>, text: String) -> Error {
    match status {
        Status::No => Error::No { command: command.into(), code, text },
        _ => Error::Bad { command: command.into(), text },
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Joins adjacent text parts so that a command without literals is a single
/// write.
fn merge(parts: Vec<Part>) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    for p in parts {
        match (out.last_mut(), p) {
            (Some(Part::Text(prev)), Part::Text(t)) => prev.push_str(&t),
            (_, p) => out.push(p),
        }
    }
    out
}

/// Reads one response, including literals. Returns `None` at a clean end
/// of stream.
async fn read_raw<R: AsyncBufReadExt + AsyncReadExt + Unpin>(
    r: &mut R,
) -> std::io::Result<Option<(Vec<u8>, Vec<Vec<u8>>)>> {
    let mut line = Vec::new();
    let mut literals = Vec::new();
    loop {
        let mut chunk = Vec::new();
        let n = (&mut *r).take(MAX_CHUNK).read_until(b'\n', &mut chunk).await?;
        if n == 0 {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if chunk.last() != Some(&b'\n') && n as u64 == MAX_CHUNK {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "response line too long"));
        }
        while chunk.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
            chunk.pop();
        }
        for b in &mut chunk {
            if *b == LITERAL_MARK {
                *b = b' ';
            }
        }
        match literal_at_end(&chunk) {
            Some((start, size)) => {
                if size as u64 > MAX_CHUNK {
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "literal too large"));
                }
                line.extend_from_slice(&chunk[..start]);
                let mut bytes = vec![0; size];
                r.read_exact(&mut bytes).await?;
                line.push(LITERAL_MARK);
                line.extend_from_slice(literals.len().to_string().as_bytes());
                line.push(LITERAL_MARK);
                literals.push(bytes);
            }
            None => {
                line.extend_from_slice(&chunk);
                return Ok(Some((line, literals)));
            }
        }
    }
}

fn literal_at_end(chunk: &[u8]) -> Option<(usize, usize)> {
    let inner = chunk.strip_suffix(b"}")?;
    let open = inner.iter().rposition(|&b| b == b'{')?;
    let digits = &inner[open + 1..];
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    Some((open, std::str::from_utf8(digits).ok()?.parse().ok()?))
}

/// Builds compact UID sets for `uids`, each short enough to keep the
/// command within the 1000-byte line limit some servers enforce.
pub fn uid_sets(uids: &[u32]) -> Vec<String> {
    let mut sorted = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        let piece = if start == end { start.to_string() } else { format!("{start}:{end}") };
        if !current.is_empty() && current.len() + piece.len() + 1 > 900 {
            out.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(',');
        }
        current.push_str(&piece);
        i += 1;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_sets_compress_and_split() {
        assert_eq!(uid_sets(&[5, 1, 2, 3, 9, 3]), ["1:3,5,9"]);
        let spread: Vec<u32> = (0..400).map(|i| 1_000_000 + i * 2).collect();
        let sets = uid_sets(&spread);
        assert!(sets.len() > 1 && sets.iter().all(|s| s.len() <= 900));
        assert_eq!(sets.iter().map(|s| s.split(',').count()).sum::<usize>(), 400);
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"user=a\x01"), "dXNlcj1hAQ==");
    }

    #[test]
    fn strings_are_quoted_or_literal() {
        assert!(matches!(string(b"a\"b"), Part::Text(t) if t == r#""a\"b""#));
        assert!(matches!(string("发票".as_bytes()), Part::Literal(_)));
    }
}
