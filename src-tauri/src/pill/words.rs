//! Whole-pill words and hints, shared by the Halftone and Line styles.
//!
//! There is no side tag and no cancel glyph. Writing, Command, Prompt forge and
//! the done words (Pasted, Clipboard, Copied) are a state of the whole pill: the
//! meter folds away (`Model::fold`), the pill closes around icon plus word in
//! normal writing, and the word comes in (Halftone: the icon draws itself and the
//! letters rise one after another, like the PASTED badge always did; Line: the
//! word opens from the middle). Command, Prompt forge and Scratchpad stand at the start
//! of a recording and give way to the meter once the user speaks; Scratchpad comes back
//! instead of Writing while its text is written, and its done word is Added.
//!
//! Hints (not pasted, say the clipboard phrase, errors) are one sentence with an
//! icon in front and shortcuts as real key caps. They stay on one line up to
//! `Renderer::hint_max_text`, wrap on words only beyond it, and the pill then
//! closes around the longest line, so there is never empty room on the right.

use super::*;

/// How a word comes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Motion {
    /// The icon draws itself, the letters rise in one after another.
    Rise,
    /// The word opens from the middle outward.
    Open,
}

/// Word: icon, gap, word, gap, the "still working" mark (design units, transcript size).
const WORD_ICON: f32 = 13.0;
const WORD_GAP: f32 = 6.0;
const WRITING_GAP: f32 = 5.0;
/// The word pill is this much taller per unit the text floor grows the text.
const WORD_LINE: f32 = 16.0;
/// Hint: icon and its gap (transcript size), room left and right of the sentence.
const HINT_ICON_SIZE: f32 = 13.0;
const HINT_ICON_GAP: f32 = 7.0;
const HINT_PAD: f32 = 18.0;
/// Key caps, design units at the key size: outline with a thicker bottom edge.
const KEY_HEIGHT: f32 = 16.0;
const KEY_MIN_WIDTH: f32 = 16.0;
const KEY_PAD: f32 = 4.0;
const KEY_GAP: f32 = 3.0;
const KEY_MARGIN: f32 = 1.0;
const KEY_RADIUS: f32 = 4.0;
const KEY_LINE: f32 = 0.34;
/// Command and Prompt forge stay at least this long, then the meter takes over
/// as soon as the user speaks (level from `audio::level_from_rms`).
const MODE_WORD_SECONDS: f32 = 0.8;
const SPEECH_LEVEL: f32 = 0.2;
/// A word that is replaced fades out over this long, rising a little.
const OUT_SECONDS: f32 = 0.15;
/// A new word waits this long when it replaces one on screen.
const SWAP_DELAY: f32 = 0.1;
/// Halftone's three pulsing dots after "Writing".
pub(super) const DOTS_WIDTH: f32 = 13.5;

/// A piece of a hint sentence. Text pieces of the same kind on one line are
/// drawn as one run (never word by word).
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Atom {
    Text(String),
    /// The clipboard phrase: full color.
    Strong(String),
    /// "Click to retry": the error color, never broken.
    Accent(String),
    /// A shortcut as key caps, never broken.
    Keys(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct WordSpec {
    pub(super) text: String,
    pub(super) glyph: Glyph,
    /// Writing: the style's "still working" mark follows the word.
    pub(super) writing: bool,
}

#[derive(Debug, Clone)]
pub(super) enum Content {
    /// Width in design units without the pill's padding.
    Word { spec: WordSpec, width: f32 },
    /// Wrapped lines; width in design units (icon included) without padding.
    Hint { lines: Vec<Vec<Atom>>, glyph: Glyph, error: bool, width: f32 },
}

/// One word or hint on screen; a replaced one fades out while the next comes in.
pub(super) struct Layer {
    /// What it says (a new key is a new layer with its own entrance).
    pub(super) key: String,
    /// What its layout was made from (sizes): a change lays it out again in place.
    layout_key: String,
    pub(super) content: Content,
    /// Clock time the entrance starts (may lie ahead) and the exit started.
    pub(super) born: f32,
    pub(super) out: Option<f32>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) layers: Vec<Layer>,
    /// The user spoke since the recording (or its mode) started.
    spoke: bool,
    /// Seconds since the recording (or its mode) started.
    mode_t: f32,
}

impl State {
    /// A recording or a new mode starts: Command and Prompt forge name themselves again.
    pub(super) fn start_mode(&mut self) {
        self.spoke = false;
        self.mode_t = 0.0;
    }

    pub(super) fn step(&mut self, dt: f32, clock: f32) {
        self.mode_t += dt;
        self.layers.retain(|layer| layer.out.is_none_or(|out| clock - out < OUT_SECONDS));
    }

    pub(super) fn animating(&self, clock: f32) -> bool {
        self.layers
            .iter()
            .any(|layer| layer.out.is_some() || clock - layer.born < 1.4)
    }

    /// The layer that is coming in or standing.
    fn current(&self) -> Option<&Layer> {
        self.layers.iter().rev().find(|layer| layer.out.is_none())
    }
}

/// What the pill should say now, without layout: a word or a hint.
enum Want {
    Word(WordSpec),
    Hint { atoms: Vec<(Atom, bool)>, glyph: Glyph, error: bool },
}

impl Want {
    fn key(&self) -> String {
        match self {
            Want::Word(spec) => format!("word:{}", spec.text),
            Want::Hint { atoms, .. } => format!("hint:{atoms:?}"),
        }
    }

    /// What the layout depends on besides the sizes. A word that gains the working mark
    /// (Scratchpad still standing from the start when the writing begins) is laid out
    /// again in place, without a second entrance.
    fn layout_id(&self) -> String {
        match self {
            Want::Word(spec) if spec.writing => format!("{}|writing", self.key()),
            _ => self.key(),
        }
    }
}

fn word(text: &str, glyph: Glyph, writing: bool) -> Want {
    Want::Word(WordSpec { text: text.to_string(), glyph, writing })
}

/// "Shift+Alt+Z" as caps: Shift, Alt, Z. A literal plus stays a key.
pub(super) fn split_keys(shortcut: &str) -> Vec<String> {
    let shortcut = shortcut.trim();
    // "Ctrl++": the last plus is the key itself.
    let (head, plus) = match shortcut.strip_suffix("++") {
        Some(head) => (head, true),
        None => (shortcut, shortcut == "+"),
    };
    let mut keys: Vec<String> = head
        .split('+')
        .map(str::trim)
        .filter(|key| !key.is_empty() && *key != "+")
        .map(|key| {
            let mut chars = key.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect();
    if plus {
        keys.push("+".into());
    }
    keys
}

/// The hint sentence as atoms, each with whether it may be cut for room.
fn hint_atoms(model: &Model) -> Option<(Vec<(Atom, bool)>, Glyph, bool)> {
    let text = |words: &str, cut: bool| -> Vec<(Atom, bool)> {
        words.split_whitespace().map(|w| (Atom::Text(w.to_string()), cut)).collect()
    };
    match model.look {
        Look::Done => match model.done_tag {
            Some(DoneTag::NotPasted) => {
                let key = PASTE_KEY.lock().map(|k| k.clone()).unwrap_or_default();
                let keys = split_keys(&key);
                if keys.is_empty() {
                    return Some((text("Not pasted", false), Glyph::ClipboardX, false));
                }
                let mut atoms = text("Press", false);
                atoms.push((Atom::Keys(keys), false));
                atoms.extend(text("to paste", false));
                Some((atoms, Glyph::ClipboardX, false))
            }
            Some(DoneTag::SayClipboard) => {
                let phrase = SAY_PHRASE.lock().map(|p| p.clone()).unwrap_or_default();
                let mut atoms = text("Next time, say", false);
                let words: Vec<&str> = phrase.split_whitespace().collect();
                for (index, w) in words.iter().enumerate() {
                    let mut piece = String::new();
                    if index == 0 {
                        piece.push('\u{201C}');
                    }
                    piece.push_str(w);
                    if index + 1 == words.len() {
                        piece.push('\u{201D}');
                    }
                    atoms.push((Atom::Strong(piece), true));
                }
                Some((atoms, Glyph::Mic, false))
            }
            _ => None,
        },
        Look::Error => {
            let (message, retry) = model.error.clone().unwrap_or_default();
            let mut atoms = text(&message, true);
            if retry {
                if !message.to_lowercase().contains("audio is saved") {
                    atoms.extend(text("Your audio is saved.", false));
                }
                atoms.push((Atom::Accent("Click to retry".into()), false));
            }
            Some((atoms, Glyph::Alert, true))
        }
        _ => None,
    }
}

fn want(model: &Model) -> Option<Want> {
    match model.look {
        Look::Idle => None,
        Look::Rec => {
            let named = model.whole.spoke && model.whole.mode_t >= MODE_WORD_SECONDS;
            match model.mode {
                PillMode::Dictate => None,
                _ if named => None,
                PillMode::Command => Some(word("Command", Glyph::Terminal, false)),
                PillMode::Forge => Some(word("Prompt forge", Glyph::Wand, false)),
                PillMode::Scratchpad => Some(word("Scratchpad", Glyph::StickyNote, false)),
            }
        }
        // The scratchpad names itself again while its text is written, instead of Writing.
        Look::Process if model.process_mode == PillMode::Scratchpad => {
            Some(word("Scratchpad", Glyph::StickyNote, true))
        }
        Look::Process => Some(word("Writing", Glyph::Pen, true)),
        Look::Done => match model.done_tag {
            Some(DoneTag::NotPasted | DoneTag::SayClipboard) => {
                hint_atoms(model).map(|(atoms, glyph, error)| Want::Hint { atoms, glyph, error })
            }
            Some(DoneTag::Clipboard) => Some(word("Clipboard", Glyph::ClipboardCheck, false)),
            Some(DoneTag::Copied) => Some(word("Copied", Glyph::Copy, false)),
            Some(DoneTag::Scratchpad) => Some(word("Added", Glyph::Check, false)),
            _ => Some(word("Pasted", Glyph::Check, false)),
        },
        Look::Error => hint_atoms(model).map(|(atoms, glyph, error)| Want::Hint { atoms, glyph, error }),
    }
}

// ------------------------------------------------------------------ measuring

/// A line of atoms in runs: neighbouring text pieces of one kind become one string.
pub(super) enum Run {
    Text(String, u8),
    Keys(Vec<String>),
}

fn kind(atom: &Atom) -> u8 {
    match atom {
        Atom::Text(_) => 0,
        Atom::Strong(_) => 1,
        Atom::Accent(_) => 2,
        Atom::Keys(_) => 3,
    }
}

pub(super) fn runs(line: &[Atom]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for atom in line {
        let k = kind(atom);
        match atom {
            Atom::Keys(keys) => out.push(Run::Keys(keys.clone())),
            Atom::Text(t) | Atom::Strong(t) | Atom::Accent(t) => match out.last_mut() {
                Some(Run::Text(run, rk)) if *rk == k => {
                    run.push(' ');
                    run.push_str(t);
                }
                _ => out.push(Run::Text(t.clone(), k)),
            },
        }
    }
    out
}

/// Width of one key cap in pixels.
fn key_width(key: &str, m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    let k = m.kk * m.s;
    (KEY_MIN_WIDTH * k).max(raster.advance(Font::Key, key) + 2.0 * KEY_PAD * k).round()
}

/// Width of a group of key caps with its margins, pixels.
pub(super) fn keys_width(keys: &[String], m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    let k = m.kk * m.s;
    let caps: f32 = keys.iter().map(|key| key_width(key, m, raster)).sum();
    caps + KEY_GAP * k * keys.len().saturating_sub(1) as f32 + 2.0 * KEY_MARGIN * k
}

/// Width of a line in pixels: its runs plus a space between them.
pub(super) fn line_width(line: &[Atom], m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    let runs = runs(line);
    let space = raster.advance(Font::Text, " ");
    let mut width = 0.0;
    for (index, run) in runs.iter().enumerate() {
        if index > 0 {
            width += space;
        }
        width += match run {
            Run::Text(text, _) => raster.advance(Font::Text, text),
            Run::Keys(keys) => keys_width(keys, m, raster),
        };
    }
    width
}

/// Greedy wrap on whole atoms: a line takes the next atom while it fits in `max`
/// pixels, so nothing breaks early and a sentence that fits stays on one line. A
/// text piece wider than a line on its own is split into letters.
pub(super) fn wrap(atoms: &[Atom], max: f32, m: &Metrics, raster: &mut dyn TextRaster) -> Vec<Vec<Atom>> {
    let mut pieces: Vec<Atom> = Vec::new();
    for atom in atoms {
        match atom {
            Atom::Text(t) | Atom::Strong(t) if raster.advance(Font::Text, t) > max => {
                let make = |s: String| if matches!(atom, Atom::Strong(_)) { Atom::Strong(s) } else { Atom::Text(s) };
                let mut part = String::new();
                for c in t.chars() {
                    let mut next = part.clone();
                    next.push(c);
                    if !part.is_empty() && raster.advance(Font::Text, &next) > max {
                        pieces.push(make(std::mem::replace(&mut part, c.to_string())));
                    } else {
                        part = next;
                    }
                }
                if !part.is_empty() {
                    pieces.push(make(part));
                }
            }
            _ => pieces.push(atom.clone()),
        }
    }
    let mut lines: Vec<Vec<Atom>> = Vec::new();
    let mut current: Vec<Atom> = Vec::new();
    for atom in pieces {
        current.push(atom);
        if current.len() > 1 && line_width(&current, m, raster) > max {
            let atom = current.pop().unwrap();
            lines.push(std::mem::replace(&mut current, vec![atom]));
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Wraps a hint into at most `HINT_MAX_LINES` lines: beyond that the last
/// words that may be cut (the error message, the phrase) go, the last one kept
/// ends in an ellipsis; "Your audio is saved." and "Click to retry" always stay.
pub(super) fn wrap_hint_atoms(
    atoms: &[(Atom, bool)],
    max: f32,
    m: &Metrics,
    raster: &mut dyn TextRaster,
) -> Vec<Vec<Atom>> {
    let cuttable: Vec<usize> = atoms.iter().enumerate().filter(|(_, (_, c))| *c).map(|(i, _)| i).collect();
    let mut last = Vec::new();
    for cut in 0..=cuttable.len() {
        let kept = cuttable.len() - cut;
        let dropped: &[usize] = &cuttable[kept..];
        // The last word kept gets the ellipsis; when every cuttable word went, it
        // stands on its own where they were.
        let ellipsis_at = if cut > 0 && kept > 0 { Some(cuttable[kept - 1]) } else { None };
        let mut list: Vec<Atom> = Vec::new();
        for (index, (atom, _)) in atoms.iter().enumerate() {
            if dropped.contains(&index) {
                if cut > 0 && kept == 0 && index == dropped[0] {
                    list.push(Atom::Text("\u{2026}".into()));
                }
                continue;
            }
            let mut atom = atom.clone();
            if Some(index) == ellipsis_at {
                atom = match atom {
                    Atom::Text(t) => Atom::Text(format!("{}\u{2026}", t.trim_end_matches(['.', ',', ':', ';']))),
                    Atom::Strong(t) => Atom::Strong(format!("{}\u{2026}", t.trim_end_matches(['.', ',', ':', ';']))),
                    other => other,
                };
            }
            list.push(atom);
        }
        last = wrap(&list, max, m, raster);
        if last.len() <= HINT_MAX_LINES {
            return last;
        }
    }
    last.truncate(HINT_MAX_LINES);
    last
}

fn word_width(spec: &WordSpec, renderer: &dyn Renderer, m: &Metrics, raster: &mut dyn TextRaster) -> f32 {
    let mut width = (WORD_ICON + WORD_GAP) * m.tk + raster.advance(Font::Text, &spec.text) / m.s;
    if spec.writing {
        width += (WRITING_GAP + renderer.writing_width()) * m.tk;
    }
    width
}

// ------------------------------------------------------------------ sync

/// Moves the targets of a whole-pill style: size, fold and the word layers.
pub(super) fn sync(model: &mut Model, m: &Metrics, raster: &mut dyn TextRaster) {
    let renderer = model.style.renderer();
    if model.look == Look::Rec && (model.level >= SPEECH_LEVEL || !model.live.chars.is_empty()) {
        model.whole.spoke = true;
    }
    let want = want(model);
    let max = renderer.hint_max_text() * m.tk * m.s;
    let layout_key = |key: &str| format!("{key}|{}|{}|{}|{}", m.text_px, m.key_px, m.s, max);
    let laid: Option<(String, String, Content)> = want.map(|want| {
        let key = want.key();
        let lk = layout_key(&want.layout_id());
        if let Some(current) = model.whole.current().filter(|layer| layer.layout_key == lk) {
            return (key, lk, current.content.clone());
        }
        let content = match want {
            Want::Word(spec) => {
                let width = word_width(&spec, renderer, m, raster);
                Content::Word { spec, width }
            }
            Want::Hint { atoms, glyph, error } => {
                let lines = wrap_hint_atoms(&atoms, max, m, raster);
                let widest = lines.iter().map(|line| line_width(line, m, raster)).fold(0.0, f32::max);
                let width = (HINT_ICON_SIZE + HINT_ICON_GAP) * m.tk + widest / m.s;
                Content::Hint { lines, glyph, error, width }
            }
        };
        (key, lk, content)
    });

    let (w, h) = match &laid {
        Some((_, _, Content::Word { width, .. })) => {
            ((width + 2.0 * DONE_PAD).round(), DONE_HEIGHT + WORD_LINE * (m.tk - 1.0))
        }
        Some((_, _, Content::Hint { lines, width, .. })) => (
            (width + 2.0 * HINT_PAD).round(),
            PILL_HEIGHT + (lines.len().max(1) - 1) as f32 * LINE_HEIGHT * m.tk,
        ),
        None if model.look == Look::Idle => (IDLE_WIDTH, IDLE_HEIGHT),
        None => (PILL_WIDTH, PILL_HEIGHT),
    };
    model.w.t = w;
    model.row_h.t = h;
    let has = laid.is_some();
    if has && model.presence.v < 0.05 {
        // Coming up with a word (a hint after the pill left, Command at the start):
        // there is no meter to fold away.
        model.fold.set(1.0);
    }
    model.x_a.t = 0.0;
    model.set_tag(None, 0.0);

    let clock = model.clock;
    let layers = &mut model.whole.layers;
    match laid {
        Some((key, lk, content)) => {
            let same = layers.iter_mut().rev().find(|layer| layer.out.is_none()).filter(|layer| layer.key == key);
            if let Some(layer) = same {
                layer.layout_key = lk;
                layer.content = content;
            } else {
                let replacing = layers.iter().any(|layer| layer.out.is_none() && clock >= layer.born);
                for layer in layers.iter_mut().filter(|layer| layer.out.is_none()) {
                    layer.out = Some(clock);
                }
                layers.push(Layer {
                    key,
                    layout_key: lk,
                    content,
                    born: clock + if replacing && !model.reduced { SWAP_DELAY } else { 0.0 },
                    out: None,
                });
            }
        }
        None => {
            for layer in layers.iter_mut().filter(|layer| layer.out.is_none()) {
                layer.out = Some(clock);
            }
        }
    }
    // Back to the meter (Command after the user spoke): the dots unfold only once
    // the word has faded, never through it.
    let leaving = model.whole.layers.iter().any(|layer| layer.out.is_some());
    model.fold.t = if has || (leaving && model.look != Look::Idle) { 1.0 } else { 0.0 };
}

/// Recording (also while Command or Prompt forge is named) stops on a click;
/// an error that cannot be retried is dismissed by one.
pub(super) fn hit_areas(model: &Model, g: &Geo) -> HitAreas {
    let stop = model.look == Look::Rec && model.rec.v > 0.5;
    let confirm = (stop || model.look == Look::Error).then_some((g.x, g.y, g.w, g.h));
    HitAreas { cancel: None, confirm }
}

// ------------------------------------------------------------------ drawing

/// Cap height of `font` in pixels, for centering.
fn cap_height(raster: &mut dyn TextRaster, font: Font, px: f32) -> f32 {
    raster
        .mask(font, "H")
        .and_then(|mask| {
            (0..mask.height)
                .find(|row| {
                    let start = (row * mask.width) as usize;
                    mask.coverage[start..start + mask.width as usize].iter().any(|&c| c > 96)
                })
                .map(|row| (mask.baseline - row) as f32)
        })
        .unwrap_or(px * 0.7)
}

/// Every word and hint layer, clipped to the body.
pub(super) fn draw(canvas: &mut Canvas, model: &Model, m: &Metrics, raster: &mut dyn TextRaster, g: &Geo) {
    if model.whole.layers.is_empty() {
        return;
    }
    canvas.set_clip(g.x, g.y, g.x + g.w, g.y + g.h);
    for layer in &model.whole.layers {
        let t = model.clock - layer.born;
        if t < 0.0 {
            continue;
        }
        let leave = layer
            .out
            .map_or(1.0, |out| 1.0 - ((model.clock - out) / OUT_SECONDS).clamp(0.0, 1.0));
        if leave <= 0.005 {
            continue;
        }
        let lift = if model.reduced { 0.0 } else { 3.0 * (1.0 - leave) * m.s };
        match &layer.content {
            Content::Word { spec, .. } => draw_word(canvas, model, m, raster, g, spec, t, leave, lift),
            Content::Hint { lines, glyph, error, .. } => {
                draw_hint(canvas, model, m, raster, g, lines, *glyph, *error, t, leave, lift)
            }
        }
    }
    canvas.reset_clip();
}

#[allow(clippy::too_many_arguments)]
fn draw_word(
    canvas: &mut Canvas,
    model: &Model,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    g: &Geo,
    spec: &WordSpec,
    t: f32,
    alpha: f32,
    lift: f32,
) {
    let renderer = model.style.renderer();
    let k = m.tk * m.s;
    let icon = WORD_ICON * k;
    let gap = WORD_GAP * k;
    let text_width = raster.advance(Font::Text, &spec.text);
    let writing = if spec.writing { (WRITING_GAP + renderer.writing_width()) * k } else { 0.0 };
    let total = icon + gap + text_width + writing;
    let cx = g.x + g.w / 2.0;
    let x0 = (cx - total / 2.0).round();
    let cy = g.cy - lift;
    let cap = cap_height(raster, Font::Text, m.text_px);
    let base = (cy + cap / 2.0).round();
    let left = x0 + icon + gap;
    let stroke = (icon / 13.0).max(1.0);
    let reduced = model.reduced;
    let fg = m.pal.fg;
    let mark_alpha = if reduced { smooth(t / 0.15) } else { smooth((t - 0.2) / 0.24) };

    match renderer.word_motion() {
        Motion::Rise => {
            // The PASTED badge's entrance: the icon draws itself, then the letters rise.
            let (draw, shown) = if reduced {
                (1.0, smooth(t / 0.15))
            } else {
                let p = ease_out((t - 0.08) / 0.3);
                (p, (p * 4.0).min(1.0))
            };
            draw_icon_part(canvas, spec.glyph, x0, (cy - icon / 2.0).round(), icon, stroke, fg, 0.85 * alpha * shown, draw);
            let mut prefix = String::new();
            for (index, c) in spec.text.chars().enumerate() {
                let letter = c.to_string();
                prefix.push(c);
                if c == ' ' {
                    continue;
                }
                let a = if reduced { smooth(t / 0.15) } else { ease_out((t - 0.16 - index as f32 * 0.03) / 0.2) };
                if a <= 0.005 {
                    continue;
                }
                let pen = left + raster.advance(Font::Text, &prefix) - raster.advance(Font::Text, &letter);
                let rise = if reduced { 0.0 } else { (3.0 * (1.0 - a) * k).round() };
                if let Some(mask) = raster.mask(Font::Text, &letter) {
                    canvas.blit_mask(&mask, pen.round() as i32 - mask.origin_x, (base + rise) as i32 - mask.baseline, fg, 0.92 * alpha * a);
                }
            }
        }
        Motion::Open => {
            // Opens from the middle: a window that widens over the whole word.
            let p = if reduced { smooth(t / 0.15) } else { ease_out((t - 0.2) / 0.38) };
            if p <= 0.0 {
                return;
            }
            let a = alpha * if reduced { p } else { lerp(0.2, 1.0, p) };
            let half = (total / 2.0 + 4.0 * m.s) * p;
            let outer = canvas.clip;
            canvas.clip = (
                outer.0.max((cx - half).floor() as i32),
                outer.1,
                outer.2.min((cx + half).ceil() as i32),
                outer.3,
            );
            draw_icon(canvas, spec.glyph, x0, (cy - icon / 2.0).round(), icon, stroke, fg, 0.85 * a);
            if let Some(mask) = raster.mask(Font::Text, &spec.text) {
                canvas.blit_mask(&mask, left.round() as i32 - mask.origin_x, base as i32 - mask.baseline, fg, 0.92 * a);
            }
            if spec.writing {
                renderer.draw_writing(canvas, model, m, left + text_width + WRITING_GAP * k, cy, a * mark_alpha);
            }
            canvas.clip = outer;
            return;
        }
    }
    if spec.writing {
        renderer.draw_writing(canvas, model, m, left + text_width + WRITING_GAP * k, cy, alpha * mark_alpha);
    }
}

/// A hint: the icon draws itself, each line rises in as one piece (never letter by letter).
#[allow(clippy::too_many_arguments)]
fn draw_hint(
    canvas: &mut Canvas,
    model: &Model,
    m: &Metrics,
    raster: &mut dyn TextRaster,
    g: &Geo,
    lines: &[Vec<Atom>],
    glyph: Glyph,
    error: bool,
    t: f32,
    alpha: f32,
    lift: f32,
) {
    if lines.is_empty() {
        return;
    }
    let k = m.tk * m.s;
    let icon = HINT_ICON_SIZE * k;
    let gap = HINT_ICON_GAP * k;
    let widest = lines.iter().map(|line| line_width(line, m, raster)).fold(0.0, f32::max);
    let x0 = (g.x + g.w / 2.0 - (icon + gap + widest) / 2.0).round();
    let left = x0 + icon + gap;
    let cap = cap_height(raster, Font::Text, m.text_px);
    let key_cap = cap_height(raster, Font::Key, m.key_px);
    let line_h = LINE_HEIGHT * k;
    let first_mid = g.cy - lift - (lines.len() - 1) as f32 * line_h / 2.0;
    let space = raster.advance(Font::Text, " ");
    let reduced = model.reduced;
    let fg = m.pal.fg;

    let (draw, shown) = if reduced {
        (1.0, smooth(t / 0.15))
    } else {
        let p = ease_out((t - 0.08) / 0.3);
        (p, (p * 4.0).min(1.0))
    };
    let icon_color = if error { m.pal.error } else { fg };
    draw_icon_part(
        canvas,
        glyph,
        x0,
        (first_mid - icon / 2.0).round(),
        icon,
        (icon / 13.0).max(1.0),
        icon_color,
        0.85 * alpha * shown,
        draw,
    );

    for (index, line) in lines.iter().enumerate() {
        let a = if reduced { smooth(t / 0.15) } else { ease_out((t - 0.14 - index as f32 * 0.06) / 0.22) };
        if a <= 0.005 {
            continue;
        }
        let rise = if reduced { 0.0 } else { (3.0 * (1.0 - a) * k).round() };
        let mid = first_mid + index as f32 * line_h + rise;
        let base = (mid + cap / 2.0).round();
        let mut x = left;
        for (n, run) in runs(line).iter().enumerate() {
            if n > 0 {
                x += space;
            }
            match run {
                Run::Text(text, kind) => {
                    let (color, opacity) = match kind {
                        1 => (fg, 0.96),
                        2 => (m.pal.error, 0.95),
                        _ => (fg, 0.8),
                    };
                    if let Some(mask) = raster.mask(Font::Text, text) {
                        canvas.blit_mask(&mask, x.round() as i32 - mask.origin_x, base as i32 - mask.baseline, color, opacity * alpha * a);
                    }
                    x += raster.advance(Font::Text, text);
                }
                Run::Keys(keys) => {
                    // Caps centered on the middle of the capitals around them.
                    draw_keys(canvas, raster, m, keys, x, (base - cap / 2.0).round(), key_cap, alpha * a);
                    x += keys_width(keys, m, raster);
                }
            }
        }
    }
}

/// Key caps: a hairline outline with a thicker bottom edge, the label centered.
#[allow(clippy::too_many_arguments)]
fn draw_keys(
    canvas: &mut Canvas,
    raster: &mut dyn TextRaster,
    m: &Metrics,
    keys: &[String],
    x: f32,
    mid: f32,
    key_cap: f32,
    alpha: f32,
) {
    let k = m.kk * m.s;
    let height = (KEY_HEIGHT * k).round();
    let top = (mid - height / 2.0).round();
    let hair = m.hair;
    let bottom = (2.0 * hair).round().max(2.0);
    let radius = KEY_RADIUS * k;
    let fg = m.pal.fg;
    let mut left = (x + KEY_MARGIN * k).round();
    for key in keys {
        let width = key_width(key, m, raster);
        let (kx, ky, kw, kh) = (left, top, width, height);
        canvas.fill_sdf((kx, ky, kx + kw, ky + kh), fg, KEY_LINE * alpha, move |px, py| {
            let outer = rounded_rect_distance(px, py, kx, ky, kw, kh, radius);
            let inner = rounded_rect_distance(
                px,
                py,
                kx + hair,
                ky + hair,
                kw - 2.0 * hair,
                kh - hair - bottom,
                (radius - hair).max(0.0),
            );
            outer.max(-inner)
        });
        if let Some(mask) = raster.mask(Font::Key, key) {
            let advance = raster.advance(Font::Key, key);
            // Centered in the face above the thick bottom edge.
            let face_mid = ky + (kh - bottom + hair) / 2.0;
            canvas.blit_mask(
                &mask,
                (kx + (kw - advance) / 2.0).round() as i32 - mask.origin_x,
                (face_mid + key_cap / 2.0).round() as i32 - mask.baseline,
                fg,
                0.92 * alpha,
            );
        }
        left += width + (KEY_GAP * k).round();
    }
}

/// Halftone's "still working" mark: three small dots that pulse one after another.
pub(super) fn draw_dots(canvas: &mut Canvas, model: &Model, m: &Metrics, x: f32, cy: f32, alpha: f32) {
    if alpha <= 0.005 {
        return;
    }
    let k = m.tk * m.s;
    let radius = (1.25 * k).max(0.9);
    for j in 0..3 {
        let opacity = if model.reduced {
            0.75
        } else {
            let phase = ((model.clock - j as f32 * 0.15) / 1.1).rem_euclid(1.0);
            if phase < 0.4 {
                lerp(0.25, 1.0, smooth(phase / 0.4))
            } else {
                lerp(1.0, 0.25, smooth((phase - 0.4) / 0.6))
            }
        };
        canvas.circle(x + (1.25 + j as f32 * 5.5) * k, cy + 1.5 * k, radius, m.pal.fg, 0.8 * opacity * alpha);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;

    fn settle(driver: &mut Driver, state: &PillState, seconds: f32, dpi: f32, user: f32, raster: &mut FakeRaster) {
        let phrase = || "paste clipboard".to_string();
        for _ in 0..(seconds * 60.0) as usize {
            driver.frame(state, 1.0 / 60.0, dpi, user, (1, 1), raster, &phrase);
        }
    }

    const WHOLE: [PillStyle; 2] = [PillStyle::Halftone, PillStyle::Line];

    /// Not pasted, say the phrase, errors: one line up to the widest a hint may get,
    /// a break only beyond it, and the pill hugs the longest line (no empty room on
    /// the right, the bug of the mockup).
    #[test]
    fn hints_stay_on_one_line_up_to_the_widest_and_hug_their_text() {
        let keys = ["Shift+Alt+Z", "Ctrl+Shift+Alt+F12", "Ctrl+Win+Alt+Shift+PageDown"];
        let phrases = [
            "paste clipboard",
            "füge den inhalt der zwischenablage hier ein",
            "a very long clipboard phrase that nobody would ever say out loud but someone \
             typed it into the settings anyway and it goes on and on and on and on",
        ];
        let mut cases: Vec<(DoneTag, &str)> = Vec::new();
        cases.extend(keys.iter().map(|k| (DoneTag::NotPasted, *k)));
        cases.extend(phrases.iter().map(|p| (DoneTag::SayClipboard, *p)));
        let _guard = HINT_TEXT.lock().unwrap_or_else(|e| e.into_inner());
        for style in WHOLE {
            for (dpi, user) in [(1.75, 0.6), (1.75, 0.4), (1.0, 1.0), (1.25, 1.5), (3.0, 0.7)] {
                for (tag, value) in &cases {
                    match tag {
                        DoneTag::NotPasted => set_paste_key(value),
                        _ => *SAY_PHRASE.lock().unwrap() = value.to_string(),
                    }
                    let mut driver = Driver::new();
                    driver.style = Some(style);
                    let mut raster = FakeRaster::new();
                    settle(&mut driver, &PillState::Done { tag: Some(*tag) }, 1.5, dpi, user, &mut raster);
                    let m = Metrics::new(dpi, user);
                    m.configure(&mut raster);
                    let max = style.renderer().hint_max_text() * m.tk * m.s;
                    let layer = driver.model.whole.current().expect("a hint layer");
                    let Content::Hint { lines, width, .. } = &layer.content else {
                        panic!("{value}: a hint, not a word");
                    };
                    let what = format!("{style:?} {dpi}/{user} {value}: {lines:?}");
                    assert!(!lines.is_empty() && lines.len() <= HINT_MAX_LINES, "{what}");
                    for (index, line) in lines.iter().enumerate() {
                        let w = line_width(line, &m, &mut raster);
                        assert!(w <= max + 0.5 || line.len() == 1, "{what}: line {index} is {w} > {max}");
                        // No early break: the first piece of the next line did not fit here.
                        if let Some(next) = lines.get(index + 1) {
                            let mut more = line.clone();
                            more.push(next[0].clone());
                            assert!(line_width(&more, &m, &mut raster) > max, "{what}: broke before it had to");
                        }
                    }
                    // A sentence that fits on one line is on one line.
                    let all: Vec<Atom> = lines.concat();
                    if line_width(&all, &m, &mut raster) <= max {
                        assert_eq!(lines.len(), 1, "{what}");
                    }
                    // The pill closes around icon, gap, the longest line and the padding.
                    let widest = lines.iter().map(|l| line_width(l, &m, &mut raster)).fold(0.0, f32::max);
                    let content = (HINT_ICON_SIZE + HINT_ICON_GAP) * m.tk * m.s + widest;
                    assert!((width * m.s - content).abs() < 0.5, "{what}");
                    let room = driver.model.w.t * m.s - content;
                    assert!((room - 2.0 * HINT_PAD * m.s).abs() <= m.s, "{what}: {room} px around the text");
                    assert!(driver.model.row_h.t >= PILL_HEIGHT);
                    // Every word is there unless an absurd phrase had to be cut.
                    let flat = format!("{lines:?}").to_lowercase();
                    if !flat.contains('\u{2026}') {
                        for word in value.split(['+', ' ']).filter(|w| !w.is_empty()) {
                            assert!(flat.contains(&word.to_lowercase()), "{what}: {word}");
                        }
                    } else {
                        assert!(value.chars().count() > 120, "only an absurd phrase is cut: {what}");
                    }
                }
            }
        }
        set_paste_key("");
        SAY_PHRASE.lock().unwrap().clear();
    }

    /// The default shortcut at the size Remo uses: one line, real key caps.
    #[test]
    fn the_paste_hint_is_one_line_with_three_key_caps() {
        let m = Metrics::new(1.75, 0.6);
        let mut raster = FakeRaster::new();
        m.configure(&mut raster);
        let atoms: Vec<(Atom, bool)> = vec![
            (Atom::Text("Press".into()), false),
            (Atom::Keys(split_keys("Shift+Alt+Z")), false),
            (Atom::Text("to".into()), false),
            (Atom::Text("paste".into()), false),
        ];
        let lines = wrap_hint_atoms(&atoms, HINT_MAX_TEXT * m.tk * m.s, &m, &mut raster);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains(&Atom::Keys(vec!["Shift".into(), "Alt".into(), "Z".into()])));
        assert_eq!(split_keys("shift+alt+z"), vec!["Shift", "Alt", "Z"]);
        assert_eq!(split_keys("Ctrl++"), vec!["Ctrl", "+"]);
    }

    /// An error is a hint sentence: the message may be cut, "Click to retry" never.
    #[test]
    fn errors_keep_retry_and_cap_the_message() {
        for style in WHOLE {
            let mut driver = Driver::new();
            driver.style = Some(style);
            let mut raster = FakeRaster::new();
            let long = "Transcription failed: the provider did not answer in time, check your connection \
                and the API key, then try again from Home or click the pill, and if that does not help \
                restart the app and look at the log file in the data folder.";
            settle(&mut driver, &PillState::Error { message: long.into(), retry: true }, 1.0, 1.0, 1.0, &mut raster);
            let layer = driver.model.whole.current().expect("an error hint");
            let Content::Hint { lines, error, glyph, .. } = &layer.content else { panic!("hint") };
            assert!(*error && *glyph == Glyph::Alert);
            assert!(lines.len() <= HINT_MAX_LINES);
            let flat = format!("{lines:?}");
            assert!(flat.contains("Accent(\"Click to retry\")"), "{flat}");
            assert!(flat.contains("saved."), "{flat}");
            assert!(flat.contains('\u{2026}'), "the long message is cut: {flat}");
            assert!(driver.model.lines.t == 0.0, "no text panel above the row");
            assert!(driver.model.tag_a.t == 0.0 && driver.model.x_a.t == 0.0);
            let m = Metrics::new(1.0, 1.0);
            let g = geometry(&driver.model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
            assert!(hit_areas(&driver.model, &g).confirm.is_some(), "a click on the error does something");
        }
    }

    /// Writing and the done words take the whole pill: the meter folds away, no tag,
    /// no X, the pill closes around icon plus word.
    #[test]
    fn words_take_the_whole_pill() {
        for style in WHOLE {
            let mut driver = Driver::new();
            driver.style = Some(style);
            let mut raster = FakeRaster::new();
            let rec = PillState::Recording { level: 0.5, live_text: String::new(), mode: PillMode::Dictate };
            settle(&mut driver, &rec, 1.0, 1.0, 1.0, &mut raster);
            assert!(driver.model.whole.current().is_none(), "{style:?}: a plain dictation shows only the meter");
            assert_eq!(driver.model.w.t, PILL_WIDTH);
            settle(&mut driver, &PillState::Processing, 1.0, 1.0, 1.0, &mut raster);
            let model = &driver.model;
            assert_eq!(model.whole.current().map(|l| l.key.as_str()), Some("word:Writing"), "{style:?}");
            assert!(model.fold.v > 0.99, "{style:?}: the meter folded");
            assert!(model.w.t < IDLE_WIDTH + 20.0 && model.w.t > 60.0, "{style:?}: closes around the word, {}", model.w.t);
            assert_eq!(model.row_h.t, DONE_HEIGHT);
            assert!(model.labels.is_empty() && model.tag_a.v < 0.01 && model.x_a.v < 0.01, "no tag, no X");
            settle(&mut driver, &PillState::Done { tag: Some(DoneTag::Pasted) }, 1.0, 1.0, 1.0, &mut raster);
            assert_eq!(driver.model.whole.current().map(|l| l.key.as_str()), Some("word:Pasted"));
            assert_eq!(driver.model.whole.layers.len(), 1, "Writing has left");
            // Left and right of the word the body is empty: no meter.
            let m = Metrics::new(1.0, 1.0);
            let g = geometry(&driver.model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
            let lit = |x: f32| {
                let index = ((g.cy as i32 * driver.width + x as i32) * 4) as usize;
                driver.pixels()[index + 2] > 60
            };
            assert!(!lit(g.x + 6.0) && !lit(g.x + g.w - 6.0), "{style:?}: meter gone");
            assert!((g.x as i32..(g.x + g.w) as i32).any(|x| lit(x as f32)), "{style:?}: word drawn");
        }
    }

    /// Command and Prompt forge stand in the pill at the start; once the user
    /// speaks the meter takes over. A press that grows into the forge chord later
    /// names it again.
    #[test]
    fn modes_name_themselves_until_the_user_speaks() {
        for style in WHOLE {
            let mut driver = Driver::new();
            driver.style = Some(style);
            let mut raster = FakeRaster::new();
            let rec = |level: f32, mode| PillState::Recording { level, live_text: String::new(), mode };
            settle(&mut driver, &rec(0.0, PillMode::Command), 1.5, 1.0, 1.0, &mut raster);
            assert_eq!(driver.model.whole.current().map(|l| l.key.as_str()), Some("word:Command"));
            assert!(driver.model.w.t < PILL_WIDTH && driver.model.fold.v > 0.99);
            settle(&mut driver, &rec(0.5, PillMode::Command), 1.0, 1.0, 1.0, &mut raster);
            assert!(driver.model.whole.current().is_none(), "{style:?}: speaking brings the meter");
            assert_eq!(driver.model.w.t, PILL_WIDTH);
            assert!(driver.model.fold.v < 0.01);
            settle(&mut driver, &rec(0.5, PillMode::Forge), 0.3, 1.0, 1.0, &mut raster);
            assert_eq!(driver.model.whole.current().map(|l| l.key.as_str()), Some("word:Prompt forge"));
            settle(&mut driver, &rec(0.5, PillMode::Forge), 1.0, 1.0, 1.0, &mut raster);
            assert!(driver.model.whole.current().is_none());
            // Still a recording: a click stops it.
            let m = Metrics::new(1.0, 1.0);
            let g = geometry(&driver.model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
            assert!(hit_areas(&driver.model, &g).confirm.is_some());
        }
    }

    /// The scratchpad chord names itself at the start like Command, gives way to the
    /// meter once the user speaks, comes back instead of Writing while its text is
    /// written and ends on Added. A retry (processing from idle) writes as usual.
    #[test]
    fn the_scratchpad_names_itself_while_recording_and_writing() {
        for style in WHOLE {
            let mut driver = Driver::new();
            driver.style = Some(style);
            let mut raster = FakeRaster::new();
            let rec = |level: f32| PillState::Recording { level, live_text: String::new(), mode: PillMode::Scratchpad };
            let key = |driver: &Driver| driver.model.whole.current().map(|l| l.key.clone());
            settle(&mut driver, &rec(0.0), 1.5, 1.0, 1.0, &mut raster);
            assert_eq!(key(&driver).as_deref(), Some("word:Scratchpad"), "{style:?}");
            assert!(driver.model.w.t < PILL_WIDTH && driver.model.fold.v > 0.99, "{style:?}: the pill closes around it");
            settle(&mut driver, &rec(0.5), 1.0, 1.0, 1.0, &mut raster);
            assert!(driver.model.whole.current().is_none(), "{style:?}: speaking brings the meter");
            settle(&mut driver, &PillState::Processing, 1.0, 1.0, 1.0, &mut raster);
            let layer = driver.model.whole.current().expect("a word while writing");
            assert_eq!(layer.key, "word:Scratchpad", "{style:?}: not Writing");
            let Content::Word { spec, .. } = &layer.content else { panic!("a word") };
            assert!(spec.writing && spec.glyph == Glyph::StickyNote, "{style:?}: the working mark follows");
            settle(&mut driver, &PillState::Done { tag: Some(DoneTag::Scratchpad) }, 1.0, 1.0, 1.0, &mut raster);
            assert_eq!(key(&driver).as_deref(), Some("word:Added"), "{style:?}");
            settle(&mut driver, &PillState::Done { tag: None }, 1.0, 1.0, 1.0, &mut raster);
            settle(&mut driver, &PillState::Processing, 1.0, 1.0, 1.0, &mut raster);
            assert_eq!(key(&driver).as_deref(), Some("word:Writing"), "{style:?}: a retry writes as usual");
        }
    }

    /// Released before the meter took over: the start word stays and only gains the
    /// working mark, no second entrance.
    #[test]
    fn a_short_scratchpad_press_keeps_its_word_into_the_writing() {
        for style in WHOLE {
            let mut driver = Driver::new();
            driver.style = Some(style);
            let mut raster = FakeRaster::new();
            let rec = PillState::Recording { level: 0.6, live_text: String::new(), mode: PillMode::Scratchpad };
            settle(&mut driver, &rec, 0.4, 1.0, 1.0, &mut raster);
            let born = driver.model.whole.current().map(|l| l.born).expect("the word stands");
            let width = driver.model.w.t;
            settle(&mut driver, &PillState::Processing, 0.5, 1.0, 1.0, &mut raster);
            let layer = driver.model.whole.current().expect("still the word");
            assert_eq!(layer.born, born, "{style:?}: same layer");
            let Content::Word { spec, .. } = &layer.content else { panic!("a word") };
            assert!(spec.writing, "{style:?}: the working mark came in place");
            assert!(driver.model.w.t > width, "{style:?}: the pill makes room for the mark");
            assert_eq!(driver.model.whole.layers.len(), 1);
        }
    }

    /// Silence is one thin line: Halftone one row of dots, Line a flat trace.
    #[test]
    fn silence_is_a_thin_line() {
        for style in WHOLE {
            let mut driver = Driver::new();
            driver.style = Some(style);
            let mut raster = FakeRaster::new();
            let rec = PillState::Recording { level: 0.0, live_text: String::new(), mode: PillMode::Dictate };
            settle(&mut driver, &rec, 1.0, 1.0, 1.0, &mut raster);
            let m = Metrics::new(1.0, 1.0);
            let g = geometry(&driver.model, &m, driver.width, driver.height, MARGIN as i32 + DROP as i32);
            let rows: Vec<i32> = ((g.y as i32 + 3)..(g.y + g.h) as i32 - 3)
                .filter(|&y| {
                    ((g.x + 20.0) as i32..(g.x + g.w - 20.0) as i32).any(|x| {
                        let index = ((y * driver.width + x) * 4) as usize;
                        driver.pixels()[index + 2] > 90
                    })
                })
                .collect();
            assert!(!rows.is_empty() && rows.len() <= 3, "{style:?}: lit rows {rows:?}");
        }
    }
}
