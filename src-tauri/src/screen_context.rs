//! Screen context: names, file names and terms from the window a dictation goes into, so
//! they come out spelled the way the screen shows them ("wispr-flow-2026-11.md", "Qwen").
//!
//! At dictation start Spechy reads, once and on its own thread, the window title, the
//! text of the focused field and the visible names in the window (Windows UI Automation,
//! time limit `BUDGET`), picks the rare-looking words (`extract_terms`) and keeps only those
//! in memory: per dictation and a small cache per app (`APP_CACHE`), never on disk, never
//! in the log. The dictation never waits for it; a missing result changes nothing.
//! The terms go to the Whisper vocabulary and the cleanup prompt.
//!
//! The same UIA thread also answers `field_state` (was the paste target a text field?)
//! and watches the field for a moment after a paste (`watch_corrections`): when the user
//! changes exactly one word Spechy wrote, the pair is offered as a dictionary entry.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

/// At most this many terms per dictation.
pub const MAX_TERMS: usize = 30;
/// Cached terms per app and number of apps kept.
const CACHE_PER_APP: usize = 40;
const CACHE_APPS: usize = 12;
/// Results of the last few dictations.
const KEEP_RESULTS: usize = 4;

/// Terms found for recent dictations: (generation, terms).
static RESULTS: Mutex<VecDeque<(u64, Vec<String>)>> = Mutex::new(VecDeque::new());
/// Terms seen per app (process name), newest first. RAM only.
static APP_CACHE: Mutex<Option<HashMap<String, VecDeque<String>>>> = Mutex::new(None);

/// The terms for a dictation, empty when none were found (or not yet).
pub fn terms(generation: u64) -> Vec<String> {
    RESULTS
        .lock()
        .ok()
        .and_then(|r| r.iter().find(|(g, _)| *g == generation).map(|(_, t)| t.clone()))
        .unwrap_or_default()
}

fn store(generation: u64, terms: Vec<String>) {
    if let Ok(mut r) = RESULTS.lock() {
        r.retain(|(g, _)| *g != generation);
        r.push_back((generation, terms));
        while r.len() > KEEP_RESULTS {
            r.pop_front();
        }
    }
}

/// Merge fresh terms into the app's cache and return fresh plus remembered ones.
fn with_app_cache(process: &str, fresh: Vec<String>) -> Vec<String> {
    let Ok(mut guard) = APP_CACHE.lock() else { return fresh };
    let cache = guard.get_or_insert_with(HashMap::new);
    if !cache.contains_key(process) && cache.len() >= CACHE_APPS {
        // Forget an arbitrary app; the cache is a convenience, not a record.
        if let Some(key) = cache.keys().next().cloned() {
            cache.remove(&key);
        }
    }
    let entry = cache.entry(process.to_string()).or_default();
    for term in fresh.iter().rev() {
        entry.retain(|t| !t.eq_ignore_ascii_case(term));
        entry.push_front(term.clone());
    }
    entry.truncate(CACHE_PER_APP);
    let mut out = fresh;
    for t in entry.iter() {
        if out.len() >= MAX_TERMS {
            break;
        }
        if !out.iter().any(|o| o.eq_ignore_ascii_case(t)) {
            out.push(t.clone());
        }
    }
    out
}

// ---------- Picking the terms ----------

/// Common interface words that are capitalized but no names.
const UI_WORDS: &[&str] = &[
    "file", "edit", "view", "help", "window", "settings", "search", "close", "minimize", "maximize", "restore",
    "home", "back", "forward", "new", "open", "save", "share", "more", "menu", "tools", "options", "terminal",
    "datei", "bearbeiten", "ansicht", "hilfe", "fenster", "einstellungen", "suchen", "schließen", "minimieren",
    "maximieren", "wiederherstellen", "start", "zurück", "neu", "öffnen", "speichern", "teilen", "mehr", "the",
    "this", "that", "and", "der", "die", "das", "und", "windows", "microsoft", "google", "chrome", "untitled",
];

/// Split a path or a dotted run into its parts worth keeping ("C:\x\spechy-app\main.rs"
/// gives "spechy-app" and "main.rs").
fn pieces(token: &str) -> Vec<&str> {
    token.split(['/', '\\']).filter(|p| !p.is_empty()).collect()
}

fn letters(s: &str) -> usize {
    s.chars().filter(|c| c.is_alphabetic()).count()
}

/// How a word looks: 3 for identifiers and file names, 1 for capitalized names, 0 for
/// anything else.
fn score(word: &str) -> u32 {
    let chars: Vec<char> = word.chars().collect();
    let inner_mark = chars.windows(3).any(|w| {
        w[0].is_alphanumeric() && matches!(w[1], '-' | '_' | '.') && w[2].is_alphanumeric()
    });
    let camel = chars.windows(2).any(|w| w[0].is_lowercase() && w[1].is_uppercase());
    let mixed = chars.iter().any(char::is_ascii_digit) && letters(word) >= 2;
    if inner_mark || camel || mixed {
        return 3;
    }
    let capital = chars[0].is_uppercase() && chars.iter().skip(1).any(|c| c.is_lowercase());
    if capital && chars.len() >= 4 && !UI_WORDS.contains(&word.to_lowercase().as_str()) {
        return 1;
    }
    0
}

/// Pick up to `max` rare-looking words from the title and the screen text: identifiers,
/// file and folder names first, then names that appear twice or in the title.
pub fn extract_terms(title: &str, texts: &[String], max: usize) -> Vec<String> {
    // word -> (score, count, first position, in title)
    let mut seen: HashMap<String, (u32, u32, usize, bool, String)> = HashMap::new();
    let mut order = 0usize;
    let sources = std::iter::once((title, true)).chain(texts.iter().map(|t| (t.as_str(), false)));
    for (text, in_title) in sources {
        for raw in text.split(|c: char| c.is_whitespace() || "\"'`()[]{}<>,;|!?“”„‘’«»=+*&^~$".contains(c)) {
            for piece in pieces(raw) {
                let word = piece.trim_matches(|c: char| !c.is_alphanumeric());
                let n = word.chars().count();
                if !(3..=48).contains(&n) || letters(word) < 2 {
                    continue;
                }
                let lower = word.to_lowercase();
                // Links, mail addresses, times, drive letters and hashes are no words.
                if lower.starts_with("http") || lower.starts_with("www.") || word.contains(['@', ':', '#', '%']) {
                    continue;
                }
                if n >= 10 && word.chars().all(|c| c.is_ascii_hexdigit()) {
                    continue;
                }
                let s = score(word);
                if s == 0 {
                    continue;
                }
                order += 1;
                let e = seen.entry(lower).or_insert((s, 0, order, false, word.to_string()));
                e.1 += 1;
                e.3 |= in_title;
            }
        }
    }
    let mut ranked: Vec<(u32, u32, usize, bool, String)> = seen
        .into_values()
        // A capitalized word counts when it shows up twice or in the title.
        .filter(|(s, count, _, in_title, _)| *s >= 3 || *count >= 2 || *in_title)
        .collect();
    ranked.sort_by(|a, b| {
        let weight = |x: &(u32, u32, usize, bool, String)| x.0 * 10 + x.1.min(5) + if x.3 { 20 } else { 0 };
        weight(b).cmp(&weight(a)).then(a.2.cmp(&b.2))
    });
    let names = ranked.iter().filter(|r| r.0 < 3).count();
    let mut out = Vec::new();
    let mut taken_names = 0;
    for (s, _, _, _, word) in ranked {
        if out.len() >= max {
            break;
        }
        if s < 3 {
            // Names fill at most a third, identifiers are the point.
            if taken_names >= max / 3 && names > 0 {
                continue;
            }
            taken_names += 1;
        }
        out.push(word);
    }
    out
}

// ---------- Capture (Windows) ----------

/// Read the screen context for a dictation that starts now. Returns at once; the result
/// shows up in `terms(generation)` within the time limit, or never.
pub fn capture(generation: u64, hwnd: isize, process_name: &str, title: &str) {
    // The desktop and the taskbar hold no names worth spelling ("Program Manager").
    if !crate::settings::current().use_screen_context || hwnd == 0 || is_spechy(hwnd) || crate::winutil::is_shell_surface(hwnd) {
        return;
    }
    // The title alone is free and works for every app.
    let from_title = extract_terms(title, &[], MAX_TERMS);
    if !from_title.is_empty() {
        store(generation, with_app_cache(process_name, from_title.clone()));
    }
    #[cfg(windows)]
    uia::request(uia::Job::Read { generation, hwnd, process: process_name.to_string(), title: title.to_string() });
}

#[cfg(windows)]
fn is_spechy(hwnd: isize) -> bool {
    crate::winutil::is_own_process_window(hwnd)
}

#[cfg(not(windows))]
fn is_spechy(_hwnd: isize) -> bool {
    true // screen context is Windows only for now; Linux stays as before
}

/// What the focused element of the paste target is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldState {
    /// A field that takes text (or anything we cannot rule out).
    Writable,
    /// Surely no text field: a document, button, list, the desktop.
    NotWritable,
    /// No answer in time or no UIA information.
    Unknown,
}

/// Is the focused element of `hwnd`'s app a text field? Waits at most `timeout`.
pub fn field_state(hwnd: isize, timeout: std::time::Duration) -> FieldState {
    #[cfg(windows)]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        uia::request(uia::Job::Field { hwnd, reply: tx });
        rx.recv_timeout(timeout).unwrap_or(FieldState::Unknown)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, timeout);
        FieldState::Unknown
    }
}

// ---------- Word suggestions from corrections ----------

/// After Spechy pasted `pasted` into `hwnd`: watch the focused field for about 20 s (a few
/// reads, no loop) and offer one corrected word as a dictionary entry. Returns at once.
/// Fields without TextPattern or ValuePattern, password fields and Spechy are skipped.
pub fn watch_corrections(hwnd: isize, pasted: &str) {
    if !crate::settings::current().suggest_words || hwnd == 0 || is_spechy(hwnd) {
        return;
    }
    #[cfg(windows)]
    uia::request(uia::Job::Watch { hwnd, pasted: pasted.to_string() });
    #[cfg(not(windows))]
    let _ = pasted;
}

/// The user typed while a field watch runs: read the field once typing pauses.
pub fn user_typed() {
    #[cfg(windows)]
    uia::request(uia::Job::Typed);
}

/// The word without the punctuation around it ("Spechi," -> "Spechi").
fn bare(word: &str) -> &str {
    word.trim_matches(|c: char| !c.is_alphanumeric())
}

/// `pasted` (as words) appears in `field`, in one piece.
fn contains_words(field: &str, pasted: &str) -> bool {
    let field: Vec<&str> = field.split_whitespace().collect();
    let pasted: Vec<&str> = pasted.split_whitespace().collect();
    !pasted.is_empty() && field.windows(pasted.len()).any(|w| w == pasted.as_slice())
}

/// Less than half of the pasted words are still in the field (sent, cleared, replaced).
fn pasted_text_gone(field: &str, pasted: &str) -> bool {
    let have: std::collections::HashSet<&str> = field.split_whitespace().map(bare).collect();
    let words: Vec<&str> = pasted.split_whitespace().map(bare).filter(|w| !w.is_empty()).collect();
    let kept = words.iter().filter(|w| have.contains(*w)).count();
    kept * 2 < words.len()
}

fn edit_distance(a: &[char], b: &[char]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

/// A spelling fix, not a different word: close in letters ("Spechi" -> "Spechy"), or the
/// same start and still mostly alike ("Cloth" -> "Claude"). "big" -> "large" is no fix.
fn looks_like_spelling_fix(old: &str, new: &str) -> bool {
    let o: Vec<char> = old.to_lowercase().chars().collect();
    let n: Vec<char> = new.to_lowercase().chars().collect();
    let d = edit_distance(&o, &n);
    let longest = o.len().max(n.len());
    d * 3 <= longest || (o.first() == n.first() && d * 4 <= longest * 3)
}

/// The one word the user changed between two reads of the whole field, when it is a word
/// Spechy wrote (`pasted`) and the change looks like a spelling fix: (old, new).
fn corrected_word(before: &str, after: &str, pasted: &str) -> Option<(String, String)> {
    let b: Vec<&str> = before.split_whitespace().collect();
    let a: Vec<&str> = after.split_whitespace().collect();
    let mut pre = 0;
    while pre < b.len() && pre < a.len() && b[pre] == a[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < b.len() - pre && suf < a.len() - pre && b[b.len() - 1 - suf] == a[a.len() - 1 - suf] {
        suf += 1;
    }
    if b.len() - pre - suf != 1 || a.len() - pre - suf != 1 {
        return None;
    }
    let (old, new) = (bare(b[pre]), bare(a[pre]));
    if old.is_empty() || new.is_empty() || old == new || old.to_lowercase() == new.to_lowercase() {
        return None; // punctuation or capitalization only
    }
    if new.chars().filter(|c| c.is_alphabetic()).count() < 2 || new.chars().count() > 40 {
        return None;
    }
    if !pasted.split_whitespace().any(|w| bare(w) == old) || !looks_like_spelling_fix(old, new) {
        return None;
    }
    Some((old.to_string(), new.to_string()))
}

/// Keep a found pair as a suggestion and tell an open window. Only the pair is stored.
fn offer(old: &str, new: &str) {
    match crate::db::add_dictionary_suggestion(old, new) {
        Ok(true) => {
            log::info!("word suggestion saved");
            if let (Some(app), Ok(list)) = (crate::pipeline::app_handle(), crate::db::list_dictionary_suggestions()) {
                use tauri::Emitter;
                let _ = app.emit(crate::model::EV_DICTIONARY_SUGGESTIONS, list);
            }
        }
        Ok(false) => {}
        Err(e) => log::warn!("word suggestion not saved: {e}"),
    }
}

#[cfg(windows)]
pub mod uia {
    //! The UI Automation thread: one long-lived MTA thread owns the IUIAutomation object.
    use super::*;
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    use windows::core::Interface;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::UI::Accessibility::*;

    /// Time for the whole read of one window.
    pub const BUDGET: Duration = Duration::from_millis(80);
    /// Per cross-process call; a hung app costs at most this.
    const CALL_TIMEOUT_MS: u32 = 60;
    /// Most elements visited in the window tree.
    const MAX_ELEMENTS: usize = 400;
    /// Most characters taken from one text (field or terminal).
    const MAX_TEXT: usize = 6000;

    /// Apps that build a whole accessibility tree as soon as a UIA client walks them
    /// (Chromium, Electron) and editors that then ask to switch on their screen reader
    /// mode: only the title and the focused field there, no walk.
    const NO_WALK: &[&str] = &[
        "chrome.exe", "msedge.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe", "firefox.exe",
        "slack.exe", "discord.exe", "ms-teams.exe", "teams.exe", "notion.exe", "obsidian.exe", "spotify.exe",
        "whatsapp.exe", "figma.exe", "claude.exe", "chatgpt.exe", "msedgewebview2.exe",
    ];
    /// VS Code and its forks show a "screen reader detected" prompt once a UIA client
    /// talks to them: title only.
    const TITLE_ONLY: &[&str] = &["code.exe", "code - insiders.exe", "cursor.exe", "windsurf.exe", "vscodium.exe"];

    /// Control types whose names are content.
    const CONTENT: &[UIA_CONTROLTYPE_ID] = &[
        UIA_TextControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_DataItemControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_HeaderItemControlTypeId,
        UIA_DocumentControlTypeId,
        UIA_EditControlTypeId,
        UIA_WindowControlTypeId,
        UIA_TitleBarControlTypeId,
        UIA_GroupControlTypeId,
    ];

    pub enum Job {
        Read { generation: u64, hwnd: isize, process: String, title: String },
        Field { hwnd: isize, reply: Sender<FieldState> },
        /// Watch the focused field after a paste for a corrected word.
        Watch { hwnd: isize, pasted: String },
        /// A key press while a watch runs.
        Typed,
    }

    /// A field watch lasts this long after the paste.
    const WATCH_FOR: Duration = Duration::from_secs(20);
    /// Reads without typing (a correction by mouse, from the spell checker's menu), plus
    /// the last one at `WATCH_FOR`.
    const FIXED_READS_MS: [u64; 2] = [6000, 13_000];
    /// With typing, one read once the keys rest this long.
    const TYPING_PAUSE: Duration = Duration::from_millis(900);
    const MAX_READS: u32 = 12;
    /// Longer fields (a whole terminal buffer, a document) are not watched.
    const MAX_FIELD_TEXT: usize = 20_000;

    /// One field being watched. Its text lives in RAM only for the watch.
    struct Watch {
        element: IUIAutomationElement,
        baseline: String,
        pasted: String,
        started: Instant,
        next_fixed: usize,
        typed_at: Option<Instant>,
        reads: u32,
        found: Option<(String, String)>,
    }

    impl Watch {
        fn due(&self) -> Instant {
            let mut due = self.started + WATCH_FOR;
            if let Some(ms) = FIXED_READS_MS.get(self.next_fixed) {
                due = due.min(self.started + Duration::from_millis(*ms));
            }
            if let Some(t) = self.typed_at {
                due = due.min(t + TYPING_PAUSE);
            }
            due
        }

        /// One read. False when the watch is over (time, read limit, field gone or sent).
        unsafe fn read(&mut self) -> bool {
            let now = Instant::now();
            if FIXED_READS_MS.get(self.next_fixed).is_some_and(|ms| now >= self.started + Duration::from_millis(*ms)) {
                self.next_fixed += 1;
            }
            if self.typed_at.is_some_and(|t| now >= t + TYPING_PAUSE) {
                self.typed_at = None;
            }
            self.reads += 1;
            let Some(text) = field_text(&self.element) else { return false };
            if let Some(pair) = corrected_word(&self.baseline, &text, &self.pasted) {
                self.found = Some(pair);
            } else if pasted_text_gone(&text, &self.pasted) {
                return false;
            }
            now < self.started + WATCH_FOR && self.reads < MAX_READS
        }
    }

    /// Whole text of a field: TextPattern, else ValuePattern. Never a password field.
    unsafe fn field_text(el: &IUIAutomationElement) -> Option<String> {
        if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true) {
            return None;
        }
        let text = if let Ok(tp) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            tp.DocumentRange().and_then(|r| r.GetText(MAX_FIELD_TEXT as i32 + 1)).ok()?.to_string()
        } else {
            let value = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok()?;
            value.CurrentValue().ok()?.to_string()
        };
        (text.chars().count() <= MAX_FIELD_TEXT).then_some(text)
    }

    unsafe fn start_watch(automation: &IUIAutomation, hwnd: isize, pasted: String) -> Option<Watch> {
        let element = automation.GetFocusedElement().ok()?;
        if element.CurrentProcessId().ok()? != pid_of(hwnd) as i32 {
            return None;
        }
        watch_element(element, pasted)
    }

    unsafe fn watch_element(element: IUIAutomationElement, pasted: String) -> Option<Watch> {
        let baseline = field_text(&element)?;
        // The pasted text has to be in there, else this is not the field it went to.
        if !contains_words(&baseline, &pasted) {
            return None;
        }
        Some(Watch {
            element,
            baseline,
            pasted,
            started: Instant::now(),
            next_fixed: 0,
            typed_at: None,
            reads: 0,
            found: None,
        })
    }

    /// End a watch: offer what it found, stop the typing reports, release the element.
    fn end_watch(watch: Option<Watch>) {
        let Some(watch) = watch else { return };
        crate::hotkey::set_watch_keys(false);
        if let Some((old, new)) = &watch.found {
            offer(old, new);
        }
    }

    /// A real Win32 edit control (hidden, never focused) watched like after a paste: the
    /// user fixes one word after 3 s by typing. Prints reads, ms per read, CPU and RAM.
    /// `cargo test --lib watch_on_a_real_edit_control -- --ignored --nocapture --test-threads=1`
    #[cfg(test)]
    #[test]
    #[ignore = "Creates a hidden edit control and watches it for 20 s"]
    fn watch_on_a_real_edit_control() {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::{FILETIME, LPARAM, WPARAM};
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
        use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, GetThreadTimes};
        use windows::Win32::UI::WindowsAndMessaging::*;
        fn private_mb() -> f64 {
            unsafe {
                let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
                let _ = GetProcessMemoryInfo(
                    GetCurrentProcess(),
                    &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                    std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                );
                c.PrivateUsage as f64 / 1_048_576.0
            }
        }
        fn cpu_ms() -> f64 {
            let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            unsafe {
                let _ = GetThreadTimes(GetCurrentThread(), &mut a, &mut b, &mut k, &mut u);
            }
            let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 10_000.0;
            t(k) + t(u)
        }
        let (tx, rx) = channel::<isize>();
        let (done_tx, done_rx) = channel::<()>();
        let owner = std::thread::spawn(move || unsafe {
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                w!("Hallo Anna, ich teste Spechi heute mit Cloth."),
                WINDOW_STYLE(0),
                0,
                0,
                400,
                40,
                None,
                None,
                None,
                None,
            )
            .map(|h| h.0 as isize)
            .unwrap_or(0);
            tx.send(edit).unwrap();
            let mut msg = MSG::default();
            loop {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if done_rx.try_recv().is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = DestroyWindow(HWND(edit as *mut core::ffi::c_void));
        });
        let edit = rx.recv().unwrap();
        assert_ne!(edit, 0);
        let set_text = |text: &str| unsafe {
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            SendMessageW(HWND(edit as *mut core::ffi::c_void), WM_SETTEXT, WPARAM(0), LPARAM(PCWSTR(wide.as_ptr()).0 as isize));
        };
        let automation = unsafe { create() }.expect("UIA");
        let ram_before = private_mb();
        let cpu_before = cpu_ms();
        let element = unsafe { automation.ElementFromHandle(HWND(edit as *mut core::ffi::c_void)) }.expect("element");
        let mut watch = unsafe { watch_element(element, "Hallo Anna, ich teste Spechi heute mit Cloth.".into()) }.expect("watch");
        let mut fixed = false;
        let mut read_ms = Vec::new();
        loop {
            // The worker sleeps in recv_timeout until the next read; so does this loop.
            let due = watch.due();
            if !fixed && due > watch.started + Duration::from_secs(3) {
                std::thread::sleep((watch.started + Duration::from_secs(3)).saturating_duration_since(Instant::now()));
                set_text("Hallo Anna, ich teste Spechy heute mit Cloth.");
                watch.typed_at = Some(Instant::now()); // what the keyboard hook reports
                fixed = true;
                continue;
            }
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let t = Instant::now();
            let go_on = unsafe { watch.read() };
            read_ms.push(t.elapsed().as_secs_f64() * 1000.0);
            if !go_on {
                break;
            }
        }
        let took = watch.started.elapsed();
        let found = watch.found.clone();
        drop(watch);
        let cpu = cpu_ms() - cpu_before;
        println!(
            "watch: {} reads in {:.1} s, ms per read {:?}, CPU of the watching thread {:.1} ms, RAM private {:.1} -> {:.1} MB",
            read_ms.len(),
            took.as_secs_f64(),
            read_ms.iter().map(|m| (m * 10.0).round() / 10.0).collect::<Vec<_>>(),
            cpu,
            ram_before,
            private_mb()
        );
        done_tx.send(()).unwrap();
        owner.join().unwrap();
        assert_eq!(found, Some(("Spechi".to_string(), "Spechy".to_string())));
        assert!(read_ms.len() <= MAX_READS as usize);
    }

    static SENDER: OnceLock<Mutex<Sender<(Instant, Job)>>> = OnceLock::new();

    pub fn request(job: Job) {
        let sender = SENDER.get_or_init(|| {
            let (tx, rx) = channel();
            std::thread::Builder::new()
                .name("spechy-uia".into())
                .spawn(move || worker(rx))
                .expect("the UI Automation thread could not start");
            Mutex::new(tx)
        });
        if let Ok(s) = sender.lock() {
            let _ = s.send((Instant::now(), job));
        }
    }

    fn worker(rx: Receiver<(Instant, Job)>) {
        let Some(automation) = (unsafe { create() }) else {
            log::warn!("screen context: UI Automation is not available");
            // Answer field questions with "unknown" from now on.
            for (_, job) in rx {
                if let Job::Field { reply, .. } = job {
                    let _ = reply.send(FieldState::Unknown);
                }
            }
            return;
        };
        let mut watch: Option<Watch> = None;
        loop {
            // Idle: sleep until a job comes. Watching: also wake for the next read.
            let next = match &watch {
                None => rx.recv().ok(),
                Some(w) => match rx.recv_timeout(w.due().saturating_duration_since(Instant::now())) {
                    Ok(job) => Some(job),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        let go_on = watch.as_mut().is_some_and(|w| unsafe { w.read() });
                        if !go_on {
                            end_watch(watch.take());
                        }
                        continue;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
                },
            };
            let Some((queued, job)) = next else {
                end_watch(watch.take());
                return;
            };
            match job {
                Job::Watch { hwnd, pasted } => {
                    end_watch(watch.take());
                    watch = unsafe { start_watch(&automation, hwnd, pasted) };
                    if watch.is_some() {
                        crate::hotkey::set_watch_keys(true);
                    }
                }
                Job::Typed => {
                    if let Some(w) = watch.as_mut() {
                        w.typed_at = Some(Instant::now());
                    }
                }
                // A read that waited behind a slow one is stale: the dictation moved on.
                Job::Read { generation, hwnd, process, title } => {
                    // A new dictation starts: the last field watch is over.
                    end_watch(watch.take());
                    if queued.elapsed() > Duration::from_secs(2) {
                        continue;
                    }
                    let started = Instant::now();
                    let texts = unsafe { read_window(&automation, hwnd, &process, BUDGET) };
                    let fresh = extract_terms(&title, &texts.texts, MAX_TERMS);
                    let terms = with_app_cache(&process, fresh);
                    log::info!(
                        "screen context: {} terms in {} ms ({} elements)",
                        terms.len(),
                        started.elapsed().as_millis(),
                        texts.elements
                    );
                    store(generation, terms);
                }
                Job::Field { hwnd, reply } => {
                    let state = if queued.elapsed() > Duration::from_millis(500) {
                        FieldState::Unknown
                    } else {
                        unsafe { focused_field(&automation, hwnd) }
                    };
                    let _ = reply.send(state);
                }
            }
        }
    }

    pub(crate) unsafe fn create() -> Option<IUIAutomation> {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        if let Ok(a2) = automation.cast::<IUIAutomation2>() {
            let _ = a2.SetConnectionTimeout(CALL_TIMEOUT_MS);
            let _ = a2.SetTransactionTimeout(CALL_TIMEOUT_MS);
        }
        Some(automation)
    }

    #[derive(Default)]
    pub(crate) struct WindowText {
        pub texts: Vec<String>,
        pub elements: usize,
        /// Characters read from text fields or terminals.
        pub text_chars: usize,
    }

    fn pid_of(hwnd: isize) -> u32 {
        let mut pid = 0u32;
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(
                HWND(hwnd as *mut core::ffi::c_void),
                Some(&mut pid),
            );
        }
        pid
    }

    fn cap(mut s: String) -> String {
        if s.len() > MAX_TEXT {
            let mut cut = s.len() - MAX_TEXT;
            while !s.is_char_boundary(cut) {
                cut += 1;
            }
            // Keep the end: in a field the cursor is usually there, in a terminal the prompt.
            s = s[cut..].to_string();
        }
        s
    }

    /// Visible text of an element with TextPattern, else its value.
    unsafe fn element_text(el: &IUIAutomationElement) -> Option<String> {
        // Password fields say so; an element that cannot answer is no password field.
        if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
            return None;
        }
        if let Ok(text) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            let mut out = String::new();
            if let Ok(ranges) = text.GetVisibleRanges() {
                for i in 0..ranges.Length().unwrap_or(0).min(50) {
                    if let Ok(r) = ranges.GetElement(i) {
                        if let Ok(t) = r.GetText(MAX_TEXT as i32) {
                            out.push_str(&t.to_string());
                            out.push('\n');
                        }
                    }
                    if out.len() > MAX_TEXT * 2 {
                        break;
                    }
                }
            }
            if out.trim().is_empty() {
                if let Ok(t) = text.DocumentRange().and_then(|r| r.GetText(MAX_TEXT as i32)) {
                    out = t.to_string();
                }
            }
            if !out.trim().is_empty() {
                return Some(cap(out));
            }
        }
        if let Ok(value) = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            if let Ok(v) = value.CurrentValue() {
                let v = v.to_string();
                if !v.trim().is_empty() {
                    return Some(cap(v));
                }
            }
        }
        None
    }

    /// Read the focused field (when it belongs to the window's app) and the visible names
    /// in the window, within `budget`.
    pub(crate) unsafe fn read_window(automation: &IUIAutomation, hwnd: isize, process: &str, budget: Duration) -> WindowText {
        let started = Instant::now();
        let mut out = WindowText::default();
        let process = process.to_lowercase();
        if TITLE_ONLY.contains(&process.as_str()) {
            return out;
        }
        let pid = pid_of(hwnd) as i32;
        // 1) The focused field.
        if let Ok(focused) = automation.GetFocusedElement() {
            if focused.CurrentProcessId().ok() == Some(pid) {
                if let Some(t) = element_text(&focused) {
                    out.text_chars += t.chars().count();
                    out.texts.push(t);
                }
            }
        }
        if NO_WALK.contains(&process.as_str()) || started.elapsed() >= budget {
            return out;
        }
        // 2) Names of the visible elements, breadth first.
        let Ok(cache) = automation.CreateCacheRequest() else { return out };
        for p in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId, UIA_ClassNamePropertyId] {
            let _ = cache.AddProperty(p);
        }
        let Ok(walker) = automation.ControlViewWalker() else { return out };
        let Ok(root) = automation.ElementFromHandleBuildCache(HWND(hwnd as *mut core::ffi::c_void), &cache) else {
            return out;
        };
        let mut queue = VecDeque::from([root]);
        let mut terminal_read = false;
        while let Some(el) = queue.pop_front() {
            if started.elapsed() >= budget || out.elements >= MAX_ELEMENTS {
                break;
            }
            out.elements += 1;
            if el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) && out.elements > 1 {
                continue;
            }
            let class = el.CachedClassName().map(|c| c.to_string()).unwrap_or_default();
            // A terminal shows its text only through TextPattern (Windows Terminal, console).
            if !terminal_read && matches!(class.as_str(), "TermControl" | "ConsoleWindowClass") {
                terminal_read = true;
                if let Some(t) = element_text(&el) {
                    out.text_chars += t.chars().count();
                    out.texts.push(t);
                }
            }
            // Names of things that carry content (labels, list and tree items such as file
            // names, tabs, links), not of buttons and scroll bars ("Vertical Small Increase").
            let control = el.CachedControlType().map(|c| c.0).unwrap_or(0);
            if CONTENT.iter().any(|c| c.0 == control) {
                if let Ok(name) = el.CachedName() {
                    let name = name.to_string();
                    if !name.trim().is_empty() && name.len() < 300 {
                        out.texts.push(name);
                    }
                }
            }
            let mut child = walker.GetFirstChildElementBuildCache(&el, &cache).ok();
            while let Some(c) = child {
                if queue.len() > MAX_ELEMENTS {
                    break;
                }
                child = walker.GetNextSiblingElementBuildCache(&c, &cache).ok();
                queue.push_back(c);
                if started.elapsed() >= budget {
                    break;
                }
            }
        }
        out
    }

    /// Decide from the focused element whether the paste can have landed in a text field.
    /// Only a clear "no" counts as NotWritable; anything unclear is Writable or Unknown.
    pub(crate) unsafe fn focused_field(automation: &IUIAutomation, hwnd: isize) -> FieldState {
        let Ok(focused) = automation.GetFocusedElement() else { return FieldState::Unknown };
        element_field(&focused, pid_of(hwnd) as i32)
    }

    /// The facts of one element, then `decide`.
    pub(crate) unsafe fn element_field(focused: &IUIAutomationElement, pid: i32) -> FieldState {
        let Ok(focus_pid) = focused.CurrentProcessId() else { return FieldState::Unknown };
        let control = focused.CurrentControlType().unwrap_or(UIA_CONTROLTYPE_ID(0));
        let class = focused.CurrentClassName().map(|c| c.to_string()).unwrap_or_default();
        let has_value = focused.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok();
        let value_read_only = has_value.as_ref().map(|v| v.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true));
        let has_text = focused.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).is_ok();
        let editable = focused
            .GetCurrentPropertyValue(UIA_IsTextEditPatternAvailablePropertyId)
            .ok()
            .and_then(|v| bool::try_from(&v).ok())
            .unwrap_or(false);
        decide(FocusFacts {
            same_app: focus_pid == pid,
            control: control.0,
            class: &class,
            value_writable: value_read_only == Some(false),
            has_value: has_value.is_some(),
            has_text,
            text_editable: editable,
        })
    }

    pub(crate) struct FocusFacts<'a> {
        pub same_app: bool,
        pub control: i32,
        pub class: &'a str,
        pub value_writable: bool,
        pub has_value: bool,
        pub has_text: bool,
        pub text_editable: bool,
    }

    /// The decision, separate for tests.
    pub(crate) fn decide(f: FocusFacts) -> FieldState {
        // Focus went somewhere else (another app took it): no statement.
        if !f.same_app {
            return FieldState::Unknown;
        }
        // Terminals and consoles take text without being an Edit.
        if matches!(f.class, "TermControl" | "ConsoleWindowClass" | "PseudoConsoleWindow") {
            return FieldState::Writable;
        }
        if f.value_writable || f.text_editable {
            return FieldState::Writable;
        }
        let edit = f.control == UIA_EditControlTypeId.0;
        let document = f.control == UIA_DocumentControlTypeId.0;
        let combo = f.control == UIA_ComboBoxControlTypeId.0;
        // An Edit or ComboBox without a clear read-only answer may still take text.
        if (edit || combo) && !(f.has_value && !f.value_writable) {
            return FieldState::Writable;
        }
        // Clearly no field: a read-only document (a web page), a button, list, tree,
        // menu, tab, or a window/pane that offers no text at all.
        let not_field = [
            UIA_ButtonControlTypeId,
            UIA_ListControlTypeId,
            UIA_ListItemControlTypeId,
            UIA_TreeControlTypeId,
            UIA_TreeItemControlTypeId,
            UIA_MenuItemControlTypeId,
            UIA_MenuBarControlTypeId,
            UIA_TabItemControlTypeId,
            UIA_HyperlinkControlTypeId,
            UIA_ImageControlTypeId,
            UIA_CheckBoxControlTypeId,
            UIA_RadioButtonControlTypeId,
            UIA_DataItemControlTypeId,
        ]
        .iter()
        .any(|c| c.0 == f.control);
        if document && f.has_value && !f.value_writable && !f.text_editable {
            return FieldState::NotWritable;
        }
        if not_field && !f.has_text {
            return FieldState::NotWritable;
        }
        // Panes, windows, groups, custom controls: games and canvases look like this. Unclear.
        FieldState::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_and_file_names_come_first() {
        let title = "wispr-flow-2026-11.md - Spechy - Zeron";
        let text = "PS D:\\AI-OS\\projects\\apps\\Spechy> ollama run qwen3-coder\nloading model qwen3-coder\nSettings File Edit\nAnna wrote to Anna about the parseTokens function in screen_context.rs";
        let terms = extract_terms(title, &[text.to_string()], 30);
        for want in ["wispr-flow-2026-11.md", "qwen3-coder", "AI-OS", "parseTokens", "screen_context.rs", "Anna", "Spechy", "Zeron"] {
            assert!(terms.iter().any(|t| t == want), "{want} missing in {terms:?}");
        }
        // UI words, plain lower case words and the drive letter stay out.
        for unwanted in ["Settings", "File", "Edit", "loading", "model", "D:", "PS"] {
            assert!(!terms.iter().any(|t| t == unwanted), "{unwanted} should not be in {terms:?}");
        }
        // Identifiers rank above names.
        let pos = |w: &str| terms.iter().position(|t| t == w).unwrap();
        assert!(pos("qwen3-coder") < pos("Anna"));
    }

    #[test]
    fn links_mails_hashes_numbers_and_letterless_words_are_skipped() {
        let text = "see https://example.com/a-b and www.test-site.de, mail remo@example.com, commit 3f9a2b7c1d4e, 2026-11-29 at 12:30, v1 . -- ...";
        let terms = extract_terms("", &[text.to_string()], 30);
        assert!(terms.iter().all(|t| !t.contains("http") && !t.contains('@') && !t.starts_with("www")), "{terms:?}");
        assert!(!terms.iter().any(|t| t == "3f9a2b7c1d4e" || t == "2026-11-29" || t == "v1"), "{terms:?}");
        assert!(terms.iter().all(|t| t.chars().filter(|c| c.is_alphabetic()).count() >= 2));
    }

    #[test]
    fn names_need_two_sightings_or_the_title() {
        let terms = extract_terms("Lisa - Chat", &["Heute kommt Martin. Lisa schreibt, Martin kommt später. Einmal Gustav.".into()], 30);
        assert!(terms.contains(&"Martin".to_string()) && terms.contains(&"Lisa".to_string()), "{terms:?}");
        assert!(!terms.contains(&"Gustav".to_string()), "{terms:?}");
    }

    #[test]
    fn the_list_is_capped() {
        let text: String = (0..200).map(|i| format!("item-{i}-name ")).collect();
        assert_eq!(extract_terms("", &[text], MAX_TERMS).len(), MAX_TERMS);
        assert!(extract_terms("", &[], MAX_TERMS).is_empty());
    }

    #[test]
    fn a_single_corrected_word_is_found() {
        let pasted = "Ich teste Spechi heute mit Cloth.";
        let before = "Hallo Anna, Ich teste Spechi heute mit Cloth.";
        let fixed = |a: &str| corrected_word(before, a, pasted);
        let pair = |o: &str, n: &str| Some((o.to_string(), n.to_string()));
        assert_eq!(fixed("Hallo Anna, Ich teste Spechy heute mit Cloth."), pair("Spechi", "Spechy"));
        assert_eq!(fixed("Hallo Anna, Ich teste Spechi heute mit Claude."), pair("Cloth", "Claude"));
        // Nothing changed, punctuation or case only, two words, a different word.
        assert_eq!(fixed(before), None);
        assert_eq!(fixed("Hallo Anna, Ich teste Spechi heute mit Cloth!"), None);
        assert_eq!(fixed("Hallo Anna, Ich teste spechi heute mit Cloth."), None);
        assert_eq!(fixed("Hallo Anna, Ich teste Spechy heute mit Claude."), None);
        assert_eq!(fixed("Hallo Anna, Ich teste Spechi morgen mit Cloth."), None, "heute -> morgen is a new word");
        // A word Spechy did not write, appended text, a deleted word.
        assert_eq!(fixed("Hallo Anne, Ich teste Spechi heute mit Cloth."), None);
        assert_eq!(fixed("Hallo Anna, Ich teste Spechi heute mit Cloth. Bis dann"), None);
        assert_eq!(fixed("Hallo Anna, Ich teste heute mit Cloth."), None);
        // Numbers or a single letter are no dictionary words.
        assert_eq!(corrected_word("um 3 Uhr", "um 4 Uhr", "um 3 Uhr"), None);
    }

    #[test]
    fn spelling_fixes_and_other_words() {
        for (o, n) in [("Spechi", "Spechy"), ("Cloth", "Claude"), ("Wispa", "Wispr"), ("Qwen", "Quen"), ("builden", "bilden")] {
            assert!(looks_like_spelling_fix(o, n), "{o} -> {n}");
        }
        for (o, n) in [("big", "large"), ("Montag", "Dienstag"), ("heute", "morgen"), ("ja", "nein")] {
            assert!(!looks_like_spelling_fix(o, n), "{o} -> {n}");
        }
    }

    #[test]
    fn the_pasted_text_is_found_and_missed() {
        assert!(contains_words("Hi there.\nIch teste  Spechy heute", "Ich teste Spechy heute"));
        assert!(!contains_words("Ich teste heute", "Ich teste Spechy heute"));
        assert!(!pasted_text_gone("Ich teste Spechy morgen", "Ich teste Spechy heute"));
        assert!(pasted_text_gone("", "Ich teste Spechy heute"));
        assert!(pasted_text_gone("ganz anderer Text", "Ich teste Spechy heute"));
    }

    #[test]
    fn no_screen_result_means_no_terms() {
        assert!(terms(u64::MAX).is_empty());
    }

    #[test]
    fn the_app_cache_brings_back_terms_seen_before() {
        let process = "cache-test.exe";
        let first = with_app_cache(process, vec!["alpha-one.rs".into(), "beta_two".into()]);
        assert_eq!(first, ["alpha-one.rs", "beta_two"]);
        let second = with_app_cache(process, vec!["gamma-three".into()]);
        assert_eq!(second, ["gamma-three", "alpha-one.rs", "beta_two"]);
        // Another app does not see them.
        assert_eq!(with_app_cache("other-app.exe", vec![]), Vec::<String>::new());
    }

    /// Reads the open windows of a few apps the way a dictation start would (read only, no
    /// clicks, no focus change) and prints time, elements, characters, terms and RAM.
    /// `cargo test --lib screen_context_measure -- --ignored --nocapture --test-threads=1`
    #[cfg(windows)]
    #[test]
    #[ignore = "Reads the UI Automation tree of open windows on this desktop"]
    fn screen_context_measure() {
        use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
        use windows::Win32::System::Threading::GetCurrentProcess;
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, IsWindowVisible};
        fn private_mb() -> f64 {
            unsafe {
                let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
                let _ = GetProcessMemoryInfo(
                    GetCurrentProcess(),
                    &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS,
                    std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                );
                c.PrivateUsage as f64 / 1_048_576.0
            }
        }
        unsafe extern "system" fn collect(hwnd: HWND, list: LPARAM) -> BOOL {
            let list = &mut *(list.0 as *mut Vec<isize>);
            if IsWindowVisible(hwnd).as_bool() {
                list.push(hwnd.0 as isize);
            }
            BOOL(1)
        }
        let mut windows_list: Vec<isize> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM(&mut windows_list as *mut _ as isize));
        }
        let before = private_mb();
        let automation = unsafe { uia::create() }.expect("UIA");
        let after_create = private_mb();
        let wanted = ["windowsterminal.exe", "zeron.exe", "explorer.exe", "goetia.exe", "notepad.exe", "chrome.exe"];
        let mut done: Vec<String> = Vec::new();
        for hwnd in windows_list {
            let info = crate::winutil::app_for(hwnd).process_name;
            let mut title_buf = [0u16; 512];
            let n = unsafe { GetWindowTextW(HWND(hwnd as *mut core::ffi::c_void), &mut title_buf) };
            let title = String::from_utf16_lossy(&title_buf[..n.max(0) as usize]);
            if !wanted.contains(&info.as_str()) || done.contains(&info) || title.is_empty() {
                continue;
            }
            done.push(info.clone());
            {
                let t = std::time::Instant::now();
                let pid = unsafe {
                    let mut p = 0u32;
                    windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(HWND(hwnd as *mut core::ffi::c_void), Some(&mut p));
                    p as i32
                };
                let state = unsafe {
                    automation
                        .ElementFromHandle(HWND(hwnd as *mut core::ffi::c_void))
                        .map(|el| uia::element_field(&el, pid))
                        .unwrap_or(FieldState::Unknown)
                };
                println!("{info:<22} field check on the window: {state:?} in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            }
            for budget in [uia::BUDGET, std::time::Duration::from_millis(400)] {
                let t = std::time::Instant::now();
                let read = unsafe { uia::read_window(&automation, hwnd, &info, budget) };
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                let terms = extract_terms(&title, &read.texts, MAX_TERMS);
                let ids = terms.iter().filter(|w| score(w) >= 3).count();
                println!(
                    "{info:<22} budget {:>3} ms: {ms:>6.1} ms, {:>3} elements, {:>5} text chars, {:>2} terms ({ids} identifiers)",
                    budget.as_millis(),
                    read.elements,
                    read.text_chars,
                    terms.len()
                );
                if budget == uia::BUDGET {
                    println!("    sample: {:?}", terms.iter().take(8).collect::<Vec<_>>());
                }
            }
        }
        println!("RAM private: {before:.1} MB before, {after_create:.1} MB with UIA, {:.1} MB after the reads", private_mb());
    }

    /// Real Win32 controls (hidden, never focused, nothing on screen) through UI Automation:
    /// an edit field counts as a field, a button and a list do not, read-only stays unclear.
    /// `cargo test --lib field_state_on_real_controls -- --ignored --test-threads=1`
    #[cfg(windows)]
    #[test]
    #[ignore = "Creates hidden test windows and asks UI Automation about them"]
    fn field_state_on_real_controls() {
        use windows::core::{w, PCWSTR};
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Threading::GetCurrentProcessId;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let (tx, rx) = std::sync::mpsc::channel::<Vec<(&'static str, isize)>>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        // The windows live on their own thread with a message loop, like a real app.
        let owner = std::thread::spawn(move || unsafe {
            let make = |class: PCWSTR, style: u32| {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    w!("spechy field test"),
                    WINDOW_STYLE(style),
                    0,
                    0,
                    200,
                    40,
                    None,
                    None,
                    None,
                    None,
                )
                .map(|h| h.0 as isize)
                .unwrap_or(0)
            };
            let list = vec![
                ("edit", make(w!("EDIT"), 0)),
                ("edit-readonly", make(w!("EDIT"), 0x0800)), // ES_READONLY
                ("button", make(w!("BUTTON"), 0)),
                ("listbox", make(w!("LISTBOX"), 0)),
                ("static", make(w!("STATIC"), 0)),
            ];
            tx.send(list.clone()).unwrap();
            let mut msg = MSG::default();
            loop {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if done_rx.try_recv().is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            for (_, h) in list {
                let _ = DestroyWindow(HWND(h as *mut core::ffi::c_void));
            }
        });
        let windows_list = rx.recv().unwrap();
        let automation = unsafe { uia::create() }.expect("UIA");
        let pid = unsafe { GetCurrentProcessId() } as i32;
        let mut results = Vec::new();
        for (name, hwnd) in &windows_list {
            assert_ne!(*hwnd, 0, "{name} window could not be created");
            let t = std::time::Instant::now();
            let state = unsafe {
                automation
                    .ElementFromHandle(HWND(*hwnd as *mut core::ffi::c_void))
                    .map(|el| uia::element_field(&el, pid))
                    .unwrap_or(FieldState::Unknown)
            };
            println!("{name:<14} {state:?} in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            results.push((*name, state));
        }
        done_tx.send(()).unwrap();
        owner.join().unwrap();
        let get = |n: &str| results.iter().find(|(name, _)| *name == n).unwrap().1;
        assert_eq!(get("edit"), FieldState::Writable);
        assert_eq!(get("button"), FieldState::NotWritable);
        assert_eq!(get("listbox"), FieldState::NotWritable);
        assert_ne!(get("edit-readonly"), FieldState::Writable);
        assert_ne!(get("static"), FieldState::NotWritable);
    }

    #[cfg(windows)]
    #[test]
    fn field_decision_only_warns_when_sure() {
        use super::uia::{decide, FocusFacts};
        use windows::Win32::UI::Accessibility::*;
        let base = |control: UIA_CONTROLTYPE_ID| FocusFacts {
            same_app: true,
            control: control.0,
            class: "",
            value_writable: false,
            has_value: false,
            has_text: false,
            text_editable: false,
        };
        // A web page document without an input (Chrome with the focus on the page).
        let mut page = base(UIA_DocumentControlTypeId);
        page.has_value = true;
        page.has_text = true;
        assert_eq!(decide(page), FieldState::NotWritable);
        // A button, a list item.
        assert_eq!(decide(base(UIA_ButtonControlTypeId)), FieldState::NotWritable);
        assert_eq!(decide(base(UIA_ListItemControlTypeId)), FieldState::NotWritable);
        // Edit fields, writable values, editable documents, terminals: written.
        assert_eq!(decide(base(UIA_EditControlTypeId)), FieldState::Writable);
        let mut value = base(UIA_CustomControlTypeId);
        value.has_value = true;
        value.value_writable = true;
        assert_eq!(decide(value), FieldState::Writable);
        let mut doc = base(UIA_DocumentControlTypeId);
        doc.has_text = true;
        doc.text_editable = true;
        assert_eq!(decide(doc), FieldState::Writable);
        let mut term = base(UIA_PaneControlTypeId);
        term.class = "TermControl";
        assert_eq!(decide(term), FieldState::Writable);
        // Unclear: panes, windows, custom canvases (games), focus in another app.
        assert_eq!(decide(base(UIA_PaneControlTypeId)), FieldState::Unknown);
        assert_eq!(decide(base(UIA_WindowControlTypeId)), FieldState::Unknown);
        assert_eq!(decide(base(UIA_CustomControlTypeId)), FieldState::Unknown);
        let mut elsewhere = base(UIA_ButtonControlTypeId);
        elsewhere.same_app = false;
        assert_eq!(decide(elsewhere), FieldState::Unknown);
        // A read-only edit is still treated as "maybe" unless the value says read-only.
        let mut ro = base(UIA_EditControlTypeId);
        ro.has_value = true;
        assert_eq!(decide(ro), FieldState::Unknown);
    }
}
