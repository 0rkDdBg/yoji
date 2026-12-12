//! Records a raw IMAP session with a real server so the sync engine can be
//! built against what the server actually sends, not what the RFCs promise.
//!
//! The transcript keeps every byte the server sends; only the LOGIN password
//! is redacted. It contains mail headers, so the default directory,
//! `transcripts/`, is ignored by git.

use std::{
    io::Write as _,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream, rustls};

const READ_TIMEOUT: Duration = Duration::from_secs(60);

struct Session {
    stream: TlsStream<TcpStream>,
    buf: Vec<u8>,
    tag: u32,
    log: std::fs::File,
    started: Instant,
}

/// One server response: every line up to and including the tagged one.
/// Literals are inlined into the line that announced them.
struct Response {
    lines: Vec<String>,
}

impl Response {
    fn tagged(&self) -> &str {
        self.lines.last().map(String::as_str).unwrap_or("")
    }

    fn ok(&self) -> bool {
        self.tagged().split(' ').nth(1).is_some_and(|s| s.eq_ignore_ascii_case("OK"))
    }

    fn untagged(&self, keyword: &str) -> impl Iterator<Item = &str> {
        let prefix = format!("* {keyword}");
        self.lines.iter().filter(move |l| l.to_ascii_uppercase().starts_with(&prefix)).map(String::as_str)
    }
}

impl Session {
    async fn connect(host: &str, port: u16, log: std::fs::File) -> Result<Self> {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let tcp = timeout(READ_TIMEOUT, TcpStream::connect((host, port))).await??;
        let name = rustls::pki_types::ServerName::try_from(host.to_owned())?;
        let stream = TlsConnector::from(Arc::new(config)).connect(name, tcp).await?;
        let mut s = Session { stream, buf: Vec::new(), tag: 0, log, started: Instant::now() };
        let greeting = s.read_line().await?;
        s.record("S", &greeting);
        Ok(s)
    }

    fn record(&mut self, dir: &str, text: &str) {
        let t = self.started.elapsed().as_secs_f64();
        for line in text.split_inclusive('\n') {
            let _ = write!(self.log, "{t:8.3} {dir}: {line}");
            if !line.ends_with('\n') {
                let _ = writeln!(self.log);
            }
        }
    }

    /// Reads one protocol line, pulling in any literal `{n}` it announces.
    async fn read_line(&mut self) -> Result<String> {
        let mut out: Vec<u8> = Vec::new();
        loop {
            let line = self.read_raw_line().await?;
            out.extend_from_slice(&line);
            let Some(n) = literal_len(&line) else { break };
            let literal = self.read_exact_bytes(n).await?;
            out.extend_from_slice(&literal);
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    async fn read_raw_line(&mut self) -> Result<Vec<u8>> {
        loop {
            if let Some(pos) = self.buf.windows(2).position(|w| w == b"\r\n") {
                return Ok(self.buf.drain(..pos + 2).collect());
            }
            self.fill().await?;
        }
    }

    async fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>> {
        while self.buf.len() < n {
            self.fill().await?;
        }
        Ok(self.buf.drain(..n).collect())
    }

    async fn fill(&mut self) -> Result<()> {
        let mut chunk = [0u8; 16384];
        let n = timeout(READ_TIMEOUT, self.stream.read(&mut chunk)).await.context("read timed out")??;
        if n == 0 {
            bail!("connection closed by server");
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(())
    }

    fn next_tag(&mut self) -> String {
        self.tag += 1;
        format!("Y{}", self.tag)
    }

    /// Sends a command and collects the response. `shown` replaces the
    /// command in the transcript when it carries a secret.
    async fn cmd_shown(&mut self, command: &str, shown: Option<&str>) -> Result<Response> {
        let tag = self.next_tag();
        let line = format!("{tag} {command}\r\n");
        let logged = shown.map_or_else(|| line.clone(), |s| format!("{tag} {s}\r\n"));
        self.record("C", &logged);
        self.stream.write_all(line.as_bytes()).await?;
        self.read_until_tagged(&tag).await
    }

    async fn cmd(&mut self, command: &str) -> Result<Response> {
        self.cmd_shown(command, None).await
    }

    /// Sends `head {n}`, waits for the continuation, then sends the literal.
    async fn cmd_with_literal(&mut self, head: &str, literal: &[u8]) -> Result<Response> {
        let tag = self.next_tag();
        let first = format!("{tag} {head} {{{}}}\r\n", literal.len());
        self.record("C", &first);
        self.stream.write_all(first.as_bytes()).await?;
        let cont = self.read_line().await?;
        self.record("S", &cont);
        if !cont.starts_with('+') {
            let mut lines = vec![cont.clone()];
            if !cont.starts_with(&format!("{tag} ")) {
                lines.extend(self.read_until_tagged(&tag).await?.lines);
            }
            return Ok(Response { lines });
        }
        let mut rest = literal.to_vec();
        rest.extend_from_slice(b"\r\n");
        self.record("C", &String::from_utf8_lossy(&rest));
        self.stream.write_all(&rest).await?;
        self.read_until_tagged(&tag).await
    }

    async fn read_until_tagged(&mut self, tag: &str) -> Result<Response> {
        let mut lines = Vec::new();
        loop {
            let line = self.read_line().await?;
            self.record("S", &line);
            let done = line.starts_with(&format!("{tag} "));
            lines.push(line.trim_end_matches("\r\n").to_owned());
            if done {
                return Ok(Response { lines });
            }
        }
    }

    /// Sends IDLE, waits for `wait`, then sends DONE. Records whether the
    /// server accepts IDLE.
    async fn idle(&mut self, wait: Duration) -> Result<()> {
        let tag = self.next_tag();
        let line = format!("{tag} IDLE\r\n");
        self.record("C", &line);
        self.stream.write_all(line.as_bytes()).await?;
        let first = self.read_line().await?;
        self.record("S", &first);
        if !first.starts_with('+') {
            if !first.starts_with(&format!("{tag} ")) {
                self.read_until_tagged(&tag).await?;
            }
            return Ok(());
        }
        let deadline = Instant::now() + wait;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match timeout(left, self.read_line()).await {
                Ok(line) => {
                    let line = line?;
                    self.record("S", &line);
                }
                Err(_) => break,
            }
        }
        self.record("C", "DONE\r\n");
        self.stream.write_all(b"DONE\r\n").await?;
        self.read_until_tagged(&tag).await?;
        Ok(())
    }
}

/// Returns `Some(n)` when the line ends with a literal announcement `{n}` or
/// `{n+}`.
fn literal_len(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"\r\n")?;
    let line = line.strip_suffix(b"}")?;
    let open = line.iter().rposition(|&b| b == b'{')?;
    let digits = std::str::from_utf8(&line[open + 1..]).ok()?.trim_end_matches('+');
    digits.parse().ok()
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn has_cap(caps: &[String], cap: &str) -> bool {
    caps.iter().any(|c| c.eq_ignore_ascii_case(cap))
}

fn parse_caps(resp: &Response) -> Vec<String> {
    resp.untagged("CAPABILITY")
        .flat_map(|l| l.split_whitespace().skip(2).map(str::to_owned).collect::<Vec<_>>())
        .collect()
}

/// Returns the mailbox names from LIST/XLIST lines as sent on the wire,
/// skipping \Noselect ones. This is good enough for a probe. The real client
/// parses LIST responses properly.
fn parse_list(resp: &Response) -> Vec<String> {
    let mut names = Vec::new();
    for line in resp.untagged("LIST").chain(resp.untagged("XLIST")) {
        let attrs = line.split(')').next().unwrap_or("").to_ascii_lowercase();
        if attrs.contains("\\noselect") || attrs.contains("\\nonexistent") {
            continue;
        }
        // After the attribute list comes `"<delim>" <name>`.
        let rest = line.split_once(") ").map(|(_, r)| r).unwrap_or("");
        let name = rest.split_once(' ').map(|(_, n)| n.trim()).unwrap_or("");
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
}

fn parse_search(resp: &Response) -> Vec<u32> {
    resp.untagged("SEARCH")
        .flat_map(|l| l.split_whitespace().skip(2).filter_map(|n| n.parse().ok()).collect::<Vec<_>>())
        .collect()
}

async fn record(host: &str, port: u16, user: &str, password: &str, out: PathBuf) -> Result<()> {
    std::fs::create_dir_all(&out)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let path = out.join(format!("{host}-{stamp}.log"));
    let log = std::fs::File::create(&path)?;
    eprintln!("transcript: {}", path.display());

    // Session A: the command order of a well-behaved client, including ID.
    let mut s = Session::connect(host, port, log.try_clone()?).await?;
    s.record("#", "=== session A: CAPABILITY, ID, LOGIN, then explore ===");
    let pre = parse_caps(&s.cmd("CAPABILITY").await?);
    if has_cap(&pre, "ID") {
        s.cmd("ID (\"name\" \"yoji-probe\" \"version\" \"0.1\" \"vendor\" \"yoji\")").await?;
    }
    let login = format!("LOGIN {} {}", quote(user), quote(password));
    let shown = format!("LOGIN {} <redacted>", quote(user));
    let resp = s.cmd_shown(&login, Some(&shown)).await?;
    if !resp.ok() {
        bail!("login failed: {}", resp.tagged());
    }
    let caps = parse_caps(&s.cmd("CAPABILITY").await?);
    eprintln!("post-login caps: {}", caps.join(" "));
    if has_cap(&caps, "NAMESPACE") {
        s.cmd("NAMESPACE").await?;
    }
    let list = s.cmd("LIST \"\" \"*\"").await?;
    if has_cap(&caps, "XLIST") {
        s.cmd("XLIST \"\" \"*\"").await?;
    }
    s.cmd("LIST \"\" \"*\" RETURN (SPECIAL-USE)").await?;
    s.cmd("LIST (SPECIAL-USE) \"\" \"*\"").await?;

    let condstore = has_cap(&caps, "CONDSTORE");
    let items = if condstore {
        "(MESSAGES UIDNEXT UIDVALIDITY UNSEEN RECENT HIGHESTMODSEQ)"
    } else {
        "(MESSAGES UIDNEXT UIDVALIDITY UNSEEN RECENT)"
    };
    for name in parse_list(&list) {
        s.cmd(&format!("STATUS {name} {items}")).await?;
    }
    // Ask for UIDNEXT alone. Coremail reportedly returns an empty list for it.
    s.cmd("STATUS INBOX (UIDNEXT)").await?;

    if condstore {
        s.cmd("ENABLE CONDSTORE").await?;
    }
    s.cmd("EXAMINE INBOX").await?;
    let uids = parse_search(&s.cmd("UID SEARCH ALL").await?);
    let max = uids.iter().copied().max().unwrap_or(0);
    eprintln!("INBOX: {} messages, highest UID {max}", uids.len());
    // Check whether the server returns the last message for an empty
    // `max+1:*` range.
    s.cmd(&format!("UID SEARCH UID {}:*", max + 1)).await?;
    s.cmd("UID FETCH * (UID)").await?;
    s.cmd("FETCH * (UID)").await?;
    let mut last: Vec<u32> = uids.iter().copied().rev().take(3).collect();
    last.sort_unstable();
    if let Some(&newest) = last.last() {
        let set = last.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        s.cmd(&format!("UID FETCH {set} (UID FLAGS INTERNALDATE RFC822.SIZE BODYSTRUCTURE BODY.PEEK[HEADER])")).await?;
        s.cmd(&format!("UID FETCH {newest} (ENVELOPE)")).await?;
        if condstore {
            s.cmd(&format!("UID FETCH {set} (FLAGS) (CHANGEDSINCE 1)")).await?;
        }
    }
    s.cmd("UID SEARCH SINCE 1-Oct-2026").await?;
    s.cmd("UID SEARCH FROM \"github\"").await?;
    s.cmd("UID SEARCH CHARSET UTF-8 FROM \"github\"").await?;
    s.cmd_with_literal("UID SEARCH CHARSET UTF-8 SUBJECT", "发票".as_bytes()).await?;
    s.cmd("NOOP").await?;
    s.idle(Duration::from_secs(5)).await?;
    s.cmd("STATUS INBOX (MESSAGES UNSEEN)").await?;
    s.cmd("LOGOUT").await.ok();

    // Session B: log in without ID to confirm which commands the server blocks.
    let mut b = Session::connect(host, port, log.try_clone()?).await?;
    b.record("#", "=== session B: LOGIN without ID ===");
    let resp = b.cmd_shown(&login, Some(&shown)).await?;
    if resp.ok() {
        b.cmd("CAPABILITY").await?;
        b.cmd("LIST \"\" \"INBOX\"").await?;
        b.cmd("STATUS INBOX (MESSAGES)").await?;
        b.cmd("EXAMINE INBOX").await?;
        b.cmd("SELECT INBOX").await?;
        b.cmd("ID (\"name\" \"yoji-probe\")").await?;
        b.cmd("EXAMINE INBOX").await?;
    }
    b.cmd("LOGOUT").await.ok();

    eprintln!("done: {}", path.display());
    Ok(())
}

fn usage() -> ! {
    eprintln!(
        "usage: yoji-probe record <user> [--host imap.163.com] [--port 993] [--out DIR, default ./transcripts]\n\
         The password is read from YOJI_PROBE_PASSWORD, or prompted for."
    );
    std::process::exit(2);
}

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("record") {
        usage();
    }
    let user = args.next().unwrap_or_else(|| usage());
    let mut host = "imap.163.com".to_owned();
    let mut port = 993u16;
    let mut out = PathBuf::from("transcripts");
    while let Some(flag) = args.next() {
        let value = args.next().unwrap_or_else(|| usage());
        match flag.as_str() {
            "--host" => host = value,
            "--port" => port = value.parse()?,
            "--out" => out = value.into(),
            _ => usage(),
        }
    }
    let password = match std::env::var("YOJI_PROBE_PASSWORD") {
        Ok(p) if !p.is_empty() => p,
        _ => rpassword::prompt_password(format!("password (app code) for {user}: "))?,
    };
    record(&host, port, &user, &password, out).await
}
