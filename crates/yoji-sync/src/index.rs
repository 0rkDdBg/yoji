//! Full-text indexing. It runs apart from the sync tasks, so that it works
//! offline and a slow parse never holds up the connection.

use std::time::Duration;

use yoji_store::IndexJob;

use crate::Db;
use crate::convert::TLD;

/// Maximum number of body characters that go into the index.
const MAX_BODY_CHARS: usize = 100_000;

/// Returns the text of a message for the index: its text part (or its HTML
/// as text), followed by its attachment names.
pub fn body_text(raw: &[u8], charset: Option<&str>) -> Option<String> {
    let parsed = yoji_mime::parse(raw, yoji_mime::Hints { tld: Some(TLD), charset }).ok()?;
    let mut out: String = parsed.text.unwrap_or_default().chars().take(MAX_BODY_CHARS).collect();
    for a in &parsed.attachments {
        if let Some(name) = &a.name {
            out.push('\n');
            out.push_str(name);
        }
    }
    Some(out)
}

/// Indexes up to `limit` due messages and returns how many were indexed.
/// The store is locked while reading raw files and writing, but not while
/// parsing.
pub fn index_step(db: &Db, limit: usize) -> yoji_store::Result<usize> {
    let lock = || db.lock().unwrap_or_else(|e| e.into_inner());
    let jobs = lock().index_due(limit)?;
    let mut docs: Vec<(IndexJob, Option<String>)> = Vec::with_capacity(jobs.len());
    for job in jobs {
        let raw = if job.has_body { lock().raw(job.message_id).ok().flatten() } else { None };
        // A message whose body went missing is indexed without it. The store
        // has already marked the body for fetching again.
        let job = IndexJob { has_body: raw.is_some(), ..job };
        let charset = lock().charset_override(job.message_id).ok().flatten();
        docs.push((job, raw.as_deref().and_then(|raw| body_text(raw, charset.as_deref()))));
    }
    let n = docs.len();
    if n > 0 {
        lock().write_index(&docs)?;
    }
    Ok(n)
}

/// Runs `index_step` forever on its own thread: quickly while there is a
/// backlog, and every few seconds once it is cleared.
pub fn spawn_indexer(db: Db) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("yoji-index".into())
        .spawn(move || {
            loop {
                let pause = match index_step(&db, 50) {
                    Ok(0) => Duration::from_secs(3),
                    Ok(_) => Duration::from_millis(10),
                    Err(_) => Duration::from_secs(30),
                };
                std::thread::sleep(pause);
            }
        })
        .expect("spawning the index thread")
}
