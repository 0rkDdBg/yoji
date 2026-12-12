//! Inbox watcher. A second connection watches the inbox and tells the
//! account's task when it changes, so new mail shows in seconds rather than
//! at the next poll. It uses IDLE where the server supports it, and STATUS
//! every few seconds otherwise. On 163, which has no IDLE, a session that
//! keeps the inbox selected learns of changes about nine seconds late
//! (NOOP) and never of flag changes, while STATUS sees new, deleted and read
//! mail immediately.

use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedSender, WeakUnboundedSender};
use yoji_imap::{Session, Untagged};

use crate::account::{Stream, open};
use crate::{AccountConfig, Command, Event};

/// Stops the watcher when dropped.
pub(crate) struct Guard(tokio::task::JoinHandle<()>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) fn spawn(
    config: &AccountConfig,
    task: WeakUnboundedSender<Command>,
    events: UnboundedSender<Event>,
) -> Option<Guard> {
    let every = config.timing.watch_interval?;
    Some(Guard(tokio::spawn(run(config.clone(), every, task, events))))
}

enum End {
    /// The account's task is gone.
    Stopped,
    /// The server refused the login. Retrying could lock the account.
    Refused(String),
    Lost(yoji_imap::Error),
}

async fn run(
    config: AccountConfig,
    every: Duration,
    task: WeakUnboundedSender<Command>,
    events: UnboundedSender<Event>,
) {
    let note = |text: String| {
        let _ = events.send(Event::Note { account: config.account, mailbox: None, text });
    };
    let mut wait = Duration::from_secs(5);
    loop {
        let started = Instant::now();
        match session(&config, every, &task).await {
            End::Stopped => return,
            End::Refused(why) => {
                note(format!("收件箱观察连接登录被拒，不再重试：{why}"));
                return;
            }
            End::Lost(e) => {
                if started.elapsed() > Duration::from_secs(300) {
                    wait = Duration::from_secs(5);
                }
                note(format!("收件箱观察连接断开：{e}；{} 秒后重连", wait.as_secs()));
                tokio::time::sleep(wait).await;
                wait = (wait * 2).min(Duration::from_secs(300));
            }
        }
    }
}

async fn session(config: &AccountConfig, every: Duration, task: &WeakUnboundedSender<Command>) -> End {
    let mut s = match open(&config.server, &config.username, &config.secret, config.timing.timeout).await {
        Ok(s) => s,
        Err(yoji_imap::Error::No { text, .. }) => return End::Refused(text),
        Err(e) => return End::Lost(e),
    };
    let result = if s.has_capability("IDLE") {
        idle(&mut s, task).await
    } else {
        let t = &config.timing;
        status(&mut s, every, (t.watch_max, t.away_watch_max), config.presence.clone(), task).await
    };
    match result {
        Ok(()) => End::Stopped,
        Err(e) => End::Lost(e),
    }
}

/// Notifies the account's task if `changed`. Returns false once the task is
/// gone.
fn tell(task: &WeakUnboundedSender<Command>, changed: bool) -> bool {
    match task.upgrade() {
        Some(t) => !changed || t.send(Command::InboxChanged).is_ok(),
        None => false,
    }
}

/// Runs IDLE in the inbox, where the server reports any change.
async fn idle(s: &mut Session<Stream>, task: &WeakUnboundedSender<Command>) -> yoji_imap::Result<()> {
    let mut exists = s.select("INBOX").await?.exists;
    loop {
        // Servers end IDLE after 30 minutes, so restart it before that.
        let heard = s.idle(Duration::from_secs(25 * 60), std::future::pending()).await?;
        let mut changed = false;
        for u in &heard {
            match u {
                Untagged::Exists(n) if *n != exists => {
                    exists = *n;
                    changed = true;
                }
                Untagged::Expunge(_) => {
                    exists = exists.saturating_sub(1);
                    changed = true;
                }
                Untagged::Fetch(_) => changed = true,
                _ => {}
            }
        }
        if !tell(task, changed) {
            return Ok(());
        }
    }
}

/// Polls the inbox with STATUS every `every`, with nothing selected. A
/// session that keeps the inbox selected sees 163's changes about nine
/// seconds late, while STATUS sees them immediately. A change in the message
/// count means new or deleted mail, and a change in the unread count means
/// mail read elsewhere.
///
/// After a change, the window regaining focus or a refresh, the next check
/// is `every` away, and each quiet check doubles the wait: 1, 2, 4, 8
/// seconds, then every 10 (`max.0`), or up to 30 while the window is in the
/// background (`max.1`). Regaining focus and refreshing also trigger an
/// immediate check.
async fn status(
    s: &mut Session<Stream>,
    every: Duration,
    max: (Duration, Duration),
    mut presence: crate::Presence,
    task: &WeakUnboundedSender<Command>,
) -> yoji_imap::Result<()> {
    let mut last = None;
    let mut quiet = 0u32;
    let mut focused = presence.focused();
    let mut refreshes = presence.refreshes();
    loop {
        let st = s.status("INBOX", &["MESSAGES", "UNSEEN"]).await?;
        let now = (st.messages, st.unseen);
        let changed = last.is_some_and(|l| l != now);
        last = Some(now);
        if !tell(task, changed) {
            return Ok(());
        }
        if changed {
            quiet = 0;
        }
        let cap = if presence.focused() { max.0 } else { max.1 };
        let wait = crate::backed_off(every, quiet, cap);
        quiet += 1;
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = presence.changed() => {
                let came_back = presence.focused() && !focused;
                let refreshed = presence.refreshes() != refreshes;
                focused = presence.focused();
                refreshes = presence.refreshes();
                if came_back || refreshed {
                    quiet = 0;
                }
            }
        }
    }
}
