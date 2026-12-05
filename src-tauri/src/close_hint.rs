//! The "close the window to free up RAM" hint. The main window is destroyed when it closes
//! (lib.rs), which frees its WebView: a window left open for hours holds a few hundred MB for
//! nothing. The page reports how long the window has been open and away (it sees focus and
//! minimize), this module owns the rule, the counters (`Settings::close_hint`, never in
//! localStorage: dev and release builds have different origins but share the settings) and
//! the measured number.
//!
//! Rule (`decide`): the window was open, visible and not minimized, for at least 10 minutes in a
//! row, the user spent at least a minute in another app, and focus came back. Never during a
//! dictation, a game round, the onboarding or an open dialog. At most 3 times per installation,
//! at least a day apart; "Got it" or "Close now" end it for good, an ignored one counts.

use crate::model::CloseHintState;

pub const MIN_OPEN_MS: i64 = 10 * 60_000;
pub const MIN_AWAY_MS: i64 = 60_000;
pub const MAX_SHOWS: u32 = 3;
pub const MIN_GAP_MS: i64 = 24 * 3_600_000;
/// Below this the window is not worth closing (and an unknown number is never shown).
pub const MIN_MB: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Show,
    /// "Got it" or "Close now" was clicked once.
    Ended,
    /// Shown `MAX_SHOWS` times already.
    UsedUp,
    /// Shown less than a day ago.
    TooSoon,
    /// Not open long enough in one go.
    NotOpenLongEnough,
    /// The user was not in another app long enough.
    NotAwayLongEnough,
    /// A dictation, a game round, the onboarding or a dialog.
    Blocked,
}

/// The whole rule over timestamps and counters, without any I/O.
pub fn decide(state: &CloseHintState, now_ms: i64, open_for_ms: i64, away_for_ms: i64, blocked: bool) -> Verdict {
    if state.ended {
        Verdict::Ended
    } else if state.shown >= MAX_SHOWS {
        Verdict::UsedUp
    } else if state.last_shown_ms > 0 && now_ms - state.last_shown_ms < MIN_GAP_MS {
        Verdict::TooSoon
    } else if blocked {
        Verdict::Blocked
    } else if open_for_ms < MIN_OPEN_MS {
        Verdict::NotOpenLongEnough
    } else if away_for_ms < MIN_AWAY_MS {
        Verdict::NotAwayLongEnough
    } else {
        Verdict::Show
    }
}

/// Bytes to whole MB (MiB, as the Task Manager counts them), rounded to 10.
pub fn round_mb(bytes: u64) -> u32 {
    ((bytes as f64 / 1_048_576.0 / 10.0).round() * 10.0) as u32
}

/// The number the hint shows, or `None` when it is unknown or too small to bother.
pub fn shown_mb(bytes: Option<u64>) -> Option<u32> {
    bytes.map(round_mb).filter(|mb| *mb >= MIN_MB)
}

/// Every process below `root` in a (pid, parent pid) list, breadth first. A pid is visited once,
/// so a stale parent id that points back into the tree cannot loop.
pub fn descendants(pairs: &[(u32, u32)], root: u32) -> Vec<u32> {
    let mut found: Vec<u32> = Vec::new();
    let mut queue = vec![root];
    while let Some(parent) = queue.pop() {
        for &(pid, ppid) in pairs {
            if ppid == parent && pid != root && pid != 0 && !found.contains(&pid) {
                found.push(pid);
                queue.push(pid);
            }
        }
    }
    found
}

/// Private memory (bytes) of the processes below `root` (and `root` itself when `include_root`)
/// whose executable name passes `keep`. `None` when the process list cannot be read or no
/// process matched.
#[cfg(windows)]
pub fn tree_private_bytes(root: u32, include_root: bool, keep: impl Fn(&str) -> bool) -> Option<u64> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ};

    let mut list: Vec<(u32, u32, String)> = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                list.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&entry.szExeFile[..len])));
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    let pairs: Vec<(u32, u32)> = list.iter().map(|(pid, ppid, _)| (*pid, *ppid)).collect();
    let mut pids = descendants(&pairs, root);
    if include_root {
        pids.push(root);
    }
    let mut total = 0u64;
    let mut matched = false;
    for (pid, _, name) in list.iter().filter(|(pid, ..)| pids.contains(pid)) {
        if !keep(&name.to_lowercase()) {
            continue;
        }
        unsafe {
            let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, *pid) else { continue };
            let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
            let ok = GetProcessMemoryInfo(
                handle,
                &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            )
            .is_ok();
            let _ = CloseHandle(handle);
            if ok {
                total += counters.PrivateUsage as u64;
                matched = true;
            }
        }
    }
    matched.then_some(total)
}

/// Linux `/proc/<pid>/stat`: the parent pid, the 4th field. The command name in field 2 may hold
/// spaces and parentheses, so the fields are counted after its last ")".
pub fn parse_stat_ppid(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Linux `/proc/<pid>/smaps_rollup`: Private_Clean plus Private_Dirty, in bytes.
pub fn parse_private_bytes(smaps_rollup: &str) -> Option<u64> {
    let mut kb = 0u64;
    let mut found = false;
    for line in smaps_rollup.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        if key == "Private_Clean" || key == "Private_Dirty" {
            kb += value.trim().trim_end_matches("kB").trim().parse::<u64>().ok()?;
            found = true;
        }
    }
    found.then_some(kb * 1024)
}

/// WebKitGTK's helper processes (`comm` is cut to 15 characters: WebKitWebProces, WebKitNetworkPr).
pub fn is_webkit_helper(comm: &str) -> bool {
    comm.trim().starts_with("WebKit")
}

#[cfg(target_os = "linux")]
fn linux_webview_bytes() -> Option<u64> {
    let root = std::process::id();
    let mut list: Vec<(u32, u32, String)> = Vec::new();
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let Some(ppid) = parse_stat_ppid(&stat) else { continue };
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        list.push((pid, ppid, comm));
    }
    let pairs: Vec<(u32, u32)> = list.iter().map(|(pid, ppid, _)| (*pid, *ppid)).collect();
    let below = descendants(&pairs, root);
    let mut total = 0u64;
    let mut matched = false;
    for (pid, _, comm) in list.iter().filter(|(pid, ..)| below.contains(pid)) {
        if !is_webkit_helper(comm) {
            continue;
        }
        let Ok(rollup) = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) else { continue };
        if let Some(bytes) = parse_private_bytes(&rollup) {
            total += bytes;
            matched = true;
        }
    }
    matched.then_some(total)
}

/// Private memory of the window's WebView processes: what closing the window frees.
pub fn webview_private_bytes() -> Option<u64> {
    #[cfg(windows)]
    {
        tree_private_bytes(std::process::id(), false, |name| name == "msedgewebview2.exe")
    }
    #[cfg(target_os = "linux")]
    {
        linux_webview_bytes()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

fn save(state: CloseHintState) {
    let mut settings = crate::settings::current();
    settings.close_hint = state;
    if let Err(e) = crate::settings::save(&settings) {
        log::warn!("close hint: could not save its counters: {e}");
        return;
    }
    if let Some(app) = crate::pipeline::app_handle() {
        use tauri::Emitter;
        let _ = app.emit(crate::model::EV_SETTINGS_CHANGED, &settings);
    }
}

/// The page asks when focus came back to the window. `open_for_ms`: how long the window has
/// been open and not minimized in one go; `away_for_ms`: how long the user was in another app;
/// `blocked`: a game round, the onboarding or a dialog. Returns the MB to show (and counts the
/// showing) or `None`.
#[tauri::command]
pub fn close_hint_offer(open_for_ms: i64, away_for_ms: i64, blocked: bool) -> Option<u32> {
    let state = crate::settings::current().close_hint;
    let now = crate::model::now_ms();
    let blocked = blocked || crate::pipeline::dictation_running();
    if decide(&state, now, open_for_ms, away_for_ms, blocked) != Verdict::Show {
        return None;
    }
    let mb = shown_mb(webview_private_bytes())?;
    log::info!("close hint shown ({} of {MAX_SHOWS}), {mb} MB", state.shown + 1);
    save(CloseHintState { shown: state.shown + 1, last_shown_ms: now, ..state });
    Some(mb)
}

/// "Got it" or "Close now": the hint never comes back.
#[tauri::command]
pub fn close_hint_end() {
    let state = crate::settings::current().close_hint;
    if !state.ended {
        log::info!("close hint ended for good");
        save(CloseHintState { ended: true, ..state });
    }
}

/// Settings > Developer, debug builds only: the measured number without the rule or the
/// counters, so the hint can be tried right away.
#[tauri::command]
pub fn close_hint_dev_memory() -> Result<Option<u32>, String> {
    if !cfg!(debug_assertions) {
        return Err("Developer tools only exist in development builds.".into());
    }
    Ok(webview_private_bytes().map(round_mb))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = MIN_GAP_MS;
    const NOW: i64 = 1_800_000_000_000;
    const OPEN: i64 = MIN_OPEN_MS;
    const AWAY: i64 = MIN_AWAY_MS;

    fn state(shown: u32, last: i64, ended: bool) -> CloseHintState {
        CloseHintState { shown, last_shown_ms: last, ended }
    }

    #[test]
    fn it_shows_after_ten_minutes_open_and_a_minute_away() {
        assert_eq!(decide(&state(0, 0, false), NOW, OPEN, AWAY, false), Verdict::Show);
        assert_eq!(decide(&state(0, 0, false), NOW, OPEN - 1, AWAY, false), Verdict::NotOpenLongEnough);
        assert_eq!(decide(&state(0, 0, false), NOW, 3 * OPEN, AWAY - 1, false), Verdict::NotAwayLongEnough);
        assert_eq!(decide(&state(0, 0, false), NOW, 0, 0, false), Verdict::NotOpenLongEnough);
    }

    #[test]
    fn three_times_at_most_and_a_day_apart() {
        assert_eq!(decide(&state(1, NOW - DAY + 1, false), NOW, OPEN, AWAY, false), Verdict::TooSoon);
        assert_eq!(decide(&state(1, NOW - DAY, false), NOW, OPEN, AWAY, false), Verdict::Show);
        assert_eq!(decide(&state(2, NOW - 3 * DAY, false), NOW, OPEN, AWAY, false), Verdict::Show);
        assert_eq!(decide(&state(3, NOW - 30 * DAY, false), NOW, OPEN, AWAY, false), Verdict::UsedUp);
        assert_eq!(decide(&state(7, 0, false), NOW, OPEN, AWAY, false), Verdict::UsedUp);
    }

    #[test]
    fn got_it_or_close_now_end_it_for_good() {
        assert_eq!(decide(&state(0, 0, true), NOW, OPEN, AWAY, false), Verdict::Ended);
        assert_eq!(decide(&state(1, NOW - 90 * DAY, true), NOW, 100 * OPEN, 100 * AWAY, false), Verdict::Ended);
    }

    #[test]
    fn never_while_something_else_has_the_window() {
        // A dictation, a game round, the onboarding or a dialog: nothing is counted either.
        assert_eq!(decide(&state(0, 0, false), NOW, OPEN, AWAY, true), Verdict::Blocked);
        // Already used up or ended wins over blocked (the reason that holds forever).
        assert_eq!(decide(&state(3, 0, false), NOW, OPEN, AWAY, true), Verdict::UsedUp);
    }

    #[test]
    fn the_number_is_rounded_to_ten_and_small_or_unknown_ones_are_not_shown() {
        let mb = |n: f64| (n * 1_048_576.0) as u64;
        assert_eq!(round_mb(mb(424.0)), 420);
        assert_eq!(round_mb(mb(425.2)), 430);
        assert_eq!(shown_mb(Some(mb(431.0))), Some(430));
        assert_eq!(shown_mb(Some(mb(96.0))), Some(100), "rounds up to the threshold");
        assert_eq!(shown_mb(Some(mb(94.0))), None);
        assert_eq!(shown_mb(None), None);
    }

    #[test]
    fn the_process_tree_is_walked_from_the_root_only() {
        // 10 is us; 11 the WebView browser, 12 and 13 its renderer and GPU process, 14 a
        // grandchild of 12; 20 is an unrelated process; 30 claims a dead parent that is 11.
        let pairs = [(10, 1), (11, 10), (12, 11), (13, 11), (14, 12), (20, 1), (21, 20), (30, 11), (11, 30)];
        let mut found = descendants(&pairs, 10);
        found.sort_unstable();
        assert_eq!(found, vec![11, 12, 13, 14, 30], "no loop, nothing from another tree");
        assert!(descendants(&pairs, 99).is_empty());
    }

    #[test]
    fn linux_proc_files_parse() {
        let stat = "4242 (WebKitWebProces) S 4200 4200 4200 0 -1 4194560 92823 0 0 0";
        assert_eq!(parse_stat_ppid(stat), Some(4200));
        assert_eq!(parse_stat_ppid("77 (a) b (c)) R 12 77 77"), Some(12), "a name with parentheses");
        assert_eq!(parse_stat_ppid("garbage"), None);
        let rollup = "Rss:              250000 kB\nPss:              200000 kB\nPrivate_Clean:      1024 kB\nPrivate_Dirty:    150000 kB\nSwap:                 0 kB\n";
        assert_eq!(parse_private_bytes(rollup), Some((1024 + 150_000) * 1024));
        assert_eq!(parse_private_bytes("Rss: 1 kB\n"), None);
        assert!(is_webkit_helper("WebKitWebProces\n") && is_webkit_helper("WebKitNetworkPr"));
        assert!(!is_webkit_helper("spechy"));
    }

    /// The real walk on this test process: its own private memory, and a child it starts.
    #[cfg(windows)]
    #[test]
    fn the_memory_walk_reads_our_own_process_tree() {
        let me = std::process::id();
        let own = tree_private_bytes(me, true, |_| true).expect("our own process can be read");
        assert!(own > 1_048_576, "{own} bytes");
        // No WebView under a test process.
        assert_eq!(tree_private_bytes(me, false, |name| name == "msedgewebview2.exe"), None);
        // A silent child (no window) is found below us by its name.
        use std::os::windows::process::CommandExt;
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "ping -n 4 127.0.0.1 >nul"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn()
            .expect("cmd.exe starts");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let child_bytes = tree_private_bytes(me, false, |name| name == "cmd.exe");
        let _ = child.kill();
        let _ = child.wait();
        assert!(child_bytes.is_some_and(|b| b > 0), "{child_bytes:?}");
    }
}
