//! yoji-cli: reads, searches, files and writes mail in yoji's store, for
//! agents and scripts. While the app runs, requests go to it over its local
//! socket. Otherwise yoji-cli opens the store itself, and logs in to an
//! account only when a request needs its server.

mod local;
mod output;

use std::io::{IsTerminal, Read, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use clap::{Args, Parser, Subcommand};
use yoji_ctl::ipc::Client;
use yoji_ctl::lang::pick;
use yoji_ctl::lock::InstanceLock;
use yoji_ctl::pick;
use yoji_ctl::proto::{self, Request};
use yoji_store::{DraftId, MessageId};

/// How long the operations queued by one run may take before yoji-cli exits
/// without them. They stay queued for the app.
const FINISH: Duration = Duration::from_secs(60);

/// How long to wait for the app to come up or for another yoji-cli to
/// finish, when one of them holds the store.
const BUSY: Duration = Duration::from_secs(150);

/// Reads, searches, files and writes mail in yoji.
///
/// While yoji runs, yoji-cli asks it. Otherwise yoji-cli opens yoji's data
/// itself, and connects to a server only when a request needs it (password
/// accounts only). Messages are named by the ids that list and search print,
/// drafts by the ids that write prints.
#[derive(Debug, Parser)]
#[command(name = "yoji-cli", version)]
struct Cli {
    /// Prints the reply as JSON.
    #[arg(long, global = true)]
    json: bool,
    /// yoji's data directory, if not the default.
    #[arg(long, global = true, value_name = "DIR", env = "YOJI_DATA_DIR")]
    data_dir: Option<PathBuf>,
    /// yoji's config directory, if not the default.
    #[arg(long, global = true, value_name = "DIR", env = "YOJI_CONFIG_DIR")]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Shows the accounts and their connection state.
    Status,
    /// Lists folders with their message counts.
    Folders {
        /// An account's id or address, or a part of its address.
        #[arg(long)]
        account: Option<String>,
    },
    /// Lists messages in a folder, newest first.
    List {
        /// A folder id, a role (inbox, sent, drafts, trash, junk, archive,
        /// all, starred), unread, or a folder name. Defaults to the inbox.
        folder: Option<String>,
        /// An account's id or address, or a part of its address.
        #[arg(long)]
        account: Option<String>,
        #[arg(long, default_value_t = 0)]
        offset: usize,
        #[arg(long, short = 'n', default_value_t = 50)]
        limit: usize,
    },
    /// Searches with yoji's syntax, such as `from:alice is:unread after:7d`.
    Search {
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        #[arg(long, short = 'n', default_value_t = 50)]
        limit: usize,
    },
    /// Shows a message. It is not marked as read.
    Show {
        id: MessageId,
        /// Prints the sanitized HTML body instead of text.
        #[arg(long)]
        html: bool,
    },
    /// Writes the raw message (.eml).
    Raw {
        id: MessageId,
        /// File to write. Defaults to standard output.
        #[arg(long, short = 'o')]
        output: Option<PathBuf>,
    },
    /// Lists the conversation a message belongs to.
    Thread { id: MessageId },
    /// Saves an attachment, by the index that show prints.
    Attachment {
        id: MessageId,
        index: usize,
        /// File to write, or `-` for standard output. Defaults to the
        /// attachment's name in the current directory.
        #[arg(long, short = 'o')]
        output: Option<PathBuf>,
    },
    /// Marks, stars, deletes, archives, moves or copies messages.
    Act {
        #[arg(value_parser = clap::builder::PossibleValuesParser::new(yoji_ctl::actions::ACTIONS))]
        action: String,
        #[arg(required = true)]
        ids: Vec<MessageId>,
        /// Destination folder of move and copy.
        #[arg(long)]
        to: Option<String>,
    },
    /// Checks every folder of every account now.
    Sync {
        /// Seconds to wait for it to finish.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// Writes a draft: a new message, or a reply or forward.
    Write(WriteArgs),
    /// Shows a draft.
    Draft { id: DraftId },
    /// Lists messages waiting to be sent or that failed to send.
    Outbox,
    /// Deletes a draft.
    Discard { id: DraftId },
    /// Sends a draft. With `[cli] confirm_send` on (the default), it opens in
    /// yoji's composer and the user sends it.
    Send {
        id: DraftId,
        /// Seconds to wait for the outcome. `wait` waits longer.
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
    /// Waits for the outcome of a draft handed over for sending.
    Wait {
        id: DraftId,
        #[arg(long, default_value_t = 120)]
        wait: u64,
    },
}

#[derive(Debug, Args)]
struct WriteArgs {
    /// Replies to the sender of this message.
    #[arg(long, value_name = "ID", conflicts_with_all = ["reply_all", "forward"])]
    reply: Option<MessageId>,
    /// Replies to everyone on this message.
    #[arg(long, value_name = "ID", conflicts_with = "forward")]
    reply_all: Option<MessageId>,
    /// Forwards this message.
    #[arg(long, value_name = "ID")]
    forward: Option<MessageId>,
    /// Address to send from: an account's address or one of its other
    /// addresses.
    #[arg(long)]
    from: Option<String>,
    /// Recipients. For a reply they replace the ones it would go to.
    #[arg(long, num_args = 1..)]
    to: Option<Vec<String>>,
    #[arg(long, num_args = 1..)]
    cc: Option<Vec<String>>,
    #[arg(long, num_args = 1..)]
    bcc: Option<Vec<String>>,
    /// For a reply or forward, replaces the subject it would have.
    #[arg(long)]
    subject: Option<String>,
    /// The text: Markdown for a rich message, plain text with --plain.
    #[arg(long, conflicts_with = "body_file")]
    body: Option<String>,
    /// Reads the text from a file, or from standard input with `-`.
    #[arg(long, value_name = "FILE")]
    body_file: Option<PathBuf>,
    /// Writes a plain text message.
    #[arg(long, conflicts_with = "rich")]
    plain: bool,
    /// Writes a rich message, whatever the account's setting.
    #[arg(long)]
    rich: bool,
    /// The text is HTML rather than Markdown.
    #[arg(long, conflicts_with = "plain")]
    html: bool,
    /// Leaves the original out of a reply or forward.
    #[arg(long)]
    no_quote: bool,
    /// Attaches a file. Repeat for more.
    #[arg(long, value_name = "FILE")]
    attach: Vec<PathBuf>,
    /// Saves a copy in the server's drafts folder too.
    #[arg(long)]
    upload: bool,
}

/// Returns the text of a draft from `--body` or `--body-file`.
fn body_text(args: &WriteArgs) -> Result<String, String> {
    match (&args.body, &args.body_file) {
        (Some(b), _) => Ok(b.clone()),
        (None, Some(path)) if path == Path::new("-") => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
            Ok(text)
        }
        (None, Some(path)) => std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display())),
        (None, None) => Ok(String::new()),
    }
}

/// Builds the request for a command.
fn request(command: &Command) -> Result<Request, String> {
    Ok(match command {
        Command::Status => Request::Status,
        Command::Folders { account } => Request::Folders { account: account.clone() },
        Command::List { folder, account, offset, limit } => {
            Request::List { folder: folder.clone(), account: account.clone(), offset: *offset, limit: *limit }
        }
        Command::Search { query, limit } => Request::Search { query: query.join(" "), limit: *limit },
        Command::Show { id, html } => Request::Show { message: *id, html: *html },
        Command::Raw { id, .. } => Request::Raw { message: *id },
        Command::Thread { id } => Request::Thread { message: *id },
        Command::Attachment { id, index, .. } => Request::Attachment { message: *id, index: *index },
        Command::Act { action, ids, to } => {
            Request::Act { action: action.clone(), messages: ids.clone(), folder: to.clone() }
        }
        Command::Sync { timeout } => Request::Sync { timeout: *timeout },
        Command::Write(w) => {
            let (kind, message) = match (w.reply, w.reply_all, w.forward) {
                (Some(m), _, _) => ("reply", Some(m)),
                (_, Some(m), _) => ("reply_all", Some(m)),
                (_, _, Some(m)) => ("forward", Some(m)),
                _ => ("new", None),
            };
            let mut attachments = Vec::new();
            for path in &w.attach {
                let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                attachments.push(proto::File {
                    content_type: yoji_compose::content_type(&name).into(),
                    name,
                    data: BASE64.encode(data),
                });
            }
            Request::Write(proto::Write {
                kind: kind.into(),
                message,
                from: w.from.clone(),
                to: w.to.clone(),
                cc: w.cc.clone(),
                bcc: w.bcc.clone(),
                subject: w.subject.clone(),
                body: body_text(w)?,
                plain: if w.plain {
                    Some(true)
                } else if w.rich || w.html {
                    Some(false)
                } else {
                    None
                },
                html: w.html,
                quote: !w.no_quote,
                attachments,
                upload: w.upload,
            })
        }
        Command::Draft { id } => Request::Draft { draft: *id },
        Command::Outbox => Request::Outbox,
        Command::Discard { id } => Request::Discard { draft: *id },
        Command::Send { id, wait } => Request::Send { draft: *id, wait: *wait },
        Command::Wait { id, wait } => Request::Wait { draft: *id, wait: *wait },
    })
}

/// Returns how long to wait for the app's reply to `request`.
fn patience(request: &Request) -> Duration {
    let extra = match request {
        Request::Sync { timeout } => *timeout,
        Request::Send { wait, .. } | Request::Wait { wait, .. } => *wait,
        _ => 0,
    };
    Duration::from_secs(120 + extra)
}

/// Sends the request to the running app, or carries it out with the store
/// when the app is not running.
async fn answer(data_dir: &Path, config_dir: &Path, request: Request) -> Result<serde_json::Value, String> {
    let io = |e: std::io::Error| e.to_string();
    if let Some(client) = Client::connect(data_dir).await.map_err(io)? {
        return client.ask(&request, patience(&request)).await;
    }
    if !data_dir.join("yoji.db").is_file() {
        return Err(pick!(
            "{} 里没有 yoji 的数据：先在这台电脑上打开 yoji 添加账号",
            "No yoji data in {}. Open yoji on this computer and add an account first",
            data_dir.display()
        ));
    }
    // The app holds the lock while it starts and runs, and another yoji-cli
    // while it works. Wait for the app's socket or for the lock.
    let start = Instant::now();
    let lock = loop {
        if let Some(lock) = InstanceLock::try_acquire(data_dir).map_err(io)? {
            break lock;
        }
        if let Some(client) = Client::connect(data_dir).await.map_err(io)? {
            return client.ask(&request, patience(&request)).await;
        }
        if start.elapsed() > BUSY {
            return Err(pick(
                "yoji 的数据一直被占着（另一个 yoji-cli，或者 yoji 正在启动）",
                "yoji's data stays in use (by another yoji-cli, or by yoji starting up)",
            )
            .into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    let host = local::Local::open(data_dir, config_dir, lock)?;
    if matches!(request, Request::Search { .. }) {
        host.catch_up_index(Duration::from_secs(30));
    }
    let result = yoji_ctl::service::handle(&host, request).await;
    let (refused, left) = host.finish(FINISH).await;
    for r in refused {
        eprintln!("{}: {r}", pick("服务器拒绝了", "The server refused"));
    }
    if !left.is_empty() {
        let who = left.join(", ");
        eprintln!(
            "{}",
            pick!(
                "{} 还有操作没做完，留在队列里，yoji 下次打开时接着做",
                "{} still has queued operations. yoji carries them out when it next runs",
                who
            )
        );
    }
    result
}

/// Writes `data` to `path`, refusing to replace an existing file.
fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            pick!("{} 已经存在；用 -o 换个名字", "{} exists. Pick another name with -o", path.display())
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    f.write_all(data).map_err(|e| format!("{}: {e}", path.display()))?;
    yoji_ctl::files::mark_of_the_web(path);
    Ok(())
}

/// Writes a file from a reply. Returns the path it went to, `None` for
/// standard output.
fn save(file: proto::File, output: Option<&Path>, default_stdout: bool) -> Result<Option<PathBuf>, String> {
    let data = BASE64.decode(&file.data).map_err(|e| e.to_string())?;
    let path = match output {
        Some(p) if p == Path::new("-") => None,
        Some(p) => Some(p.to_owned()),
        None if default_stdout => None,
        None => Some(PathBuf::from(&file.name)),
    };
    match &path {
        None => std::io::stdout().write_all(&data).map_err(|e| e.to_string())?,
        Some(p) => write_new(p, &data)?,
    }
    Ok(path)
}

async fn run(cli: Cli) -> Result<bool, String> {
    let data_dir = cli.data_dir.clone().or_else(yoji_ctl::paths::data_dir);
    let config_dir = cli.config_dir.clone().or_else(yoji_ctl::paths::config_dir);
    let (Some(data_dir), Some(config_dir)) = (data_dir, config_dir) else {
        return Err("no home directory".into());
    };
    yoji_ctl::lang::set_english(yoji_ctl::lang::english_for(&yoji_ctl::settings::lang(&config_dir)));
    let request = request(&cli.command)?;
    let value = answer(&data_dir, &config_dir, request).await?;
    let file = |v: serde_json::Value| serde_json::from_value::<proto::File>(v).map_err(|e| e.to_string());
    match &cli.command {
        Command::Raw { output, .. } => {
            if let Some(p) = save(file(value)?, output.as_deref(), true)? {
                println!("{}", p.display());
            }
            return Ok(true);
        }
        Command::Attachment { output, .. } => {
            if let Some(p) = save(file(value)?, output.as_deref(), false)? {
                println!("{}", p.display());
            }
            return Ok(true);
        }
        _ => {}
    }
    let ok = output::succeeded(&value);
    if cli.json {
        println!("{}", serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?);
    } else {
        print!("{}", output::text(&cli.command, value)?);
    }
    Ok(ok)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let color = std::io::stderr().is_terminal();
    match runtime.block_on(run(cli)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let label = if color { "\x1b[31merror:\x1b[0m" } else { "error:" };
            eprintln!("{label} {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, String> {
        let cli =
            Cli::try_parse_from(std::iter::once("yoji-cli").chain(args.iter().copied())).map_err(|e| e.to_string())?;
        request(&cli.command)
    }

    #[test]
    fn search_joins_words() {
        let r = parse(&["search", "from:alice", "is:unread", "-n", "5"]).unwrap();
        assert_eq!(r, Request::Search { query: "from:alice is:unread".into(), limit: 5 });
    }

    #[test]
    fn write_reply_with_recipients() {
        let r = parse(&["write", "--reply-all", "42", "--to", "a@example.com", "b@example.com", "--body", "**hi**"]);
        let Request::Write(w) = r.unwrap() else { panic!("not a write") };
        assert_eq!((w.kind.as_str(), w.message), ("reply_all", Some(42)));
        assert_eq!(w.to, Some(vec!["a@example.com".to_owned(), "b@example.com".to_owned()]));
        assert_eq!((w.body.as_str(), w.plain, w.quote), ("**hi**", None, true));
    }

    #[test]
    fn write_takes_one_original() {
        assert!(parse(&["write", "--reply", "1", "--forward", "2"]).is_err());
        assert!(parse(&["write", "--plain", "--html"]).is_err());
    }

    #[test]
    fn write_attaches_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "hello").unwrap();
        let Request::Write(w) = parse(&["write", "--attach", path.to_str().unwrap(), "--plain"]).unwrap() else {
            panic!("not a write")
        };
        assert_eq!(w.plain, Some(true));
        assert_eq!(w.attachments.len(), 1);
        assert_eq!(
            (w.attachments[0].name.as_str(), w.attachments[0].content_type.as_str()),
            ("notes.txt", "text/plain")
        );
        assert_eq!(BASE64.decode(&w.attachments[0].data).unwrap(), b"hello");
    }

    #[test]
    fn act_checks_action() {
        assert!(parse(&["act", "explode", "1"]).is_err());
        assert!(parse(&["act", "read"]).is_err(), "needs ids");
        let r = parse(&["act", "move", "1", "2", "--to", "Receipts"]).unwrap();
        assert_eq!(r, Request::Act { action: "move".into(), messages: vec![1, 2], folder: Some("Receipts".into()) });
    }

    #[test]
    fn saving_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.pdf");
        write_new(&path, b"one").unwrap();
        assert!(write_new(&path, b"two").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"one");
    }
}
