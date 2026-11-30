//! Drawing helpers in DIP on top of the canvas: text in CSS line boxes, buttons, toggles, kbd
//! caps, icons. Everything takes the current element animation (opacity, rise offset).
use super::canvas::{icon_mask, Canvas, Rgb};
use super::text::{Face, Style, Text};
use std::collections::HashMap;
use std::rc::Rc;

pub const W: f32 = 600.0;
pub const H: f32 = 400.0;
pub const RADIUS: f32 = 12.0;

pub mod color {
    use super::super::canvas::{hex, Rgb};
    pub const BG: Rgb = hex(0x0e0e0e);
    pub const SURFACE_2: Rgb = hex(0x1a1a19);
    pub const SURFACE_3: Rgb = hex(0x242422);
    pub const BORDER_STRONG: Rgb = hex(0x33332f);
    pub const TEXT: Rgb = hex(0xede8dd);
    pub const TEXT_2: Rgb = hex(0xb3ada2);
    pub const TEXT_3: Rgb = hex(0x858076);
    pub const ACCENT: Rgb = hex(0x3b82f6);
    pub const INK: Rgb = hex(0xede8dd);
    pub const INK_HOVER: Rgb = hex(0xffffff);
    pub const INK_TEXT: Rgb = hex(0x0e0e0e);
    pub const DANGER: Rgb = hex(0xf0736f);
    pub const FIELD_BG: Rgb = hex(0x151515);
    pub const TOGGLE_OFF: Rgb = hex(0x33332f);
    pub const REC: Rgb = hex(0xe5484d);
    pub const GLASS: Rgb = hex(0x131313);
    pub const WHITE: Rgb = hex(0xffffff);
}

pub mod style {
    use super::{Face, Style};
    pub const KICKER: Style = Style::new(Face::MonoMedium, 11.5, 0.14);
    pub const H1: Style = Style::new(Face::Extrabold, 46.0, -0.052);
    pub const H2: Style = Style::new(Face::Bold, 28.0, -0.04);
    pub const LEAD: Style = Style::new(Face::Regular, 14.5, 0.0);
    pub const FOOT: Style = Style::new(Face::Mono, 11.0, 0.1);
    pub const BTN: Style = Style::new(Face::Semibold, 14.0, -0.005);
    pub const BTN_TEXT: Style = Style::new(Face::Medium, 14.0, -0.005);
    pub const TITLE: Style = Style::new(Face::Medium, 12.5, -0.005);
    pub const T1: Style = Style::new(Face::Medium, 14.0, 0.0);
    pub const T2: Style = Style::new(Face::Regular, 12.5, 0.0);
    pub const PATH: Style = Style::new(Face::Mono, 12.0, 0.0);
    pub const BIG: Style = Style::new(Face::Extrabold, 92.0, -0.065).tabular();
    pub const PCT: Style = Style::new(Face::Bold, 38.64, -0.02);
    pub const STATUS: Style = Style::new(Face::MonoMedium, 11.5, 0.12);
    pub const NOTE: Style = Style::new(Face::Regular, 12.5, 0.0);
    pub const KBD: Style = Style::new(Face::MonoMedium, 12.0, 0.0);
    pub const ERR: Style = Style::new(Face::Mono, 11.5, 0.0);
    pub const ERR_B: Style = Style::new(Face::MonoMedium, 11.5, 0.0);
}

pub type Icon = &'static [&'static [(f32, f32)]];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Id {
    Minimize,
    Close,
    Install,
    Options,
    Back,
    Autostart,
    Desktop,
    Change,
    Launch,
    Finish,
    Retry,
    OpenLog,
    Copy,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub id: Id,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Default)]
pub struct Icons(HashMap<(usize, u32), Rc<super::text::Mask>>);

pub struct Painter<'a> {
    pub c: &'a mut Canvas,
    pub text: &'a mut Text,
    pub icons: &'a mut Icons,
    pub s: f32,
    pub ox: f32,
    pub oy: f32,
    pub alpha: f32,
    pub dy: f32,
    pub hits: Vec<Hit>,
    pub record_hits: bool,
    pub hover: &'a HashMap<Id, f32>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Ink,
    Ghost,
    Plain,
}

pub enum Span<'a> {
    T(&'a str),
    K(&'a str),
    Br,
}

impl<'a> Painter<'a> {
    pub fn px(&self, x: f32) -> f32 {
        self.ox + x * self.s
    }
    pub fn py(&self, y: f32) -> f32 {
        self.oy + (y + self.dy) * self.s
    }
    pub fn set(&mut self, alpha: f32, dy: f32) {
        self.alpha = alpha;
        self.dy = dy;
    }
    pub fn hover(&self, id: Id) -> f32 {
        self.hover.get(&id).copied().unwrap_or(0.0)
    }
    pub fn hit(&mut self, id: Id, x: f32, y: f32, w: f32, h: f32) {
        if self.record_hits {
            self.hits.push(Hit { id, x, y, w, h });
        }
    }

    pub fn width(&self, st: Style, text: &str) -> f32 {
        self.text.width(st, text)
    }

    /// Text with its baseline at `baseline` (DIP). Returns the advance in DIP.
    pub fn text_at(&mut self, st: Style, color: Rgb, x: f32, baseline: f32, text: &str) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let px = self.px(x);
        let ix = px.floor();
        let mask = self.text.mask(st, text, self.s, px - ix);
        let by = self.py(baseline).round() as i32;
        self.c.mask(&mask, ix as i32, by, color, self.alpha);
        self.text.width(st, text)
    }

    /// Text in a CSS line box of height `line` whose top is at `top`.
    pub fn text(&mut self, st: Style, color: Rgb, x: f32, top: f32, line: f32, text: &str) -> f32 {
        let baseline = top + self.text.baseline_in(st, line);
        self.text_at(st, color, x, baseline, text)
    }

    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb, a: f32) {
        let s = self.s;
        self.c.rrect(self.px(x), self.py(y), w * s, h * s, r * s, color, a * self.alpha);
    }

    /// CSS `box-shadow: 0 0 0 1px` (a ring just outside the box).
    pub fn ring(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb, a: f32) {
        let s = self.s;
        self.c.rrect_stroke(self.px(x) - s, self.py(y) - s, (w + 2.0) * s, (h + 2.0) * s, (r + 1.0) * s, s, color, a * self.alpha);
    }

    /// A 1px border inside the box.
    pub fn border(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb, a: f32) {
        let s = self.s;
        self.c.rrect_stroke(self.px(x), self.py(y), w * s, h * s, r * s, s, color, a * self.alpha);
    }

    pub fn icon(&mut self, icon: Icon, x: f32, y: f32, size: f32, color: Rgb, a: f32) {
        let px_size = (size * self.s).round();
        let key = (icon.as_ptr() as usize, px_size.to_bits());
        let mask = self.icons.0.entry(key).or_insert_with(|| Rc::new(icon_mask(icon, px_size))).clone();
        let ix = self.px(x).round() as i32;
        let iy = self.py(y).round() as i32;
        self.c.mask(&mask, ix, iy, color, a * self.alpha);
    }

    /// The real app icon: lucide AudioLines (6 bars, stroke 2.2) on the dark rounded square,
    /// same geometry as `_dev/icon/make-icon.py` (glyph 538 of 1024 tall, centred).
    pub fn app_icon(&mut self, x: f32, y: f32, size: f32, ring: bool) {
        let k = size / 1024.0;
        if ring {
            self.ring(x, y, size, size, size * 0.22, color::TEXT, 0.10);
        }
        self.rrect(x, y, size, size, 225.0 * k, super::canvas::hex(0x1c1b19), 1.0);
        const LINES: [(f32, f32, f32); 6] = [(2.0, 10.0, 13.0), (6.0, 6.0, 17.0), (10.0, 3.0, 21.0), (14.0, 8.0, 15.0), (18.0, 5.0, 18.0), (22.0, 10.0, 13.0)];
        let sw = 2.2;
        let s = 538.0 / (18.0 + sw);
        let o = 512.0 - 12.0 * s;
        let r = sw / 2.0 * s;
        for (lx, y1, y2) in LINES {
            let bx = o + lx * s - r;
            let by = o + y1 * s - r;
            let bh = (y2 - y1) * s + 2.0 * r;
            self.rrect(x + bx * k, y + by * k, 2.0 * r * k, bh * k, r * k, super::canvas::hex(0xfaf8f5), 1.0);
        }
    }

    /// Width of an `.actions .btn` with this label and optional 16px icon.
    pub fn button_width(&self, kind: Kind, label: &str, icon: bool) -> f32 {
        let st = if kind == Kind::Plain { style::BTN_TEXT } else { style::BTN };
        let content = self.width(st, label) + if icon { 16.0 + 8.0 } else { 0.0 };
        match kind {
            Kind::Ink => content + 40.0,
            Kind::Ghost => content + 42.0,
            Kind::Plain => content + 20.0,
        }
    }

    /// `.btn` (height 44 in actions, 32 for btn-text). Icon before the label, or after it.
    #[allow(clippy::too_many_arguments)]
    pub fn button(&mut self, id: Id, kind: Kind, x: f32, y: f32, h: f32, label: &str, icon: Option<Icon>, icon_after: bool) -> f32 {
        let w = self.button_width(kind, label, icon.is_some());
        let hv = self.hover(id);
        let (fg, st) = match kind {
            Kind::Ink => {
                let bg = super::canvas::mix(color::INK, color::INK_HOVER, hv);
                self.rrect(x, y, w, h, 9.0, bg, 1.0);
                (color::INK_TEXT, style::BTN)
            }
            Kind::Ghost => {
                let bg = super::canvas::mix(color::SURFACE_2, color::SURFACE_3, hv);
                let a = 0.86 + 0.14 * hv;
                self.rrect(x, y, w, h, 9.0, bg, a);
                self.border(x, y, w, h, 9.0, color::BORDER_STRONG, 1.0);
                (color::TEXT, style::BTN)
            }
            Kind::Plain => {
                self.rrect(x, y, w, h, 8.0, color::TEXT, 0.07 * hv);
                (super::canvas::mix(color::TEXT_2, color::TEXT, hv), style::BTN_TEXT)
            }
        };
        let pad = match kind {
            Kind::Ink => 20.0,
            Kind::Ghost => 21.0,
            Kind::Plain => 10.0,
        };
        let line_top = y + (h - 21.0) / 2.0;
        let mut cx = x + pad;
        let icon_y = y + (h - 16.0) / 2.0;
        if let (Some(ic), false) = (icon, icon_after) {
            self.icon(ic, cx, icon_y, 16.0, fg, 1.0);
            cx += 24.0;
        }
        cx += self.text(st, fg, cx, line_top, 21.0, label);
        if let (Some(ic), true) = (icon, icon_after) {
            self.icon(ic, cx + 8.0, icon_y, 16.0, fg, 1.0);
        }
        self.hit(id, x, y, w, h);
        w
    }

    /// The switch from the app (40 x 24); `on` animates 0..1.
    pub fn toggle(&mut self, id: Id, x: f32, y: f32, on: f32) {
        let bg = super::canvas::mix(color::TOGGLE_OFF, color::INK, on);
        self.rrect(x, y, 40.0, 24.0, 12.0, bg, 1.0);
        let knob = super::canvas::mix(color::TEXT, color::INK_TEXT, on);
        let s = self.s;
        let cx = self.px(x + 3.0 + 9.0 + 16.0 * on);
        let cy = self.py(y + 12.0);
        self.c.circle(cx, cy, 9.0 * s, knob, self.alpha);
        self.hit(id, x, y, 40.0, 24.0);
    }

    /// Kicker / foot style row: items separated by `gap`, each with its own colour.
    pub fn row(&mut self, st: Style, x: f32, top: f32, line: f32, gap: f32, items: &[(&str, Rgb)]) -> f32 {
        let mut cx = x;
        for (i, (t, c)) in items.iter().enumerate() {
            if i > 0 {
                cx += gap;
            }
            cx += self.text(st, *c, cx, top, line, t);
        }
        cx - x
    }

    /// The lead paragraph with inline kbd caps, wrapped at `max` DIP. Returns the line count.
    pub fn lead(&mut self, x: f32, top: f32, max: f32, color: Rgb, spans: &[Span]) -> usize {
        const LINE: f32 = 22.475;
        enum Piece<'b> {
            W(&'b str),
            K(&'b str),
            Br,
        }
        let mut pieces = Vec::new();
        for s in spans {
            match s {
                Span::T(t) => {
                    let mut start = 0;
                    for (i, ch) in t.char_indices() {
                        if ch == ' ' {
                            pieces.push(Piece::W(&t[start..=i]));
                            start = i + 1;
                        }
                    }
                    if start < t.len() {
                        pieces.push(Piece::W(&t[start..]));
                    }
                }
                Span::K(k) => pieces.push(Piece::K(k)),
                Span::Br => pieces.push(Piece::Br),
            }
        }
        let kbd_w = |p: &Painter, k: &str| p.width(style::KBD, k) + 16.0;
        // Greedy wrap into lines of pieces.
        let mut lines: Vec<Vec<&Piece>> = vec![Vec::new()];
        let mut lx = 0.0;
        for piece in &pieces {
            let (w, trimmed) = match piece {
                Piece::W(t) => (self.width(style::LEAD, t), self.width(style::LEAD, t.trim_end())),
                Piece::K(k) => (kbd_w(self, k), kbd_w(self, k)),
                Piece::Br => {
                    lines.push(Vec::new());
                    lx = 0.0;
                    continue;
                }
            };
            if lx > 0.0 && lx + trimmed > max {
                lines.push(Vec::new());
                lx = 0.0;
            }
            lines.last_mut().unwrap().push(piece);
            lx += w;
        }
        let baseline_off = self.text.baseline_in(style::LEAD, LINE);
        let kbd_base = self.text.baseline_in(style::KBD, 12.0);
        for (li, line) in lines.iter().enumerate() {
            let baseline = top + li as f32 * LINE + baseline_off;
            let mut cx = x;
            let mut run = String::new();
            let flush = |p: &mut Painter, run: &mut String, cx: &mut f32| {
                if !run.is_empty() {
                    let t = std::mem::take(run);
                    *cx += p.text_at(style::LEAD, color, *cx, baseline, &t);
                    run.clear();
                }
            };
            for piece in line {
                match piece {
                    Piece::W(t) => run.push_str(t),
                    Piece::K(k) => {
                        flush(self, &mut run, &mut cx);
                        let w = kbd_w(self, k);
                        let kb = baseline - 1.0;
                        let ky = kb - 5.0 - kbd_base;
                        self.rrect(cx, ky, w, 22.0, 6.0, color::BORDER_STRONG, 1.0);
                        self.rrect(cx + 1.0, ky + 1.0, w - 2.0, 19.0, 5.0, color::FIELD_BG, 1.0);
                        self.text_at(style::KBD, color::TEXT, cx + 8.0, kb, k);
                        cx += w;
                    }
                    Piece::Br => {}
                }
            }
            flush(self, &mut run, &mut cx);
        }
        lines.len()
    }
}

/// Fits a path into `max` DIP by cutting the middle ("C:\Users\…\Spechy").
pub fn ellipsize_middle(text: &Text, st: Style, s: &str, max: f32) -> String {
    if text.width(st, s) <= max {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut keep = chars.len();
    while keep > 4 {
        keep -= 1;
        let head = keep / 2;
        let tail = keep - head;
        let t: String = chars[..head].iter().chain(['\u{2026}'].iter()).chain(chars[chars.len() - tail..].iter()).collect();
        if text.width(st, &t) <= max {
            return t;
        }
    }
    s.chars().take(4).collect()
}
