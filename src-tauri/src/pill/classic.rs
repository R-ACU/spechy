//! Classic style: the pill of Spechy 0.1.18 and before, back as a choice in
//! Settings > Pill. A dark translucent glass capsule (lighter at the top) with a
//! rim highlight at the top left and a soft shadow below; left a grey round
//! cancel button with a white X, right a white round done button with a black
//! check, ten small dots between them that swell with the voice and run as a
//! wave while writing. Errors tint the glass red.
//!
//! Everything else is shared with the other styles (`Model`): live transcript,
//! the tag for command, prompt forge, writing and retry, the done badge and the
//! hints are the same parts, drawn here in white.

use super::*;

const SIDE_PADDING: f32 = 11.0;
const BUTTON_RADIUS: f32 = 15.0;
const DOT_RADIUS: f32 = 1.75;
const DOT_RADIUS_MAX: f32 = 3.5;
const DOT_SPACING: f32 = 7.5;
const DOTS: usize = 10;
/// Collapsed look: dots from this far in on both ends.
const IDLE_END: f32 = 12.0;
/// The buttons take this much of each end (padding, button, a little air).
const ROW_END: f32 = SIDE_PADDING + 2.0 * BUTTON_RADIUS + 6.0;
/// An error has no done button: its tag sits at the right end.
const ERROR_END: f32 = 13.0;
/// The live transcript widens the pill up to this, then wraps.
const PANEL_MAX_WIDTH: f32 = 440.0;
/// Room around the shape for the soft outer shadow.
const SHADOW_MARGIN: f32 = 16.0;
const SHADOW_OFFSET_Y: f32 = 4.0;
const SHADOW_BLUR: f32 = 10.0;

/// Glass body: near black, slightly lighter at the top (gloss), alpha below.
const GLASS_TOP: [f32; 3] = [0.102, 0.102, 0.113];
const GLASS_BOTTOM: [f32; 3] = [0.063, 0.063, 0.071];
const GLASS_ALPHA: f32 = 0.80;
const GLASS_ERROR_TOP: [f32; 3] = [0.330, 0.150, 0.150];
const GLASS_ERROR_BOTTOM: [f32; 3] = [0.250, 0.100, 0.100];
/// Rim highlight, bright at the top left and faint at the bottom right.
const RIM_ALPHA_NEAR: f32 = 0.35;
const RIM_ALPHA_FAR: f32 = 0.08;
const RIM_THICKNESS: f32 = 1.5;
const CANCEL_CIRCLE: [f32; 3] = [0.290, 0.290, 0.290]; // #4a4a4a
const WHITE: [f32; 3] = [1.0, 1.0, 1.0];
const BLACK: [f32; 3] = [0.05, 0.05, 0.05];

pub(super) struct ClassicRenderer;

impl Renderer for ClassicRenderer {
    fn palette(&self) -> Palette {
        Palette {
            fg: WHITE,
            muted: [0.60, 0.60, 0.63],
            // Light enough to read on the red error glass.
            error: [1.0, 0.70, 0.66],
            line: 0.3,
        }
    }

    fn margin(&self, s: f32) -> i32 {
        (SHADOW_MARGIN * s).ceil() as i32
    }

    fn row_ends(&self, _m: &Metrics, look: Look) -> (f32, f32) {
        match look {
            Look::Rec | Look::Process => (ROW_END, ROW_END),
            Look::Error => (ROW_END, ERROR_END),
            Look::Idle | Look::Done => (IDLE_END, IDLE_END),
        }
    }

    fn live_max_width(&self) -> f32 {
        PANEL_MAX_WIDTH
    }

    fn body_key(&self, model: &Model) -> i32 {
        // The glass turns red with an error: redraw while it does.
        (model.err.v * 24.0).round() as i32
    }

    fn draw_body(&self, canvas: &mut Canvas, model: &Model, g: &Geo, m: &Metrics) {
        let s = m.s;
        soft_shadow(
            canvas,
            g.x,
            g.y + SHADOW_OFFSET_Y * s,
            g.w,
            g.h,
            g.r,
            SHADOW_BLUR * s,
            10,
            0.042,
        );
        let err = model.err.v;
        let top = mix(GLASS_TOP, GLASS_ERROR_TOP, err);
        let bottom = mix(GLASS_BOTTOM, GLASS_ERROR_BOTTOM, err);
        glass_body(canvas, g.x, g.y, g.w, g.h, g.r, top, bottom, GLASS_ALPHA);
        let rim = (RIM_THICKNESS * s).max(1.0);
        glass_rim(
            canvas,
            g.x + rim / 2.0,
            g.y + rim / 2.0,
            g.w - rim,
            g.h - rim,
            (g.r - rim / 2.0).max(0.0),
            rim,
        );
    }

    fn compose(
        &self,
        canvas: &mut Canvas,
        model: &Model,
        m: &Metrics,
        raster: &mut dyn TextRaster,
        g: &Geo,
        cap: f32,
    ) -> HitAreas {
        draw_text(canvas, model, m, raster, g, cap);
        draw_dots(canvas, model, m, g);
        let cancel = draw_buttons(canvas, model, m, g);
        draw_tag(canvas, model, m, raster, g, cap, lerp(ROW_END, ERROR_END, model.err.v));
        draw_done(canvas, model, m, raster, g, cap);
        let confirm = (model.look == Look::Rec && model.rec.v > 0.5).then_some((g.x, g.y, g.w, g.h));
        HitAreas { cancel, confirm }
    }
}

/// Left the cancel button (grey disc, white X), right the done button (white
/// disc, black check). Both fade in with the recording look; an error keeps
/// only the cancel button (dismiss). Returns the cancel hit circle.
fn draw_buttons(canvas: &mut Canvas, model: &Model, m: &Metrics, g: &Geo) -> Option<(f32, f32, f32)> {
    let s = m.s;
    let a = smooth(model.x_a.v);
    if a <= 0.01 {
        return None;
    }
    let grow = lerp(0.7, 1.0, a);
    let radius = BUTTON_RADIUS * s * grow;
    let cy = g.cy;
    let cancel_x = g.x + (SIDE_PADDING + BUTTON_RADIUS) * s;
    canvas.circle(cancel_x, cy, radius, CANCEL_CIRCLE, a);
    let arm = 5.0 * s * grow;
    let stroke = 2.0 * s;
    canvas.stroke(
        &[
            Seg::Line(cancel_x - arm, cy - arm, cancel_x + arm, cy + arm),
            Seg::Line(cancel_x - arm, cy + arm, cancel_x + arm, cy - arm),
        ],
        stroke,
        WHITE,
        0.95 * a,
    );

    let confirm_a = a * (1.0 - model.err.v);
    if confirm_a > 0.01 {
        let confirm_x = g.x + g.w - (SIDE_PADDING + BUTTON_RADIUS) * s;
        canvas.circle(confirm_x, cy, radius, WHITE, confirm_a);
        let k = s * grow;
        canvas.stroke(
            &[
                Seg::Line(confirm_x - 4.6 * k, cy + 0.3 * k, confirm_x - 1.4 * k, cy + 3.6 * k),
                Seg::Line(confirm_x - 1.4 * k, cy + 3.6 * k, confirm_x + 4.8 * k, cy - 3.6 * k),
            ],
            1.9 * s,
            BLACK,
            confirm_a,
        );
    }
    let clickable = a > 0.5 && matches!(model.look, Look::Rec | Look::Process | Look::Error);
    clickable.then_some((cancel_x, cy, (BUTTON_RADIUS + 2.0) * s))
}

/// Ten small dots between the buttons. Recording: each swells with the voice on
/// its own wave. Writing: a wave runs through them. Collapsed: a dim row across
/// the capsule. A tag on the right only narrows the row (fewer dots).
fn draw_dots(canvas: &mut Canvas, model: &Model, m: &Metrics, g: &Geo) {
    let s = m.s;
    let fade = (1.0 - model.done.v) * (1.0 - model.err.v);
    if fade <= 0.01 {
        return;
    }
    let xa = model.x_a.v;
    let left = g.x + lerp(IDLE_END, ROW_END, xa) * s;
    let right = g.x + g.w - (lerp(IDLE_END, ROW_END, xa) + model.tag_space.v) * s;
    let region = (right - left).max(0.0);
    let spacing = lerp(region / (DOTS - 1) as f32, DOT_SPACING * s, xa).max(1.0);
    let count = ((region / spacing + 1e-3).floor() as usize + 1).clamp(1, DOTS);
    let start = (left + right) / 2.0 - spacing * (count - 1) as f32 / 2.0;
    let time = model.clock;
    let (rec_w, process_w) = (model.rec.v, model.process.v);
    let color = mix(WHITE, model.acc_color, model.acc.v);
    let base = lerp(0.35, 0.5, xa);
    for index in 0..count {
        let i = index as f32;
        let (wave, phase) = if model.reduced {
            (0.75, 0.5)
        } else {
            (
                0.55 + 0.45 * (time * 7.0 + i * 0.85).sin(),
                (time * 5.0 - i * 0.55).sin().max(0.0),
            )
        };
        let amount = model.level * wave;
        let grow = rec_w * amount + process_w * 0.8 * phase;
        let radius = (DOT_RADIUS + (DOT_RADIUS_MAX - DOT_RADIUS) * grow) * s;
        let alpha = base * (1.0 - rec_w - process_w).max(0.0)
            + rec_w * (0.6 + 0.4 * amount)
            + process_w * (0.4 + 0.6 * phase);
        canvas.circle(start + spacing * i, g.cy, radius, color, alpha.min(1.0) * fade);
    }
}

/// Fills where `sdf` is negative; `shade` returns color and alpha per pixel.
fn fill_shaded<F, S>(canvas: &mut Canvas, bounds: (f32, f32, f32, f32), sdf: F, shade: S)
where
    F: Fn(f32, f32) -> f32,
    S: Fn(f32, f32) -> ([f32; 3], f32),
{
    let x0 = (bounds.0.floor() as i32 - 1).max(canvas.clip.0);
    let y0 = (bounds.1.floor() as i32 - 1).max(canvas.clip.1);
    let x1 = (bounds.2.ceil() as i32 + 1).min(canvas.clip.2 - 1);
    let y1 = (bounds.3.ceil() as i32 + 1).min(canvas.clip.3 - 1);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let coverage = (0.5 - sdf(px, py)).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let (color, alpha) = shade(px, py);
                canvas.blend(x, y, color, coverage * alpha);
            }
        }
    }
}

/// The translucent glass body with a vertical gloss gradient.
#[allow(clippy::too_many_arguments)]
fn glass_body(
    canvas: &mut Canvas,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    top: [f32; 3],
    bottom: [f32; 3],
    alpha: f32,
) {
    fill_shaded(
        canvas,
        (x, y, x + width, y + height),
        move |px, py| rounded_rect_distance(px, py, x, y, width, height, radius),
        move |_, py| (mix(top, bottom, ((py - y) / height).clamp(0.0, 1.0)), alpha),
    );
}

/// The rim highlight: light catching the glass edge, bright at the top left.
fn glass_rim(canvas: &mut Canvas, x: f32, y: f32, width: f32, height: f32, radius: f32, thickness: f32) {
    let half = thickness / 2.0;
    fill_shaded(
        canvas,
        (x - thickness, y - thickness, x + width + thickness, y + height + thickness),
        move |px, py| rounded_rect_distance(px, py, x, y, width, height, radius).abs() - half,
        move |px, py| {
            let t = (((px - x) / width + (py - y) / height) / 2.0).clamp(0.0, 1.0);
            // Eased so the top edge keeps its highlight a little longer.
            (WHITE, lerp(RIM_ALPHA_NEAR, RIM_ALPHA_FAR, t * t))
        },
    );
}

/// The soft outer shadow: the same as stacking `steps` grown rounded rectangles
/// at `layer_alpha`, with one distance evaluation per pixel.
#[allow(clippy::too_many_arguments)]
fn soft_shadow(
    canvas: &mut Canvas,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    blur: f32,
    steps: u32,
    layer_alpha: f32,
) {
    let x0 = ((x - blur).floor() as i32 - 1).max(canvas.clip.0);
    let y0 = ((y - blur).floor() as i32 - 1).max(canvas.clip.1);
    let x1 = ((x + width + blur).ceil() as i32 + 1).min(canvas.clip.2 - 1);
    let y1 = ((y + height + blur).ceil() as i32 + 1).min(canvas.clip.3 - 1);
    // Inside the shape every layer covers fully: one constant, no inner loop.
    let inside = 1.0 - (1.0 - layer_alpha).powi(steps as i32);
    for py in y0..=y1 {
        for px in x0..=x1 {
            let distance =
                rounded_rect_distance(px as f32 + 0.5, py as f32 + 0.5, x, y, width, height, radius);
            if distance > blur + 1.0 {
                continue;
            }
            if distance <= -0.5 {
                canvas.blend(px, py, [0.0, 0.0, 0.0], inside);
                continue;
            }
            let mut remaining = 1.0f32;
            for step in 1..=steps {
                let grow = blur * step as f32 / steps as f32;
                let coverage = (0.5 - (distance - grow)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    remaining *= 1.0 - layer_alpha * coverage;
                }
            }
            canvas.blend(px, py, [0.0, 0.0, 0.0], 1.0 - remaining);
        }
    }
}
