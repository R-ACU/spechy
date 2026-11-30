// TESTCODE (2026-11-29): stand-in for Tauri's NSIS setup, embedded into sandbox builds of
// Spechy-Setup.exe (feature `sandbox`, see installer/dummy-payload/build-sandbox.ps1). It understands
// the same switches (/S /UPDATE /R /NS /D=), writes spechy.exe for a few seconds into a throwaway
// folder under %TEMP%, writes uninstall.exe, the "registry" and shortcuts as files in the sandbox,
// and fails on request. It refuses to touch anything outside %TEMP%.
// Remove together with the `sandbox` feature once the installer has been accepted.
//
// Controls (environment of the Setup process, inherited):
//   SPECHY_DUMMY_FAIL=<code>   exit with <code> at about 55 % of the copy
//   SPECHY_DUMMY_SECS=<secs>   duration of the copy (default 3)
// A folder whose name contains "fail" also fails with code 2.
#![windows_subsystem = "windows"]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

const EXE_BYTES: usize = 8_539_136;

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCommandLineW() -> *const u16;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn message(text: &str) {
    unsafe {
        MessageBoxW(0, wide(text).as_ptr(), wide("Spechy (test payload)").as_ptr(), 0x40);
    }
}

fn command_line() -> String {
    unsafe {
        let p = GetCommandLineW();
        let mut n = 0;
        while *p.add(n) != 0 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

fn tail(line: &str) -> String {
    let s = line.trim_start();
    let rest = if let Some(r) = s.strip_prefix('"') {
        r.find('"').map(|i| &r[i + 1..]).unwrap_or("")
    } else {
        s.find(' ').map(|i| &s[i..]).unwrap_or("")
    };
    rest.trim().to_string()
}

struct Log(Option<std::fs::File>);
impl Log {
    fn line(&mut self, s: &str) {
        if let Some(f) = self.0.as_mut() {
            let _ = writeln!(f, "{s}");
        }
    }
}

fn inside_temp(p: &Path) -> bool {
    let temp = std::env::temp_dir().display().to_string().to_ascii_lowercase();
    let temp = temp.trim_end_matches('\\');
    let p = p.display().to_string().to_ascii_lowercase();
    p.starts_with(temp) && !p.contains("..")
}

fn main() {
    let me = std::env::current_exe().unwrap_or_default();
    if me.file_name().map(|n| n.to_string_lossy().eq_ignore_ascii_case("spechy.exe")).unwrap_or(false) {
        message(&format!("Spechy (test payload) started from\n{}\n\nThis is the dummy app of the installer sandbox, not the real Spechy.", me.display()));
        return;
    }
    let line = command_line();
    let args = tail(&line);
    let (head, dir) = match args.find("/D=") {
        Some(i) => (args[..i].to_string(), Some(args[i + 3..].trim().to_string())),
        None => (args.clone(), None),
    };
    let toks: Vec<&str> = head.split_whitespace().collect();
    let silent = toks.contains(&"/S");
    let update = toks.iter().any(|t| t.eq_ignore_ascii_case("/UPDATE"));
    let relaunch = toks.iter().any(|t| t.eq_ignore_ascii_case("/R"));
    let no_shortcuts = toks.iter().any(|t| t.eq_ignore_ascii_case("/NS"));

    let Some(sandbox) = std::env::var_os("SPECHY_SANDBOX").map(PathBuf::from) else {
        message("SPECHY_SANDBOX is not set; the test payload only runs inside the Setup sandbox.");
        std::process::exit(2);
    };
    let mut log = Log(std::fs::OpenOptions::new().create(true).append(true).open(sandbox.join("dummy.log")).ok());
    log.line(&format!("args: {args}"));
    if !silent {
        message("The test payload only runs silently (/S), like the setup wrapper starts it.");
        std::process::exit(2);
    }
    let dir = dir
        .map(PathBuf::from)
        .or_else(|| std::fs::read_to_string(sandbox.join("install-location.txt")).ok().map(|s| PathBuf::from(s.trim())))
        .unwrap_or_else(|| sandbox.join("Spechy"));
    if !inside_temp(&dir) || !inside_temp(&sandbox) {
        log.line(&format!("refused: {} is outside %TEMP%", dir.display()));
        std::process::exit(2);
    }
    let fail: Option<i32> = std::env::var("SPECHY_DUMMY_FAIL").ok().and_then(|v| v.parse().ok()).or_else(|| {
        dir.display().to_string().to_ascii_lowercase().contains("fail").then_some(2)
    });
    let secs: f32 = std::env::var("SPECHY_DUMMY_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0);

    if update {
        std::thread::sleep(Duration::from_millis(500)); // NSIS: CheckIfAppIsRunning, Sleep 500
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log.line(&format!("mkdir failed: {e}"));
        std::process::exit(2);
    }
    // spechy.exe: this program, padded to the size of the real one, written in chunks.
    let own = std::fs::read(&me).unwrap_or_default();
    let target = dir.join("spechy.exe");
    let mut file = match std::fs::File::create(&target) {
        Ok(f) => f,
        Err(e) => {
            log.line(&format!("write failed: {e}"));
            std::process::exit(2);
        }
    };
    let chunks = 60;
    let chunk = EXE_BYTES / chunks;
    let copy_secs = secs * 0.7;
    for i in 0..chunks {
        let start = i * chunk;
        let end = if i + 1 == chunks { EXE_BYTES } else { start + chunk };
        let data: Vec<u8> = (start..end).map(|b| own.get(b).copied().unwrap_or(0)).collect();
        let _ = file.write_all(&data);
        let _ = file.flush();
        if let Some(code) = fail {
            if i * 100 / chunks >= 55 {
                log.line(&format!("failing with {code}"));
                std::process::exit(code);
            }
        }
        std::thread::sleep(Duration::from_secs_f32(copy_secs / chunks as f32));
    }
    drop(file);
    std::thread::sleep(Duration::from_secs_f32(secs * 0.1));
    let _ = std::fs::write(dir.join("uninstall.exe"), &own[..own.len().min(80_000)]);
    let _ = std::fs::write(sandbox.join("install-location.txt"), dir.display().to_string());
    let _ = std::fs::write(sandbox.join("uninstall-key.txt"), format!("DisplayName=Spechy\r\nInstallLocation=\"{}\"\r\nDisplayVersion=test\r\n", dir.display()));
    std::thread::sleep(Duration::from_secs_f32(secs * 0.1));
    if !update && !no_shortcuts {
        let text = format!("shortcut to {}", target.display());
        let _ = std::fs::create_dir_all(sandbox.join("StartMenu"));
        let _ = std::fs::create_dir_all(sandbox.join("Desktop"));
        let _ = std::fs::write(sandbox.join("StartMenu").join("Spechy.lnk"), &text);
        let _ = std::fs::write(sandbox.join("Desktop").join("Spechy.lnk"), &text);
    }
    std::thread::sleep(Duration::from_secs_f32(secs * 0.1));
    if relaunch {
        let _ = std::process::Command::new(&target).current_dir(&dir).spawn();
    }
    log.line("done 0");
}
