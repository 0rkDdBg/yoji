//! Mail host for running the real yoji app end to end. It provides:
//!
//! - Three accounts, each a fakeimap IMAP server and a fake SMTP server
//!   behind implicit TLS on fixed ports. Mail sent to one of the three is
//!   delivered to its inbox.
//! - A CardDAV/CalDAV server for alice on plain HTTP.
//! - An HTTP API on 127.0.0.1:18791 that controls and inspects all of them.
//!
//! ```text
//! cargo run --release -p fakeimap --example mailhost -- --cert cert.pem --key key.pem
//! ```
//!
//! Any certificate works, since yoji accepts a self-signed one on a loopback
//! host. Each account's user name is its address and the password is
//! `yoji-e2e`, over implicit TLS only.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fakeimap::smtp::{Delivery, FakeSmtp};
use fakeimap::{FakeImap, Personality, coremail, gmail};
use mail_parser::{Address, DateTime, MessageParser};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

const PASSWORD: &str = "yoji-e2e";
const DOMAIN: &str = "yoji.test";
const CONTROL_PORT: u16 = 18791;
const DAV_PORT: u16 = 18792;
/// Only user of the DAV server.
const DAV_USER: &str = "alice@yoji.test";
const BOOK: &str = "/dav/ab/main/";
const CALENDAR: &str = "/dav/cal/home/";
/// IMAP login of the host itself. The fakes have no API to list folders or
/// to add a second label to a Gmail message, so the host does this over
/// IMAP. `/log` omits its commands.
const PROBE_USER: &str = "e2e-control";
const PROBE_PASSWORD: &str = "e2e-control";

/// Accounts as (name, personality, IMAP port, SMTP port).
const ACCOUNTS: [(&str, &str, u16, u16); 3] =
    [("alice", "dovecot", 19931, 19651), ("bob", "gmail", 19932, 19652), ("carol", "coremail", 19933, 19653)];

const ENDPOINTS: &[&str] = &[
    "/health",
    "/accounts",
    "/mailboxes",
    "/messages",
    "/raw",
    "/deliver",
    "/flags",
    "/expunge",
    "/mailbox",
    "/deliveries",
    "/delivery",
    "/log",
    "/smtp-log",
    "/fail",
    "/smtp-fail",
    "/disconnect",
    "/dav/cards",
    "/dav/events",
    "/dav/card",
    "/dav/event",
];

struct Account {
    name: &'static str,
    address: String,
    personality: &'static str,
    imap_port: u16,
    smtp_port: u16,
    imap: FakeImap,
    smtp: FakeSmtp,
    /// Mailbox where the SMTP server files sent messages, as the real server
    /// does.
    sent_copy: Option<&'static str>,
    /// Signal that drops the account's IMAP connections at the TLS front
    /// end. fakeimap's own `disconnect_all` does not reach a session in IDLE.
    imap_kill: watch::Sender<u64>,
}

/// Message received by an SMTP server, with the inboxes it was delivered to.
struct Routed {
    n: usize,
    account: &'static str,
    delivery: Delivery,
    routed_to: Vec<&'static str>,
}

struct Host {
    accounts: Vec<Account>,
    routed: Mutex<Vec<Routed>>,
    dav: Mutex<Dav>,
    dav_port: u16,
    started: Instant,
}

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("mailhost: {e}");
        std::process::exit(1);
    }
}

struct Args {
    cert: PathBuf,
    key: PathBuf,
    seed: Option<PathBuf>,
    /// Offset added to every port, so that a second host can run beside the
    /// first.
    port_offset: u16,
}

fn args() -> Result<Args, String> {
    let usage = "usage: mailhost --cert CERT.pem --key KEY.pem [--seed DIR] [--port-offset N]";
    let (mut cert, mut key, mut seed, mut offset) = (None, None, None, None);
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--cert" => &mut cert,
            "--key" => &mut key,
            "--seed" => &mut seed,
            "--port-offset" => &mut offset,
            _ => return Err(format!("unknown argument {a}\n{usage}")),
        };
        *slot = Some(PathBuf::from(it.next().ok_or(usage)?));
    }
    let port_offset = match offset {
        Some(n) => {
            n.to_str().and_then(|n| n.parse().ok()).filter(|&n| n <= 40_000).ok_or("--port-offset: 0 to 40000")?
        }
        None => 0,
    };
    Ok(Args { cert: cert.ok_or(usage)?, key: key.ok_or(usage)?, seed, port_offset })
}

async fn run() -> Result<(), String> {
    let args = args()?;
    let acceptor = tls(&args.cert, &args.key)?;
    let off = args.port_offset;
    let mut accounts = Vec::new();
    for (name, personality, imap_port, smtp_port) in ACCOUNTS {
        let (imap_port, smtp_port) = (imap_port + off, smtp_port + off);
        let address = format!("{name}@{DOMAIN}");
        // Gmail and 163 file sent mail themselves. A plain Dovecot behind an
        // SMTP server does not.
        let (p, sent_copy) = match personality {
            "dovecot" => (Personality::dovecot(), None),
            "gmail" => (Personality::gmail(), Some(gmail::SENT)),
            _ => (Personality::coremail(), Some(coremail::SENT)),
        };
        let imap = FakeImap::start(p).await.map_err(|e| format!("{name} IMAP: {e}"))?;
        imap.add_user(&address, PASSWORD);
        imap.add_user(PROBE_USER, PROBE_PASSWORD);
        let smtp = FakeSmtp::start(&address, PASSWORD).await.map_err(|e| format!("{name} SMTP: {e}"))?;
        if let Some(mailbox) = sent_copy {
            smtp.save_to(&imap, mailbox);
        }
        let imap_kill = watch::channel(0).0;
        accounts.push(Account { name, address, personality, imap_port, smtp_port, imap, smtp, sent_copy, imap_kill });
    }
    let host = Arc::new(Host {
        accounts,
        routed: Mutex::new(Vec::new()),
        dav: Mutex::new(Dav::default()),
        dav_port: DAV_PORT + off,
        started: Instant::now(),
    });
    if let Some(dir) = &args.seed {
        seed(&host, dir).await?;
        seed_dav(&host, &dir.join("dav"))?;
    }
    // Bind every port before printing any address, so that a port in use
    // stops startup immediately.
    let mut fronts = Vec::new();
    for a in &host.accounts {
        let imap = ("imap", a.imap_port, a.imap.addr(), Some(a.imap_kill.subscribe()));
        for (kind, port, backend, kill) in [imap, ("smtp", a.smtp_port, a.smtp.addr(), None)] {
            let listener = bind(port).await?;
            let line = format!("{:<16} {kind} 127.0.0.1:{port} tls ({})", a.address, a.personality);
            fronts.push((listener, line, format!("{} {kind}", a.name), backend, kill));
        }
    }
    let dav = bind(host.dav_port).await?;
    let control = bind(CONTROL_PORT + off).await?;
    for (listener, line, label, backend, kill) in fronts {
        println!("{line}");
        tokio::spawn(front(listener, acceptor.clone(), backend, label, kill));
    }
    println!("{DAV_USER:<16} dav  http://127.0.0.1:{}/ (CardDAV, CalDAV)", host.dav_port);
    println!("control          http://127.0.0.1:{}", CONTROL_PORT + off);
    tokio::spawn(route(host.clone()));
    tokio::spawn(serve_dav(dav, host.clone()));
    serve(control, host).await;
    Ok(())
}

async fn bind(port: u16) -> Result<TcpListener, String> {
    TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| format!("port {port}: {e}"))
}

fn tls(cert: &Path, key: &Path) -> Result<TlsAcceptor, String> {
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&read(cert)?)
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{}: {e:?}", cert.display()))?;
    if certs.is_empty() {
        return Err(format!("{}: no certificate in it", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_slice(&read(key)?).map_err(|e| format!("{}: {e:?}", key.display()))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("certificate and key: {e}"))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Accepts TLS on the fixed port and pipes it to the fake's own plain port.
/// A change on `kill` drops every connection open at that moment.
async fn front(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    backend: SocketAddr,
    label: String,
    kill: Option<watch::Receiver<u64>>,
) {
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{label}: accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let (acceptor, label, mut kill) = (acceptor.clone(), label.clone(), kill.clone());
        // Only a disconnect requested after this connection counts.
        if let Some(k) = kill.as_mut() {
            k.borrow_and_update();
        }
        let killed = async move {
            if let Some(k) = kill.as_mut()
                && k.changed().await.is_ok()
            {
                return;
            }
            std::future::pending::<()>().await
        };
        tokio::spawn(async move {
            let mut tls = match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await {
                Ok(Ok(t)) => t,
                Ok(Err(e)) => return eprintln!("{label}: TLS with {peer} failed: {e}"),
                Err(_) => return eprintln!("{label}: TLS with {peer} timed out"),
            };
            let mut plain = match TcpStream::connect(backend).await {
                Ok(s) => s,
                Err(e) => return eprintln!("{label}: the fake at {backend}: {e}"),
            };
            eprintln!("{label}: {peer} connected");
            tokio::select! {
                r = tokio::io::copy_bidirectional(&mut tls, &mut plain) => match r {
                    Ok((up, down)) => eprintln!("{label}: {peer} closed ({up} bytes in, {down} out)"),
                    Err(e) => eprintln!("{label}: {peer} closed: {e}"),
                },
                _ = killed => eprintln!("{label}: {peer} dropped (/disconnect)"),
            }
        });
    }
}

/// Delivers each message received by the SMTP servers to the inboxes of the
/// accounts it is addressed to, once per account.
async fn route(host: Arc<Host>) {
    let mut taken = vec![0; host.accounts.len()];
    loop {
        tokio::time::sleep(Duration::from_millis(200)).await;
        for (i, a) in host.accounts.iter().enumerate() {
            for d in a.smtp.deliveries().into_iter().skip(taken[i]) {
                taken[i] += 1;
                host.route(a, d);
            }
        }
    }
}

impl Host {
    fn routed(&self) -> MutexGuard<'_, Vec<Routed>> {
        self.routed.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn route(&self, from: &Account, delivery: Delivery) {
        let mut routed_to = Vec::new();
        for rcpt in &delivery.to {
            let Some(to) = self.accounts.iter().find(|a| a.address.eq_ignore_ascii_case(rcpt)) else { continue };
            if routed_to.contains(&to.name) {
                continue;
            }
            let received = format!(
                "Received: from [127.0.0.1] by mailhost.{DOMAIN} with ESMTPSA\r\n\tfor <{}>; {}\r\n",
                to.address,
                DateTime::from_timestamp(now()).to_rfc822()
            );
            let mut raw = received.into_bytes();
            raw.extend_from_slice(&delivery.data);
            to.imap.deliver("INBOX", &raw, &[]);
            routed_to.push(to.name);
        }
        let mut routed = self.routed();
        let n = routed.len() + 1;
        eprintln!(
            "{} smtp: #{n} from {} to {} -> {}",
            from.name,
            delivery.from,
            delivery.to.join(", "),
            if routed_to.is_empty() { "nowhere (recorded only)".to_owned() } else { routed_to.join(", ") }
        );
        routed.push(Routed { n, account: from.name, delivery, routed_to });
    }
}

// ---------------------------------------------------------------------------
// Control API

struct Request {
    method: String,
    path: String,
    target: String,
    /// Query parameters and JSON body fields. Body fields take precedence.
    params: Map<String, Value>,
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

fn reply(value: Value) -> Response {
    let mut body = serde_json::to_vec_pretty(&value).unwrap_or_default();
    body.push(b'\n');
    Response { status: 200, content_type: "application/json", body }
}

fn error(status: u16, message: impl Into<String>) -> Response {
    Response { status, ..reply(json!({ "error": message.into() })) }
}

fn rfc822(raw: Vec<u8>) -> Response {
    Response { status: 200, content_type: "message/rfc822", body: raw }
}

type Answer = Result<Response, Response>;

async fn serve(listener: TcpListener, host: Arc<Host>) {
    loop {
        let mut stream = match listener.accept().await {
            Ok((s, _)) => s,
            Err(e) => {
                eprintln!("control: accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let host = host.clone();
        tokio::spawn(async move {
            let response = match read_http(&mut stream).await.and_then(control_request) {
                Ok(req) => {
                    let r = host.handle(&req).await;
                    eprintln!("control: {} {} -> {}", req.method, req.target, r.status);
                    r
                }
                Err(e) => error(400, e),
            };
            let kind = [("Content-Type", response.content_type.to_owned())];
            write_http(&mut stream, response.status, &kind, &response.body).await;
        });
    }
}

/// HTTP/1.1 request, read in full.
struct Http {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Http {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

async fn write_http(stream: &mut TcpStream, status: u16, headers: &[(&str, String)], body: &[u8]) {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        207 => "Multi-Status",
        301 => "Moved Permanently",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        412 => "Precondition Failed",
        _ => "Error",
    };
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.shutdown().await;
}

async fn read_http(stream: &mut TcpStream) -> Result<Http, String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let head_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        if buf.len() > 64 * 1024 {
            return Err("headers too long".into());
        }
        let n = read(stream, &mut chunk).await?;
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (first.next().unwrap_or_default().to_owned(), first.next().unwrap_or_default().to_owned());
    let headers: Vec<(String, String)> =
        lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
    let mut req = Http { method, target, headers, body: Vec::new() };
    let length: usize = match req.header("content-length") {
        Some(v) => v.parse().map_err(|_| "bad Content-Length")?,
        None => 0,
    };
    if length > 256 << 20 {
        return Err("body too big".into());
    }
    let mut body = buf[head_end + 4..].to_vec();
    if req.header("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) && body.len() < length {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.map_err(|e| e.to_string())?;
    }
    while body.len() < length {
        let n = read(stream, &mut chunk).await?;
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    req.body = body;
    Ok(req)
}

fn control_request(h: Http) -> Result<Request, String> {
    let (path, query) = h.target.split_once('?').unwrap_or((h.target.as_str(), ""));
    let mut params = Map::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        params.insert(percent_decode(k), Value::String(percent_decode(v)));
    }
    if !h.body.iter().all(u8::is_ascii_whitespace) {
        match serde_json::from_slice(&h.body) {
            Ok(Value::Object(fields)) => params.extend(fields),
            _ => return Err("the body is not a JSON object".into()),
        }
    }
    Ok(Request { method: h.method.clone(), path: path.to_owned(), target: h.target.clone(), params })
}

async fn read(stream: &mut TcpStream, chunk: &mut [u8]) -> Result<usize, String> {
    match tokio::time::timeout(Duration::from_secs(10), stream.read(chunk)).await {
        Ok(Ok(0)) => Err("the request ended early".into()),
        Ok(Ok(n)) => Ok(n),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("the request took too long".into()),
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
        match (b[i], hex) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn text(p: &Map<String, Value>, key: &str) -> Result<String, Response> {
    match p.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(Value::Number(n)) => Ok(n.to_string()),
        _ => Err(error(400, format!("missing {key}"))),
    }
}

fn number(p: &Map<String, Value>, key: &str) -> Result<i64, Response> {
    match p.get(key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(|| error(400, format!("missing or bad {key}")))
}

/// Parses flags given as `["\\Seen", "\\Flagged"]` or `"\\Seen \\Flagged"`.
fn flag_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        Some(Value::String(s)) => s.split_whitespace().map(str::to_owned).collect(),
        _ => vec![],
    }
}

/// Parses Unix seconds, or a date in the format of a Date header.
fn date_of(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok().or_else(|| DateTime::parse_rfc822(s).map(|d| d.to_timestamp())),
        _ => None,
    }
}

impl Host {
    async fn handle(&self, req: &Request) -> Response {
        let p = &req.params;
        let answer = match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/health") => Ok(self.health()),
            ("GET", "/accounts") => Ok(self.accounts()),
            ("GET", "/mailboxes") => self.mailboxes(p).await,
            ("GET", "/messages") => self.messages(p).await,
            ("GET", "/raw") => self.raw(p).await,
            ("POST", "/deliver") => self.deliver(p).await,
            ("POST", "/flags") => self.flags(p).await,
            ("POST", "/expunge") => self.expunge(p).await,
            ("POST", "/mailbox") => self.create(p).await,
            ("DELETE", "/mailbox") => self.delete(p).await,
            ("GET", "/deliveries") => Ok(self.deliveries()),
            ("GET", "/delivery") => self.delivery(p),
            ("GET", "/log") => self.log(p, false),
            ("GET", "/smtp-log") => self.log(p, true),
            ("POST", "/fail") => self.fail(p),
            ("POST", "/smtp-fail") => self.smtp_fail(p),
            ("POST", "/disconnect") => self.disconnect(p),
            ("GET", "/dav/cards") => Ok(self.dav_items(BOOK)),
            ("GET", "/dav/events") => Ok(self.dav_items("/dav/cal/")),
            ("POST", "/dav/card") => self.dav_put(p, BOOK),
            ("DELETE", "/dav/card") => self.dav_delete(p, BOOK),
            ("POST", "/dav/event") => self.dav_put(p, CALENDAR),
            ("DELETE", "/dav/event") => self.dav_delete(p, CALENDAR),
            (m, path) if ENDPOINTS.contains(&path) => Err(error(405, format!("{m} {path} is not a thing"))),
            (_, path) => Err(error(404, format!("no endpoint {path}"))),
        };
        answer.unwrap_or_else(|e| e)
    }

    fn account(&self, p: &Map<String, Value>) -> Result<&Account, Response> {
        let name = text(p, "account")?;
        self.accounts
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case(&name) || a.address.eq_ignore_ascii_case(&name))
            .ok_or_else(|| error(404, format!("no account {name}")))
    }

    /// Returns the wire name of the mailbox that `name` refers to. `name`
    /// may be the wire name or the readable one.
    async fn mailbox(&self, a: &Account, name: &str) -> Result<String, Response> {
        let all = folders(a).await.map_err(|e| error(500, e))?;
        let wire = to_wire(name);
        all.into_iter()
            .map(|f| f.name)
            .find(|n| same_mailbox(n, name) || same_mailbox(n, &wire))
            .ok_or_else(|| error(404, format!("{} has no mailbox {name}", a.name)))
    }

    fn health(&self) -> Response {
        reply(json!({
            "ok": true,
            "uptime_secs": self.started.elapsed().as_secs(),
            "accounts": self.accounts.iter().map(|a| a.address.clone()).collect::<Vec<_>>(),
            "deliveries": self.routed().len(),
            "dav": format!("http://127.0.0.1:{}/", self.dav_port),
        }))
    }

    fn accounts(&self) -> Response {
        reply(Value::Array(
            self.accounts
                .iter()
                .map(|a| {
                    json!({
                        "name": a.name,
                        "address": a.address,
                        "user": a.address,
                        "password": PASSWORD,
                        "personality": a.personality,
                        "imap": { "host": "127.0.0.1", "port": a.imap_port, "security": "tls" },
                        "smtp": { "host": "127.0.0.1", "port": a.smtp_port, "security": "tls" },
                        "server_keeps_sent": a.sent_copy.is_some(),
                        "sent_folder": a.sent_copy,
                        "dav": (a.address == DAV_USER).then(|| json!({
                            "url": format!("http://127.0.0.1:{}/", self.dav_port),
                            "user": DAV_USER,
                            "password": PASSWORD,
                        })),
                    })
                })
                .collect(),
        ))
    }

    async fn mailboxes(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let all = folders(a).await.map_err(|e| error(500, e))?;
        let list = all
            .into_iter()
            .map(|f| {
                let msgs = a.imap.messages(&f.name);
                let unseen = msgs.iter().filter(|m| !m.1.iter().any(|x| x == "\\Seen")).count();
                json!({
                    "name": f.name,
                    "display": mutf7_decode(&f.name),
                    "attributes": f.attrs,
                    "messages": msgs.len(),
                    "unseen": unseen,
                    "uidvalidity": a.imap.uidvalidity(&f.name),
                })
            })
            .collect();
        Ok(reply(Value::Array(list)))
    }

    async fn messages(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let mb = self.mailbox(a, &text(p, "mailbox")?).await?;
        let list = a
            .imap
            .messages(&mb)
            .into_iter()
            .map(|(uid, flags)| {
                let mut v = summary(&a.imap.raw(&mb, uid).unwrap_or_default());
                v["uid"] = uid.into();
                v["flags"] = flags.into();
                v
            })
            .collect();
        Ok(reply(Value::Array(list)))
    }

    async fn raw(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let mb = self.mailbox(a, &text(p, "mailbox")?).await?;
        let uid = number(p, "uid")? as u32;
        a.imap.raw(&mb, uid).map(rfc822).ok_or_else(|| error(404, format!("no UID {uid} in {mb}")))
    }

    async fn deliver(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let mb = self.mailbox(a, &text(p, "mailbox")?).await?;
        let raw = match (p.get("raw"), p.get("raw_b64")) {
            (Some(Value::String(s)), _) => s.as_bytes().to_vec(),
            (_, Some(Value::String(s))) => b64_decode(s, B64).ok_or_else(|| error(400, "raw_b64 is not base64"))?,
            _ => return Err(error(400, "missing raw or raw_b64")),
        };
        let date = match p.get("date") {
            None | Some(Value::Null) => now(),
            Some(v) => date_of(v).ok_or_else(|| error(400, "date: unix seconds or an RFC 2822 date"))?,
        };
        let flags = flag_list(p.get("flags"));
        let flags: Vec<&str> = flags.iter().map(String::as_str).collect();
        let uid = a.imap.deliver_at(&mb, &crlf(raw), &flags, date);
        Ok(reply(json!({ "uid": uid, "mailbox": mb })))
    }

    async fn flags(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let mb = self.mailbox(a, &text(p, "mailbox")?).await?;
        let uid = number(p, "uid")? as u32;
        if !a.imap.messages(&mb).iter().any(|m| m.0 == uid) {
            return Err(error(404, format!("no UID {uid} in {mb}")));
        }
        let flags = flag_list(p.get("flags"));
        a.imap.set_flags(&mb, uid, &flags.iter().map(String::as_str).collect::<Vec<_>>());
        let now: Vec<String> = a.imap.messages(&mb).into_iter().find(|m| m.0 == uid).map(|m| m.1).unwrap_or_default();
        Ok(reply(json!({ "uid": uid, "flags": now })))
    }

    async fn expunge(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let mb = self.mailbox(a, &text(p, "mailbox")?).await?;
        let uid = number(p, "uid")? as u32;
        if !a.imap.messages(&mb).iter().any(|m| m.0 == uid) {
            return Err(error(404, format!("no UID {uid} in {mb}")));
        }
        a.imap.expunge(&mb, uid);
        Ok(reply(json!({ "expunged": uid })))
    }

    async fn create(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let name = text(p, "name")?;
        if self.mailbox(a, &name).await.is_ok() {
            return Err(error(409, format!("{} already has {name}", a.name)));
        }
        let wire = to_wire(&name);
        let special = p.get("special").and_then(Value::as_str).filter(|s| !s.is_empty());
        let special = special.map(|s| if s.starts_with('\\') { s.to_owned() } else { format!("\\{s}") });
        a.imap.create_mailbox(&wire, special.as_deref());
        Ok(reply(json!({ "name": wire, "display": mutf7_decode(&wire) })))
    }

    async fn delete(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let mb = self.mailbox(a, &text(p, "name")?).await?;
        a.imap.delete_mailbox(&mb);
        Ok(reply(json!({ "deleted": mb })))
    }

    fn deliveries(&self) -> Response {
        let list = self
            .routed()
            .iter()
            .map(|r| {
                let s = summary(&r.delivery.data);
                json!({
                    "n": r.n,
                    "account": r.account,
                    "from": r.delivery.from,
                    "to": r.delivery.to,
                    "subject": s["subject"],
                    "message_id": s["message_id"],
                    "size": r.delivery.data.len(),
                    "routed_to": r.routed_to,
                })
            })
            .collect();
        reply(Value::Array(list))
    }

    fn delivery(&self, p: &Map<String, Value>) -> Answer {
        let n = number(p, "n")?;
        let routed = self.routed();
        let r = routed.iter().find(|r| r.n as i64 == n).ok_or_else(|| error(404, format!("no delivery {n}")))?;
        Ok(rfc822(r.delivery.data.clone()))
    }

    /// Returns log lines from `since` on, each with its index. `next` is the
    /// value of `since` for the next request. With `account=dav`, returns
    /// the DAV server's requests.
    fn log(&self, p: &Map<String, Value>, smtp: bool) -> Answer {
        let since = if p.contains_key("since") { number(p, "since")?.max(0) as usize } else { 0 };
        let dav = !smtp && text(p, "account").is_ok_and(|a| a.eq_ignore_ascii_case("dav"));
        let all = if dav {
            self.dav().requests.clone()
        } else {
            let a = self.account(p)?;
            if smtp { a.smtp.log() } else { a.imap.log() }
        };
        let lines: Vec<Value> = all
            .iter()
            .enumerate()
            .skip(since)
            .filter(|(_, l)| smtp || dav || !probe_line(l))
            .map(|(i, l)| json!({ "i": i, "line": l }))
            .collect();
        Ok(reply(json!({ "next": all.len(), "lines": lines })))
    }

    fn dav(&self) -> MutexGuard<'_, Dav> {
        self.dav.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Returns the contents of the address book or the calendar as
    /// `[{href, etag, text}]`.
    fn dav_items(&self, prefix: &str) -> Response {
        let items = self
            .dav()
            .items
            .iter()
            .filter(|(h, _)| h.starts_with(prefix))
            .map(|(href, (etag, text))| json!({ "href": href, "etag": etag, "text": text }))
            .collect();
        reply(Value::Array(items))
    }

    /// Returns `href` as given, or as a file name in `collection`.
    fn dav_href(p: &Map<String, Value>, collection: &str) -> Result<String, Response> {
        let href = text(p, "href")?;
        Ok(if href.starts_with('/') { href } else { format!("{collection}{href}") })
    }

    /// Makes a change on the server, as another client would.
    fn dav_put(&self, p: &Map<String, Value>, collection: &str) -> Answer {
        let href = Self::dav_href(p, collection)?;
        let text = String::from_utf8(crlf(text(p, "text")?.into_bytes())).unwrap_or_default();
        let etag = self.dav().set(&href, &text);
        Ok(reply(json!({ "href": href, "etag": etag })))
    }

    fn dav_delete(&self, p: &Map<String, Value>, collection: &str) -> Answer {
        let href = Self::dav_href(p, collection)?;
        let mut d = self.dav();
        if !d.items.contains_key(&href) {
            return Err(error(404, format!("nothing at {href}")));
        }
        d.remove(&href);
        Ok(reply(json!({ "deleted": href })))
    }

    /// Answers the next IMAP `command` with `response` instead, through
    /// fakeimap's `fail_next`.
    fn fail(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        let (command, response) = (text(p, "command")?, text(p, "response")?);
        a.imap.fail_next(&command, &response);
        Ok(reply(json!({ "ok": true })))
    }

    /// Sets how the account's SMTP server misbehaves from now on.
    ///
    /// - `data`: a response such as `451 try later` that answers every
    ///   message, or null for none.
    /// - `refuse`: a recipient to refuse.
    /// - `hang_up`: drop the connection once a message is received, without
    ///   answering.
    fn smtp_fail(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        if let Some(v) = p.get("data") {
            a.smtp.reject_data(v.as_str());
        }
        if let Ok(addr) = text(p, "refuse") {
            a.smtp.refuse_recipient(&addr);
        }
        if let Some(on) = p.get("hang_up").and_then(Value::as_bool) {
            a.smtp.hang_up_after_data(on);
        }
        Ok(reply(json!({ "ok": true })))
    }

    fn disconnect(&self, p: &Map<String, Value>) -> Answer {
        let a = self.account(p)?;
        a.imap_kill.send_modify(|g| *g += 1);
        a.imap.disconnect_all();
        Ok(reply(json!({ "ok": true })))
    }
}

fn addresses(a: Option<&Address>) -> Vec<String> {
    a.map(|a| {
        a.iter()
            .map(|x| match (x.name(), x.address()) {
                (Some(n), Some(addr)) => format!("{n} <{addr}>"),
                (None, Some(addr)) => addr.to_owned(),
                (Some(n), None) => n.to_owned(),
                (None, None) => String::new(),
            })
            .collect()
    })
    .unwrap_or_default()
}

fn summary(raw: &[u8]) -> Value {
    let m = MessageParser::default().parse_headers(raw);
    let m = m.as_ref();
    json!({
        "subject": m.and_then(|m| m.subject()),
        "from": addresses(m.and_then(|m| m.from())).into_iter().next(),
        "to": addresses(m.and_then(|m| m.to())),
        "cc": addresses(m.and_then(|m| m.cc())),
        "message_id": m.and_then(|m| m.message_id()),
        "date": m.and_then(|m| m.date()).map(|d| d.to_rfc3339()),
        "size": raw.len(),
    })
}

// ---------------------------------------------------------------------------
// CardDAV and CalDAV, extended from the fake in crates/yoji-dav/src/tests.rs.
// It has one user, one address book, one calendar for events and one for
// tasks, which yoji ignores.

const TASKS: &str = "/dav/cal/tasks/";

#[derive(Default)]
struct Dav {
    version: u64,
    /// Items as href → (ETag, text).
    items: BTreeMap<String, (String, String)>,
    /// Change history as (version, href), for sync-collection.
    changes: Vec<(u64, String)>,
    /// Request log with one line per request, for `/log?account=dav`.
    requests: Vec<String>,
}

impl Dav {
    fn set(&mut self, href: &str, text: &str) -> String {
        self.version += 1;
        let etag = format!("\"v{}\"", self.version);
        self.items.insert(href.into(), (etag.clone(), text.into()));
        self.changes.push((self.version, href.into()));
        etag
    }

    fn remove(&mut self, href: &str) {
        self.version += 1;
        self.items.remove(href);
        self.changes.push((self.version, href.into()));
    }
}

type DavReply = (u16, Vec<(&'static str, String)>, String);

async fn serve_dav(listener: TcpListener, host: Arc<Host>) {
    loop {
        let mut stream = match listener.accept().await {
            Ok((s, _)) => s,
            Err(e) => {
                eprintln!("dav: accept: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        let host = host.clone();
        tokio::spawn(async move {
            let req = match read_http(&mut stream).await {
                Ok(r) => r,
                Err(e) => return write_http(&mut stream, 400, &[], e.as_bytes()).await,
            };
            let (status, headers, body) = {
                let mut d = host.dav();
                let reply = dav_answer(&mut d, &req);
                let line = dav_line(&req, reply.0);
                eprintln!("dav: {line}");
                d.requests.push(line);
                reply
            };
            write_http(&mut stream, status, &headers, body.as_bytes()).await;
        });
    }
}

/// Formats a request for the log, such as
/// `REPORT /dav/ab/main/ sync-collection -> 207`.
fn dav_line(r: &Http, status: u16) -> String {
    let body = String::from_utf8_lossy(&r.body);
    let detail = match r.method.as_str() {
        "PROPFIND" => format!(" depth={}", r.header("depth").unwrap_or("-")),
        "REPORT" => ["sync-collection", "addressbook-multiget", "calendar-multiget", "calendar-query"]
            .into_iter()
            .find(|k| body.contains(k))
            .map_or_else(String::new, |k| format!(" {k}")),
        _ if r.header("if-none-match").is_some() => " if-none-match".into(),
        _ if r.header("if-match").is_some() => " if-match".into(),
        _ => String::new(),
    };
    format!("{} {}{detail} -> {status}", r.method, r.target)
}

fn authorized(r: &Http) -> bool {
    let Some((scheme, b64)) = r.header("authorization").and_then(|a| a.split_once(' ')) else { return false };
    let want = format!("{DAV_USER}:{PASSWORD}");
    scheme.eq_ignore_ascii_case("basic") && b64_decode(b64.trim(), B64).is_some_and(|d| d == want.as_bytes())
}

fn between<'a>(text: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(close) else { break };
        out.push(&after[..j]);
        rest = &after[j + close.len()..];
    }
    out
}

fn multistatus(inner: &str) -> DavReply {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\" \
         xmlns:card=\"urn:ietf:params:xml:ns:carddav\" xmlns:cal=\"urn:ietf:params:xml:ns:caldav\">{inner}</d:multistatus>"
    );
    (207, vec![("Content-Type", "application/xml; charset=utf-8".into())], body)
}

fn dav_error(status: u16, condition: &str) -> DavReply {
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:error xmlns:d=\"DAV:\" \
         xmlns:cal=\"urn:ietf:params:xml:ns:caldav\"><{condition}/></d:error>"
    );
    (status, vec![("Content-Type", "application/xml; charset=utf-8".into())], body)
}

fn ok(href: &str, props: &str) -> String {
    format!(
        "<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop>\
         <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
    )
}

fn gone(href: &str) -> String {
    format!("<d:response><d:href>{href}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>")
}

/// Returns the PROPFIND properties of a collection, or `None` if `path` is
/// not a collection. The calendar home is a full URL, as iCloud returns it.
fn collection_props(path: &str, host: &str) -> Option<String> {
    let principal = "<d:current-user-principal><d:href>/dav/me/</d:href></d:current-user-principal>";
    let calendar = |name: &str, comp: &str| {
        format!(
            "<d:resourcetype><d:collection/><cal:calendar/></d:resourcetype><d:displayname>{name}</d:displayname>\
             <cal:supported-calendar-component-set><cal:comp name=\"{comp}\"/></cal:supported-calendar-component-set>"
        )
    };
    Some(match path {
        "/" | "/dav/" => principal.to_owned(),
        "/dav/me/" => format!(
            "<d:resourcetype><d:collection/><d:principal/></d:resourcetype><d:displayname>Alice</d:displayname>\
             {principal}<card:addressbook-home-set><d:href>/dav/ab/</d:href></card:addressbook-home-set>\
             <cal:calendar-home-set><d:href>http://{host}/dav/cal/</d:href></cal:calendar-home-set>"
        ),
        "/dav/ab/" | "/dav/cal/" => format!("<d:resourcetype><d:collection/></d:resourcetype>{principal}"),
        BOOK => "<d:resourcetype><d:collection/><card:addressbook/></d:resourcetype>\
                 <d:displayname>通讯录</d:displayname>"
            .into(),
        CALENDAR => {
            calendar("日历", "VEVENT")
                + "<x:calendar-color xmlns:x=\"http://apple.com/ns/ical/\">#FF2968FF</x:calendar-color>"
        }
        TASKS => calendar("待办", "VTODO"),
        _ => return None,
    })
}

fn in_collection(href: &str, collection: &str) -> bool {
    href.strip_prefix(collection).is_some_and(|rest| !rest.is_empty() && !rest.contains('/'))
}

fn dav_answer(d: &mut Dav, r: &Http) -> DavReply {
    let path = r.target.split('?').next().unwrap_or_default();
    if path == "/.well-known/carddav" || path == "/.well-known/caldav" {
        return (301, vec![("Location", "/dav/".into())], String::new());
    }
    if !authorized(r) {
        return (401, vec![("WWW-Authenticate", "Basic realm=\"yoji e2e\"".into())], String::new());
    }
    let body = String::from_utf8_lossy(&r.body);
    let nothing = |status: u16| (status, Vec::new(), String::new());
    match r.method.as_str() {
        "OPTIONS" => (
            200,
            vec![
                ("DAV", "1, 3, addressbook, calendar-access".into()),
                ("Allow", "OPTIONS, GET, PUT, DELETE, PROPFIND, REPORT".into()),
            ],
            String::new(),
        ),
        "PROPFIND" => {
            let host = r.header("host").unwrap_or("127.0.0.1");
            let Some(props) = collection_props(path, host) else {
                return match d.items.get(path) {
                    Some((etag, _)) => {
                        multistatus(&ok(path, &format!("<d:getetag>{etag}</d:getetag><d:resourcetype/>")))
                    }
                    None => nothing(404),
                };
            };
            let mut inner = ok(path, &props);
            if r.header("depth") == Some("1") {
                let children: &[&str] = match path {
                    "/dav/ab/" => &[BOOK],
                    "/dav/cal/" => &[CALENDAR, TASKS],
                    _ => &[],
                };
                for child in children {
                    inner.push_str(&ok(child, &collection_props(child, host).unwrap_or_default()));
                }
                for (href, (etag, _)) in d.items.iter().filter(|(h, _)| in_collection(h, path)) {
                    inner.push_str(&ok(href, &format!("<d:getetag>{etag}</d:getetag><d:resourcetype/>")));
                }
            }
            multistatus(&inner)
        }
        "REPORT" if body.contains("sync-collection") => {
            let token = between(&body, "<d:sync-token>", "</d:sync-token>").first().copied().unwrap_or_default();
            let since = match token.strip_prefix("tok-").map(str::parse::<u64>) {
                Some(Ok(v)) => v,
                None if token.is_empty() => 0,
                _ => return dav_error(403, "d:valid-sync-token"),
            };
            let mut changed: Vec<&String> = d.changes.iter().filter(|(v, _)| *v > since).map(|(_, h)| h).collect();
            changed.sort();
            changed.dedup();
            let mut inner = String::new();
            for href in changed.into_iter().filter(|h| in_collection(h, path)) {
                match d.items.get(href) {
                    Some((etag, _)) => inner.push_str(&ok(href, &format!("<d:getetag>{etag}</d:getetag>"))),
                    None if since > 0 => inner.push_str(&gone(href)),
                    None => {}
                }
            }
            inner.push_str(&format!("<d:sync-token>tok-{}</d:sync-token>", d.version));
            multistatus(&inner)
        }
        "REPORT" if body.contains("addressbook-multiget") || body.contains("calendar-multiget") => {
            let tag = if body.contains("calendar-multiget") { "cal:calendar-data" } else { "card:address-data" };
            let mut inner = String::new();
            for href in between(&body, "<d:href>", "</d:href>") {
                match d.items.get(href) {
                    Some((etag, text)) => inner.push_str(&ok(
                        href,
                        &format!("<d:getetag>{etag}</d:getetag><{tag}><![CDATA[{text}]]></{tag}>"),
                    )),
                    None => inner.push_str(&gone(href)),
                }
            }
            multistatus(&inner)
        }
        "REPORT" if body.contains("calendar-query") => {
            // Filter by UID, as yoji queries. Without a text-match, return
            // every event.
            let uid = between(&body, "i;octet\">", "</").first().map(|u| format!("UID:{u}\r\n"));
            let data = body.contains("calendar-data");
            let inner: String = d
                .items
                .iter()
                .filter(|(h, (_, t))| in_collection(h, path) && uid.as_ref().is_none_or(|u| t.contains(u.as_str())))
                .map(|(h, (e, t))| {
                    let text = if data {
                        format!("<cal:calendar-data><![CDATA[{t}]]></cal:calendar-data>")
                    } else {
                        String::new()
                    };
                    ok(h, &format!("<d:getetag>{e}</d:getetag>{text}"))
                })
                .collect();
            multistatus(&inner)
        }
        "REPORT" => dav_error(403, "d:supported-report"),
        "GET" => match d.items.get(path) {
            Some((etag, text)) => {
                let kind =
                    if path.ends_with(".ics") { "text/calendar; charset=utf-8" } else { "text/vcard; charset=utf-8" };
                (200, vec![("ETag", etag.clone()), ("Content-Type", kind.into())], text.clone())
            }
            None => nothing(404),
        },
        "PUT" => {
            let parent = &path[..path.rfind('/').map_or(0, |i| i + 1)];
            if ![BOOK, CALENDAR, TASKS].contains(&parent) || parent == path {
                return nothing(409);
            }
            let have = d.items.get(path).map(|(e, _)| e.clone());
            if r.header("if-none-match") == Some("*") && have.is_some() {
                return nothing(412);
            }
            if let Some(want) = r.header("if-match")
                && have.as_deref() != Some(want)
            {
                return nothing(412);
            }
            if path.ends_with(".ics") {
                // An iTIP message is not a calendar object (RFC 4791 4.1).
                if body.contains("METHOD:") {
                    return dav_error(403, "cal:valid-calendar-object-resource");
                }
                let Some(uid) = between(&body, "UID:", "\r\n").first().map(|u| format!("UID:{u}\r\n")) else {
                    return dav_error(403, "cal:valid-calendar-object-resource");
                };
                if d.items.iter().any(|(h, (_, t))| h != path && in_collection(h, parent) && t.contains(&uid)) {
                    return dav_error(403, "cal:no-uid-conflict");
                }
            }
            let created = have.is_none();
            let etag = d.set(path, &body);
            (if created { 201 } else { 204 }, vec![("ETag", etag)], String::new())
        }
        "DELETE" => {
            let Some((etag, _)) = d.items.get(path).cloned() else { return nothing(404) };
            if r.header("if-match").is_some_and(|w| w != etag) {
                return nothing(412);
            }
            d.remove(path);
            nothing(204)
        }
        _ => nothing(405),
    }
}

/// Loads `<dir>/ab/main/*.vcf` and `<dir>/cal/home/*.ics`. Each file is
/// served at `/dav/` followed by its path under `<dir>`.
fn seed_dav(host: &Host, dir: &Path) -> Result<(), String> {
    fn walk(dir: &Path, href: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
        for path in sorted_entries(dir)? {
            let Some(base) = path.file_name().and_then(|n| n.to_str()) else { continue };
            if base.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                walk(&path, &format!("{href}{base}/"), out)?;
            } else {
                out.push((format!("{href}{base}"), path));
            }
        }
        Ok(())
    }
    if !dir.is_dir() {
        return Ok(());
    }
    let mut files = Vec::new();
    walk(dir, "/dav/", &mut files)?;
    let mut d = host.dav();
    for (href, path) in &files {
        let raw = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        d.set(href, &String::from_utf8_lossy(&crlf(raw)));
    }
    eprintln!("seed: dav has {} items", files.len());
    Ok(())
}

// ---------------------------------------------------------------------------
// IMAP access as the host's own user

struct Probe {
    r: BufReader<OwnedReadHalf>,
    w: OwnedWriteHalf,
    n: u32,
}

impl Probe {
    async fn open(addr: SocketAddr) -> Result<Probe, String> {
        let stream = TcpStream::connect(addr).await.map_err(|e| format!("IMAP {addr}: {e}"))?;
        let (r, w) = stream.into_split();
        let mut p = Probe { r: BufReader::new(r), w, n: 0 };
        p.line().await?;
        p.cmd(&format!("LOGIN {PROBE_USER} {PROBE_PASSWORD}")).await?;
        Ok(p)
    }

    /// Reads one response line with literals inlined.
    async fn line(&mut self) -> Result<String, String> {
        let mut out = Vec::new();
        loop {
            let mut buf = Vec::new();
            let read = tokio::time::timeout(Duration::from_secs(10), self.r.read_until(b'\n', &mut buf)).await;
            match read {
                Ok(Ok(0)) => return Err("IMAP: connection closed".into()),
                Ok(Ok(_)) => {}
                Ok(Err(e)) => return Err(format!("IMAP: {e}")),
                Err(_) => return Err("IMAP: no answer".into()),
            }
            let literal = literal_len(&buf);
            out.extend_from_slice(&buf);
            let Some(n) = literal else { break };
            let mut lit = vec![0; n];
            self.r.read_exact(&mut lit).await.map_err(|e| format!("IMAP: {e}"))?;
            out.extend_from_slice(&lit);
        }
        Ok(String::from_utf8_lossy(&out).trim_end().to_owned())
    }

    /// Sends a command and returns the untagged lines if it succeeded.
    async fn cmd(&mut self, command: &str) -> Result<Vec<String>, String> {
        self.n += 1;
        let tag = format!("p{}", self.n);
        self.w.write_all(format!("{tag} {command}\r\n").as_bytes()).await.map_err(|e| format!("IMAP: {e}"))?;
        let mut lines = Vec::new();
        loop {
            let line = self.line().await?;
            match line.strip_prefix(&format!("{tag} ")) {
                Some(rest) if rest.starts_with("OK") => return Ok(lines),
                Some(rest) => return Err(format!("IMAP {command}: {rest}")),
                None => lines.push(line),
            }
        }
    }
}

fn literal_len(line: &[u8]) -> Option<usize> {
    let line = std::str::from_utf8(line).ok()?.trim_end();
    let inner = line.strip_suffix('}')?;
    inner[inner.rfind('{')? + 1..].trim_end_matches('+').parse().ok()
}

fn probe_line(line: &str) -> bool {
    line == format!("LOGIN {PROBE_USER} <password>") || line.starts_with(&format!("LIST \"{PROBE_USER}\""))
}

struct Folder {
    name: String,
    attrs: String,
}

/// Returns the account's mailboxes as LIST reports them. The reference
/// argument marks the probe's commands in the log, and fakeimap ignores it.
async fn folders(a: &Account) -> Result<Vec<Folder>, String> {
    let mut p = Probe::open(a.imap.addr()).await?;
    let lines = p.cmd(&format!("LIST \"{PROBE_USER}\" \"*\"")).await?;
    Ok(lines.iter().filter_map(|l| parse_list(l)).collect())
}

/// Parses a line such as `* LIST (\Sent) "/" "name"`. fakeimap always
/// quotes the name and uses `/` as the delimiter.
fn parse_list(line: &str) -> Option<Folder> {
    let rest = line.strip_prefix("* LIST (")?;
    let (attrs, rest) = rest.split_once(')')?;
    let name = rest.trim_start().strip_prefix("\"/\"")?.trim();
    Some(Folder { name: unquote(name), attrs: attrs.to_owned() })
}

fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else { return s.to_owned() };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        out.push(if c == '\\' { chars.next().unwrap_or(c) } else { c });
    }
    out
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Compares mailbox names. INBOX is case-insensitive and other names are not.
fn same_mailbox(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case("INBOX") { b.eq_ignore_ascii_case("INBOX") } else { a == b }
}

// ---------------------------------------------------------------------------
// Seed

struct SeedMsg {
    mailbox: String,
    file: PathBuf,
    raw: Vec<u8>,
    flags: Vec<String>,
    date: i64,
    msgid: Option<String>,
}

/// Loads `<dir>/<account>/<mailbox>/*.eml`.
///
/// Every directory is a mailbox named by its readable name (`已发送`), and
/// nested directories are mailboxes under their parent (`[Gmail]/All Mail`,
/// `Projects/yoji`). `x.flags` next to `x.eml` holds its flags, and the Date
/// header sets INTERNALDATE. On Gmail, the same Message-ID in several
/// folders is one message under several labels.
async fn seed(host: &Host, dir: &Path) -> Result<(), String> {
    for a in &host.accounts {
        let root = dir.join(a.name);
        if !root.is_dir() {
            eprintln!("seed: no {}; {} starts empty", root.display(), a.name);
            continue;
        }
        let mut boxes = Vec::new();
        mailbox_dirs(&root, "", &mut boxes)?;
        let have: Vec<String> = folders(a).await?.into_iter().map(|f| f.name).collect();
        let mut msgs = Vec::new();
        for (name, path) in &boxes {
            if !have.iter().any(|h| same_mailbox(h, name)) {
                a.imap.create_mailbox(name, None);
            }
            read_messages(name, path, &mut msgs)?;
        }
        // Deliver oldest first, so that UIDs increase with the date as on a
        // real server.
        msgs.sort_by(|x, y| x.date.cmp(&y.date).then_with(|| x.file.cmp(&y.file)));
        let count = msgs.len();
        let copies = if a.personality == "gmail" {
            seed_gmail(a, msgs)
        } else {
            for m in msgs {
                let flags: Vec<&str> = m.flags.iter().map(String::as_str).collect();
                a.imap.deliver_at(&m.mailbox, &m.raw, &flags, m.date);
            }
            vec![]
        };
        if !copies.is_empty() {
            let mut p = Probe::open(a.imap.addr()).await?;
            for (src, uid, dest) in &copies {
                p.cmd(&format!("SELECT {}", quote(src))).await?;
                p.cmd(&format!("UID COPY {uid} {}", quote(dest))).await?;
            }
        }
        a.imap.clear_log();
        eprintln!("seed: {} has {count} messages in {} folders", a.name, boxes.len());
    }
    Ok(())
}

/// Delivers each message once, to the inbox if it is there and otherwise to
/// one of its labels. Returns the copies to make to its other labels. All
/// Mail comes with any label, so nothing is copied to it.
fn seed_gmail(a: &Account, msgs: Vec<SeedMsg>) -> Vec<(String, u32, String)> {
    let mut groups: Vec<Vec<SeedMsg>> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for m in msgs {
        let found = m.msgid.as_ref().and_then(|id| by_id.get(id).copied());
        match found {
            Some(i) => groups[i].push(m),
            None => {
                if let Some(id) = &m.msgid {
                    by_id.insert(id.clone(), groups.len());
                }
                groups.push(vec![m]);
            }
        }
    }
    let rank = |m: &SeedMsg| match m.mailbox.as_str() {
        "INBOX" => 0,
        gmail::ALL => 2,
        _ => 1,
    };
    let mut copies = Vec::new();
    for mut g in groups {
        g.sort_by_key(rank);
        let first = &g[0];
        let flags: Vec<&str> = first.flags.iter().map(String::as_str).collect();
        let uid = a.imap.deliver_at(&first.mailbox, &first.raw, &flags, first.date);
        for other in &g[1..] {
            if other.mailbox != first.mailbox && other.mailbox != gmail::ALL {
                copies.push((first.mailbox.clone(), uid, other.mailbox.clone()));
            }
        }
    }
    copies
}

fn sorted_entries(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    Ok(paths)
}

fn mailbox_dirs(dir: &Path, parent: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    for path in sorted_entries(dir)? {
        let Some(base) = path.file_name().and_then(|n| n.to_str()) else { continue };
        if !path.is_dir() || base.starts_with('.') {
            continue;
        }
        let name = if parent.is_empty() { to_wire(base) } else { format!("{parent}/{}", to_wire(base)) };
        out.push((name.clone(), path.clone()));
        mailbox_dirs(&path, &name, out)?;
    }
    Ok(())
}

fn read_messages(mailbox: &str, dir: &Path, out: &mut Vec<SeedMsg>) -> Result<(), String> {
    for file in sorted_entries(dir)? {
        if !file.is_file() || file.extension().is_none_or(|e| e != "eml") {
            continue;
        }
        let raw = crlf(std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?);
        let flags = std::fs::read_to_string(file.with_extension("flags"))
            .map(|s| s.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        let headers = MessageParser::default().parse_headers(&raw);
        let date = headers.as_ref().and_then(|m| m.date()).map_or_else(now, |d| d.to_timestamp());
        let msgid = headers.as_ref().and_then(|m| m.message_id()).map(str::to_owned);
        out.push(SeedMsg { mailbox: mailbox.to_owned(), file, raw, flags, date, msgid });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Helpers

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Converts a message written with bare LFs to CRLFs, as a server would
/// store it.
fn crlf(raw: Vec<u8>) -> Vec<u8> {
    if raw.windows(2).any(|w| w == b"\r\n") {
        return raw;
    }
    let mut out = Vec::with_capacity(raw.len() + raw.len() / 32);
    for b in raw {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
/// Base64 alphabet of modified UTF-7 (RFC 3501 5.1.3).
const MUTF7: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";

fn b64_encode(bytes: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let v = chunk.iter().enumerate().fold(0u32, |v, (i, &b)| v | (b as u32) << (16 - 8 * i));
        for i in 0..=chunk.len() {
            out.push(alphabet[(v >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

fn b64_decode(s: &str, alphabet: &[u8; 64]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        acc = (acc << 6 | alphabet.iter().position(|&a| a == c)? as u32) & 0xff_ffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Converts a readable folder name to its IMAP wire form, with non-ASCII in
/// modified UTF-7. An ASCII name is assumed to be in wire form already.
fn to_wire(name: &str) -> String {
    if name.is_ascii() { name.to_owned() } else { mutf7_encode(name) }
}

fn mutf7_encode(s: &str) -> String {
    let mut out = String::new();
    let mut run: Vec<u16> = Vec::new();
    let flush = |run: &mut Vec<u16>, out: &mut String| {
        if !run.is_empty() {
            let bytes: Vec<u8> = run.iter().flat_map(|u| u.to_be_bytes()).collect();
            out.push('&');
            out.push_str(&b64_encode(&bytes, MUTF7));
            out.push('-');
            run.clear();
        }
    };
    for c in s.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut run, &mut out);
            if c == '&' {
                out.push_str("&-");
            } else {
                out.push(c);
            }
        } else {
            run.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
    }
    flush(&mut run, &mut out);
    out
}

fn mutf7_decode(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        let Some(end) = rest[i + 1..].find('-') else { break };
        out.push_str(&rest[..i]);
        let run = &rest[i + 1..i + 1 + end];
        if run.is_empty() {
            out.push('&');
        } else {
            match b64_decode(run, MUTF7) {
                Some(bytes) => {
                    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&b| u16::from_be_bytes(b)).collect();
                    out.push_str(&String::from_utf16_lossy(&units));
                }
                None => out.push_str(&rest[i..i + 2 + end]),
            }
        }
        rest = &rest[i + 2 + end..];
    }
    out.push_str(rest);
    out
}
