//! Global hotkey chords via a WH_KEYBOARD_LL hook on its own message-loop thread.
//!
//! Layout:
//! - `Engine` is the whole decision logic as a plain state machine: it gets one
//!   key event at a time and answers with a `Decision` (swallow the key, send the
//!   Start-menu mask, messages for the worker). No Win32 in there, so every
//!   critical key sequence is covered by unit tests at the bottom of this file.
//! - The hook callback only feeds the engine and hands messages to a worker
//!   thread through a channel. It never waits on a lock, never logs and never
//!   calls into the pipeline, so Windows cannot drop the hook for being slow.
//! - The engine tracks which keys are physically held from the hook's own
//!   events. Spechy's own injected input (paste, copy, the mask key) is tagged
//!   and ignored, so it can never end or start a chord.
//! - A timer on the hook thread reconciles the tracked keys with
//!   `GetAsyncKeyState` (a key-up can be missed on the secure desktop or while the
//!   hook was briefly gone) and re-installs the hook once per second. A key the hook
//!   swallowed never reaches that state, so the reconcile does not judge it.
//!
//! Start menu: Windows opens it when a Win press ends without another key in
//! between. Only a Win press that actually drove one of our chords gets the
//! unassigned mask key; a bare Win press is never touched, whatever state a
//! dictation is in. The Win key-up itself is never swallowed.
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{mpsc, Mutex, OnceLock, RwLock};
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyEvent {
    PttDown,
    PttUp,
    HandsFreeToggle,
    CommandDown,
    CommandUp,
    PromptDown,
    PromptUp,
    /// The scratchpad chord: held like push-to-talk, the text goes to the scratchpad.
    ScratchpadDown,
    ScratchpadUp,
    Escape,
    PasteLast,
    /// A key while a field is being watched for corrected words (`screen_context`).
    Typed,
    /// The user pressed Ctrl+V by hand right after Spechy pasted.
    UserPaste,
}

#[derive(Debug, Clone, Default)]
pub struct HotkeyConfig {
    pub push_to_talk: String,
    pub hands_free: String,
    pub command: String,
    pub prompt: String,
    pub paste_last: String,
    pub scratchpad: String,
}

impl HotkeyConfig {
    /// The chords of the saved settings.
    pub fn from_settings(keys: &crate::model::Hotkeys) -> Self {
        HotkeyConfig {
            push_to_talk: keys.push_to_talk.clone(),
            hands_free: keys.hands_free.clone(),
            command: keys.command.clone(),
            prompt: keys.prompt.clone(),
            paste_last: keys.paste_last.clone(),
            scratchpad: keys.scratchpad.clone(),
        }
    }
}

/// `dwExtraInfo` of every key event Spechy injects itself (paste, copy, mask key).
/// The hook recognises its own input by it and leaves the chord state alone.
pub const INJECT_TAG: usize = 0x5350_4543; // "SPEC"

// ---------------------------------------------------------------- chord parsing

/// Canonical virtual key codes. Left and right variants are folded into one code
/// so "Ctrl" means either Ctrl key and "Win" means either Windows key.
const VK_SHIFT_ANY: u16 = 0x10;
const VK_CTRL_ANY: u16 = 0x11;
const VK_ALT_ANY: u16 = 0x12;
const VK_WIN_ANY: u16 = 0x5B;
const VK_ESCAPE_KEY: u16 = 0x1B;
/// Unassigned virtual key sent while Win is held so Windows keeps the Start menu shut.
const VK_MASK: u16 = 0xE8;

fn is_modifier(vk: u16) -> bool {
    matches!(vk, VK_SHIFT_ANY | VK_CTRL_ANY | VK_ALT_ANY | VK_WIN_ANY)
}

/// Folds LCONTROL/RCONTROL/CONTROL (and the shift, alt, win variants) into one code.
fn canonical(vk: u32) -> u16 {
    match vk {
        0xA0 | 0xA1 | 0x10 => VK_SHIFT_ANY,
        0xA2 | 0xA3 | 0x11 => VK_CTRL_ANY,
        0xA4 | 0xA5 | 0x12 => VK_ALT_ANY,
        0x5B | 0x5C => VK_WIN_ANY,
        other => other as u16,
    }
}

/// "Ctrl+Win+Space" -> canonical VK codes. Used by the settings validation too.
pub fn parse_chord(chord: &str) -> Result<Vec<u16>, String> {
    let mut keys: Vec<u16> = Vec::new();
    for raw in chord.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        let upper = part.to_uppercase();
        let vk: u16 = match upper.as_str() {
            "CTRL" | "CONTROL" | "STRG" => VK_CTRL_ANY,
            "SHIFT" | "UMSCHALT" => VK_SHIFT_ANY,
            "ALT" | "MENU" => VK_ALT_ANY,
            "WIN" | "WINDOWS" | "META" | "SUPER" | "CMD" => VK_WIN_ANY,
            "SPACE" | "LEER" => 0x20,
            "ESC" | "ESCAPE" => VK_ESCAPE_KEY,
            "TAB" => 0x09,
            "ENTER" | "RETURN" => 0x0D,
            "CAPSLOCK" => 0x14,
            "BACKSPACE" => 0x08,
            _ => {
                if let Some(number) = upper.strip_prefix('F') {
                    if let Ok(index) = number.parse::<u16>() {
                        if (1..=12).contains(&index) {
                            keys.push(0x6F + index);
                            continue;
                        }
                    }
                }
                let mut chars = upper.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if c.is_ascii_alphanumeric() => c as u16,
                    _ => return Err(format!("Unknown key in the chord: {part}")),
                }
            }
        };
        if !keys.contains(&vk) {
            keys.push(vk);
        }
    }
    if keys.is_empty() {
        return Err("The chord is empty.".to_string());
    }
    Ok(keys)
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Chords {
    ptt: Vec<u16>,
    hands_free: Vec<u16>,
    command: Vec<u16>,
    prompt: Vec<u16>,
    paste_last: Vec<u16>,
    scratchpad: Vec<u16>,
}

impl Chords {
    fn from_config(config: &HotkeyConfig) -> Self {
        Chords {
            ptt: parse_chord(&config.push_to_talk).unwrap_or_default(),
            hands_free: parse_chord(&config.hands_free).unwrap_or_default(),
            command: parse_chord(&config.command).unwrap_or_default(),
            prompt: parse_chord(&config.prompt).unwrap_or_default(),
            paste_last: parse_chord(&config.paste_last).unwrap_or_default(),
            scratchpad: parse_chord(&config.scratchpad).unwrap_or_default(),
        }
    }
}

fn config_cell() -> &'static RwLock<Chords> {
    static CHORDS: OnceLock<RwLock<Chords>> = OnceLock::new();
    CHORDS.get_or_init(|| RwLock::new(Chords::default()))
}
/// Bumped on every config change; the hook thread picks the new chords up
/// without ever blocking on the lock.
static CONFIG_VERSION: AtomicU64 = AtomicU64::new(0);

fn apply_config(config: &HotkeyConfig) {
    let parsed = Chords::from_config(config);
    if let Ok(mut guard) = config_cell().write() {
        *guard = parsed;
    }
    CONFIG_VERSION.fetch_add(1, Ordering::SeqCst);
}

pub fn update_config(config: HotkeyConfig) {
    apply_config(&config);
}

// ------------------------------------------------------------------ shared state

/// Written by the pipeline, read by the hook.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static HANDS_FREE_RUNNING: AtomicBool = AtomicBool::new(false);
/// Monotonic ms until which the hotkeys stay paused (0 = not paused). The pause
/// runs out on its own, so a settings window that closes while a shortcut is
/// being recorded can never leave the hotkeys dead.
static SUSPENDED_UNTIL: AtomicU64 = AtomicU64::new(0);
const SUSPEND_MAX_MS: u64 = 120_000;
static STARTED: AtomicBool = AtomicBool::new(false);

/// `screen_context` watches a field for corrected words: report typing.
static WATCH_KEYS: AtomicBool = AtomicBool::new(false);
/// `now_ms()` of the last paste Spechy did (0 = none, or no hint wanted).
static DELIVERED_MS: AtomicU64 = AtomicU64::new(0);
/// A manual Ctrl+V this soon after Spechy pasted counts as "pasted something extra".
const PASTE_HINT_WINDOW_MS: u64 = 2000;

/// Published by the hook for the worker and the pipeline.
static PTT_GENERATION: AtomicU64 = AtomicU64::new(0);
static PTT_HELD: AtomicBool = AtomicBool::new(false);
/// 0 none, 1 push-to-talk, 2 command, 3 prompt, 4 scratchpad: the hold chord that is down.
static HOLD: AtomicU8 = AtomicU8::new(0);
/// Worker side: a PttDown has been handed to the callback and awaits its PttUp.
static PTT_EMITTED: AtomicBool = AtomicBool::new(false);

/// A pending press waits this long so that a longer chord (for example
/// Ctrl+Win+Shift) can still take over before push-to-talk starts.
const PTT_GRACE_MS: u64 = 90;
/// The reconcile only trusts GetAsyncKeyState for keys whose last real event is
/// at least this old (the state lags behind the hook by a moment).
const RECONCILE_GRACE_MS: u64 = 300;
/// After Spechy injected a key-up for a key the user still holds, the system key
/// state says "up" although the finger is down. The reconcile leaves such a key
/// alone for this long; a real event of that key ends the doubt earlier.
const POLLUTION_MS: u64 = 60_000;
/// A swallowed key is invisible to the system key state. If its key-up was lost and
/// no other key is held any more, the reconcile lets it go after this long without
/// an event of its own: longer than any keyboard repeat delay (Windows: up to 1 s),
/// so a key that is really held keeps itself alive through its autorepeat.
const HIDDEN_SILENCE_MS: u64 = 2_000;
/// Timer period of the hook thread (reconcile), and the hook is re-installed
/// every `REINSTALL_TICKS` ticks.
const TICK_MS: u32 = 250;
const REINSTALL_TICKS: u32 = 4;

fn now_ms() -> u64 {
    static BASE: OnceLock<Instant> = OnceLock::new();
    BASE.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

pub fn set_suspended(value: bool) {
    SUSPENDED_UNTIL.store(if value { now_ms() + SUSPEND_MAX_MS } else { 0 }, Ordering::SeqCst);
}

fn suspended_at(now: u64) -> bool {
    let until = SUSPENDED_UNTIL.load(Ordering::SeqCst);
    until != 0 && now < until
}

/// True while a dictation records. Only Escape looks at it: the Start-menu
/// guard deliberately does not, so a hanging dictation cannot kill the Win key.
pub fn set_active(active: bool) {
    ACTIVE.store(active, Ordering::SeqCst);
    if !active {
        HANDS_FREE_RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Told by the pipeline whenever a hands-free dictation starts or ends.
pub fn set_hands_free_running(running: bool) {
    HANDS_FREE_RUNNING.store(running, Ordering::SeqCst);
}

/// Report every real key press as `HotkeyEvent::Typed` while `on` (a field watch runs).
pub fn set_watch_keys(on: bool) {
    WATCH_KEYS.store(on, Ordering::SeqCst);
}

/// Spechy just pasted a dictation: a manual Ctrl+V within `PASTE_HINT_WINDOW_MS` sends
/// `HotkeyEvent::UserPaste` (once). `false` forgets it (a new dictation started).
pub fn mark_delivered(on: bool) {
    DELIVERED_MS.store(if on { now_ms() } else { 0 }, Ordering::SeqCst);
}

/// True while one of the hold chords (push-to-talk, command, prompt, scratchpad) is down.
/// The pipeline's watchdog ends a held dictation once this stays false.
pub fn hold_active() -> bool {
    HOLD.load(Ordering::SeqCst) != 0
}

// ------------------------------------------------------------------ engine

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Message {
    PasteLast,
    /// The push-to-talk chord while hands-free records: submit without waiting.
    PttSubmit,
    PttPending(u64),
    PttReleased,
    /// A longer chord took over a push-to-talk press: the running dictation
    /// continues in the new mode instead of being stopped and restarted.
    PttAbsorbed,
    HandsFree,
    CommandDown,
    CommandUp,
    PromptDown,
    PromptUp,
    ScratchpadDown,
    ScratchpadUp,
    Escape,
    /// A real key press while `Env::watch_keys`.
    Typed,
    /// Ctrl+V by hand within `PASTE_HINT_WINDOW_MS` after Spechy pasted.
    UserPaste,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    Ptt,
    Command,
    Prompt,
    Scratchpad,
}

impl Hold {
    fn code(self) -> u8 {
        match self {
            Hold::Ptt => 1,
            Hold::Command => 2,
            Hold::Prompt => 3,
            Hold::Scratchpad => 4,
        }
    }
    fn chord(self, chords: &Chords) -> &[u16] {
        match self {
            Hold::Ptt => &chords.ptt,
            Hold::Command => &chords.command,
            Hold::Prompt => &chords.prompt,
            Hold::Scratchpad => &chords.scratchpad,
        }
    }
    /// What a longer hold chord sends when it engages. Push-to-talk has none: it starts
    /// through `PttPending` after its grace period.
    fn down_message(self) -> Option<Message> {
        match self {
            Hold::Ptt => None,
            Hold::Command => Some(Message::CommandDown),
            Hold::Prompt => Some(Message::PromptDown),
            Hold::Scratchpad => Some(Message::ScratchpadDown),
        }
    }
    fn up_message(self) -> Message {
        match self {
            Hold::Ptt => Message::PttReleased,
            Hold::Command => Message::CommandUp,
            Hold::Prompt => Message::PromptUp,
            Hold::Scratchpad => Message::ScratchpadUp,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct KeyState {
    /// Time of the last real (not self-injected) event of this key.
    last_real_ms: u64,
    /// Set when Spechy injected a key-up for this key while it is held.
    polluted_ms: Option<u64>,
    /// Every key-down of this press was swallowed, so the system key state never
    /// saw the key and reads "up" while the finger holds it (`Engine::swallow_hides_keys`).
    hidden: bool,
}

/// What the outside world looks like for one decision.
#[derive(Debug, Clone, Copy, Default)]
struct Env {
    now_ms: u64,
    /// A dictation records (Escape cancels it).
    active: bool,
    hands_free_running: bool,
    suspended: bool,
    /// A field watch wants to hear about typing.
    watch_keys: bool,
    /// `now_ms` of Spechy's last paste, 0 = none.
    delivered_ms: u64,
}

#[derive(Debug, Default, PartialEq)]
struct Decision {
    /// Keep the key from the focused app.
    swallow: bool,
    /// Send the unassigned mask key (keeps the Start menu shut).
    mask: bool,
    messages: Vec<Message>,
}

#[derive(Debug, Default)]
struct Engine {
    chords: Chords,
    config_version: u64,
    /// Keys the user physically holds, by canonical code.
    down: BTreeMap<u16, KeyState>,
    hold: Option<Hold>,
    ptt_generation: u64,
    /// A longer chord or a submit used this press: push-to-talk stays off
    /// until every push-to-talk key is up again.
    suppress_ptt: bool,
    /// The push-to-talk chord submitted a hands-free dictation in this press.
    submit_latch: bool,
    hands_free_latch: bool,
    escape_latch: bool,
    paste_latch: bool,
    /// The current Win press drove one of our chords; its release gets the mask.
    win_engaged: bool,
    /// `delivered_ms` of the paste a manual Ctrl+V was already reported for.
    user_paste_for: u64,
    /// A swallowed key never reaches the system key state: on Windows a key the
    /// low-level hook swallows stays "up" for GetAsyncKeyState. Off on Linux,
    /// where nothing can be swallowed and the kernel state sees every key.
    swallow_hides_keys: bool,
}

impl Engine {
    /// The tests model the Windows hook.
    #[cfg(test)]
    fn new(chords: Chords) -> Self {
        Engine { chords, swallow_hides_keys: true, ..Engine::default() }
    }

    fn held(&self, vk: u16) -> bool {
        self.down.contains_key(&vk)
    }

    fn all_held(&self, chord: &[u16]) -> bool {
        !chord.is_empty() && chord.iter().all(|vk| self.held(*vk))
    }

    fn any_held(&self, chord: &[u16]) -> bool {
        chord.iter().any(|vk| self.held(*vk))
    }

    fn any_modifier_held(&self) -> bool {
        [VK_CTRL_ANY, VK_SHIFT_ANY, VK_ALT_ANY, VK_WIN_ANY].iter().any(|vk| self.held(*vk))
    }

    /// Invalidate a push-to-talk press that is still inside its grace period.
    fn bump(&mut self) {
        self.ptt_generation += 1;
    }

    /// One of our chords engaged. With Win held, the mask goes out right away,
    /// also when the engaging key is Win itself (Ctrl, then Win): SendInput from
    /// inside the hook is processed after the event being handled, so a mask
    /// sent on the Win key-up alone lands behind that key-up and the Start menu
    /// opens anyway. Sent now, it sits between Win down and Win up. The Win
    /// press is marked as well, so its release gets a second mask.
    fn engage(&mut self, _vk: u16, decision: &mut Decision) {
        if self.held(VK_WIN_ANY) {
            self.win_engaged = true;
            decision.mask = true;
        }
    }

    /// Feed one key event. `ours` marks input Spechy injected itself.
    fn on_key(&mut self, vk: u16, is_down: bool, ours: bool, env: Env) -> Decision {
        if vk == VK_MASK {
            return Decision::default();
        }
        if ours {
            // Our own synthetic input never drives a chord. A synthetic key-up of
            // a key the user still holds leaves the system key state wrong, so
            // the reconcile must not trust it for a while.
            if let Some(state) = self.down.get_mut(&vk) {
                state.polluted_ms = if is_down { None } else { Some(env.now_ms) };
            }
            return Decision::default();
        }
        if is_down {
            // Nothing of a new press has reached the system yet; a repeat stays
            // hidden only while every key-down of the press was swallowed.
            let unseen = self.down.get(&vk).is_none_or(|state| state.hidden);
            let hides = self.swallow_hides_keys;
            let d = self.key_down(vk, env);
            if let Some(state) = self.down.get_mut(&vk) {
                state.hidden = hides && unseen && d.swallow;
            }
            d
        } else {
            self.key_up(vk, env)
        }
    }

    fn key_down(&mut self, vk: u16, env: Env) -> Decision {
        let repeat = self.held(vk);
        self.down.insert(vk, KeyState { last_real_ms: env.now_ms, polluted_ms: None, hidden: false });
        if vk == VK_WIN_ANY && !repeat {
            self.win_engaged = false;
        }
        let mut d = Decision::default();
        if env.suspended {
            return d;
        }
        if !is_modifier(vk) {
            if env.watch_keys {
                d.messages.push(Message::Typed);
            }
            // Ctrl+V by hand right after Spechy pasted (links after a dictation): once
            // per paste. Never swallowed, the app gets its Ctrl+V.
            let ctrl_only = self.held(VK_CTRL_ANY) && !self.held(VK_ALT_ANY) && !self.held(VK_WIN_ANY);
            if vk == b'V' as u16
                && !repeat
                && ctrl_only
                && env.delivered_ms != 0
                && self.user_paste_for != env.delivered_ms
                && env.now_ms.saturating_sub(env.delivered_ms) <= PASTE_HINT_WINDOW_MS
            {
                self.user_paste_for = env.delivered_ms;
                d.messages.push(Message::UserPaste);
            }
        }
        let chords = self.chords.clone();

        // Paste last dictation: once per press, the main key never reaches the app.
        if chords.paste_last.contains(&vk) {
            if self.paste_latch && !is_modifier(vk) {
                d.swallow = true;
                return d;
            }
            if self.all_held(&chords.paste_last) {
                if !self.paste_latch {
                    self.paste_latch = true;
                    self.bump();
                    d.messages.push(Message::PasteLast);
                    self.engage(vk, &mut d);
                }
                d.swallow = !is_modifier(vk);
                return d;
            }
        }

        // Escape cancels a running dictation and is swallowed while one runs.
        if vk == VK_ESCAPE_KEY && (self.escape_latch || (env.active && !self.any_modifier_held())) {
            if !self.escape_latch {
                self.escape_latch = true;
                d.messages.push(Message::Escape);
            }
            d.swallow = true;
            return d;
        }

        // Hands-free. Its main key is swallowed so Win+Space cannot switch the
        // keyboard layout.
        if chords.hands_free.contains(&vk) {
            if self.hands_free_latch && !is_modifier(vk) {
                d.swallow = true;
                return d;
            }
            if self.all_held(&chords.hands_free) {
                if !self.hands_free_latch {
                    self.hands_free_latch = true;
                    self.suppress_ptt = true;
                    self.bump();
                    // This press already submitted the running hands-free
                    // dictation through the push-to-talk chord: no second toggle.
                    if !self.submit_latch {
                        if self.hold == Some(Hold::Ptt) {
                            self.hold = None;
                            d.messages.push(Message::PttAbsorbed);
                        }
                        d.messages.push(Message::HandsFree);
                    }
                    self.engage(vk, &mut d);
                }
                d.swallow = !is_modifier(vk);
                return d;
            }
        }

        // Command, prompt and scratchpad: held like push-to-talk, longer chords. A
        // push-to-talk press that grows into one of them is taken over (`PttAbsorbed`).
        for kind in [Hold::Command, Hold::Prompt, Hold::Scratchpad] {
            let chord = kind.chord(&chords);
            if !chord.contains(&vk) {
                continue;
            }
            if self.hold == Some(kind) {
                d.swallow = !is_modifier(vk);
                return d;
            }
            if self.all_held(chord) && !self.submit_latch && !self.hands_free_latch {
                match self.hold {
                    Some(Hold::Ptt) => d.messages.push(Message::PttAbsorbed),
                    Some(other) => d.messages.push(other.up_message()),
                    None => {}
                }
                self.hold = Some(kind);
                self.suppress_ptt = true;
                self.bump();
                d.messages.extend(kind.down_message());
                self.engage(vk, &mut d);
                d.swallow = !is_modifier(vk);
                return d;
            }
        }

        // Push-to-talk. Never swallowed: other apps keep seeing the modifiers.
        if chords.ptt.contains(&vk) && self.all_held(&chords.ptt) {
            if env.hands_free_running && !self.hands_free_latch && !self.submit_latch && self.hold.is_none() {
                // A running hands-free dictation ends on this chord alone, at once.
                self.submit_latch = true;
                self.suppress_ptt = true;
                self.bump();
                d.messages.push(Message::PttSubmit);
                self.engage(vk, &mut d);
                return d;
            }
            if self.hold.is_none() && !self.suppress_ptt && !self.hands_free_latch && !self.submit_latch {
                self.hold = Some(Hold::Ptt);
                d.messages.push(Message::PttPending(self.ptt_generation));
                self.engage(vk, &mut d);
                return d;
            }
            if self.hold.is_some() || self.submit_latch || self.hands_free_latch {
                // Win pressed again inside a running chord: still ours.
                self.engage(vk, &mut d);
            }
            return d;
        }

        // Any other key during a pending push-to-talk means a Windows shortcut
        // such as Ctrl+Win+D: the pending start is dropped.
        if self.hold == Some(Hold::Ptt) && !repeat {
            self.bump();
        }
        d
    }

    fn key_up(&mut self, vk: u16, env: Env) -> Decision {
        let _ = env;
        self.down.remove(&vk);
        let mut d = Decision::default();
        let chords = self.chords.clone();

        // The Win key-up always reaches Windows; it is only masked when this
        // Win press drove one of our chords.
        if vk == VK_WIN_ANY {
            d.mask = self.win_engaged;
            self.win_engaged = false;
        }

        // Releases are handled even while suspended, so nothing hangs.
        if self.paste_latch {
            if chords.paste_last.contains(&vk) && !is_modifier(vk) {
                self.paste_latch = false;
                d.swallow = true;
            } else if !self.any_held(&chords.paste_last) {
                self.paste_latch = false;
            }
        }
        if vk == VK_ESCAPE_KEY && self.escape_latch {
            self.escape_latch = false;
            d.swallow = true;
        }
        if self.hands_free_latch {
            if chords.hands_free.contains(&vk) && !is_modifier(vk) {
                self.hands_free_latch = false;
                d.swallow = true;
            } else if !self.any_held(&chords.hands_free) {
                self.hands_free_latch = false;
            }
        }
        if let Some(kind) = self.hold {
            if kind.chord(&chords).contains(&vk) {
                self.hold = None;
                if kind == Hold::Ptt {
                    self.bump();
                } else if !is_modifier(vk) {
                    d.swallow = true;
                }
                d.messages.push(kind.up_message());
            }
        }
        if !self.any_held(&chords.ptt) {
            self.suppress_ptt = false;
            self.submit_latch = false;
        }
        d
    }

    /// Compare the tracked keys with the system key state and release every key
    /// the system says is up although no key-up arrived.
    ///
    /// A hidden key (swallowed, the X of Ctrl+Win+X) is never judged by the system
    /// state: it reads "up" while held, the chord ended and X's next autorepeat
    /// started it again. Its key-up always reaches the hook; should even that be
    /// lost, the chord still ends through its other keys, and the hidden key goes
    /// once no other key is held and it stayed silent for `HIDDEN_SILENCE_MS`.
    fn reconcile(&mut self, is_down: impl Fn(u16) -> bool, env: Env) -> Decision {
        let stale: Vec<u16> = self
            .down
            .iter()
            .filter(|(vk, state)| {
                let polluted = state.polluted_ms.is_some_and(|at| env.now_ms.saturating_sub(at) < POLLUTION_MS);
                !state.hidden
                    && !polluted
                    && env.now_ms.saturating_sub(state.last_real_ms) >= RECONCILE_GRACE_MS
                    && !is_down(**vk)
            })
            .map(|(vk, _)| *vk)
            .collect();
        let mut merged = Decision::default();
        for vk in stale {
            let d = self.key_up(vk, env);
            merged.messages.extend(d.messages);
        }
        if self.down.values().all(|state| state.hidden) {
            let orphans: Vec<u16> = self
                .down
                .iter()
                .filter(|(_, state)| env.now_ms.saturating_sub(state.last_real_ms) >= HIDDEN_SILENCE_MS)
                .map(|(vk, _)| *vk)
                .collect();
            for vk in orphans {
                let d = self.key_up(vk, env);
                merged.messages.extend(d.messages);
            }
        }
        // Nothing to swallow and no Win press to mask: these keys are long up.
        merged
    }

    fn publish(&self) {
        PTT_GENERATION.store(self.ptt_generation, Ordering::SeqCst);
        PTT_HELD.store(self.hold == Some(Hold::Ptt), Ordering::SeqCst);
        HOLD.store(self.hold.map(Hold::code).unwrap_or(0), Ordering::SeqCst);
    }
}

fn current_env() -> Env {
    let now = now_ms();
    Env {
        now_ms: now,
        active: ACTIVE.load(Ordering::SeqCst),
        hands_free_running: HANDS_FREE_RUNNING.load(Ordering::SeqCst),
        suspended: suspended_at(now),
        watch_keys: WATCH_KEYS.load(Ordering::Relaxed),
        delivered_ms: DELIVERED_MS.load(Ordering::Relaxed),
    }
}

// ------------------------------------------------------------------ worker channel

static SENDER: OnceLock<Mutex<Option<mpsc::Sender<Message>>>> = OnceLock::new();

thread_local! {
    /// The hook thread's own clone of the sender: sending never takes a lock.
    static LOCAL_SENDER: std::cell::RefCell<Option<mpsc::Sender<Message>>> = const { std::cell::RefCell::new(None) };
}

fn dispatch(messages: Vec<Message>) {
    if messages.is_empty() {
        return;
    }
    LOCAL_SENDER.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        if slot.is_none() {
            // Only happens once per thread, before the first key event.
            if let Some(shared) = SENDER.get().and_then(|m| m.try_lock().ok()) {
                *slot = shared.clone();
            }
        }
        if let Some(sender) = slot.as_ref() {
            for message in messages {
                let _ = sender.send(message);
            }
        }
    });
}

// ------------------------------------------------------------------ the hook

#[cfg(windows)]
thread_local! {
    static ENGINE: std::cell::RefCell<Engine> =
        std::cell::RefCell::new(Engine { swallow_hides_keys: true, ..Engine::default() });
}

/// Run `f` on the hook thread's engine with fresh chords. Returns `None` when the
/// engine is busy (a re-entrant call from our own SendInput); the event then
/// simply passes through.
#[cfg(windows)]
fn with_engine(f: impl FnOnce(&mut Engine) -> Decision) -> Option<Decision> {
    ENGINE.with(|cell| {
        let mut engine = cell.try_borrow_mut().ok()?;
        let version = CONFIG_VERSION.load(Ordering::SeqCst);
        if engine.config_version != version {
            if let Ok(chords) = config_cell().try_read() {
                engine.chords = chords.clone();
                engine.config_version = version;
            }
        }
        let decision = f(&mut engine);
        engine.publish();
        Some(decision)
    })
}

#[cfg(windows)]
unsafe extern "system" fn keyboard_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, LLKHF_INJECTED, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    if code >= 0 {
        let message = wparam.0 as u32;
        let is_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
        let is_up = message == WM_KEYUP || message == WM_SYSKEYUP;
        if is_down || is_up {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let ours = (info.flags.0 & LLKHF_INJECTED.0) != 0 && info.dwExtraInfo == INJECT_TAG;
            let vk = canonical(info.vkCode);
            let env = current_env();
            if let Some(decision) = with_engine(|engine| engine.on_key(vk, is_down, ours, env)) {
                // The engine borrow is released here: SendInput may re-enter
                // this callback for the mask key, which then passes untouched.
                if decision.mask {
                    inject_mask_key();
                }
                dispatch(decision.messages);
                if decision.swallow {
                    return LRESULT(1);
                }
            }
        }
    }

    CallNextHookEx(None, code, wparam, lparam)
}

/// Press and release the unassigned key 0xE8 so Windows does not treat the
/// Win key release as a bare tap that opens the Start menu.
#[cfg(windows)]
fn inject_mask_key() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
    };
    let make = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(VK_MASK), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: INJECT_TAG },
        },
    };
    let inputs = [make(Default::default()), make(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(windows)]
fn system_key_down(vk: u16) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    let down = |code: i32| unsafe { (GetAsyncKeyState(code) as u16 & 0x8000) != 0 };
    match vk {
        VK_CTRL_ANY => down(0xA2) || down(0xA3),
        VK_SHIFT_ANY => down(0xA0) || down(0xA1),
        VK_ALT_ANY => down(0xA4) || down(0xA5),
        VK_WIN_ANY => down(0x5B) || down(0x5C),
        other => down(other as i32),
    }
}

// ------------------------------------------------------------------ worker

/// Worker thread: owns the user callback. Everything slow happens here.
fn spawn_worker(on_event: impl Fn(HotkeyEvent) + Send + 'static) {
    use std::thread;
    use std::time::Duration;

    let (sender, receiver) = mpsc::channel::<Message>();
    let _ = SENDER.set(Mutex::new(Some(sender)));

    thread::spawn(move || {
        for message in receiver {
            // Typing is reported only while a field watch runs; not worth a log line each.
            if message != Message::Typed {
                log::info!("hotkey: {message:?}");
            }
            match message {
                Message::Typed => on_event(HotkeyEvent::Typed),
                Message::UserPaste => on_event(HotkeyEvent::UserPaste),
                Message::PasteLast => on_event(HotkeyEvent::PasteLast),
                Message::PttSubmit => on_event(HotkeyEvent::PttDown),
                Message::PttPending(generation) => {
                    thread::sleep(Duration::from_millis(PTT_GRACE_MS));
                    if PTT_GENERATION.load(Ordering::SeqCst) == generation && PTT_HELD.load(Ordering::SeqCst) {
                        PTT_EMITTED.store(true, Ordering::SeqCst);
                        on_event(HotkeyEvent::PttDown);
                    }
                }
                Message::PttReleased => {
                    if PTT_EMITTED.swap(false, Ordering::SeqCst) {
                        on_event(HotkeyEvent::PttUp);
                    }
                }
                Message::PttAbsorbed => {
                    // The dictation continues under the longer chord.
                    PTT_EMITTED.store(false, Ordering::SeqCst);
                }
                Message::HandsFree => on_event(HotkeyEvent::HandsFreeToggle),
                Message::CommandDown => on_event(HotkeyEvent::CommandDown),
                Message::CommandUp => on_event(HotkeyEvent::CommandUp),
                Message::PromptDown => on_event(HotkeyEvent::PromptDown),
                Message::PromptUp => on_event(HotkeyEvent::PromptUp),
                Message::ScratchpadDown => on_event(HotkeyEvent::ScratchpadDown),
                Message::ScratchpadUp => on_event(HotkeyEvent::ScratchpadUp),
                Message::Escape => on_event(HotkeyEvent::Escape),
            }
        }
    });
}

// ------------------------------------------------------------------ start

#[cfg(windows)]
pub fn start(
    config: HotkeyConfig,
    on_event: impl Fn(HotkeyEvent) + Send + 'static,
) -> Result<(), String> {
    use std::thread;
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, SetTimer, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, MSG, WH_KEYBOARD_LL, WM_TIMER,
    };

    apply_config(&config);
    if STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }

    spawn_worker(on_event);

    let (ready_tx, ready_rx) = mpsc::channel();
    thread::spawn(move || unsafe {
        // Windows skips a low-level hook whose owning thread does not answer
        // inside LowLevelHooksTimeout, so this thread must always get the CPU.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);

        // Take the sender clone now so the hook callback never has to.
        LOCAL_SENDER.with(|cell| {
            if let (Ok(mut slot), Some(shared)) = (cell.try_borrow_mut(), SENDER.get()) {
                if let Ok(shared) = shared.lock() {
                    *slot = shared.clone();
                }
            }
        });

        let module = GetModuleHandleW(None).unwrap_or_default();
        let instance = HINSTANCE(module.0);

        let mut hook = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), instance, 0) {
            Ok(hook) => {
                let _ = ready_tx.send(Ok(()));
                hook
            }
            Err(error) => {
                let _ = ready_tx.send(Err(error.to_string()));
                return;
            }
        };

        let _ = SetTimer(None, 1, TICK_MS, None);
        let mut ticks: u32 = 0;
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if message.message == WM_TIMER {
                ticks = ticks.wrapping_add(1);
                // Missed key-ups (secure desktop, a hook gap) would leave a chord
                // "held" forever; the system key state settles that.
                let env = current_env();
                if let Some(decision) = with_engine(|engine| engine.reconcile(system_key_down, env)) {
                    dispatch(decision.messages);
                }
                // Windows drops a timed-out hook silently, and an Explorer restart
                // can take it down too. Re-installing heals both. Fresh hook first:
                // the other order leaves a moment with no hook at all.
                if ticks.is_multiple_of(REINSTALL_TICKS) {
                    if let Ok(fresh) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), instance, 0) {
                        let _ = UnhookWindowsHookEx(hook);
                        hook = fresh;
                    }
                }
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        let _ = UnhookWindowsHookEx(hook);
    });

    match ready_rx.recv() {
        Ok(result) => result.map_err(|error| format!("Could not start the hotkey hook: {error}")),
        Err(error) => Err(format!("Could not start the hotkey hook: {error}")),
    }
}

// ------------------------------------------------------------------ Linux (evdev)
//
// Wayland gives no app a global key hook, so Spechy reads the keyboards'
// /dev/input/event* nodes directly (needs the `input` group). One reader thread
// per keyboard feeds the same Engine; a scanner thread picks up hot-plugged
// keyboards and reconciles the held keys with the kernel's key state (EVIOCGKEY),
// so a missed key-up cannot leave a chord stuck. Keys cannot be swallowed here:
// the compositor sees every chord, so it must not bind Spechy's chords itself.

#[cfg(target_os = "linux")]
mod evdev {
    use std::collections::{BTreeMap, BTreeSet};
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};

    pub const EV_KEY: u16 = 1;
    const KEY_MAX: usize = 0x2ff;

    extern "C" {
        fn ioctl(fd: i32, request: u64, ...) -> i32;
    }

    /// _IOC(_IOC_READ, 'E', nr, len)
    fn eviocg(nr: u64, len: usize) -> u64 {
        (2u64 << 30) | ((len as u64) << 16) | ((b'E' as u64) << 8) | nr
    }

    /// Open keyboards by path; the reader threads hold their own handle.
    pub fn open_devices() -> &'static Mutex<BTreeMap<PathBuf, File>> {
        static DEVICES: OnceLock<Mutex<BTreeMap<PathBuf, File>>> = OnceLock::new();
        DEVICES.get_or_init(|| Mutex::new(BTreeMap::new()))
    }

    /// A device counts as keyboard when it reports the letter keys and Space.
    pub fn is_keyboard(file: &File) -> bool {
        let mut bits = [0u8; KEY_MAX / 8 + 1];
        // EVIOCGBIT(EV_KEY, len) = nr 0x20 + EV_KEY
        let rc = unsafe { ioctl(file.as_raw_fd(), eviocg(0x20 + EV_KEY as u64, bits.len()), bits.as_mut_ptr()) };
        if rc < 0 {
            return false;
        }
        let has = |code: usize| bits[code / 8] & (1 << (code % 8)) != 0;
        [30usize, 44, 57, 29].iter().all(|c| has(*c)) // A, Z, Space, Left Ctrl
    }

    /// Linux key codes currently held on any open keyboard, by the kernel's own state.
    pub fn held_codes() -> Option<BTreeSet<u16>> {
        let devices = open_devices().lock().ok()?;
        let mut held = BTreeSet::new();
        for file in devices.values() {
            let mut bits = [0u8; KEY_MAX / 8 + 1];
            // EVIOCGKEY(len) = nr 0x18
            let rc = unsafe { ioctl(file.as_raw_fd(), eviocg(0x18, bits.len()), bits.as_mut_ptr()) };
            if rc < 0 {
                continue;
            }
            for (i, byte) in bits.iter().enumerate() {
                for bit in 0..8 {
                    if byte & (1 << bit) != 0 {
                        held.insert((i * 8 + bit) as u16);
                    }
                }
            }
        }
        Some(held)
    }

    /// Blocks on one device and calls `on_key(code, value)` per key event
    /// (value 0 up, 1 down, 2 repeat). Returns when the device goes away.
    pub fn read_loop(mut file: File, on_key: impl Fn(u16, i32)) {
        // struct input_event on 64-bit: timeval (16) + type u16 + code u16 + value i32
        let mut buffer = [0u8; 24 * 64];
        loop {
            let n = match file.read(&mut buffer) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            for event in buffer[..n].chunks_exact(24) {
                let kind = u16::from_ne_bytes([event[16], event[17]]);
                if kind != EV_KEY {
                    continue;
                }
                let code = u16::from_ne_bytes([event[18], event[19]]);
                let value = i32::from_ne_bytes([event[20], event[21], event[22], event[23]]);
                on_key(code, value);
            }
        }
    }

    /// German-style layouts swap Y and Z, Windows virtual keys follow the layout.
    pub fn qwertz() -> bool {
        static QWERTZ: OnceLock<bool> = OnceLock::new();
        *QWERTZ.get_or_init(|| {
            crate::winutil::hypr_json(&["devices", "-j"])
                .and_then(|d| {
                    let keyboards = d.get("keyboards")?.as_array()?.clone();
                    keyboards.iter().find_map(|k| {
                        let layout = k.get("layout")?.as_str()?.to_lowercase();
                        Some(["de", "at", "ch", "cz", "hu", "sk", "si", "hr"].iter().any(|l| layout.starts_with(l)))
                    })
                })
                .unwrap_or(false)
        })
    }

    /// Linux key code -> Windows virtual key (left/right variants kept, `canonical` folds them).
    /// Keys without a counterpart get a private code so they still count as "another key".
    pub fn to_vk(code: u16) -> u32 {
        const LETTERS: [(u16, u8); 26] = [
            (16, b'Q'), (17, b'W'), (18, b'E'), (19, b'R'), (20, b'T'), (21, b'Y'), (22, b'U'), (23, b'I'),
            (24, b'O'), (25, b'P'), (30, b'A'), (31, b'S'), (32, b'D'), (33, b'F'), (34, b'G'), (35, b'H'),
            (36, b'J'), (37, b'K'), (38, b'L'), (44, b'Z'), (45, b'X'), (46, b'C'), (47, b'V'), (48, b'B'),
            (49, b'N'), (50, b'M'),
        ];
        if let Some((_, letter)) = LETTERS.iter().find(|(c, _)| *c == code) {
            let letter = match (*letter, qwertz()) {
                (b'Y', true) => b'Z',
                (b'Z', true) => b'Y',
                (l, _) => l,
            };
            return letter as u32;
        }
        match code {
            1 => 0x1B,
            2..=10 => 0x31 + (code as u32 - 2), // 1..9
            11 => 0x30,
            14 => 0x08,
            15 => 0x09,
            28 | 96 => 0x0D,
            29 => 0xA2,
            97 => 0xA3,
            42 => 0xA0,
            54 => 0xA1,
            56 => 0xA4,
            100 => 0xA5,
            125 => 0x5B,
            126 => 0x5C,
            57 => 0x20,
            58 => 0x14,
            59..=68 => 0x70 + (code as u32 - 59), // F1..F10
            87 => 0x7A,
            88 => 0x7B,
            other => 0x1000 + other as u32,
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_engine() -> &'static Mutex<Engine> {
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| Mutex::new(Engine::default()))
}

#[cfg(target_os = "linux")]
fn linux_feed(f: impl FnOnce(&mut Engine) -> Decision) {
    let decision = {
        let Ok(mut engine) = linux_engine().lock() else { return };
        let version = CONFIG_VERSION.load(Ordering::SeqCst);
        if engine.config_version != version {
            if let Ok(chords) = config_cell().read() {
                engine.chords = chords.clone();
                engine.config_version = version;
            }
        }
        let decision = f(&mut engine);
        engine.publish();
        decision
    };
    dispatch(decision.messages);
}

#[cfg(target_os = "linux")]
fn linux_scan() -> usize {
    use std::fs::File;
    let Ok(entries) = std::fs::read_dir("/dev/input") else { return 0 };
    let mut denied = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("event")) {
            continue;
        }
        if evdev::open_devices().lock().map(|d| d.contains_key(&path)).unwrap_or(true) {
            continue;
        }
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    denied += 1;
                }
                continue;
            }
        };
        if !evdev::is_keyboard(&file) {
            continue;
        }
        let Ok(reader) = file.try_clone() else { continue };
        if let Ok(mut devices) = evdev::open_devices().lock() {
            devices.insert(path.clone(), file);
        }
        log::info!("hotkey: listening on {}", path.display());
        std::thread::spawn(move || {
            evdev::read_loop(reader, |code, value| {
                let vk = canonical(evdev::to_vk(code));
                let env = current_env();
                linux_feed(|engine| engine.on_key(vk, value != 0, false, env));
            });
            log::info!("hotkey: {} went away", path.display());
            if let Ok(mut devices) = evdev::open_devices().lock() {
                devices.remove(&path);
            }
        });
    }
    denied
}

#[cfg(target_os = "linux")]
pub fn start(
    config: HotkeyConfig,
    on_event: impl Fn(HotkeyEvent) + Send + 'static,
) -> Result<(), String> {
    use std::time::Duration;

    apply_config(&config);
    if STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    spawn_worker(on_event);

    let denied = linux_scan();
    let found = evdev::open_devices().lock().map(|d| d.len()).unwrap_or(0);

    std::thread::spawn(|| {
        let mut ticks: u32 = 0;
        loop {
            std::thread::sleep(Duration::from_millis(TICK_MS as u64));
            ticks = ticks.wrapping_add(1);
            if let Some(held) = evdev::held_codes() {
                let held_vks: std::collections::BTreeSet<u16> =
                    held.iter().map(|c| canonical(evdev::to_vk(*c))).collect();
                let env = current_env();
                linux_feed(|engine| engine.reconcile(|vk| held_vks.contains(&vk), env));
            }
            // Keyboards plugged in or reconnected later (Bluetooth, KVM switch).
            if ticks.is_multiple_of(8) {
                linux_scan();
            }
        }
    });

    if found == 0 {
        return Err(if denied > 0 {
            "Spechy cannot read the keyboard. Add yourself to the input group (sudo usermod -aG input $USER) and log in again.".to_string()
        } else {
            "No keyboard found for the global shortcuts.".to_string()
        });
    }
    Ok(())
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    const CTRL: u16 = VK_CTRL_ANY;
    const WIN: u16 = VK_WIN_ANY;
    const SHIFT: u16 = VK_SHIFT_ANY;
    const ALT: u16 = VK_ALT_ANY;
    const SPACE: u16 = 0x20;
    const ESC: u16 = VK_ESCAPE_KEY;
    const Z: u16 = b'Z' as u16;
    const D: u16 = b'D' as u16;
    const X: u16 = b'X' as u16;

    /// The default chords from `model::Hotkeys`.
    fn engine() -> Engine {
        Engine::new(Chords::from_config(&HotkeyConfig::from_settings(&crate::model::Hotkeys::default())))
    }

    /// Drives an engine with a clock that moves 20 ms per event.
    struct Rig {
        engine: Engine,
        env: Env,
        messages: Vec<Message>,
        masks: usize,
        /// What GetAsyncKeyState knows: only the events the hook let through.
        system: std::collections::BTreeSet<u16>,
    }

    impl Rig {
        fn new() -> Self {
            Rig {
                engine: engine(),
                env: Env { now_ms: 1000, ..Env::default() },
                messages: Vec::new(),
                masks: 0,
                system: Default::default(),
            }
        }
        fn event(&mut self, vk: u16, down: bool, ours: bool) -> Decision {
            self.env.now_ms += 20;
            let d = self.engine.on_key(vk, down, ours, self.env);
            self.messages.extend(d.messages.iter().copied());
            if d.mask {
                self.masks += 1;
            }
            if !d.swallow {
                if down {
                    self.system.insert(vk);
                } else {
                    self.system.remove(&vk);
                }
            }
            d
        }
        /// Let `ms` pass with the hook thread's timer reconciling against `system`.
        fn wait(&mut self, ms: u64) {
            let end = self.env.now_ms + ms;
            while self.env.now_ms < end {
                self.env.now_ms = (self.env.now_ms + TICK_MS as u64).min(end);
                let system = self.system.clone();
                let d = self.engine.reconcile(|vk| system.contains(&vk), self.env);
                self.messages.extend(d.messages);
            }
        }
        /// A key-up that never reached the hook (secure desktop, a hook gap).
        fn lost_up(&mut self, vk: u16) {
            self.system.remove(&vk);
        }
        fn down(&mut self, vk: u16) -> Decision {
            self.event(vk, true, false)
        }
        fn up(&mut self, vk: u16) -> Decision {
            self.event(vk, false, false)
        }
        fn take(&mut self) -> Vec<Message> {
            std::mem::take(&mut self.messages)
        }
        fn names(&mut self) -> Vec<&'static str> {
            self.take()
                .into_iter()
                .map(|m| match m {
                    Message::PasteLast => "paste",
                    Message::PttSubmit => "submit",
                    Message::PttPending(_) => "ptt",
                    Message::PttReleased => "ptt-up",
                    Message::PttAbsorbed => "absorbed",
                    Message::HandsFree => "hands-free",
                    Message::CommandDown => "command",
                    Message::CommandUp => "command-up",
                    Message::PromptDown => "prompt",
                    Message::PromptUp => "prompt-up",
                    Message::ScratchpadDown => "scratchpad",
                    Message::ScratchpadUp => "scratchpad-up",
                    Message::Escape => "escape",
                    Message::Typed => "typed",
                    Message::UserPaste => "user-paste",
                })
                .collect()
        }
    }

    const V: u16 = b'V' as u16;

    /// Ctrl+V by the user at `after_ms` past Spechy's paste.
    fn user_ctrl_v(rig: &mut Rig, after_ms: u64) -> Vec<&'static str> {
        rig.env.now_ms = rig.env.delivered_ms + after_ms - 40; // two events of 20 ms
        rig.down(CTRL);
        let d = rig.down(V);
        assert!(!d.swallow, "the app always gets its Ctrl+V");
        rig.up(V);
        rig.up(CTRL);
        rig.names()
    }

    #[test]
    fn a_manual_ctrl_v_right_after_a_paste_is_reported_once() {
        let mut rig = Rig::new();
        rig.env.delivered_ms = 5000;
        assert_eq!(user_ctrl_v(&mut rig, 1900), ["user-paste"], "1.9 s after the paste");
        assert!(user_ctrl_v(&mut rig, 1950).is_empty(), "a second time for the same dictation");
        // The next dictation may report again, but not after the window.
        rig.env.delivered_ms = 20_000;
        assert!(user_ctrl_v(&mut rig, 2500).is_empty(), "2.5 s is too late");
        rig.env.delivered_ms = 40_000;
        assert_eq!(user_ctrl_v(&mut rig, 300), ["user-paste"]);
        // No paste marked: nothing.
        rig.env.delivered_ms = 0;
        rig.env.now_ms = 60_000;
        rig.down(CTRL);
        rig.down(V);
        rig.up(V);
        rig.up(CTRL);
        assert!(rig.names().is_empty());
    }

    #[test]
    fn spechys_own_ctrl_v_is_never_reported() {
        let mut rig = Rig::new();
        rig.env.delivered_ms = 5000;
        rig.env.now_ms = 5100;
        rig.event(CTRL, true, true);
        rig.event(V, true, true);
        rig.event(V, false, true);
        rig.event(CTRL, false, true);
        assert!(rig.names().is_empty());
        // Ctrl+Alt+V and a plain V are no manual paste either.
        rig.down(CTRL);
        rig.down(ALT);
        rig.down(V);
        rig.up(V);
        rig.up(ALT);
        rig.up(CTRL);
        rig.down(V);
        rig.up(V);
        assert!(rig.names().is_empty());
    }

    #[test]
    fn typing_is_reported_only_while_a_field_is_watched() {
        let mut rig = Rig::new();
        rig.down(D);
        rig.up(D);
        assert!(rig.names().is_empty());
        rig.env.watch_keys = true;
        rig.down(SHIFT);
        rig.down(D);
        rig.up(D);
        rig.up(SHIFT);
        assert_eq!(rig.names(), ["typed"], "modifiers alone are no typing");
        rig.event(D, true, true);
        assert!(rig.names().is_empty(), "own keys are no typing");
    }

    #[test]
    fn win_alone_is_never_touched() {
        let mut rig = Rig::new();
        let down = rig.down(WIN);
        let up = rig.up(WIN);
        assert_eq!(down, Decision::default());
        assert_eq!(up, Decision::default());
        assert!(rig.take().is_empty());
    }

    #[test]
    fn win_alone_stays_free_while_a_dictation_runs_or_hangs() {
        // Hands-free recording, or a dictation stuck in any phase: the Start
        // menu must still open on a bare Win tap (the old guard hung on ACTIVE).
        let mut rig = Rig::new();
        rig.env.active = true;
        rig.env.hands_free_running = true;
        for _ in 0..3 {
            assert_eq!(rig.down(WIN), Decision::default());
            assert_eq!(rig.up(WIN), Decision::default());
        }
        assert!(rig.take().is_empty());
        assert_eq!(rig.masks, 0);
    }

    #[test]
    fn ctrl_win_hold_then_release_win_first() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        let win_down = rig.down(WIN);
        assert!(!win_down.swallow);
        assert!(win_down.mask, "the mask must go out while Win is down, not only on its release");
        assert_eq!(rig.names(), vec!["ptt"]);
        assert!(rig.engine.hold == Some(Hold::Ptt));
        let win_up = rig.up(WIN);
        assert!(win_up.mask, "the Win release after Ctrl+Win must be masked");
        assert!(!win_up.swallow, "the Win key-up is never swallowed");
        assert_eq!(rig.names(), vec!["ptt-up"]);
        rig.up(CTRL);
        assert!(rig.take().is_empty());
    }

    #[test]
    fn ctrl_win_hold_then_release_ctrl_first_still_masks_win() {
        // Bug: Ctrl released first, then Win: the old guard saw no latch any
        // more and the Start menu opened, the text landed in its search box.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.up(CTRL);
        assert_eq!(rig.names(), vec!["ptt", "ptt-up"]);
        let win_up = rig.up(WIN);
        assert!(win_up.mask);
        assert!(!win_up.swallow);
    }

    #[test]
    fn win_first_then_ctrl_masks_at_once_and_on_release() {
        let mut rig = Rig::new();
        rig.down(WIN);
        let ctrl = rig.down(CTRL);
        assert!(ctrl.mask, "Win is already down, the mask can go out immediately");
        assert_eq!(rig.names(), vec!["ptt"]);
        rig.up(CTRL);
        assert!(rig.up(WIN).mask);
    }

    #[test]
    fn a_plain_win_press_after_a_chord_is_free_again() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.up(WIN);
        rig.up(CTRL);
        rig.take();
        assert!(!rig.down(WIN).mask);
        assert!(!rig.up(WIN).mask);
        assert!(rig.take().is_empty());
    }

    #[test]
    fn autorepeat_does_not_restart_the_chord() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        for _ in 0..10 {
            rig.down(WIN);
        }
        assert_eq!(rig.names(), vec!["ptt"]);
    }

    #[test]
    fn our_own_injected_keys_never_end_or_start_a_chord() {
        // copy_selection and paste release the modifiers with synthetic key-ups
        // while the user still holds the chord; the old hook fired CommandUp.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.down(SHIFT);
        assert_eq!(rig.names(), vec!["ptt", "absorbed", "command"]);
        for vk in [CTRL, SHIFT, WIN] {
            let d = rig.event(vk, false, true);
            assert_eq!(d, Decision::default());
        }
        // Synthetic Ctrl+C.
        rig.event(CTRL, true, true);
        rig.event(b'C' as u16, true, true);
        rig.event(b'C' as u16, false, true);
        rig.event(CTRL, false, true);
        assert!(rig.take().is_empty());
        assert_eq!(rig.engine.hold, Some(Hold::Command));
        // The real release ends it.
        rig.up(SHIFT);
        assert_eq!(rig.names(), vec!["command-up"]);
    }

    #[test]
    fn the_mask_key_itself_is_ignored() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.take();
        assert_eq!(rig.event(VK_MASK, true, true), Decision::default());
        assert_eq!(rig.event(VK_MASK, false, true), Decision::default());
        assert_eq!(rig.engine.hold, Some(Hold::Ptt));
    }

    #[test]
    fn hands_free_starts_and_swallows_space() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        let space = rig.down(SPACE);
        assert!(space.swallow, "Win+Space must not switch the keyboard layout");
        assert!(space.mask);
        assert_eq!(rig.names(), vec!["ptt", "absorbed", "hands-free"]);
        assert!(rig.down(SPACE).swallow, "autorepeat stays swallowed");
        assert!(rig.up(SPACE).swallow);
        rig.up(CTRL);
        assert!(rig.up(WIN).mask);
        assert!(rig.take().is_empty(), "releasing a hands-free chord sends nothing");
    }

    #[test]
    fn during_hands_free_win_alone_opens_the_start_menu() {
        let mut rig = Rig::new();
        rig.env.active = true;
        rig.env.hands_free_running = true;
        let down = rig.down(WIN);
        let up = rig.up(WIN);
        assert!(!down.mask && !down.swallow && !up.mask && !up.swallow);
        assert!(rig.take().is_empty());
    }

    #[test]
    fn during_hands_free_ctrl_win_submits_once() {
        let mut rig = Rig::new();
        rig.env.active = true;
        rig.env.hands_free_running = true;
        rig.down(CTRL);
        rig.down(WIN);
        assert_eq!(rig.names(), vec!["submit"]);
        // Space in the same press must not start a new hands-free dictation.
        assert!(rig.down(SPACE).swallow);
        assert!(rig.take().is_empty());
        rig.up(SPACE);
        assert!(rig.up(WIN).mask);
        rig.up(CTRL);
        assert!(rig.take().is_empty());
    }

    #[test]
    fn during_hands_free_ctrl_win_submit_masks_in_both_release_orders() {
        for ctrl_first in [true, false] {
            let mut rig = Rig::new();
            rig.env.active = true;
            rig.env.hands_free_running = true;
            rig.down(CTRL);
            rig.down(WIN);
            assert_eq!(rig.names(), vec!["submit"]);
            if ctrl_first {
                assert!(!rig.up(CTRL).mask);
                let win_up = rig.up(WIN);
                assert!(win_up.mask && !win_up.swallow, "ctrl first: Win release must be masked");
            } else {
                let win_up = rig.up(WIN);
                assert!(win_up.mask && !win_up.swallow, "win first: Win release must be masked");
                rig.up(CTRL);
            }
            assert!(rig.take().is_empty());
            // The dictation is over now; a bare Win tap opens the Start menu again.
            rig.env.active = false;
            rig.env.hands_free_running = false;
            assert_eq!(rig.down(WIN), Decision::default());
            assert_eq!(rig.up(WIN), Decision::default());
        }
    }

    #[test]
    fn injected_win_and_ctrl_events_never_touch_a_bare_win_tap() {
        // Paste and copy send tagged Ctrl/Win key-ups and the mask key; with no
        // chord held they must leave no trace, and Win alone stays free.
        let mut rig = Rig::new();
        for vk in [CTRL, WIN, SHIFT, ALT] {
            assert_eq!(rig.event(vk, true, true), Decision::default());
            assert_eq!(rig.event(vk, false, true), Decision::default());
        }
        assert!(rig.engine.down.is_empty());
        assert_eq!(rig.down(WIN), Decision::default());
        assert_eq!(rig.up(WIN), Decision::default());
        assert!(rig.take().is_empty());
        assert_eq!(rig.masks, 0);
    }

    #[test]
    fn win_alone_is_free_after_a_chord_whose_key_ups_were_missed() {
        // Ctrl+Win held, then both key-ups lost (secure desktop). The reconcile
        // clears them; the next bare Win tap must not be masked.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.take();
        let later = Env { now_ms: rig.env.now_ms + 1000, ..rig.env };
        rig.engine.reconcile(|_| false, later);
        rig.env.now_ms = later.now_ms;
        let masks_before = rig.masks;
        assert_eq!(rig.down(WIN), Decision::default());
        assert_eq!(rig.up(WIN), Decision::default());
        assert_eq!(rig.masks, masks_before);
        assert!(rig.take().is_empty());
    }

    #[test]
    fn a_hanging_pipeline_keeps_masking_only_our_chords() {
        // Dictation flags stuck on (pipeline hangs in any phase): chords still
        // mask, bare Win taps still open the Start menu, over and over.
        let mut rig = Rig::new();
        rig.env.active = true;
        rig.env.hands_free_running = false;
        for _ in 0..3 {
            rig.down(CTRL);
            rig.down(WIN);
            rig.up(CTRL);
            assert!(rig.up(WIN).mask);
            assert_eq!(rig.down(WIN), Decision::default());
            assert_eq!(rig.up(WIN), Decision::default());
        }
        assert_eq!(rig.names(), vec!["ptt", "ptt-up", "ptt", "ptt-up", "ptt", "ptt-up"]);
    }

    #[test]
    fn forge_takes_over_a_push_to_talk_press() {
        // Ctrl+Win first, Alt a moment later: the running press becomes a prompt
        // dictation instead of being stopped and restarted.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        let alt = rig.down(ALT);
        assert!(!alt.swallow, "a modifier is never swallowed");
        assert!(alt.mask);
        assert_eq!(rig.names(), vec!["ptt", "absorbed", "prompt"]);
        assert_eq!(rig.engine.hold, Some(Hold::Prompt));
        rig.up(ALT);
        assert_eq!(rig.names(), vec!["prompt-up"]);
        assert!(rig.up(WIN).mask);
        rig.up(CTRL);
        assert!(rig.take().is_empty(), "push-to-talk stays suppressed until the chord is free");
    }

    #[test]
    fn forge_pressed_alt_first() {
        let mut rig = Rig::new();
        rig.down(ALT);
        rig.down(CTRL);
        rig.down(WIN);
        assert_eq!(rig.names(), vec!["prompt"]);
        rig.up(WIN);
        assert_eq!(rig.names(), vec!["prompt-up"]);
    }

    #[test]
    fn scratchpad_takes_over_a_push_to_talk_press() {
        // Ctrl+Win first (push-to-talk may already record), X a moment later: the running
        // press becomes a scratchpad dictation instead of being stopped and restarted.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        let x = rig.down(X);
        assert!(x.swallow, "the letter never reaches the focused app");
        assert!(x.mask, "Win is held: the Start menu stays shut");
        assert_eq!(rig.names(), vec!["ptt", "absorbed", "scratchpad"]);
        assert_eq!(rig.engine.hold, Some(Hold::Scratchpad));
        assert_ne!(Hold::Scratchpad.code(), 0, "the watchdog sees the chord as held");
        for _ in 0..5 {
            assert!(rig.down(X).swallow, "autorepeat stays swallowed");
        }
        assert!(rig.take().is_empty(), "autorepeat starts nothing");
        assert!(rig.up(X).swallow);
        assert_eq!(rig.names(), vec!["scratchpad-up"]);
        assert!(rig.up(WIN).mask);
        rig.up(CTRL);
        assert!(rig.take().is_empty(), "push-to-talk stays suppressed until the chord is free");
    }

    #[test]
    fn scratchpad_inside_the_grace_drops_the_pending_push_to_talk() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        let generation = match rig.take()[..] {
            [Message::PttPending(g)] => g,
            ref other => panic!("unexpected {other:?}"),
        };
        rig.down(X);
        assert_ne!(rig.engine.ptt_generation, generation, "push-to-talk never starts on its own");
        assert_eq!(rig.names(), vec!["absorbed", "scratchpad"]);
    }

    #[test]
    fn scratchpad_ends_once_in_every_release_order() {
        for order in [[CTRL, X, WIN], [WIN, CTRL, X], [X, WIN, CTRL], [X, CTRL, WIN]] {
            let mut rig = Rig::new();
            rig.down(CTRL);
            rig.down(WIN);
            rig.down(X);
            rig.take();
            for vk in order {
                let d = rig.up(vk);
                if vk == WIN {
                    assert!(d.mask && !d.swallow, "{order:?}: the Win release is masked, never swallowed");
                }
            }
            assert_eq!(rig.names(), vec!["scratchpad-up"], "{order:?}");
            assert!(rig.engine.hold.is_none() && rig.engine.down.is_empty());
            // A bare Win tap afterwards opens the Start menu again.
            assert_eq!(rig.down(WIN), Decision::default());
            assert_eq!(rig.up(WIN), Decision::default());
        }
    }

    #[test]
    fn scratchpad_pressed_letter_first() {
        let mut rig = Rig::new();
        assert!(!rig.down(X).swallow, "a lone X is typing");
        rig.down(CTRL);
        rig.down(WIN);
        assert_eq!(rig.names(), vec!["scratchpad"]);
        assert!(rig.down(X).swallow, "from now on the letter is ours");
        rig.up(WIN);
        assert_eq!(rig.names(), vec!["scratchpad-up"]);
    }

    #[test]
    fn during_hands_free_the_scratchpad_chord_only_submits() {
        // Ctrl+Win already ends a running hands-free dictation; the X must not start a
        // second dictation in the same press.
        let mut rig = Rig::new();
        rig.env.active = true;
        rig.env.hands_free_running = true;
        rig.down(CTRL);
        rig.down(WIN);
        rig.down(X);
        assert_eq!(rig.names(), vec!["submit"]);
        rig.up(X);
        rig.up(WIN);
        rig.up(CTRL);
        assert!(rig.take().is_empty());
    }

    /// Remo's keyboard (from the log): the first autorepeat comes 820 ms after the press.
    const REPEAT_DELAY_MS: u64 = 820;

    /// Keeps `key` held through its repeat delay and 30 autorepeats while the timer reconciles.
    fn keep_holding(rig: &mut Rig, key: u16) {
        rig.wait(REPEAT_DELAY_MS);
        for _ in 0..30 {
            assert!(rig.down(key).swallow, "an autorepeat never reaches the focused app");
            rig.wait(13); // with the 20 ms of the event: one repeat every 33 ms
        }
    }

    /// What one held Ctrl+Win+X sent, phase by phase.
    struct HeldChord {
        pressed: Vec<&'static str>,
        held: Vec<&'static str>,
        /// Start-menu masks sent while only X repeated.
        held_masks: usize,
        released: Vec<&'static str>,
    }

    /// Ctrl+Win+X pressed by `press`, held with autorepeat, then X released first.
    fn hold_scratchpad(rig: &mut Rig, press: fn(&mut Rig)) -> HeldChord {
        press(rig);
        let pressed = rig.names();
        let masks = rig.masks;
        keep_holding(rig, X);
        let held = rig.names();
        let held_masks = rig.masks - masks;
        assert_eq!(rig.engine.hold, Some(Hold::Scratchpad), "the watchdog keeps seeing the chord");
        assert!(rig.up(X).swallow);
        let released = rig.names();
        assert!(rig.up(WIN).mask);
        rig.up(CTRL);
        rig.wait(HIDDEN_SILENCE_MS + 500);
        assert!(rig.take().is_empty(), "releasing the modifiers sends nothing more");
        assert!(rig.engine.down.is_empty() && rig.engine.hold.is_none());
        HeldChord { pressed, held, held_masks, released }
    }

    /// Presses `chord` in order, holds its last key with autorepeat, releases backwards.
    fn hold_latch(rig: &mut Rig, chord: [u16; 3]) -> Vec<&'static str> {
        for vk in chord {
            rig.down(vk);
        }
        keep_holding(rig, chord[2]);
        for vk in chord.into_iter().rev() {
            rig.up(vk);
        }
        rig.wait(HIDDEN_SILENCE_MS + 500);
        assert!(rig.engine.down.is_empty());
        rig.names()
    }

    #[test]
    fn a_held_scratchpad_chord_survives_the_reconcile() {
        // Log: ScratchpadDown, ScratchpadUp 0.3 to 0.5 s later with all three keys still
        // held, ScratchpadDown again on X's first autorepeat (start, stop, start sounds).
        // The hook swallows X, so GetAsyncKeyState never sees it and reads "up".
        let presses: [(&str, fn(&mut Rig), &[&str]); 3] = [
            (
                "X inside the push-to-talk grace",
                |r| {
                    r.down(CTRL);
                    r.down(WIN);
                    r.down(X);
                },
                &["ptt", "absorbed", "scratchpad"],
            ),
            (
                "X while push-to-talk already records",
                |r| {
                    r.down(CTRL);
                    r.down(WIN);
                    r.wait(200);
                    r.down(X);
                },
                &["ptt", "absorbed", "scratchpad"],
            ),
            (
                "X first, no push-to-talk",
                |r| {
                    r.down(X);
                    r.down(CTRL);
                    r.down(WIN);
                },
                &["scratchpad"],
            ),
        ];
        for (case, press, expected) in presses {
            let mut rig = Rig::new();
            let chord = hold_scratchpad(&mut rig, press);
            assert_eq!(chord.pressed, expected, "{case}");
            assert!(chord.held.is_empty(), "{case}: reconcile and autorepeat send nothing, got {:?}", chord.held);
            assert_eq!(chord.held_masks, 0, "{case}: an autorepeat sends no mask");
            assert_eq!(chord.released, ["scratchpad-up"], "{case}: X's real key-up ends it once");
        }
    }

    #[test]
    fn the_rig_reproduces_the_logged_restart_when_swallowed_keys_are_judged() {
        // The engine before the fix judged a swallowed key by the system state like any
        // other key: this is the log. Hands-free and paste-last fired twice the same way.
        let mut rig = Rig::new();
        rig.engine.swallow_hides_keys = false;
        let chord = hold_scratchpad(&mut rig, |r| {
            r.down(CTRL);
            r.down(WIN);
            r.down(X);
        });
        assert_eq!(chord.pressed, ["ptt", "absorbed", "scratchpad"]);
        assert_eq!(chord.held, ["scratchpad-up", "scratchpad"], "start, stop, start");
        assert_eq!(chord.released, ["scratchpad-up"]);
        let latches = [
            ([CTRL, WIN, SPACE], &["ptt", "absorbed", "hands-free", "hands-free"][..]),
            ([SHIFT, ALT, Z], &["paste", "paste"][..]),
        ];
        for (keys, expected) in latches {
            let mut rig = Rig::new();
            rig.engine.swallow_hides_keys = false;
            assert_eq!(hold_latch(&mut rig, keys), expected);
        }
    }

    #[test]
    fn held_latch_chords_fire_once_through_the_reconcile() {
        // Hands-free and paste-last swallow their main key as well: held past the repeat
        // delay, the autorepeat stays swallowed and fires nothing.
        let latches = [([CTRL, WIN, SPACE], &["ptt", "absorbed", "hands-free"][..]), ([SHIFT, ALT, Z], &["paste"][..])];
        for (keys, expected) in latches {
            let mut rig = Rig::new();
            assert_eq!(hold_latch(&mut rig, keys), expected, "{keys:?}");
        }
    }

    #[test]
    fn reconcile_ends_a_scratchpad_chord_through_its_modifiers() {
        // X's key-up was lost (secure desktop, a hook gap). X was swallowed, the system
        // state knows nothing about it: only Ctrl and Win can tell that the chord is over.
        for first in [CTRL, WIN] {
            let other = if first == CTRL { WIN } else { CTRL };
            for first_lost in [true, false] {
                let case = format!("{first:#x} released first, its key-up lost: {first_lost}");
                let mut rig = Rig::new();
                rig.down(CTRL);
                rig.down(WIN);
                rig.down(X);
                rig.take();
                rig.lost_up(X);
                rig.wait(3000);
                assert!(rig.take().is_empty(), "{case}: X alone proves nothing");
                assert_eq!(rig.engine.hold, Some(Hold::Scratchpad), "{case}");
                if first_lost {
                    rig.lost_up(first);
                    rig.wait(TICK_MS as u64);
                } else {
                    rig.up(first);
                }
                assert_eq!(rig.names(), ["scratchpad-up"], "{case}");
                rig.wait(3000);
                rig.up(other);
                rig.wait(HIDDEN_SILENCE_MS + 500);
                assert!(rig.take().is_empty(), "{case}: the chord ends exactly once");
                // X must not stick, or the next Ctrl+Win would be a scratchpad dictation.
                assert!(rig.engine.down.is_empty(), "{case}");
                rig.down(CTRL);
                rig.down(WIN);
                assert_eq!(rig.names(), ["ptt"], "{case}");
            }
        }
    }

    #[test]
    fn without_swallowing_the_reconcile_judges_every_key() {
        // Linux: evdev cannot swallow, the kernel state sees X like any other key, so the
        // reconcile keeps judging it as before and a lost X key-up ends the chord.
        let mut rig = Rig::new();
        rig.engine.swallow_hides_keys = false;
        for vk in [CTRL, WIN, X] {
            rig.down(vk);
            rig.system.insert(vk);
        }
        assert_eq!(rig.names(), ["ptt", "absorbed", "scratchpad"]);
        keep_holding(&mut rig, X);
        assert!(rig.take().is_empty());
        assert!(rig.engine.down.values().all(|state| !state.hidden));
        rig.lost_up(X);
        rig.wait(2 * TICK_MS as u64);
        assert_eq!(rig.names(), ["scratchpad-up"]);
    }

    #[test]
    fn the_default_chords_are_all_different_and_the_scratchpad_one_is_ctrl_win_x() {
        let keys = crate::model::Hotkeys::default();
        assert_eq!(parse_chord(&keys.scratchpad).unwrap(), vec![CTRL, WIN, X]);
        let sets: Vec<std::collections::BTreeSet<u16>> =
            [&keys.push_to_talk, &keys.hands_free, &keys.command, &keys.prompt, &keys.paste_last, &keys.scratchpad]
                .iter()
                .map(|chord| parse_chord(chord).unwrap().into_iter().collect())
                .collect();
        for (i, a) in sets.iter().enumerate() {
            for b in &sets[i + 1..] {
                assert_ne!(a, b, "two default chords are the same");
            }
        }
        // Only push-to-talk is inside it (that press is taken over); no other chord's
        // extra key, so no chord can complete on the way to another.
        let scratch = &sets[5];
        for other in &sets[1..5] {
            assert!(!other.is_subset(scratch) && !scratch.is_subset(other), "{other:?} overlaps {scratch:?}");
        }
        assert!(sets[0].is_subset(scratch));
    }

    #[test]
    fn a_windows_shortcut_cancels_a_pending_push_to_talk() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        let generation = match rig.take()[..] {
            [Message::PttPending(g)] => g,
            ref other => panic!("unexpected {other:?}"),
        };
        rig.down(D);
        assert_ne!(rig.engine.ptt_generation, generation);
    }

    #[test]
    fn escape_cancels_only_while_active() {
        let mut rig = Rig::new();
        assert!(!rig.down(ESC).swallow);
        rig.up(ESC);
        rig.env.active = true;
        assert!(rig.down(ESC).swallow);
        assert!(rig.down(ESC).swallow);
        assert!(rig.up(ESC).swallow);
        assert_eq!(rig.names(), vec!["escape"]);
    }

    #[test]
    fn paste_last_fires_once_and_eats_the_letter() {
        let mut rig = Rig::new();
        rig.down(SHIFT);
        rig.down(ALT);
        assert!(rig.down(Z).swallow);
        assert!(rig.down(Z).swallow);
        assert!(rig.up(Z).swallow);
        rig.up(ALT);
        rig.up(SHIFT);
        assert_eq!(rig.names(), vec!["paste"]);
    }

    #[test]
    fn suspended_hotkeys_do_nothing_but_keep_track() {
        let mut rig = Rig::new();
        rig.env.suspended = true;
        rig.down(CTRL);
        rig.down(WIN);
        assert!(rig.take().is_empty());
        rig.env.suspended = false;
        rig.up(WIN);
        rig.up(CTRL);
        assert!(rig.take().is_empty());
        assert!(rig.engine.down.is_empty());
    }

    #[test]
    fn reconcile_releases_a_chord_whose_key_up_was_missed() {
        // For example Ctrl+Alt+Del in the middle of a push-to-talk press: the
        // key-ups happen on the secure desktop and never reach the hook.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.take();
        // Right away nothing happens: the system state may lag.
        let env = Env { now_ms: rig.env.now_ms + 50, ..rig.env };
        assert!(rig.engine.reconcile(|_| false, env).messages.is_empty());
        let later = Env { now_ms: rig.env.now_ms + 1000, ..rig.env };
        let d = rig.engine.reconcile(|_| false, later);
        assert_eq!(d.messages, vec![Message::PttReleased]);
        assert!(rig.engine.down.is_empty());
        assert!(rig.engine.hold.is_none());
    }

    #[test]
    fn reconcile_keeps_keys_that_are_really_down() {
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.take();
        let later = Env { now_ms: rig.env.now_ms + 5000, ..rig.env };
        assert!(rig.engine.reconcile(|_| true, later).messages.is_empty());
        assert_eq!(rig.engine.hold, Some(Hold::Ptt));
    }

    #[test]
    fn reconcile_trusts_the_finger_over_our_own_synthetic_key_up() {
        // Command mode releases the held modifiers synthetically to copy the
        // selection; the system then says "up" while the user still holds them.
        let mut rig = Rig::new();
        rig.down(CTRL);
        rig.down(WIN);
        rig.down(SHIFT);
        rig.take();
        for vk in [CTRL, SHIFT, WIN] {
            rig.event(vk, false, true);
        }
        let later = Env { now_ms: rig.env.now_ms + 3000, ..rig.env };
        assert!(rig.engine.reconcile(|_| false, later).messages.is_empty());
        assert_eq!(rig.engine.hold, Some(Hold::Command));
        // Long after, the doubt ends and a key that is really up is released.
        let much_later = Env { now_ms: rig.env.now_ms + POLLUTION_MS + 1000, ..rig.env };
        let d = rig.engine.reconcile(|_| false, much_later);
        assert_eq!(d.messages, vec![Message::CommandUp]);
    }

    #[test]
    fn a_hanging_pipeline_never_blocks_the_next_chord() {
        // The pipeline may hang in any phase (network, microphone): the hook's
        // chord logic does not depend on it at all.
        let mut rig = Rig::new();
        rig.env.active = true;
        rig.down(CTRL);
        rig.down(WIN);
        rig.up(WIN);
        rig.up(CTRL);
        rig.down(CTRL);
        rig.down(WIN);
        assert_eq!(rig.names(), vec!["ptt", "ptt-up", "ptt"]);
    }

    #[test]
    fn suspension_runs_out_on_its_own() {
        set_suspended(true);
        let now = now_ms();
        assert!(suspended_at(now));
        assert!(!suspended_at(now + SUSPEND_MAX_MS + 1));
        set_suspended(false);
        assert!(!suspended_at(now_ms()));
    }

    #[test]
    fn parse_chord_folds_sides_and_rejects_junk() {
        assert_eq!(parse_chord("Ctrl+Win+Space").unwrap(), vec![CTRL, WIN, SPACE]);
        assert_eq!(parse_chord("Strg+Alt+F4").unwrap(), vec![CTRL, ALT, 0x73]);
        assert_eq!(parse_chord("ctrl + win + x").unwrap(), vec![CTRL, WIN, X]);
        assert!(parse_chord("Ctrl+Nope").is_err());
        assert!(parse_chord("").is_err());
        assert_eq!(canonical(0xA3), CTRL);
        assert_eq!(canonical(0x5C), WIN);
    }
}
