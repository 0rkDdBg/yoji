//! Tests against a release served over HTTP by a minimal local server: the
//! update is found, downloaded, its signature verified, and installed in
//! place of an app bundle and of a single executable.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

use super::*;
use crate::minisign::SecretKey;

/// Serves `files` by path and answers 404 for anything else.
fn serve(listener: TcpListener, files: HashMap<String, Vec<u8>>) {
    let files = Arc::new(files);
    tokio::spawn(async move {
        loop {
            let Ok((mut conn, _)) = listener.accept().await else { return };
            let files = files.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if conn.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head);
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_owned();
                let (status, body) = match files.get(&path) {
                    Some(b) => ("200 OK", b.clone()),
                    None => ("404 Not Found", Vec::new()),
                };
                let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = conn.write_all(reply.as_bytes()).await;
                let _ = conn.write_all(&body).await;
            });
        }
    });
}

/// Serves `archive` as version 0.2.0 with its manifest, signed by `key` over
/// `signed`, and returns the manifest's URL.
async fn release(key: &SecretKey, archive: Vec<u8>, signed: &[u8]) -> Url {
    release_as(key, archive, signed, &archive_name("0.2.0", &platform())).await
}

/// Like [`release`], with `file` as the signed file name.
async fn release_as(key: &SecretKey, archive: Vec<u8>, signed: &[u8], file: &str) -> Url {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let trusted = format!("timestamp:1\tfile:{file}\thashed");
    let asset = Asset {
        url: base.join("yoji-0.2.0.tar.gz").unwrap().to_string(),
        signature: base64::engine::general_purpose::STANDARD.encode(key.sign(signed, &trusted)),
    };
    let manifest = Manifest {
        version: "v0.2.0".into(),
        notes: Some("新的".into()),
        pub_date: Some("2026-12-05T13:00:00Z".into()),
        platforms: [(platform(), asset)].into(),
    };
    let files = [
        ("/latest.json".to_owned(), serde_json::to_vec(&manifest).unwrap()),
        ("/yoji-0.2.0.tar.gz".to_owned(), archive),
    ];
    serve(listener, files.into());
    base.join("latest.json").unwrap()
}

fn app(dir: &Path, program: &str) -> PathBuf {
    let app = dir.join("yoji.app");
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::write(app.join("Contents/Info.plist"), "<plist/>").unwrap();
    fs::write(app.join("Contents/MacOS/yoji"), program).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(app.join("Contents/MacOS/yoji"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    app
}

fn v(s: &str) -> semver::Version {
    version(s).unwrap()
}

#[test]
fn offers_only_newer_build_for_platform() {
    let asset = Asset { url: "https://example.com/y.tar.gz".into(), signature: "s".into() };
    let manifest = |version: &str| Manifest {
        version: version.into(),
        notes: Some(" ".into()),
        pub_date: None,
        platforms: [("darwin-aarch64".to_owned(), asset.clone())].into(),
    };
    let u = offer(manifest("v0.2.0"), &v("0.1.0"), "darwin-aarch64").unwrap().unwrap();
    assert_eq!((u.version.as_str(), u.current.as_str(), u.notes), ("0.2.0", "0.1.0", None));
    assert_eq!(offer(manifest("0.1.0"), &v("0.1.0"), "darwin-aarch64").unwrap(), None);
    assert_eq!(offer(manifest("0.1.0"), &v("0.1.1"), "darwin-aarch64").unwrap(), None, "an older one");
    assert!(offer(manifest("0.1.1-beta.1"), &v("0.1.0"), "darwin-aarch64").unwrap().is_some());
    assert_eq!(offer(manifest("0.2.0"), &v("0.1.0"), "windows-x86_64"), Err(Error::NoBuild("windows-x86_64".into())));
    assert!(matches!(offer(manifest("latest"), &v("0.1.0"), "darwin-aarch64"), Err(Error::Bad(_))));
}

#[tokio::test]
async fn installs_signed_app_release() {
    let dir = tempfile::tempdir().unwrap();
    let built = tempfile::tempdir().unwrap();
    let archive = pack(&app(built.path(), "new")).unwrap();
    let key = SecretKey::generate().unwrap();
    let url = release(&key, archive.clone(), &archive).await;

    assert_eq!(check(&url, &v("0.2.0")).await.unwrap(), None, "the same version");
    let update = check(&url, &v("0.1.0")).await.unwrap().expect("a newer one");
    assert_eq!((update.version.as_str(), update.notes.as_deref()), ("0.2.0", Some("新的")));
    let mut heard = Vec::new();
    let data = fetch(&update, &key.public_line(), |got, total| heard.push((got, total))).await.unwrap();
    assert_eq!(data, archive);
    assert_eq!(heard.last(), Some(&(archive.len() as u64, Some(archive.len() as u64))));

    let target = Target::Bundle(app(dir.path(), "old"));
    let kept = install(&data, &target).unwrap();
    let program = dir.path().join("yoji.app/Contents/MacOS/yoji");
    assert_eq!(fs::read_to_string(&program).unwrap(), "new");
    assert_eq!(fs::read_to_string(kept.join("Contents/MacOS/yoji")).unwrap(), "old");
    assert_eq!(kept, dir.path().join("yoji.app.before-update"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&program).unwrap().permissions().mode() & 0o111, 0o111, "still runs");
    }
    // A second install replaces the copy kept last time.
    install(&data, &target).unwrap();
    assert_eq!(fs::read_to_string(kept.join("Contents/MacOS/yoji")).unwrap(), "new");
    let left: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(left.len(), 2, "nothing else left behind: {left:?}");
}

#[tokio::test]
async fn replaces_program_and_rejects_forged() {
    let dir = tempfile::tempdir().unwrap();
    let built = tempfile::tempdir().unwrap();
    fs::write(built.path().join("yoji.exe"), "new").unwrap();
    let archive = pack(&built.path().join("yoji.exe")).unwrap();
    let key = SecretKey::generate().unwrap();
    let exe = dir.path().join("yoji.exe");
    fs::write(&exe, "old").unwrap();
    let target = Target::Program(exe.clone());

    // A signature over different data is rejected.
    let url = release(&key, archive.clone(), b"what was really released").await;
    let update = check(&url, &v("0.1.0")).await.unwrap().unwrap();
    assert_eq!(fetch(&update, &key.public_line(), |_, _| {}).await, Err(Error::Signature));
    // Signed with another key.
    let url = release(&SecretKey::generate().unwrap(), archive.clone(), &archive).await;
    let update = check(&url, &v("0.1.0")).await.unwrap().unwrap();
    assert_eq!(fetch(&update, &key.public_line(), |_, _| {}).await, Err(Error::Signature));
    // A genuinely signed archive of another version or platform.
    for file in [archive_name("0.1.5", &platform()), archive_name("0.2.0", "plan9-mips")] {
        let url = release_as(&key, archive.clone(), &archive, &file).await;
        let update = check(&url, &v("0.1.0")).await.unwrap().unwrap();
        assert!(matches!(fetch(&update, &key.public_line(), |_, _| {}).await, Err(Error::Bad(_))), "{file}");
    }
    assert_eq!(fs::read_to_string(&exe).unwrap(), "old");

    let url = release(&key, archive.clone(), &archive).await;
    let update = check(&url, &v("0.1.0")).await.unwrap().unwrap();
    let data = fetch(&update, &key.public_line(), |_, _| {}).await.unwrap();
    let kept = install(&data, &target).unwrap();
    assert_eq!(fs::read_to_string(&exe).unwrap(), "new");
    assert_eq!(fs::read_to_string(kept).unwrap(), "old");

    // An archive without the program leaves the installed one untouched.
    let empty = tempfile::tempdir().unwrap();
    fs::create_dir(empty.path().join("docs")).unwrap();
    assert!(matches!(install(&pack(&empty.path().join("docs")).unwrap(), &target), Err(Error::Bad(_))));
    assert_eq!(fs::read_to_string(&exe).unwrap(), "new");

    assert_eq!(check(&url.join("missing.json").unwrap(), &v("0.1.0")).await, Err(Error::Status(404)));
}
