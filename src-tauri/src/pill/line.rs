//! Line style: a short, quiet trace like an oscilloscope on an ink surface with
//! softly rounded corners. Silence is a flat hairline with air at both ends; the
//! voice moves it, the newest level in the middle. Into a word the trace
//! flattens and pulls together into the middle, and right there the word opens
//! from the inside out (`pill/words.rs`, `Motion::Open`). Writing shows a small
//! running wave after the word.

use super::*;

/// Half the trace in design units: collapsed and recording.
const IDLE_HALF: f32 = 30.0;
const REC_HALF: f32 = 62.0;
/// Room left and right of the meter for the shared sizing.
const SIDE: f32 = 13.0;
/// Corner radius at the height of the recording pill (scaled with the height).
const RADIUS: f32 = 16.0;
/// The surface is a little more solid than Halftone's, the hairline quieter.
const SURFACE_ALPHA: f32 = 0.9;
const HAIRLINE: f32 = 0.08;
/// The small wave after "Writing": width, period and amplitude, design units.
const WAVE_WIDTH: f32 = 16.0;
const WAVE_PERIOD: f32 = 8.0;
const WAVE_AMPLITUDE: f32 = 1.5;

pub(super) struct LineRenderer;

impl Renderer for LineRenderer {
    fn palette(&self) -> Palette {
        HALFTONE_PALETTE
    }

    fn margin(&self, _s: f32) -> i32 {
        MARGIN as i32
    }

    fn row_ends(&self, _m: &Metrics, _look: Look) -> (f32, f32) {
        (SIDE, SIDE)
    }

    fn whole_pill(&self) -> bool {
        true
    }

    fn word_motion(&self) -> words::Motion {
        words::Motion::Open
    }

    fn writing_width(&self) -> f32 {
        WAVE_WIDTH
    }

    fn draw_writing(&self, canvas: &mut Canvas, model: &Model, m: &Metrics, x: f32, cy: f32, alpha: f32) {
        if alpha <= 0.005 {
            return;
        }
        let k = m.tk * m.s;
        // Runs left by one period every 0.8 s.
        let offset = if model.reduced { 0.0 } else { (model.clock / 0.8).rem_euclid(1.0) * WAVE_PERIOD };
        let points: Vec<(f32, f32)> = (0..=64)
            .map(|i| {
                let u = i as f32 * WAVE_WIDTH / 64.0;
                let y = -WAVE_AMPLITUDE * (std::f32::consts::TAU * (u + offset) / WAVE_PERIOD).sin();
                (x + u * k, cy + y * k)
            })
            .collect();
        canvas.polyline(&points, (1.25 * k).max(1.0), m.pal.fg, 0.8 * alpha);
    }

    fn radius(&self, model: &Model, _capsule: f32) -> f32 {
        // Rounded corners, not round ends: 8 collapsed, 11 around a word, 16 recording.
        let row = model.row_h.v.min(PILL_HEIGHT) * RADIUS / PILL_HEIGHT;
        let panel = model.lines.v.clamp(0.0, 1.0);
        lerp(row, RADIUS, panel)
    }

    fn draw_body(&self, canvas: &mut Canvas, _model: &Model, g: &Geo, m: &Metrics) {
        canvas.rounded_rect(g.x, g.y, g.w, g.h, g.r, INK, SURFACE_ALPHA);
        let hair = m.hair;
        canvas.rounded_rect_stroke(
            g.x + hair / 2.0,
            g.y + hair / 2.0,
            g.w - hair,
            g.h - hair,
            (g.r - hair / 2.0).max(0.0),
            hair,
            CREAM,
            HAIRLINE,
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
        draw_trace(canvas, model, m, g);
        words::draw(canvas, model, m, raster, g);
        words::hit_areas(model, g)
    }
}

/// Ease in and out (cubic), like the mockup's `cubic-bezier(0.65, 0, 0.35, 1)`.
fn ease_in_out(k: f32) -> f32 {
    let k = k.clamp(0.0, 1.0);
    if k < 0.5 {
        4.0 * k * k * k
    } else {
        1.0 - (-2.0 * k + 2.0).powi(3) / 2.0
    }
}

/// The trace. Into a word (`fold`) it flattens, pulls into the middle and fades.
fn draw_trace(canvas: &mut Canvas, model: &Model, m: &Metrics, g: &Geo) {
    let s = m.s;
    let fold = model.fold.v;
    let reduced = model.reduced;
    let rec_geometry = ((model.w.v - IDLE_WIDTH) / (PILL_WIDTH - IDLE_WIDTH)).clamp(0.0, 1.0);
    let half = lerp(IDLE_HALF, REC_HALF, rec_geometry);
    let pull = if reduced { 1.0 } else { 1.0 - ease_in_out(fold * 1.15) };
    let span = half * pull;
    let amp = 1.0 - (fold * 1.6).min(1.0);
    let fade = if reduced { 1.0 - fold } else { 1.0 - smooth((fold - 0.7) / 0.3) };
    let rec_w = model.rec.v;
    // The last 0.4 s of voice: a quiet line brightens while someone speaks.
    let recent = (0..12)
        .map(|i| model.hist[(model.head + HISTORY - i) % HISTORY])
        .fold(0.0, f32::max)
        * rec_w;
    let alpha = lerp(0.45, 1.0, smooth(recent / 0.25)) * fade;
    if alpha < 0.004 || span * s < 0.6 {
        return;
    }
    let t = if reduced { 1.3 } else { model.clock };
    let mid = g.x + g.w / 2.0;
    let fine = s < 2.5;
    let base = if fine { pixel_center(g.cy) } else { g.cy };
    let level = |dx: f32| -> f32 {
        let kn = (dx / half).min(1.0);
        let back = if reduced { 0 } else { ((dx / PITCH).round() as usize).min(HISTORY - 1) };
        let flicker = if reduced {
            1.0
        } else {
            0.78 + 0.34 * noise((t % 1000.0) * 5.3 + (dx / 6.0).round() * 1.91)
        };
        model.hist[(model.head + HISTORY * 4 - back) % HISTORY] * (1.0 - 0.5 * kn * kn) * flicker * rec_w
    };
    let step = 1.5;
    let count = ((2.0 * span) / step).ceil().max(1.0) as usize;
    let points: Vec<(f32, f32)> = (0..=count)
        .map(|i| {
            let u = i as f32 / count as f32;
            let x = -span + 2.0 * span * u;
            let taper = (std::f32::consts::PI * u).sin().max(0.0).powf(0.6);
            // The mockup's canvas coordinates, so the wave has the same shape.
            let cx = x + 240.0;
            let osc = (cx * 0.42 + t * 11.0).sin() * 0.6 + (cx * 0.17 - t * 6.0).sin() * 0.4;
            let y = osc * level(x.abs()) * 15.0 * amp * taper;
            (mid + x * s, base + y * s)
        })
        .collect();
    let color = mix(CREAM, model.acc_color, model.acc.v);
    canvas.polyline(&points, (1.1 * s).max(1.0), color, alpha);
}
