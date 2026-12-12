//! Fake SMTP server to pair with the fake IMAP server.
//!
//! It accepts AUTH PLAIN and LOGIN and records what it receives. It can
//! refuse a recipient, drop the connection after the message, or file the
//! message in a mailbox of a [`FakeImap`], the way 163 keeps a copy in 已发送.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::FakeImap;

/// Message as received by the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub from: String,
    pub to: Vec<String>,
    pub data: Vec<u8>,
}

#[derive(Default)]
struct State {
    user: String,
    password: String,
    deliveries: Vec<Delivery>,
    refused: Vec<String>,
    /// Whether to close the connection instead of replying to the end of
    /// DATA.
    hang_up_after_data: bool,
    /// Reply to the end of DATA to send instead of 250.
    reject_data: Option<String>,
    /// Server and mailbox that receive a copy of each message.
    save_to: Option<(FakeImap, String)>,
    log: Vec<String>,
}

#[derive(Clone)]
pub struct FakeSmtp {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
}

impl FakeSmtp {
    pub async fn start(user: &str, password: &str) -> std::io::Result<FakeSmtp> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let state = Arc::new(Mutex::new(State { user: user.into(), password: password.into(), ..Default::default() }));
        let s = state.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let s = s.clone();
                tokio::spawn(async move {
                    let _ = session(stream, s).await;
                });
            }
        });
        Ok(FakeSmtp { addr, state })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn deliveries(&self) -> Vec<Delivery> {
        self.state().deliveries.clone()
    }

    pub fn refuse_recipient(&self, addr: &str) {
        self.state().refused.push(addr.to_ascii_lowercase());
    }

    pub fn hang_up_after_data(&self, on: bool) {
        self.state().hang_up_after_data = on;
    }

    pub fn reject_data(&self, response: Option<&str>) {
        self.state().reject_data = response.map(str::to_owned);
    }

    /// Files a copy of every message in `mailbox` of `imap`, which acts as
    /// the server's own sent folder.
    pub fn save_to(&self, imap: &FakeImap, mailbox: &str) {
        self.state().save_to = Some((imap.clone(), mailbox.to_owned()));
    }

    pub fn log(&self) -> Vec<String> {
        self.state().log.clone()
    }
}

fn angle(arg: &str) -> String {
    let start = arg.find('<').map_or(0, |i| i + 1);
    let end = arg[start..].find('>').map_or(arg.len(), |i| start + i);
    arg[start..end].to_owned()
}

async fn session(stream: TcpStream, state: Arc<Mutex<State>>) -> std::io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    let lock = || state.lock().unwrap_or_else(|e| e.into_inner());
    write.write_all(b"220 fake.smtp ESMTP ready\r\n").await?;
    let mut authed = false;
    let mut from = None;
    let mut to: Vec<String> = Vec::new();
    loop {
        let mut line = String::new();
        if read.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let line = line.trim_end().to_owned();
        lock().log.push(line.clone());
        let upper = line.to_ascii_uppercase();
        let reply: String = if upper.starts_with("EHLO") || upper.starts_with("HELO") {
            "250-fake.smtp\r\n250-AUTH LOGIN PLAIN XOAUTH2\r\n250 8BITMIME".into()
        } else if upper.starts_with("AUTH XOAUTH2") {
            // The password serves as the access token.
            let decoded = crate::b64_decode(line[12..].trim()).unwrap_or_default();
            let st = lock();
            let want = format!("user={}\x01auth=Bearer {}\x01\x01", st.user, st.password);
            authed = decoded == want.as_bytes();
            if authed { "235 Authentication successful" } else { "535 5.7.8 Username and Password not accepted" }.into()
        } else if upper.starts_with("AUTH PLAIN") {
            let arg = line[10..].trim().to_owned();
            let arg = if arg.is_empty() {
                write.write_all(b"334 \r\n").await?;
                let mut l = String::new();
                read.read_line(&mut l).await?;
                l
            } else {
                arg
            };
            let decoded = crate::b64_decode(&arg).unwrap_or_default();
            let parts: Vec<&[u8]> = decoded.split(|&b| b == 0).collect();
            let st = lock();
            authed = parts.len() == 3 && parts[1] == st.user.as_bytes() && parts[2] == st.password.as_bytes();
            if authed { "235 Authentication successful" } else { "535 Error: authentication failed" }.into()
        } else if upper.starts_with("AUTH LOGIN") {
            write.write_all(b"334 VXNlcm5hbWU6\r\n").await?;
            let mut user = String::new();
            read.read_line(&mut user).await?;
            write.write_all(b"334 UGFzc3dvcmQ6\r\n").await?;
            let mut pass = String::new();
            read.read_line(&mut pass).await?;
            let st = lock();
            authed = crate::b64_decode(&user).as_deref() == Some(st.user.as_bytes())
                && crate::b64_decode(&pass).as_deref() == Some(st.password.as_bytes());
            if authed { "235 Authentication successful" } else { "535 Error: authentication failed" }.into()
        } else if upper.starts_with("MAIL FROM") {
            if !authed {
                "530 Authentication required".into()
            } else {
                from = Some(angle(&line));
                to.clear();
                "250 Mail OK".into()
            }
        } else if upper.starts_with("RCPT TO") {
            let addr = angle(&line);
            if from.is_none() {
                "503 Bad sequence of commands".into()
            } else if lock().refused.contains(&addr.to_ascii_lowercase()) {
                format!("550 User not found: {addr}")
            } else {
                to.push(addr);
                "250 Mail OK".into()
            }
        } else if upper == "DATA" {
            if to.is_empty() {
                "503 No recipients".into()
            } else {
                write.write_all(b"354 End data with <CR><LF>.<CR><LF>\r\n").await?;
                let mut data = Vec::new();
                loop {
                    let mut l = Vec::new();
                    if read.read_until(b'\n', &mut l).await? == 0 {
                        return Ok(());
                    }
                    if l == b".\r\n" {
                        break;
                    }
                    let l = if l.starts_with(b"..") { &l[1..] } else { &l[..] };
                    data.extend_from_slice(l);
                }
                let delivery = Delivery { from: from.take().unwrap_or_default(), to: std::mem::take(&mut to), data };
                let (hang_up, reject, save_to) = {
                    let st = lock();
                    (st.hang_up_after_data, st.reject_data.clone(), st.save_to.clone())
                };
                if hang_up {
                    lock().deliveries.push(delivery);
                    return Ok(());
                }
                match reject {
                    Some(r) => r,
                    None => {
                        if let Some((imap, mailbox)) = save_to {
                            imap.deliver(&mailbox, &delivery.data, &["\\Seen"]);
                        }
                        lock().deliveries.push(delivery);
                        "250 Mail OK queued as fake".into()
                    }
                }
            }
        } else if upper == "RSET" {
            from = None;
            to.clear();
            "250 OK".into()
        } else if upper == "NOOP" {
            "250 OK".into()
        } else if upper == "QUIT" {
            write.write_all(b"221 Bye\r\n").await?;
            return Ok(());
        } else {
            "502 Command not implemented".into()
        };
        write.write_all(format!("{reply}\r\n").as_bytes()).await?;
    }
}
