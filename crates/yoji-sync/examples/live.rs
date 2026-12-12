//! Syncs a real account into a local store and reports the result, to check
//! the engine against a real server.
//!
//!     cargo run --release -p yoji-sync --example live -- <user> <data-dir> [host]
//!
//! The password (for 163, the authorization code) is read from YOJI_PASSWORD
//! or prompted for. Keep the data directory outside the repository, because
//! it holds mail.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use yoji_store::{NewAccount, Security, Store};
use yoji_sync::{AccountConfig, Event, Server, SyncState, Timing, spawn_account};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [user, dir, rest @ ..] = args.as_slice() else {
        eprintln!("usage: live <user> <data-dir> [host]");
        std::process::exit(2);
    };
    let host = rest.first().cloned().unwrap_or_else(|| "imap.163.com".into());
    let password = match std::env::var("YOJI_PASSWORD") {
        Ok(p) => p,
        Err(_) => rpassword::prompt_password(format!("password for {user}: ")).expect("read password"),
    };
    let store = Store::open(std::path::Path::new(dir)).expect("open store");
    let account = match store.account_by_email(user).expect("query") {
        Some(id) => id,
        None => store
            .add_account(&NewAccount {
                email: user.clone(),
                display_name: user.clone(),
                imap_host: host.clone(),
                imap_port: 993,
                imap_security: Security::Tls,
                smtp_host: None,
                smtp_port: None,
                smtp_security: Security::Tls,
                username: user.clone(),
                auth: yoji_store::Auth::Password,
            })
            .expect("add account"),
    };
    let db = Arc::new(Mutex::new(store));
    let (tx, mut events) = mpsc::unbounded_channel();
    let timing = Timing { prefetch_days: 7, ..Timing::default() };
    let config = AccountConfig {
        account,
        server: Server::Tls { host, port: 993 },
        username: user.clone(),
        secret: yoji_sync::Secret::Password(password),
        timing,
        never_junk: Default::default(),
        presence: Default::default(),
    };
    let started = Instant::now();
    let handle = spawn_account(db.clone(), config, tx);
    let mut changes = 0usize;
    loop {
        let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(600), events.recv()).await else {
            eprintln!("no progress for 10 minutes; giving up");
            break;
        };
        match event {
            Event::State { state: SyncState::Idle, .. } => break,
            Event::State { state, .. } => println!("{:>6.1}s  {state:?}", started.elapsed().as_secs_f64()),
            Event::Changed { .. } => {
                changes += 1;
                if changes.is_multiple_of(10) {
                    println!("{:>6.1}s  {changes} batches stored", started.elapsed().as_secs_f64());
                }
            }
            Event::NewMail { messages, .. } => println!("new mail: {}", messages.len()),
            Event::OpFailed { label, error, .. } => println!("operation {label} failed: {error}"),
            _ => {}
        }
    }
    println!("\nsynced in {:.1}s\n", started.elapsed().as_secs_f64());
    {
        let store = db.lock().unwrap();
        let counts = store.counts(account).expect("counts");
        println!("{:<14} {:<8} {:>7} {:>7} {:>7}  backfill", "mailbox", "role", "server", "local", "unread");
        for m in store.mailboxes(account).expect("mailboxes") {
            let c = counts.iter().find(|c| c.mailbox_id == m.id);
            println!(
                "{:<14} {:<8} {:>7} {:>7} {:>7}  {}",
                m.name,
                m.role.map(|r| r.as_str()).unwrap_or("-"),
                m.exists_count.map_or("-".into(), |n| n.to_string()),
                c.map_or(0, |c| c.total),
                c.map_or(0, |c| c.unread),
                if m.backfill_done { "done" } else { "partial" }
            );
        }
        let mut broken = 0;
        let mut total = 0;
        for m in store.mailboxes(account).expect("mailboxes") {
            for row in store.list(m.id, 0, 1_000_000).expect("list") {
                total += 1;
                if row.subject.as_deref().unwrap_or_default().contains('\u{FFFD}')
                    || row.from_name.as_deref().unwrap_or_default().contains('\u{FFFD}')
                {
                    broken += 1;
                }
            }
        }
        println!("\n{total} messages, {broken} with U+FFFD in the subject or sender name");
    }
    handle.shutdown().await;
}
