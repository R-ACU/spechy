//! Spechy-Setup.exe: the installer window of mockup variant A around Tauri's NSIS setup.
//!
//! - no arguments: the window (Welcome, Options, Installing, Done, Error)
//! - `/S /UPDATE /R` (Spechy's updater, see src-tauri/src/updates.rs): small update view that
//!   never takes focus, all arguments go to the inner setup, its exit code comes back
//! - `/S` without `/UPDATE`: no window at all, same as the plain NSIS setup
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod args;
mod install;
mod log;
mod options;
mod progress;
mod ui;

use args::Mode;

fn command_line() -> String {
    unsafe { windows::Win32::System::Environment::GetCommandLineW().to_string().unwrap_or_default() }
}

/// Only one Setup window at a time; a second start brings the first one forward.
fn first_instance() -> bool {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE};
    unsafe {
        let _mutex = CreateMutexW(None, true, w!(r"Local\SpechySetupWindow"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(hwnd) = FindWindowW(w!("SpechySetupWindow"), None) {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            }
            return false;
        }
        // Leaked on purpose: the mutex lives as long as the process.
        std::mem::forget(_mutex);
        true
    }
}

fn main() {
    log::init();
    let line = command_line();
    let args = args::parse(args::program_tail(&line));
    let places = options::places();
    let mode = args.mode();
    log!("Spechy Setup {} ({}) mode={mode:?} args=[{}] payload={} bytes", install::VERSION, env!("CARGO_PKG_VERSION"), args.tail, install::PAYLOAD.len());
    let dir = args.dir.clone().map(std::path::PathBuf::from).unwrap_or_else(|| options::install_dir(&places));
    let code = match mode {
        Mode::Silent => {
            let job = install::Job { update: false, inner_args: args.tail.clone(), dir, choices: None, places };
            match install::run(&job, &mut |_| {}) {
                Ok(()) => 0,
                Err(f) => f.code,
            }
        }
        Mode::Update | Mode::Interactive => {
            if mode == Mode::Interactive && !first_instance() {
                std::process::exit(install::EXIT_CANCELLED);
            }
            let size_mb = ((install::expected_exe_bytes() + 80_000) as f64 / 1e6).round().max(1.0) as u64;
            ui::host::run(ui::host::Setup {
                start: if mode == Mode::Update { ui::view::Step::Update } else { ui::view::Step::Welcome },
                version: install::VERSION.to_string(),
                dir,
                places,
                args,
                size_mb,
            })
        }
    };
    log!("exit code {code}");
    std::process::exit(code);
}
