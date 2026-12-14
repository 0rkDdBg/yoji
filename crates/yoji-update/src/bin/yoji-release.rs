//! Produces the files a yoji release publishes for the updater: the signing
//! key, and for each platform's build a signed archive and its entry in
//! `latest.json`. Uploading them is left to whoever runs the tool.
//!
//!   yoji-release keygen <dir>
//!       Generates a new key: <dir>/update.key (secret, never committed to
//!       the repository) and <dir>/update.pub. Prints the public key line
//!       yoji is built with (YOJI_UPDATE_PUBKEY).
//!   yoji-release pubkey <key>
//!       Prints that line again.
//!   yoji-release add --key <key> --out <dir> --version <x.y.z> --url <base URL>
//!                    [--notes <text> | --notes-file <file>] <platform> <yoji.app | yoji.exe>
//!       Packs the build into <dir>/yoji-<version>-<platform>.tar.gz, signs it
//!       (writing a .sig next to it), and adds it to <dir>/latest.json with
//!       the URL <base URL>/<file name>. Platforms are darwin-aarch64,
//!       darwin-x86_64, windows-x86_64, ….
//!   yoji-release check <dir> <public key>
//!       Verifies each archive listed in <dir>/latest.json, found in <dir> by
//!       its file name, against the public key (its line or its file), the
//!       same way yoji will. Run it before uploading.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use base64::Engine;
use yoji_update::minisign::SecretKey;
use yoji_update::{Asset, Manifest, pack, version};

fn usage() -> String {
    "usage:\n  yoji-release keygen <dir>\n  yoji-release pubkey <key>\n  yoji-release add --key <key> --out <dir> \
     --version <x.y.z> --url <base URL> [--notes <text> | --notes-file <file>] <platform> <yoji.app | yoji.exe>\n  \
     yoji-release check <dir> <public key>"
        .into()
}

fn write_secret(path: &Path, text: &str) -> std::io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    std::io::Write::write_all(&mut options.open(path)?, text.as_bytes())
}

fn keygen(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (secret, public) = (dir.join("update.key"), dir.join("update.pub"));
    if secret.exists() || public.exists() {
        return Err(format!("{} already has a key; not replacing it", dir.display()));
    }
    let key = SecretKey::generate()?;
    write_secret(&secret, &key.to_text()).map_err(|e| format!("{}: {e}", secret.display()))?;
    fs::write(&public, key.public_text()).map_err(|e| format!("{}: {e}", public.display()))?;
    eprintln!("secret key: {} (keep it, back it up, never commit it)", secret.display());
    eprintln!("public key: {}", public.display());
    eprintln!("build yoji with YOJI_UPDATE_PUBKEY set to:");
    println!("{}", key.public_line());
    Ok(())
}

fn load_key(path: &Path) -> Result<SecretKey, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    SecretKey::from_text(&text).map_err(|e| format!("{}: {e}", path.display()))
}

struct Add {
    key: PathBuf,
    out: PathBuf,
    version: String,
    url: String,
    notes: Option<String>,
    platform: String,
    build: PathBuf,
}

fn parse_add(args: &[String]) -> Result<Add, String> {
    let (mut key, mut out, mut ver, mut url, mut notes) = (None, None, None, None, None);
    let mut rest = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| format!("{a} needs a value"));
        match a.as_str() {
            "--key" => key = Some(PathBuf::from(value()?)),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--version" => ver = Some(value()?),
            "--url" => url = Some(value()?),
            "--notes" => notes = Some(value()?),
            "--notes-file" => {
                let f = value()?;
                notes = Some(fs::read_to_string(&f).map_err(|e| format!("{f}: {e}"))?);
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => rest.push(a.clone()),
        }
    }
    let [platform, build] = <[String; 2]>::try_from(rest).map_err(|_| usage())?;
    fn need<T>(o: Option<T>, name: &str) -> Result<T, String> {
        o.ok_or_else(|| format!("{name} is needed\n{}", usage()))
    }
    Ok(Add {
        key: need(key, "--key")?,
        out: need(out, "--out")?,
        version: need(ver, "--version")?,
        url: need(url, "--url")?,
        notes,
        platform,
        build: PathBuf::from(build),
    })
}

fn add(a: Add) -> Result<(), String> {
    let ver = version(&a.version).map_err(|e| e.to_string())?.to_string();
    let key = load_key(&a.key)?;
    if !a.platform.contains('-') {
        return Err(format!("{}: a platform is like darwin-aarch64 or windows-x86_64", a.platform));
    }
    fs::create_dir_all(&a.out).map_err(|e| format!("{}: {e}", a.out.display()))?;
    let name = yoji_update::archive_name(&ver, &a.platform);
    let archive = pack(&a.build).map_err(|e| e.to_string())?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let signature = key.sign(&archive, &format!("timestamp:{now}\tfile:{name}\thashed"));
    fs::write(a.out.join(&name), &archive).map_err(|e| e.to_string())?;
    fs::write(a.out.join(format!("{name}.sig")), &signature).map_err(|e| e.to_string())?;

    let path = a.out.join("latest.json");
    let mut manifest = match fs::read(&path) {
        Ok(text) => serde_json::from_slice::<Manifest>(&text).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(_) => Manifest { version: ver.clone(), notes: None, pub_date: None, platforms: Default::default() },
    };
    if manifest.version != ver {
        eprintln!("latest.json was for {}; starting it over for {ver}", manifest.version);
        manifest = Manifest { version: ver.clone(), notes: None, pub_date: None, platforms: Default::default() };
    }
    if a.notes.is_some() {
        manifest.notes = a.notes.map(|n| n.trim().to_owned());
    }
    manifest.pub_date = Some(rfc3339(now));
    let url = format!("{}/{name}", a.url.trim_end_matches('/'));
    let signature = base64::engine::general_purpose::STANDARD.encode(signature);
    manifest.platforms.insert(a.platform.clone(), Asset { url, signature });
    let json = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&path, json + "\n").map_err(|e| e.to_string())?;
    eprintln!("{}: {} bytes, signed with key {}", a.out.join(&name).display(), archive.len(), key.id());
    eprintln!("{}: {} for {}", path.display(), ver, manifest.platforms.keys().cloned().collect::<Vec<_>>().join(", "));
    Ok(())
}

fn check(dir: &Path, public: &str) -> Result<(), String> {
    let public = match fs::read_to_string(public) {
        Ok(text) => text,
        Err(_) => public.to_owned(),
    };
    let path = dir.join("latest.json");
    let text = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let manifest: Manifest = serde_json::from_slice(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let ver = version(&manifest.version).map_err(|e| e.to_string())?.to_string();
    if manifest.platforms.is_empty() {
        return Err(format!("{}: no platforms", path.display()));
    }
    for (platform, asset) in &manifest.platforms {
        let name = asset.url.rsplit('/').next().unwrap_or_default();
        let file = dir.join(name);
        let data = fs::read(&file).map_err(|e| format!("{platform}: {}: {e}", file.display()))?;
        let comment =
            yoji_update::minisign::verify(&public, &data, &asset.signature).map_err(|e| format!("{platform}: {e}"))?;
        let want = yoji_update::archive_name(&ver, platform);
        if name != want || yoji_update::signed_file(&comment) != Some(want.as_str()) {
            return Err(format!("{platform}: {name} is not signed as {want}"));
        }
        eprintln!("{platform}: {name} ok ({} bytes)", data.len());
    }
    eprintln!(
        "latest.json: {} for {} platform(s), all signed with this key",
        manifest.version,
        manifest.platforms.len()
    );
    Ok(())
}

/// Formats Unix seconds as an RFC 3339 UTC timestamp, to the second.
fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [cmd, dir] if cmd == "keygen" => keygen(Path::new(dir)),
        [cmd, key] if cmd == "pubkey" => {
            println!("{}", load_key(Path::new(key))?.public_line());
            Ok(())
        }
        [cmd, rest @ ..] if cmd == "add" => add(parse_add(rest)?),
        [cmd, dir, public] if cmd == "check" => check(Path::new(dir), public),
        _ => Err(usage()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_795_910_400 + 18_061), "2026-11-29T05:01:01Z");
    }
}
