//! Disk cache of fetched images, keyed by the hash of their URL. Displaying a
//! message again fetches nothing, so there is no traffic and the sender sees
//! no second "opened".

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::{Image, known_type};

pub(crate) struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(dir: PathBuf) -> Cache {
        Cache { dir }
    }

    fn path(&self, url: &str) -> PathBuf {
        let hash: String = Sha256::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        self.dir.join(&hash[..2]).join(hash)
    }

    /// Returns the cached image, if any. The file holds its type on the first
    /// line, then its bytes.
    pub fn get(&self, url: &str) -> Option<Image> {
        let data = std::fs::read(self.path(url)).ok()?;
        let at = data.iter().position(|&b| b == b'\n')?;
        let mime = known_type(std::str::from_utf8(&data[..at]).ok()?)?;
        Some(Image { mime, bytes: data[at + 1..].to_vec(), density: 1.0 })
    }

    pub fn put(&self, url: &str, image: &Image) {
        let path = self.path(url);
        let Some(dir) = path.parent() else { return };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let mut data = Vec::with_capacity(image.mime.len() + 1 + image.bytes.len());
        data.extend_from_slice(image.mime.as_bytes());
        data.push(b'\n');
        data.extend_from_slice(&image.bytes);
        let part = path.with_extension("part");
        if std::fs::write(&part, data).is_ok() && std::fs::rename(&part, &path).is_err() {
            let _ = std::fs::remove_file(&part);
        }
    }

    /// Removes entries older than `age`, then the oldest ones until the rest
    /// fits in `bytes`. Returns the number of files removed.
    pub fn prune(&self, age: Duration, bytes: u64) -> usize {
        let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
        for dir in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            for file in std::fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                if let Ok(meta) = file.metadata()
                    && meta.is_file()
                {
                    files.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), meta.len(), file.path()));
                }
            }
        }
        files.sort();
        let now = SystemTime::now();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        let mut gone = 0;
        for (when, size, path) in files {
            let old = now.duration_since(when).is_ok_and(|d| d >= age);
            if (old || total > bytes) && std::fs::remove_file(&path).is_ok() {
                total -= size;
                gone += 1;
            }
        }
        gone
    }
}
