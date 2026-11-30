//! The Setup window of mockup variant A ("Halftone Hero"): steps, their layout, the
//! enter/leave choreography and the reactions to input and to the install worker.
//! Layout numbers are the CSS of `_dev/mockups/installer-2026-11/variant-a-halftone.html`.
use super::canvas::{mix, Canvas, Rgb};
use super::field::{Field, Shape};
use super::icons;
use super::paint::{color, ellipsize_middle, style, Hit, Icons, Id, Kind, Painter, Span, H, RADIUS, W};
use super::text::Text;
use crate::install::{Choices, Failure};
use crate::options::Diagnosis;
use crate::progress::{Display, Stage};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Welcome,
    Options,
    Installing,
    Done,
    Error,
    Update,
}

/// What the window asks its host to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    None,
    Minimize,
    /// Start (or restart) the install worker.
    StartInstall,
    ChooseFolder,
    CopyDetails,
    OpenLog,
    Launch,
    /// Fade out, then end the process with this code.
    Exit(i32),
    /// Fade out and hide; the worker finishes in the background.
    Hide,
}

const EASE: (f32, f32, f32, f32) = (0.23, 1.0, 0.32, 1.0);
const EASE_IN: (f32, f32, f32, f32) = (0.42, 0.0, 1.0, 1.0);
const EASE_OUT: (f32, f32, f32, f32) = (0.0, 0.0, 0.58, 1.0);

/// CSS cubic-bezier timing function.
pub fn bezier(curve: (f32, f32, f32, f32), x: f32) -> f32 {
    let (x1, y1, x2, y2) = curve;
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bx = |t: f32| 3.0 * (1.0 - t) * (1.0 - t) * t * x1 + 3.0 * (1.0 - t) * t * t * x2 + t * t * t;
    let by = |t: f32| 3.0 * (1.0 - t) * (1.0 - t) * t * y1 + 3.0 * (1.0 - t) * t * t * y2 + t * t * t;
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if bx(mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    by((lo + hi) / 2.0)
}

fn k(t: f64, start: f64, dur: f64) -> f32 {
    (((t - start) / dur).clamp(0.0, 1.0)) as f32
}

#[derive(Clone, Copy)]
struct DotState {
    size: f32,
    alpha: f32,
    color: Rgb,
}

#[derive(Clone, Copy)]
struct Dot {
    from: DotState,
    to: DotState,
    since: f64,
}

const DOTS: usize = 44;

pub struct State {
    pub step: Step,
    pub version: String,
    pub reduced: bool,
    pub update_mode: bool,
    pub choices: Choices,
    pub dir_display: String,
    pub size_mb: u64,
    // installing
    pub target: f32,
    pub display: Display,
    pub stage: Stage,
    pub finished_at: Option<f64>,
    pub failure: Option<Failure>,
    pub failed_at: Option<f64>,
    status: (String, f64),
    status_prev: Option<(String, f64)>,
    dots: [Dot; DOTS],
    bad: bool,
    // update ending
    head_swap: Option<f64>,
    // toggles animate
    toggle_anim: [f32; 2],
    copied_at: Option<f64>,
}

pub struct App {
    pub st: State,
    text: Text,
    icons: Icons,
    pub field: Field,
    pub now: f64,
    shown_at: f64,
    leaving: Option<(Step, f64)>,
    pending: Option<(Step, f64)>,
    hover_id: Option<Id>,
    pressed: Option<Id>,
    hover: HashMap<Id, f32>,
    hits: Vec<Hit>,
    closing: Option<(f64, Action)>,
    pub hidden: bool,
    pub exit_code: Option<i32>,
    pub update_done_at: Option<f64>,
    later: Option<(f64, Step)>,
    done_handled: bool,
    layer: Canvas,
    layer_key: Option<(Step, u32, Option<Id>)>,
    levels: Vec<u8>,
    dirty: bool,
}

impl App {
    pub fn new(start: Step, version: &str, reduced: bool, choices: Choices, dir_display: String, size_mb: u64) -> App {
        let base = DotState { size: 4.0, alpha: 0.35, color: color::TEXT_3 };
        let mut app = App {
            st: State {
                step: start,
                version: version.to_string(),
                reduced,
                update_mode: start == Step::Update,
                choices,
                dir_display,
                size_mb,
                target: 0.0,
                display: Display::default(),
                stage: if start == Step::Update { Stage::Closing } else { Stage::Checking },
                finished_at: None,
                failure: None,
                failed_at: None,
                status: (String::new(), 0.0),
                status_prev: None,
                dots: [Dot { from: base, to: base, since: -1.0 }; DOTS],
                bad: false,
                head_swap: None,
                toggle_anim: [choices.autostart as u8 as f32, choices.desktop as u8 as f32],
                copied_at: None,
            },
            text: Text::new(),
            icons: Icons::default(),
            field: Field::new(reduced),
            now: 0.0,
            shown_at: 0.0,
            leaving: None,
            pending: None,
            hover_id: None,
            pressed: None,
            hover: HashMap::new(),
            hits: Vec::new(),
            closing: None,
            hidden: false,
            exit_code: None,
            update_done_at: None,
            later: None,
            done_handled: false,
            layer: Canvas::new(0, 0),
            layer_key: None,
            levels: Vec::new(),
            dirty: true,
        };
        app.show(start, 0.0);
        app
    }

    fn show(&mut self, step: Step, at: f64) {
        self.st.step = step;
        self.shown_at = at;
        match step {
            Step::Welcome => self.field.set(1.0, 1.0, Shape::CalmLeft(0.2)),
            Step::Options => self.field.set(0.7, 0.85, Shape::CalmLeft(0.35)),
            Step::Installing => self.field.set(1.7, 1.0, Shape::Band(self.st.display.value)),
            Step::Done => self.field.set(0.8, 1.0, Shape::CalmLeft(0.2)),
            Step::Error => self.field.set(0.35, 0.55, Shape::CalmLeft(0.3)),
            Step::Update => self.field.set(1.5, 1.0, Shape::Band(self.st.display.value)),
        }
        if matches!(step, Step::Installing | Step::Update) {
            let label = self.st.stage.label().to_string();
            self.st.status = (label, at - 1.0);
            self.st.status_prev = None;
        }
    }

    pub fn go(&mut self, step: Step) {
        let delay = if self.st.reduced { 0.0 } else { 0.130 };
        self.leaving = Some((self.st.step, self.now));
        self.pending = Some((step, self.now + delay));
        self.hover_id = None;
        self.pressed = None;
    }

    /// Resets the install state for a (new) run.
    pub fn begin_install(&mut self) {
        let s = &mut self.st;
        s.target = 0.0;
        s.display = Display::default();
        s.stage = if s.update_mode { Stage::Closing } else { Stage::Checking };
        s.finished_at = None;
        s.failed_at = None;
        s.bad = false;
        self.done_handled = false;
        self.update_done_at = None;
        let s = &mut self.st;
        s.head_swap = None;
        let base = DotState { size: 4.0, alpha: 0.35, color: color::TEXT_3 };
        s.dots = [Dot { from: base, to: base, since: -1.0 }; DOTS];
    }

    pub fn on_progress(&mut self, target: f32, stage: Stage) {
        self.st.target = self.st.target.max(target);
        if stage != self.st.stage {
            self.st.stage = stage;
        }
    }

    pub fn on_done(&mut self) {
        self.st.target = 1.0;
        self.st.stage = Stage::Finishing;
        self.st.finished_at = Some(self.now);
    }

    pub fn on_failed(&mut self, failure: Failure) {
        self.st.failure = Some(failure);
        self.st.failed_at = Some(self.now);
        self.st.bad = true;
    }

    /// Advances all animation to `now` (seconds). Returns an action the host must carry out.
    pub fn tick(&mut self, now: f64) -> Action {
        let dt = ((now - self.now).max(0.0) as f32).min(0.1);
        self.now = now;
        if let Some((step, at)) = self.pending {
            if now >= at {
                self.pending = None;
                self.show(step, at);
            }
        }
        if let Some((_, at)) = self.leaving {
            if now - at > 0.25 {
                self.leaving = None;
            }
        }
        // hover fades (120 to 140 ms in the CSS)
        let ids: Vec<Id> = self.hover.keys().copied().chain(self.hover_id).collect();
        for id in ids {
            let target = if Some(id) == self.hover_id { 1.0 } else { 0.0 };
            let v = self.hover.entry(id).or_insert(0.0);
            let step = dt / 0.14;
            *v = if target > *v { (*v + step).min(target) } else { (*v - step).max(target) };
        }
        self.hover.retain(|id, v| *v > 0.0 || Some(*id) == self.hover_id);
        for (i, on) in [self.st.choices.autostart, self.st.choices.desktop].iter().enumerate() {
            let t = if *on { 1.0 } else { 0.0 };
            let a = &mut self.st.toggle_anim[i];
            let step = dt / 0.22;
            *a = if t > *a { (*a + step).min(t) } else { (*a - step).max(t) };
        }

        // progress
        if matches!(self.st.step, Step::Installing | Step::Update) {
            let target = if self.st.bad { self.st.display.value } else { self.st.target };
            self.st.display.step(target, dt);
            if self.st.reduced {
                self.st.display.value = self.st.display.value.max(target.min(self.st.display.value + dt * 4.0));
            }
            let p = self.st.display.value;
            self.field.shape = Shape::Band(p);
            let label = if self.st.update_mode && self.update_done_at.is_some() {
                format!("Installed {}", self.st.version)
            } else {
                self.st.stage.label().to_string()
            };
            if label != self.st.status.0 {
                let old = std::mem::replace(&mut self.st.status, (label, now));
                self.st.status_prev = Some((old.0, now));
            }
            self.update_dots(p);
        }
        self.field.step(dt);

        // install finished: Done once the number reached 100
        if self.st.finished_at.is_some() && self.st.display.complete() && !self.done_handled && self.pending.is_none() {
            if self.st.update_mode {
                self.done_handled = true;
                self.update_done_at = Some(now);
                self.st.head_swap = Some(now);
            } else if self.st.step == Step::Installing {
                self.done_handled = true;
                if self.hidden {
                    self.exit_code = Some(0);
                } else if !matches!(self.closing, Some((_, Action::Hide))) {
                    self.go_later(Step::Done, 0.45);
                }
            }
        }
        if let Some(at) = self.update_done_at {
            if self.hidden {
                self.exit_code = Some(0);
            } else if now - at > 1.6 && self.closing.is_none() {
                self.closing = Some((now, Action::Exit(0)));
            }
        }
        if let Some(at) = self.st.failed_at {
            if now - at > 0.5 && matches!(self.st.step, Step::Installing | Step::Update) && self.pending.is_none() {
                self.st.failed_at = None;
                // Hidden while it failed: show the error after all.
                self.hidden = false;
                self.closing = None;
                self.go(Step::Error);
            }
        }
        if let Some((at, after)) = self.closing {
            let dur = if self.st.reduced { 0.2 } else { 0.52 };
            if now - at >= dur {
                self.closing = None;
                match after {
                    Action::Exit(code) => self.exit_code = Some(code),
                    Action::Hide => {
                        self.hidden = true;
                        if self.done_handled {
                            self.exit_code = Some(0);
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some((at, step)) = self.later {
            if now >= at {
                self.later = None;
                self.go(step);
            }
        }
        Action::None
    }

    fn update_dots(&mut self, p: f32) {
        let n = (p * DOTS as f32).round() as usize;
        let now = self.now;
        for (i, dot) in self.st.dots.iter_mut().enumerate() {
            let on = (n > 0 && i < n - 1) || (p >= 1.0 && i < n);
            let edge = n > 0 && i == n - 1 && p < 1.0;
            let to = if self.st.bad && (on || edge) {
                DotState { size: 7.0, alpha: 1.0, color: color::DANGER }
            } else if edge {
                DotState { size: 9.0, alpha: 1.0, color: color::TEXT }
            } else if on {
                DotState { size: 7.0, alpha: 1.0, color: color::TEXT }
            } else {
                DotState { size: 4.0, alpha: 0.35, color: color::TEXT_3 }
            };
            if to.size != dot.to.size || to.color != dot.to.color || to.alpha != dot.to.alpha {
                let cur = dot_now(dot, now, self.st.reduced);
                *dot = Dot { from: cur, to, since: now };
            }
        }
    }

    /// Whether anything besides the field moves (fast frames needed).
    pub fn animating(&self) -> bool {
        let now = self.now;
        self.pending.is_some()
            || self.leaving.is_some()
            || self.closing.is_some()
            || self.later.is_some()
            || now - self.shown_at < 1.2
            || self.hover.values().any(|v| *v > 0.0 && *v < 1.0)
            || self.st.toggle_anim.iter().zip([self.st.choices.autostart, self.st.choices.desktop]).any(|(a, on)| *a != on as u8 as f32)
            || (matches!(self.st.step, Step::Installing | Step::Update))
            || self.st.copied_at.is_some_and(|t| now - t < 1.6)
            || self.st.head_swap.is_some_and(|t| now - t < 0.7)
    }

    /// Whether the field itself needs frames.
    pub fn field_live(&self) -> bool {
        !self.st.reduced || !self.field.settled()
    }

    /// Window opacity and downward offset (DIP) while fading out.
    pub fn window_fx(&self) -> (f32, f32) {
        if self.hidden {
            return (0.0, 0.0);
        }
        match self.closing {
            Some((at, _)) => {
                let dur = if self.st.reduced { 0.2 } else { 0.52 };
                let t = k(self.now, at, dur);
                let o = 1.0 - bezier(EASE_OUT, t);
                let dy = if self.st.reduced { 0.0 } else { 8.0 * bezier(EASE, t) };
                (o, dy)
            }
            None => (1.0, 0.0),
        }
    }

    pub fn is_closing(&self) -> bool {
        self.closing.is_some()
    }

    // ---------------------------------------------------------------- input

    pub fn hit_at(&self, x: f32, y: f32) -> Option<Id> {
        if self.pending.is_some() || self.closing.is_some() {
            return None;
        }
        self.hits.iter().rev().find(|h| x >= h.x && x < h.x + h.w && y >= h.y && y < h.y + h.h).map(|h| h.id)
    }

    /// The title bar drags the window, except over its buttons.
    pub fn is_caption(&self, x: f32, y: f32) -> bool {
        y < 40.0 && !matches!(self.hit_at(x, y), Some(Id::Minimize | Id::Close))
    }

    pub fn mouse_move(&mut self, pos: Option<(f32, f32)>) {
        self.hover_id = pos.and_then(|(x, y)| self.hit_at(x, y));
    }

    pub fn hovering_button(&self) -> bool {
        self.hover_id.is_some()
    }

    pub fn mouse_down(&mut self, x: f32, y: f32) {
        self.pressed = self.hit_at(x, y);
    }

    pub fn mouse_up(&mut self, x: f32, y: f32) -> Action {
        let pressed = self.pressed.take();
        match (pressed, self.hit_at(x, y)) {
            (Some(a), Some(b)) if a == b => self.activate(a),
            _ => Action::None,
        }
    }

    pub fn key_enter(&mut self) -> Action {
        if self.pending.is_some() || self.closing.is_some() {
            return Action::None;
        }
        match self.st.step {
            Step::Welcome | Step::Options => self.activate(Id::Install),
            Step::Done => self.activate(Id::Launch),
            Step::Error => self.activate(Id::Retry),
            _ => Action::None,
        }
    }

    pub fn key_escape(&mut self) -> Action {
        if self.closing.is_some() {
            return Action::None;
        }
        self.activate(Id::Close)
    }

    fn close_with(&mut self, after: Action) -> Action {
        self.closing = Some((self.now, after));
        Action::None
    }

    pub fn activate(&mut self, id: Id) -> Action {
        match id {
            Id::Minimize => Action::Minimize,
            Id::Close => match self.st.step {
                Step::Welcome | Step::Options => self.close_with(Action::Exit(crate::install::EXIT_CANCELLED)),
                Step::Done => self.close_with(Action::Exit(0)),
                Step::Error => {
                    let code = self.st.failure.as_ref().map(|f| f.code).unwrap_or(2);
                    self.close_with(Action::Exit(code))
                }
                Step::Installing | Step::Update => self.close_with(Action::Hide),
            },
            Id::Install => {
                self.begin_install();
                self.go(Step::Installing);
                Action::StartInstall
            }
            Id::Retry => {
                self.begin_install();
                self.go(if self.st.update_mode { Step::Update } else { Step::Installing });
                Action::StartInstall
            }
            Id::Options => {
                self.go(Step::Options);
                Action::None
            }
            Id::Back => {
                self.go(Step::Welcome);
                Action::None
            }
            Id::Autostart => {
                self.st.choices.autostart = !self.st.choices.autostart;
                Action::None
            }
            Id::Desktop => {
                self.st.choices.desktop = !self.st.choices.desktop;
                Action::None
            }
            Id::Change => Action::ChooseFolder,
            Id::Launch => {
                self.close_with(Action::Exit(0));
                Action::Launch
            }
            Id::Finish => self.close_with(Action::Exit(0)),
            Id::OpenLog => Action::OpenLog,
            Id::Copy => {
                self.st.copied_at = Some(self.now);
                Action::CopyDetails
            }
        }
    }

    /// Render tests: freeze the install view at a progress value and stage.
    #[cfg(test)]
    pub fn force_progress(&mut self, p: f32, stage: Stage, failed: Option<Failure>) {
        self.st.target = p;
        self.st.display.value = p;
        self.st.stage = stage;
        if let Some(f) = failed {
            self.st.failure = Some(f);
        }
    }

    #[cfg(test)]
    pub fn force_update_finish(&mut self) {
        self.st.target = 1.0;
        self.st.display.value = 1.0;
        self.st.finished_at = Some(self.now);
    }

    pub fn set_dir_display(&mut self, d: String) {
        self.st.dir_display = d;
    }

    /// The text behind the copy button.
    pub fn details(&self, extra: &str) -> String {
        let f = self.st.failure.as_ref();
        let d = f.map(|f| f.diagnosis.clone()).unwrap_or(Diagnosis { headline: String::new(), subject: String::new(), hint: String::new() });
        format!(
            "Spechy Setup {}\r\nMode: {}\r\nExit code: {}\r\nProblem: {} {}\r\nHint: {}\r\n{}",
            self.st.version,
            if self.st.update_mode { "update" } else { "install" },
            f.map(|f| f.code).unwrap_or(0),
            d.headline,
            d.subject,
            d.hint,
            extra
        )
    }

    // ---------------------------------------------------------------- drawing

    /// Draws the whole window (W x H DIP at `scale`) into `c`.
    pub fn render(&mut self, c: &mut Canvas, scale: f32) {
        let ww = (W * scale).round() as i32;
        let wh = (H * scale).round() as i32;
        // Settled steps without glass keep their content in a layer; then only the field cells
        // that changed are repainted, like the canvas version of the field does.
        let cacheable = !self.animating() && matches!(self.st.step, Step::Welcome | Step::Done) && self.closing.is_none();
        let key = (self.st.step, scale.to_bits(), self.hover_id);
        if cacheable && self.layer_key == Some(key) && c.w == ww && c.h == wh {
            self.render_cells(c, scale);
            return;
        }
        c.resize(ww, wh);
        c.reset_clip();
        c.fill(color::BG);
        self.levels = self.field.draw(c, scale, 0, 0, W, H);
        if cacheable {
            let mut layer = std::mem::replace(&mut self.layer, Canvas::new(0, 0));
            layer.resize(ww, wh);
            layer.px.fill(0);
            self.draw_content(&mut layer, scale);
            c.over(&layer, 0, 0, ww, wh);
            self.layer = layer;
            self.layer_key = Some(key);
        } else {
            self.draw_content(c, scale);
            self.layer_key = None;
        }
        c.cut_rrect(0.0, 0.0, ww as f32, wh as f32, RADIUS * scale);
        self.dirty = true;
    }

    /// Whether the last `render` changed any pixel (the host skips presenting otherwise).
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    fn render_cells(&mut self, c: &mut Canvas, scale: f32) {
        let now = self.field.levels(scale, W, H);
        let cw = super::field::cell_px(scale);
        let cols = ((W * scale) / cw as f32).ceil() as i32;
        let r = RADIUS * scale;
        for (i, (&new, old)) in now.iter().zip(self.levels.iter_mut()).enumerate() {
            if new == *old {
                continue;
            }
            *old = new;
            let (cx, cy) = (i as i32 % cols, i as i32 / cols);
            let (x0, y0) = (cx * cw, cy * cw);
            let (x1, y1) = ((x0 + cw).min(c.w), (y0 + cw).min(c.h));
            c.fill_rect(x0, y0, x1, y1, color::BG);
            self.field.draw_cell(c, scale, new, x0, y0);
            c.over(&self.layer, x0, y0, x1, y1);
            let (fw, fh) = (c.w as f32, c.h as f32);
            c.cut_rrect_in(x0, y0, x1, y1, 0.0, 0.0, fw, fh, r);
            self.dirty = true;
        }
    }

    fn draw_content(&mut self, c: &mut Canvas, scale: f32) {
        let hover = std::mem::take(&mut self.hover);
        let leaving_shown = self.shown_at_for_leaving();
        let mut p = Painter {
            c,
            text: &mut self.text,
            icons: &mut self.icons,
            s: scale,
            ox: 0.0,
            oy: 0.0,
            alpha: 1.0,
            dy: 0.0,
            hits: Vec::new(),
            record_hits: false,
            hover: &hover,
        };
        let now = self.now;
        let rm = self.st.reduced;
        if let Some((step, at)) = self.leaving {
            let t = k(now, at, 0.2);
            let e = bezier(EASE_IN, t);
            let section = 1.0 - e;
            let shown = leaving_shown;
            draw_step(&mut p, &self.st, step, &|_i| {
                if rm {
                    (section * (1.0 - e), 0.0)
                } else {
                    (section * (1.0 - e), -6.0 * e)
                }
            }, &|_| (section, 0.0, 1.0), now, shown);
        }
        if self.pending.is_none() {
            let shown = self.shown_at;
            p.record_hits = true;
            draw_step(
                &mut p,
                &self.st,
                self.st.step,
                &|i| {
                    if rm {
                        (bezier(EASE, k(now, shown, 0.24)), 0.0)
                    } else {
                        let e = bezier(EASE, k(now, shown + 0.06 + 0.055 * i as f64, 0.52));
                        (e, 10.0 * (1.0 - e))
                    }
                },
                &|_| {
                    if rm {
                        (bezier(EASE_OUT, k(now, shown, 0.3)), 0.0, 1.0)
                    } else {
                        let e = bezier(EASE, k(now, shown + 0.12, 0.9));
                        (e, 14.0 * (1.0 - e), 0.94 + 0.06 * e)
                    }
                },
                now,
                shown,
            );
        }
        p.set(1.0, 0.0);
        title_bar(&mut p);
        self.hits = std::mem::take(&mut p.hits);
        self.hover = hover;
    }

    fn shown_at_for_leaving(&self) -> f64 {
        self.shown_at - 10.0
    }
}

// `later` lives outside the struct literal above to keep `new` readable.
impl App {
    fn go_later(&mut self, step: Step, delay: f64) {
        self.later = Some((self.now + if self.st.reduced { delay.min(0.4) } else { delay }, step));
    }
}

fn dot_now(d: &Dot, now: f64, rm: bool) -> DotState {
    let t = if d.since < 0.0 { 1.0 } else { k(now, d.since, if rm { 0.12 } else { 0.26 }) };
    let e = bezier(EASE, t);
    let eo = bezier(EASE_OUT, t);
    DotState {
        size: d.from.size + (d.to.size - d.from.size) * e,
        alpha: d.from.alpha + (d.to.alpha - d.from.alpha) * eo,
        color: mix(d.from.color, d.to.color, eo),
    }
}

type Rise<'a> = &'a dyn Fn(usize) -> (f32, f32);
/// Hero icon: (opacity, offset, scale).
type Hero<'a> = &'a dyn Fn(()) -> (f32, f32, f32);

const PX: f32 = 36.0;
const TOP: f32 = 58.0;
const KICK_LINE: f32 = 11.5;
const H1_LINE: f32 = 46.0 * 0.94;
const LEAD_LINE: f32 = 22.475;
const RIGHT: f32 = W - 36.0;

fn kicker(p: &mut Painter, items: &[(&str, Rgb)]) {
    p.row(style::KICKER, PX, TOP, KICK_LINE, 8.0, items);
}

fn h1(p: &mut Painter, top: f32, a: &str, b: &str) {
    p.text(style::H1, color::TEXT, PX, top, H1_LINE, a);
    p.text(style::H1, color::TEXT_2, PX, top + H1_LINE, H1_LINE, b);
}

fn foot(p: &mut Painter, items: &[&str]) {
    let mut row: Vec<(&str, Rgb)> = Vec::new();
    for (i, it) in items.iter().enumerate() {
        if i > 0 {
            row.push(("\u{00b7}", color::TEXT_3));
        }
        row.push((it, color::TEXT_3));
    }
    p.row(style::FOOT, PX, 400.0 - 28.0 - 11.0, 11.0, 8.0, &row);
}

fn title_bar(p: &mut Painter) {
    p.app_icon(14.0, 11.0, 18.0, false);
    let top = (40.0 - 18.75) / 2.0;
    p.text(style::TITLE, color::TEXT_2, 41.0, top, 18.75, "Spechy Setup");
    for (id, x, icon, size) in [(Id::Minimize, W - 6.0 - 34.0 - 4.0 - 34.0, icons::MINUS, 15.0), (Id::Close, W - 6.0 - 34.0, icons::X, 16.0)] {
        let hv = p.hover(id);
        let (bg, a, fg) = if id == Id::Close {
            (color::REC, hv, mix(color::TEXT_2, color::WHITE, hv))
        } else {
            (color::TEXT, 0.09 * hv, mix(color::TEXT_2, color::TEXT, hv))
        };
        p.rrect(x, 6.0, 34.0, 28.0, 7.0, bg, a);
        p.icon(icon, x + (34.0 - size) / 2.0, 6.0 + (28.0 - size) / 2.0, size, fg, 1.0);
        let rec = p.record_hits;
        p.record_hits = true;
        p.hit(id, x, 6.0, 34.0, 28.0);
        p.record_hits = rec;
    }
}

fn draw_step(p: &mut Painter, st: &State, step: Step, rise: Rise, hero: Hero, now: f64, _shown: f64) {
    match step {
        Step::Welcome => welcome(p, st, rise, hero),
        Step::Options => options(p, st, rise),
        Step::Installing => installing(p, st, rise, now, false),
        Step::Update => installing(p, st, rise, now, true),
        Step::Done => done(p, st, rise),
        Step::Error => error(p, st, rise, now),
    }
}

fn welcome(p: &mut Painter, st: &State, rise: Rise, hero: Hero) {
    let (a, dy) = rise(0);
    p.set(a, dy);
    kicker(p, &[("SETUP", color::TEXT_2), ("\u{00b7}", color::TEXT_3), (&st.version, color::ACCENT)]);
    let (a, dy) = rise(1);
    p.set(a, dy);
    let h1_top = TOP + KICK_LINE + 18.0;
    h1(p, h1_top, "Just speak.", "Spechy writes.");
    let (a, dy) = rise(2);
    p.set(a, dy);
    let lead_top = h1_top + 2.0 * H1_LINE + 18.0;
    p.lead(PX, lead_top, 377.0, color::TEXT_2, &[Span::T("Dictation for every app on this PC."), Span::Br, Span::T("Hold "), Span::K("Ctrl"), Span::T(" "), Span::K("Win"), Span::T(", talk, release.")]);
    let (a, dy) = rise(3);
    p.set(a, dy);
    let by = lead_top + 2.0 * LEAD_LINE + 24.0;
    let w = p.button(Id::Install, Kind::Ink, PX, by, 44.0, "Install", None, false);
    p.button(Id::Options, Kind::Ghost, PX + w + 10.0, by, 44.0, "Options", Some(icons::SLIDERS_HORIZONTAL), false);
    let (a, dy) = rise(4);
    p.set(a, dy);
    let size = format!("{} MB", st.size_mb);
    foot(p, &["FOR THIS USER", "NO ADMIN RIGHTS", &size]);
    let (a, dy, sc) = hero(());
    p.set(a, dy);
    let size = 92.0 * sc;
    let off = (92.0 - size) / 2.0;
    p.app_icon(600.0 - 62.0 - 92.0 + off, 40.0 + 74.0 + off, size, true);
}

fn options(p: &mut Painter, st: &State, rise: Rise) {
    let (a, dy) = rise(0);
    p.set(a, dy);
    kicker(p, &[("OPTIONS", color::TEXT_2)]);
    let (a, dy) = rise(1);
    p.set(a, dy);
    let h2_top = TOP + KICK_LINE + 14.0;
    p.text(style::H2, color::TEXT, PX, h2_top, 28.0, "Set it up your way.");
    let (a, dy) = rise(2);
    p.set(a, dy);
    let top = h2_top + 28.0 + 18.0;
    let rows = [61.75f32, 46.0, 59.8];
    let card_h = 4.0 + rows.iter().sum::<f32>() + 4.0 * 2.0 + 4.0;
    let card_w = RIGHT - PX;
    // glass: blur what is behind, then the tinted surface
    {
        let s = p.s;
        let (x0, y0) = (p.px(PX), p.py(top));
        let (w, h) = (card_w * s, card_h * s);
        let r = 14.0 * s;
        let alpha = p.alpha;
        p.c.blur_region(x0.floor() as i32, y0.floor() as i32, (x0 + w).ceil() as i32, (y0 + h).ceil() as i32, 10.0 * s, (color::GLASS, 0.72), |x, y| {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let inside = fx > x0 + r && fx < x0 + w - r || fy > y0 + r && fy < y0 + h - r;
            if inside {
                return alpha;
            }
            let cx = fx.clamp(x0 + r, x0 + w - r);
            let cy = fy.clamp(y0 + r, y0 + h - r);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt() - r;
            (0.5 - d).clamp(0.0, 1.0) * alpha
        });
    }
    p.ring(PX, top, card_w, card_h, 14.0, color::TEXT, 0.08);
    let rx = PX + 4.0;
    let rw = card_w - 8.0;
    let mut y = top + 4.0;
    let ids = [Id::Autostart, Id::Desktop, Id::Change];
    for (i, h) in rows.iter().enumerate() {
        let hv = p.hover(ids[i]);
        p.rrect(rx, y, rw, *h, 10.0, color::TEXT, 0.04 * hv);
        let icon = [icons::POWER, icons::MONITOR, icons::FOLDER][i];
        p.icon(icon, rx + 14.0, y + (h - 17.0) / 2.0, 17.0, color::TEXT_2, 1.0);
        let tx = rx + 14.0 + 17.0 + 14.0;
        match i {
            0 => {
                let t = y + (h - 39.75) / 2.0;
                p.text(style::T1, color::TEXT, tx, t, 21.0, "Start with Windows");
                p.text(style::T2, color::TEXT_3, tx, t + 21.0, 18.75, "Waits quietly in the tray, ready for Ctrl + Win.");
                p.toggle(Id::Autostart, rx + rw - 14.0 - 40.0, y + (h - 24.0) / 2.0, st.toggle_anim[0]);
            }
            1 => {
                p.text(style::T1, color::TEXT, tx, y + (h - 21.0) / 2.0, 21.0, "Desktop shortcut");
                p.toggle(Id::Desktop, rx + rw - 14.0 - 40.0, y + (h - 24.0) / 2.0, st.toggle_anim[1]);
            }
            _ => {
                let t = y + (h - 37.8) / 2.0;
                p.text(style::T1, color::TEXT, tx, t, 21.0, "Location");
                let bw = p.button_width(Kind::Plain, "Change", false);
                let max = rx + rw - 14.0 - bw - 14.0 - tx;
                let shown = ellipsize_middle(p.text, style::PATH, &st.dir_display, max);
                p.text(style::PATH, color::TEXT_2, tx, t + 21.0, 16.8, &shown);
                p.button(Id::Change, Kind::Plain, rx + rw - 14.0 - bw, y + (h - 32.0) / 2.0, 32.0, "Change", None, false);
            }
        }
        // the whole row is clickable, like the switch in it
        p.hit(ids[i], rx, y, rw, *h);
        y += h + 4.0;
    }
    let (a, dy) = rise(3);
    p.set(a, dy);
    let bw_install = p.button_width(Kind::Ink, "Install", false);
    let bw_back = p.button_width(Kind::Ghost, "Back", false);
    let by = 372.0 - 44.0;
    p.button(Id::Install, Kind::Ink, RIGHT - bw_install, by, 44.0, "Install", None, false);
    p.button(Id::Back, Kind::Ghost, RIGHT - bw_install - 10.0 - bw_back, by, 44.0, "Back", None, false);
}

fn installing(p: &mut Painter, st: &State, rise: Rise, now: f64, update: bool) {
    let (a, dy) = rise(0);
    p.set(a, dy);
    if update {
        kicker(p, &[("UPDATE", color::TEXT_2), ("\u{00b7}", color::TEXT_3), ("STARTED BY SPECHY", color::TEXT_2)]);
    } else {
        kicker(p, &[("INSTALLING", color::TEXT_2), ("\u{00b7}", color::TEXT_3), (&st.version, color::ACCENT)]);
    }
    let (a, dy) = rise(1);
    p.set(a, dy);
    let head_top = TOP + KICK_LINE + if update { 18.0 } else { 10.0 };
    let status_top;
    if update {
        let ver = format!("{}.", st.version);
        let (mut ha, mut hdy, mut texts) = (1.0, 0.0, ("Updating to", ver.as_str()));
        if let Some(t) = st.head_swap {
            let el = now - t;
            if el < 0.18 {
                ha = 1.0 - (el / 0.18) as f32;
            } else {
                texts = ("Restarting", "Spechy.");
                let e = bezier(EASE, k(now, t + 0.18, 0.42));
                ha = e;
                hdy = if st.reduced { 0.0 } else { 8.0 * (1.0 - e) };
            }
        }
        p.set(a * ha, dy + hdy);
        h1(p, head_top, texts.0, texts.1);
        status_top = head_top + 2.0 * H1_LINE + 18.0;
    } else {
        let pct = format!("{}", (st.display.value * 100.0).round() as i32);
        let w = p.text(style::BIG, color::TEXT, PX, head_top, 82.8, &pct);
        let baseline = head_top + p.text.baseline_in(style::BIG, 82.8);
        p.text_at(style::PCT, color::TEXT_2, PX + w + 4.0, baseline, "%");
        status_top = head_top + 82.8 + 18.0;
    }
    let (a, dy) = rise(2);
    // status label: the old one rises out, the new one rises in
    if let Some((old, t)) = &st.status_prev {
        let el = now - t;
        if el < 0.38 {
            let o = 1.0 - bezier(EASE_OUT, k(now, *t, 0.26));
            let m = if st.reduced { 0.0 } else { -6.0 * bezier(EASE, k(now, *t, 0.36)) };
            p.set(a * o, dy + m);
            p.text(style::STATUS, color::TEXT_2, PX, status_top, 14.0, &old.to_uppercase());
        }
    }
    {
        let (cur, t) = &st.status;
        let o = bezier(EASE_OUT, k(now, *t, 0.26));
        let m = if st.reduced { 0.0 } else { 6.0 * (1.0 - bezier(EASE, k(now, *t, 0.36))) };
        p.set(a * o, dy + m);
        p.text(style::STATUS, color::TEXT_2, PX, status_top, 14.0, &cur.to_uppercase());
    }
    let (a, dy) = rise(3);
    p.set(a, dy);
    let bar_top = status_top + 14.0 + 16.0;
    let col = (RIGHT - PX) / DOTS as f32;
    for (i, d) in st.dots.iter().enumerate() {
        let ds = dot_now(d, now, st.reduced);
        let cx = p.px(PX + col * (i as f32 + 0.5));
        let cy = p.py(bar_top + 7.0);
        p.c.circle(cx, cy, ds.size / 2.0 * p.s, ds.color, ds.alpha * p.alpha);
    }
    let (a, dy) = rise(4);
    p.set(a, dy);
    let note = if update { "Settings, history and dictionary stay as they are. Spechy restarts by itself." } else { "Takes a few seconds. You can keep working." };
    p.text(style::NOTE, color::TEXT_3, PX, bar_top + 14.0 + 14.0, 18.75, note);
}

fn done(p: &mut Painter, st: &State, rise: Rise) {
    let (a, dy) = rise(0);
    p.set(a, dy);
    kicker(p, &[("INSTALLED", color::TEXT_2), ("\u{00b7}", color::TEXT_3), (&st.version, color::ACCENT)]);
    let (a, dy) = rise(1);
    p.set(a, dy);
    let h1_top = TOP + KICK_LINE + 18.0;
    h1(p, h1_top, "Spechy is", "ready.");
    let (a, dy) = rise(2);
    p.set(a, dy);
    let lead_top = h1_top + 2.0 * H1_LINE + 18.0;
    let lines = p.lead(PX, lead_top, 377.0, color::TEXT_2, &[Span::T("Hold "), Span::K("Ctrl"), Span::T(" "), Span::K("Win"), Span::T(" anywhere, speak, release. The text lands where your cursor is.")]);
    let (a, dy) = rise(3);
    p.set(a, dy);
    let by = lead_top + lines as f32 * LEAD_LINE + 24.0;
    let w = p.button(Id::Launch, Kind::Ink, PX, by, 44.0, "Launch Spechy", Some(icons::ARROW_RIGHT), true);
    p.button(Id::Finish, Kind::Ghost, PX + w + 10.0, by, 44.0, "Close", None, false);
    let (a, dy) = rise(4);
    p.set(a, dy);
    let mut items = Vec::new();
    if st.choices.autostart {
        items.push("STARTS WITH WINDOWS");
    }
    if st.choices.desktop {
        items.push("DESKTOP SHORTCUT");
    }
    if items.is_empty() {
        items.push("IN THE START MENU");
    }
    foot(p, &items);
}

fn error(p: &mut Painter, st: &State, rise: Rise, now: f64) {
    let f = st.failure.clone().unwrap_or(Failure {
        code: 2,
        diagnosis: Diagnosis { headline: "Installer stopped".into(), subject: String::new(), hint: String::new() },
    });
    let (a, dy) = rise(0);
    p.set(a, dy);
    let code = format!("EXIT CODE {}", f.code);
    kicker(p, &[("SETUP STOPPED", color::DANGER), ("\u{00b7}", color::TEXT_3), (&code, color::DANGER)]);
    let (a, dy) = rise(1);
    p.set(a, dy);
    let h1_top = TOP + KICK_LINE + 18.0;
    h1(p, h1_top, "Setup could", "not finish.");
    let (a, dy) = rise(2);
    p.set(a, dy);
    let lead_top = h1_top + 2.0 * H1_LINE + 18.0;
    let lines = p.lead(PX, lead_top, 377.0, color::TEXT_2, &[Span::T("Your settings and history are untouched. You can try again right away.")]);
    let (a, dy) = rise(3);
    p.set(a, dy);
    let box_top = lead_top + lines as f32 * LEAD_LINE + 18.0;
    let box_w = RIGHT - PX;
    let box_h = 12.0 + 2.0 * 18.4 + 12.0;
    {
        let s = p.s;
        let (x0, y0) = (p.px(PX), p.py(box_top));
        let (w, h) = (box_w * s, box_h * s);
        let alpha = p.alpha;
        let r = 12.0 * s;
        p.c.blur_region(x0.floor() as i32, y0.floor() as i32, (x0 + w).ceil() as i32, (y0 + h).ceil() as i32, 10.0 * s, (color::GLASS, 0.75), |x, y| {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            if fx > x0 + r && fx < x0 + w - r || fy > y0 + r && fy < y0 + h - r {
                return alpha;
            }
            let cx = fx.clamp(x0 + r, x0 + w - r);
            let cy = fy.clamp(y0 + r, y0 + h - r);
            let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt() - r;
            (0.5 - d).clamp(0.0, 1.0) * alpha
        });
    }
    p.ring(PX, box_top, box_w, box_h, 12.0, color::DANGER, 0.22);
    p.icon(icons::TRIANGLE_ALERT, PX + 14.0, box_top + 12.0 + 1.0, 16.0, color::DANGER, 1.0);
    let tx = PX + 14.0 + 16.0 + 12.0;
    let copy_x = RIGHT - 12.0 - 30.0;
    let max = copy_x - 12.0 - tx;
    let base1 = box_top + 12.0 + p.text.baseline_in(style::ERR, 18.4);
    let bw = p.text_at(style::ERR_B, color::TEXT, tx, base1, &f.diagnosis.headline);
    let space = p.width(style::ERR, " ");
    let subject = ellipsize_middle(p.text, style::ERR, &f.diagnosis.subject, max - bw - space);
    p.text_at(style::ERR, color::TEXT_2, tx + bw + space, base1, &subject);
    let hint = ellipsize_middle(p.text, style::ERR, &f.diagnosis.hint, max);
    p.text_at(style::ERR, color::TEXT_2, tx, base1 + 18.4, &hint);
    let hv = p.hover(Id::Copy);
    p.rrect(copy_x, box_top + 12.0, 30.0, 26.0, 7.0, color::TEXT, 0.09 * hv);
    let copied = st.copied_at.is_some_and(|t| now - t < 1.4);
    let icon = if copied { icons::CHECK } else { icons::COPY };
    p.icon(icon, copy_x + 7.5, box_top + 12.0 + 5.5, 15.0, mix(color::TEXT_2, color::TEXT, hv), 1.0);
    p.hit(Id::Copy, copy_x, box_top + 12.0, 30.0, 26.0);
    let (a, dy) = rise(4);
    p.set(a, dy);
    let by = box_top + box_h + 24.0;
    let w = p.button(Id::Retry, Kind::Ink, PX, by, 44.0, "Try again", Some(icons::ROTATE_CCW), false);
    p.button(Id::OpenLog, Kind::Ghost, PX + w + 10.0, by, 44.0, "Open log", Some(icons::FILE_TEXT), false);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(step: Step) -> App {
        App::new(step, "0.1.19", false, Choices { autostart: true, desktop: true }, "%LOCALAPPDATA%\\Spechy".into(), 9)
    }

    fn settle(a: &mut App, from: f64, secs: f64) {
        let mut t = from;
        while t < from + secs {
            t += 1.0 / 60.0;
            a.tick(t);
            let mut c = Canvas::new(1, 1);
            a.render(&mut c, 1.0);
        }
    }

    #[test]
    fn bezier_matches_css_endpoints() {
        assert_eq!(bezier(EASE, 0.0), 0.0);
        assert_eq!(bezier(EASE, 1.0), 1.0);
        assert!(bezier(EASE, 0.3) > 0.7, "the app's ease starts fast");
    }

    #[test]
    fn enter_installs_from_welcome_and_options() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 1.5);
        assert_eq!(a.key_enter(), Action::StartInstall);
        settle(&mut a, 1.5, 0.5);
        assert_eq!(a.st.step, Step::Installing);
    }

    #[test]
    fn escape_on_welcome_cancels_with_nsis_code_one() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 1.0);
        a.key_escape();
        settle(&mut a, 1.0, 1.0);
        assert_eq!(a.exit_code, Some(1));
    }

    #[test]
    fn success_reaches_100_and_moves_on_to_done() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 1.0);
        a.activate(Id::Install);
        settle(&mut a, 1.0, 0.5);
        a.on_progress(0.5, Stage::Copying);
        settle(&mut a, 1.5, 1.0);
        assert!(a.st.display.value > 0.3 && a.st.display.value <= 0.5);
        a.on_done();
        settle(&mut a, 2.5, 3.0);
        assert_eq!(a.st.step, Step::Done);
        assert_eq!(a.st.display.value, 1.0);
    }

    #[test]
    fn failure_turns_the_bar_red_and_shows_the_error() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 1.0);
        a.activate(Id::Install);
        settle(&mut a, 1.0, 0.5);
        a.on_progress(0.4, Stage::Copying);
        settle(&mut a, 1.5, 0.6);
        let before = a.st.display.value;
        a.on_failed(Failure { code: 2, diagnosis: Diagnosis { headline: "Access denied".into(), subject: "x".into(), hint: "y".into() } });
        settle(&mut a, 2.1, 0.3);
        assert!(a.st.display.value <= before + 0.05, "progress stops on failure");
        settle(&mut a, 2.4, 1.0);
        assert_eq!(a.st.step, Step::Error);
        a.key_escape();
        settle(&mut a, 3.4, 1.0);
        assert_eq!(a.exit_code, Some(2));
    }

    #[test]
    fn update_ends_by_itself_with_restarting_spechy() {
        let mut a = App::new(Step::Update, "0.1.19", false, Choices { autostart: true, desktop: true }, String::new(), 9);
        settle(&mut a, 0.0, 0.5);
        a.on_done();
        settle(&mut a, 0.5, 4.0);
        assert!(a.update_done_at.is_some());
        assert_eq!(a.exit_code, Some(0));
    }

    #[test]
    fn closing_while_installing_hides_and_exits_after_the_worker() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 1.0);
        a.activate(Id::Install);
        settle(&mut a, 1.0, 0.5);
        a.key_escape();
        settle(&mut a, 1.5, 1.0);
        assert!(a.hidden);
        assert_eq!(a.exit_code, None);
        a.on_done();
        settle(&mut a, 2.5, 3.0);
        assert_eq!(a.exit_code, Some(0));
    }

    #[test]
    fn an_idle_welcome_only_needs_field_frames() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 2.0);
        assert!(!a.animating(), "idle window must drop to the 30 fps field cadence");
        a.mouse_move(Some((60.0, 280.0)));
        settle(&mut a, 2.0, 0.5);
        assert!(!a.animating(), "a settled hover is not an animation");
    }

    #[test]
    fn repainting_changed_cells_equals_a_full_frame() {
        let mut a = app(Step::Welcome);
        settle(&mut a, 0.0, 2.0);
        let mut c = Canvas::new(1, 1);
        a.render(&mut c, 1.5);
        a.render(&mut c, 1.5);
        assert!(a.layer_key.is_some(), "a settled welcome uses the cached layer");
        for i in 1..20 {
            a.tick(2.0 + i as f64 / 30.0);
            a.render(&mut c, 1.5);
        }
        a.layer_key = None;
        let mut full = Canvas::new(1, 1);
        a.render(&mut full, 1.5);
        let worst = c.px.iter().zip(&full.px).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
        assert!(worst <= 1, "cell repaint differs from a full frame by {worst}");
    }

    #[test]
    fn toggles_flip_the_choices() {
        let mut a = app(Step::Options);
        settle(&mut a, 0.0, 1.5);
        a.activate(Id::Autostart);
        a.activate(Id::Desktop);
        assert_eq!(a.st.choices, Choices { autostart: false, desktop: false });
    }
}
