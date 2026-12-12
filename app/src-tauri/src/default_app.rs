//! yoji as the system's default mail app: `mailto:` links open its composer,
//! and `yoji://` links open a message.
//!
//! On macOS, both schemes are declared in the bundle's Info.plist
//! (scripts/mac-bundle.sh) and set through LaunchServices. On Windows, they
//! are written into the user's registry, and the user picks yoji in
//! Settings, as Windows requires. Elsewhere, yoji uses a desktop entry and
//! xdg-mime.

/// Returns whether yoji currently opens `mailto:` links.
pub fn is_default(bundle: &str) -> Result<bool, String> {
    imp::is_default(bundle)
}

/// Makes yoji the default mail app, as far as the system lets an app do so.
/// Returns a message for the user.
pub fn make_default(handle: &tauri::AppHandle, bundle: &str) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    imp::make_default(handle, bundle, &exe)
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;
    use std::path::Path;

    type CFRef = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(alloc: CFRef, bytes: *const u8, len: isize, encoding: u32, external: u8) -> CFRef;
        fn CFStringGetCString(s: CFRef, buf: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFURLCreateFromFileSystemRepresentation(alloc: CFRef, path: *const u8, len: isize, dir: u8) -> CFRef;
        fn CFRelease(cf: CFRef);
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSCopyDefaultHandlerForURLScheme(scheme: CFRef) -> CFRef;
        fn LSSetDefaultHandlerForURLScheme(scheme: CFRef, bundle: CFRef) -> i32;
        fn LSRegisterURL(url: CFRef, update: u8) -> i32;
    }

    const UTF8: u32 = 0x0800_0100;
    /// kLSApplicationNotFoundErr: LaunchServices does not know the bundle.
    const NOT_FOUND: i32 = -10814;

    /// A Core Foundation object owned by this code.
    struct Owned(CFRef);

    impl Drop for Owned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) }
            }
        }
    }

    fn string(s: &str) -> Owned {
        Owned(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) })
    }

    fn text(s: &Owned) -> Option<String> {
        if s.0.is_null() {
            return None;
        }
        let mut buf = [0u8; 512];
        if unsafe { CFStringGetCString(s.0, buf.as_mut_ptr(), buf.len() as isize, UTF8) } == 0 {
            return None;
        }
        let end = buf.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&buf[..end]).into_owned())
    }

    pub fn handler(scheme: &str) -> Option<String> {
        let scheme = string(scheme);
        text(&Owned(unsafe { LSCopyDefaultHandlerForURLScheme(scheme.0) }))
    }

    pub fn is_default(bundle: &str) -> Result<bool, String> {
        Ok(handler("mailto").is_some_and(|h| h.eq_ignore_ascii_case(bundle)))
    }

    /// Returns the .app bundle yoji runs from: …/yoji.app/Contents/MacOS/yoji.
    fn app_bundle(exe: &Path) -> Option<&Path> {
        let app = exe.parent()?.parent()?.parent()?;
        app.extension().is_some_and(|e| e == "app").then_some(app)
    }

    pub fn make_default(_: &tauri::AppHandle, bundle: &str, exe: &Path) -> Result<String, String> {
        let app = app_bundle(exe).ok_or("yoji 要从 yoji.app 启动，才能设为默认邮件程序")?;
        // Make LaunchServices re-read the bundle's Info.plist, which lists the
        // schemes it opens.
        let path = app.as_os_str().as_encoded_bytes();
        let url = Owned(unsafe {
            CFURLCreateFromFileSystemRepresentation(std::ptr::null(), path.as_ptr(), path.len() as isize, 1)
        });
        if !url.0.is_null() {
            unsafe { LSRegisterURL(url.0, 1) };
        }
        let id = string(bundle);
        for scheme in ["mailto", "yoji"] {
            match unsafe { LSSetDefaultHandlerForURLScheme(string(scheme).0, id.0) } {
                0 => {}
                NOT_FOUND => {
                    return Err(format!("系统还不知道 {} 能打开 {scheme}: 链接，重新打开 yoji 再试", app.display()));
                }
                code => return Err(format!("系统没让设成 {scheme}: 的默认程序（错误 {code}）")),
            }
        }
        Ok("yoji 现在是默认邮件程序了：点 mailto: 链接会在 yoji 里写信".into())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cfstring_round_trip() {
            assert_eq!(text(&string("mailto")), Some("mailto".into()));
            assert_eq!(text(&string("邮件")), Some("邮件".into()));
            assert_eq!(text(&Owned(std::ptr::null())), None);
            // Querying does not crash, whichever app is the handler.
            let _ = handler("mailto");
        }

        #[test]
        fn registers_only_app_bundle() {
            let exe = Path::new("/Users/a/Applications/yoji.app/Contents/MacOS/yoji");
            assert_eq!(app_bundle(exe), Some(Path::new("/Users/a/Applications/yoji.app")));
            assert_eq!(app_bundle(Path::new("/Users/a/yoji/target/debug/yoji")), None);
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;

    use tauri_plugin_opener::OpenerExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CAPABILITIES: &str = r"Software\Clients\Mail\yoji\Capabilities";
    const CHOICE: &str = r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\mailto\UserChoice";

    fn reg(args: &[&str]) -> Result<(bool, String), String> {
        let out = Command::new("reg.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .stderr(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("reg.exe：{e}"))?;
        Ok((out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned()))
    }

    pub fn is_default(_: &str) -> Result<bool, String> {
        let (ok, out) = reg(&["query", CHOICE, "/v", "ProgId"])?;
        Ok(ok && out.contains("yoji.mailto"))
    }

    /// Registry entries as (key, value name or the default value, data).
    pub(super) fn entries(exe: &str) -> Vec<(String, Option<&'static str>, String)> {
        let open = format!("\"{exe}\" \"%1\"");
        let classes = r"HKCU\Software\Classes";
        vec![
            (format!(r"{classes}\yoji"), None, "URL:yoji".into()),
            (format!(r"{classes}\yoji"), Some("URL Protocol"), String::new()),
            (format!(r"{classes}\yoji\shell\open\command"), None, open.clone()),
            (format!(r"{classes}\yoji.mailto"), None, "yoji mailto".into()),
            (format!(r"{classes}\yoji.mailto\shell\open\command"), None, open),
            (format!(r"HKCU\{CAPABILITIES}"), Some("ApplicationName"), "yoji".into()),
            (format!(r"HKCU\{CAPABILITIES}"), Some("ApplicationDescription"), "yoji 邮件".into()),
            (format!(r"HKCU\{CAPABILITIES}\URLAssociations"), Some("mailto"), "yoji.mailto".into()),
            (r"HKCU\Software\RegisteredApplications".into(), Some("yoji"), CAPABILITIES.into()),
        ]
    }

    pub fn make_default(handle: &tauri::AppHandle, _: &str, exe: &Path) -> Result<String, String> {
        let exe = exe.to_str().ok_or("yoji 所在的路径不是合法的文字")?;
        for (key, name, data) in entries(exe) {
            let mut args = vec!["add", key.as_str()];
            match name {
                Some(n) => args.extend(["/v", n]),
                None => args.push("/ve"),
            }
            args.extend(["/t", "REG_SZ", "/d", data.as_str(), "/f"]);
            if !reg(&args)?.0 {
                return Err(format!("没能写进注册表：{key}"));
            }
        }
        if is_default("")? {
            return Ok("yoji 已经是默认邮件程序".into());
        }
        // Windows lets only the user choose, so open the Settings page for yoji.
        handle
            .opener()
            .open_url("ms-settings:defaultapps?registeredAppUser=yoji", None::<&str>)
            .map_err(|e| format!("打不开系统设置：{e}"))?;
        Ok("已打开系统设置的「默认应用」：在那里把 MAILTO 的默认程序选成 yoji".into())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn entry_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
        Some(base.join("applications/yoji.desktop"))
    }

    pub fn is_default(_: &str) -> Result<bool, String> {
        let out = Command::new("xdg-mime").args(["query", "default", "x-scheme-handler/mailto"]).output();
        Ok(out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "yoji.desktop"))
    }

    pub fn make_default(_: &tauri::AppHandle, _: &str, exe: &Path) -> Result<String, String> {
        let path = entry_path().ok_or("找不到主目录")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=yoji\nExec=\"{}\" %u\nNoDisplay=true\n\
             MimeType=x-scheme-handler/mailto;x-scheme-handler/yoji;\n",
            exe.display()
        );
        std::fs::write(&path, entry).map_err(|e| format!("{}：{e}", path.display()))?;
        for scheme in ["mailto", "yoji"] {
            let ok = Command::new("xdg-mime")
                .args(["default", "yoji.desktop", &format!("x-scheme-handler/{scheme}")])
                .status()
                .is_ok_and(|s| s.success());
            if !ok {
                return Err("xdg-mime 没能设上默认程序".into());
            }
        }
        Ok("yoji 现在是默认邮件程序了：点 mailto: 链接会在 yoji 里写信".into())
    }
}
