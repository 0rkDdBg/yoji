//! Handling of a single client connection.

use std::collections::BTreeSet;
use std::sync::Arc;

use mail_parser::MessageParser;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::parse::{self, LITERAL_MARK, Tok};
use crate::structure::{bodystructure, quote};
use crate::{Mbox, Msg, Shared, canonical_flag, now};

const SYSTEM_FLAGS: &str = "\\Answered \\Seen \\Deleted \\Draft \\Flagged";

struct Selected {
    name: String,
    uidvalidity: u32,
    read_only: bool,
    /// Messages the client has been told about, as UIDs in sequence order
    /// with their flags.
    known: Vec<(u32, BTreeSet<String>)>,
}

struct Session {
    shared: Arc<Shared>,
    w: OwnedWriteHalf,
    authenticated: bool,
    id_sent: bool,
    selected: Option<Selected>,
    /// Whether the connection must close after the current reply.
    closing: bool,
}

enum Reply {
    Ok(String),
    No(String),
    Bad(String),
}

pub(crate) async fn run(shared: Arc<Shared>, stream: TcpStream) {
    let (r, w) = stream.into_split();
    let mut r = BufReader::new(r);
    let mut kill = shared.kill.subscribe();
    {
        let mut world = shared.world();
        world.connections += 1;
        world.max_connections = world.max_connections.max(world.connections);
    }
    let greeting = format!("{}\r\n", shared.world().personality.greeting);
    let mut s =
        Session { shared: shared.clone(), w, authenticated: false, id_sent: false, selected: None, closing: false };
    if s.w.write_all(greeting.as_bytes()).await.is_ok() {
        loop {
            let command = tokio::select! {
                c = read_command(&mut r, &mut s.w) => c,
                _ = kill.changed() => break,
            };
            let Ok(Some((line, literals))) = command else { break };
            if s.handle(&line, &literals, &mut r).await.is_err() || s.closing {
                break;
            }
        }
    }
    shared.world().connections -= 1;
}

/// Reads one command and answers literal continuations. Literals are cut
/// out of the line and replaced by a marker (see [`parse::tokenize`]).
async fn read_command(
    r: &mut BufReader<OwnedReadHalf>,
    w: &mut OwnedWriteHalf,
) -> std::io::Result<Option<(Vec<u8>, Vec<Vec<u8>>)>> {
    let mut line = Vec::new();
    let mut literals = Vec::new();
    loop {
        let mut chunk = Vec::new();
        if r.read_until(b'\n', &mut chunk).await? == 0 {
            return Ok(None);
        }
        while chunk.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
            chunk.pop();
        }
        let literal = literal_at_end(&chunk);
        match literal {
            Some((start, n, plus)) => {
                line.extend_from_slice(&chunk[..start]);
                if !plus {
                    w.write_all(b"+ Ready for additional command text\r\n").await?;
                }
                let mut bytes = vec![0; n];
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

fn literal_at_end(chunk: &[u8]) -> Option<(usize, usize, bool)> {
    if chunk.last() != Some(&b'}') {
        return None;
    }
    let open = chunk.iter().rposition(|&b| b == b'{')?;
    let inner = &chunk[open + 1..chunk.len() - 1];
    let (digits, plus) = match inner.strip_suffix(b"+") {
        Some(d) => (d, true),
        None => (inner, false),
    };
    let n = std::str::from_utf8(digits).ok()?.parse().ok()?;
    Some((open, n, plus))
}

/// Formats a command for the log, with literals shown by size and the
/// password hidden.
fn log_line(line: &[u8], literals: &[Vec<u8>]) -> String {
    let mut out = String::new();
    let mut parts = line.split(|&b| b == LITERAL_MARK);
    out.push_str(&String::from_utf8_lossy(parts.next().unwrap_or_default()));
    while let (Some(index), Some(rest)) = (parts.next(), parts.next()) {
        let n: usize = std::str::from_utf8(index).ok().and_then(|i| i.parse().ok()).unwrap_or(0);
        let lit = literals.get(n).map(Vec::as_slice).unwrap_or_default();
        if lit.len() <= 64 && std::str::from_utf8(lit).is_ok() {
            out.push_str(&format!("{{{}}}{}", lit.len(), String::from_utf8_lossy(lit)));
        } else {
            out.push_str(&format!("{{{}}}", lit.len()));
        }
        out.push_str(&String::from_utf8_lossy(rest));
    }
    // Drop the tag.
    let out = out.split_once(' ').map_or(out.clone(), |(_, rest)| rest.to_owned());
    if out.to_ascii_uppercase().starts_with("AUTHENTICATE ") {
        let mechanism = out.split(' ').nth(1).unwrap_or_default();
        return format!("AUTHENTICATE {mechanism} <token>");
    }
    if out.to_ascii_uppercase().starts_with("LOGIN ") {
        let user = out.split(' ').nth(1).unwrap_or_default();
        return format!("LOGIN {user} <password>");
    }
    out
}

impl Session {
    async fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.w.write_all(bytes).await
    }

    async fn handle(
        &mut self,
        line: &[u8],
        literals: &[Vec<u8>],
        r: &mut BufReader<OwnedReadHalf>,
    ) -> std::io::Result<()> {
        let toks = match parse::tokenize(line, literals) {
            Ok(t) => t,
            Err(e) => {
                let tag = line.split(|&b| b == b' ').next().unwrap_or(b"*");
                let reply = format!("{} BAD {e}\r\n", String::from_utf8_lossy(tag));
                return self.send(reply.as_bytes()).await;
            }
        };
        let Some(tag) = toks.first().and_then(Tok::text) else { return Ok(()) };
        let Some(mut name) = toks.get(1).and_then(Tok::atom_upper) else {
            return self.send(format!("{tag} BAD missing command\r\n").as_bytes()).await;
        };
        let mut args = &toks[2..];
        let uid = name == "UID";
        if uid {
            let Some(sub) = args.first().and_then(Tok::atom_upper) else {
                return self.send(format!("{tag} BAD missing command\r\n").as_bytes()).await;
            };
            name = format!("UID {sub}");
            args = &args[1..];
        }

        let fault = {
            let mut world = self.shared.world();
            let logged = log_line(line, literals);
            let fault = world.take_fault(&name, &logged);
            world.log.push(logged);
            fault
        };
        if let Some(fault) = fault {
            if fault == "BYE" {
                self.closing = true;
                return self.send(b"* BYE fault injected\r\n").await;
            }
            return self.send(format!("{tag} {fault}\r\n").as_bytes()).await;
        }

        let base = name.strip_prefix("UID ").unwrap_or(&name).to_owned();
        let reply = match (base.as_str(), self.authenticated, self.selected.is_some()) {
            ("CAPABILITY", ..) => {
                let caps = self.shared.world().personality.capabilities.join(" ");
                self.send(format!("* CAPABILITY {caps}\r\n").as_bytes()).await?;
                Reply::Ok("CAPABILITY completed".into())
            }
            ("NOOP", ..) | ("CHECK", ..) => {
                self.flush_updates().await?;
                Reply::Ok(format!("{base} completed"))
            }
            ("LOGOUT", ..) => {
                self.closing = true;
                self.send(b"* BYE LOGOUT received\r\n").await?;
                Reply::Ok("LOGOUT completed".into())
            }
            ("ID", ..) => {
                self.id_sent = true;
                self.send(b"* ID (\"name\" \"Coremail Imap\" \"vendor\" \"Mailtech\" \"TransID\" \"fake\")\r\n")
                    .await?;
                Reply::Ok("ID completed".into())
            }
            ("AUTHENTICATE", false, _) => self.authenticate(args, r).await?,
            ("LOGIN", false, _) => self.login(args),
            ("LOGIN", true, _) => Reply::Bad("already authenticated".into()),
            (_, false, _) => Reply::Bad("command not support".into()),
            ("SELECT" | "EXAMINE", true, _) => self.select(&base, args).await?,
            ("LIST" | "XLIST", true, _) => self.list(&base, args).await?,
            ("STATUS", true, _) => self.status(args).await?,
            ("CREATE", true, _) => self.create(args),
            ("DELETE", true, _) => self.delete(args),
            ("RENAME", true, _) => self.rename(args),
            ("SUBSCRIBE" | "UNSUBSCRIBE", true, _) => Reply::Ok(format!("{base} completed")),
            ("APPEND", true, _) => self.append(args).await?,
            ("IDLE", true, _) => {
                if self.shared.world().personality.idle {
                    return self.idle(&tag, r).await;
                }
                Reply::Bad("command not support".into())
            }
            ("CLOSE" | "UNSELECT", true, true) => {
                if base == "CLOSE" {
                    self.expunge(None, false).await?;
                }
                self.selected = None;
                Reply::Ok(format!("{base} completed"))
            }
            ("FETCH", true, true) => self.fetch(uid, args).await?,
            ("STORE", true, true) => self.store(uid, args).await?,
            ("SEARCH", true, true) => self.search(uid, args).await?,
            ("COPY", true, true) => self.copy(uid, args, false).await?,
            ("MOVE", true, true) if self.shared.world().personality.move_command => self.copy(uid, args, true).await?,
            ("EXPUNGE", true, true) => {
                let set = match (uid, args.first().and_then(Tok::text)) {
                    (true, Some(set)) => Some(set),
                    (true, None) => return self.send(format!("{tag} BAD missing UID set\r\n").as_bytes()).await,
                    (false, _) => None,
                };
                self.expunge(set.as_deref(), true).await?;
                Reply::Ok(format!("{name} completed"))
            }
            (_, true, false) if matches!(base.as_str(), "FETCH" | "STORE" | "SEARCH" | "COPY" | "MOVE" | "EXPUNGE") => {
                Reply::Bad("no mailbox selected".into())
            }
            _ => Reply::Bad("command not support".into()),
        };
        match reply {
            Reply::Ok(text) => self.send(format!("{tag} OK {text}\r\n").as_bytes()).await,
            Reply::No(text) => self.send(format!("{tag} NO {text}\r\n").as_bytes()).await,
            Reply::Bad(text) => self.send(format!("{tag} BAD {text}\r\n").as_bytes()).await,
        }
    }

    /// Handles XOAUTH2 the way Gmail does, with a user's password serving
    /// as the access token. A refusal is sent as a challenge first, and the
    /// NO follows the client's empty reply.
    async fn authenticate(&mut self, args: &[Tok], r: &mut BufReader<OwnedReadHalf>) -> std::io::Result<Reply> {
        if !args.first().and_then(Tok::atom_upper).is_some_and(|m| m == "XOAUTH2") {
            return Ok(Reply::No("[CANNOT] Unsupported mechanism".into()));
        }
        let initial = match args.get(1).and_then(Tok::text) {
            Some(i) => i,
            None => {
                self.send(b"+ \r\n").await?;
                let mut line = Vec::new();
                r.read_until(b'\n', &mut line).await?;
                String::from_utf8_lossy(&line).trim().to_owned()
            }
        };
        let decoded = crate::b64_decode(&initial).unwrap_or_default();
        let decoded = String::from_utf8_lossy(&decoded);
        let mut fields = decoded.split('\x01');
        let user = fields.next().and_then(|f| f.strip_prefix("user=")).unwrap_or_default();
        let token = fields.next().and_then(|f| f.strip_prefix("auth=Bearer ")).unwrap_or_default();
        let ok = self.shared.world().users.iter().any(|(u, p)| u == user && p == token);
        if ok {
            self.authenticated = true;
            return Ok(Reply::Ok("Thats all she wrote!".into()));
        }
        // {"status":"400","schemes":"Bearer","scope":"https://mail.google.com/"}
        self.send(
            b"+ eyJzdGF0dXMiOiI0MDAiLCJzY2hlbWVzIjoiQmVhcmVyIiwic2NvcGUiOiJodHRwczovL21haWwuZ29vZ2xlLmNvbS8ifQ==\r\n",
        )
        .await?;
        let mut line = Vec::new();
        r.read_until(b'\n', &mut line).await?;
        Ok(Reply::No("[AUTHENTICATIONFAILED] Invalid credentials (Failure)".into()))
    }

    fn login(&mut self, args: &[Tok]) -> Reply {
        let (Some(user), Some(pass)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::text)) else {
            return Reply::Bad("LOGIN needs a user and a password".into());
        };
        let ok = self.shared.world().users.iter().any(|(u, p)| *u == user && *p == pass);
        if ok {
            self.authenticated = true;
            Reply::Ok("LOGIN completed".into())
        } else {
            Reply::No("LOGIN Login error user suspended or password error".into())
        }
    }

    async fn select(&mut self, base: &str, args: &[Tok]) -> std::io::Result<Reply> {
        let Some(name) = args.first().and_then(Tok::text) else { return Ok(Reply::Bad("missing mailbox".into())) };
        self.selected = None;
        let lines = {
            let world = self.shared.world();
            if world.personality.require_id_for_select && !self.id_sent {
                return Ok(Reply::No(format!("{base} Unsafe Login. Please contact kefu@188.com for help")));
            }
            let Some(mb) = world.mailbox(&name) else { return Ok(Reply::No(format!("{base} Mailbox does not exist"))) };
            let p = &world.personality;
            let mut lines = format!(
                "* {} EXISTS\r\n* 0 RECENT\r\n* OK [UIDVALIDITY {}] UIDs valid\r\n",
                mb.msgs.len(),
                mb.uidvalidity
            );
            if p.uidnext_in_select {
                lines.push_str(&format!("* OK [UIDNEXT {}] Predicted next UID\r\n", mb.uidnext));
            }
            lines.push_str(&format!("* FLAGS ({SYSTEM_FLAGS})\r\n"));
            if p.keywords {
                lines.push_str(&format!("* OK [PERMANENTFLAGS ({SYSTEM_FLAGS} \\*)] Flags permitted\r\n"));
            } else {
                lines.push_str(&format!("* OK [PERMANENTFLAGS ({SYSTEM_FLAGS})] Limited\r\n"));
            }
            self.selected = Some(Selected {
                name: mb.name.clone(),
                uidvalidity: mb.uidvalidity,
                read_only: base == "EXAMINE",
                known: mb.msgs.iter().map(|m| (m.uid, m.flags.clone())).collect(),
            });
            lines
        };
        self.send(lines.as_bytes()).await?;
        Ok(if base == "EXAMINE" {
            Reply::Ok("[READ-ONLY] Examine completed".into())
        } else {
            Reply::Ok("[READ-WRITE] Select completed".into())
        })
    }

    async fn list(&mut self, base: &str, args: &[Tok]) -> std::io::Result<Reply> {
        // LIST (SPECIAL-USE) "" "*" filters the mailboxes. LIST "" "*"
        // RETURN (...) only changes what is returned, which Coremail ignores.
        let mut args = args;
        let mut special_only = false;
        if let Some(Tok::List(opts)) = args.first() {
            special_only = opts.iter().any(|o| o.atom_upper().as_deref() == Some("SPECIAL-USE"));
            args = &args[1..];
        }
        let pattern = args.get(1).and_then(Tok::text).unwrap_or_default();
        let out = {
            let world = self.shared.world();
            let mut out = String::new();
            for mb in &world.mailboxes {
                if !(pattern == "*" || pattern == "%" || super::same_name(&mb.name, &pattern)) {
                    continue;
                }
                let mut attr = mb.special.clone();
                if base == "XLIST" {
                    if mb.name == "INBOX" {
                        attr = Some("\\Inbox".into());
                    } else if attr.as_deref() == Some("\\Junk") {
                        attr = Some("\\Spam".into());
                    }
                }
                if special_only && attr.is_none() {
                    continue;
                }
                out.push_str(&format!("* {base} ({}) \"/\" {}\r\n", attr.unwrap_or_default(), quote(&mb.name)));
            }
            out
        };
        self.send(out.as_bytes()).await?;
        Ok(Reply::Ok(format!("{base} Completed")))
    }

    async fn status(&mut self, args: &[Tok]) -> std::io::Result<Reply> {
        let (Some(name), Some(Tok::List(items))) = (args.first().and_then(Tok::text), args.get(1)) else {
            return Ok(Reply::Bad("STATUS needs a mailbox and items".into()));
        };
        let wanted: Vec<String> = items.iter().filter_map(Tok::atom_upper).collect();
        let line = {
            let world = self.shared.world();
            let Some(mb) = world.mailbox(&name) else { return Ok(Reply::No("STATUS Mailbox does not exist".into())) };
            let mut parts = Vec::new();
            // Coremail replies in a fixed order, regardless of the request.
            for item in ["MESSAGES", "RECENT", "UIDNEXT", "UIDVALIDITY", "UNSEEN"] {
                if !wanted.iter().any(|w| w == item) {
                    continue;
                }
                let value = match item {
                    "MESSAGES" => mb.msgs.len() as u32,
                    "RECENT" => 0,
                    "UIDNEXT" if world.personality.uidnext_in_status => mb.uidnext,
                    "UIDNEXT" => continue,
                    "UIDVALIDITY" => mb.uidvalidity,
                    _ => mb.unseen() as u32,
                };
                parts.push(format!("{item} {value}"));
            }
            format!("* STATUS {} ({})\r\n", quote(&mb.name), parts.join(" "))
        };
        self.send(line.as_bytes()).await?;
        Ok(Reply::Ok("STATUS completed".into()))
    }

    fn create(&mut self, args: &[Tok]) -> Reply {
        let Some(name) = args.first().and_then(Tok::text) else { return Reply::Bad("missing mailbox".into()) };
        let mut world = self.shared.world();
        if world.mailbox(&name).is_some() {
            return Reply::No("CREATE Mailbox already exists".into());
        }
        let validity = world.next_validity;
        world.next_validity += 1;
        let first = world.personality.first_uid;
        world.mailboxes.push(Mbox { name, special: None, uidvalidity: validity, uidnext: first, msgs: vec![] });
        Reply::Ok("CREATE completed".into())
    }

    fn delete(&mut self, args: &[Tok]) -> Reply {
        let Some(name) = args.first().and_then(Tok::text) else { return Reply::Bad("missing mailbox".into()) };
        let mut world = self.shared.world();
        let before = world.mailboxes.len();
        world.mailboxes.retain(|m| m.name != name);
        if world.mailboxes.len() == before {
            Reply::No("DELETE Mailbox does not exist".into())
        } else {
            Reply::Ok("DELETE completed".into())
        }
    }

    /// Handles RENAME, which also renames the mailboxes inside it (RFC 3501
    /// 6.3.5).
    fn rename(&mut self, args: &[Tok]) -> Reply {
        let (Some(from), Some(to)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::text)) else {
            return Reply::Bad("missing mailbox".into());
        };
        let mut world = self.shared.world();
        if world.mailbox(&from).is_none() {
            return Reply::No("RENAME Mailbox does not exist".into());
        }
        if world.mailbox(&to).is_some() {
            return Reply::No("RENAME Mailbox already exists".into());
        }
        let inside = format!("{from}/");
        for m in world.mailboxes.iter_mut() {
            if m.name == from {
                m.name = to.clone();
            } else if let Some(rest) = m.name.strip_prefix(&inside) {
                m.name = format!("{to}/{rest}");
            }
        }
        Reply::Ok("RENAME completed".into())
    }

    async fn append(&mut self, args: &[Tok]) -> std::io::Result<Reply> {
        let Some(name) = args.first().and_then(Tok::text) else { return Ok(Reply::Bad("missing mailbox".into())) };
        let mut flags: Vec<String> = vec![];
        let mut date = now();
        let mut message = None;
        for t in &args[1..] {
            match t {
                Tok::List(l) => flags = l.iter().filter_map(Tok::text).collect(),
                Tok::Str(s)
                    if message.is_none()
                        && parse::parse_internal_date(&String::from_utf8_lossy(s)).is_some()
                        && args.last() != Some(t) =>
                {
                    date = parse::parse_internal_date(&String::from_utf8_lossy(s)).unwrap_or(date);
                }
                Tok::Str(s) => message = Some(s.clone()),
                Tok::Atom(_) => {}
            }
        }
        let Some(message) = message else { return Ok(Reply::Bad("APPEND needs a message".into())) };
        let reply = {
            let mut world = self.shared.world();
            let flag_refs: Vec<&str> = flags.iter().map(String::as_str).collect();
            match world.add(&name, &message, &flag_refs, date) {
                Some(uid) => {
                    let mb = world.mailbox(&name).expect("just appended");
                    if world.personality.uidplus {
                        Reply::Ok(format!("[APPENDUID {} {uid}] APPEND completed", mb.uidvalidity))
                    } else {
                        Reply::Ok("APPEND completed".into())
                    }
                }
                None => Reply::No("[TRYCREATE] APPEND Mailbox does not exist".into()),
            }
        };
        self.shared.changed.notify_waiters();
        self.flush_updates().await?;
        Ok(reply)
    }

    async fn idle(&mut self, tag: &str, r: &mut BufReader<OwnedReadHalf>) -> std::io::Result<()> {
        self.send(b"+ idling\r\n").await?;
        let shared = self.shared.clone();
        loop {
            let notified = shared.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            self.flush_updates().await?;
            let mut line = Vec::new();
            tokio::select! {
                n = r.read_until(b'\n', &mut line) => {
                    if n? == 0 {
                        self.closing = true;
                        return Ok(());
                    }
                    if String::from_utf8_lossy(&line).trim().eq_ignore_ascii_case("DONE") {
                        return self.send(format!("{tag} OK IDLE terminated\r\n").as_bytes()).await;
                    }
                    return self.send(format!("{tag} BAD expected DONE\r\n").as_bytes()).await;
                }
                _ = &mut notified => {}
            }
        }
    }

    /// Sends the client the changes in the selected mailbox since its last
    /// update, as EXPUNGE, flag changes and EXISTS. A rebuilt or deleted
    /// mailbox ends the session.
    async fn flush_updates(&mut self) -> std::io::Result<()> {
        let Some(sel) = &mut self.selected else { return Ok(()) };
        let mut out = String::new();
        let gone = 'updates: {
            let world = self.shared.world();
            let current = world.mailbox(&sel.name).filter(|m| m.uidvalidity == sel.uidvalidity);
            let Some(mb) = current else { break 'updates true };
            let live: std::collections::HashMap<u32, &Msg> = mb.msgs.iter().map(|m| (m.uid, m)).collect();
            for seq in (0..sel.known.len()).rev() {
                if !live.contains_key(&sel.known[seq].0) {
                    out.push_str(&format!("* {} EXPUNGE\r\n", seq + 1));
                    sel.known.remove(seq);
                }
            }
            for (seq, (uid, flags)) in sel.known.iter_mut().enumerate() {
                let now_flags = &live[uid].flags;
                if now_flags != flags {
                    *flags = now_flags.clone();
                    out.push_str(&format!("* {} FETCH (UID {uid} FLAGS ({}))\r\n", seq + 1, join(now_flags)));
                }
            }
            let max_known = sel.known.last().map_or(0, |k| k.0);
            let fresh: Vec<&Msg> = mb.msgs.iter().filter(|m| m.uid > max_known).collect();
            if !fresh.is_empty() {
                sel.known.extend(fresh.iter().map(|m| (m.uid, m.flags.clone())));
                out.push_str(&format!("* {} EXISTS\r\n", sel.known.len()));
            }
            false
        };
        if gone {
            self.closing = true;
            return self.send(b"* BYE mailbox changed under you\r\n").await;
        }
        self.send(out.as_bytes()).await
    }

    /// Resolves a sequence or UID set against the messages the client knows.
    fn resolve(&self, uid: bool, set: &str) -> Option<Vec<usize>> {
        let sel = self.selected.as_ref()?;
        let max = if uid { sel.known.last().map_or(0, |k| k.0) } else { sel.known.len() as u32 };
        let ranges = parse::sequence_set(set, max)?;
        Some(
            sel.known
                .iter()
                .enumerate()
                .filter(|(i, (u, _))| parse::in_set(&ranges, if uid { *u } else { *i as u32 + 1 }))
                .map(|(i, _)| i)
                .collect(),
        )
    }

    async fn fetch(&mut self, uid: bool, args: &[Tok]) -> std::io::Result<Reply> {
        let Some(set) = args.first().and_then(Tok::text) else { return Ok(Reply::Bad("missing set".into())) };
        let items: Vec<String> = match args.get(1) {
            Some(Tok::List(l)) => l.iter().filter_map(Tok::text).collect(),
            Some(t) => match t.atom_upper().as_deref() {
                Some("ALL") => vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into(), "ENVELOPE".into()],
                Some("FAST") => vec!["FLAGS".into(), "INTERNALDATE".into(), "RFC822.SIZE".into()],
                _ => t.text().into_iter().collect(),
            },
            None => return Ok(Reply::Bad("missing items".into())),
        };
        let Some(positions) = self.resolve(uid, &set) else { return Ok(Reply::Bad("bad sequence set".into())) };
        let mut out: Vec<u8> = Vec::new();
        {
            let mut world = self.shared.world();
            let offset = world.personality.tz_offset_minutes;
            let sel = self.selected.as_mut().expect("selected");
            let read_only = sel.read_only;
            let Some(mb) = world.mailbox_mut(&sel.name) else { return Ok(Reply::No("mailbox is gone".into())) };
            for &pos in &positions {
                let known_uid = sel.known[pos].0;
                let Some(m) = mb.msgs.iter_mut().find(|m| m.uid == known_uid) else { continue };
                let mut parts: Vec<Vec<u8>> = Vec::new();
                let wants_uid = uid || items.iter().any(|i| i.eq_ignore_ascii_case("UID"));
                if wants_uid {
                    parts.push(format!("UID {}", m.uid).into_bytes());
                }
                let mut set_seen = false;
                for item in &items {
                    let upper = item.to_ascii_uppercase();
                    match upper.as_str() {
                        "UID" => {}
                        "FLAGS" => {}
                        "INTERNALDATE" => parts.push(
                            format!("INTERNALDATE \"{}\"", parse::format_internal_date(m.internal_date, offset))
                                .into_bytes(),
                        ),
                        "RFC822.SIZE" => parts.push(format!("RFC822.SIZE {}", m.raw.len()).into_bytes()),
                        "BODYSTRUCTURE" | "BODY" => {
                            parts.push(format!("{upper} {}", bodystructure(&m.raw)).into_bytes())
                        }
                        "ENVELOPE" => parts.push(b"ENVELOPE (NIL NIL NIL NIL NIL NIL NIL NIL NIL NIL)".to_vec()),
                        _ => match section(item, &m.raw) {
                            Some((name, bytes, peek)) => {
                                set_seen |= !peek;
                                let mut p = format!("{name} {{{}}}\r\n", bytes.len()).into_bytes();
                                p.extend_from_slice(&bytes);
                                parts.push(p);
                            }
                            None => return Ok(Reply::Bad(format!("unknown fetch item {item}"))),
                        },
                    }
                }
                if set_seen && !read_only && m.flags.insert("\\Seen".into()) {
                    sel.known[pos].1 = m.flags.clone();
                }
                if items.iter().any(|i| i.eq_ignore_ascii_case("FLAGS")) || set_seen {
                    // Put FLAGS after UID, as Coremail does.
                    let at = usize::from(wants_uid).min(parts.len());
                    parts.insert(at, format!("FLAGS ({})", join(&m.flags)).into_bytes());
                }
                out.extend_from_slice(format!("* {} FETCH (", pos + 1).as_bytes());
                for (i, p) in parts.iter().enumerate() {
                    if i > 0 {
                        out.push(b' ');
                    }
                    out.extend_from_slice(p);
                }
                out.extend_from_slice(b")\r\n");
            }
        }
        self.send(&out).await?;
        if uid {
            self.flush_updates().await?;
        }
        Ok(Reply::Ok("Fetch completed".into()))
    }

    async fn store(&mut self, uid: bool, args: &[Tok]) -> std::io::Result<Reply> {
        let (Some(set), Some(mode)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::atom_upper)) else {
            return Ok(Reply::Bad("STORE needs a set and flags".into()));
        };
        let flags: Vec<String> = match args.get(2) {
            Some(Tok::List(l)) => l.iter().filter_map(Tok::text).collect(),
            Some(t) => t.text().into_iter().collect(),
            None => vec![],
        };
        let silent = mode.ends_with(".SILENT");
        let mode = mode.trim_end_matches(".SILENT").to_owned();
        let Some(positions) = self.resolve(uid, &set) else { return Ok(Reply::Bad("bad sequence set".into())) };
        let mut out = String::new();
        {
            let mut world = self.shared.world();
            let keywords = world.personality.keywords;
            let flags: BTreeSet<String> =
                flags.iter().filter(|f| keywords || f.starts_with('\\')).map(|f| canonical_flag(f)).collect();
            let sel = self.selected.as_mut().expect("selected");
            if sel.read_only {
                return Ok(Reply::No("STORE mailbox is read-only".into()));
            }
            let Some(mb) = world.mailbox_mut(&sel.name) else { return Ok(Reply::No("mailbox is gone".into())) };
            let mut shared = Vec::new();
            for &pos in &positions {
                let known_uid = sel.known[pos].0;
                let Some(m) = mb.msgs.iter_mut().find(|m| m.uid == known_uid) else { continue };
                match mode.as_str() {
                    "+FLAGS" => m.flags.extend(flags.iter().cloned()),
                    "-FLAGS" => m.flags.retain(|f| !flags.contains(f)),
                    "FLAGS" => m.flags = flags.clone(),
                    _ => return Ok(Reply::Bad("bad STORE mode".into())),
                }
                sel.known[pos].1 = m.flags.clone();
                shared.push((m.gm_id, m.flags.clone()));
                if !silent {
                    let uid_part = if uid { format!(" UID {}", m.uid) } else { String::new() };
                    out.push_str(&format!("* {} FETCH (FLAGS ({}){uid_part})\r\n", pos + 1, join(&m.flags)));
                }
            }
            for (gm_id, flags) in shared {
                // \Deleted applies to this folder only. Expunging removes
                // the label, not the message.
                let mut flags = flags;
                flags.remove("\\Deleted");
                let here: BTreeSet<String> = flags.clone();
                for other in world.mailboxes.iter_mut().filter(|mb| mb.name != sel.name) {
                    for x in other.msgs.iter_mut().filter(|x| gm_id != 0 && x.gm_id == gm_id) {
                        let deleted = x.flags.contains("\\Deleted");
                        x.flags = here.clone();
                        if deleted {
                            x.flags.insert("\\Deleted".into());
                        }
                    }
                }
            }
        }
        self.shared.changed.notify_waiters();
        self.send(out.as_bytes()).await?;
        Ok(Reply::Ok("STORE completed".into()))
    }

    async fn search(&mut self, uid: bool, args: &[Tok]) -> std::io::Result<Reply> {
        let mut args = args;
        if args.first().and_then(Tok::atom_upper).as_deref() == Some("CHARSET") {
            args = args.get(2..).unwrap_or_default();
        }
        let line = {
            let world = self.shared.world();
            let sel = self.selected.as_ref().expect("selected");
            let Some(mb) = world.mailbox(&sel.name) else { return Ok(Reply::No("mailbox is gone".into())) };
            let max_uid = sel.known.last().map_or(0, |k| k.0);
            let mut hits = Vec::new();
            for (i, (u, _)) in sel.known.iter().enumerate() {
                let Some(m) = mb.msgs.iter().find(|m| m.uid == *u) else { continue };
                let ctx = MatchCtx { m, seq: i as u32 + 1, max_uid, max_seq: sel.known.len() as u32 };
                match matches_all(args, &ctx) {
                    Ok(true) => hits.push(if uid { *u } else { i as u32 + 1 }),
                    Ok(false) => {}
                    Err(e) => return Ok(Reply::Bad(e)),
                }
            }
            let nums: Vec<String> = hits.iter().map(u32::to_string).collect();
            if nums.is_empty() { "* SEARCH\r\n".to_owned() } else { format!("* SEARCH {}\r\n", nums.join(" ")) }
        };
        self.send(line.as_bytes()).await?;
        Ok(Reply::Ok("SEARCH completed".into()))
    }

    async fn copy(&mut self, uid: bool, args: &[Tok], is_move: bool) -> std::io::Result<Reply> {
        let (Some(set), Some(dest)) = (args.first().and_then(Tok::text), args.get(1).and_then(Tok::text)) else {
            return Ok(Reply::Bad("COPY needs a set and a mailbox".into()));
        };
        let Some(positions) = self.resolve(uid, &set) else { return Ok(Reply::Bad("bad sequence set".into())) };
        let verb = if is_move { "MOVE" } else { "COPY" };
        let (copyuid, expunged) = {
            let mut world = self.shared.world();
            let uidplus = world.personality.uidplus;
            let sel = self.selected.as_mut().expect("selected");
            if world.mailbox(&dest).is_none() {
                return Ok(Reply::No(format!("[TRYCREATE] {verb} Mailbox does not exist")));
            }
            let src = world.mailbox(&sel.name).expect("selected exists").clone();
            let gmail = world.personality.gmail;
            let mut pairs = Vec::new();
            for &pos in &positions {
                let known_uid = sel.known[pos].0;
                let Some(m) = src.msgs.iter().find(|m| m.uid == known_uid) else { continue };
                let new_uid = if gmail {
                    world.gmail_copy(m, &dest).expect("dest exists")
                } else {
                    let flags: Vec<&str> = m.flags.iter().map(String::as_str).collect();
                    world.add(&dest, &m.raw, &flags, m.internal_date).expect("dest exists")
                };
                pairs.push((m.uid, new_uid));
            }
            // On Gmail, a move out of All Mail only adds the label, and the
            // message stays in All Mail. A move to Trash or Spam has already
            // taken it out.
            let keeps_source = gmail && src.special.as_deref() == Some("\\All");
            let dest_validity = world.mailbox(&dest).expect("dest exists").uidvalidity;
            let copyuid = (uidplus && !pairs.is_empty()).then(|| {
                let src: Vec<u32> = pairs.iter().map(|p| p.0).collect();
                let dst: Vec<u32> = pairs.iter().map(|p| p.1).collect();
                format!("[COPYUID {dest_validity} {} {}]", parse::format_set(&src), parse::format_set(&dst))
            });
            let mut expunged = Vec::new();
            let still_there: BTreeSet<u32> =
                world.mailbox(&sel.name).map(|m| m.msgs.iter().map(|m| m.uid).collect()).unwrap_or_default();
            let gone_anyway = |u: &u32| !still_there.contains(u);
            if is_move && keeps_source {
                let left: BTreeSet<u32> = pairs.iter().map(|p| p.0).filter(gone_anyway).collect();
                for seq in (0..sel.known.len()).rev() {
                    if left.contains(&sel.known[seq].0) {
                        expunged.push(seq + 1);
                        sel.known.remove(seq);
                    }
                }
            } else if is_move {
                let moved: BTreeSet<u32> = pairs.iter().map(|p| p.0).collect();
                world.mailbox_mut(&sel.name).expect("selected exists").msgs.retain(|m| !moved.contains(&m.uid));
                for seq in (0..sel.known.len()).rev() {
                    if moved.contains(&sel.known[seq].0) {
                        expunged.push(seq + 1);
                        sel.known.remove(seq);
                    }
                }
            }
            (copyuid, expunged)
        };
        self.shared.changed.notify_waiters();
        if is_move {
            let mut out = String::new();
            if let Some(c) = &copyuid {
                out.push_str(&format!("* OK {c} Moved\r\n"));
            }
            for seq in expunged {
                out.push_str(&format!("* {seq} EXPUNGE\r\n"));
            }
            self.send(out.as_bytes()).await?;
            return Ok(Reply::Ok("MOVE completed".into()));
        }
        Ok(Reply::Ok(match copyuid {
            Some(c) => format!("{c} COPY completed"),
            None => "COPY completed".into(),
        }))
    }

    /// Removes `\Deleted` messages, either all of them or only those in
    /// `uid_set`.
    async fn expunge(&mut self, uid_set: Option<&str>, report: bool) -> std::io::Result<()> {
        let mut out = String::new();
        {
            let mut world = self.shared.world();
            let Some(sel) = self.selected.as_mut() else { return Ok(()) };
            if sel.read_only {
                return Ok(());
            }
            let max = sel.known.last().map_or(0, |k| k.0);
            let ranges = uid_set.and_then(|s| parse::sequence_set(s, max));
            let gmail = world.personality.gmail;
            let Some(mb) = world.mailbox_mut(&sel.name) else { return Ok(()) };
            let mut doomed: BTreeSet<u32> = mb
                .msgs
                .iter()
                .filter(|m| m.flags.contains("\\Deleted"))
                .filter(|m| ranges.as_ref().is_none_or(|r| parse::in_set(r, m.uid)))
                .map(|m| m.uid)
                .collect();
            if gmail && mb.special.as_deref() == Some("\\All") {
                // By default, Gmail archives a message expunged from the last
                // folder that shows it instead of deleting it.
                for m in mb.msgs.iter_mut().filter(|m| doomed.contains(&m.uid)) {
                    m.flags.remove("\\Deleted");
                }
                doomed.clear();
            }
            mb.msgs.retain(|m| !doomed.contains(&m.uid));
            for seq in (0..sel.known.len()).rev() {
                if doomed.contains(&sel.known[seq].0) {
                    out.push_str(&format!("* {} EXPUNGE\r\n", seq + 1));
                    sel.known.remove(seq);
                }
            }
        }
        self.shared.changed.notify_waiters();
        if report {
            self.send(out.as_bytes()).await?;
            self.flush_updates().await?;
        }
        Ok(())
    }
}

fn join(flags: &BTreeSet<String>) -> String {
    flags.iter().cloned().collect::<Vec<_>>().join(" ")
}

fn header_end(raw: &[u8]) -> usize {
    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        return i + 4;
    }
    raw.windows(2).position(|w| w == b"\n\n").map_or(raw.len(), |i| i + 2)
}

/// Resolves `BODY[...]`, `BODY.PEEK[...]` and the RFC822 forms. Returns the
/// name to echo, the bytes, and whether `\Seen` is left unchanged.
fn section(item: &str, raw: &[u8]) -> Option<(String, Vec<u8>, bool)> {
    let upper = item.to_ascii_uppercase();
    let (name, spec, peek) = match upper.as_str() {
        "RFC822" => return Some(("RFC822".into(), raw.to_vec(), false)),
        "RFC822.HEADER" => return Some(("RFC822.HEADER".into(), raw[..header_end(raw)].to_vec(), true)),
        "RFC822.TEXT" => return Some(("RFC822.TEXT".into(), raw[header_end(raw)..].to_vec(), false)),
        _ => {
            let (prefix, peek) = if let Some(rest) = upper.strip_prefix("BODY.PEEK[") {
                (rest, true)
            } else {
                (upper.strip_prefix("BODY[")?, false)
            };
            let close = prefix.find(']')?;
            (
                format!("BODY[{}]", &item[item.find('[')? + 1..item.find('[')? + 1 + close]),
                prefix[..close].to_owned(),
                peek,
            )
        }
    };
    let end = header_end(raw);
    let bytes = match spec.as_str() {
        "" => raw.to_vec(),
        "HEADER" => raw[..end].to_vec(),
        "TEXT" => raw[end..].to_vec(),
        s if s.starts_with("HEADER.FIELDS") => {
            let not = s.starts_with("HEADER.FIELDS.NOT");
            let inner = s.split_once('(')?.1.trim_end_matches(')');
            let names: Vec<&str> = inner.split_whitespace().collect();
            let mut out = Vec::new();
            let header = &raw[..end];
            let mut keep = false;
            for line in header.split_inclusive(|&b| b == b'\n') {
                if line.first().is_some_and(|b| *b == b' ' || *b == b'\t') {
                    if keep {
                        out.extend_from_slice(line);
                    }
                    continue;
                }
                let field = String::from_utf8_lossy(line.split(|&b| b == b':').next().unwrap_or_default())
                    .trim()
                    .to_ascii_uppercase();
                keep = !field.is_empty() && (names.iter().any(|n| *n == field) != not);
                if keep {
                    out.extend_from_slice(line);
                }
            }
            out.extend_from_slice(b"\r\n");
            out
        }
        _ => return None,
    };
    Some((name, bytes, peek))
}

struct MatchCtx<'a> {
    m: &'a Msg,
    seq: u32,
    max_uid: u32,
    max_seq: u32,
}

fn matches_all(keys: &[Tok], ctx: &MatchCtx<'_>) -> Result<bool, String> {
    let mut i = 0;
    let mut all = true;
    while i < keys.len() {
        let (hit, used) = matches_one(&keys[i..], ctx)?;
        all &= hit;
        i += used;
    }
    Ok(all)
}

/// Matches the search key at the start of `keys`. Returns whether it
/// matched and how many tokens it consumed.
fn matches_one(keys: &[Tok], ctx: &MatchCtx<'_>) -> Result<(bool, usize), String> {
    let m = ctx.m;
    let arg = |n: usize| keys.get(n).and_then(Tok::text).ok_or_else(|| "search key needs an argument".to_owned());
    if let Tok::List(inner) = &keys[0] {
        return Ok((matches_all(inner, ctx)?, 1));
    }
    let key = keys[0].text().unwrap_or_default();
    let upper = key.to_ascii_uppercase();
    let flag = |f: &str| m.flags.contains(f);
    let header = |name: &str| header_text(&m.raw, name);
    Ok(match upper.as_str() {
        "ALL" => (true, 1),
        "SEEN" => (flag("\\Seen"), 1),
        "UNSEEN" => (!flag("\\Seen"), 1),
        "FLAGGED" => (flag("\\Flagged"), 1),
        "UNFLAGGED" => (!flag("\\Flagged"), 1),
        "DELETED" => (flag("\\Deleted"), 1),
        "UNDELETED" => (!flag("\\Deleted"), 1),
        "ANSWERED" => (flag("\\Answered"), 1),
        "DRAFT" => (flag("\\Draft"), 1),
        "UID" => {
            let set = parse::sequence_set(&arg(1)?, ctx.max_uid).ok_or("bad UID set")?;
            (parse::in_set(&set, m.uid), 2)
        }
        "SINCE" | "BEFORE" | "ON" => {
            let day = parse::parse_search_date(&arg(1)?).ok_or("bad date")?;
            let d = m.internal_date;
            let hit = match upper.as_str() {
                "SINCE" => d >= day,
                "BEFORE" => d < day,
                _ => (day..day + 86_400).contains(&d),
            };
            (hit, 2)
        }
        "FROM" | "TO" | "CC" | "SUBJECT" => (contains(&header(&upper), &arg(1)?), 2),
        "HEADER" => (contains(&header(&arg(1)?.to_ascii_uppercase()), &arg(2)?), 3),
        "TEXT" | "BODY" => (contains(&String::from_utf8_lossy(&m.raw), &arg(1)?), 2),
        "NOT" => {
            let (hit, used) = matches_one(&keys[1..], ctx)?;
            (!hit, used + 1)
        }
        "OR" => {
            let (a, used_a) = matches_one(&keys[1..], ctx)?;
            let (b, used_b) = matches_one(&keys[1 + used_a..], ctx)?;
            (a || b, 1 + used_a + used_b)
        }
        _ if upper.chars().next().is_some_and(|c| c.is_ascii_digit() || c == '*') => {
            let set = parse::sequence_set(&key, ctx.max_seq).ok_or("bad sequence set")?;
            (parse::in_set(&set, ctx.seq), 1)
        }
        _ => return Err(format!("unsupported search key {key}")),
    })
}

fn contains(hay: &str, needle: &str) -> bool {
    hay.to_lowercase().contains(&needle.to_lowercase())
}

/// Returns the decoded text of a header, for SEARCH.
fn header_text(raw: &[u8], name: &str) -> String {
    let Some(message) = MessageParser::default().parse_headers(raw) else { return String::new() };
    match name {
        "SUBJECT" => message.subject().unwrap_or_default().to_owned(),
        "FROM" | "TO" | "CC" => {
            let addr = match name {
                "FROM" => message.from(),
                "TO" => message.to(),
                _ => message.cc(),
            };
            addr.map(|a| {
                a.iter()
                    .map(|x| format!("{} <{}>", x.name().unwrap_or_default(), x.address().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
        }
        _ => message.header_raw(name).unwrap_or_default().to_owned(),
    }
}
