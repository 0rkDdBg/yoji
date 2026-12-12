//! Watching config files for changes.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Calls `changed` whenever the file's modification time changes, or the
/// file appears or disappears. Polling every second is cheaper than it
/// sounds, and it works with editors that replace the file and with symlinks
/// into a dotfiles repository.
pub fn file(path: PathBuf, mut changed: impl FnMut() + Send + 'static) {
    std::thread::spawn(move || {
        let stamp = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let mut last: Option<SystemTime> = stamp(&path);
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let now = stamp(&path);
            if now != last {
                last = now;
                changed();
            }
        }
    });
}
