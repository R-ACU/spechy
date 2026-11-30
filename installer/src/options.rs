//! What Setup does around the inner NSIS setup: folder, Start with Windows (the same Run value
//! as `src-tauri/src/autostart.rs`, plus `launchAtLogin` in settings.json, otherwise Spechy
//! switches the Run value off again on its first start), desktop shortcut (NSIS creates it in
//! silent mode by itself, so "off" removes the one it just wrote), launch, and the diagnosis of
//! a failed run.
use std::path::{Path, PathBuf};

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "Spechy";
/// Where Tauri's NSIS setup remembers the folder (MANUPRODUCTKEY, default value).
pub const LOCATION_KEY: &str = r"Software\Remo\Spechy";

#[derive(Clone, Debug)]
pub enum RunTarget {
    Registry,
    /// TESTCODE (2026-11-29): sandbox stand-in for the Run value.
    #[cfg_attr(not(any(test, feature = "sandbox")), allow(dead_code))]
    File(PathBuf),
}

#[derive(Clone, Debug)]
pub struct Places {
    pub run: RunTarget,
    pub desktop: PathBuf,
    pub start_menu: PathBuf,
    pub settings: PathBuf,
    pub default_dir: PathBuf,
    /// TESTCODE (2026-11-29): set in sandbox builds, handed to the dummy payload.
    pub sandbox: Option<PathBuf>,
}

#[cfg(feature = "sandbox")]
pub fn sandbox_root() -> PathBuf {
    // TESTCODE (2026-11-29): everything the dummy run touches lives here.
    std::env::temp_dir().join("spechy-setup-sandbox")
}

pub fn places() -> Places {
    #[cfg(feature = "sandbox")]
    {
        // TESTCODE (2026-11-29): sandbox places, never the real ones.
        let root = sandbox_root();
        let _ = std::fs::create_dir_all(root.join("Desktop"));
        let _ = std::fs::create_dir_all(root.join("StartMenu"));
        return Places {
            run: RunTarget::File(root.join("run-value.txt")),
            desktop: root.join("Desktop"),
            start_menu: root.join("StartMenu"),
            settings: root.join("com.remo.spechy").join("settings.json"),
            default_dir: root.join("Spechy"),
            sandbox: Some(root),
        };
    }
    #[allow(unreachable_code)]
    {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        Places {
            run: RunTarget::Registry,
            desktop: sys::known_folder_desktop().unwrap_or_else(|| home().join("Desktop")),
            start_menu: roaming.join(r"Microsoft\Windows\Start Menu\Programs"),
            settings: roaming.join("com.remo.spechy").join("settings.json"),
            default_dir: local.join("Spechy"),
            sandbox: None,
        }
    }
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// The folder NSIS would pick on its own: the previous installation, else the default.
pub fn install_dir(places: &Places) -> PathBuf {
    let previous = match &places.sandbox {
        Some(root) => std::fs::read_to_string(root.join("install-location.txt")).ok().map(|s| s.trim().to_string()),
        None => sys::read_hkcu_string(LOCATION_KEY, ""),
    };
    previous.filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| places.default_dir.clone())
}

pub fn exe(dir: &Path) -> PathBuf {
    dir.join("spechy.exe")
}

/// The Run value autostart.rs writes: quoted exe path plus `--minimized`.
pub fn run_command(dir: &Path) -> String {
    format!("\"{}\" --minimized", exe(dir).display())
}

pub fn set_autostart(places: &Places, dir: &Path, enabled: bool) -> Result<(), String> {
    match &places.run {
        RunTarget::Registry => {
            if enabled {
                sys::write_hkcu_string(RUN_KEY, RUN_VALUE, &run_command(dir))
            } else {
                sys::delete_hkcu_value(RUN_KEY, RUN_VALUE)
            }
        }
        RunTarget::File(path) => {
            if enabled {
                std::fs::write(path, run_command(dir)).map_err(|e| e.to_string())
            } else {
                let _ = std::fs::remove_file(path);
                Ok(())
            }
        }
    }
}

/// Keeps Spechy's own setting in step with the Run value. Returns whether the file changed.
/// Without settings.json only "on" needs writing: missing fields fall back to the defaults.
pub fn sync_launch_at_login(settings: &Path, enabled: bool) -> Result<bool, String> {
    let existing = std::fs::read_to_string(settings).ok();
    let mut value: serde_json::Value = match &existing {
        Some(raw) => match serde_json::from_str(raw) {
            Ok(v @ serde_json::Value::Object(_)) => v,
            // Never overwrite a file Spechy itself could not read either.
            _ => return Err("settings.json is not readable; left as it is".into()),
        },
        None if !enabled => return Ok(false),
        None => serde_json::json!({}),
    };
    let obj = value.as_object_mut().expect("object");
    if obj.get("launchAtLogin").and_then(|v| v.as_bool()) == Some(enabled) {
        return Ok(false);
    }
    obj.insert("launchAtLogin".into(), serde_json::Value::Bool(enabled));
    let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    if let Some(parent) = settings.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = settings.with_extension("json.setup-tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, settings).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(true)
}

/// Size and modification time, to see what the inner setup touched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub len: u64,
    pub modified: u128,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    let modified = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    Some(Stamp { len: m.len(), modified })
}

pub fn desktop_link(places: &Places) -> PathBuf {
    places.desktop.join("Spechy.lnk")
}

/// "Desktop shortcut" off: remove the link only if this run wrote it (new or rewritten).
pub fn drop_new_desktop_link(places: &Places, before: Option<Stamp>) -> Result<bool, String> {
    let link = desktop_link(places);
    let now = stamp(&link);
    if now.is_some() && now != before {
        std::fs::remove_file(&link).map_err(|e| e.to_string())?;
        return Ok(true);
    }
    Ok(false)
}

pub fn launch(dir: &Path) -> Result<(), String> {
    let exe = exe(dir);
    std::process::Command::new(&exe)
        .current_dir(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not start {}: {e}", exe.display()))
}

/// "C:\Users\remo\AppData\Local\Spechy" -> "%LOCALAPPDATA%\Spechy" for display.
pub fn display_path(path: &Path) -> String {
    let p = path.display().to_string();
    for var in ["LOCALAPPDATA", "APPDATA", "USERPROFILE"] {
        if let Some(base) = std::env::var_os(var) {
            let base = base.to_string_lossy().trim_end_matches('\\').to_string();
            if !base.is_empty() && p.len() >= base.len() && p[..base.len()].eq_ignore_ascii_case(&base) {
                let rest = &p[base.len()..];
                if rest.is_empty() || rest.starts_with('\\') {
                    return format!("%{var}%{rest}");
                }
            }
        }
    }
    p
}

/// The folder the user picked: installs into "<picked>\Spechy" unless it already is one.
pub fn folder_from_pick(picked: &Path) -> PathBuf {
    let named = picked.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("spechy")).unwrap_or(false);
    if named {
        picked.to_path_buf()
    } else {
        picked.join("Spechy")
    }
}

/// A human reading of a failed run, shown in the error box: (headline, subject, hint).
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnosis {
    pub headline: String,
    pub subject: String,
    pub hint: String,
}

pub fn diagnose(code: i32, dir: &Path) -> Diagnosis {
    let exe = exe(dir);
    if exe.exists() {
        if let Err(e) = std::fs::OpenOptions::new().write(true).open(&exe) {
            // 5 access denied, 32 sharing violation: the exe is held by a running Spechy.
            if matches!(e.raw_os_error(), Some(5) | Some(32)) {
                return Diagnosis {
                    headline: "Access denied".into(),
                    subject: short_path(&exe),
                    hint: "Is Spechy still running from this folder?".into(),
                };
            }
        }
    }
    if !writable(dir) {
        return Diagnosis {
            headline: "Cannot write".into(),
            subject: short_path(dir),
            hint: "Pick a folder in your user profile (no admin rights).".into(),
        };
    }
    if code == 1 {
        return Diagnosis { headline: "Cancelled".into(), subject: String::new(), hint: "The installer was cancelled before it finished.".into() };
    }
    Diagnosis {
        headline: "Installer stopped".into(),
        subject: format!("with exit code {code}"),
        hint: "Open the log for details, or copy them for support.".into(),
    }
}

/// Can we create a file in the folder (or, if it does not exist yet, in its nearest parent)?
pub fn writable(dir: &Path) -> bool {
    let mut probe = dir.to_path_buf();
    while !probe.exists() {
        match probe.parent() {
            Some(p) => probe = p.to_path_buf(),
            None => return false,
        }
    }
    let test = probe.join(format!(".spechy-setup-{}.tmp", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&test) {
        Ok(_) => {
            let _ = std::fs::remove_file(&test);
            true
        }
        Err(_) => false,
    }
}

/// Path relative to the user profile: "AppData\Local\Spechy\spechy.exe".
pub fn short_path(path: &Path) -> String {
    let p = path.display().to_string();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        let home = home.to_string_lossy().trim_end_matches('\\').to_string();
        if p.len() > home.len() + 1 && p[..home.len()].eq_ignore_ascii_case(&home) {
            return p[home.len() + 1..].to_string();
        }
    }
    p
}

pub mod sys {
    use std::path::PathBuf;
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::*;

    pub fn read_hkcu_string(key: &str, value: &str) -> Option<String> {
        unsafe {
            let mut buf = vec![0u16; 2048];
            let mut size = (buf.len() * 2) as u32;
            let r = RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(key),
                &HSTRING::from(value),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut size),
            );
            if r.is_err() {
                return None;
            }
            let n = (size as usize / 2).saturating_sub(1);
            Some(String::from_utf16_lossy(&buf[..n.min(buf.len())]).trim_end_matches('\0').to_string())
        }
    }

    pub fn write_hkcu_string(key: &str, value: &str, data: &str) -> Result<(), String> {
        unsafe {
            let mut h = HKEY::default();
            RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), 0, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut h, None)
                .ok()
                .map_err(|e| e.to_string())?;
            let wide: Vec<u16> = data.encode_utf16().chain(Some(0)).collect();
            let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
            let r = RegSetValueExW(h, &HSTRING::from(value), 0, REG_SZ, Some(bytes));
            let _ = RegCloseKey(h);
            r.ok().map_err(|e| e.to_string())
        }
    }

    pub fn delete_hkcu_value(key: &str, value: &str) -> Result<(), String> {
        unsafe {
            let mut h = HKEY::default();
            let r = RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), 0, KEY_SET_VALUE, &mut h);
            if r == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            r.ok().map_err(|e| e.to_string())?;
            let r = RegDeleteValueW(h, &HSTRING::from(value));
            let _ = RegCloseKey(h);
            if r.is_ok() || r == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(r.to_hresult().message().to_string())
            }
        }
    }

    pub fn known_folder_desktop() -> Option<PathBuf> {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG};
        unsafe {
            let p = SHGetKnownFolderPath(&FOLDERID_Desktop, KNOWN_FOLDER_FLAG(0), None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s.map(PathBuf::from)
        }
    }

    /// WebView2 present? Same registry checks as the NSIS template (HKLM both views, HKCU).
    pub fn webview2_installed() -> bool {
        const GUID: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
        let keys = [
            (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{GUID}")),
            (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{GUID}")),
            (HKEY_CURRENT_USER, format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{GUID}")),
        ];
        keys.iter().any(|(root, key)| unsafe {
            let mut buf = [0u16; 64];
            let mut size = (buf.len() * 2) as u32;
            RegGetValueW(*root, &HSTRING::from(key.as_str()), &HSTRING::from("pv"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
                .is_ok()
                && size > 2
                && buf[0] != '0' as u16
        })
    }

    /// Is a spechy.exe from this folder running (for the "Closing Spechy" step of an update)?
    pub fn app_running(dir: &std::path::Path) -> bool {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Diagnostics::ToolHelp::*;
        use windows::Win32::System::Threading::*;
        let target = super::exe(dir).display().to_string().to_ascii_lowercase();
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
            let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut found = false;
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let name = String::from_utf16_lossy(&entry.szExeFile[..entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0)]);
                    if name.eq_ignore_ascii_case("spechy.exe") {
                        if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, entry.th32ProcessID) {
                            let mut buf = [0u16; 1024];
                            let mut len = buf.len() as u32;
                            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                                let path = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
                                if path == target {
                                    found = true;
                                }
                            }
                            let _ = CloseHandle(h);
                        }
                    }
                    if found || Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
            found
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("spechy-setup-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn run_value_matches_autostart_rs() {
        assert_eq!(run_command(Path::new(r"C:\U\AppData\Local\Spechy")), r#""C:\U\AppData\Local\Spechy\spechy.exe" --minimized"#);
    }

    #[test]
    fn launch_at_login_is_merged_into_existing_settings() {
        let d = scratch("settings");
        let s = d.join("com.remo.spechy").join("settings.json");
        // No file and "off": nothing to write, Spechy's default is off.
        assert_eq!(sync_launch_at_login(&s, false), Ok(false));
        assert!(!s.exists());
        assert_eq!(sync_launch_at_login(&s, true), Ok(true));
        assert_eq!(std::fs::read_to_string(&s).unwrap().replace(char::is_whitespace, ""), r#"{"launchAtLogin":true}"#);
        std::fs::write(&s, r#"{"theme":"ascii","groqApiKey":"k","launchAtLogin":true,"zeta":1}"#).unwrap();
        assert_eq!(sync_launch_at_login(&s, true), Ok(false));
        assert_eq!(sync_launch_at_login(&s, false), Ok(true));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&s).unwrap()).unwrap();
        assert_eq!(v["launchAtLogin"], false);
        assert_eq!(v["groqApiKey"], "k");
        // Key order stays as Spechy wrote it.
        let keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        assert_eq!(keys, ["theme", "groqApiKey", "launchAtLogin", "zeta"]);
        std::fs::write(&s, "{broken").unwrap();
        assert!(sync_launch_at_login(&s, true).is_err());
        assert_eq!(std::fs::read_to_string(&s).unwrap(), "{broken");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn desktop_link_is_removed_only_when_this_run_wrote_it() {
        let d = scratch("desktop");
        let places = Places {
            run: RunTarget::File(d.join("run.txt")),
            desktop: d.clone(),
            start_menu: d.clone(),
            settings: d.join("s.json"),
            default_dir: d.join("Spechy"),
            sandbox: Some(d.clone()),
        };
        let link = desktop_link(&places);
        std::fs::write(&link, b"old").unwrap();
        let before = stamp(&link);
        assert_eq!(drop_new_desktop_link(&places, before), Ok(false));
        assert!(link.exists());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&link, b"rewritten by nsis").unwrap();
        assert_eq!(drop_new_desktop_link(&places, before), Ok(true));
        assert!(!link.exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn autostart_file_target_writes_and_removes() {
        let d = scratch("run");
        let places = Places {
            run: RunTarget::File(d.join("run.txt")),
            desktop: d.clone(),
            start_menu: d.clone(),
            settings: d.join("s.json"),
            default_dir: d.join("Spechy"),
            sandbox: Some(d.clone()),
        };
        set_autostart(&places, Path::new(r"C:\X\Spechy"), true).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("run.txt")).unwrap(), r#""C:\X\Spechy\spechy.exe" --minimized"#);
        set_autostart(&places, Path::new(r"C:\X\Spechy"), false).unwrap();
        assert!(!d.join("run.txt").exists());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn picked_folders_get_a_spechy_subfolder() {
        assert_eq!(folder_from_pick(Path::new(r"D:\Apps")), PathBuf::from(r"D:\Apps\Spechy"));
        assert_eq!(folder_from_pick(Path::new(r"D:\Apps\spechy")), PathBuf::from(r"D:\Apps\spechy"));
    }

    #[test]
    fn diagnosis_names_an_unwritable_folder() {
        let d = scratch("diag");
        let ok = diagnose(2, &d.join("Spechy"));
        assert_eq!(ok.headline, "Installer stopped");
        assert_eq!(ok.subject, "with exit code 2");
        let _ = std::fs::remove_dir_all(d);
    }
}
