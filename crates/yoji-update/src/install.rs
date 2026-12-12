//! Packs a yoji build into a release archive, and installs an archive in
//! place of the running yoji. The archive is unpacked next to the target and
//! swapped in with two renames, so the install is never half done. The
//! replaced copy is kept beside it as `….before-update` until the next
//! update.

use std::fs;
use std::path::{Path, PathBuf};

use crate::Error;

/// The installation an update replaces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A macOS app, `…/yoji.app`.
    Bundle(PathBuf),
    /// A program file, `…\yoji.exe`.
    Program(PathBuf),
}

const KEPT: &str = ".before-update";

fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|f| f == n);
    (named(macos, "MacOS") && named(contents, "Contents") && bundle.extension().is_some_and(|e| e == "app"))
        .then(|| bundle.to_owned())
}

impl Target {
    /// Returns the target for the running yoji.
    pub fn running() -> Result<Target, Error> {
        let exe = std::env::current_exe().map_err(|e| Error::Install(format!("找不到正在跑的 yoji 在哪：{e}")))?;
        Target::of(&exe)
    }

    /// Returns the target whose executable is `exe`. On macOS this is the
    /// app bundle containing it.
    pub fn of(exe: &Path) -> Result<Target, Error> {
        if cfg!(target_os = "macos") {
            bundle_of(exe)
                .map(Target::Bundle)
                .ok_or_else(|| Error::Install("这个 yoji 不是从 .app 里跑的，没法自己换成新的".into()))
        } else {
            Ok(Target::Program(exe.to_owned()))
        }
    }

    pub fn path(&self) -> &Path {
        match self {
            Target::Bundle(p) | Target::Program(p) => p,
        }
    }

    /// Returns the path where the replaced copy is kept.
    pub fn kept(&self) -> PathBuf {
        let mut name = self.path().file_name().unwrap_or_default().to_owned();
        name.push(KEPT);
        self.path().with_file_name(name)
    }
}

/// Packs `path`, a `yoji.app` or an executable, into a release archive: a
/// gzipped tar with `path` at its top level.
pub fn pack(path: &Path) -> Result<Vec<u8>, Error> {
    let fail = |e: std::io::Error| Error::Bad(format!("打不了包 {}：{e}", path.display()));
    let name = path.file_name().ok_or_else(|| Error::Bad(format!("{} 不是文件", path.display())))?;
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    let mut tar = tar::Builder::new(gz);
    tar.follow_symlinks(false);
    tar.mode(tar::HeaderMode::Deterministic);
    if path.is_dir() {
        tar.append_dir_all(name, path).map_err(fail)?;
    } else {
        tar.append_path_with_name(path, name).map_err(fail)?;
    }
    tar.into_inner().and_then(|gz| gz.finish()).map_err(fail)
}

fn unpack(archive: &[u8], into: &Path) -> Result<(), Error> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    tar.set_preserve_permissions(true);
    tar.set_preserve_mtime(true);
    tar.unpack(into).map_err(|e| Error::Bad(format!("解不开下载的包：{e}")))
}

/// Returns the entry in the unpacked archive that replaces `target`.
fn pick(unpacked: &Path, target: &Target) -> Result<PathBuf, Error> {
    let entries: Vec<PathBuf> = fs::read_dir(unpacked)
        .map_err(|e| Error::Install(e.to_string()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("._")))
        .collect();
    match target {
        Target::Bundle(_) => {
            let apps: Vec<&PathBuf> = entries
                .iter()
                .filter(|p| p.extension().is_some_and(|e| e == "app") && p.join("Contents/Info.plist").is_file())
                .collect();
            match apps[..] {
                [app] => Ok(app.clone()),
                _ => Err(Error::Bad("下载的包里没有 .app".into())),
            }
        }
        Target::Program(path) => {
            let files: Vec<&PathBuf> = entries.iter().filter(|p| p.is_file()).collect();
            let same = files.iter().find(|p| p.file_name() == path.file_name()).copied();
            let only = if files.len() == 1 { Some(files[0]) } else { None };
            same.or(only).cloned().ok_or_else(|| Error::Bad("下载的包里没有程序文件".into()))
        }
    }
}

fn remove(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Moves `path` to `kept`, then moves `new` to `path`.
fn swap(new: &Path, path: &Path, kept: &Path) -> Result<(), Error> {
    remove(kept).map_err(|e| Error::Install(format!("去不掉上次留下的 {}：{e}", kept.display())))?;
    fs::rename(path, kept).map_err(|e| Error::Install(format!("挪不开现在的 yoji（{e}）")))?;
    if let Err(e) = fs::rename(new, path) {
        let _ = fs::rename(kept, path);
        return Err(Error::Install(format!("新的放不进去（{e}），旧的放回原处了")));
    }
    Ok(())
}

/// Installs the contents of `archive` in place of `target`. Returns the
/// path where the old copy is kept.
pub fn install(archive: &[u8], target: &Target) -> Result<PathBuf, Error> {
    let path = target.path();
    let dir = path.parent().ok_or_else(|| Error::Install(format!("{} 没有上一层", path.display())))?;
    // Stage next to the target so the renames stay on one file system.
    let staging = dir.join(format!(".yoji-update-{}", std::process::id()));
    let _ = remove(&staging);
    fs::create_dir(&staging).map_err(|e| {
        Error::Install(format!("{} 里不让写（{e}）：把 yoji 放到自己能改的地方，或者手动换", dir.display()))
    })?;
    let kept = target.kept();
    let done = unpack(archive, &staging).and_then(|()| pick(&staging, target)).and_then(|new| swap(&new, path, &kept));
    let _ = remove(&staging);
    done.map(|()| kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bundle_and_kept_path() {
        let p = |s: &str| PathBuf::from(s);
        assert_eq!(bundle_of(&p("/Applications/yoji.app/Contents/MacOS/yoji")), Some(p("/Applications/yoji.app")));
        assert_eq!(bundle_of(&p("/Users/me/yoji/target/release/yoji")), None);
        assert_eq!(
            Target::Bundle(p("/Users/me/Applications/yoji.app")).kept(),
            p("/Users/me/Applications/yoji.app.before-update")
        );
        assert_eq!(Target::Program(p("C:/yoji/yoji.exe")).kept(), p("C:/yoji/yoji.exe.before-update"));
    }
}
