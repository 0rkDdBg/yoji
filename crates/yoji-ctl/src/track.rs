//! Waiting for events from elsewhere: a sync round finishing, or the user
//! deciding about a draft.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::{Notify, watch};
use yoji_store::{AccountId, DraftId};
use yoji_sync::{Event, SyncState};

use crate::proto::Outcome;

/// An account's sync progress, as reported by its events.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Seen {
    pub state: Option<SyncState>,
    /// Number of times the account became idle, with every due folder
    /// checked and the queue run.
    pub rests: u64,
}

/// Every account's [`Seen`], updated from the sync events.
#[derive(Debug)]
pub struct Progress(watch::Sender<HashMap<AccountId, Seen>>);

impl Default for Progress {
    fn default() -> Progress {
        Progress(watch::Sender::new(HashMap::new()))
    }
}

impl Progress {
    pub fn observe(&self, event: &Event) {
        if let Event::State { account, state } = event {
            self.0.send_modify(|all| {
                let seen = all.entry(*account).or_default();
                if *state == SyncState::Idle {
                    seen.rests += 1;
                }
                seen.state = Some(state.clone());
            });
        }
    }

    pub fn snapshot(&self) -> HashMap<AccountId, Seen> {
        self.0.borrow().clone()
    }

    /// Waits up to `patience` until each of `accounts` has become idle since
    /// `since`, or has stopped trying for now (offline, login refused).
    /// Returns whether all did.
    pub async fn settled(&self, accounts: &[AccountId], since: &HashMap<AccountId, Seen>, patience: Duration) -> bool {
        let mut rx = self.0.subscribe();
        let done = |now: &HashMap<AccountId, Seen>| {
            accounts.iter().all(|a| {
                let before = since.get(a).map_or(0, |s| s.rests);
                now.get(a).is_some_and(|s| {
                    s.rests > before
                        || matches!(s.state, Some(SyncState::Offline { .. } | SyncState::AuthFailed { .. }))
                })
            })
        };
        let wait = async {
            loop {
                if done(&rx.borrow_and_update()) {
                    return;
                }
                if rx.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        tokio::time::timeout(patience, wait).await.is_ok()
    }
}

/// Outcomes of drafts handed over for sending, for callers that wait on
/// them.
#[derive(Debug, Default)]
pub struct Outcomes {
    known: Mutex<HashMap<DraftId, Outcome>>,
    changed: Notify,
}

impl Outcomes {
    pub fn record(&self, draft: DraftId, outcome: Outcome) {
        self.known.lock().unwrap_or_else(|e| e.into_inner()).insert(draft, outcome);
        self.changed.notify_waiters();
    }

    /// Drops a draft's previous outcome before it is handed over again.
    pub fn forget(&self, draft: DraftId) {
        self.known.lock().unwrap_or_else(|e| e.into_inner()).remove(&draft);
    }

    pub fn get(&self, draft: DraftId) -> Option<Outcome> {
        self.known.lock().unwrap_or_else(|e| e.into_inner()).get(&draft).cloned()
    }

    /// Returns the draft's outcome, waiting up to `patience` for one.
    pub async fn wait(&self, draft: DraftId, patience: Duration) -> Option<Outcome> {
        let deadline = tokio::time::Instant::now() + patience;
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(o) = self.get(draft) {
                return Some(o);
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[tokio::test]
    async fn settles_after_snapshot() {
        let p = Arc::new(Progress::default());
        let idle = |account| Event::State { account, state: SyncState::Idle };
        p.observe(&idle(1));
        let since = p.snapshot();
        assert!(!p.settled(&[1], &since, Duration::from_millis(50)).await, "idle before the snapshot does not count");
        let q = p.clone();
        let waiting = tokio::spawn(async move { q.settled(&[1, 2], &since, Duration::from_secs(5)).await });
        p.observe(&Event::State { account: 1, state: SyncState::Syncing });
        p.observe(&idle(1));
        p.observe(&Event::State { account: 2, state: SyncState::AuthFailed { error: "no".into() } });
        assert!(waiting.await.unwrap(), "one idle, the other refused");
    }

    #[tokio::test]
    async fn outcome_wakes_waiter() {
        let o = Arc::new(Outcomes::default());
        assert_eq!(o.wait(7, Duration::from_millis(30)).await, None);
        let p = o.clone();
        let waiting = tokio::spawn(async move { p.wait(7, Duration::from_secs(5)).await });
        tokio::time::sleep(Duration::from_millis(20)).await;
        o.record(7, Outcome::Kept);
        assert_eq!(waiting.await.unwrap(), Some(Outcome::Kept));
        o.forget(7);
        assert_eq!(o.get(7), None);
    }
}
