//! The app's local socket for yoji-cli: a Unix socket in the data directory,
//! or a named pipe on Windows. Each connection carries one request line and
//! one reply line, both JSON.
//!
//! Only the user's own programs can connect. The socket is accessible to
//! the user only, in a directory that is too. The pipe rejects remote
//! clients, and only its creator, the system and administrators can write
//! to it.

use std::future::Future;
use std::io;
use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::lang::pick;
use crate::proto::{Reply, Request};

/// Maximum length of a request or reply line. Attachments are sent in it as
/// base64.
const MAX_LINE: u64 = 256 << 20;

#[cfg(unix)]
fn socket_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("ctl.sock")
}

#[cfg(windows)]
fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!(r"\\.\pipe\{}.ctl.{user}", crate::paths::IDENTIFIER)
}

/// Answers requests on the socket until an error occurs. The caller holds
/// the instance lock, so an existing socket file is stale.
pub async fn serve<F, Fut>(data_dir: &Path, handler: F) -> io::Result<()>
where
    F: Fn(Request) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Reply> + Send + 'static,
{
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = socket_path(data_dir);
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        loop {
            let (stream, _) = listener.accept().await?;
            tokio::spawn(answer(stream, handler.clone()));
        }
    }
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ServerOptions;
        let _ = data_dir;
        let name = pipe_name();
        let mut server = ServerOptions::new().first_pipe_instance(true).reject_remote_clients(true).create(&name)?;
        loop {
            server.connect().await?;
            let connected = server;
            server = ServerOptions::new().reject_remote_clients(true).create(&name)?;
            tokio::spawn(answer(connected, handler.clone()));
        }
    }
}

async fn answer<S, F, Fut>(stream: S, handler: F)
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Fn(Request) -> Fut,
    Fut: Future<Output = Reply>,
{
    let mut stream = BufReader::new(stream);
    let mut line = String::new();
    let reply = match (&mut stream).take(MAX_LINE).read_line(&mut line).await {
        Ok(0) => return,
        Ok(_) => match serde_json::from_str::<Request>(&line) {
            Ok(request) => handler(request).await,
            Err(e) => Reply::Error(crate::pick!(
                "yoji 不认识这个请求（yoji 和 yoji-cli 的版本不一样？）：{}",
                "yoji does not understand the request (are yoji and yoji-cli different versions?): {}",
                e
            )),
        },
        Err(e) => Reply::Error(crate::pick!("读请求出错：{}", "Failed to read the request: {}", e)),
    };
    let Ok(mut out) = serde_json::to_vec(&reply) else { return };
    out.push(b'\n');
    let stream = stream.get_mut();
    let _ = stream.write_all(&out).await;
    let _ = stream.shutdown().await;
}

/// A connection to the running app.
pub struct Client {
    #[cfg(unix)]
    stream: tokio::net::UnixStream,
    #[cfg(windows)]
    stream: tokio::net::windows::named_pipe::NamedPipeClient,
}

impl Client {
    /// Connects to the app's socket. Returns `None` when the app is not
    /// running.
    pub async fn connect(data_dir: &Path) -> io::Result<Option<Client>> {
        #[cfg(unix)]
        {
            match tokio::net::UnixStream::connect(socket_path(data_dir)).await {
                Ok(stream) => Ok(Some(Client { stream })),
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Ok(None),
                Err(e) => Err(e),
            }
        }
        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ClientOptions;
            const ERROR_PIPE_BUSY: i32 = 231;
            let _ = data_dir;
            let name = pipe_name();
            // The pipe is busy while every instance is taken, until the server
            // creates the next one.
            for _ in 0..50 {
                match ClientOptions::new().open(&name) {
                    Ok(stream) => return Ok(Some(Client { stream })),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(io::Error::other(pick("yoji 的管道一直忙", "yoji's pipe stays busy")))
        }
    }

    /// Sends one request and returns the reply, waiting up to `patience`.
    /// The connection cannot be used again.
    pub async fn ask(mut self, request: &Request, patience: Duration) -> Result<serde_json::Value, String> {
        let mut line = serde_json::to_vec(request).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let talk = async {
            self.stream.write_all(&line).await?;
            let reader = BufReader::new(&mut self.stream);
            let mut reply = String::new();
            reader.take(MAX_LINE).read_line(&mut reply).await?;
            Ok::<_, io::Error>(reply)
        };
        let reply = match tokio::time::timeout(patience, talk).await {
            Ok(Ok(reply)) if reply.is_empty() => {
                return Err(pick("yoji 没有回答就断开了", "yoji closed the connection without a reply").into());
            }
            Ok(Ok(reply)) => reply,
            Ok(Err(e)) => return Err(crate::pick!("和 yoji 通信出错：{}", "Failed to talk to yoji: {}", e)),
            Err(_) => {
                let s = patience.as_secs();
                return Err(crate::pick!("等了 {} 秒 yoji 都没回答", "yoji did not reply within {} seconds", s));
            }
        };
        let reply = serde_json::from_str::<Reply>(&reply)
            .map_err(|e| crate::pick!("yoji 的回答看不懂：{}", "Could not read yoji's reply: {}", e))?;
        match reply {
            Reply::Ok(value) => Ok(value),
            Reply::Error(e) => Err(e),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn request_gets_reply() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Client::connect(dir.path()).await.unwrap().is_none(), "nobody there");
        let path = dir.path().to_owned();
        tokio::spawn(async move {
            serve(&path, |r: Request| async move {
                match r {
                    Request::Search { query, .. } => Reply::Ok(serde_json::json!({ "got": query })),
                    _ => Reply::Error("no".into()),
                }
            })
            .await
        });
        let client = loop {
            if let Some(c) = Client::connect(dir.path()).await.unwrap() {
                break c;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let got = client.ask(&Request::Search { query: "发票".into(), limit: 5 }, Duration::from_secs(5)).await;
        assert_eq!(got.unwrap(), serde_json::json!({ "got": "发票" }));
        let client = Client::connect(dir.path()).await.unwrap().unwrap();
        assert_eq!(client.ask(&Request::Status, Duration::from_secs(5)).await, Err("no".into()));
    }
}
