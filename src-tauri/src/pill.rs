//! The floating status pill: a native layered Win32 window (Linux: a GTK
//! layer-shell surface) at the bottom center of the primary monitor. It never
//! takes focus and rasterizes everything itself: shapes as signed distance
//! fields, text as coverage masks from the system text renderer. So every edge
//! is anti-aliased and every part can fade on its own.
//!
//! Looks (`PillStyle`): Halftone (`pill/halftone.rs`) is a translucent ink
//! capsule whose body is a halftone level meter, 7 rows of tiny cream dots on a
//! 4 px grid; silence is one thin row, the newest level sits in the middle and
//! travels outward. Line (`pill/line.rs`) is a short quiet oscilloscope trace.
//! Both have no cancel glyph (Escape cancels, a click stops) and show words as a
//! state of the whole pill (`pill/words.rs`): Writing, Command, Prompt forge,
//! Pasted and friends fold the meter away, the pill closes around icon plus
//! word; hints are sentences with real key caps. Classic (`pill/classic.rs`) is
//! the pill of 0.1.18 with its buttons and side tag. The live transcript grows
//! the same surface upward and types itself in.
//!
//! Motion is continuous: a state change only moves targets, and every frame the
//! values ease toward them (`Model`). `Driver` turns the model into a frame; the
//! platform code only runs the timer while something moves and shows the frame.
#![cfg_attr(not(windows), allow(dead_code))]

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// What the recording is for; command, prompt forge and the scratchpad name themselves on
/// the tag. The scratchpad also names itself while writing (`Model::process_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillMode {
    Dictate,
    Command,
    Forge,
    /// The scratchpad chord: the text goes to the scratchpad, not into an app.
    Scratchpad,
}

/// What happened to a finished dictation, shown on the tag for a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoneTag {
    /// The text landed in the app.
    Pasted,
    /// The spoken clipboard command inserted the clipboard text.
    Clipboard,
    /// The text is on the clipboard (no app to paste into).
    Copied,
    /// Ctrl+V went to something that surely takes no text (a web page without a focused
    /// field, a button, the desktop): the pill names the paste-last shortcut.
    NotPasted,
    /// The user pasted by hand right after a dictation: next time, say the clipboard
    /// phrase. Comes back on its own after the pill is gone (`show_say_hint`).
    SayClipboard,
    /// The text went to the end of the scratchpad (its own chord).
    Scratchpad,
}

impl DoneTag {
    /// A sentence to act on rather than a status word: drawn as a readable hint.
    fn is_hint(self) -> bool {
        matches!(self, DoneTag::NotPasted | DoneTag::SayClipboard)
    }
}

/// The clipboard phrase the SayClipboard badge names.
static SAY_PHRASE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Show "NEXT TIME, SAY "<phrase>"" for a moment, also when the pill is already gone.
pub fn show_say_hint(phrase: &str) {
    if let Ok(mut p) = SAY_PHRASE.lock() {
        *p = phrase.trim().to_string();
    }
    set_state(PillState::Done { tag: Some(DoneTag::SayClipboard) });
    // A PASTED badge may still be up: same kind of state, so ask for a fresh layout and
    // hide timer explicitly.
    repaint();
}

/// Badge text for SayClipboard. A long phrase wraps (`wrap_hint`), it is not cut here.
fn say_hint_text() -> String {
    let phrase = SAY_PHRASE.lock().map(|p| p.clone()).unwrap_or_default();
    format!("NEXT TIME, SAY \"{}\"", phrase.to_uppercase())
}

/// The paste-last shortcut the NotPasted badge names (`settings.hotkeys.paste_last`).
static PASTE_KEY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Remember the paste-last shortcut before showing `DoneTag::NotPasted`.
pub fn set_paste_key(key: &str) {
    if let Ok(mut k) = PASTE_KEY.lock() {
        *k = key.trim().to_string();
    }
}

/// Badge text for NotPasted: "PRESS SHIFT+ALT+Z TO PASTE", or "NOT PASTED" without a shortcut.
fn not_pasted_text() -> String {
    let key = PASTE_KEY.lock().map(|k| k.clone()).unwrap_or_default();
    if key.is_empty() {
        "NOT PASTED".into()
    } else {
        format!("PRESS {} TO PASTE", key.to_uppercase())
    }
}

/// How long a Done badge stays: a hint to act on needs time to be read.
fn done_visible_ms(state: &PillState) -> u64 {
    match state {
        PillState::Done { tag: Some(DoneTag::NotPasted) } => NOT_PASTED_VISIBLE_MS,
        PillState::Done { tag: Some(DoneTag::SayClipboard) } => SAY_HINT_VISIBLE_MS,
        _ => DONE_VISIBLE_MS,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PillState {
    Hidden,
    /// Small collapsed capsule when the user wants the pill on screen always.
    Idle,
    Recording {
        level: f32,
        live_text: String,
        mode: PillMode,
    },
    Processing,
    Error {
        message: String,
        /// The whole pill is clickable and retries the failed dictation.
        retry: bool,
    },
    /// The dictation is over. With a tag the pill names what happened for a
    /// moment; without one it leaves right away (cancel, silence, an error
    /// that timed out).
    Done {
        tag: Option<DoneTag>,
    },
}

impl Default for PillState {
    fn default() -> Self {
        PillState::Hidden
    }
}

// ------------------------------------------------------------------ geometry
// Design units: pixels at 100 % DPI and 100 % pill size. Drawing multiplies
// them by the monitor scale times the user size.

const PILL_WIDTH: f32 = 195.0;
const PILL_HEIGHT: f32 = 52.0;
const IDLE_WIDTH: f32 = 110.0;
const IDLE_HEIGHT: f32 = 26.0;
/// Appearing from hidden, the pill grows out of a capsule this much smaller than idle.
const APPEAR_FROM: f32 = 0.9;
/// Appearing rises this far into place, leaving sinks by it.
const DROP: f32 = 4.0;
/// Every second 4 px column is lit (8 px pitch), 7 rows on a 4 px grid.
const PITCH: f32 = 8.0;
const CELL: f32 = 4.0;
const ROWS: i32 = 7;
/// Tag: a mono label in a hairline box at the right end.
const TAG_FONT: f32 = 9.0;
const TAG_SPACING: f32 = 0.6;
const TAG_HEIGHT: f32 = 16.0;
const TAG_RADIUS: f32 = 4.5;
const TAG_PAD: f32 = 6.0;
const GLYPH: f32 = 10.0;
const GLYPH_GAP: f32 = 4.0;
/// Room between the meter and the tag box.
const TAG_GAP: f32 = 9.0;
/// The finished badge (PASTED and friends): room on both sides of it and the
/// height of the capsule that closes around it.
const DONE_PAD: f32 = 20.0;
const DONE_HEIGHT: f32 = 36.0;
/// Hints (NotPasted, SayClipboard) are sentences to read, not a status word: transcript
/// font, the height of the recording pill, whole lines fading in, wrapped on whole words.
/// Widest line in design units at the transcript size (about 40 capitals).
const HINT_MAX_TEXT: f32 = 320.0;
const HINT_MAX_LINES: usize = 3;
/// Hint icon and the gap after it, at the transcript size.
const HINT_ICON: f32 = 12.0;
const HINT_GAP: f32 = 5.0;
/// Key cap labels in whole-pill hints.
const KEY_FONT: f32 = 10.0;
/// Live transcript and error text.
const TEXT_FONT: f32 = 12.0;
const LINE_HEIGHT: f32 = 17.0;
const BASELINE: f32 = 12.5;
const PAD_X: f32 = 15.0;
const PAD_TOP: f32 = 12.0;
const PAD_BOTTOM: f32 = -5.0;
const MAX_LINES: f32 = 4.0;
const ERROR_LINES: usize = 3;
const PANEL_RADIUS: f32 = 18.0;
/// The inline chip for the spoken clipboard command.
const CHIP_TEXT: &str = "CLIPBOARD";
const CHIP_PAD: f32 = 5.0;
const CHIP_HEIGHT: f32 = 15.0;
const CHIP_RADIUS: f32 = 4.0;
/// Stands for the chip in the live text (a private-use character).
const CHIP_CHAR: char = '\u{E001}';
/// Smallest text sizes in device independent pixels, so a small pill stays legible.
const MIN_TEXT_DIP: f32 = 10.0;
const MIN_TAG_DIP: f32 = 8.0;
/// Seconds per typed character of the live transcript; a long backlog types
/// faster so it is never more than this many seconds behind.
const TYPE_SECONDS: f32 = 0.024;
const TYPE_CATCH_UP: f32 = 0.9;
/// Mic level history, sampled at 30 Hz.
const HISTORY: usize = 160;
/// Empty pixels around the shape inside the window.
const MARGIN: f32 = 2.0;
/// Distance between the bottom of the pill and the bottom of the work area while the
/// user never moved it (`pillOffset` unset): design units, so it grows with the pill size.
const BOTTOM_OFFSET: f32 = 48.0;
/// The position the user set in Settings > Pill (`pillOffset`), in DIP above the bottom
/// of the work area, independent of the pill size. Lowest: just above the taskbar; the
/// highest that counts is the middle of the work area (`bottom_gap`).
pub const MIN_OFFSET_DIP: u32 = 8;
const MAX_OFFSET_DIP: u32 = 4000;
/// User size in percent of the base look.
const DEFAULT_SCALE_PERCENT: u32 = 70;
const MIN_SCALE_PERCENT: u32 = 40;
const MAX_SCALE_PERCENT: u32 = 150;
/// How long a Done with a tag stays on screen: long enough to read the tag.
const DONE_VISIBLE_MS: u64 = 1400;
/// The NotPasted hint stays longer.
const NOT_PASTED_VISIBLE_MS: u64 = 4500;
/// The spoken clipboard command hint.
const SAY_HINT_VISIBLE_MS: u64 = 3000;

// ------------------------------------------------------------------ colors

const INK: [f32; 3] = [0.0549, 0.0549, 0.0549]; // #0e0e0e
/// The ink body lets the desktop show through a little; dots and text stay solid.
const BODY_ALPHA: f32 = 0.85;
const CREAM: [f32; 3] = [0.9294, 0.9098, 0.8667]; // #ede8dd
const MUTED: [f32; 3] = [0.5216, 0.5020, 0.4627]; // #858076
const RED: [f32; 3] = [0.9098, 0.4549, 0.4078]; // #e87468

// ------------------------------------------------------------------ styles
// The pill has several looks. All of them share the state logic (`Model`: tweens,
// live text, tags, badges, hints, clicks); a style only decides how a frame is
// drawn (`Renderer`). A new style: a variant in `PillStyle` plus its row in
// `PillStyle::ALL`, `id`, `name`, `line` and `renderer`, and a `Renderer` impl
// (usually its own file under `pill/`, like `pill/classic.rs`).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillStyle {
    /// Ink capsule with a halftone dot meter (the default since 0.1.19).
    Halftone,
    /// The pill of 0.1.18 and before: dark glass, X button, ten dots, check button.
    Classic,
    /// A short quiet trace like an oscilloscope; into a word it pulls into the middle.
    Line,
}

impl PillStyle {
    /// Every style in the order the settings cards show them.
    pub const ALL: [PillStyle; 3] = [PillStyle::Classic, PillStyle::Halftone, PillStyle::Line];

    /// Stored in settings.json as `pillStyle`.
    pub fn id(self) -> &'static str {
        match self {
            PillStyle::Halftone => "halftone",
            PillStyle::Classic => "classic",
            PillStyle::Line => "line",
        }
    }

    /// Unknown or empty ids (older settings files) fall back to Halftone.
    pub fn from_id(id: &str) -> PillStyle {
        PillStyle::ALL
            .into_iter()
            .find(|style| style.id() == id.trim())
            .unwrap_or(PillStyle::Halftone)
    }

    pub fn name(self) -> &'static str {
        match self {
            PillStyle::Halftone => "Halftone",
            PillStyle::Classic => "Classic",
            PillStyle::Line => "Line",
        }
    }

    /// One line for the settings card.
    pub fn line(self) -> &'static str {
        match self {
            PillStyle::Halftone => "Ink capsule with a halftone dot meter.",
            PillStyle::Classic => "The original glass pill with cancel and done buttons.",
            PillStyle::Line => "A quiet line that pulls together into the word.",
        }
    }

    fn renderer(self) -> &'static dyn Renderer {
        match self {
            PillStyle::Halftone => &halftone::HalftoneRenderer,
            PillStyle::Classic => &classic::ClassicRenderer,
            PillStyle::Line => &line::LineRenderer,
        }
    }

    fn index(self) -> u8 {
        PillStyle::ALL.iter().position(|s| *s == self).unwrap_or(0) as u8
    }
}

mod classic;
mod halftone;
mod line;
mod words;

/// The active style as its index in `PillStyle::ALL`.
static STYLE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

fn current_style() -> PillStyle {
    PillStyle::ALL
        .get(STYLE.load(Ordering::Relaxed) as usize)
        .copied()
        .unwrap_or(PillStyle::Halftone)
}

/// Switches the look; a pill on screen redraws in the new style right away.
pub fn set_style(style: PillStyle) {
    if STYLE.swap(style.index(), Ordering::SeqCst) != style.index() {
        repaint();
    }
}

/// Colors the shared parts (text, tags, badges, hints, chip) are drawn in.
#[derive(Debug, Clone, Copy)]
struct Palette {
    /// Text, tag labels, badges, icons.
    fg: [f32; 3],
    /// The "your audio is saved" note.
    muted: [f32; 3],
    /// Error tags.
    error: [f32; 3],
    /// Opacity of the hairline around tags.
    line: f32,
}

const HALFTONE_PALETTE: Palette = Palette {
    fg: CREAM,
    muted: MUTED,
    error: RED,
    line: 0.22,
};

/// How one style draws a frame. Sizes, motion and text layout come from the
/// shared `Model`; everything here is in window pixels unless noted.
trait Renderer: Sync {
    fn palette(&self) -> Palette;

    /// Transparent pixels around the shape (room for a shadow), physical pixels.
    fn margin(&self, s: f32) -> i32;

    /// Design units the row keeps free left of the meter and right of the tag
    /// in this look (sizes the pill so a long tag never covers the meter).
    fn row_ends(&self, m: &Metrics, look: Look) -> (f32, f32);

    /// Widest the pill grows for a live transcript, design units (a fixed-width
    /// style returns `PILL_WIDTH`).
    fn live_max_width(&self) -> f32 {
        PILL_WIDTH
    }

    /// Hints stay on one line up to this width (design units at the transcript
    /// size), then wrap on words; the pill then shrinks to the longest line.
    fn hint_max_text(&self) -> f32 {
        HINT_MAX_TEXT
    }

    /// Words and hints take the whole pill (`pill/words.rs`): no cancel glyph, no
    /// side tag; Writing, Command, Prompt forge and the done words fold the meter
    /// away, hints and errors are sentences with key caps. False: the classic
    /// side tag, uppercase badges and hint text.
    fn whole_pill(&self) -> bool {
        false
    }

    /// How a whole-pill word comes in.
    fn word_motion(&self) -> words::Motion {
        words::Motion::Rise
    }

    /// Width of the "still working" mark after "Writing", design units.
    fn writing_width(&self) -> f32 {
        0.0
    }

    /// Draws the "still working" mark with its left edge at `x`, centered on `cy`.
    #[allow(clippy::too_many_arguments)]
    fn draw_writing(&self, _canvas: &mut Canvas, _model: &Model, _m: &Metrics, _x: f32, _cy: f32, _alpha: f32) {}

    /// Corner radius in design units; `capsule` is the shared default (round
    /// ends, a transcript panel rounds less).
    fn radius(&self, _model: &Model, capsule: f32) -> f32 {
        capsule
    }

    /// Extra key for the cached body: the body is redrawn when it changes.
    fn body_key(&self, _model: &Model) -> i32 {
        0
    }

    fn draw_body(&self, canvas: &mut Canvas, model: &Model, g: &Geo, m: &Metrics);

    /// Everything on top of the body; returns the clickable parts.
    fn compose(
        &self,
        canvas: &mut Canvas,
        model: &Model,
        m: &Metrics,
        raster: &mut dyn TextRaster,
        g: &Geo,
        cap: f32,
    ) -> HitAreas;
}

// ------------------------------------------------------------------ preview
// Settings > Pill shows the real pill while the size or position slider moves or a
// style is picked: the recording look with a made-up level, no microphone. It ends on its
// own after `hold`; a short-lived watcher thread exists only while it runs.

static PREVIEW: AtomicBool = AtomicBool::new(false);
static PREVIEW_WATCH: AtomicBool = AtomicBool::new(false);

fn preview_deadline() -> &'static Mutex<Option<std::time::Instant>> {
    static DEADLINE: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();
    DEADLINE.get_or_init(|| Mutex::new(None))
}

/// True while the settings preview owns the pill.
pub fn preview_active() -> bool {
    PREVIEW.load(Ordering::SeqCst)
}

/// Shows the preview pill for `hold_ms` from now (again: extends it). Does nothing
/// while a dictation has the pill (recording, writing, a badge or an error).
pub fn preview_show(hold_ms: u64) {
    let free = matches!(current_state(), PillState::Hidden | PillState::Idle) || preview_active();
    if !free {
        return;
    }
    if let Ok(mut deadline) = preview_deadline().lock() {
        *deadline = Some(std::time::Instant::now() + std::time::Duration::from_millis(hold_ms));
    }
    if !PREVIEW.swap(true, Ordering::SeqCst) {
        put_state(PillState::Recording {
            level: 0.0,
            live_text: String::new(),
            mode: PillMode::Dictate,
        });
    }
    ensure_preview_watch();
}

/// Ends the preview now; the pill leaves (or goes back to idle). The saved size
/// and style come back, so an unsaved slider position never sticks.
pub fn preview_end() {
    let ended = match state_cell().lock() {
        Ok(mut guard) => {
            // Under the state lock: a dictation that just took over cleared the flag first.
            let was = PREVIEW.swap(false, Ordering::SeqCst);
            if was {
                *guard = leave_state();
            }
            was
        }
        Err(_) => false,
    };
    if ended {
        let settings = crate::settings::current();
        set_scale(settings.pill_scale);
        set_style(PillStyle::from_id(&settings.pill_style));
        set_offset(settings.pill_offset);
        repaint();
    }
}

fn ensure_preview_watch() {
    if PREVIEW_WATCH.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if !preview_active() {
                break;
            }
            let due = preview_deadline()
                .lock()
                .map(|d| d.map_or(true, |at| std::time::Instant::now() >= at))
                .unwrap_or(true);
            if due {
                preview_end();
                break;
            }
        }
        PREVIEW_WATCH.store(false, Ordering::SeqCst);
        // A preview that started while this thread was leaving needs a watcher too.
        if preview_active() {
            ensure_preview_watch();
        }
    });
}

/// A made-up speech level for the preview: phrases with pauses, syllables inside.
fn demo_level(t: f32) -> f32 {
    let phase = t % 3.2;
    let gate = smooth((phase - 0.15) / 0.15) * smooth((2.5 - phase) / 0.2);
    let word = 0.45 + 0.55 * noise(t * 2.1 + 5.3);
    let syllable = 0.3 + 0.7 * noise(t * 7.3 + 13.0);
    gate * (word * syllable).powf(0.55)
}

// ------------------------------------------------------------------ skins
// Pill skins from the shop (equip slot "pill"). A skin only tints the level
// dots while recording and fades back to cream afterwards; everything else
// stays as it is. Keep in sync with `src/views/games/shop/pillSkins.ts`.

/// Shop item id and its accent color as 0xRRGGBB.
pub const PILL_SKINS: [(&str, u32); 3] = [
    ("pill-amber", 0xe8b44a),
    ("pill-mint", 0x4fd8a4),
    ("pill-coral", 0xf0736f),
];

/// Accent color of the equipped skin; 0 means no skin (default cream dots).
/// Bit 24 marks "set" so black could never be confused with "none".
static SKIN_ACCENT: AtomicU32 = AtomicU32::new(0);
const SKIN_SET: u32 = 1 << 24;

/// The accent color for a pill skin item, `None` for unknown ids or no skin.
pub fn skin_accent(item_id: Option<&str>) -> Option<[f32; 3]> {
    let id = item_id?;
    PILL_SKINS
        .iter()
        .find(|(skin, _)| *skin == id)
        .map(|(_, rgb)| rgb_to_color(*rgb))
}

fn rgb_to_color(rgb: u32) -> [f32; 3] {
    [
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
    ]
}

/// Sets the equipped pill skin. Cheap (one atomic store), safe from any
/// thread; the recording dots animate every frame, so no repaint is needed.
pub fn set_skin(item_id: Option<&str>) {
    let packed = item_id
        .and_then(|id| PILL_SKINS.iter().find(|(skin, _)| *skin == id))
        .map(|(_, rgb)| SKIN_SET | rgb)
        .unwrap_or(0);
    SKIN_ACCENT.store(packed, Ordering::Relaxed);
}

fn skin_color() -> Option<[f32; 3]> {
    let packed = SKIN_ACCENT.load(Ordering::Relaxed);
    (packed & SKIN_SET != 0).then(|| rgb_to_color(packed & 0xff_ffff))
}

/// Color of the recording dots: the skin accent or the default cream.
#[cfg(test)]
fn recording_dot_color() -> [f32; 3] {
    skin_color().unwrap_or(CREAM)
}

// ------------------------------------------------------------------ globals

struct Callbacks {
    cancel: Box<dyn Fn() + Send>,
    confirm: Box<dyn Fn() + Send>,
}

static CALLBACKS: OnceLock<Mutex<Callbacks>> = OnceLock::new();
static RETRY_HANDLER: OnceLock<Mutex<Box<dyn Fn() + Send>>> = OnceLock::new();

/// Called when the user clicks an error pill that offers a retry.
pub fn set_retry_handler(on_retry: impl Fn() + Send + 'static) {
    let _ = RETRY_HANDLER.set(Mutex::new(Box::new(on_retry)));
}

fn offers_retry() -> bool {
    matches!(current_state(), PillState::Error { retry: true, .. })
}
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static ALWAYS_VISIBLE: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
/// User size in percent. Every dimension is multiplied by this on top of the
/// monitor DPI scale, so the pill can be made smaller than the default look.
static USER_SCALE: AtomicU32 = AtomicU32::new(DEFAULT_SCALE_PERCENT);
/// User position in DIP (`set_offset`); `OFFSET_UNSET` is the classic place.
static OFFSET: AtomicU32 = AtomicU32::new(OFFSET_UNSET);
const OFFSET_UNSET: u32 = u32::MAX;

// Cheap render statistics, reported once per second at debug level.
static STAT_RENDERS: AtomicU64 = AtomicU64::new(0);
static STAT_NANOS: AtomicU64 = AtomicU64::new(0);
static STAT_NANOS_MAX: AtomicU64 = AtomicU64::new(0);
static STAT_UPDATES: AtomicU64 = AtomicU64::new(0);

fn stat_window() -> &'static Mutex<Option<std::time::Instant>> {
    static WINDOW_START: OnceLock<Mutex<Option<std::time::Instant>>> = OnceLock::new();
    WINDOW_START.get_or_init(|| Mutex::new(None))
}

fn record_render(nanos: u64) {
    STAT_RENDERS.fetch_add(1, Ordering::Relaxed);
    STAT_NANOS.fetch_add(nanos, Ordering::Relaxed);
    STAT_NANOS_MAX.fetch_max(nanos, Ordering::Relaxed);

    let Ok(mut guard) = stat_window().lock() else {
        return;
    };
    let now = std::time::Instant::now();
    match *guard {
        None => *guard = Some(now),
        Some(start) if now.duration_since(start).as_millis() >= 1000 => {
            *guard = Some(now);
            let renders = STAT_RENDERS.swap(0, Ordering::Relaxed).max(1);
            let total = STAT_NANOS.swap(0, Ordering::Relaxed);
            let peak = STAT_NANOS_MAX.swap(0, Ordering::Relaxed);
            let updates = STAT_UPDATES.swap(0, Ordering::Relaxed);
            log::debug!(
                "pill: {renders} renders/s, avg {:.2} ms, max {:.2} ms, {updates} state messages/s",
                total as f64 / renders as f64 / 1_000_000.0,
                peak as f64 / 1_000_000.0
            );
        }
        Some(_) => {}
    }
}

fn state_cell() -> &'static Mutex<PillState> {
    static STATE: OnceLock<Mutex<PillState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(PillState::Hidden))
}

fn current_state() -> PillState {
    state_cell()
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or(PillState::Hidden)
}

/// Where the pill goes when a dictation is over.
fn leave_state() -> PillState {
    if ALWAYS_VISIBLE.load(Ordering::SeqCst) {
        PillState::Idle
    } else {
        PillState::Hidden
    }
}

/// A Done without a tag leaves at once. Returns the state to show.
fn settle_state() -> PillState {
    match state_cell().lock() {
        Ok(mut guard) => {
            if matches!(*guard, PillState::Done { tag: None }) {
                *guard = leave_state();
            }
            guard.clone()
        }
        Err(_) => PillState::Hidden,
    }
}

/// The Done hold ran out: the pill leaves. True when the state changed.
fn finish_done() -> bool {
    match state_cell().lock() {
        Ok(mut guard) if matches!(*guard, PillState::Done { .. }) => {
            *guard = leave_state();
            true
        }
        _ => false,
    }
}

/// A Done that arrives after the pill is gone or already leaving is the tail of a
/// finished dictation and must not pop the pill back up. The clipboard command hint is
/// the exception: it comes after the dictation on purpose.
fn is_stale_done(state: &PillState, on_screen: bool, leaving: bool) -> bool {
    matches!(state, PillState::Done { .. })
        && !matches!(state, PillState::Done { tag: Some(DoneTag::SayClipboard) })
        && (!on_screen || leaving)
}

fn drop_stale_done() {
    if let Ok(mut guard) = state_cell().lock() {
        if matches!(*guard, PillState::Done { .. }) {
            *guard = PillState::Hidden;
        }
    }
}

/// Live text marking needs the configured clipboard phrase; read only when the
/// live text changed.
fn clipboard_phrase() -> String {
    crate::settings::current().clipboard_phrase
}

/// Clickable parts in window coordinates (physical pixels).
#[derive(Debug, Clone, Copy, Default)]
struct HitAreas {
    /// The cancel glyph: center and radius.
    cancel: Option<(f32, f32, f32)>,
    /// While recording, a click anywhere on the pill but the X stops the
    /// dictation (the old confirm button): x, y, width, height. On an error
    /// that cannot be retried the same area dismisses it.
    confirm: Option<(f32, f32, f32, f32)>,
}

fn hit_areas() -> &'static Mutex<HitAreas> {
    static AREAS: OnceLock<Mutex<HitAreas>> = OnceLock::new();
    AREAS.get_or_init(|| Mutex::new(HitAreas::default()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    Cancel,
    Confirm,
    Retry,
    /// The X on an error pill: it leaves, the recording stays in Home.
    Dismiss,
    Nothing,
}

fn click_target(x: f32, y: f32) -> Click {
    let areas = hit_areas().lock().map(|guard| *guard).unwrap_or_default();
    let state = current_state();
    let on_cancel = areas
        .cancel
        .is_some_and(|(cx, cy, radius)| (x - cx).hypot(y - cy) <= radius);
    if on_cancel {
        return if matches!(state, PillState::Error { .. }) {
            Click::Dismiss
        } else {
            Click::Cancel
        };
    }
    if matches!(state, PillState::Error { retry: true, .. }) {
        return Click::Retry;
    }
    let on_confirm = areas
        .confirm
        .is_some_and(|(rx, ry, rw, rh)| x >= rx && x <= rx + rw && y >= ry && y <= ry + rh);
    if on_confirm && matches!(state, PillState::Recording { .. }) {
        return Click::Confirm;
    }
    // Styles without an X: a click on an error that cannot be retried dismisses it.
    if on_confirm && matches!(state, PillState::Error { retry: false, .. }) {
        return Click::Dismiss;
    }
    Click::Nothing
}

/// Runs a click off the window thread (the callbacks touch pipeline state and
/// call back into set_state). Returns true for Dismiss, which only changed the
/// state cell; the caller applies it.
fn dispatch_click(click: Click) -> bool {
    match click {
        Click::Cancel | Click::Confirm => {
            std::thread::spawn(move || {
                if let Some(cell) = CALLBACKS.get() {
                    if let Ok(callbacks) = cell.lock() {
                        if click == Click::Cancel {
                            (callbacks.cancel)();
                        } else {
                            (callbacks.confirm)();
                        }
                    }
                }
            });
            false
        }
        Click::Retry => {
            std::thread::spawn(|| {
                if let Some(cell) = RETRY_HANDLER.get() {
                    if let Ok(handler) = cell.lock() {
                        (handler)();
                    }
                }
            });
            false
        }
        Click::Dismiss => {
            if let Ok(mut guard) = state_cell().lock() {
                if matches!(*guard, PillState::Error { .. }) {
                    *guard = leave_state();
                }
            }
            true
        }
        Click::Nothing => false,
    }
}

pub fn set_scale(percent: u32) {
    let clamped = percent.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT);
    let previous = USER_SCALE.swap(clamped, Ordering::SeqCst);
    if previous != clamped {
        repaint();
    }
}

fn user_scale() -> f32 {
    USER_SCALE.load(Ordering::SeqCst) as f32 / 100.0
}

/// Sets the height of the pill above the bottom of the work area in DIP; `None` keeps
/// the classic place (48 design units, growing with the pill size). Cheap, any thread.
pub fn set_offset(offset: Option<u32>) {
    let packed = offset.map_or(OFFSET_UNSET, |v| v.clamp(MIN_OFFSET_DIP, MAX_OFFSET_DIP));
    if OFFSET.swap(packed, Ordering::SeqCst) != packed {
        repaint();
    }
}

fn offset() -> Option<u32> {
    let packed = OFFSET.load(Ordering::SeqCst);
    (packed != OFFSET_UNSET).then_some(packed)
}

/// Pixels between the bottom of the work area and the bottom of the resting shape.
/// `dip` is pixels per DIP (Windows: physical, Linux: logical, so 1), `user` the pill
/// size, `area_height` the height of the work area and `above_rest` how far the window
/// reaches above the bottom of the resting shape, both in the same pixels. The gap
/// never goes past the middle of the work area, and drops further when the window
/// would otherwise reach above its top (a long live transcript or a three line hint
/// grows upward on a small screen). Never below the work area.
fn bottom_gap(offset: Option<u32>, dip: f32, user: f32, area_height: f32, above_rest: f32) -> f32 {
    let wanted = match offset {
        Some(v) => v.clamp(MIN_OFFSET_DIP, MAX_OFFSET_DIP) as f32 * dip,
        None => BOTTOM_OFFSET * dip * user,
    };
    let middle = area_height / 2.0;
    let room = area_height - above_rest;
    wanted.min(middle).min(room).max(0.0)
}

/// The highest position the slider offers, in DIP: the middle of a work area this tall.
pub fn max_offset_dip(area_height_dip: f64) -> u32 {
    ((area_height_dip / 2.0).floor() as u32).clamp(MIN_OFFSET_DIP, MAX_OFFSET_DIP)
}

pub fn set_always_visible(always: bool) {
    ALWAYS_VISIBLE.store(always, Ordering::SeqCst);
    if matches!(current_state(), PillState::Hidden | PillState::Idle) {
        set_state(if always {
            PillState::Idle
        } else {
            PillState::Hidden
        });
    }
}

// ------------------------------------------------------------------ math

fn lerp(a: f32, b: f32, k: f32) -> f32 {
    a + (b - a) * k
}

fn mix(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
    [lerp(a[0], b[0], k), lerp(a[1], b[1], k), lerp(a[2], b[2], k)]
}

fn smooth(k: f32) -> f32 {
    let k = k.clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

/// Center of the pixel a coordinate falls in (crisp tiny dots at small sizes).
fn pixel_center(v: f32) -> f32 {
    (v - 0.5).round() + 0.5
}

fn hash(n: f32) -> f32 {
    let s = ((n as f64) * 127.1 + 311.7).sin() * 43_758.545_3;
    (s - s.floor()) as f32
}

/// Smooth value noise in 0..1 (same as the website's voice meter).
fn noise(x: f32) -> f32 {
    let i = x.floor();
    let f = x - i;
    let u = f * f * (3.0 - 2.0 * f);
    hash(i) * (1.0 - u) + hash(i + 1.0) * u
}

fn align_up(value: i32, multiple: i32) -> i32 {
    let multiple = multiple.max(1);
    (value + multiple - 1) / multiple * multiple
}

// ------------------------------------------------------------------ canvas

/// A premultiplied BGRA pixel buffer with anti-aliased shape drawing.
struct Canvas<'a> {
    width: i32,
    height: i32,
    pixels: &'a mut [u8],
    /// Drawing stays inside this rectangle: x0, y0, x1, y1 (exclusive).
    clip: (i32, i32, i32, i32),
}

/// Signed distance to a rounded rectangle, negative inside.
#[inline]
fn rounded_rect_distance(
    px: f32,
    py: f32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
) -> f32 {
    let center_x = x + width / 2.0;
    let center_y = y + height / 2.0;
    let half_width = width / 2.0;
    let half_height = height / 2.0;
    let radius = radius.min(half_width).min(half_height).max(0.0);
    let qx = (px - center_x).abs() - (half_width - radius);
    let qy = (py - center_y).abs() - (half_height - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// A stroke piece of an icon: a line or a circular arc (angles in radians,
/// y down, the arc runs from `from` over `sweep` in increasing angle).
#[derive(Debug, Clone, Copy)]
enum Seg {
    Line(f32, f32, f32, f32),
    Arc(f32, f32, f32, f32, f32),
}

fn segment_distance(segment: &Seg, px: f32, py: f32) -> f32 {
    match *segment {
        Seg::Line(x0, y0, x1, y1) => {
            let vx = x1 - x0;
            let vy = y1 - y0;
            let length_squared = vx * vx + vy * vy;
            let t = if length_squared <= 0.0 {
                0.0
            } else {
                (((px - x0) * vx + (py - y0) * vy) / length_squared).clamp(0.0, 1.0)
            };
            (px - (x0 + vx * t)).hypot(py - (y0 + vy * t))
        }
        Seg::Arc(cx, cy, radius, from, sweep) => {
            let dx = px - cx;
            let dy = py - cy;
            let relative = (dy.atan2(dx) - from).rem_euclid(std::f32::consts::TAU);
            if relative <= sweep {
                (dx.hypot(dy) - radius).abs()
            } else {
                let to = from + sweep;
                let start = (cx + radius * from.cos() - px).hypot(cy + radius * from.sin() - py);
                let end = (cx + radius * to.cos() - px).hypot(cy + radius * to.sin() - py);
                start.min(end)
            }
        }
    }
}

fn segment_bounds(segment: &Seg) -> (f32, f32, f32, f32) {
    match *segment {
        Seg::Line(x0, y0, x1, y1) => (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)),
        Seg::Arc(cx, cy, radius, ..) => (cx - radius, cy - radius, cx + radius, cy + radius),
    }
}

/// A glyph mask from the system text renderer: coverage 0..255, the pen
/// starts `origin_x` pixels in, the baseline is `baseline` rows down.
#[derive(Debug)]
struct Mask {
    width: i32,
    height: i32,
    origin_x: i32,
    baseline: i32,
    coverage: Vec<u8>,
}

impl<'a> Canvas<'a> {
    fn wrap(width: i32, height: i32, pixels: &'a mut [u8]) -> Canvas<'a> {
        let width = width.max(1);
        let height = height.max(1);
        Canvas {
            width,
            height,
            pixels,
            clip: (0, 0, width, height),
        }
    }

    fn set_clip(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.clip = (
            (x0.floor() as i32).max(0),
            (y0.floor() as i32).max(0),
            (x1.ceil() as i32).min(self.width),
            (y1.ceil() as i32).min(self.height),
        );
    }

    fn reset_clip(&mut self) {
        self.clip = (0, 0, self.width, self.height);
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, color: [f32; 3], alpha: f32) {
        if alpha <= 0.0 || x < self.clip.0 || y < self.clip.1 || x >= self.clip.2 || y >= self.clip.3
        {
            return;
        }
        let alpha = alpha.min(1.0);
        let index = ((y * self.width + x) * 4) as usize;
        let inverse = 1.0 - alpha;
        for (offset, channel) in [(0usize, 2usize), (1, 1), (2, 0)] {
            let destination = self.pixels[index + offset] as f32 / 255.0;
            let value = color[channel] * alpha + destination * inverse;
            self.pixels[index + offset] = (value * 255.0 + 0.5) as u8;
        }
        let destination_alpha = self.pixels[index + 3] as f32 / 255.0;
        let out_alpha = alpha + destination_alpha * inverse;
        self.pixels[index + 3] = (out_alpha * 255.0 + 0.5) as u8;
    }

    /// Fills where `sdf` is negative, anti-aliased over one pixel.
    fn fill_sdf<F>(&mut self, bounds: (f32, f32, f32, f32), color: [f32; 3], alpha: f32, sdf: F)
    where
        F: Fn(f32, f32) -> f32,
    {
        if alpha <= 0.0 {
            return;
        }
        let x0 = (bounds.0.floor() as i32 - 1).max(self.clip.0);
        let y0 = (bounds.1.floor() as i32 - 1).max(self.clip.1);
        let x1 = (bounds.2.ceil() as i32 + 1).min(self.clip.2 - 1);
        let y1 = (bounds.3.ceil() as i32 + 1).min(self.clip.3 - 1);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let coverage = (0.5 - sdf(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend(x, y, color, coverage * alpha);
                }
            }
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: [f32; 3], alpha: f32) {
        self.fill_sdf(
            (cx - radius, cy - radius, cx + radius, cy + radius),
            color,
            alpha,
            move |px, py| (px - cx).hypot(py - cy) - radius,
        );
    }

    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, color: [f32; 3], alpha: f32) {
        let (cx, cy) = (x + width / 2.0, y + height / 2.0);
        let (hw, hh) = (width / 2.0, height / 2.0);
        self.fill_sdf((x, y, x + width, y + height), color, alpha, move |px, py| {
            ((px - cx).abs() - hw).max((py - cy).abs() - hh)
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn rounded_rect(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: [f32; 3],
        alpha: f32,
    ) {
        self.fill_sdf((x, y, x + width, y + height), color, alpha, move |px, py| {
            rounded_rect_distance(px, py, x, y, width, height, radius)
        });
    }

    /// A stroke centered on the outline of the given rounded rectangle.
    #[allow(clippy::too_many_arguments)]
    fn rounded_rect_stroke(
        &mut self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        stroke: f32,
        color: [f32; 3],
        alpha: f32,
    ) {
        let half = stroke / 2.0;
        self.fill_sdf(
            (x - stroke, y - stroke, x + width + stroke, y + height + stroke),
            color,
            alpha,
            move |px, py| rounded_rect_distance(px, py, x, y, width, height, radius).abs() - half,
        );
    }

    /// Strokes all pieces as one shape (round caps and joins, no double
    /// blending where pieces meet).
    fn stroke(&mut self, segments: &[Seg], width: f32, color: [f32; 3], alpha: f32) {
        let Some(first) = segments.first() else {
            return;
        };
        let mut bounds = segment_bounds(first);
        for segment in segments {
            let b = segment_bounds(segment);
            bounds = (bounds.0.min(b.0), bounds.1.min(b.1), bounds.2.max(b.2), bounds.3.max(b.3));
        }
        let half = width / 2.0;
        self.fill_sdf(
            (bounds.0 - width, bounds.1 - width, bounds.2 + width, bounds.3 + width),
            color,
            alpha,
            |px, py| {
                segments
                    .iter()
                    .map(|segment| segment_distance(segment, px, py))
                    .fold(f32::MAX, f32::min)
                    - half
            },
        );
    }

    /// A long open polyline (the Line style's trace) as one stroke. `stroke`
    /// tests every piece at every pixel of the whole box, too slow for a hundred
    /// pieces; here each piece only touches its own box and the coverage is the
    /// maximum over the pieces, so joints are not blended twice.
    fn polyline(&mut self, points: &[(f32, f32)], width: f32, color: [f32; 3], alpha: f32) {
        if points.len() < 2 || alpha <= 0.0 {
            return;
        }
        let half = width / 2.0;
        let reach = half + 1.0;
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in points {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let bx0 = ((x0 - reach).floor() as i32).max(self.clip.0);
        let by0 = ((y0 - reach).floor() as i32).max(self.clip.1);
        let bx1 = ((x1 + reach).ceil() as i32).min(self.clip.2 - 1);
        let by1 = ((y1 + reach).ceil() as i32).min(self.clip.3 - 1);
        if bx1 < bx0 || by1 < by0 {
            return;
        }
        let bw = (bx1 - bx0 + 1) as usize;
        let mut coverage = vec![0f32; bw * (by1 - by0 + 1) as usize];
        for pair in points.windows(2) {
            let segment = Seg::Line(pair[0].0, pair[0].1, pair[1].0, pair[1].1);
            let sx0 = ((pair[0].0.min(pair[1].0) - reach).floor() as i32).max(bx0);
            let sx1 = ((pair[0].0.max(pair[1].0) + reach).ceil() as i32).min(bx1);
            let sy0 = ((pair[0].1.min(pair[1].1) - reach).floor() as i32).max(by0);
            let sy1 = ((pair[0].1.max(pair[1].1) + reach).ceil() as i32).min(by1);
            for y in sy0..=sy1 {
                for x in sx0..=sx1 {
                    let d = segment_distance(&segment, x as f32 + 0.5, y as f32 + 0.5);
                    let c = (0.5 - (d - half)).clamp(0.0, 1.0);
                    let cell = &mut coverage[(y - by0) as usize * bw + (x - bx0) as usize];
                    if c > *cell {
                        *cell = c;
                    }
                }
            }
        }
        for y in by0..=by1 {
            for x in bx0..=bx1 {
                let c = coverage[(y - by0) as usize * bw + (x - bx0) as usize];
                if c > 0.0 {
                    self.blend(x, y, color, c * alpha);
                }
            }
        }
    }

    /// Draws a text mask in one color; `x`, `y` is the mask's top left.
    fn blit_mask(&mut self, mask: &Mask, x: i32, y: i32, color: [f32; 3], alpha: f32) {
        if alpha <= 0.003 {
            return;
        }
        for row in 0..mask.height {
            let py = y + row;
            if py < self.clip.1 || py >= self.clip.3 {
                continue;
            }
            let start = (row * mask.width) as usize;
            for column in 0..mask.width {
                let coverage = mask.coverage[start + column as usize];
                if coverage != 0 {
                    self.blend(x + column, py, color, alpha * coverage as f32 / 255.0);
                }
            }
        }
    }
}

/// Premultiplied pixels: scaling all four channels is a change of opacity.
fn fade(pixels: &mut [u8], opacity: f32) {
    let factor = (opacity.clamp(0.0, 1.0) * 256.0) as u32;
    for byte in pixels.iter_mut() {
        *byte = ((*byte as u32 * factor) >> 8) as u8;
    }
}

// ------------------------------------------------------------------ icons
// Lucide icons (ISC license) translated into lines and arcs on their 24 unit
// grid: check, clipboard, clipboard-check, rotate-ccw, clipboard-x, copy,
// terminal, wand-sparkles, pen-line, circle-alert, mic and sticky-note. Tiny corner
// arcs (radius about 1) are straight lines; nobody sees them at 13 px.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Glyph {
    Check,
    Clipboard,
    ClipboardCheck,
    Retry,
    ClipboardX,
    Copy,
    Terminal,
    Wand,
    Pen,
    Alert,
    Mic,
    /// The scratchpad, same icon as its sidebar entry.
    StickyNote,
}

fn icon_segments(glyph: Glyph) -> Vec<Seg> {
    use Seg::{Arc, Line};
    const DEG: f32 = std::f32::consts::PI / 180.0;
    let quarter = 90.0 * DEG;
    let clipboard = || {
        vec![
            // The clip on top: rect 8,2 to 16,6 with radius 1.
            Line(9.0, 2.0, 15.0, 2.0),
            Arc(15.0, 3.0, 1.0, 270.0 * DEG, quarter),
            Line(16.0, 3.0, 16.0, 5.0),
            Arc(15.0, 5.0, 1.0, 0.0, quarter),
            Line(15.0, 6.0, 9.0, 6.0),
            Arc(9.0, 5.0, 1.0, 90.0 * DEG, quarter),
            Line(8.0, 5.0, 8.0, 3.0),
            Arc(9.0, 3.0, 1.0, 180.0 * DEG, quarter),
            // The board: rect 4,4 to 20,22 with radius 2, open under the clip.
            Line(16.0, 4.0, 18.0, 4.0),
            Arc(18.0, 6.0, 2.0, 270.0 * DEG, quarter),
            Line(20.0, 6.0, 20.0, 20.0),
            Arc(18.0, 20.0, 2.0, 0.0, quarter),
            Line(18.0, 22.0, 6.0, 22.0),
            Arc(6.0, 20.0, 2.0, 90.0 * DEG, quarter),
            Line(4.0, 20.0, 4.0, 6.0),
            Arc(6.0, 6.0, 2.0, 180.0 * DEG, quarter),
            Line(6.0, 4.0, 8.0, 4.0),
        ]
    };
    match glyph {
        // Short stroke first, so the drawn-in check moves like a hand.
        Glyph::Check => vec![Line(4.0, 12.0, 9.0, 17.0), Line(9.0, 17.0, 20.0, 6.0)],
        Glyph::Clipboard => clipboard(),
        Glyph::ClipboardCheck => {
            let mut segments = clipboard();
            segments.push(Line(9.0, 14.0, 11.0, 16.0));
            segments.push(Line(11.0, 16.0, 15.0, 12.0));
            segments
        }
        Glyph::Retry => vec![
            // Three quarters of a circle plus the bend into the arrow tail.
            Arc(12.0, 12.0, 9.0, 223.0 * DEG, 317.0 * DEG),
            Line(5.26, 5.74, 3.0, 8.0),
            Line(3.0, 3.0, 3.0, 8.0),
            Line(3.0, 8.0, 8.0, 8.0),
        ],
        Glyph::ClipboardX => {
            let mut segments = clipboard();
            segments.push(Line(15.0, 11.0, 9.0, 17.0));
            segments.push(Line(9.0, 11.0, 15.0, 17.0));
            segments
        }
        Glyph::Copy => vec![
            // The back sheet: M4 16 c... V4 ... h10 ... 2 2.
            Arc(4.0, 14.0, 2.0, 90.0 * DEG, quarter),
            Line(2.0, 14.0, 2.0, 4.0),
            Arc(4.0, 4.0, 2.0, 180.0 * DEG, quarter),
            Line(4.0, 2.0, 14.0, 2.0),
            Arc(14.0, 4.0, 2.0, 270.0 * DEG, quarter),
            // The front sheet: rect 8,8 14x14 radius 2.
            Line(10.0, 8.0, 20.0, 8.0),
            Arc(20.0, 10.0, 2.0, 270.0 * DEG, quarter),
            Line(22.0, 10.0, 22.0, 20.0),
            Arc(20.0, 20.0, 2.0, 0.0, quarter),
            Line(20.0, 22.0, 10.0, 22.0),
            Arc(10.0, 20.0, 2.0, 90.0 * DEG, quarter),
            Line(8.0, 20.0, 8.0, 10.0),
            Arc(10.0, 10.0, 2.0, 180.0 * DEG, quarter),
        ],
        Glyph::Terminal => vec![
            Line(4.0, 5.0, 10.0, 11.0),
            Line(10.0, 11.0, 4.0, 17.0),
            Line(12.0, 19.0, 20.0, 19.0),
        ],
        Glyph::Wand => vec![
            // The wand: a long rounded bar from top right to bottom left.
            Line(21.64, 3.64, 20.36, 2.36),
            Arc(19.5, 3.211, 1.21, 224.7 * DEG, 90.6 * DEG),
            Line(18.64, 2.36, 2.36, 18.64),
            Arc(3.211, 19.5, 1.21, 134.7 * DEG, 90.6 * DEG),
            Line(2.36, 20.36, 3.64, 21.64),
            Arc(4.5, 20.803, 1.2, 44.2 * DEG, 91.6 * DEG),
            Line(5.36, 21.64, 21.64, 5.36),
            Arc(20.803, 4.5, 1.2, 314.2 * DEG, 91.6 * DEG),
            // The joint and the sparkles.
            Line(14.0, 7.0, 17.0, 10.0),
            Line(5.0, 6.0, 5.0, 10.0),
            Line(19.0, 14.0, 19.0, 18.0),
            Line(10.0, 2.0, 10.0, 4.0),
            Line(7.0, 8.0, 3.0, 8.0),
            Line(21.0, 16.0, 17.0, 16.0),
            Line(11.0, 3.0, 9.0, 3.0),
        ],
        Glyph::Pen => vec![
            // The pen: round end top right, the tip bottom left.
            Arc(17.877, 5.123, 2.1228, 225.0 * DEG, 180.0 * DEG),
            Line(19.378, 6.624, 7.368, 18.635),
            Line(7.368, 18.635, 6.513, 19.141),
            Line(6.513, 19.141, 3.641, 19.979),
            Line(3.641, 19.979, 3.021, 19.359),
            Line(3.021, 19.359, 3.859, 16.487),
            Line(3.859, 16.487, 4.365, 15.633),
            Line(4.365, 15.633, 16.376, 3.622),
            // The line it writes.
            Line(12.0, 20.0, 21.0, 20.0),
        ],
        Glyph::Alert => vec![
            Arc(12.0, 12.0, 10.0, 270.0 * DEG, 360.0 * DEG),
            Line(12.0, 8.0, 12.0, 12.0),
            Line(12.0, 16.0, 12.01, 16.0),
        ],
        Glyph::Mic => vec![
            Arc(12.0, 5.0, 3.0, 180.0 * DEG, 180.0 * DEG),
            Line(15.0, 5.0, 15.0, 12.0),
            Arc(12.0, 12.0, 3.0, 0.0, 180.0 * DEG),
            Line(9.0, 12.0, 9.0, 5.0),
            Line(19.0, 10.0, 19.0, 12.0),
            Arc(12.0, 12.0, 7.0, 0.0, 180.0 * DEG),
            Line(5.0, 12.0, 5.0, 10.0),
            Line(12.0, 19.0, 12.0, 22.0),
        ],
        Glyph::StickyNote => vec![
            // The sheet clockwise from the top left (M16 3H5 ... V8Z), so it draws in
            // like a pen: along the top, down the folded corner, round the bottom.
            Line(5.0, 3.0, 16.0, 3.0),
            Line(16.0, 3.0, 21.0, 8.0),
            Line(21.0, 8.0, 21.0, 19.0),
            Arc(19.0, 19.0, 2.0, 0.0, quarter),
            Line(19.0, 21.0, 5.0, 21.0),
            Arc(5.0, 19.0, 2.0, 90.0 * DEG, quarter),
            Line(3.0, 19.0, 3.0, 5.0),
            Arc(5.0, 5.0, 2.0, 180.0 * DEG, quarter),
            // The fold: M15 3v4a2 2 0 0 0 2 2h4, drawn from its end.
            Line(21.0, 9.0, 17.0, 9.0),
            Arc(17.0, 7.0, 2.0, 90.0 * DEG, quarter),
            Line(15.0, 7.0, 15.0, 3.0),
        ],
    }
}

/// Draws a glyph into the square at `x`, `y` with side `size`.
#[allow(clippy::too_many_arguments)]
fn draw_icon(
    canvas: &mut Canvas,
    glyph: Glyph,
    x: f32,
    y: f32,
    size: f32,
    stroke: f32,
    color: [f32; 3],
    alpha: f32,
) {
    draw_icon_part(canvas, glyph, x, y, size, stroke, color, alpha, 1.0);
}

fn segment_length(segment: &Seg) -> f32 {
    match *segment {
        Seg::Line(x0, y0, x1, y1) => (x1 - x0).hypot(y1 - y0),
        Seg::Arc(_, _, radius, _, sweep) => radius * sweep,
    }
}

/// The first `progress` (0..1) of a stroke path, cut by length.
fn trim_segments(segments: Vec<Seg>, progress: f32) -> Vec<Seg> {
    if progress >= 1.0 {
        return segments;
    }
    let total: f32 = segments.iter().map(segment_length).sum();
    let mut left = total * progress.max(0.0);
    let mut out = Vec::new();
    for segment in segments {
        if left <= 0.0 {
            break;
        }
        let length = segment_length(&segment);
        if left >= length {
            out.push(segment);
            left -= length;
            continue;
        }
        let k = left / length.max(1e-6);
        out.push(match segment {
            Seg::Line(x0, y0, x1, y1) => Seg::Line(x0, y0, lerp(x0, x1, k), lerp(y0, y1, k)),
            Seg::Arc(cx, cy, radius, from, sweep) => Seg::Arc(cx, cy, radius, from, sweep * k),
        });
        break;
    }
    out
}

/// A glyph drawn up to `progress` of its stroke length (1 = whole).
#[allow(clippy::too_many_arguments)]
fn draw_icon_part(
    canvas: &mut Canvas,
    glyph: Glyph,
    x: f32,
    y: f32,
    size: f32,
    stroke: f32,
    color: [f32; 3],
    alpha: f32,
    progress: f32,
) {
    if alpha <= 0.005 || progress <= 0.0 {
        return;
    }
    let k = size / 24.0;
    let segments: Vec<Seg> = trim_segments(icon_segments(glyph), progress)
        .into_iter()
        .map(|segment| match segment {
            Seg::Line(x0, y0, x1, y1) => Seg::Line(x + x0 * k, y + y0 * k, x + x1 * k, y + y1 * k),
            Seg::Arc(cx, cy, radius, from, sweep) => {
                Seg::Arc(x + cx * k, y + cy * k, radius * k, from, sweep)
            }
        })
        .collect();
    canvas.stroke(&segments, stroke, color, alpha);
}

// ------------------------------------------------------------------ text

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Font {
    /// The transcript: system UI sans, regular.
    Text = 0,
    /// Tags and the chip: monospace, regular, with letter spacing.
    Tag = 1,
    /// Key cap labels in hints: the transcript face, smaller.
    Key = 2,
}

/// The platform text renderer. Sizes are physical pixels.
trait TextRaster {
    /// Font sizes for the next frames; a change drops every cached glyph.
    fn configure(&mut self, text_px: f32, tag_px: f32, tag_extra: f32, key_px: f32);
    /// Advance width (the tag font without the trailing letter spacing).
    fn advance(&mut self, font: Font, text: &str) -> f32;
    /// Coverage mask of `text`, cached.
    fn mask(&mut self, font: Font, text: &str) -> Option<Rc<Mask>>;
}

/// Sizes for one frame. `s` turns design units into physical pixels; text and
/// tags have a floor so a small pill stays legible, `tk` and `gk` are how much
/// bigger than the design they get (1 when there is no floor).
#[derive(Debug, Clone, Copy)]
struct Metrics {
    s: f32,
    tk: f32,
    gk: f32,
    /// Key caps: how much bigger than the design (floor like the tag).
    kk: f32,
    text_px: f32,
    tag_px: f32,
    tag_extra: f32,
    key_px: f32,
    /// Hairline width: never below one physical pixel.
    hair: f32,
    /// Colors of the active style.
    pal: Palette,
}

impl Metrics {
    fn new(dpi: f32, user: f32) -> Metrics {
        let s = (dpi * user).max(0.1);
        let text_px = (TEXT_FONT * s).max(MIN_TEXT_DIP * dpi).round().max(1.0);
        let tag_px = (TAG_FONT * s).max(MIN_TAG_DIP * dpi).round().max(1.0);
        let key_px = (KEY_FONT * s).max(MIN_TAG_DIP * dpi).round().max(1.0);
        Metrics {
            s,
            tk: text_px / (TEXT_FONT * s),
            gk: tag_px / (TAG_FONT * s),
            kk: key_px / (KEY_FONT * s),
            text_px,
            tag_px,
            tag_extra: (TAG_SPACING * tag_px / TAG_FONT).round().max(1.0),
            key_px,
            hair: s.max(1.0),
            pal: HALFTONE_PALETTE,
        }
    }

    /// Hands the font sizes of this frame to the text renderer.
    fn configure(&self, raster: &mut dyn TextRaster) {
        raster.configure(self.text_px, self.tag_px, self.tag_extra, self.key_px);
    }
}

#[derive(Debug, Clone, PartialEq)]
struct TagSpec {
    key: &'static str,
    text: String,
    glyph: Option<Glyph>,
    error: bool,
}

impl TagSpec {
    fn new(key: &'static str, text: &str, glyph: Option<Glyph>, error: bool) -> TagSpec {
        TagSpec {
            key,
            text: text.to_string(),
            glyph,
            error,
        }
    }
}

/// Tag box width in design units.
fn tag_width(spec: &TagSpec, m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    let text = raster.advance(Font::Tag, &spec.text) / m.s;
    let glyph = if spec.glyph.is_some() {
        (GLYPH + GLYPH_GAP) * m.gk
    } else {
        0.0
    };
    (2.0 * TAG_PAD * m.gk + glyph + text).round()
}

/// Width of the finished badge (icon, gap, label) in design units.
fn badge_width(spec: &TagSpec, m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    (GLYPH + GLYPH_GAP) * m.gk + raster.advance(Font::Tag, &spec.text) / m.s
}

/// A hint in lines no wider than `max` pixels (transcript font), broken on whole words;
/// a word wider than a line is split. Beyond `HINT_MAX_LINES` the last line ends in an
/// ellipsis, so a hint never runs out of the pill.
fn wrap_hint(text: &str, max: f32, raster: &mut dyn TextRaster) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let joined = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if raster.advance(Font::Text, &joined) <= max {
            current = joined;
            continue;
        }
        if !current.is_empty() {
            lines.push(std::mem::take(&mut current));
        }
        for c in word.chars() {
            let mut next = current.clone();
            next.push(c);
            if !current.is_empty() && raster.advance(Font::Text, &next) > max {
                lines.push(std::mem::replace(&mut current, c.to_string()));
            } else {
                current = next;
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.len() > HINT_MAX_LINES {
        lines.truncate(HINT_MAX_LINES);
        if let Some(last) = lines.last_mut() {
            let mut kept = last.trim_end().to_string();
            loop {
                let candidate = format!("{}\u{2026}", kept.trim_end());
                if kept.is_empty() || raster.advance(Font::Text, &candidate) <= max {
                    *last = candidate;
                    break;
                }
                kept.pop();
            }
        }
    }
    lines
}

/// Width of a hint (icon, gap, widest line) in design units.
fn hint_width(lines: &[String], m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    let widest = lines
        .iter()
        .map(|line| raster.advance(Font::Text, line))
        .fold(0.0, f32::max);
    (HINT_ICON + HINT_GAP) * m.tk + widest / m.s
}

/// Inline chip width in design units.
fn chip_width(m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    (2.0 * CHIP_PAD + GLYPH + 3.0) * m.gk + raster.advance(Font::Tag, CHIP_TEXT) / m.s
}

// ------------------------------------------------------------------ model

/// A value that eases toward its target (exponential, time constant in s).
#[derive(Debug, Clone, Copy)]
struct Tween {
    v: f32,
    t: f32,
}

impl Tween {
    const fn new(v: f32) -> Tween {
        Tween { v, t: v }
    }

    fn set(&mut self, v: f32) {
        self.v = v;
        self.t = v;
    }

    fn step(&mut self, dt: f32, tau: f32, eps: f32) {
        if tau <= 0.0 {
            self.v = self.t;
            return;
        }
        self.v += (self.t - self.v) * (1.0 - (-dt / tau).exp());
        if (self.t - self.v).abs() < eps {
            self.v = self.t;
        }
    }

    fn settled(&self) -> bool {
        self.v == self.t
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Idle,
    Rec,
    Process,
    Done,
    Error,
}

/// One label on the tag. A new label waits until the old one has mostly
/// faded, then slides up into place.
struct Label {
    spec: TagSpec,
    a: Tween,
    y: Tween,
    wait: f32,
    out: bool,
}

/// One piece of laid out text, in design units relative to the text area.
#[derive(Debug, Clone, Default)]
struct Placed {
    text: String,
    chip: bool,
    x: f32,
    line: usize,
    alpha: f32,
    /// The chip rises into place while it fades in.
    rise: f32,
    muted: bool,
}

#[derive(Debug, Clone, Default)]
struct TextModel {
    items: Vec<Placed>,
    lines: usize,
    /// Typing cursor: x and line.
    cursor: Option<(f32, usize)>,
}

/// The live transcript as it types itself in.
#[derive(Debug, Default)]
struct Live {
    /// Last text from the pipeline, unmarked.
    raw: String,
    /// The text with the spoken clipboard command replaced by `CHIP_CHAR`.
    chars: Vec<char>,
    /// Characters shown so far.
    typed: f32,
    last_char_at: f32,
    /// Chips already shown: character index and when they appeared.
    chips: Vec<(usize, f32)>,
    /// Bumped whenever `chars` changes.
    version: u64,
    /// The last layout and what it was made from (version, typed, width,
    /// scale), reused while nothing changed: a long hands-free transcript is
    /// not wrapped again on every frame.
    cache: Option<((u64, usize, u32, u32), TextModel)>,
    /// Styles with a wide transcript panel: the typed text already fills a line.
    wide: bool,
}

struct Model {
    w: Tween,
    row_h: Tween,
    lines: Tween,
    text_a: Tween,
    x_a: Tween,
    tag_a: Tween,
    tag_w: Tween,
    tag_space: Tween,
    rec: Tween,
    process: Tween,
    done: Tween,
    err: Tween,
    acc: Tween,
    presence: Tween,
    lift: Tween,
    labels: Vec<Label>,
    tag_key: Option<&'static str>,
    space_full: f32,
    hist: Vec<f32>,
    head: usize,
    hist_acc: f32,
    level: f32,
    clock: f32,
    phase_t: f32,
    look: Look,
    shown: bool,
    reduced: bool,
    acc_color: [f32; 3],
    live: Live,
    text: Option<TextModel>,
    error: Option<(String, bool)>,
    done_tag: Option<DoneTag>,
    /// The wrapped lines of a hint badge (`DoneTag::is_hint`, classic style).
    hint: Vec<String>,
    mode: PillMode,
    /// The mode of the recording that turned into the current processing: the scratchpad
    /// keeps naming itself while it writes. A retry starts processing from idle or an
    /// error and writes as usual.
    process_mode: PillMode,
    /// The look this model is drawn in (set by the driver every frame).
    style: PillStyle,
    /// Whole-pill styles: 1 while a word or hint holds the pill, the meter folds away.
    fold: Tween,
    /// Whole-pill styles: the words and hints on screen (`pill/words.rs`).
    whole: words::State,
}

impl Model {
    fn new(reduced: bool) -> Model {
        Model {
            w: Tween::new(IDLE_WIDTH * APPEAR_FROM),
            row_h: Tween::new(IDLE_HEIGHT * APPEAR_FROM),
            lines: Tween::new(0.0),
            text_a: Tween::new(0.0),
            x_a: Tween::new(0.0),
            tag_a: Tween::new(0.0),
            tag_w: Tween::new(34.0),
            tag_space: Tween::new(0.0),
            rec: Tween::new(0.0),
            process: Tween::new(0.0),
            done: Tween::new(0.0),
            err: Tween::new(0.0),
            acc: Tween::new(0.0),
            presence: Tween::new(0.0),
            lift: Tween::new(if reduced { 0.0 } else { DROP }),
            labels: Vec::new(),
            tag_key: None,
            space_full: 1.0,
            hist: vec![0.0; HISTORY],
            head: 0,
            hist_acc: 0.0,
            level: 0.0,
            clock: 0.0,
            phase_t: 0.0,
            look: Look::Idle,
            shown: false,
            reduced,
            acc_color: CREAM,
            live: Live::default(),
            text: None,
            error: None,
            done_tag: None,
            hint: Vec::new(),
            mode: PillMode::Dictate,
            process_mode: PillMode::Dictate,
            style: PillStyle::Halftone,
            fold: Tween::new(0.0),
            whole: words::State::default(),
        }
    }

    /// Moves the targets to what `state` should look like.
    fn sync(
        &mut self,
        state: &PillState,
        m: &Metrics,
        raster: &mut dyn TextRaster,
        phrase: &dyn Fn() -> String,
    ) {
        let shown = !matches!(state, PillState::Hidden);
        if shown && !self.shown && self.presence.v < 0.05 && !self.reduced {
            // Appearing: grow out of a small capsule just below the resting spot.
            self.w.set(IDLE_WIDTH * APPEAR_FROM);
            self.row_h.set(IDLE_HEIGHT * APPEAR_FROM);
            self.lift.set(DROP);
        }
        if matches!(state, PillState::Done { .. }) && !self.shown && self.presence.v < 0.05 {
            // A badge that comes up on its own (the clipboard command hint) has no
            // meter to fold away: start folded.
            self.done.set(1.0);
            self.fold.set(1.0);
        }
        self.shown = shown;

        let look = match state {
            PillState::Hidden => self.look,
            PillState::Idle | PillState::Done { tag: None } => Look::Idle,
            PillState::Recording { .. } => Look::Rec,
            PillState::Processing => Look::Process,
            PillState::Error { .. } => Look::Error,
            PillState::Done { .. } => Look::Done,
        };
        if look != self.look {
            if look == Look::Rec {
                self.live = Live::default();
                self.text = None;
                self.whole.start_mode();
            }
            if look == Look::Process {
                self.process_mode = if self.look == Look::Rec { self.mode } else { PillMode::Dictate };
            }
            self.phase_t = 0.0;
            self.look = look;
        }
        match state {
            PillState::Recording {
                level,
                live_text,
                mode,
            } => {
                self.level = level.clamp(0.0, 1.0);
                if *mode != self.mode {
                    // A push-to-talk press that grew into the forge chord names it again.
                    self.whole.start_mode();
                }
                self.mode = *mode;
                self.set_live(live_text, phrase);
            }
            PillState::Error { message, retry } => {
                self.error = Some((message.clone(), *retry));
            }
            PillState::Done { tag: Some(tag) } => self.done_tag = Some(*tag),
            _ => {}
        }

        self.rec.t = if look == Look::Rec { 1.0 } else { 0.0 };
        self.process.t = if look == Look::Process { 1.0 } else { 0.0 };
        self.done.t = if look == Look::Done { 1.0 } else { 0.0 };
        self.err.t = if look == Look::Error { 1.0 } else { 0.0 };
        let skin = skin_color();
        self.acc.t = if look == Look::Rec && skin.is_some() {
            1.0
        } else {
            0.0
        };
        if let Some(color) = skin {
            self.acc_color = color;
        }
        self.presence.t = if shown { 1.0 } else { 0.0 };
        self.lift.t = if shown || self.reduced { 0.0 } else { DROP };

        if self.style.renderer().whole_pill() {
            words::sync(self, m, raster);
            return;
        }
        // Classic: a side tag, uppercase badges and hint text; no whole-pill words.
        self.fold.t = 0.0;
        self.whole.layers.clear();

        let spec = self.tag_spec();
        let spec_width = spec.as_ref().map(|spec| tag_width(spec, m, raster));
        let hint = look == Look::Done && self.done_tag.is_some_and(DoneTag::is_hint);
        if hint {
            let max = self.style.renderer().hint_max_text() * m.tk * m.s;
            self.hint = wrap_hint(&self.done_spec().text, max, raster);
        }
        let badge = (look == Look::Done).then(|| {
            if hint {
                hint_width(&self.hint, m, raster)
            } else {
                badge_width(&self.done_spec(), m, raster)
            }
        });
        let glyph = matches!(look, Look::Rec | Look::Process | Look::Error);
        let big = look != Look::Idle;
        // Room for the cancel glyph, a little meter and the tag: a long tag
        // on a small pill (text floor) widens the pill instead of covering it.
        let (left, right) = self.style.renderer().row_ends(m, look);
        let needed = spec_width.map_or(0.0, |width| left + 2.0 * PITCH + TAG_GAP + width + right);
        // Done closes around the centered badge.
        self.w.t = match badge {
            Some(width) => (width + 2.0 * DONE_PAD).round(),
            None if big => PILL_WIDTH.max(needed),
            None => IDLE_WIDTH,
        };
        // Some styles widen with the live transcript (the classic panel grew up
        // to 440 units, then wrapped).
        let max = self.style.renderer().live_max_width();
        if look == Look::Rec && max > self.w.t && !self.live.chars.is_empty() {
            let natural = self.live_line_width(m, raster, max);
            self.w.t = self.w.t.max(natural.round());
        }
        self.row_h.t = match look {
            // A hint is as tall as the recording pill, plus a line per wrapped line.
            Look::Done if hint => {
                PILL_HEIGHT + (self.hint.len().max(1) - 1) as f32 * LINE_HEIGHT * m.tk
            }
            Look::Done => DONE_HEIGHT,
            Look::Idle => IDLE_HEIGHT,
            _ => PILL_HEIGHT,
        };
        self.x_a.t = if glyph { 1.0 } else { 0.0 };
        self.set_tag(spec, spec_width.unwrap_or(0.0));
    }

    fn tag_spec(&self) -> Option<TagSpec> {
        let spec = |key, text: &str, glyph, error| Some(TagSpec::new(key, text, glyph, error));
        match self.look {
            // A plain dictation has no tag: the meter is the whole message.
            // Done shows its badge in the middle instead (`done_spec`).
            Look::Idle | Look::Done => None,
            Look::Rec => match self.mode {
                PillMode::Dictate => None,
                PillMode::Command => spec("command", "COMMAND", None, false),
                PillMode::Forge => spec("forge", "PROMPT FORGE", None, false),
                PillMode::Scratchpad => spec("scratchpad", "SCRATCHPAD", None, false),
            },
            // The scratchpad tag stays while its text is written: same key, no swap.
            Look::Process if self.process_mode == PillMode::Scratchpad => {
                spec("scratchpad", "SCRATCHPAD", None, false)
            }
            Look::Process => spec("writing", "WRITING", None, false),
            Look::Error => {
                if self.error.as_ref().is_some_and(|(_, retry)| *retry) {
                    spec("retry", "CLICK TO RETRY", Some(Glyph::Retry), true)
                } else {
                    spec("error", "ERROR", None, true)
                }
            }
        }
    }

    /// The centered badge of a finished dictation: what happened to the text.
    fn done_spec(&self) -> TagSpec {
        match self.done_tag {
            Some(DoneTag::Clipboard) => {
                TagSpec::new("clipboard", "CLIPBOARD", Some(Glyph::ClipboardCheck), false)
            }
            Some(DoneTag::Copied) => TagSpec::new("copied", "COPIED", Some(Glyph::Clipboard), false),
            Some(DoneTag::NotPasted) => TagSpec::new("not-pasted", &not_pasted_text(), Some(Glyph::Clipboard), false),
            Some(DoneTag::SayClipboard) => TagSpec::new("say-clipboard", &say_hint_text(), Some(Glyph::Clipboard), false),
            Some(DoneTag::Scratchpad) => TagSpec::new("added", "ADDED", Some(Glyph::Check), false),
            _ => TagSpec::new("pasted", "PASTED", Some(Glyph::Check), false),
        }
    }

    /// The tag box only grows into room the meter already gave up; labels
    /// cross-fade with a little vertical travel.
    fn set_tag(&mut self, spec: Option<TagSpec>, width: f32) {
        let Some(spec) = spec else {
            self.tag_a.t = 0.0;
            self.tag_space.t = 0.0;
            self.tag_key = None;
            for label in &mut self.labels {
                label.a.t = 0.0;
            }
            return;
        };
        if self.tag_a.v < 0.04 {
            self.tag_w.set(width);
            self.labels.clear();
            self.tag_key = None;
        }
        self.tag_a.t = 1.0;
        self.tag_w.t = width;
        self.tag_space.t = width + TAG_GAP;
        self.space_full = width + TAG_GAP;
        if self.tag_key == Some(spec.key) {
            if let Some(last) = self.labels.last_mut() {
                last.spec = spec;
            }
            return;
        }
        let swap = !self.labels.is_empty();
        let travel = if self.reduced { 0.0 } else { 4.0 };
        for label in &mut self.labels {
            label.a.t = 0.0;
            label.y.t = -travel;
            label.out = true;
        }
        self.tag_key = Some(spec.key);
        self.labels.push(Label {
            spec,
            a: Tween { v: 0.0, t: 1.0 },
            y: Tween { v: travel, t: 0.0 },
            wait: if swap { 0.09 } else { 0.0 },
            out: false,
        });
    }

    fn set_live(&mut self, raw: &str, phrase: &dyn Fn() -> String) {
        if raw == self.live.raw {
            return;
        }
        self.live.raw = raw.to_string();
        let marked = if raw.trim().is_empty() {
            String::new()
        } else {
            crate::polish::mark_clipboard(raw, &phrase())
                .0
                .replace(crate::polish::CLIP_TOKEN, &CHIP_CHAR.to_string())
        };
        let chars: Vec<char> = marked.chars().collect();
        // The transcriber re-hears the whole window on every tick and often
        // revises early words ("bei" becomes "Bei"). What is already on screen
        // stays on screen and changes in place; only text beyond it types in.
        // Retyping from the first change made the whole transcript animate
        // again after a pause.
        self.live.typed = self.live.typed.min(chars.len() as f32);
        self.live.chips.retain(|(index, _)| chars.get(*index) == Some(&CHIP_CHAR));
        // A chip that appears inside the shown part fades in where it lands.
        let shown = self.live.typed.floor() as usize;
        for (index, c) in chars.iter().enumerate().take(shown) {
            if *c == CHIP_CHAR && !self.live.chips.iter().any(|(i, _)| *i == index) {
                self.live.chips.push((index, self.clock));
            }
        }
        self.live.chars = chars;
        self.live.version += 1;
    }

    /// Width the typed transcript needs on one line (padding included), capped at
    /// `max`; once a line is full it stays full for this recording.
    fn live_line_width(&mut self, m: &Metrics, raster: &mut dyn TextRaster, max: f32) -> f32 {
        if self.live.wide {
            return max;
        }
        let typed = (self.live.typed.floor() as usize).min(self.live.chars.len());
        let text: String = self.live.chars[..typed].iter().filter(|c| **c != CHIP_CHAR).collect();
        let chips = self.live.chars[..typed].iter().filter(|c| **c == CHIP_CHAR).count() as f32;
        // The space before a chip counts; a trailing space of plain text does not.
        let text = if chips > 0.0 { text.as_str() } else { text.trim_end() };
        let width = raster.advance(Font::Text, text) / m.s
            + chips * (chip_width(m, raster) + 3.0 * m.tk)
            + 2.0 * PAD_X
            + 1.0;
        if width >= max {
            self.live.wide = true;
            return max;
        }
        width
    }

    /// Lays out the transcript or the error text and sets the line targets.
    fn layout_text(&mut self, m: &Metrics, raster: &mut dyn TextRaster) {
        let text_width = self.w.t - 2.0 * PAD_X;
        match self.look {
            Look::Rec => {
                let key = (
                    self.live.version,
                    self.live.typed.floor() as usize,
                    text_width.to_bits(),
                    m.text_px.to_bits() ^ m.s.to_bits(),
                );
                let fading_chip = self.live.chips.iter().any(|(_, at)| self.clock - at < 0.35);
                let model = match &self.live.cache {
                    Some((cached, model)) if *cached == key && !fading_chip => model.clone(),
                    _ => {
                        let model = self.layout_live(m, raster, text_width);
                        self.live.cache = Some((key, model.clone()));
                        model
                    }
                };
                let lines = model.lines;
                if lines > 0 {
                    self.text = Some(model);
                    self.text_a.t = 1.0;
                } else {
                    self.text_a.t = 0.0;
                }
                self.lines.t = lines as f32;
            }
            // Whole-pill styles say the error as a hint sentence (`words`), not above the row.
            Look::Error if !self.style.renderer().whole_pill() => {
                let (message, retry) = self.error.clone().unwrap_or_default();
                let model = layout_error(&message, retry, m, raster, text_width);
                self.lines.t = model.lines as f32;
                self.text_a.t = if model.lines > 0 { 1.0 } else { 0.0 };
                self.text = Some(model);
            }
            _ => {
                self.text_a.t = 0.0;
                // The words fade first, then the surface sinks, so no line is
                // ever cut by the shrinking edge.
                if self.text_a.v < 0.3 {
                    self.lines.t = 0.0;
                }
            }
        }
    }

    /// Word wrap on whole words (a word being typed never jumps lines when it
    /// completes); only typed characters are placed.
    fn layout_live(&self, m: &Metrics, raster: &mut dyn TextRaster, text_width: f32) -> TextModel {
        let s = m.s;
        let chars = &self.live.chars;
        let typed = self.live.typed.floor() as usize;
        let space = raster.advance(Font::Text, " ") / s;
        let chip = chip_width(m, raster);
        let chip_gap = 3.0 * m.tk;
        let mut out = TextModel::default();
        let (mut x, mut line) = (0.0f32, 0usize);
        let mut index = 0usize;
        while index < chars.len() {
            if chars[index].is_whitespace() {
                index += 1;
                continue;
            }
            let start = index;
            while index < chars.len() && !chars[index].is_whitespace() {
                index += 1;
            }
            let end = index;
            if typed <= start {
                break;
            }
            // Runs of text and single chips inside the word.
            let mut pieces: Vec<(usize, usize, bool)> = Vec::new();
            let mut p = start;
            while p < end {
                if chars[p] == CHIP_CHAR {
                    pieces.push((p, p + 1, true));
                    p += 1;
                } else {
                    let first = p;
                    while p < end && chars[p] != CHIP_CHAR {
                        p += 1;
                    }
                    pieces.push((first, p, false));
                }
            }
            let widths: Vec<f32> = pieces
                .iter()
                .map(|&(a, b, is_chip)| {
                    if is_chip {
                        chip
                    } else {
                        raster.advance(Font::Text, &chars[a..b].iter().collect::<String>()) / s
                    }
                })
                .collect();
            let word_width = widths.iter().sum::<f32>()
                + chip_gap * pieces.len().saturating_sub(1) as f32;
            if x > 0.0 && x + word_width > text_width {
                x = 0.0;
                line += 1;
            }
            let mut px = x;
            for (&(a, b, is_chip), &width) in pieces.iter().zip(&widths) {
                if typed <= a {
                    break;
                }
                if is_chip {
                    let alpha = if self.reduced {
                        1.0
                    } else {
                        self.live
                            .chips
                            .iter()
                            .find(|(i, _)| *i == a)
                            .map_or(0.0, |(_, at)| smooth((self.clock - at) / 0.3))
                    };
                    out.items.push(Placed {
                        chip: true,
                        x: px,
                        line,
                        alpha,
                        rise: 2.0 * (1.0 - alpha),
                        ..Placed::default()
                    });
                    out.cursor = Some((px + width + 2.0, line));
                } else {
                    let shown = typed.min(b) - a;
                    let text: String = chars[a..a + shown].iter().collect();
                    let shown_width = if shown == b - a {
                        width
                    } else {
                        raster.advance(Font::Text, &text) / s
                    };
                    out.cursor = Some((px + shown_width, line));
                    out.items.push(Placed {
                        text,
                        x: px,
                        line,
                        alpha: 1.0,
                        ..Placed::default()
                    });
                }
                px += width + chip_gap;
            }
            x += word_width + space;
            if typed < end {
                break;
            }
        }
        out.lines = if out.items.is_empty() { 0 } else { line + 1 };
        // Lines far above the visible ones never show again: drop them, so a
        // long hands-free transcript stays cheap to keep and draw.
        let keep_from = out.lines.saturating_sub(MAX_LINES as usize + 2);
        out.items.retain(|item| item.line >= keep_from);
        out
    }

    fn step(&mut self, dt: f32) {
        let raw = dt.clamp(0.0, 1.0);
        let dt = dt.clamp(0.0, 0.05);
        self.clock += raw;
        self.phase_t += raw;
        let rm = self.reduced;
        let geometry = if rm { 0.0 } else { 0.075 };
        self.w.step(dt, geometry, 0.02);
        self.row_h.step(dt, geometry, 0.02);
        self.lines.step(dt, if rm { 0.0 } else { 0.085 }, 0.002);
        let text_tau = if self.text_a.t > self.text_a.v { 0.09 } else { 0.05 };
        self.text_a.step(dt, text_tau, 0.002);
        self.x_a.step(dt, 0.07, 0.002);
        self.tag_a.step(dt, 0.07, 0.002);
        self.tag_w.step(dt, if rm { 0.0 } else { 0.07 }, 0.02);
        self.tag_space.step(dt, if rm { 0.0 } else { 0.08 }, 0.02);
        for tween in [
            &mut self.rec,
            &mut self.process,
            &mut self.done,
            &mut self.err,
            &mut self.acc,
            &mut self.fold,
        ] {
            tween.step(dt, 0.12, 0.002);
        }
        self.whole.step(raw, self.clock);
        let presence_tau = if self.shown { 0.06 } else { 0.045 };
        self.presence.step(dt, presence_tau, 0.004);
        self.lift.step(dt, if rm { 0.0 } else { 0.07 }, 0.01);
        for label in &mut self.labels {
            if label.wait > 0.0 {
                label.wait -= dt;
                continue;
            }
            label.a.step(dt, if label.out { 0.035 } else { 0.06 }, 0.004);
            label.y.step(dt, if rm { 0.0 } else { 0.07 }, 0.01);
        }
        self.labels.retain(|label| label.a.t > 0.0 || label.a.v > 0.01);

        // Mic level history at 30 Hz: column k from the middle shows the level
        // from k samples ago, so speech ripples outward.
        self.hist_acc += raw;
        while self.hist_acc >= 1.0 / 30.0 {
            self.hist_acc -= 1.0 / 30.0;
            self.head = (self.head + 1) % HISTORY;
            self.hist[self.head] = if self.look == Look::Rec && self.shown {
                self.level
            } else {
                0.0
            };
        }

        // Typing.
        let total = self.live.chars.len() as f32;
        if self.live.typed < total {
            let before = self.live.typed.floor();
            if rm {
                self.live.typed = total;
            } else {
                let rate = (1.0 / TYPE_SECONDS).max((total - self.live.typed) / TYPE_CATCH_UP);
                self.live.typed = (self.live.typed + rate * raw.min(0.1)).min(total);
            }
            if self.live.typed.floor() > before {
                self.live.last_char_at = self.clock;
            }
            let typed = self.live.typed.floor() as usize;
            for (index, c) in self.live.chars.iter().enumerate().take(typed) {
                if *c == CHIP_CHAR && !self.live.chips.iter().any(|(i, _)| *i == index) {
                    self.live.chips.push((index, self.clock));
                }
            }
        }
    }

    fn animating(&self) -> bool {
        let tweens = [
            &self.w,
            &self.row_h,
            &self.lines,
            &self.text_a,
            &self.x_a,
            &self.tag_a,
            &self.tag_w,
            &self.tag_space,
            &self.rec,
            &self.process,
            &self.done,
            &self.err,
            &self.acc,
            &self.presence,
            &self.lift,
            &self.fold,
        ];
        tweens.iter().any(|tween| !tween.settled())
            || self.whole.animating(self.clock)
            || self
                .labels
                .iter()
                .any(|label| label.wait > 0.0 || !label.a.settled() || !label.y.settled())
            || (self.shown && matches!(self.look, Look::Rec | Look::Process))
            || (self.look == Look::Done && self.phase_t < 1.2)
            || self.live.typed < self.live.chars.len() as f32
            || self.live.chips.iter().any(|(_, at)| self.clock - at < 0.35)
    }

    /// Faded out after a hide: the window can go.
    fn gone(&self) -> bool {
        !self.shown && self.presence.v <= 0.0
    }
}

/// The error message wrapped into at most `ERROR_LINES` lines (the last one
/// ends with an ellipsis when it had to be cut), plus the muted note that the
/// audio was kept.
fn layout_error(
    message: &str,
    retry: bool,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    text_width: f32,
) -> TextModel {
    let s = m.s;
    let space = raster.advance(Font::Text, " ") / s;
    let mut lines: Vec<Vec<String>> = Vec::new();
    let mut x = 0.0f32;
    for word in message.split_whitespace() {
        let width = raster.advance(Font::Text, word) / s;
        if lines.is_empty() || (x > 0.0 && x + width > text_width) {
            lines.push(Vec::new());
            x = 0.0;
        }
        if let Some(line) = lines.last_mut() {
            line.push(word.to_string());
        }
        x += width + space;
    }
    if lines.len() > ERROR_LINES {
        lines.truncate(ERROR_LINES);
        if let Some(last) = lines.last_mut() {
            loop {
                let joined = format!("{}\u{2026}", last.join(" "));
                if last.len() <= 1 || raster.advance(Font::Text, &joined) / s <= text_width {
                    *last = vec![joined];
                    break;
                }
                last.pop();
            }
        }
    }
    let mut out = TextModel::default();
    for (index, words) in lines.iter().enumerate() {
        let mut x = 0.0;
        for word in words {
            out.items.push(Placed {
                text: word.clone(),
                x,
                line: index,
                alpha: 1.0,
                ..Placed::default()
            });
            x += raster.advance(Font::Text, word) / s + space;
        }
    }
    let mut count = lines.len();
    if retry {
        out.items.push(Placed {
            text: "Your audio is saved.".to_string(),
            line: count,
            alpha: 1.0,
            muted: true,
            ..Placed::default()
        });
        count += 1;
    }
    out.lines = count;
    out
}

// ------------------------------------------------------------------ frame

/// The shape of one frame in window pixels.
struct Geo {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    row_top: f32,
    cy: f32,
}

/// What the platform needs to put a frame on screen.
#[derive(Debug, Clone, Copy)]
struct FrameInfo {
    width: i32,
    height: i32,
    /// Pixels between the window bottom and the bottom of the resting shape.
    bottom: i32,
    /// The shape the pill settles on: x, y, width, height in window pixels
    /// (Linux limits clicks to it; on Windows transparent pixels pass them).
    #[cfg_attr(windows, allow(dead_code))]
    rest: (f32, f32, f32, f32),
    gone: bool,
}

/// Turns the model into frames: one premultiplied BGRA buffer the size of the
/// window, the body cached while its shape stands still.
struct Driver {
    model: Model,
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    /// Shape envelope: grows at once, shrinks only once the shape settled, so
    /// the window is not resized on every frame of a shrink.
    alloc: (f32, f32),
    body: Vec<u8>,
    body_key: Option<[i32; 9]>,
    cap: (u32, f32),
    /// Draws in this style instead of the global one (tests, card previews).
    style: Option<PillStyle>,
    /// Plays the preview level instead of the state's (card previews; the live
    /// preview uses the global flag).
    demo: bool,
}

impl Driver {
    fn new() -> Driver {
        Driver {
            model: Model::new(false),
            pixels: Vec::new(),
            width: 0,
            height: 0,
            alloc: (0.0, 0.0),
            body: Vec::new(),
            body_key: None,
            cap: (0, 0.0),
            style: None,
            demo: false,
        }
    }

    /// Back to the start after the window was hidden; buffers are freed.
    fn reset(&mut self) {
        let reduced = self.model.reduced;
        let (style, demo) = (self.style, self.demo);
        *self = Driver::new();
        self.style = style;
        self.demo = demo;
        self.model.reduced = reduced;
        self.model.lift.set(if reduced { 0.0 } else { DROP });
        if let Ok(mut areas) = hit_areas().lock() {
            *areas = HitAreas::default();
        }
    }

    fn set_reduced(&mut self, reduced: bool) {
        self.model.reduced = reduced;
    }

    /// On screen or on its way there.
    fn on_screen(&self) -> bool {
        self.model.shown || self.model.presence.v > 0.0
    }

    fn leaving(&self) -> bool {
        !self.model.shown
    }

    fn animating(&self) -> bool {
        self.model.animating()
    }

    fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Cap height of the tag font in pixels, for centering tag labels.
    fn cap_height(&mut self, m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
        let key = m.tag_px.to_bits();
        if self.cap.0 != key {
            let cap = raster
                .mask(Font::Tag, "H")
                .and_then(|mask| {
                    (0..mask.height)
                        .find(|row| {
                            let start = (row * mask.width) as usize;
                            mask.coverage[start..start + mask.width as usize]
                                .iter()
                                .any(|&c| c > 96)
                        })
                        .map(|row| (mask.baseline - row) as f32)
                })
                .unwrap_or(m.tag_px * 0.7);
            self.cap = (key, cap);
        }
        self.cap.1
    }

    /// Advances the animation by `dt` seconds and draws the frame for
    /// `state`. `align` rounds the window size (Linux: whole logical pixels).
    #[allow(clippy::too_many_arguments)]
    fn frame(
        &mut self,
        state: &PillState,
        dt: f32,
        dpi: f32,
        user: f32,
        align: (i32, i32),
        raster: &mut dyn TextRaster,
        phrase: &dyn Fn() -> String,
    ) -> FrameInfo {
        let style = self.style.unwrap_or_else(current_style);
        let renderer = style.renderer();
        let mut m = Metrics::new(dpi, user);
        m.pal = renderer.palette();
        self.model.style = style;
        m.configure(raster);
        // The settings preview: the recording look with a made-up level, no microphone.
        let demo;
        let state = match state {
            PillState::Recording { live_text, mode, .. } if self.demo || preview_active() => {
                demo = PillState::Recording {
                    level: demo_level(self.model.clock),
                    live_text: live_text.clone(),
                    mode: *mode,
                };
                &demo
            }
            _ => state,
        };
        self.model.sync(state, &m, raster, phrase);
        self.model.layout_text(&m, raster);
        self.model.step(dt);

        let s = m.s;
        let line = LINE_HEIGHT * m.tk;
        let size = |w: f32, row: f32, lines: f32| {
            let lines = lines.clamp(0.0, MAX_LINES);
            let k1 = lines.min(1.0);
            (w * s, (row + lines * line + (PAD_TOP + PAD_BOTTOM) * k1) * s)
        };
        let model = &self.model;
        let now = size(model.w.v, model.row_h.v, model.lines.v);
        let rest = size(model.w.t, model.row_h.t, model.lines.t);
        let need = (now.0.max(rest.0), now.1.max(rest.1));
        let settled = model.w.settled() && model.row_h.settled() && model.lines.settled();
        self.alloc = if settled {
            need
        } else {
            (self.alloc.0.max(need.0), self.alloc.1.max(need.1))
        };
        let margin = renderer.margin(s);
        let bottom = margin + (DROP * s).ceil() as i32;
        let width = align_up(self.alloc.0.ceil() as i32 + 2 * margin, 2 * align.0.max(1));
        let height = align_up(self.alloc.1.ceil() as i32 + margin + bottom, align.1.max(1));
        let count = (width * height * 4) as usize;
        if width != self.width || height != self.height {
            self.width = width;
            self.height = height;
            self.pixels = vec![0; count];
            self.body_key = None;
        }

        let cap = self.cap_height(&m, raster);
        let geo = geometry(&self.model, &m, width, height, bottom);
        let key = [
            width,
            height,
            geo.x as i32,
            geo.y as i32,
            geo.w as i32,
            geo.h as i32,
            geo.r.to_bits() as i32,
            style.index() as i32,
            renderer.body_key(&self.model),
        ];
        if self.body_key != Some(key) {
            self.body.clear();
            self.body.resize(count, 0);
            let mut canvas = Canvas::wrap(width, height, &mut self.body);
            renderer.draw_body(&mut canvas, &self.model, &geo, &m);
            self.body_key = Some(key);
        }
        self.pixels.copy_from_slice(&self.body);
        let areas = {
            let mut canvas = Canvas::wrap(width, height, &mut self.pixels);
            renderer.compose(&mut canvas, &self.model, &m, raster, &geo, cap)
        };
        let presence = self.model.presence.v;
        if presence < 0.999 {
            fade(&mut self.pixels, presence);
        }
        if let Ok(mut guard) = hit_areas().lock() {
            *guard = areas;
        }
        FrameInfo {
            width,
            height,
            bottom,
            rest: (
                (width as f32 - rest.0) / 2.0,
                height as f32 - bottom as f32 - rest.1,
                rest.0,
                rest.1,
            ),
            gone: self.model.gone(),
        }
    }
}

/// The shape anchored at the bottom center of the window.
fn geometry(model: &Model, m: &Metrics, width: i32, height: i32, bottom: i32) -> Geo {
    let s = m.s;
    let lines = model.lines.v.clamp(0.0, MAX_LINES);
    let k1 = lines.min(1.0);
    let text_block = lines * LINE_HEIGHT * m.tk + (PAD_TOP + PAD_BOTTOM) * k1;
    let w = (model.w.v * s).round();
    let h = ((model.row_h.v + text_block) * s).round();
    let ax = width as f32 / 2.0;
    let ay = height as f32 - bottom as f32 + model.lift.v * s;
    let x = (ax - w / 2.0).round();
    let y = (ay - h).round();
    let row_top = y + text_block * s;
    Geo {
        x,
        y,
        w,
        h,
        // A wrapped hint grows taller than the pill but keeps the pill's round ends.
        r: model
            .style
            .renderer()
            .radius(model, lerp(model.row_h.v.min(PILL_HEIGHT) / 2.0, PANEL_RADIUS, k1))
            * s,
        row_top,
        cy: (row_top + model.row_h.v * s / 2.0).round(),
    }
}

/// Translucent ink body with a cream hairline. No shadow, no gradient.
fn draw_body(canvas: &mut Canvas, g: &Geo, m: &Metrics) {
    canvas.rounded_rect(g.x, g.y, g.w, g.h, g.r, INK, BODY_ALPHA);
    let hair = m.hair;
    canvas.rounded_rect_stroke(
        g.x + hair / 2.0,
        g.y + hair / 2.0,
        g.w - hair,
        g.h - hair,
        (g.r - hair / 2.0).max(0.0),
        hair,
        CREAM,
        0.11,
    );
}

fn draw_text(
    canvas: &mut Canvas,
    model: &Model,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    g: &Geo,
    cap: f32,
) {
    let Some(text) = model.text.as_ref() else {
        return;
    };
    if model.text_a.v <= 0.01 {
        return;
    }
    let s = m.s;
    let lv = model.lines.v;
    let line_h = LINE_HEIGHT * m.tk * s;
    let text_bottom = g.row_top - PAD_BOTTOM * s;
    let area_top = g.y + PAD_TOP * s;
    // Lines slide in from below the text area; descenders still fit above this edge.
    canvas.set_clip(g.x, g.y, g.x + g.w, text_bottom + s);
    let mut cursor_line = None;
    // Where the last text run ended (line, x in pixels), for the cursor.
    let mut run_end = None;
    let items = &text.items;
    let mut index = 0;
    while index < items.len() {
        let item = &items[index];
        let top = text_bottom - (lv - item.line as f32) * line_h;
        let a1 = (1.0 - (area_top - top) / line_h).clamp(0.0, 1.0);
        let a2 = (1.0 - (top + line_h - text_bottom) / line_h).clamp(0.0, 1.0);
        let line_alpha = model.text_a.v * a1 * a2;
        if text.cursor.is_some_and(|(_, line)| line == item.line) {
            cursor_line = Some((top, line_alpha));
        }
        let base = (top + BASELINE * m.tk * s).round();
        let x = g.x + (PAD_X + item.x) * s;
        if item.chip {
            index += 1;
            run_end = None;
            let alpha = line_alpha * item.alpha;
            if alpha > 0.005 {
                let center = base - (4.0 - item.rise) * m.tk * s;
                draw_chip(canvas, raster, m, x, center, alpha, cap);
            }
            continue;
        }
        // Consecutive words of a line go out as one run, so the spaces come
        // from the text renderer and not from rounded word positions.
        let mut run = item.text.clone();
        let mut end = index + 1;
        while end < items.len()
            && !items[end].chip
            && items[end].line == item.line
            && items[end].muted == item.muted
        {
            run.push(' ');
            run.push_str(&items[end].text);
            end += 1;
        }
        index = end;
        run_end = Some((item.line, x.round() + raster.advance(Font::Text, &run)));
        let alpha = line_alpha * item.alpha;
        if alpha <= 0.005 {
            continue;
        }
        if let Some(mask) = raster.mask(Font::Text, &run) {
            let (color, opacity) = if item.muted { (m.pal.muted, 1.0) } else { (m.pal.fg, 0.9) };
            canvas.blit_mask(
                &mask,
                x.round() as i32 - mask.origin_x,
                base as i32 - mask.baseline,
                color,
                alpha * opacity,
            );
        }
    }
    if let (Some((cursor_x, cursor_on)), Some((top, line_alpha)), Look::Rec) =
        (text.cursor, cursor_line, model.look)
    {
        // Solid while typing, blinking when idle.
        let recent = model.clock - model.live.last_char_at < 0.45;
        if model.reduced || recent || model.clock % 1.06 < 0.6 {
            let base = (top + BASELINE * m.tk * s).round();
            let x = match run_end {
                Some((line, end)) if line == cursor_on => (end + s).round(),
                _ => (g.x + (PAD_X + cursor_x + 1.0) * s).round(),
            };
            canvas.rect(
                x,
                base - (10.0 * m.tk * s).round(),
                s.max(1.0).round(),
                (13.0 * m.tk * s).round(),
                m.pal.fg,
                0.88 * line_alpha,
            );
        }
    }
    canvas.reset_clip();
}

/// The tag at the right end; `edge` is the room right of it in design units.
#[allow(clippy::too_many_arguments)]
fn draw_tag(
    canvas: &mut Canvas,
    model: &Model,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    g: &Geo,
    cap: f32,
    edge: f32,
) {
    let s = m.s;
    let room = (model.tag_space.v / model.space_full.max(1.0)).clamp(0.0, 1.0);
    let alpha = model.tag_a.v * room * room;
    if alpha <= 0.01 || model.labels.is_empty() {
        return;
    }
    let right = (g.x + g.w - edge * s).round();
    // The box only takes the room the meter has already given up, so dots
    // never run under it.
    let box_width = model.tag_w.v.min((model.tag_space.v - TAG_GAP).max(0.0));
    let left = (right - box_width * s).round();
    let height = (TAG_HEIGHT * m.gk * s).round();
    let top = (g.cy - height / 2.0).round();
    let err = model.err.v;
    let hair = m.hair;
    canvas.rounded_rect_stroke(
        left + hair / 2.0,
        top + hair / 2.0,
        right - left - hair,
        height - hair,
        TAG_RADIUS * m.gk * s,
        hair,
        mix(m.pal.fg, m.pal.error, err),
        lerp(m.pal.line, 0.5, err) * alpha,
    );
    canvas.set_clip(left, top, right, top + height);
    for label in &model.labels {
        let a = label.a.v * alpha;
        if a > 0.005 {
            draw_tag_label(
                canvas,
                raster,
                m,
                &label.spec,
                (left + right) / 2.0,
                g.cy + label.y.v * s,
                a,
                cap,
            );
        }
    }
    canvas.reset_clip();
}

/// Strong ease-out (cubic).
fn ease_out(k: f32) -> f32 {
    1.0 - (1.0 - k.clamp(0.0, 1.0)).powi(3)
}

/// The finished badge in the middle of the pill: the icon draws itself, then
/// the letters rise in one after another. Leaving Done it fades with `done`.
fn draw_done(
    canvas: &mut Canvas,
    model: &Model,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    g: &Geo,
    cap: f32,
) {
    let alpha = if model.look == Look::Done { 1.0 } else { model.done.v };
    if alpha <= 0.01 || model.done_tag.is_none() {
        return;
    }
    let t = if model.look == Look::Done { model.phase_t } else { 9.0 };
    if model.done_tag.is_some_and(DoneTag::is_hint) {
        draw_hint(canvas, model, m, raster, g, alpha, t);
        return;
    }
    let spec = model.done_spec();
    let k = m.gk * m.s;
    let text_width = raster.advance(Font::Tag, &spec.text);
    let icon = GLYPH * k;
    let total = icon + GLYPH_GAP * k + text_width;
    let x0 = (g.x + g.w / 2.0 - total / 2.0).round();
    let cy = g.cy;
    let reduced = model.reduced;

    // Icon: the stroke runs from its start to its end.
    let (draw, shown) = if reduced {
        (1.0, smooth(t / 0.15))
    } else {
        let p = ease_out((t - 0.08) / 0.3);
        (p, (p * 4.0).min(1.0))
    };
    if let Some(glyph) = spec.glyph {
        draw_icon_part(
            canvas,
            glyph,
            x0,
            (cy - icon / 2.0).round(),
            icon,
            k.max(1.0),
            m.pal.fg,
            0.85 * alpha * shown,
            draw,
        );
    }

    // Letters: each fades in and rises a few pixels, 30 ms apart.
    let base = (cy + cap / 2.0).round();
    let left = x0 + icon + GLYPH_GAP * k;
    let mut prefix = String::new();
    for (index, c) in spec.text.chars().enumerate() {
        let letter = c.to_string();
        prefix.push(c);
        let a = if reduced {
            smooth(t / 0.15)
        } else {
            ease_out((t - 0.16 - index as f32 * 0.03) / 0.2)
        };
        if a <= 0.005 {
            continue;
        }
        let pen = left + raster.advance(Font::Tag, &prefix) - raster.advance(Font::Tag, &letter);
        let rise = if reduced { 0.0 } else { (3.0 * (1.0 - a) * k).round() };
        if let Some(mask) = raster.mask(Font::Tag, &letter) {
            canvas.blit_mask(
                &mask,
                pen.round() as i32 - mask.origin_x,
                (base + rise) as i32 - mask.baseline,
                m.pal.fg,
                0.85 * alpha * a,
            );
        }
    }
}

/// A hint badge: the icon draws itself, then each line fades in and rises as one run
/// (never letter by letter: a long sentence must be readable at once).
fn draw_hint(
    canvas: &mut Canvas,
    model: &Model,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    g: &Geo,
    alpha: f32,
    t: f32,
) {
    let lines = &model.hint;
    if lines.is_empty() {
        return;
    }
    let k = m.tk * m.s;
    let icon = HINT_ICON * k;
    let gap = HINT_GAP * k;
    let widest = lines
        .iter()
        .map(|line| raster.advance(Font::Text, line))
        .fold(0.0, f32::max);
    let x0 = (g.x + g.w / 2.0 - (icon + gap + widest) / 2.0).round();
    let left = x0 + icon + gap;
    let cap = raster
        .mask(Font::Text, "H")
        .and_then(|mask| {
            (0..mask.height)
                .find(|row| {
                    let start = (row * mask.width) as usize;
                    mask.coverage[start..start + mask.width as usize]
                        .iter()
                        .any(|&c| c > 96)
                })
                .map(|row| (mask.baseline - row) as f32)
        })
        .unwrap_or(m.text_px * 0.7);
    let line_h = LINE_HEIGHT * k;
    // Lines centered on the row; the icon sits on the first line.
    let first_mid = g.cy - (lines.len() - 1) as f32 * line_h / 2.0;
    let reduced = model.reduced;

    let (draw, shown) = if reduced {
        (1.0, smooth(t / 0.15))
    } else {
        let p = ease_out((t - 0.08) / 0.3);
        (p, (p * 4.0).min(1.0))
    };
    draw_icon_part(
        canvas,
        Glyph::Clipboard,
        x0,
        (first_mid - icon / 2.0).round(),
        icon,
        k.max(1.0),
        m.pal.fg,
        0.85 * alpha * shown,
        draw,
    );

    for (index, line) in lines.iter().enumerate() {
        let a = if reduced {
            smooth(t / 0.15)
        } else {
            ease_out((t - 0.14 - index as f32 * 0.06) / 0.22)
        };
        if a <= 0.005 {
            continue;
        }
        let rise = if reduced { 0.0 } else { (3.0 * (1.0 - a) * k).round() };
        let base = (first_mid + index as f32 * line_h + cap / 2.0).round();
        if let Some(mask) = raster.mask(Font::Text, line) {
            canvas.blit_mask(
                &mask,
                left as i32 - mask.origin_x,
                (base + rise) as i32 - mask.baseline,
                m.pal.fg,
                0.88 * alpha * a,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tag_label(
    canvas: &mut Canvas,
    raster: &mut dyn TextRaster,
    m: &Metrics,
    spec: &TagSpec,
    cx: f32,
    cy: f32,
    alpha: f32,
    cap: f32,
) {
    let k = m.gk * m.s;
    let text_width = raster.advance(Font::Tag, &spec.text);
    let glyph_width = if spec.glyph.is_some() {
        (GLYPH + GLYPH_GAP) * k
    } else {
        0.0
    };
    let x0 = (cx - (text_width + glyph_width) / 2.0).round();
    let color = if spec.error { m.pal.error } else { m.pal.fg };
    if let Some(glyph) = spec.glyph {
        let size = GLYPH * k;
        draw_icon(
            canvas,
            glyph,
            x0,
            (cy - size / 2.0).round(),
            size,
            k.max(1.0),
            color,
            0.82 * alpha,
        );
    }
    if let Some(mask) = raster.mask(Font::Tag, &spec.text) {
        let base = (cy + cap / 2.0).round() as i32;
        canvas.blit_mask(
            &mask,
            (x0 + glyph_width).round() as i32 - mask.origin_x,
            base - mask.baseline,
            color,
            alpha * if spec.error { 0.95 } else { 0.8 },
        );
    }
}

/// Inline chip in the live transcript: the clipboard command was recognized.
#[allow(clippy::too_many_arguments)]
fn draw_chip(
    canvas: &mut Canvas,
    raster: &mut dyn TextRaster,
    m: &Metrics,
    x: f32,
    cy: f32,
    alpha: f32,
    cap: f32,
) {
    let k = m.gk * m.s;
    let width = (chip_width(m, raster) * m.s).round();
    let height = (CHIP_HEIGHT * k).round();
    let left = x.round();
    let top = (cy - height / 2.0).round();
    let hair = m.hair;
    canvas.rounded_rect_stroke(
        left + hair / 2.0,
        top + hair / 2.0,
        width - hair,
        height - hair,
        CHIP_RADIUS * k,
        hair,
        m.pal.fg,
        0.26 * alpha,
    );
    let middle = top + height / 2.0;
    draw_icon(
        canvas,
        Glyph::Clipboard,
        left + CHIP_PAD * k,
        (middle - GLYPH * k / 2.0).round(),
        GLYPH * k,
        k.max(1.0),
        m.pal.fg,
        0.8 * alpha,
    );
    if let Some(mask) = raster.mask(Font::Tag, CHIP_TEXT) {
        canvas.blit_mask(
            &mask,
            (left + (CHIP_PAD + GLYPH + 3.0) * k).round() as i32 - mask.origin_x,
            (middle + cap / 2.0).round() as i32 - mask.baseline,
            m.pal.fg,
            0.8 * alpha,
        );
    }
}

/// Which kind of state this is, ignoring level and text. Only a change here
/// needs a window message; level updates ride along with the animation timer.
fn kind_of(state: &PillState) -> u8 {
    match state {
        PillState::Hidden => 0,
        PillState::Idle => 1,
        PillState::Recording { .. } => 2,
        PillState::Processing => 3,
        PillState::Error { .. } => 4,
        PillState::Done { .. } => 5,
    }
}

/// True while the 16 ms timer runs regardless of settling animations.
fn kind_animates(kind: u8) -> bool {
    matches!(kind, 2 | 3 | 5)
}

/// Minimal PNG encoder (stored deflate blocks): test sheets and the small style
/// cards in Settings > Pill. `rgba` is straight (not premultiplied) RGBA.
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
            }
        }
        !crc
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    let mut raw = Vec::new();
    for row in rgba.chunks((width * 4) as usize) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
    for (i, block) in blocks.iter().enumerate() {
        zlib.push(if i + 1 == blocks.len() { 1 } else { 0 });
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in &raw {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    chunk(&mut png, b"IHDR", &ihdr);
    chunk(&mut png, b"IDAT", &zlib);
    chunk(&mut png, b"IEND", &[]);
    png
}

/// One frame of `style` for its card in Settings > Pill: the recording look with
/// the preview level, rendered by the real renderer at `dpi` (the page's device
/// pixel ratio) and 80 % pill size. PNG bytes plus the size in physical pixels;
/// `None` where no offscreen text renderer exists (Linux needs the GTK thread).
pub fn style_card_png(style: PillStyle, dpi: f32) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(windows)]
    {
        let mut raster = win::GdiRaster::new()?;
        let mut driver = Driver::new();
        driver.style = Some(style);
        driver.demo = true;
        let phrase = String::new;
        let state = PillState::Recording { level: 0.0, live_text: String::new(), mode: PillMode::Dictate };
        let dpi = dpi.clamp(1.0, 4.0);
        let dt = 1.0 / 60.0;
        let mut info = driver.frame(&state, 0.0, dpi, 0.8, (1, 1), &mut raster, &phrase);
        // 1.9 s in: the pill has grown in and the dots carry a phrase.
        for _ in 0..114 {
            info = driver.frame(&state, dt, dpi, 0.8, (1, 1), &mut raster, &phrase);
        }
        let mut rgba = Vec::with_capacity(driver.pixels().len());
        for px in driver.pixels().chunks_exact(4) {
            let a = px[3] as u32;
            let straight = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
            rgba.extend_from_slice(&[straight(px[2]), straight(px[1]), straight(px[0]), px[3]]);
        }
        let (w, h) = (info.width as u32, info.height as u32);
        Some((w, h, encode_png(w, h, &rgba)))
    }
    #[cfg(not(windows))]
    {
        let _ = (style, dpi);
        None
    }
}

// ------------------------------------------------------------ shared tests

#[cfg(test)]
mod test_support {
    use super::*;

    /// Tests that set the paste key or the clipboard phrase (globals) hold this.
    pub(super) static HINT_TEXT: Mutex<()> = Mutex::new(());

    /// Writes a PNG (see `encode_png`).
    pub(super) fn write_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
        std::fs::write(path, encode_png(width, height, rgba)).unwrap();
    }

    /// Text raster without a font: fixed advance per character, solid boxes.
    pub(super) struct FakeRaster {
        px: [f32; 3],
    }

    impl FakeRaster {
        pub(super) fn new() -> FakeRaster {
            FakeRaster { px: [12.0, 9.0, 10.0] }
        }
    }

    impl TextRaster for FakeRaster {
        fn configure(&mut self, text_px: f32, tag_px: f32, _tag_extra: f32, key_px: f32) {
            self.px = [text_px, tag_px, key_px];
        }

        fn advance(&mut self, font: Font, text: &str) -> f32 {
            text.chars().count() as f32 * self.px[font as usize] * 0.55
        }

        fn mask(&mut self, font: Font, text: &str) -> Option<Rc<Mask>> {
            let width = self.advance(font, text).ceil().max(1.0) as i32;
            let px = self.px[font as usize];
            let height = (px * 1.25).ceil() as i32;
            let baseline = px.round() as i32;
            let mut coverage = vec![0u8; (width * height) as usize];
            for row in (baseline - (px * 0.7) as i32).max(0)..baseline {
                for column in 0..width {
                    coverage[(row * width + column) as usize] = 255;
                }
            }
            Some(Rc::new(Mask {
                width,
                height,
                origin_x: 0,
                baseline,
                coverage,
            }))
        }
    }

    /// Runs `seconds` of frames at 60 fps; returns the last frame info.
    pub(super) fn run(
        driver: &mut Driver,
        state: &PillState,
        seconds: f32,
        raster: &mut dyn TextRaster,
    ) -> FrameInfo {
        let phrase = || "paste clipboard".to_string();
        let mut info = driver.frame(state, 0.0, 1.0, 1.0, (1, 1), raster, &phrase);
        let frames = (seconds * 60.0).round() as usize;
        for _ in 0..frames {
            info = driver.frame(state, 1.0 / 60.0, 1.0, 1.0, (1, 1), raster, &phrase);
        }
        info
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn hex(color: [f32; 3]) -> u32 {
        let c = |v: f32| (v * 255.0).round() as u32;
        (c(color[0]) << 16) | (c(color[1]) << 8) | c(color[2])
    }

    #[test]
    fn pill_skin_colors_map_to_shop_items() {
        assert_eq!(skin_accent(Some("pill-amber")).map(hex), Some(0xe8b44a));
        assert_eq!(skin_accent(Some("pill-mint")).map(hex), Some(0x4fd8a4));
        assert_eq!(skin_accent(Some("pill-coral")).map(hex), Some(0xf0736f));
        assert_eq!(skin_accent(None), None);
        assert_eq!(skin_accent(Some("tower-gold")), None);
        // Every pill item in the shop has a color, and every color is a shop item.
        let shop_pills: Vec<&str> = crate::economy::SHOP
            .iter()
            .filter(|item| item.kind.as_str() == "pill")
            .map(|item| item.id)
            .collect();
        let skins: Vec<&str> = PILL_SKINS.iter().map(|(id, _)| *id).collect();
        assert_eq!(shop_pills, skins);
    }

    #[test]
    fn set_skin_switches_recording_dots_and_back() {
        set_skin(Some("pill-coral"));
        assert_eq!(hex(recording_dot_color()), 0xf0736f);
        set_skin(Some("not-a-skin"));
        assert_eq!(recording_dot_color(), CREAM);
        set_skin(Some("pill-mint"));
        assert_eq!(hex(recording_dot_color()), 0x4fd8a4);
        set_skin(None);
        assert_eq!(recording_dot_color(), CREAM);
    }

    #[test]
    fn tags_name_what_happened() {
        let mut model = Model::new(false);
        let text = |model: &Model| model.tag_spec().map(|spec| spec.text);
        let badge = |model: &Model| model.done_spec().text;
        model.look = Look::Done;
        model.done_tag = Some(DoneTag::Pasted);
        assert_eq!(badge(&model), "PASTED");
        assert_eq!(text(&model), None, "done shows its badge in the middle, no side tag");
        model.done_tag = Some(DoneTag::Clipboard);
        assert_eq!(badge(&model), "CLIPBOARD");
        model.done_tag = Some(DoneTag::Copied);
        assert_eq!(badge(&model), "COPIED");
        model.look = Look::Rec;
        model.mode = PillMode::Dictate;
        assert_eq!(text(&model), None, "a plain dictation shows no timer");
        model.look = Look::Error;
        model.error = Some(("Transcription failed.".into(), true));
        assert_eq!(text(&model).as_deref(), Some("CLICK TO RETRY"));
        model.look = Look::Rec;
        model.mode = PillMode::Forge;
        assert_eq!(text(&model).as_deref(), Some("PROMPT FORGE"));
        model.look = Look::Idle;
        assert_eq!(text(&model), None);
    }

    /// Classic: the scratchpad tag stands while recording and while its text is written,
    /// the badge says ADDED. A retry (processing from idle) says WRITING as before.
    #[test]
    fn classic_names_the_scratchpad_while_recording_and_writing() {
        let mut raster = FakeRaster::new();
        let mut driver = Driver::new();
        driver.style = Some(PillStyle::Classic);
        let rec = PillState::Recording { level: 0.5, live_text: String::new(), mode: PillMode::Scratchpad };
        run(&mut driver, &rec, 1.0, &mut raster);
        assert_eq!(driver.model.tag_key, Some("scratchpad"));
        assert!(driver.model.w.t >= PILL_WIDTH, "the pill makes room for the tag");
        run(&mut driver, &PillState::Processing, 0.6, &mut raster);
        assert_eq!(driver.model.tag_key, Some("scratchpad"), "the tag stays while writing");
        run(&mut driver, &PillState::Done { tag: Some(DoneTag::Scratchpad) }, 0.8, &mut raster);
        assert_eq!(driver.model.done_spec().text, "ADDED");
        assert!(driver.model.w.t < PILL_WIDTH, "closes around the badge");
        run(&mut driver, &PillState::Done { tag: None }, 0.8, &mut raster);
        run(&mut driver, &PillState::Processing, 0.6, &mut raster);
        assert_eq!(driver.model.tag_key, Some("writing"));
    }

    /// The sticky note is one closed outline plus the fold, on lucide's 24 unit grid.
    #[test]
    fn the_sticky_note_icon_is_a_closed_outline_and_its_fold() {
        let ends = |s: &Seg| match *s {
            Seg::Line(x0, y0, x1, y1) => ((x0, y0), (x1, y1)),
            Seg::Arc(cx, cy, r, from, sweep) => (
                (cx + r * from.cos(), cy + r * from.sin()),
                (cx + r * (from + sweep).cos(), cy + r * (from + sweep).sin()),
            ),
        };
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3;
        let segments = icon_segments(Glyph::StickyNote);
        assert_eq!(segments.len(), 11);
        for pair in segments[..8].windows(2).chain(segments[8..].windows(2)) {
            assert!(near(ends(&pair[0]).1, ends(&pair[1]).0), "a gap after {:?}", pair[0]);
        }
        assert!(near(ends(&segments[7]).1, ends(&segments[0]).0), "the outline closes");
        for s in &segments {
            let (a, b) = ends(s);
            for (x, y) in [a, b] {
                assert!((0.0..=24.0).contains(&x) && (0.0..=24.0).contains(&y), "{s:?} leaves the grid");
            }
        }
    }

    #[test]
    fn pill_position_unset_keeps_the_classic_place() {
        // Older settings: 48 design units, growing with the pill size, as before.
        let gap = bottom_gap(None, 1.75, 0.7, 1600.0, 120.0);
        assert!((gap - 48.0 * 1.75 * 0.7).abs() < 1e-3, "{gap}");
        assert!((bottom_gap(None, 1.0, 1.0, 1040.0, 80.0) - 48.0).abs() < 1e-3);
    }

    #[test]
    fn pill_position_is_dip_and_ignores_the_pill_size() {
        for user in [0.4, 0.7, 1.5] {
            assert_eq!(bottom_gap(Some(200), 1.5, user, 1600.0, 150.0), 300.0);
            assert_eq!(bottom_gap(Some(200), 1.0, user, 1040.0, 150.0), 200.0);
        }
    }

    #[test]
    fn pill_position_stays_between_the_taskbar_and_the_middle() {
        // Lower edge: never below the minimum, never below the work area.
        assert_eq!(bottom_gap(Some(0), 1.0, 1.0, 1040.0, 80.0), MIN_OFFSET_DIP as f32);
        assert_eq!(bottom_gap(Some(0), 2.0, 1.0, 2080.0, 160.0), 2.0 * MIN_OFFSET_DIP as f32);
        assert!(bottom_gap(Some(MIN_OFFSET_DIP), 1.0, 1.0, 10.0, 80.0) >= 0.0);
        // Upper edge: the middle of the work area, whatever was saved (another monitor).
        assert_eq!(bottom_gap(Some(4000), 1.0, 1.0, 1040.0, 80.0), 520.0);
        assert_eq!(bottom_gap(Some(u32::MAX), 1.25, 1.0, 1350.0, 80.0), 675.0);
        assert_eq!(bottom_gap(Some(600), 1.0, 1.0, 1040.0, 80.0), 520.0);
        // The slider offers exactly that range.
        assert_eq!(max_offset_dip(1040.0), 520);
        assert_eq!(max_offset_dip(865.7), 432);
        assert_eq!(max_offset_dip(4.0), MIN_OFFSET_DIP);
    }

    /// Frames of `state` in `style` at a DPI and pill size until it settled.
    fn settled_frame(style: PillStyle, state: &PillState, dpi: f32, user: f32) -> FrameInfo {
        let mut driver = Driver::new();
        driver.style = Some(style);
        let mut raster = FakeRaster::new();
        let phrase = || "paste clipboard".to_string();
        let mut info = driver.frame(state, 0.0, dpi, user, (1, 1), &mut raster, &phrase);
        for _ in 0..(3 * 60) {
            info = driver.frame(state, 1.0 / 60.0, dpi, user, (1, 1), &mut raster, &phrase);
        }
        info
    }

    #[test]
    fn a_high_pill_never_leaves_the_work_area_while_it_grows_upward() {
        let long = "Das ist ein deutlich laengerer Test des Live-Transkripts, der ueber mehrere \
            Zeilen laeuft, damit man sieht, wie die Pill nach oben waechst und aeltere Zeilen \
            oben aus dem sichtbaren Bereich verschwinden, auch bei der groessten Pill."
            .to_string();
        let states = [
            PillState::Recording { level: 0.5, live_text: String::new(), mode: PillMode::Dictate },
            PillState::Recording { level: 0.5, live_text: long.clone(), mode: PillMode::Dictate },
            PillState::Error { message: long, retry: true },
        ];
        for style in PillStyle::ALL {
            for (dpi, user) in [(1.0, 1.5), (1.75, 1.5), (3.0, 1.5), (1.0, 0.4), (1.75, 0.7)] {
                let rest = settled_frame(style, &states[0], dpi, user);
                let rest_above = (rest.height - rest.bottom) as f32;
                for (index, state) in states.iter().enumerate() {
                    let info = settled_frame(style, state, dpi, user);
                    let above = (info.height - info.bottom) as f32;
                    if index > 0 {
                        assert!(above > rest_above * 1.5, "{style:?} {dpi} {user}: {index} must grow upward");
                    }
                    // Work areas from a phone-sized panel to a 4K screen, in physical pixels.
                    for area_dip in [240.0_f32, 400.0, 720.0, 1040.0, 2100.0] {
                        let area = area_dip * dpi;
                        for offset in [None, Some(0), Some(48), Some(300), Some(u32::MAX)] {
                            let gap = bottom_gap(offset, dpi, user, area, above);
                            let top = area - gap - above;
                            assert!(gap >= 0.0, "{style:?} {dpi} {user} {area_dip} {offset:?}: below the work area");
                            assert!(gap <= area / 2.0 + 1e-3, "{style:?}: past the middle");
                            // The window fits whenever it can fit at all.
                            if above <= area {
                                assert!(top >= -1e-3, "{style:?} {dpi} {user} {area_dip} {offset:?}: top {top}");
                            } else {
                                assert_eq!(gap, 0.0);
                            }
                        }
                    }
                    // On a normal screen the highest pill keeps its place while it grows.
                    let area = 1040.0 * dpi;
                    let high = bottom_gap(Some(u32::MAX), dpi, user, area, rest_above);
                    assert_eq!(bottom_gap(Some(u32::MAX), dpi, user, area, above), high, "{style:?} {dpi} {user} jumps");
                }
            }
        }
    }

    #[test]
    fn idle_pill_settles_and_stops_the_timer() {
        let mut driver = Driver::new();
        let mut raster = FakeRaster::new();
        let info = run(&mut driver, &PillState::Idle, 2.0, &mut raster);
        assert!(!driver.animating(), "a resting idle pill must not keep the timer running");
        assert!(!info.gone);
        // Recording always animates (meter, timer).
        let recording = PillState::Recording {
            level: 0.5,
            live_text: String::new(),
            mode: PillMode::Dictate,
        };
        run(&mut driver, &recording, 1.0, &mut raster);
        assert!(driver.animating());
    }

    #[test]
    fn done_closes_around_a_centered_badge_and_drops_the_meter() {
        let mut driver = Driver::new();
        driver.style = Some(PillStyle::Halftone);
        let mut raster = FakeRaster::new();
        run(&mut driver, &PillState::Processing, 1.0, &mut raster);
        run(&mut driver, &PillState::Done { tag: Some(DoneTag::Pasted) }, 1.0, &mut raster);
        let model = &driver.model;
        assert!(model.w.v < IDLE_WIDTH, "the pill closes around the badge, w {}", model.w.v);
        assert_eq!(model.row_h.v, DONE_HEIGHT);
        assert!(model.tag_a.v < 0.01, "no tag at the side");
        assert!(model.x_a.v < 0.01, "no cancel glyph");
        // Left and right of the badge the body is empty: no meter dots.
        let m = Metrics::new(1.0, 1.0);
        let g = geometry(model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
        let pixels = driver.pixels();
        let lit = |x: f32| {
            let index = ((g.cy as i32 * driver.width + x as i32) * 4) as usize;
            pixels[index + 2] > 60
        };
        assert!(!lit(g.x + 6.0) && !lit(g.x + g.w - 6.0), "meter dots must be gone");
        assert!((g.x as i32..(g.x + g.w) as i32).any(|x| lit(x as f32)), "badge drawn");
    }

    #[test]
    fn the_body_lets_the_desktop_show_through() {
        let mut driver = Driver::new();
        let mut raster = FakeRaster::new();
        run(&mut driver, &PillState::Idle, 1.0, &mut raster);
        let m = Metrics::new(1.0, 1.0);
        let g = geometry(&driver.model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
        let index = ((g.cy as i32 * driver.width + (g.x + 6.0) as i32) * 4) as usize;
        let alpha = driver.pixels()[index + 3] as f32 / 255.0;
        assert!((alpha - BODY_ALPHA).abs() < 0.02, "body alpha {alpha}");
    }

    #[test]
    fn a_click_on_the_recording_pill_stops_it() {
        let mut driver = Driver::new();
        driver.style = Some(PillStyle::Halftone);
        let mut raster = FakeRaster::new();
        let state = PillState::Recording {
            level: 0.5,
            live_text: String::new(),
            mode: PillMode::Dictate,
        };
        run(&mut driver, &state, 1.0, &mut raster);
        let m = Metrics::new(1.0, 1.0);
        m.configure(&mut raster);
        let g = geometry(&driver.model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
        let mut pixels = vec![0u8; (driver.width * driver.height * 4) as usize];
        let mut canvas = Canvas::wrap(driver.width, driver.height, &mut pixels);
        let areas = PillStyle::Halftone.renderer().compose(&mut canvas, &driver.model, &m, &mut raster, &g, 6.0);
        let (x, y, w, h) = areas.confirm.expect("recording exposes the stop area");
        assert!(x <= g.x + 1.0 && x + w >= g.x + g.w - 1.0 && y <= g.cy && y + h >= g.cy);
        assert!(areas.cancel.is_none(), "no X: Escape cancels");
    }

    #[test]
    fn a_trimmed_stroke_keeps_its_start_and_length() {
        let segments = icon_segments(Glyph::Check);
        let total: f32 = segments.iter().map(segment_length).sum();
        let half = trim_segments(segments.clone(), 0.5);
        let length: f32 = half.iter().map(segment_length).sum();
        assert!((length - total / 2.0).abs() < 1e-3);
        assert!(trim_segments(segments.clone(), 0.0).is_empty());
        assert_eq!(trim_segments(segments, 1.0).len(), 2);
    }

    #[test]
    fn hiding_fades_out_and_reports_gone() {
        let mut driver = Driver::new();
        let mut raster = FakeRaster::new();
        run(&mut driver, &PillState::Processing, 1.0, &mut raster);
        assert!(driver.on_screen());
        let info = run(&mut driver, &PillState::Hidden, 1.0, &mut raster);
        assert!(info.gone, "a hidden pill must report that it faded out");
        assert!(driver.pixels().iter().all(|&byte| byte == 0));
    }

    #[test]
    fn live_text_types_in_and_wraps_on_whole_words() {
        let mut driver = Driver::new();
        let mut raster = FakeRaster::new();
        let text = "Kannst du mir die Notizen von heute schicken? Am besten noch vor dem Meeting.";
        let state = PillState::Recording {
            level: 0.4,
            live_text: text.into(),
            mode: PillMode::Dictate,
        };
        run(&mut driver, &state, 0.2, &mut raster);
        let typed = driver.model.live.typed;
        assert!(typed > 0.0 && typed < text.chars().count() as f32, "text types in, typed {typed}");
        run(&mut driver, &state, 2.0, &mut raster);
        assert_eq!(driver.model.live.typed, text.chars().count() as f32);
        let model = driver.model.text.clone().unwrap();
        assert!(model.lines >= 3, "long text wraps, got {} lines", model.lines);
        let words: Vec<&str> = text.split_whitespace().collect();
        let placed: Vec<&str> = model.items.iter().map(|item| item.text.as_str()).collect();
        assert_eq!(placed, words, "every word is placed whole");
        // A revision of the tail types in again from the first change only.
        let revised = PillState::Recording {
            level: 0.4,
            live_text: "Kannst du mir die Notizen von heute schicken? Am besten gleich.".into(),
            mode: PillMode::Dictate,
        };
        run(&mut driver, &revised, 0.02, &mut raster);
        let common = "Kannst du mir die Notizen von heute schicken? Am besten ".chars().count();
        assert!(driver.model.live.typed >= common as f32);
    }

    #[test]
    fn revising_an_early_word_never_retypes_the_shown_text() {
        let mut driver = Driver::new();
        let mut raster = FakeRaster::new();
        let rec = |text: &str| PillState::Recording {
            level: 0.4,
            live_text: text.into(),
            mode: PillMode::Dictate,
        };
        let first = "bei speech habe ich gerade einen bug gefunden";
        run(&mut driver, &rec(first), 2.0, &mut raster);
        let shown = first.chars().count() as f32;
        assert_eq!(driver.model.live.typed, shown);
        // Whisper re-hears the window: first letter capitalized, a word swapped,
        // more words at the end. The shown part changes in place, nothing retypes.
        let revised = "Bei Speech hier habe ich gerade einen Bug gefunden und zwar";
        run(&mut driver, &rec(revised), 0.02, &mut raster);
        assert!(
            driver.model.live.typed >= shown,
            "shown text must stay shown, typed {} < {shown}",
            driver.model.live.typed
        );
        // A shorter revision only clamps.
        run(&mut driver, &rec("Bei Speech"), 0.02, &mut raster);
        assert_eq!(driver.model.live.typed, "Bei Speech".chars().count() as f32);
    }

    #[test]
    fn spoken_clipboard_command_becomes_a_chip() {
        let mut driver = Driver::new();
        let mut raster = FakeRaster::new();
        let state = PillState::Recording {
            level: 0.4,
            live_text: "Hier ist der Link zum Entwurf: paste clipboard".into(),
            mode: PillMode::Dictate,
        };
        run(&mut driver, &state, 2.0, &mut raster);
        let model = driver.model.text.clone().unwrap();
        let chip = model.items.iter().find(|item| item.chip).expect("chip placed");
        assert!(chip.alpha > 0.99);
        assert!(!model.items.iter().any(|item| item.text.contains("clipboard")));
    }

    #[test]
    fn error_text_is_capped_and_keeps_the_saved_note() {
        let mut raster = FakeRaster::new();
        let m = Metrics::new(1.0, 1.0);
        m.configure(&mut raster);
        let long = "Transcription failed: the provider did not answer in time, check your \
            connection and the API key, then try again from Home or click the pill.";
        let model = layout_error(long, true, &m, &mut raster, PILL_WIDTH - 2.0 * PAD_X);
        assert_eq!(model.lines, ERROR_LINES + 1);
        let last = model
            .items
            .iter()
            .filter(|item| item.line == ERROR_LINES - 1)
            .last()
            .unwrap();
        assert!(last.text.ends_with('\u{2026}'));
        assert!(model.items.iter().any(|item| item.muted && item.text == "Your audio is saved."));
    }

    #[test]
    fn style_ids_round_trip_and_unknown_ids_fall_back_to_halftone() {
        for style in PillStyle::ALL {
            assert_eq!(PillStyle::from_id(style.id()), style);
            assert!(!style.name().is_empty() && !style.line().is_empty());
        }
        let ids: std::collections::HashSet<_> = PillStyle::ALL.iter().map(|s| s.id()).collect();
        assert_eq!(ids.len(), PillStyle::ALL.len());
        assert_eq!(PillStyle::from_id(""), PillStyle::Halftone);
        assert_eq!(PillStyle::from_id("nope"), PillStyle::Halftone);
        assert_eq!(PillStyle::from_id(" classic "), PillStyle::Classic);
        assert_eq!(PillStyle::from_id("line"), PillStyle::Line);
        assert!(PillStyle::ALL.contains(&PillStyle::Line), "Line has a settings card");
        assert!(PillStyle::Line.renderer().whole_pill() && PillStyle::Halftone.renderer().whole_pill());
        assert!(!PillStyle::Classic.renderer().whole_pill(), "classic keeps its side tag and buttons");
    }

    /// The classic pill at rest: same shape as halftone, room for its shadow, a
    /// cancel button on the left and the white done button on the right.
    #[test]
    fn classic_style_draws_the_old_pill_around_the_same_states() {
        let mut raster = FakeRaster::new();
        let rec = PillState::Recording { level: 0.6, live_text: String::new(), mode: PillMode::Dictate };
        let mut half = Driver::new();
        half.style = Some(PillStyle::Halftone);
        let mut classic = Driver::new();
        classic.style = Some(PillStyle::Classic);
        let hi = run(&mut half, &rec, 1.0, &mut raster);
        let ci = run(&mut classic, &rec, 1.0, &mut raster);
        assert_eq!(hi.rest.2, ci.rest.2, "same width");
        assert_eq!(hi.rest.3, ci.rest.3, "same height");
        assert!(ci.bottom > hi.bottom && ci.width > hi.width, "room for the shadow");

        let mut m = Metrics::new(1.0, 1.0);
        m.pal = PillStyle::Classic.renderer().palette();
        m.configure(&mut raster);
        let g = geometry(&classic.model, &m, classic.width, classic.height, ci.bottom);
        let mut pixels = vec![0u8; (classic.width * classic.height * 4) as usize];
        let mut canvas = Canvas::wrap(classic.width, classic.height, &mut pixels);
        let areas = PillStyle::Classic.renderer().compose(&mut canvas, &classic.model, &m, &mut raster, &g, 6.0);
        let (cx, _, radius) = areas.cancel.expect("the cancel button is clickable");
        assert!((cx - (g.x + 26.0)).abs() < 1.0 && radius >= 15.0);
        assert!(areas.confirm.is_some(), "a click on the pill stops the dictation");

        // The done button: an opaque white disc 26 px from the right end.
        let pixel = |driver: &Driver, x: f32, y: f32| {
            let index = ((y as i32 * driver.width + x as i32) * 4) as usize;
            [driver.pixels[index], driver.pixels[index + 1], driver.pixels[index + 2], driver.pixels[index + 3]]
        };
        let right = pixel(&classic, g.x + g.w - 26.0 - 8.0, g.cy - 8.0);
        assert!(right.iter().all(|&c| c > 240), "white done button, got {right:?}");
        let hg = geometry(&half.model, &Metrics::new(1.0, 1.0), half.width, half.height, hi.bottom);
        let ink = pixel(&half, hg.x + hg.w - 26.0 - 8.0, hg.cy - 8.0);
        // A meter dot may sit there; an opaque white disc may not.
        assert!(!ink.iter().all(|&c| c > 240), "halftone has no white button there, got {ink:?}");
    }

    /// Tags, badges and hints are shared: every state works in the classic style.
    #[test]
    fn classic_style_names_modes_badges_and_hints() {
        let _guard = HINT_TEXT.lock().unwrap_or_else(|e| e.into_inner());
        let mut raster = FakeRaster::new();
        let mut driver = Driver::new();
        driver.style = Some(PillStyle::Classic);
        let forge = PillState::Recording { level: 0.4, live_text: String::new(), mode: PillMode::Forge };
        run(&mut driver, &forge, 0.8, &mut raster);
        assert_eq!(driver.model.tag_key, Some("forge"));
        // The tag sits between the dots and the done button, the pill makes room.
        assert!(driver.model.w.t >= PILL_WIDTH);
        run(&mut driver, &PillState::Processing, 0.6, &mut raster);
        assert_eq!(driver.model.tag_key, Some("writing"));
        run(&mut driver, &PillState::Done { tag: Some(DoneTag::Pasted) }, 0.8, &mut raster);
        assert_eq!(driver.model.look, Look::Done);
        assert!(driver.model.w.t < PILL_WIDTH, "closes around the PASTED badge");
        set_paste_key("Shift+Alt+Z");
        run(&mut driver, &PillState::Done { tag: Some(DoneTag::NotPasted) }, 0.8, &mut raster);
        assert!(!driver.model.hint.is_empty());
        run(
            &mut driver,
            &PillState::Error { message: "Transcription failed.".into(), retry: true },
            0.8,
            &mut raster,
        );
        assert_eq!(driver.model.tag_key, Some("retry"));
        assert!(driver.model.err.v > 0.9);

        let mut live = Driver::new();
        live.style = Some(PillStyle::Classic);
        let text = PillState::Recording { level: 0.4, live_text: "Hallo zusammen, kurzer Test.".into(), mode: PillMode::Dictate };
        run(&mut live, &text, 2.0, &mut raster);
        assert!(live.model.lines.v >= 1.0, "the live transcript grows the classic pill too");
        assert!(live.model.w.t > PILL_WIDTH, "and widens it like 0.1.18");
        let mut half = Driver::new();
        half.style = Some(PillStyle::Halftone);
        run(&mut half, &text, 2.0, &mut raster);
        assert_eq!(half.model.w.t, PILL_WIDTH, "halftone keeps its width");
    }

    /// Switching the style while the pill is up redraws it at once, same state.
    #[test]
    fn switching_the_style_redraws_the_pill_on_screen() {
        let mut raster = FakeRaster::new();
        let rec = PillState::Recording { level: 0.5, live_text: String::new(), mode: PillMode::Command };
        let mut driver = Driver::new();
        driver.style = Some(PillStyle::Halftone);
        let before = run(&mut driver, &rec, 1.0, &mut raster);
        let body = driver.body_key;
        driver.style = Some(PillStyle::Classic);
        let phrase = || String::new();
        let after = driver.frame(&rec, 1.0 / 60.0, 1.0, 1.0, (1, 1), &mut raster, &phrase);
        assert_ne!(driver.body_key, body, "the body is drawn again");
        assert!(after.width > before.width, "the shadow gets its margin");
        assert_eq!(driver.model.look, Look::Rec);
        assert_eq!(driver.model.tag_key, Some("command"));
        assert_eq!(driver.model.style, PillStyle::Classic);
    }

    /// The settings preview plays a made-up level, so the meter moves without a microphone.
    #[test]
    fn the_preview_pill_moves_without_a_microphone() {
        let mut raster = FakeRaster::new();
        for style in PillStyle::ALL {
            let mut driver = Driver::new();
            driver.style = Some(style);
            driver.demo = true;
            let rec = PillState::Recording { level: 0.0, live_text: String::new(), mode: PillMode::Dictate };
            run(&mut driver, &rec, 1.5, &mut raster);
            assert!(driver.model.hist.iter().any(|&v| v > 0.2), "{style:?} meter stays flat");
        }
        assert!((0..400).map(|i| demo_level(i as f32 * 0.02)).all(|v| (0.0..=1.0).contains(&v)));
    }

    /// A dictation always wins: it ends the preview, and a busy pill is never taken.
    #[test]
    fn a_dictation_takes_the_pill_over_from_the_preview() {
        *state_cell().lock().unwrap() = PillState::Hidden;
        preview_show(60_000);
        assert!(preview_active());
        assert!(matches!(current_state(), PillState::Recording { level, .. } if level == 0.0));
        set_state(PillState::Processing);
        assert!(!preview_active());
        preview_show(60_000);
        assert!(!preview_active(), "never over a running dictation");
        assert_eq!(current_state(), PillState::Processing);
        *state_cell().lock().unwrap() = PillState::Hidden;
    }

    #[test]
    fn small_pills_keep_text_legible_and_make_room_for_the_tag() {
        // 55 % on a 175 % display: text and tag stay at their floor sizes.
        let m = Metrics::new(1.75, 0.55);
        assert!(m.text_px >= MIN_TEXT_DIP * 1.75 - 0.5);
        assert!(m.tag_px >= MIN_TAG_DIP * 1.75 - 0.5);
        assert!(m.key_px >= MIN_TAG_DIP * 1.75 - 0.5, "key caps keep the tag floor");
        let mut driver = Driver::new();
        driver.style = Some(PillStyle::Classic);
        let mut raster = FakeRaster::new();
        let phrase = || String::new();
        let state = PillState::Error {
            message: "Transcription failed.".into(),
            retry: true,
        };
        for _ in 0..120 {
            driver.frame(&state, 1.0 / 60.0, 1.75, 0.55, (1, 1), &mut raster, &phrase);
        }
        assert!(driver.model.w.t > PILL_WIDTH, "the long retry tag widens the pill");
    }

    #[test]
    fn hints_hold_their_whole_text_at_pill_height() {
        let keys = ["Shift+Alt+Z", "Ctrl+Shift+Alt+F12", "Ctrl+Win+Alt+Shift+PageDown"];
        let phrases = [
            "paste clipboard",
            "füge den inhalt der zwischenablage hier ein",
            "a very long clipboard phrase that nobody would ever say out loud but someone \
             typed it into the settings anyway and it goes on and on and on and on",
        ];
        let phrase = || String::new();
        let _guard = HINT_TEXT.lock().unwrap_or_else(|e| e.into_inner());
        let mut cases: Vec<(DoneTag, String)> = Vec::new();
        for key in keys {
            cases.push((DoneTag::NotPasted, key.to_string()));
        }
        for p in phrases {
            cases.push((DoneTag::SayClipboard, p.to_string()));
        }
        for (dpi, user) in [(1.75, 0.6), (1.75, 0.4), (1.0, 1.0), (1.25, 1.5), (3.0, 0.7)] {
            for (tag, value) in &cases {
                match tag {
                    DoneTag::NotPasted => set_paste_key(value),
                    _ => *SAY_PHRASE.lock().unwrap() = value.clone(),
                }
                let mut driver = Driver::new();
                // The classic hint; whole-pill hints are tested in `words`.
                driver.style = Some(PillStyle::Classic);
                let mut raster = FakeRaster::new();
                let state = PillState::Done { tag: Some(*tag) };
                for _ in 0..90 {
                    driver.frame(&state, 1.0 / 60.0, dpi, user, (1, 1), &mut raster, &phrase);
                }
                let m = Metrics::new(dpi, user);
                let model = &driver.model;
                let full = model.done_spec().text;
                let lines = &model.hint;
                let max = HINT_MAX_TEXT * m.tk * m.s;
                assert!(!lines.is_empty() && lines.len() <= HINT_MAX_LINES, "{full}: {lines:?}");
                for line in lines {
                    assert!(raster.advance(Font::Text, line) <= max, "{line} is wider than a line");
                }
                let last_cut = lines.last().is_some_and(|l| l.ends_with('\u{2026}'));
                if !last_cut {
                    assert_eq!(lines.join(" "), full, "every word of the hint is shown");
                } else {
                    assert!(full.chars().count() > 120, "only an absurd phrase is cut: {full}");
                }
                // The pill is wide enough for icon, gap, widest line and its padding.
                let widest = lines.iter().map(|l| raster.advance(Font::Text, l)).fold(0.0, f32::max);
                let needed = (HINT_ICON + HINT_GAP) * m.tk * m.s + widest + 2.0 * DONE_PAD * m.s;
                assert!(model.w.v * m.s + 1.0 >= needed, "{full}: {} < {needed}", model.w.v * m.s);
                // As tall as the recording pill, text at least the transcript floor.
                assert!(model.row_h.t >= PILL_HEIGHT);
                assert!(m.text_px >= MIN_TEXT_DIP * dpi - 0.5);
            }
        }
        // Back to the defaults for other tests.
        set_paste_key("");
        SAY_PHRASE.lock().unwrap().clear();
    }
}

// ------------------------------------------------------------------ Win32

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::time::Instant;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, GdiFlush,
        GetStockObject, GetTextExtentPoint32W, GetTextFaceW, GetTextMetricsW, SelectObject,
        SetBkMode, SetTextCharacterExtra, SetTextColor, TextOutW, UpdateWindow, AC_SRC_ALPHA,
        AC_SRC_OVER, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
        CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DIB_RGB_COLORS, FF_DONTCARE, FW_NORMAL, HBITMAP,
        HDC, HGDIOBJ, OUT_TT_PRECIS, SYSTEM_FONT, TEXTMETRICW, TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::*;

    const WM_PILL_UPDATE: u32 = WM_APP + 11;
    /// 16 ms animation timer.
    const TIMER_ANIMATION: usize = 1;
    /// One-shot timer that ends a Done, independent of the animation timer so
    /// a busy message queue cannot keep the pill on screen.
    const TIMER_HIDE: usize = 2;
    /// Independent of animation: idle and retry pills must stay above other apps too.
    const TIMER_Z_ORDER: usize = 3;
    const Z_ORDER_INTERVAL_MS: u32 = 250;

    pub fn start(
        cancel: Box<dyn Fn() + Send>,
        confirm: Box<dyn Fn() + Send>,
    ) -> Result<(), String> {
        let _ = CALLBACKS.set(Mutex::new(Callbacks { cancel, confirm }));

        let (sender, receiver) = std::sync::mpsc::channel::<Result<(), String>>();
        std::thread::spawn(move || unsafe {
            match create_window() {
                Ok(hwnd) => {
                    WINDOW.store(hwnd.0 as isize, Ordering::SeqCst);
                    let _ = sender.send(Ok(()));
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error));
                }
            }
        });

        receiver
            .recv()
            .unwrap_or_else(|error| Err(format!("Pill thread did not start: {error}")))
    }

    unsafe fn create_window() -> Result<HWND, String> {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class_name = w!("SpechyPillWindow");

        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: class_name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        // A second registration is harmless: the class already exists.
        RegisterClassExW(&class);

        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class_name,
            w!("Spechy"),
            WS_POPUP,
            0,
            0,
            300,
            80,
            None,
            None,
            HINSTANCE(instance.0),
            None,
        )
        .map_err(|e| format!("Could not create the pill window: {e}"))
    }

    pub fn notify() {
        let handle = WINDOW.load(Ordering::SeqCst);
        if handle != 0 {
            unsafe {
                let _ = PostMessageW(
                    HWND(handle as *mut core::ffi::c_void),
                    WM_PILL_UPDATE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            WM_PILL_UPDATE => {
                STAT_UPDATES.fetch_add(1, Ordering::Relaxed);
                apply_state(hwnd);
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == TIMER_Z_ORDER {
                    ensure_topmost(hwnd);
                    return LRESULT(0);
                }
                if wparam.0 == TIMER_HIDE {
                    let _ = KillTimer(hwnd, TIMER_HIDE);
                    if finish_done() {
                        apply_state(hwnd);
                    }
                    return LRESULT(0);
                }
                tick(hwnd);
                sync_timer(hwnd);
                LRESULT(0)
            }
            WM_NCHITTEST => LRESULT(HTCLIENT as isize),
            WM_SETCURSOR if offers_retry() => {
                if let Ok(hand) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(hand);
                }
                LRESULT(1)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                if dispatch_click(click_target(x, y)) {
                    apply_state(hwnd);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }

    /// Reassert Z-order without ever activating the dictation UI. TOPMOST at
    /// creation alone does not keep us above windows promoted there later.
    unsafe fn raise_without_focus(hwnd: HWND) {
        if let Err(error) = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        ) {
            log::warn!("Could not restore pill Z-order: {error}");
        }
    }

    unsafe fn ensure_topmost(hwnd: HWND) {
        // A queued timer must never bring a hidden pill back.
        if !IsWindowVisible(hwnd).as_bool() {
            return;
        }
        if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0 {
            raise_without_focus(hwnd);
            return;
        }
        let mut pill_rect = RECT::default();
        if GetWindowRect(hwnd, &mut pill_rect).is_err() {
            return;
        }
        // Only repair actual overlap, not every animation frame or unrelated
        // topmost window elsewhere on the desktop. Bound traversal if Z-order
        // changes under us while other apps are opening/closing windows.
        let mut previous = GetWindow(hwnd, GW_HWNDPREV);
        for _ in 0..256 {
            let Ok(other) = previous else { break };
            if other.0.is_null() {
                break;
            }
            let mut rect = RECT::default();
            if IsWindowVisible(other).as_bool()
                && GetWindowRect(other, &mut rect).is_ok()
                && rect.left < pill_rect.right
                && rect.right > pill_rect.left
                && rect.top < pill_rect.bottom
                && rect.bottom > pill_rect.top
            {
                raise_without_focus(hwnd);
                break;
            }
            previous = GetWindow(other, GW_HWNDPREV);
        }
    }

    unsafe fn hide_window(hwnd: HWND) {
        let _ = KillTimer(hwnd, TIMER_Z_ORDER);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }

    /// Windows "Show animations in Windows" off means reduced motion.
    unsafe fn reduced_motion() -> bool {
        let mut animations = BOOL(1);
        let ok = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut animations as *mut BOOL as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        ok.is_ok() && !animations.as_bool()
    }

    unsafe fn apply_state(hwnd: HWND) {
        let state = settle_state();

        // Arm the hide timer exactly once per Done, drop it in every other state.
        if matches!(state, PillState::Done { .. }) {
            SetTimer(hwnd, TIMER_HIDE, done_visible_ms(&state) as u32, None);
        } else {
            let _ = KillTimer(hwnd, TIMER_HIDE);
        }

        let (on_screen, leaving) = PILL.with(|cell| {
            let pill = cell.borrow();
            (pill.driver.on_screen(), pill.driver.leaving())
        });
        if is_stale_done(&state, on_screen, leaving) {
            let _ = KillTimer(hwnd, TIMER_HIDE);
            drop_stale_done();
            return;
        }

        let state = current_state();
        if matches!(state, PillState::Hidden) && !on_screen {
            let _ = KillTimer(hwnd, TIMER_ANIMATION);
            hide_window(hwnd);
            return;
        }

        let reduced = reduced_motion();
        PILL.with(|cell| cell.borrow_mut().driver.set_reduced(reduced));
        tick(hwnd);
        if !matches!(state, PillState::Hidden) {
            let was_visible = IsWindowVisible(hwnd).as_bool();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            raise_without_focus(hwnd);
            if !was_visible {
                SetTimer(hwnd, TIMER_Z_ORDER, Z_ORDER_INTERVAL_MS, None);
            }
            let _ = UpdateWindow(hwnd);
        }
        sync_timer(hwnd);
    }

    /// The animation timer runs while a state animates or something settles.
    unsafe fn sync_timer(hwnd: HWND) {
        let wanted = kind_animates(kind_of(&current_state()))
            || PILL.with(|cell| cell.borrow().driver.animating());
        PILL.with(|cell| cell.borrow_mut().running = wanted);
        if wanted {
            // 10 ms rounds down to one system tick (about 15.6 ms); 16 ms would
            // round up to two ticks and halve the frame rate.
            SetTimer(hwnd, TIMER_ANIMATION, 10, None);
        } else {
            let _ = KillTimer(hwnd, TIMER_ANIMATION);
        }
    }

    /// Everything the pill thread keeps between frames.
    struct Pill {
        driver: Driver,
        raster: Option<GdiRaster>,
        surface: Option<Surface>,
        last_frame: Option<Instant>,
        /// The animation timer is running, so the time since the last frame
        /// is real animation time (after a pause it counts as zero).
        running: bool,
    }

    thread_local! {
        static PILL: RefCell<Pill> = RefCell::new(Pill {
            driver: Driver::new(),
            raster: None,
            surface: None,
            last_frame: None,
            running: false,
        });
    }

    /// The memory DC and DIB the layered window is updated from.
    struct Surface {
        dc: HDC,
        bitmap: HBITMAP,
        old_bitmap: HGDIOBJ,
        bits: *mut u8,
        width: i32,
        height: i32,
    }

    /// Advances the animation, draws a frame and shows it. Takes the window
    /// off screen once a leaving pill has faded out.
    unsafe fn tick(hwnd: HWND) {
        let started = Instant::now();
        let state = current_state();
        let dpi = match GetDpiForWindow(hwnd) {
            0 => 96,
            value => value,
        } as f32
            / 96.0;
        let user = user_scale();
        let gone = PILL.with(|cell| {
            let mut slot = cell.borrow_mut();
            let pill = &mut *slot;
            let now = Instant::now();
            let dt = match (pill.running, pill.last_frame) {
                (true, Some(last)) => now.duration_since(last).as_secs_f32(),
                _ => 0.0,
            };
            pill.last_frame = Some(now);
            if pill.raster.is_none() {
                pill.raster = GdiRaster::new();
            }
            let Some(raster) = pill.raster.as_mut() else {
                return false;
            };
            let info = pill
                .driver
                .frame(&state, dt, dpi, user, (1, 1), raster, &clipboard_phrase);
            if info.gone {
                pill.driver.reset();
                return true;
            }
            present(hwnd, &mut pill.surface, pill.driver.pixels(), &info, dpi, user);
            false
        });
        if gone {
            hide_window(hwnd);
        }
        record_render(started.elapsed().as_nanos() as u64);
    }

    unsafe fn present(
        hwnd: HWND,
        slot: &mut Option<Surface>,
        pixels: &[u8],
        info: &FrameInfo,
        dpi: f32,
        user: f32,
    ) {
        if slot.is_none() {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return;
            }
            *slot = Some(Surface {
                dc,
                bitmap: HBITMAP::default(),
                old_bitmap: HGDIOBJ::default(),
                bits: std::ptr::null_mut(),
                width: 0,
                height: 0,
            });
        }
        let Some(surface) = slot.as_mut() else {
            return;
        };
        // The DIB, only rebuilt when the window size changes.
        if surface.width != info.width || surface.height != info.height {
            let header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: info.width,
                    // Negative height: top-down rows, same order as our buffer.
                    biHeight: -info.height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(bitmap) =
                CreateDIBSection(surface.dc, &header, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                return;
            };
            let old = SelectObject(surface.dc, HGDIOBJ(bitmap.0));
            if surface.bitmap.is_invalid() {
                surface.old_bitmap = old;
            } else {
                let _ = DeleteObject(HGDIOBJ(surface.bitmap.0));
            }
            surface.bitmap = bitmap;
            surface.bits = bits as *mut u8;
            surface.width = info.width;
            surface.height = info.height;
        }
        let count = (info.width * info.height * 4) as usize;
        if surface.bits.is_null() || pixels.len() < count {
            return;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), surface.bits, count);

        // Bottom center of the primary work area, at the height the user set; the
        // resting shape bottom stays put no matter how big the window is, unless the
        // window would reach above the work area.
        let area = work_area();
        let above_rest = (info.height - info.bottom) as f32;
        let gap = bottom_gap(offset(), dpi, user, (area.bottom - area.top) as f32, above_rest);
        let x = area.left + (area.right - area.left - info.width) / 2;
        let y = area.bottom - gap.round() as i32 - (info.height - info.bottom);
        let point_dst = POINT { x, y };
        let size = SIZE {
            cx: info.width,
            cy: info.height,
        };
        let point_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // A null destination DC means the screen DC, so no GetDC per frame.
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&point_dst),
            Some(&size),
            surface.dc,
            Some(&point_src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
    }

    /// Work area of the primary monitor in physical pixels.
    unsafe fn work_area() -> RECT {
        let mut rect = RECT::default();
        let ok = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if ok.is_err() || rect.right <= rect.left {
            rect = RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            };
        }
        rect
    }

    /// GDI text into coverage masks: white text on black in a scratch DIB, the
    /// gray value is the coverage. Fonts, widths and masks are cached.
    pub(super) struct GdiRaster {
        dc: HDC,
        bitmap: HBITMAP,
        old_bitmap: HGDIOBJ,
        bits: *mut u8,
        scratch: (i32, i32),
        fonts: [HGDIOBJ; 3],
        ascent: [i32; 3],
        line: [i32; 3],
        extra: i32,
        sizes: (u32, u32, u32, u32),
        widths: [HashMap<String, f32>; 3],
        masks: [HashMap<String, Rc<Mask>>; 3],
    }

    impl GdiRaster {
        pub(super) fn new() -> Option<GdiRaster> {
            unsafe {
                let dc = CreateCompatibleDC(None);
                if dc.is_invalid() {
                    return None;
                }
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00ff_ffff));
                Some(GdiRaster {
                    dc,
                    bitmap: HBITMAP::default(),
                    old_bitmap: HGDIOBJ::default(),
                    bits: std::ptr::null_mut(),
                    scratch: (0, 0),
                    fonts: [HGDIOBJ::default(); 3],
                    ascent: [0; 3],
                    line: [0; 3],
                    extra: 0,
                    sizes: (0, 0, 0, 0),
                    widths: [HashMap::new(), HashMap::new(), HashMap::new()],
                    masks: [HashMap::new(), HashMap::new(), HashMap::new()],
                })
            }
        }

        /// The first face that exists; the last one is taken as is.
        unsafe fn make_font(&self, px: i32, faces: &[&str]) -> HGDIOBJ {
            for (index, face) in faces.iter().enumerate() {
                let wide: Vec<u16> = face.encode_utf16().chain(Some(0)).collect();
                let font = CreateFontW(
                    -px.max(1),
                    0,
                    0,
                    0,
                    FW_NORMAL.0 as i32,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET.0 as u32,
                    OUT_TT_PRECIS.0 as u32,
                    CLIP_DEFAULT_PRECIS.0 as u32,
                    ANTIALIASED_QUALITY.0 as u32,
                    FF_DONTCARE.0 as u32,
                    PCWSTR(wide.as_ptr()),
                );
                if font.is_invalid() {
                    continue;
                }
                let font = HGDIOBJ(font.0);
                if index + 1 == faces.len() {
                    return font;
                }
                let previous = SelectObject(self.dc, font);
                let mut name = [0u16; 64];
                GetTextFaceW(self.dc, Some(&mut name));
                SelectObject(self.dc, previous);
                let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                if String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case(face) {
                    return font;
                }
                let _ = DeleteObject(font);
            }
            HGDIOBJ::default()
        }

        unsafe fn select(&self, font: Font) {
            SelectObject(self.dc, self.fonts[font as usize]);
            SetTextCharacterExtra(self.dc, if font == Font::Tag { self.extra } else { 0 });
        }

        unsafe fn ensure_scratch(&mut self, width: i32, height: i32) -> bool {
            if !self.bits.is_null() && self.scratch.0 >= width && self.scratch.1 >= height {
                return true;
            }
            let width = width.max(self.scratch.0).max(64);
            let height = height.max(self.scratch.1).max(16);
            let header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let Ok(bitmap) = CreateDIBSection(self.dc, &header, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                return false;
            };
            let old = SelectObject(self.dc, HGDIOBJ(bitmap.0));
            if self.bitmap.is_invalid() {
                self.old_bitmap = old;
            } else {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
            self.bitmap = bitmap;
            self.bits = bits as *mut u8;
            self.scratch = (width, height);
            true
        }

        unsafe fn render(&mut self, font: Font, text: &str) -> Option<Rc<Mask>> {
            let index = font as usize;
            let wide: Vec<u16> = text.encode_utf16().collect();
            self.select(font);
            let mut size = SIZE::default();
            let _ = GetTextExtentPoint32W(self.dc, &wide, &mut size);
            // Room for overhangs and anti-aliasing on both sides.
            let pad = 2 + self.line[index] / 6;
            let width = (size.cx + 2 * pad).max(1);
            let height = self.line[index].max(1);
            if !self.ensure_scratch(width, height) {
                return None;
            }
            let stride = self.scratch.0 as usize * 4;
            for row in 0..height as usize {
                std::ptr::write_bytes(self.bits.add(row * stride), 0, width as usize * 4);
            }
            let _ = TextOutW(self.dc, pad, 0, &wide);
            let _ = GdiFlush();
            let mut coverage = vec![0u8; (width * height) as usize];
            for row in 0..height as usize {
                for column in 0..width as usize {
                    let pixel = self.bits.add(row * stride + column * 4);
                    let sum = *pixel as u32 + *pixel.add(1) as u32 + *pixel.add(2) as u32;
                    coverage[row * width as usize + column] = (sum / 3) as u8;
                }
            }
            Some(Rc::new(Mask {
                width,
                height,
                origin_x: pad,
                baseline: self.ascent[index],
                coverage,
            }))
        }
    }

    impl TextRaster for GdiRaster {
        fn configure(&mut self, text_px: f32, tag_px: f32, tag_extra: f32, key_px: f32) {
            let key = (text_px.to_bits(), tag_px.to_bits(), tag_extra.to_bits(), key_px.to_bits());
            if key == self.sizes && !self.fonts[0].is_invalid() {
                return;
            }
            unsafe {
                SelectObject(self.dc, GetStockObject(SYSTEM_FONT));
                for font in self.fonts {
                    if !font.is_invalid() {
                        let _ = DeleteObject(font);
                    }
                }
                self.fonts[0] = self.make_font(
                    text_px as i32,
                    &["Segoe UI Variable Text", "Segoe UI"],
                );
                self.fonts[1] = self.make_font(tag_px as i32, &["Cascadia Mono", "Consolas"]);
                self.fonts[2] = self.make_font(key_px as i32, &["Segoe UI Variable Text", "Segoe UI"]);
                self.extra = tag_extra.round() as i32;
                for index in 0..3 {
                    SelectObject(self.dc, self.fonts[index]);
                    let mut metrics = TEXTMETRICW::default();
                    let _ = GetTextMetricsW(self.dc, &mut metrics);
                    self.ascent[index] = metrics.tmAscent;
                    self.line[index] = metrics.tmHeight;
                }
            }
            self.sizes = key;
            for map in &mut self.widths {
                map.clear();
            }
            for map in &mut self.masks {
                map.clear();
            }
        }

        fn advance(&mut self, font: Font, text: &str) -> f32 {
            if text.is_empty() {
                return 0.0;
            }
            let index = font as usize;
            if let Some(width) = self.widths[index].get(text) {
                return *width;
            }
            let wide: Vec<u16> = text.encode_utf16().collect();
            let mut size = SIZE::default();
            unsafe {
                self.select(font);
                let _ = GetTextExtentPoint32W(self.dc, &wide, &mut size);
            }
            let mut width = size.cx as f32;
            if font == Font::Tag {
                width -= self.extra as f32;
            }
            if self.widths[index].len() > 4000 {
                self.widths[index].clear();
            }
            self.widths[index].insert(text.to_string(), width);
            width
        }

        fn mask(&mut self, font: Font, text: &str) -> Option<Rc<Mask>> {
            if text.is_empty() {
                return None;
            }
            let index = font as usize;
            if let Some(mask) = self.masks[index].get(text) {
                return Some(mask.clone());
            }
            let mask = unsafe { self.render(font, text)? };
            if self.masks[index].len() > 400 {
                self.masks[index].clear();
            }
            self.masks[index].insert(text.to_string(), mask.clone());
            Some(mask)
        }
    }

    impl Drop for GdiRaster {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, GetStockObject(SYSTEM_FONT));
                for font in self.fonts {
                    if !font.is_invalid() {
                        let _ = DeleteObject(font);
                    }
                }
                if !self.bitmap.is_invalid() {
                    SelectObject(self.dc, self.old_bitmap);
                    let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
                }
                let _ = DeleteDC(self.dc);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::test_support::write_png;
        use super::*;

        struct TestWindow(HWND);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }

        unsafe fn pump_for(ms: u64) {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
            while std::time::Instant::now() < until {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        /// Pumps until the pill's shape has settled (width, row height and text lines;
        /// the window shrinks only after that) and the window rect has not changed
        /// for 150 ms, at most `max_ms`.
        unsafe fn pump_until_still(hwnd: HWND, max_ms: u64) -> RECT {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(max_ms);
            let mut last = RECT::default();
            let mut still = 0;
            loop {
                pump_for(50);
                let mut now = RECT::default();
                GetWindowRect(hwnd, &mut now).unwrap();
                let same = (now.left, now.top, now.right, now.bottom)
                    == (last.left, last.top, last.right, last.bottom);
                let settled = PILL.with(|cell| {
                    let model = &cell.borrow().driver.model;
                    model.w.settled() && model.row_h.settled() && model.lines.settled()
                });
                still = if same && settled { still + 50 } else { 0 };
                last = now;
                if still >= 150 || std::time::Instant::now() >= until {
                    return last;
                }
            }
        }

        unsafe fn above(first: HWND, second: HWND) -> bool {
            let mut cursor = GetWindow(second, GW_HWNDPREV);
            for _ in 0..256 {
                let Ok(hwnd) = cursor else { return false };
                if hwnd == first {
                    return true;
                }
                if hwnd.0.is_null() {
                    return false;
                }
                cursor = GetWindow(hwnd, GW_HWNDPREV);
            }
            false
        }

        #[test]
        #[ignore = "Creates small native windows; run on an interactive Windows desktop"]
        fn pill_recovers_z_order_without_stealing_focus() {
            unsafe {
                let pill = TestWindow(create_window().unwrap());
                let competitor = TestWindow(
                    CreateWindowExW(
                        WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                        w!("STATIC"),
                        w!("Spechy Z-order test"),
                        WS_POPUP,
                        0,
                        0,
                        195,
                        52,
                        None,
                        None,
                        HINSTANCE(GetModuleHandleW(None).unwrap().0),
                        None,
                    )
                    .unwrap(),
                );
                for state in [
                    PillState::Idle,
                    PillState::Recording {
                        level: 0.3,
                        live_text: "Z-order regression test".into(),
                        mode: PillMode::Dictate,
                    },
                    PillState::Processing,
                    PillState::Error {
                        message: "Transcription failed.".into(),
                        retry: true,
                    },
                ] {
                    let name = format!("{state:?}");
                    *state_cell().lock().unwrap() = state;
                    apply_state(pill.0);
                    // The halftone pill keeps its window at the largest size of an
                    // animation and shrinks it only once the shape has settled, so a
                    // fixed short wait can measure a frame of a transition (Processing
                    // after a live transcript: the text fades out, then the surface sinks).
                    // The repair must not move or resize a pill at rest.
                    let before = pump_until_still(pill.0, 3000);
                    SetWindowPos(
                        competitor.0,
                        HWND_TOPMOST,
                        before.left,
                        before.top,
                        before.right - before.left,
                        before.bottom - before.top,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    )
                    .unwrap();
                    assert!(
                        above(competitor.0, pill.0),
                        "test must reproduce an occluded pill"
                    );
                    let focus = GetForegroundWindow();
                    pump_for(600);
                    assert!(
                        above(pill.0, competitor.0),
                        "visible pill must recover automatically"
                    );
                    assert_eq!(GetForegroundWindow(), focus, "repair must not steal focus");
                    let mut after = RECT::default();
                    GetWindowRect(pill.0, &mut after).unwrap();
                    assert_eq!(
                        (before.left, before.top, before.right, before.bottom),
                        (after.left, after.top, after.right, after.bottom),
                        "repair must not move or resize the pill ({name})"
                    );
                }
                // Also recover if an external tool removes the topmost style.
                SetWindowPos(
                    pill.0,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
                .unwrap();
                assert_eq!(
                    GetWindowLongW(pill.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0,
                    0
                );
                pump_for(600);
                assert_ne!(
                    GetWindowLongW(pill.0, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0,
                    0
                );

                *state_cell().lock().unwrap() = PillState::Hidden;
                apply_state(pill.0);
                pump_for(600);
                assert!(!IsWindowVisible(pill.0).as_bool());
                assert!(
                    KillTimer(pill.0, TIMER_Z_ORDER).is_err(),
                    "hidden pill must stop its timer"
                );
                // Simulate an already queued tick after hiding.
                window_proc(pill.0, WM_TIMER, WPARAM(TIMER_Z_ORDER), LPARAM(0));
                assert!(!IsWindowVisible(pill.0).as_bool());
                *state_cell().lock().unwrap() = PillState::Idle;
                apply_state(pill.0);
                assert!(IsWindowVisible(pill.0).as_bool());
                assert!(
                    above(pill.0, competitor.0),
                    "re-show must raise immediately"
                );
                hide_window(pill.0);
                *state_cell().lock().unwrap() = PillState::Hidden;
            }
        }

        /// Scripted speech level (the mockup's `speak`): words and syllables.
        fn speak(t: f32, seed: f32) -> f32 {
            let word = 0.45 + 0.55 * noise(t * 2.1 + seed * 3.1);
            let syllable = 0.3 + 0.7 * noise(t * 7.3 + seed * 7.7);
            (word * syllable).powf(0.55)
        }

        /// Composites a premultiplied BGRA frame on a solid background and
        /// scales it up with nearest neighbour (`zoom`), as RGBA.
        fn on_background(
            pixels: &[u8],
            width: i32,
            height: i32,
            background: &dyn Fn(i32, i32) -> [u8; 3],
            zoom: i32,
        ) -> (u32, u32, Vec<u8>) {
            let (zw, zh) = (width * zoom, height * zoom);
            let mut out = Vec::with_capacity((zw * zh * 4) as usize);
            for y in 0..zh {
                for x in 0..zw {
                    let index = (((y / zoom) * width + x / zoom) * 4) as usize;
                    let alpha = pixels[index + 3] as u32;
                    let background = background(x / zoom, y / zoom);
                    let over = |channel: u8, back: u8| {
                        (channel as u32 + back as u32 * (255 - alpha) / 255).min(255) as u8
                    };
                    out.extend_from_slice(&[
                        over(pixels[index + 2], background[0]),
                        over(pixels[index + 1], background[1]),
                        over(pixels[index], background[2]),
                        255,
                    ]);
                }
            }
            (zw as u32, zh as u32, out)
        }

        /// The pill size the user set (`pillScale` in the app's settings.json, read
        /// only), or 55 % when there is none.
        fn configured_scale() -> f32 {
            let path = std::env::var("APPDATA")
                .map(|dir| std::path::PathBuf::from(dir).join("com.remo.spechy").join("settings.json"));
            path.ok()
                .and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
                .and_then(|value| value.get("pillScale").and_then(|v| v.as_u64()))
                .map(|percent| percent.clamp(MIN_SCALE_PERCENT as u64, MAX_SCALE_PERCENT as u64) as f32 / 100.0)
                .unwrap_or(0.55)
        }

        /// One sheet at 175 % DPI and the configured pill size: the recording pill,
        /// PASTED and both hints with short and long shortcuts and phrases, settled,
        /// on a dark and a light background. `hints-compare.png`.
        fn hint_comparison(directory: &std::path::Path, style: &str) {
            let dpi = 1.75;
            let user = configured_scale();
            let phrase = || "paste clipboard".to_string();
            let mut raster = GdiRaster::new().unwrap();
            let mut shots: Vec<(u32, u32, Vec<u8>)> = Vec::new();
            let mut settle = |prepare: &dyn Fn(), state: PillState, light: bool| {
                prepare();
                let mut driver = Driver::new();
                let dt = 1.0 / 60.0;
                let mut info = None;
                // A hint comes after recording and processing, like in the app.
                for (s, seconds) in [
                    (PillState::Recording { level: 0.0, live_text: String::new(), mode: PillMode::Dictate }, 1.0),
                    (PillState::Processing, 0.5),
                    (state.clone(), 2.0),
                ] {
                    if matches!(state, PillState::Recording { .. }) && !matches!(s, PillState::Recording { .. }) {
                        break;
                    }
                    for i in 0..(seconds / dt) as usize {
                        let mut s = s.clone();
                        if let PillState::Recording { level, .. } = &mut s {
                            *level = speak(i as f32 * dt, 1.7);
                        }
                        info = Some(driver.frame(&s, dt, dpi, user, (1, 1), &mut raster, &phrase));
                    }
                }
                let info = info.unwrap();
                let wall = |x: i32, y: i32| {
                    if !light {
                        [0x17u8, 0x18, 0x1b]
                    } else if y % 9 < 3 && (x / 7) % 6 != 5 {
                        [0x8a, 0x86, 0x80]
                    } else {
                        [0xf1, 0xee, 0xe8]
                    }
                };
                shots.push(on_background(driver.pixels(), info.width, info.height, &wall, 1));
            };
            let key = |k: &'static str| move || set_paste_key(k);
            let say = |p: &'static str| move || *SAY_PHRASE.lock().unwrap() = p.to_string();
            let none = || {};
            let done = |tag| PillState::Done { tag: Some(tag) };
            let rec = PillState::Recording { level: 0.0, live_text: String::new(), mode: PillMode::Dictate };
            for light in [false, true] {
                settle(&none, rec.clone(), light);
                settle(&none, done(DoneTag::Pasted), light);
                settle(&key("Shift+Alt+Z"), done(DoneTag::NotPasted), light);
                settle(&say("paste clipboard"), done(DoneTag::SayClipboard), light);
                settle(&key("Ctrl+Shift+Alt+F12"), done(DoneTag::NotPasted), light);
                settle(&say("füge den inhalt der zwischenablage hier ein"), done(DoneTag::SayClipboard), light);
                settle(
                    &say("a very long clipboard phrase that nobody would say out loud but someone typed it into the settings anyway and it goes on and on and on"),
                    done(DoneTag::SayClipboard),
                    light,
                );
            }
            // Two rows (dark, light), the shots side by side, bottoms aligned.
            let per_row = shots.len() / 2;
            let gap = 12u32;
            let rows: Vec<&[(u32, u32, Vec<u8>)]> = shots.chunks(per_row).collect();
            let width = rows
                .iter()
                .map(|row| row.iter().map(|s| s.0 + gap).sum::<u32>() + gap)
                .max()
                .unwrap();
            let row_h: Vec<u32> = rows.iter().map(|row| row.iter().map(|s| s.1).max().unwrap()).collect();
            let height = row_h.iter().map(|h| h + gap).sum::<u32>() + gap;
            let mut sheet = vec![0x40u8; (width * height * 4) as usize];
            let mut top = gap;
            for (row, h) in rows.iter().zip(&row_h) {
                let mut left = gap;
                for (w, sh, rgba) in row.iter() {
                    let y0 = top + h - sh;
                    for y in 0..*sh {
                        let from = (y * w * 4) as usize;
                        let to = (((y0 + y) * width + left) * 4) as usize;
                        sheet[to..to + (*w * 4) as usize].copy_from_slice(&rgba[from..from + (*w * 4) as usize]);
                    }
                    left += w + gap;
                }
                top += h + gap;
            }
            let path = directory.join(format!("{style}_hints-compare.png"));
            write_png(&path, width, height, &sheet);
            println!("hint comparison at 175 % DPI, pill size {:.0} %: {}", user * 100.0, path.display());
            set_paste_key("Shift+Alt+Z");
        }

        /// Cells of equal size (the widest and tallest shot), shots centered and
        /// bottom aligned, rows of `per_row`, on an opaque grey sheet.
        fn grid(shots: &[(u32, u32, Vec<u8>)], per_row: usize) -> (u32, u32, Vec<u8>) {
            let gap = 10u32;
            let cell_w = shots.iter().map(|s| s.0).max().unwrap_or(1);
            let cell_h = shots.iter().map(|s| s.1).max().unwrap_or(1);
            let rows = shots.len().div_ceil(per_row) as u32;
            let width = per_row as u32 * (cell_w + gap) + gap;
            let height = rows * (cell_h + gap) + gap;
            let mut out = Vec::with_capacity((width * height * 4) as usize);
            for _ in 0..width * height {
                out.extend_from_slice(&[0x30, 0x30, 0x33, 0xff]);
            }
            for (index, (w, h, rgba)) in shots.iter().enumerate() {
                let left = gap + (index % per_row) as u32 * (cell_w + gap) + (cell_w - w) / 2;
                let top = gap + (index / per_row) as u32 * (cell_h + gap) + (cell_h - h);
                for y in 0..*h {
                    let from = (y * w * 4) as usize;
                    let to = (((top + y) * width + left) * 4) as usize;
                    out[to..to + (*w * 4) as usize].copy_from_slice(&rgba[from..from + (*w * 4) as usize]);
                }
            }
            (width, height, out)
        }

        /// Plays `state` for `seconds` at 60 fps (the level from `level` while
        /// recording); returns the last frame and the time spent drawing.
        #[allow(clippy::too_many_arguments)]
        fn play(
            driver: &mut Driver,
            raster: &mut GdiRaster,
            state: &PillState,
            seconds: f32,
            level: &dyn Fn(f32) -> f32,
            dpi: f32,
            user: f32,
        ) -> (FrameInfo, std::time::Duration, usize) {
            let phrase = || "paste clipboard".to_string();
            let frames = ((seconds * 60.0).round() as usize).max(1);
            let mut info = None;
            let mut spent = std::time::Duration::ZERO;
            for _ in 0..frames {
                let mut state = state.clone();
                if let PillState::Recording { level: value, .. } = &mut state {
                    *value = level(driver.model.clock);
                }
                let started = Instant::now();
                info = Some(driver.frame(&state, 1.0 / 60.0, dpi, user, (1, 1), raster, &phrase));
                spent += started.elapsed();
            }
            (info.unwrap(), spent, frames)
        }

        /// For each style at 175 % DPI and the pill size from settings.json (read
        /// only): `<style>_sheet.png` with every state like the mockup grid
        /// (idle, silence, speaking, pause, live text, command, prompt forge,
        /// writing, pasted, clipboard, copied, error, not pasted, say the phrase,
        /// long shortcut, long phrase, long error), `<style>_transition.png` with
        /// the mockup's two film strips (speaking to Writing at 0, 80, 160, 240,
        /// 320, 420, 560, 800 ms; Writing to Pasted at 0, 60, 120, 180, 240, 320,
        /// 420, 700 ms) plus Command giving way to the meter, and the cost per frame.
        fn style_sheets(directory: &std::path::Path, style: PillStyle) {
            let dpi = 1.75;
            let user = configured_scale();
            let mut raster = GdiRaster::new().unwrap();
            let dark = |_: i32, _: i32| [0x17u8, 0x18, 0x1b];
            let snap = |driver: &Driver, info: FrameInfo| on_background(driver.pixels(), info.width, info.height, &dark, 1);
            let speech = |t: f32| speak(t, 1.7);
            let silent = |_: f32| 0.0;
            let rec = |text: &str, mode: PillMode| PillState::Recording { level: 0.0, live_text: text.into(), mode };
            let done = |tag| PillState::Done { tag: Some(tag) };
            let new_driver = || {
                let mut driver = Driver::new();
                driver.style = Some(style);
                driver
            };
            set_paste_key("Shift+Alt+Z");
            *SAY_PHRASE.lock().unwrap() = "paste clipboard".into();

            // Cost per frame: meter while speaking, a word, a hint coming in.
            let mut driver = new_driver();
            let (_, meter, n1) = play(&mut driver, &mut raster, &rec("", PillMode::Dictate), 3.0, &speech, dpi, user);
            let (_, word, n2) = play(&mut driver, &mut raster, &PillState::Processing, 1.0, &silent, dpi, user);
            let (_, hint, n3) = play(&mut driver, &mut raster, &done(DoneTag::NotPasted), 1.0, &silent, dpi, user);
            let ms = |d: std::time::Duration, n: usize| d.as_secs_f64() * 1000.0 / n as f64;
            println!(
                "{}: {:.3} ms per frame speaking, {:.3} ms Writing, {:.3} ms not-pasted hint (175 % DPI, {:.0} % pill)",
                style.id(),
                ms(meter, n1),
                ms(word, n2),
                ms(hint, n3),
                user * 100.0
            );

            let mut shots = Vec::new();
            let lead = |driver: &mut Driver, raster: &mut GdiRaster| {
                play(driver, raster, &rec("", PillMode::Dictate), 1.4, &speech, dpi, user);
                play(driver, raster, &PillState::Processing, 0.6, &silent, dpi, user);
            };
            // Idle, silence, speaking, a pause after speech.
            let mut driver = new_driver();
            let (info, ..) = play(&mut driver, &mut raster, &PillState::Idle, 0.8, &silent, dpi, user);
            shots.push(snap(&driver, info));
            let mut driver = new_driver();
            let (info, ..) = play(&mut driver, &mut raster, &rec("", PillMode::Dictate), 1.2, &silent, dpi, user);
            shots.push(snap(&driver, info));
            let mut driver = new_driver();
            let (info, ..) = play(&mut driver, &mut raster, &rec("", PillMode::Dictate), 2.4, &speech, dpi, user);
            shots.push(snap(&driver, info));
            let (info, ..) = play(&mut driver, &mut raster, &rec("", PillMode::Dictate), 0.3, &silent, dpi, user);
            shots.push(snap(&driver, info));
            // Live text.
            let mut driver = new_driver();
            let (info, ..) = play(
                &mut driver,
                &mut raster,
                &rec("Kannst du mir die Notizen von heute schicken?", PillMode::Dictate),
                2.5,
                &speech,
                dpi,
                user,
            );
            shots.push(snap(&driver, info));
            // Command, prompt forge and the scratchpad at the start.
            for mode in [PillMode::Command, PillMode::Forge, PillMode::Scratchpad] {
                let mut driver = new_driver();
                let (info, ..) = play(&mut driver, &mut raster, &rec("", mode), 0.6, &silent, dpi, user);
                shots.push(snap(&driver, info));
            }
            // The scratchpad while its text is written, then Added.
            let mut driver = new_driver();
            play(&mut driver, &mut raster, &rec("", PillMode::Scratchpad), 1.4, &speech, dpi, user);
            let (info, ..) = play(&mut driver, &mut raster, &PillState::Processing, 1.0, &silent, dpi, user);
            shots.push(snap(&driver, info));
            let (info, ..) = play(&mut driver, &mut raster, &done(DoneTag::Scratchpad), 1.0, &silent, dpi, user);
            shots.push(snap(&driver, info));
            // Writing, then the done words.
            let mut driver = new_driver();
            play(&mut driver, &mut raster, &rec("", PillMode::Dictate), 1.4, &speech, dpi, user);
            let (info, ..) = play(&mut driver, &mut raster, &PillState::Processing, 1.0, &silent, dpi, user);
            shots.push(snap(&driver, info));
            for tag in [DoneTag::Pasted, DoneTag::Clipboard, DoneTag::Copied] {
                let mut driver = new_driver();
                lead(&mut driver, &mut raster);
                let (info, ..) = play(&mut driver, &mut raster, &done(tag), 1.0, &silent, dpi, user);
                shots.push(snap(&driver, info));
            }
            // Error, hints, long variants.
            let error = |message: &str, retry: bool| PillState::Error { message: message.into(), retry };
            let cases: Vec<(&str, &str, PillState)> = vec![
                ("Shift+Alt+Z", "paste clipboard", error("Transcription failed.", true)),
                ("Shift+Alt+Z", "paste clipboard", done(DoneTag::NotPasted)),
                ("Shift+Alt+Z", "paste clipboard", done(DoneTag::SayClipboard)),
                ("Ctrl+Shift+Alt+F12", "paste clipboard", done(DoneTag::NotPasted)),
                ("Shift+Alt+Z", "füge den Inhalt der Zwischenablage hier ein", done(DoneTag::SayClipboard)),
                (
                    "Shift+Alt+Z",
                    "paste clipboard",
                    error(
                        "Could not start. The microphone could not be opened: the device is in use by another application or was unplugged.",
                        false,
                    ),
                ),
            ];
            for (key, phrase, state) in cases {
                set_paste_key(key);
                *SAY_PHRASE.lock().unwrap() = phrase.into();
                let mut driver = new_driver();
                lead(&mut driver, &mut raster);
                let (info, ..) = play(&mut driver, &mut raster, &state, 1.2, &silent, dpi, user);
                shots.push(snap(&driver, info));
            }
            let (w, h, rgba) = grid(&shots, 3);
            let path = directory.join(format!("{}_sheet.png", style.id()));
            write_png(&path, w, h, &rgba);
            println!("{}", path.display());

            // The mockup's film strips, plus Command giving way to the meter.
            let mut strips = Vec::new();
            let mut driver = new_driver();
            let (info, ..) = play(&mut driver, &mut raster, &rec("", PillMode::Dictate), 2.0, &speech, dpi, user);
            strips.push(snap(&driver, info));
            let mut at = 0.0;
            for ms in [80.0, 160.0, 240.0, 320.0, 420.0, 560.0, 800.0] {
                let (info, ..) = play(&mut driver, &mut raster, &PillState::Processing, (ms - at) / 1000.0, &silent, dpi, user);
                strips.push(snap(&driver, info));
                at = ms;
            }
            let (info, ..) = play(&mut driver, &mut raster, &PillState::Processing, 0.4, &silent, dpi, user);
            strips.push(snap(&driver, info));
            let mut at = 0.0;
            for ms in [60.0, 120.0, 180.0, 240.0, 320.0, 420.0, 700.0] {
                let (info, ..) =
                    play(&mut driver, &mut raster, &done(DoneTag::Pasted), (ms - at) / 1000.0, &silent, dpi, user);
                strips.push(snap(&driver, info));
                at = ms;
            }
            let mut driver = new_driver();
            let (info, ..) = play(&mut driver, &mut raster, &rec("", PillMode::Command), 1.0, &silent, dpi, user);
            strips.push(snap(&driver, info));
            let mut at = 0.0;
            for ms in [100.0, 200.0, 300.0, 450.0, 700.0, 1000.0, 1400.0] {
                let (info, ..) =
                    play(&mut driver, &mut raster, &rec("", PillMode::Command), (ms - at) / 1000.0, &speech, dpi, user);
                strips.push(snap(&driver, info));
                at = ms;
            }
            let (w, h, rgba) = grid(&strips, 8);
            let path = directory.join(format!("{}_transition.png", style.id()));
            write_png(&path, w, h, &rgba);
            println!("{}", path.display());
            set_paste_key("Shift+Alt+Z");
            *SAY_PHRASE.lock().unwrap() = "paste clipboard".into();
        }

        /// Renders every pill state with the real GDI text but without a
        /// window (no microphone, nothing on screen), following the mockup's
        /// script frame by frame, and writes PNGs per size:
        /// `100` (100 % DPI, 100 % pill), `70` (the default pill size),
        /// `remo` (175 % DPI, 55 % pill), `x3` (300 %, for detail) and
        /// `70-zoom4` (the default size enlarged 4x with visible pixels).
        /// Output: SPECHY_PILL_SHOTS or %TEMP%\spechy-pill-render.
        #[test]
        #[ignore = "Writes PNG frames of every pill state (offscreen, no window)"]
        fn pill_render_states() {
            let directory = std::env::var("SPECHY_PILL_SHOTS")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir().join("spechy-pill-render"));
            std::fs::create_dir_all(&directory).unwrap();
            // `remo`: 175 % DPI and the pill size from settings.json.
            let remo = configured_scale();
            let configs: [(&str, f32, f32, i32); 6] = [
                ("100", 1.0, 1.0, 1),
                ("70", 1.0, 0.7, 1),
                ("70-zoom4", 1.0, 0.7, 4),
                ("remo", 1.75, remo, 1),
                ("remo-light", 1.75, remo, 1),
                ("x3", 3.0, 1.0, 1),
            ];
            // Every style, files prefixed with its id (halftone_02-recording_remo.png).
            for style in PillStyle::ALL {
            STYLE.store(style.index(), Ordering::SeqCst);
            let tag = style.id();
            style_sheets(&directory, style);
            hint_comparison(&directory, tag);
            let dark = |_: i32, _: i32| [0x17u8, 0x18, 0x1b];
            // A light document: every few rows a line of grey "text".
            let light = |x: i32, y: i32| {
                if y % 9 < 3 && (x / 7) % 6 != 5 {
                    [0x8a, 0x86, 0x80]
                } else {
                    [0xf1, 0xee, 0xe8]
                }
            };
            let dt = 1.0 / 60.0;
            for (name, dpi, user, zoom) in configs {
                let wall: &dyn Fn(i32, i32) -> [u8; 3] =
                    if name.ends_with("light") { &light } else { &dark };
                let mut raster = GdiRaster::new().unwrap();
                let phrase = || "paste clipboard".to_string();
                let mut shoot = |driver: &mut Driver,
                                 state: &PillState,
                                 seconds: f32,
                                 level: &dyn Fn(f32) -> f32,
                                 shot: Option<&str>| {
                    let frames = (seconds / dt).round() as usize;
                    let mut info = None;
                    for _ in 0..frames.max(1) {
                        let mut state = state.clone();
                        if let PillState::Recording { level: value, .. } = &mut state {
                            *value = level(driver.model.clock);
                        }
                        info = Some(driver.frame(&state, dt, dpi, user, (1, 1), &mut raster, &phrase));
                    }
                    if let (Some(shot), Some(info)) = (shot, info) {
                        let (w, h, rgba) =
                            on_background(driver.pixels(), info.width, info.height, wall, zoom);
                        let path = directory.join(format!("{tag}_{shot}_{name}.png"));
                        write_png(&path, w, h, &rgba);
                        println!("{}", path.display());
                    }
                };
                let speech = |t: f32| speak(t, 1.7);
                let gated = |t: f32| {
                    // Two phrases with a pause, like the mockup script.
                    let gate = smooth((t % 3.0 - 0.3) / 0.12) * smooth((2.2 - t % 3.0) / 0.16);
                    gate * speak(t, 1.7)
                };
                let silent = |_: f32| 0.0;
                let rec = |text: &str, mode: PillMode| PillState::Recording {
                    level: 0.0,
                    live_text: text.into(),
                    mode,
                };

                // Run 1: idle, recording, live text, processing, pasted.
                let mut driver = Driver::new();
                set_skin(None);
                shoot(&mut driver, &PillState::Idle, 0.8, &silent, Some("01-idle"));
                shoot(&mut driver, &rec("", PillMode::Dictate), 4.2, &speech, Some("02-recording"));
                let chunks = [
                    "Kannst du mir die Notizen",
                    "Kannst du mir die Notizen von heute schicken?",
                    "Kannst du mir die Notizen von heute schicken? Am besten noch vor dem",
                    "Kannst du mir die Notizen von heute schicken? Am besten noch vor dem Meeting.",
                ];
                let started = Instant::now();
                for chunk in &chunks[..3] {
                    shoot(&mut driver, &rec(chunk, PillMode::Dictate), 1.4, &gated, None);
                }
                // Frame cost while recording with a typing transcript (4.2 s at 60 fps).
                println!(
                    "{name}: {:.2} ms per live-text frame",
                    started.elapsed().as_secs_f64() * 1000.0 / (3.0 * 1.4 * 60.0)
                );
                shoot(&mut driver, &rec(chunks[3], PillMode::Dictate), 1.6, &gated, Some("03-live-text"));
                shoot(&mut driver, &PillState::Processing, 0.7, &silent, Some("04-processing"));
                let pasted = PillState::Done { tag: Some(DoneTag::Pasted) };
                shoot(&mut driver, &pasted, 0.1, &silent, Some("05a-pasted-0.10"));
                shoot(&mut driver, &pasted, 0.1, &silent, Some("05b-pasted-0.20"));
                shoot(&mut driver, &pasted, 0.1, &silent, Some("05c-pasted-0.30"));
                shoot(&mut driver, &pasted, 0.15, &silent, Some("05d-pasted-0.45"));
                shoot(&mut driver, &pasted, 0.85, &silent, Some("05e-pasted-1.30"));

                // Run 2: the clipboard command.
                let mut driver = Driver::new();
                shoot(&mut driver, &PillState::Idle, 0.8, &silent, None);
                shoot(&mut driver, &rec("Hier ist der Link zum Entwurf:", PillMode::Dictate), 2.0, &gated, None);
                shoot(
                    &mut driver,
                    &rec("Hier ist der Link zum Entwurf: paste clipboard", PillMode::Dictate),
                    1.6,
                    &silent,
                    Some("06-clipboard-command"),
                );
                shoot(&mut driver, &PillState::Processing, 1.4, &silent, None);
                shoot(
                    &mut driver,
                    &PillState::Done { tag: Some(DoneTag::Clipboard) },
                    0.6,
                    &silent,
                    Some("07-clipboard-pasted"),
                );

                // Run 2b: Ctrl+V went nowhere; the pill names the paste-last shortcut.
                let mut driver = Driver::new();
                set_paste_key("Shift+Alt+Z");
                shoot(&mut driver, &rec("", PillMode::Dictate), 1.4, &speech, None);
                shoot(&mut driver, &PillState::Processing, 0.6, &silent, None);
                shoot(
                    &mut driver,
                    &PillState::Done { tag: Some(DoneTag::NotPasted) },
                    1.2,
                    &silent,
                    Some("07b-not-pasted"),
                );

                // Run 2c: the user pasted by hand right after; the pill comes back from
                // hidden with the spoken clipboard command.
                let mut driver = Driver::new();
                if let Ok(mut p) = SAY_PHRASE.lock() {
                    *p = "paste clipboard".into();
                }
                shoot(&mut driver, &PillState::Hidden, 0.3, &silent, None);
                shoot(
                    &mut driver,
                    &PillState::Done { tag: Some(DoneTag::SayClipboard) },
                    0.12,
                    &silent,
                    Some("07c-say-clipboard-0.12"),
                );
                shoot(
                    &mut driver,
                    &PillState::Done { tag: Some(DoneTag::SayClipboard) },
                    1.2,
                    &silent,
                    Some("07d-say-clipboard"),
                );

                // Run 3: a retryable error.
                let mut driver = Driver::new();
                shoot(&mut driver, &PillState::Idle, 0.8, &silent, None);
                shoot(&mut driver, &rec("", PillMode::Dictate), 1.6, &speech, None);
                shoot(&mut driver, &PillState::Processing, 1.4, &silent, None);
                shoot(
                    &mut driver,
                    &PillState::Error {
                        message: "Transcription failed.".into(),
                        retry: true,
                    },
                    1.2,
                    &silent,
                    Some("08-error"),
                );

                // A skin tints only the recording dots.
                let mut driver = Driver::new();
                set_skin(Some("pill-mint"));
                shoot(&mut driver, &rec("", PillMode::Dictate), 1.6, &speech, Some("09-skin-mint"));
                shoot(&mut driver, &PillState::Processing, 1.2, &silent, Some("09b-skin-after"));
                set_skin(None);

                // Command and prompt forge name themselves.
                let mut driver = Driver::new();
                shoot(&mut driver, &rec("", PillMode::Command), 1.4, &speech, Some("10-command"));
                let mut driver = Driver::new();
                shoot(&mut driver, &rec("", PillMode::Forge), 1.4, &speech, Some("11-forge"));

                // The scratchpad chord: named at the start, the meter once the user
                // speaks, named again while its text is written, then Added.
                let mut driver = Driver::new();
                shoot(&mut driver, &rec("", PillMode::Scratchpad), 0.6, &silent, Some("17a-scratchpad"));
                shoot(&mut driver, &rec("", PillMode::Scratchpad), 1.4, &speech, Some("17b-scratchpad-speaking"));
                shoot(&mut driver, &PillState::Processing, 1.0, &silent, Some("17c-scratchpad-writing"));
                shoot(
                    &mut driver,
                    &PillState::Done { tag: Some(DoneTag::Scratchpad) },
                    1.0,
                    &silent,
                    Some("17d-scratchpad-added"),
                );

                // Reduced motion: one calm static shape.
                let mut driver = Driver::new();
                driver.set_reduced(true);
                shoot(
                    &mut driver,
                    &rec("Reduced motion shows the text at once.", PillMode::Dictate),
                    1.0,
                    &speech,
                    Some("12-reduced"),
                );

                // A long hands-free transcript: older lines leave at the top.
                let mut driver = Driver::new();
                let long = "Das ist ein deutlich laengerer Test des Live-Transkripts, der ueber \
                    mehrere Zeilen laeuft, damit man sieht, wie die Pill nach oben waechst und \
                    aeltere Zeilen oben aus dem sichtbaren Bereich verschwinden. Noch ein Satz. \
                    Und noch einer, damit es wirklich mehr als vier Zeilen werden.";
                shoot(&mut driver, &rec(long, PillMode::Dictate), 4.0, &gated, Some("16-live-long"));

                // A non-retryable error with a long message.
                let mut driver = Driver::new();
                shoot(
                    &mut driver,
                    &PillState::Error {
                        message: "Could not start. The microphone could not be opened: \
                            the device is in use by another application or was unplugged."
                            .into(),
                        retry: false,
                    },
                    1.2,
                    &silent,
                    Some("13-error-long"),
                );

                // Mid transitions: the tag swap and the appear.
                let mut driver = Driver::new();
                shoot(&mut driver, &rec("", PillMode::Dictate), 1.4, &speech, None);
                shoot(&mut driver, &PillState::Processing, 0.6, &silent, None);
                shoot(
                    &mut driver,
                    &PillState::Done { tag: Some(DoneTag::Pasted) },
                    0.1,
                    &silent,
                    Some("14-swap-mid"),
                );
                let mut driver = Driver::new();
                shoot(&mut driver, &rec("", PillMode::Dictate), 0.08, &speech, Some("15-appear-mid"));
            }
            }
        }
    }

    pub fn make_dpi_aware() {
        unsafe {
            // Best effort: Tauri already does this in the app, the demo does not.
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
    }
}

// ------------------------------------------------------------------ Linux

/// Linux (Wayland first, Hyprland in mind): a GTK3 window turned into a
/// wlr-layer-shell surface on the overlay layer, anchored bottom center, never
/// taking keyboard focus. The pixels come from the same `Driver` as on
/// Windows, copied into a cairo ARGB32 image (same premultiplied BGRA byte
/// order on little endian); text masks come from pango. Without layer-shell
/// support it falls back to an undecorated, non-focusable keep-above window.
/// Everything here runs on the GTK main thread; other threads only touch the
/// shared state cell and schedule `apply_state` through the main context.
#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use gtk::prelude::*;
    use gtk::{cairo, gdk, glib, pango};
    use gtk_layer_shell::LayerShell;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// Animation tick while something moves.
    const FRAME_MS: u64 = 16;
    /// Fontconfig resolves these to the system UI sans and monospace.
    const TEXT_FAMILY: &str = "Sans";
    const TAG_FAMILY: &str = "Monospace";

    // The safe binding for this needs the crate feature `v0_5`; the symbol is in
    // every gtk-layer-shell >= 0.5, which gtk-layer-shell-sys already links.
    extern "C" {
        fn gtk_layer_is_supported() -> std::os::raw::c_int;
    }

    struct Surface {
        window: gtk::Window,
        /// True when the window is a layer-shell surface.
        layer: bool,
        /// The frame shown by the draw handler, in physical pixels.
        frame: Option<cairo::ImageSurface>,
        width: i32,
        height: i32,
        driver: Driver,
        raster: PangoRaster,
        last_frame: Option<Instant>,
        /// The tick is running, so the time since the last frame is real
        /// animation time (after a pause it counts as zero).
        running: bool,
        /// Last logical window size, bottom margin and input rectangle applied.
        window_size: (i32, i32),
        margin: i32,
        input_rect: Option<(i32, i32, i32, i32)>,
        retry_cursor: Option<bool>,
    }

    thread_local! {
        static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
        static TICK: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
        static HIDE_TIMER: RefCell<Option<glib::SourceId>> = const { RefCell::new(None) };
    }

    /// Pango text into coverage masks (A8 cairo images), cached.
    struct PangoRaster {
        window: gtk::Window,
        sizes: (u32, u32, u32, u32),
        px: [f32; 3],
        extra: f32,
        widths: [HashMap<String, f32>; 3],
        masks: [HashMap<String, Rc<Mask>>; 3],
    }

    impl PangoRaster {
        fn new(window: gtk::Window) -> PangoRaster {
            PangoRaster {
                window,
                sizes: (0, 0, 0, 0),
                px: [TEXT_FONT, TAG_FONT, KEY_FONT],
                extra: 1.0,
                widths: [HashMap::new(), HashMap::new(), HashMap::new()],
                masks: [HashMap::new(), HashMap::new(), HashMap::new()],
            }
        }

        fn layout(&self, font: Font, text: &str) -> pango::Layout {
            let layout = self.window.create_pango_layout(Some(text));
            let family = if font == Font::Tag { TAG_FAMILY } else { TEXT_FAMILY };
            let mut description = pango::FontDescription::from_string(family);
            description.set_weight(pango::Weight::Normal);
            // Absolute size is in device pixels, like CreateFontW's negative height.
            description.set_absolute_size(self.px[font as usize] as f64 * pango::SCALE as f64);
            layout.set_font_description(Some(&description));
            if font == Font::Tag && self.extra > 0.0 {
                let attributes = pango::AttrList::new();
                attributes.insert(pango::AttrInt::new_letter_spacing(
                    (self.extra * pango::SCALE as f32) as i32,
                ));
                layout.set_attributes(Some(&attributes));
            }
            layout
        }
    }

    impl TextRaster for PangoRaster {
        fn configure(&mut self, text_px: f32, tag_px: f32, tag_extra: f32, key_px: f32) {
            let key = (text_px.to_bits(), tag_px.to_bits(), tag_extra.to_bits(), key_px.to_bits());
            if key == self.sizes {
                return;
            }
            self.sizes = key;
            self.px = [text_px, tag_px, key_px];
            self.extra = tag_extra;
            for map in &mut self.widths {
                map.clear();
            }
            for map in &mut self.masks {
                map.clear();
            }
        }

        fn advance(&mut self, font: Font, text: &str) -> f32 {
            if text.is_empty() {
                return 0.0;
            }
            let index = font as usize;
            if let Some(width) = self.widths[index].get(text) {
                return *width;
            }
            let (width, _) = self.layout(font, text).pixel_size();
            let mut width = width as f32;
            if font == Font::Tag {
                width -= self.extra;
            }
            if self.widths[index].len() > 4000 {
                self.widths[index].clear();
            }
            self.widths[index].insert(text.to_string(), width);
            width
        }

        fn mask(&mut self, font: Font, text: &str) -> Option<Rc<Mask>> {
            if text.is_empty() {
                return None;
            }
            let index = font as usize;
            if let Some(mask) = self.masks[index].get(text) {
                return Some(mask.clone());
            }
            let layout = self.layout(font, text);
            let (layout_width, layout_height) = layout.pixel_size();
            let pad = 2 + layout_height / 6;
            let width = (layout_width + 2 * pad).max(1);
            let height = layout_height.max(1);
            let mut image = cairo::ImageSurface::create(cairo::Format::A8, width, height).ok()?;
            {
                let cr = cairo::Context::new(&image).ok()?;
                gtk::render_layout(&self.window.style_context(), &cr, pad as f64, 0.0, &layout);
            }
            image.flush();
            let stride = image.stride() as usize;
            let mut coverage = vec![0u8; (width * height) as usize];
            {
                let data = image.data().ok()?;
                let row_bytes = width as usize;
                for row in 0..height as usize {
                    coverage[row * row_bytes..(row + 1) * row_bytes]
                        .copy_from_slice(&data[row * stride..row * stride + row_bytes]);
                }
            }
            let mask = Rc::new(Mask {
                width,
                height,
                origin_x: pad,
                baseline: layout.baseline() / pango::SCALE,
                coverage,
            });
            if self.masks[index].len() > 400 {
                self.masks[index].clear();
            }
            self.masks[index].insert(text.to_string(), mask.clone());
            Some(mask)
        }
    }

    pub fn start(
        cancel: Box<dyn Fn() + Send>,
        confirm: Box<dyn Fn() + Send>,
    ) -> Result<(), String> {
        let _ = CALLBACKS.set(Mutex::new(Callbacks { cancel, confirm }));
        if gtk::is_initialized_main_thread() {
            create_window()
        } else if gtk::is_initialized() {
            glib::idle_add_once(|| {
                if let Err(error) = create_window() {
                    log::error!("the pill window could not be created: {error}");
                }
            });
            Ok(())
        } else {
            Err("GTK is not initialized; the pill needs the GTK main loop.".to_string())
        }
    }

    /// Schedules a state update on the GTK main thread. Never runs inline, so
    /// a caller on the main thread cannot re-enter a running render.
    pub fn notify() {
        if STARTED.load(Ordering::SeqCst) {
            glib::idle_add_once(apply_state);
        }
    }

    fn layer_shell_supported() -> bool {
        unsafe { gtk_layer_is_supported() != 0 }
    }

    pub(super) fn create_window() -> Result<(), String> {
        if SURFACE.with(|cell| cell.borrow().is_some()) {
            return Ok(());
        }
        let display = gdk::Display::default().ok_or("No display for the pill window")?;
        let layer = layer_shell_supported();
        let x11 = display.type_().name().contains("X11");
        // On X11 an override-redirect popup is the reliable way to sit on top
        // without focus; on Wayland a popup needs a parent, so use a toplevel.
        let kind = if !layer && x11 {
            gtk::WindowType::Popup
        } else {
            gtk::WindowType::Toplevel
        };
        let window = gtk::Window::new(kind);
        window.set_title("Spechy");
        window.set_decorated(false);
        window.set_resizable(false);
        window.set_accept_focus(false);
        window.set_focus_on_map(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_app_paintable(true);
        if let Some(visual) = display.default_screen().rgba_visual() {
            window.set_visual(Some(&visual));
        } else {
            log::warn!("pill: no RGBA visual, the pill will not be transparent");
        }

        if layer {
            window.init_layer_shell();
            window.set_namespace("spechy-pill");
            window.set_layer(gtk_layer_shell::Layer::Overlay);
            window.set_anchor(gtk_layer_shell::Edge::Bottom, true);
            window.set_keyboard_interactivity(false);
            window.set_exclusive_zone(0);
        } else {
            log::warn!("pill: layer-shell not supported, using a keep-above window");
            window.set_keep_above(true);
            window.set_type_hint(gdk::WindowTypeHint::Notification);
        }

        window.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
        window.connect_draw(|widget, cr| {
            cr.set_operator(cairo::Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            SURFACE.with(|cell| {
                let Ok(slot) = cell.try_borrow() else { return };
                let Some(surface) = slot.as_ref() else { return };
                let Some(frame) = surface.frame.as_ref() else {
                    return;
                };
                let dev = widget.scale_factor().max(1) as f64;
                let (x, y) = frame_origin(widget, surface);
                cr.save().ok();
                cr.scale(1.0 / dev, 1.0 / dev);
                if cr.set_source_surface(frame, x, y).is_ok() {
                    let _ = cr.paint();
                }
                // Restoring drops the reference to the frame, so the next
                // render gets exclusive access to its pixels again.
                cr.restore().ok();
            });
            glib::Propagation::Stop
        });
        window.connect_button_press_event(|widget, event| {
            on_button_press(widget, event);
            glib::Propagation::Stop
        });
        window.connect_scale_factor_notify(|_| notify());

        let raster = PangoRaster::new(window.clone());
        SURFACE.with(|cell| {
            *cell.borrow_mut() = Some(Surface {
                window,
                layer,
                frame: None,
                width: 0,
                height: 0,
                driver: Driver::new(),
                raster,
                last_frame: None,
                running: false,
                window_size: (0, 0),
                margin: -1,
                input_rect: None,
                retry_cursor: None,
            });
        });
        Ok(())
    }

    /// Where the frame's top left sits in the window, in physical pixels. The
    /// shape lives at the bottom center of the frame and the window is anchored
    /// bottom center, so aligning bottom centers keeps the pill in place even
    /// for the frame or two before the compositor applied a new window size.
    fn frame_origin(widget: &gtk::Window, surface: &Surface) -> (f64, f64) {
        let dev = widget.scale_factor().max(1) as f64;
        let alloc_width = widget.allocated_width() as f64 * dev;
        let alloc_height = widget.allocated_height() as f64 * dev;
        (
            ((alloc_width - surface.width as f64) / 2.0).round(),
            alloc_height - surface.height as f64,
        )
    }

    fn on_button_press(widget: &gtk::Window, event: &gdk::EventButton) {
        // Windows reacts to WM_LBUTTONDOWN only; GTK also sends 2BUTTON_PRESS.
        if event.button() != 1 || event.event_type() != gdk::EventType::ButtonPress {
            return;
        }
        let origin = SURFACE.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|slot| slot.as_ref().map(|surface| frame_origin(widget, surface)))
        });
        let Some((origin_x, origin_y)) = origin else {
            return;
        };
        let dev = widget.scale_factor().max(1) as f64;
        let (event_x, event_y) = event.position();
        let x = (event_x * dev - origin_x) as f32;
        let y = (event_y * dev - origin_y) as f32;
        if dispatch_click(click_target(x, y)) {
            // Never inline: we may be inside a draw or render borrow.
            glib::idle_add_once(apply_state);
        }
    }

    fn arm_hide_timer(ms: u64) {
        cancel_hide_timer();
        let id = glib::timeout_add_local_once(Duration::from_millis(ms), || {
            // Fired: the source is gone, only forget its id.
            HIDE_TIMER.with(|cell| cell.borrow_mut().take());
            if finish_done() {
                apply_state();
            }
        });
        HIDE_TIMER.with(|cell| *cell.borrow_mut() = Some(id));
    }

    fn cancel_hide_timer() {
        if let Some(id) = HIDE_TIMER.with(|cell| cell.borrow_mut().take()) {
            id.remove();
        }
    }

    fn window() -> Option<gtk::Window> {
        SURFACE.with(|cell| cell.borrow().as_ref().map(|surface| surface.window.clone()))
    }

    fn hide_window() {
        if let Some(window) = window() {
            window.hide();
        }
    }

    /// GTK's "enable animations" off means reduced motion.
    fn reduced_motion() -> bool {
        gtk::Settings::default()
            .map(|settings| !settings.property::<bool>("gtk-enable-animations"))
            .unwrap_or(false)
    }

    fn driver_flags() -> (bool, bool) {
        SURFACE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|surface| (surface.driver.on_screen(), surface.driver.leaving()))
                .unwrap_or((false, true))
        })
    }

    pub(super) fn apply_state() {
        STAT_UPDATES.fetch_add(1, Ordering::Relaxed);
        let Some(window) = window() else { return };
        let state = settle_state();

        // Arm the hide timer exactly once per Done, drop it in every other state.
        if matches!(state, PillState::Done { .. }) {
            arm_hide_timer(done_visible_ms(&state));
        } else {
            cancel_hide_timer();
        }

        let (on_screen, leaving) = driver_flags();
        if is_stale_done(&state, on_screen, leaving) {
            cancel_hide_timer();
            drop_stale_done();
            return;
        }

        let state = current_state();
        if matches!(state, PillState::Hidden) && !on_screen {
            sync_timer();
            hide_window();
            return;
        }

        let reduced = reduced_motion();
        SURFACE.with(|cell| {
            if let Some(surface) = cell.borrow_mut().as_mut() {
                surface.driver.set_reduced(reduced);
            }
        });
        render();
        update_cursor(&window);
        if !matches!(state, PillState::Hidden) {
            if !window.is_visible() {
                window.show();
            }
            if let Some(gdk_window) = window.window() {
                gdk_window.raise();
            }
        }
        sync_timer();
    }

    fn update_cursor(window: &gtk::Window) {
        let retry = offers_retry();
        let changed = SURFACE.with(|cell| {
            let mut slot = cell.borrow_mut();
            let Some(surface) = slot.as_mut() else {
                return false;
            };
            let changed = surface.retry_cursor != Some(retry);
            surface.retry_cursor = Some(retry);
            changed
        });
        if !changed {
            return;
        }
        // Not realized yet: the next state change sets it.
        let Some(gdk_window) = window.window() else {
            SURFACE.with(|cell| {
                if let Some(surface) = cell.borrow_mut().as_mut() {
                    surface.retry_cursor = None;
                }
            });
            return;
        };
        let cursor = if retry {
            gdk::Cursor::from_name(&gdk_window.display(), "pointer")
        } else {
            None
        };
        gdk_window.set_cursor(cursor.as_ref());
    }

    /// The tick runs while a state animates or something settles.
    fn sync_timer() {
        let wanted = kind_animates(kind_of(&current_state()))
            || SURFACE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .is_some_and(|surface| surface.driver.animating())
            });
        SURFACE.with(|cell| {
            if let Some(surface) = cell.borrow_mut().as_mut() {
                surface.running = wanted;
            }
        });
        TICK.with(|cell| {
            let mut slot = cell.borrow_mut();
            if wanted {
                if slot.is_none() {
                    *slot = Some(glib::timeout_add_local(
                        Duration::from_millis(FRAME_MS),
                        tick,
                    ));
                }
            } else if let Some(id) = slot.take() {
                // Also fine from inside the tick itself: GLib destroys the
                // running source once it returns.
                id.remove();
            }
        });
    }

    fn tick() -> glib::ControlFlow {
        render();
        // sync_timer is the only owner of the source and removes it when idle.
        sync_timer();
        glib::ControlFlow::Continue
    }

    /// Advances the animation and draws a frame; hides the window once a
    /// leaving pill has faded out.
    fn render() {
        let started = Instant::now();
        let state = current_state();
        let gone = SURFACE.with(|cell| {
            let mut slot = cell.borrow_mut();
            let Some(surface) = slot.as_mut() else {
                return false;
            };
            paint(surface, &state)
        });
        if gone {
            hide_window();
        }
        record_render(started.elapsed().as_nanos() as u64);
    }

    /// Paints one frame; returns true when the pill faded out completely.
    fn paint(surface: &mut Surface, state: &PillState) -> bool {
        let window = surface.window.clone();
        let dev = window.scale_factor().max(1);
        let now = Instant::now();
        let dt = match (surface.running, surface.last_frame) {
            (true, Some(last)) => now.duration_since(last).as_secs_f32(),
            _ => 0.0,
        };
        surface.last_frame = Some(now);
        let info = surface.driver.frame(
            state,
            dt,
            dev as f32,
            user_scale(),
            (dev, dev),
            &mut surface.raster,
            &clipboard_phrase,
        );
        if info.gone {
            surface.driver.reset();
            return true;
        }

        // The frame image, only rebuilt when the window size changes.
        if surface.width != info.width || surface.height != info.height || surface.frame.is_none()
        {
            match cairo::ImageSurface::create(cairo::Format::ARgb32, info.width, info.height) {
                Ok(frame) if frame.stride() == info.width * 4 => {
                    surface.frame = Some(frame);
                }
                Ok(_) => {
                    log::error!("pill: unexpected cairo stride");
                    return false;
                }
                Err(error) => {
                    log::error!("pill: could not create the frame: {error}");
                    return false;
                }
            }
            surface.width = info.width;
            surface.height = info.height;
        }
        let byte_count = (info.width * info.height * 4) as usize;
        let Some(mut frame) = surface.frame.take() else {
            return false;
        };
        let pixels = surface.driver.pixels();
        if pixels.len() >= byte_count {
            with_pixels(&mut frame, |data| {
                data[..byte_count].copy_from_slice(&pixels[..byte_count]);
            });
        }
        surface.frame = Some(frame);
        place_window(surface, &info, dev);
        window.queue_draw();
        false
    }

    /// Runs `f` on the frame's pixels (exclusive access, marked dirty after).
    fn with_pixels(frame: &mut cairo::ImageSurface, f: impl FnOnce(&mut [u8])) {
        frame.flush();
        match frame.data() {
            Ok(mut data) => f(&mut data),
            Err(error) => log::warn!("pill: frame busy: {error}"),
        }
    }

    /// Window size, bottom margin and click area, applied only on change.
    fn place_window(surface: &mut Surface, info: &FrameInfo, dev: i32) {
        let window = &surface.window;
        let logical = (info.width / dev, info.height / dev);
        // Same distance from the work area bottom as on Windows: the resting
        // shape sits `info.bottom` pixels above the window bottom.
        let d = dev as f32;
        let area_height = work_area_height().unwrap_or(f32::MAX / 4.0);
        let above_rest = (info.height - info.bottom) as f32 / d;
        let gap = bottom_gap(offset(), 1.0, user_scale(), area_height, above_rest);
        // A layer surface stays on the output: no negative margin at the lowest position.
        let margin = ((gap - info.bottom as f32 / d).round() as i32).max(0);

        if surface.window_size != logical {
            window.set_size_request(logical.0, logical.1);
            window.resize(logical.0, logical.1);
            surface.window_size = logical;
            if !surface.layer {
                place_fallback(window, logical, margin);
            }
        }
        if surface.margin != margin {
            surface.margin = margin;
            if surface.layer {
                window.set_layer_shell_margin(gtk_layer_shell::Edge::Bottom, margin);
            } else {
                place_fallback(window, logical, margin);
            }
        }

        // Only the resting shape takes clicks; everything around it lets them
        // through to the window below.
        let (x, y, width, height) = info.rest;
        let rect = (
            (x / d).floor() as i32,
            (y / d).floor() as i32,
            (width / d).ceil() as i32,
            (height / d).ceil() as i32,
        );
        if surface.input_rect != Some(rect) {
            surface.input_rect = Some(rect);
            let region = cairo::Region::create_rectangle(&cairo::RectangleInt::new(
                rect.0, rect.1, rect.2, rect.3,
            ));
            window.input_shape_combine_region(Some(&region));
        }
    }

    /// Height of the primary monitor's work area in logical pixels (Wayland reports the
    /// whole monitor; layer-shell margins count from the edge other panels leave free).
    fn work_area_height() -> Option<f32> {
        let display = gdk::Display::default()?;
        let monitor = display.primary_monitor().or_else(|| display.monitor(0))?;
        let height = monitor.workarea().height();
        (height > 0).then_some(height as f32)
    }

    /// Without layer-shell: bottom center of the primary monitor's work area.
    /// Wayland compositors ignore this; X11 honors it.
    fn place_fallback(window: &gtk::Window, logical: (i32, i32), margin: i32) {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let Some(monitor) = display.primary_monitor().or_else(|| display.monitor(0)) else {
            return;
        };
        let area = monitor.workarea();
        window.move_(
            area.x() + (area.width() - logical.0) / 2,
            area.y() + area.height() - margin - logical.1,
        );
    }

    #[cfg(test)]
    mod tests {
        use super::super::test_support::write_png;
        use super::*;
        use std::sync::atomic::AtomicUsize;

        static CANCELS: AtomicUsize = AtomicUsize::new(0);
        static CONFIRMS: AtomicUsize = AtomicUsize::new(0);

        fn pump_for(ms: u64) {
            let until = std::time::Instant::now() + Duration::from_millis(ms);
            while std::time::Instant::now() < until {
                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }
                std::thread::sleep(Duration::from_millis(4));
            }
        }

        fn show(state: PillState) {
            *state_cell().lock().unwrap() = state;
            apply_state();
        }

        /// Synthesizes a left click at a point given in frame pixels.
        fn click_frame_point(x: f32, y: f32) {
            let window = window().unwrap();
            let (origin_x, origin_y) =
                SURFACE.with(|cell| frame_origin(&window, cell.borrow().as_ref().unwrap()));
            let dev = window.scale_factor().max(1) as f64;
            let mut event = gdk::Event::new(gdk::EventType::ButtonPress);
            unsafe {
                let raw = event.as_mut() as *mut gdk::ffi::GdkEventAny as *mut gdk::ffi::GdkEventButton;
                (*raw).button = 1;
                (*raw).x = (x as f64 + origin_x) / dev;
                (*raw).y = (y as f64 + origin_y) / dev;
            }
            let button = event.downcast_ref::<gdk::EventButton>().unwrap();
            on_button_press(&window, button);
        }

        fn screenshot(name: &str) {
            let directory = std::env::var("SPECHY_PILL_SHOTS")
                .unwrap_or_else(|_| "/tmp/claude-1000/spechy-pill".to_string());
            let _ = std::fs::create_dir_all(&directory);
            let display = gdk::Display::default().unwrap();
            let monitor = display.primary_monitor().or_else(|| display.monitor(0)).unwrap();
            let area = monitor.geometry();
            let (width, height) = (560, 300);
            let geometry = format!(
                "{},{} {}x{}",
                area.x() + (area.width() - width) / 2,
                area.y() + area.height() - height,
                width,
                height
            );
            let path = format!("{directory}/{name}.png");
            match std::process::Command::new("grim")
                .args(["-g", &geometry, &path])
                .status()
            {
                Ok(status) if status.success() => println!("screenshot {path}"),
                other => println!("grim failed for {name}: {other:?}"),
            }
        }

        #[test]
        #[ignore = "Opens the pill on the desktop (no microphone, no sound); grim screenshots"]
        fn pill_linux_states_and_clicks() {
            gtk::init().unwrap();
            STARTED.store(true, Ordering::SeqCst);
            start(
                Box::new(|| {
                    CANCELS.fetch_add(1, Ordering::SeqCst);
                }),
                Box::new(|| {
                    CONFIRMS.fetch_add(1, Ordering::SeqCst);
                }),
            )
            .unwrap();
            println!("layer shell: {}", layer_shell_supported());
            // The clicks below aim at the cancel button: only the classic style has one.
            STYLE.store(PillStyle::Classic.index(), Ordering::SeqCst);

            show(PillState::Idle);
            pump_for(500);
            screenshot("1-idle");

            show(PillState::Recording {
                level: 0.6,
                live_text: String::new(),
                mode: PillMode::Dictate,
            });
            pump_for(500);
            assert!(window().unwrap().is_visible());
            screenshot("2-recording");

            // The cancel glyph cancels, a click on the rest of the pill stops.
            let areas = *hit_areas().lock().unwrap();
            let cancel = areas.cancel.expect("recording must expose the cancel glyph");
            let confirm = areas.confirm.expect("recording must expose the stop area");
            click_frame_point(cancel.0, cancel.1);
            click_frame_point(confirm.0 + confirm.2 * 0.7, cancel.1);
            pump_for(100);
            assert_eq!(CANCELS.load(Ordering::SeqCst), 1);
            assert_eq!(CONFIRMS.load(Ordering::SeqCst), 1);

            // Live transcript: the pill grows upward, older lines scroll away.
            set_state(PillState::Recording {
                level: 0.4,
                live_text: "Das ist ein kurzer Test des Live-Transkripts.".into(),
                mode: PillMode::Dictate,
            });
            pump_for(1500);
            screenshot("3-live-short");
            set_state(PillState::Recording {
                level: 0.4,
                live_text: "Das ist ein deutlich laengerer Test des Live-Transkripts, \
                    der ueber mehrere Zeilen laeuft, damit man sieht, wie die Pill nach oben \
                    waechst und aeltere Zeilen oben aus dem sichtbaren Bereich verschwinden."
                    .into(),
                mode: PillMode::Dictate,
            });
            pump_for(2500);
            screenshot("4-live-long");

            show(PillState::Processing);
            pump_for(500);
            screenshot("5-processing");

            let retried = std::sync::Arc::new(AtomicBool::new(false));
            let flag = retried.clone();
            set_retry_handler(move || flag.store(true, Ordering::SeqCst));
            show(PillState::Error {
                message: "Transcription failed.".into(),
                retry: true,
            });
            pump_for(500);
            screenshot("6-error-retry");
            let areas = *hit_areas().lock().unwrap();
            let cancel = areas.cancel.expect("error shows the cancel glyph");
            // Right of the glyph: retry.
            click_frame_point(cancel.0 + 4.0 * cancel.2, cancel.1);
            pump_for(100);
            assert!(retried.load(Ordering::SeqCst), "retry click must call the handler");

            show(PillState::Done {
                tag: Some(DoneTag::Pasted),
            });
            pump_for(400);
            screenshot("7-done");
            // Done hides itself after DONE_VISIBLE_MS plus the fade.
            pump_for(DONE_VISIBLE_MS + 700);
            assert!(!window().unwrap().is_visible(), "done must hide the pill");
            assert!(matches!(current_state(), PillState::Hidden));
            assert!(TICK.with(|cell| cell.borrow().is_none()), "tick must stop when hidden");
        }

        /// Renders the main states with pango text but without showing a
        /// window and writes PNGs to SPECHY_PILL_SHOTS.
        #[test]
        #[ignore = "Needs a display connection; writes PNG frames to SPECHY_PILL_SHOTS"]
        fn pill_linux_offscreen_frames() {
            gtk::init().unwrap();
            let directory = std::env::var("SPECHY_PILL_SHOTS")
                .unwrap_or_else(|_| "/tmp/claude-1000/spechy-pill".to_string());
            std::fs::create_dir_all(&directory).unwrap();
            let mut raster = PangoRaster::new(gtk::Window::new(gtk::WindowType::Toplevel));
            let phrase = || "paste clipboard".to_string();
            let cases: Vec<(&str, PillState)> = vec![
                ("idle", PillState::Idle),
                (
                    "recording",
                    PillState::Recording {
                        level: 0.7,
                        live_text: String::new(),
                        mode: PillMode::Dictate,
                    },
                ),
                (
                    "live",
                    PillState::Recording {
                        level: 0.3,
                        live_text: "Hier ist der Link zum Entwurf: paste clipboard".into(),
                        mode: PillMode::Dictate,
                    },
                ),
                ("processing", PillState::Processing),
                (
                    "error-retry",
                    PillState::Error {
                        message: "Transcription failed.".into(),
                        retry: true,
                    },
                ),
                (
                    "done",
                    PillState::Done {
                        tag: Some(DoneTag::Clipboard),
                    },
                ),
            ];
            for (name, state) in cases {
                let mut driver = Driver::new();
                let mut info = None;
                for _ in 0..90 {
                    info = Some(driver.frame(&state, 1.0 / 60.0, 1.0, 1.0, (1, 1), &mut raster, &phrase));
                }
                let info = info.unwrap();
                let rgba: Vec<u8> = driver
                    .pixels()
                    .chunks(4)
                    .flat_map(|p| [p[2], p[1], p[0], p[3]])
                    .collect();
                let path = std::path::Path::new(&directory).join(format!("{name}.png"));
                write_png(&path, info.width as u32, info.height as u32, &rgba);
                println!("{}", path.display());
            }
        }
    }
}

// ------------------------------------------------------------------ API

/// Shows `state`. A dictation (or anything else that sets a state) takes the pill
/// over from the settings preview.
pub fn set_state(state: PillState) {
    PREVIEW.store(false, Ordering::SeqCst);
    put_state(state);
}

#[cfg(windows)]
pub fn init(
    on_cancel: impl Fn() + Send + 'static,
    on_confirm: impl Fn() + Send + 'static,
) -> Result<(), String> {
    if STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    // Start out at the size and style the user configured, so the first show is right.
    let settings = crate::settings::current();
    USER_SCALE.store(
        settings.pill_scale.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT),
        Ordering::SeqCst,
    );
    STYLE.store(PillStyle::from_id(&settings.pill_style).index(), Ordering::SeqCst);
    OFFSET.store(
        settings.pill_offset.map_or(OFFSET_UNSET, |v| v.clamp(MIN_OFFSET_DIP, MAX_OFFSET_DIP)),
        Ordering::SeqCst,
    );
    win::make_dpi_aware();
    win::start(Box::new(on_cancel), Box::new(on_confirm))
}

#[cfg(windows)]
fn put_state(state: PillState) {
    let kind = kind_of(&state);
    let mut changed = true;
    if let Ok(mut guard) = state_cell().lock() {
        changed = kind_of(&guard) != kind;
        *guard = state;
    }
    // Level and live-text updates arrive about 20 times per second. They only
    // update the shared state; the 16 ms animation timer picks them up. A window
    // message is posted when the kind changes, or when nothing animates and the
    // repaint would otherwise never happen.
    if changed || !kind_animates(kind) {
        win::notify();
    }
}

/// Re-layout and repaint right away, also while the pill is on screen.
#[cfg(windows)]
fn repaint() {
    win::notify();
}

#[cfg(target_os = "linux")]
pub fn init(
    on_cancel: impl Fn() + Send + 'static,
    on_confirm: impl Fn() + Send + 'static,
) -> Result<(), String> {
    if STARTED.swap(true, Ordering::SeqCst) {
        return Ok(());
    }
    let settings = crate::settings::current();
    USER_SCALE.store(
        settings.pill_scale.clamp(MIN_SCALE_PERCENT, MAX_SCALE_PERCENT),
        Ordering::SeqCst,
    );
    STYLE.store(PillStyle::from_id(&settings.pill_style).index(), Ordering::SeqCst);
    OFFSET.store(
        settings.pill_offset.map_or(OFFSET_UNSET, |v| v.clamp(MIN_OFFSET_DIP, MAX_OFFSET_DIP)),
        Ordering::SeqCst,
    );
    let result = linux::start(Box::new(on_cancel), Box::new(on_confirm));
    if result.is_err() {
        STARTED.store(false, Ordering::SeqCst);
    }
    result
}

#[cfg(target_os = "linux")]
fn put_state(state: PillState) {
    let kind = kind_of(&state);
    let mut changed = true;
    if let Ok(mut guard) = state_cell().lock() {
        changed = kind_of(&guard) != kind;
        *guard = state;
    }
    // Same throttling as on Windows: level and live-text updates ride along
    // with the animation tick; only a kind change schedules a main-loop update.
    if changed || !kind_animates(kind) {
        linux::notify();
    }
}

#[cfg(target_os = "linux")]
fn repaint() {
    linux::notify();
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn init(
    _on_cancel: impl Fn() + Send + 'static,
    _on_confirm: impl Fn() + Send + 'static,
) -> Result<(), String> {
    Err("The pill is only implemented on Windows and Linux.".to_string())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn put_state(state: PillState) {
    if let Ok(mut guard) = state_cell().lock() {
        *guard = state;
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn repaint() {}
