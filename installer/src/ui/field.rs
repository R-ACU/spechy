//! The Halftone dot field: same formula as `src/themes/fieldBackdrop.ts` (dot mode) and the
//! mockup's `field.js`. Cells of 9 DIP, eight dot sizes, 30 fps, speed and overall gain ease
//! toward their targets so state changes never jump; a per-cell gain shapes calm areas and the
//! progress band. Reduced motion keeps one still frame.

pub const CELL: f32 = 9.0;
const LEVELS: usize = 8;
const RGB: [f32; 3] = [237.0, 232.0, 221.0];
pub const STILL_T: f32 = 40.0;

/// What the field looks like in a step.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    /// Calm under the text column, open field on the right: `lo + (1-lo)*smooth(250,470,x)`.
    CalmLeft(f32),
    /// Install progress: a band under the text fills the window from the left.
    Band(f32),
}

pub fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let k = ((x - a) / (b - a)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

impl Shape {
    pub fn gain(self, x: f32, y: f32, w: f32) -> f32 {
        match self {
            Shape::CalmLeft(lo) => lo + (1.0 - lo) * smooth(250.0, 470.0, x),
            Shape::Band(p) => {
                0.22 + 0.78 * (1.0 - smooth(p * w - 40.0, p * w + 60.0, x)) * smooth(250.0, 330.0, y)
            }
        }
    }
}

pub fn value(x: f32, y: f32, t: f32) -> f32 {
    let a = (x * 0.0105 + 1.6 * (y * 0.0085 + t * 0.33).sin() + t * 0.5).sin();
    let b = (y * 0.0125 - 1.3 * (x * 0.0068 - t * 0.27).sin() - t * 0.38).cos();
    let v = 0.5 + 0.5 * a * b;
    v * v
}

pub struct Field {
    pub t: f32,
    pub speed: f32,
    pub speed_target: f32,
    pub master: f32,
    pub master_target: f32,
    pub shape: Shape,
    pub reduced: bool,
    acc: f32,
    sprites: Vec<Vec<u8>>,
    sprite_px: (i32, i32),
    sprite_scale: f32,
}

impl Field {
    pub fn new(reduced: bool) -> Field {
        Field {
            t: STILL_T,
            speed: 1.0,
            speed_target: 1.0,
            master: 1.0,
            master_target: 1.0,
            shape: Shape::CalmLeft(0.2),
            reduced,
            acc: 0.0,
            sprites: Vec::new(),
            sprite_px: (0, 0),
            sprite_scale: 0.0,
        }
    }

    pub fn set(&mut self, speed: f32, gain: f32, shape: Shape) {
        self.speed_target = speed;
        self.master_target = gain;
        if self.reduced {
            self.master = gain;
        }
        self.shape = shape;
    }

    /// Advances time like the mockup's 30 fps loop. Returns true when a new field frame is due.
    pub fn step(&mut self, dt: f32) -> bool {
        self.acc += dt;
        if self.acc < 1.0 / 30.0 - 0.002 {
            return false;
        }
        let dt = self.acc.min(0.1);
        self.acc = 0.0;
        self.speed += (self.speed_target - self.speed) * (dt * 2.2).min(1.0);
        self.master += (self.master_target - self.master) * (dt * 2.6).min(1.0);
        if !self.reduced {
            self.t += dt * self.speed;
        }
        true
    }

    pub fn settled(&self) -> bool {
        (self.master_target - self.master).abs() < 0.002
    }

    fn ensure_sprites(&mut self, scale: f32) {
        if self.sprite_scale == scale && !self.sprites.is_empty() {
            return;
        }
        // Cell size in device pixels is rounded, like the canvas version.
        let cw = (CELL * scale).round() as i32;
        self.sprite_px = (cw, cw);
        self.sprite_scale = scale;
        self.sprites = (0..LEVELS)
            .map(|level| {
                let mut s = vec![0u8; (cw * cw * 4) as usize];
                if level == 0 {
                    return s;
                }
                let r = (0.5 + level as f32 * 0.32) * scale;
                let alpha = 0.08 + level as f32 * 0.03;
                let c = cw as f32 / 2.0;
                for y in 0..cw {
                    for x in 0..cw {
                        // 4x4 supersampled disc, like the canvas arc fill.
                        let mut hit = 0;
                        for sy in 0..4 {
                            for sx in 0..4 {
                                let dx = x as f32 + (sx as f32 + 0.5) / 4.0 - c;
                                let dy = y as f32 + (sy as f32 + 0.5) / 4.0 - c;
                                if dx * dx + dy * dy <= r * r {
                                    hit += 1;
                                }
                            }
                        }
                        let a = alpha * hit as f32 / 16.0;
                        let i = ((y * cw + x) * 4) as usize;
                        s[i] = (RGB[2] * a + 0.5) as u8;
                        s[i + 1] = (RGB[1] * a + 0.5) as u8;
                        s[i + 2] = (RGB[0] * a + 0.5) as u8;
                        s[i + 3] = (255.0 * a + 0.5) as u8;
                    }
                }
                s
            })
            .collect();
    }

    /// Dot level of every cell (row-major), as drawn by `draw`.
    pub fn levels(&self, scale: f32, w: f32, h: f32) -> Vec<u8> {
        let cw = cell_px(scale);
        let cols = ((w * scale) / cw as f32).ceil() as i32;
        let rows = ((h * scale) / cw as f32).ceil() as i32;
        let top = LEVELS as i32 - 1;
        let mut out = Vec::with_capacity((cols * rows) as usize);
        for cy in 0..rows {
            let y = cy as f32 * CELL;
            for cx in 0..cols {
                let x = cx as f32 * CELL;
                let v = value(x, y, self.t) * self.master * self.shape.gain(x, y, w);
                out.push(((v * LEVELS as f32) as i32).clamp(0, top) as u8);
            }
        }
        out
    }

    pub fn draw_cell(&mut self, c: &mut super::canvas::Canvas, scale: f32, level: u8, x: i32, y: i32) {
        self.ensure_sprites(scale);
        if level > 0 {
            let (cw, ch) = self.sprite_px;
            c.sprite(&self.sprites[level as usize], cw, ch, x, y);
        }
    }

    /// Draws the dots over an already filled background. `w`, `h` are the window in DIP,
    /// `(ox, oy)` the window origin in the canvas. Returns the levels it drew.
    pub fn draw(&mut self, c: &mut super::canvas::Canvas, scale: f32, ox: i32, oy: i32, w: f32, h: f32) -> Vec<u8> {
        self.ensure_sprites(scale);
        let levels = self.levels(scale, w, h);
        let (cw, ch) = self.sprite_px;
        let cols = ((w * scale) / cw as f32).ceil() as i32;
        for (i, &lvl) in levels.iter().enumerate() {
            if lvl == 0 {
                continue;
            }
            let (cx, cy) = (i as i32 % cols, i as i32 / cols);
            c.sprite(&self.sprites[lvl as usize], cw, ch, ox + cx * cw, oy + cy * ch);
        }
        levels
    }
}

/// Cell size in device pixels, rounded like the canvas version.
pub fn cell_px(scale: f32) -> i32 {
    (CELL * scale).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calm_left_keeps_the_text_column_quiet() {
        let s = Shape::CalmLeft(0.2);
        assert!((s.gain(0.0, 100.0, 600.0) - 0.2).abs() < 1e-6);
        assert!((s.gain(590.0, 100.0, 600.0) - 1.0).abs() < 1e-6);
    }
    #[test]
    fn the_band_fills_from_the_left_with_progress() {
        let early = Shape::Band(0.1);
        let late = Shape::Band(0.9);
        assert!(late.gain(400.0, 380.0, 600.0) > early.gain(400.0, 380.0, 600.0) + 0.5);
        // Above the band the field stays calm.
        assert!((late.gain(100.0, 100.0, 600.0) - 0.22).abs() < 1e-6);
    }
    #[test]
    fn reduced_motion_freezes_time() {
        let mut f = Field::new(true);
        for _ in 0..30 {
            f.step(0.05);
        }
        assert_eq!(f.t, STILL_T);
    }
}
