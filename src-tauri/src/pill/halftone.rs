//! Halftone style (the default): a translucent ink capsule with a cream hairline,
//! the body a halftone level meter in the look of the website. Columns of tiny
//! cream dots on an 8 px pitch over the whole width, 7 rows on a 4 px grid; a
//! row only exists once the level reaches it, so silence is one thin row. The
//! newest level sits in the middle and travels outward.
//!
//! No cancel glyph: Escape cancels, a click on the pill stops, a click on a
//! failed dictation retries. Words and hints take the whole pill
//! (`pill/words.rs`): the dots fold into the middle, outer columns first, the
//! pill closes around icon and word, the icon draws itself and the letters rise.

use super::*;

/// Room between the outermost meter column and the end of the pill.
const SIDE: f32 = 13.5;

pub(super) struct HalftoneRenderer;

impl Renderer for HalftoneRenderer {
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

    fn writing_width(&self) -> f32 {
        words::DOTS_WIDTH
    }

    fn draw_writing(&self, canvas: &mut Canvas, model: &Model, m: &Metrics, x: f32, cy: f32, alpha: f32) {
        words::draw_dots(canvas, model, m, x, cy, alpha);
    }

    fn draw_body(&self, canvas: &mut Canvas, _model: &Model, g: &Geo, m: &Metrics) {
        draw_body(canvas, g, m);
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
        draw_meter(canvas, model, m, g);
        words::draw(canvas, model, m, raster, g);
        words::hit_areas(model, g)
    }
}

/// The halftone meter (the website's `levelMeter`). Into a word it folds: the
/// outer columns go first and every column drifts toward the middle while it
/// shrinks.
fn draw_meter(canvas: &mut Canvas, model: &Model, m: &Metrics, g: &Geo) {
    let fold = model.fold.v;
    if fold >= 0.999 {
        return;
    }
    let s = m.s;
    let fine = s < 2.5;
    let reduced = model.reduced;
    // Half the meter in design units: the whole width but the sides.
    let half = (model.w.v / 2.0 - SIDE).max(4.0);
    let mid = g.x + g.w / 2.0;
    let t = model.clock;
    let rec_w = model.rec.v;
    let color = mix(mix(CREAM, model.acc_color, model.acc.v), RED, model.err.v);
    let fold_k = if reduced { fold } else { fold * 1.3 };
    let drift = if reduced { 0.0 } else { 0.35 * fold };
    let half_height = ROWS as f32 * CELL / 2.0;
    let columns = (half / PITCH).ceil() as i32;
    for k in -columns..=columns {
        let dx = k.abs() as f32 * PITCH;
        // Columns come and go softly while the width changes.
        let vis = ((half - dx) / 4.0 + 0.5).clamp(0.0, 1.0);
        if vis <= 0.0 {
            continue;
        }
        let kn = (dx / half).min(1.0);
        let keep = if reduced {
            1.0 - fold
        } else {
            ((1.0 - kn - fold_k + 0.3) / 0.3).clamp(0.0, 1.0)
        };
        if keep <= 0.0 {
            continue;
        }
        let window = 1.0 - 0.5 * kn * kn;
        // Column k from the middle shows the level of k samples ago (reduced
        // motion: every column the level of now, in place).
        let back = if reduced { 0 } else { (k.unsigned_abs() as usize).min(HISTORY - 1) };
        let index = (model.head + HISTORY * 4 - back) % HISTORY;
        let flicker = if reduced { 1.0 } else { 0.78 + 0.34 * noise((t % 1000.0) * 5.3 + k as f32 * 1.91) };
        let lv = (0.06 + rec_w * model.hist[index] * window * flicker).min(0.96);
        let x = mid + k as f32 * PITCH * s * (1.0 - drift);
        let cx = if fine { pixel_center(x) } else { x };
        for r in -3i32..=3 {
            let d = (r.abs() as f32 * CELL) / half_height;
            let v = if d <= lv {
                let kk = d / lv;
                0.12 + 0.88 * lv.powf(0.7) * (1.0 - 0.55 * kk * kk)
            } else if d - lv < 0.08 {
                0.11
            } else {
                continue;
            };
            let y = g.cy + r as f32 * CELL * s;
            canvas.circle(
                cx,
                if fine { pixel_center(y) } else { y },
                (0.45 + 1.05 * v) * s * lerp(0.5, 1.0, keep),
                color,
                (0.42 + 0.58 * v) * vis * keep,
            );
        }
    }
}
