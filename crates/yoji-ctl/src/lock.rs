//! Lock that lets one program at a time use the store and sync: the app
//! while it runs, or yoji-cli while the app does not. The holder of
//! `yoji.lock` in the data directory is that program. The system releases
//! the lock when the process ends, however it ends.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// The held lock. Dropping it releases the lock.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    /// Takes the lock, or returns `None` while another program holds it.
    /// `data_dir` must exist.
    pub fn try_acquire(data_dir: &Path) -> io::Result<Option<InstanceLock>> {
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(data_dir.join("yoji.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(InstanceLock { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }

    /// Takes the lock, waiting up to `patience` for it.
    pub fn acquire(data_dir: &Path, patience: Duration) -> io::Result<Option<InstanceLock>> {
        let start = Instant::now();
        loop {
            if let Some(lock) = InstanceLock::try_acquire(data_dir)? {
                return Ok(Some(lock));
            }
            if start.elapsed() >= patience {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let first = InstanceLock::try_acquire(dir.path()).unwrap().expect("free");
        assert!(InstanceLock::try_acquire(dir.path()).unwrap().is_none());
        assert!(InstanceLock::acquire(dir.path(), Duration::from_millis(300)).unwrap().is_none());
        drop(first);
        assert!(InstanceLock::try_acquire(dir.path()).unwrap().is_some());
    }
}
