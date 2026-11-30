//! One run of the inner Tauri NSIS setup: unpack it to %TEMP%, start it silently, watch the
//! target folder for progress, hand back its exit code, then apply the user's options.
use crate::log;
use crate::options::{self, Diagnosis, Places, Stamp};
use crate::progress::{estimate, Signals, Stage};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
pub const VERSION: &str = env!("SPECHY_VERSION");

pub fn expected_exe_bytes() -> u64 {
    env!("SPECHY_EXE_BYTES").parse().unwrap_or(0)
}

/// Exit codes of our own (NSIS itself uses 1 = cancelled, 2 = aborted).
pub const EXIT_CANCELLED: i32 = 1;
pub const EXIT_NO_PAYLOAD: i32 = 3;
pub const EXIT_UNPACK: i32 = 4;
pub const EXIT_START: i32 = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Choices {
    pub autostart: bool,
    pub desktop: bool,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub update: bool,
    pub inner_args: String,
    pub dir: PathBuf,
    /// Interactive installs apply these afterwards; update and silent runs leave all as NSIS did.
    pub choices: Option<Choices>,
    pub places: Places,
}

#[derive(Clone, Debug)]
pub enum Event {
    Progress(f32, Stage),
    Done,
    Failed(Failure),
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub code: i32,
    pub diagnosis: Diagnosis,
}

/// The unpacked inner setup; the folder goes away when this is dropped.
struct Unpacked {
    dir: PathBuf,
    exe: PathBuf,
}

impl Drop for Unpacked {
    fn drop(&mut self) {
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.dir).is_ok() || !self.dir.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        log!("could not remove {}", self.dir.display());
    }
}

fn unpack(progress: &mut dyn FnMut(f32)) -> Result<Unpacked, String> {
    use std::io::Write;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("spechy-setup-{}-{nanos:08x}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let unpacked = Unpacked { exe: dir.join(format!("Spechy_{VERSION}_x64-setup.exe")), dir };
    let mut file = std::fs::File::create(&unpacked.exe).map_err(|e| format!("{}: {e}", unpacked.exe.display()))?;
    let total = PAYLOAD.len().max(1);
    for (i, chunk) in PAYLOAD.chunks(256 * 1024).enumerate() {
        file.write_all(chunk).map_err(|e| e.to_string())?;
        progress(((i + 1) * 256 * 1024).min(total) as f32 / total as f32);
    }
    file.flush().map_err(|e| e.to_string())?;
    Ok(unpacked)
}

fn failure(code: i32, headline: &str, subject: String, hint: &str) -> Failure {
    Failure { code, diagnosis: Diagnosis { headline: headline.into(), subject, hint: hint.into() } }
}

fn changed(path: &Path, before: Option<Stamp>) -> Option<Stamp> {
    let now = options::stamp(path);
    if now.is_some() && now != before {
        now
    } else {
        None
    }
}

/// Runs the job to the end, reporting through `send`. Returns 0 or the failure.
pub fn run(job: &Job, send: &mut dyn FnMut(Event)) -> Result<(), Failure> {
    log!("run: update={} dir={} args={} choices={:?}", job.update, job.dir.display(), job.inner_args, job.choices);
    if PAYLOAD.is_empty() {
        return Err(failure(EXIT_NO_PAYLOAD, "No installer", "in this Setup build".into(), "Build it with installer/build.ps1 (sets SPECHY_PAYLOAD)."));
    }
    let mut signals = Signals {
        update: job.update,
        expected_exe: expected_exe_bytes(),
        webview_missing: !job.update && job.places.sandbox.is_none() && !options::sys::webview2_installed(),
        ..Default::default()
    };
    let report = |s: &Signals, send: &mut dyn FnMut(Event)| {
        let (p, stage) = estimate(s);
        send(Event::Progress(p, stage));
    };

    let unpacked = {
        let mut sig = signals;
        let mut last = Instant::now() - Duration::from_secs(1);
        match unpack(&mut |f| {
            sig.extract = f;
            if last.elapsed() > Duration::from_millis(30) || f >= 1.0 {
                last = Instant::now();
                report(&sig, send);
            }
        }) {
            Ok(u) => u,
            Err(e) => {
                log!("unpack failed: {e}");
                return Err(failure(EXIT_UNPACK, "Cannot unpack", options::short_path(&std::env::temp_dir()), "Is the disk full? Setup needs about 10 MB in %TEMP%."));
            }
        }
    };
    signals.extract = 1.0;

    if job.update {
        // Spechy quits right after starting us; give it a moment before NSIS would kill it.
        let started = Instant::now();
        while options::sys::app_running(&job.dir) && started.elapsed() < Duration::from_secs(4) {
            signals.closing = Some(started.elapsed().as_secs_f32());
            report(&signals, send);
            std::thread::sleep(Duration::from_millis(100));
        }
        log!("closing wait {:.2}s", started.elapsed().as_secs_f32());
        signals.closing = None;
    }

    let exe = options::exe(&job.dir);
    let uninstaller = job.dir.join("uninstall.exe");
    let start_link = job.places.start_menu.join("Spechy.lnk");
    let desktop_link = options::desktop_link(&job.places);
    let before = [options::stamp(&exe), options::stamp(&uninstaller), options::stamp(&start_link), options::stamp(&desktop_link)];

    let mut command = std::process::Command::new(&unpacked.exe);
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(&job.inner_args);
    }
    if let Some(root) = &job.places.sandbox {
        // TESTCODE (2026-11-29): tells the dummy payload where its sandbox is.
        command.env("SPECHY_SANDBOX", root);
    }
    let mut child = match command.spawn() {
        Ok(c) => c,
        Err(e) => {
            log!("start failed: {e}");
            return Err(failure(EXIT_START, "Cannot start", options::short_path(&unpacked.exe), "Security software may have blocked it. See the log."));
        }
    };
    log!("inner pid {}", child.id());
    let started = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {}
            Err(e) => {
                log!("wait failed: {e}");
                break -1;
            }
        }
        signals.nsis = Some(started.elapsed().as_secs_f32());
        signals.exe_written = changed(&exe, before[0]).map(|s| s.len);
        signals.uninstaller = changed(&uninstaller, before[1]).is_some();
        signals.shortcuts = changed(&start_link, before[2]).is_some() || changed(&desktop_link, before[3]).is_some();
        report(&signals, send);
        std::thread::sleep(Duration::from_millis(50));
    };
    log!("inner exit {code} after {:.2}s", started.elapsed().as_secs_f32());
    drop(unpacked);
    if code != 0 {
        let diagnosis = options::diagnose(code, &job.dir);
        log!("diagnosis: {} {} / {}", diagnosis.headline, diagnosis.subject, diagnosis.hint);
        return Err(Failure { code, diagnosis });
    }

    if let Some(choices) = job.choices {
        signals.nsis = Some(started.elapsed().as_secs_f32());
        signals.shortcuts = true;
        report(&signals, send);
        if let Err(e) = options::set_autostart(&job.places, &job.dir, choices.autostart) {
            log!("autostart: {e}");
        }
        match options::sync_launch_at_login(&job.places.settings, choices.autostart) {
            Ok(changed) => log!("settings launchAtLogin={} changed={changed}", choices.autostart),
            Err(e) => log!("settings: {e}"),
        }
        if !choices.desktop {
            match options::drop_new_desktop_link(&job.places, before[3]) {
                Ok(removed) => log!("desktop shortcut removed={removed}"),
                Err(e) => log!("desktop shortcut: {e}"),
            }
        }
    }
    signals.finished = true;
    report(&signals, send);
    log!("done");
    Ok(())
}
