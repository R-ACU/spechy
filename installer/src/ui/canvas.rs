//! A small software canvas: premultiplied BGRA bytes (the layout of a top-down 32-bit DIB),
//! anti-aliased rounded rectangles and circles from distance functions, coverage masks,
//! stroked polylines (lucide icons) and a box blur for the glass panels.
use super::text::Mask;

pub type Rgb = [f32; 3];

pub const fn hex(v: u32) -> Rgb {
    [((v >> 16) & 255) as f32, ((v >> 8) & 255) as f32, (v & 255) as f32]
}

pub fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k, a[2] + (b[2] - a[2]) * k]
}

pub struct Canvas {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u8>,
    clip: (i32, i32, i32, i32),
}

fn rrect_dist(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let cx = x + w / 2.0;
    let cy = y + h / 2.0;
    let qx = (px - cx).abs() - (w / 2.0 - r);
    let qy = (py - cy).abs() - (h / 2.0 - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Canvas {
        Canvas { w, h, px: vec![0; (w * h * 4) as usize], clip: (0, 0, w, h) }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        if self.w != w || self.h != h {
            *self = Canvas::new(w, h);
        }
    }

    pub fn reset_clip(&mut self) {
        self.clip = (0, 0, self.w, self.h);
    }

    pub fn fill(&mut self, color: Rgb) {
        let p = [color[2] as u8, color[1] as u8, color[0] as u8, 255];
        for chunk in self.px.chunks_exact_mut(4) {
            chunk.copy_from_slice(&p);
        }
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgb) {
        let p = [color[2] as u8, color[1] as u8, color[0] as u8, 255];
        for y in y0.max(0)..y1.min(self.h) {
            let row = (y * self.w) as usize * 4;
            for x in x0.max(0)..x1.min(self.w) {
                let i = row + x as usize * 4;
                self.px[i..i + 4].copy_from_slice(&p);
            }
        }
    }

    /// Source-over of another premultiplied canvas of the same size, inside a rectangle.
    pub fn over(&mut self, src: &Canvas, x0: i32, y0: i32, x1: i32, y1: i32) {
        if src.w != self.w || src.h != self.h {
            return;
        }
        for y in y0.max(0)..y1.min(self.h) {
            let row = (y * self.w) as usize * 4;
            for x in x0.max(0)..x1.min(self.w) {
                let i = row + x as usize * 4;
                let sa = src.px[i + 3] as u32;
                if sa == 0 {
                    continue;
                }
                let k = 255 - sa;
                for c in 0..4 {
                    self.px[i + c] = (src.px[i + c] as u32 + (self.px[i + c] as u32 * k + 127) / 255) as u8;
                }
            }
        }
    }

    /// `cut_rrect` limited to a rectangle (after repainting part of the window).
    #[allow(clippy::too_many_arguments)]
    pub fn cut_rrect_in(&mut self, rx0: i32, ry0: i32, rx1: i32, ry1: i32, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let band = r.ceil() as i32 + 2;
        let (wx1, wy1) = ((x + w) as i32, (y + h) as i32);
        for py in ry0.max(0)..ry1.min(self.h) {
            for px in rx0.max(0)..rx1.min(self.w) {
                let near_x = px < x as i32 + band || px >= wx1 - band;
                let near_y = py < y as i32 + band || py >= wy1 - band;
                let edge = px < x as i32 + 2 || px >= wx1 - 2 || py < y as i32 + 2 || py >= wy1 - 2;
                if !(edge || (near_x && near_y)) {
                    continue;
                }
                let cov = (0.5 - rrect_dist(px as f32 + 0.5, py as f32 + 0.5, x, y, w, h, r)).clamp(0.0, 1.0);
                if cov < 1.0 {
                    let i = ((py * self.w + px) * 4) as usize;
                    for c in 0..4 {
                        self.px[i + c] = (self.px[i + c] as f32 * cov + 0.5) as u8;
                    }
                }
            }
        }
    }

    #[inline]
    pub fn blend(&mut self, x: i32, y: i32, color: Rgb, a: f32) {
        if a <= 0.002 || x < self.clip.0 || y < self.clip.1 || x >= self.clip.2 || y >= self.clip.3 {
            return;
        }
        let i = ((y * self.w + x) * 4) as usize;
        let a = a.min(1.0);
        let k = 1.0 - a;
        let p = &mut self.px[i..i + 4];
        p[0] = (color[2] * a + p[0] as f32 * k + 0.5) as u8;
        p[1] = (color[1] * a + p[1] as f32 * k + 0.5) as u8;
        p[2] = (color[0] * a + p[2] as f32 * k + 0.5) as u8;
        p[3] = (255.0 * a + p[3] as f32 * k + 0.5) as u8;
    }

    fn bounds(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> (i32, i32, i32, i32) {
        (
            (x0.floor() as i32).max(self.clip.0),
            (y0.floor() as i32).max(self.clip.1),
            (x1.ceil() as i32).min(self.clip.2),
            (y1.ceil() as i32).min(self.clip.3),
        )
    }

    /// Filled rounded rectangle in device pixels.
    pub fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, color: Rgb, a: f32) {
        if a <= 0.002 || w <= 0.0 || h <= 0.0 {
            return;
        }
        let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
        let (bx0, by0, bx1, by1) = self.bounds(x - 1.0, y - 1.0, x + w + 1.0, y + h + 1.0);
        // Columns that are fully inside on rows away from the corners: one integer blend each.
        let inner_x0 = ((x + 1.0).ceil() as i32).max(bx0);
        let inner_x1 = ((x + w - 1.0).floor() as i32).min(bx1);
        let a8 = (a.min(1.0) * 255.0 + 0.5) as u32;
        let src = [(color[2] as u32 * a8 + 127) / 255, (color[1] as u32 * a8 + 127) / 255, (color[0] as u32 * a8 + 127) / 255, a8];
        for py in by0..by1 {
            let fy = py as f32 + 0.5;
            let row_inner = fy > y + r + 0.5 && fy < y + h - r - 0.5;
            let solid_row = row_inner && fy >= y + 1.0 && fy <= y + h - 1.0;
            let mut px = bx0;
            while px < bx1 {
                if solid_row && px == inner_x0 && inner_x1 > inner_x0 {
                    let row = (py * self.w) as usize * 4;
                    for q in inner_x0.max(self.clip.0)..inner_x1.min(self.clip.2) {
                        let i = row + q as usize * 4;
                        let p = &mut self.px[i..i + 4];
                        for c in 0..4 {
                            p[c] = (src[c] + (p[c] as u32 * (255 - a8) + 127) / 255) as u8;
                        }
                    }
                    px = inner_x1;
                    continue;
                }
                let fx = px as f32 + 0.5;
                let cov = if row_inner || (fx > x + r + 0.5 && fx < x + w - r - 0.5) {
                    let d = (fx - x).min(x + w - fx).min(fy - y).min(y + h - fy);
                    (d + 0.5).clamp(0.0, 1.0)
                } else {
                    (0.5 - rrect_dist(fx, fy, x, y, w, h, r)).clamp(0.0, 1.0)
                };
                if cov > 0.0 {
                    self.blend(px, py, color, a * cov);
                }
                px += 1;
            }
        }
    }

    /// A rounded-rect outline of `width` px drawn inside the rectangle edge.
    pub fn rrect_stroke(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, color: Rgb, a: f32) {
        if a <= 0.002 {
            return;
        }
        let r = r.min(w / 2.0).min(h / 2.0);
        let (bx0, by0, bx1, by1) = self.bounds(x - 1.0, y - 1.0, x + w + 1.0, y + h + 1.0);
        let ri = (r - width).max(0.0);
        for py in by0..by1 {
            let fy = py as f32 + 0.5;
            if fy > y + r + width + 1.0 && fy < y + h - r - width - 1.0 {
                // Only the left and right edges on this row.
                for px in [bx0, bx0 + 1, bx0 + 2, bx1 - 3, bx1 - 2, bx1 - 1] {
                    self.stroke_px(px, py, x, y, w, h, r, ri, width, color, a);
                }
                let _ = (fy,);
                continue;
            }
            for px in bx0..bx1 {
                self.stroke_px(px, py, x, y, w, h, r, ri, width, color, a);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn stroke_px(&mut self, px: i32, py: i32, x: f32, y: f32, w: f32, h: f32, r: f32, ri: f32, width: f32, color: Rgb, a: f32) {
        let fx = px as f32 + 0.5;
        let fy = py as f32 + 0.5;
        let outer = (0.5 - rrect_dist(fx, fy, x, y, w, h, r)).clamp(0.0, 1.0);
        let inner = (0.5 - rrect_dist(fx, fy, x + width, y + width, w - 2.0 * width, h - 2.0 * width, ri)).clamp(0.0, 1.0);
        let cov = outer - inner;
        if cov > 0.0 {
            self.blend(px, py, color, a * cov);
        }
    }

    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgb, a: f32) {
        let (bx0, by0, bx1, by1) = self.bounds(cx - r - 1.0, cy - r - 1.0, cx + r + 1.0, cy + r + 1.0);
        for py in by0..by1 {
            for px in bx0..bx1 {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                let cov = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(px, py, color, a * cov);
                }
            }
        }
    }

    /// Text or icon coverage at pen position `x` (pixel) and baseline row `baseline`.
    pub fn mask(&mut self, m: &Mask, x: i32, baseline: i32, color: Rgb, a: f32) {
        if a <= 0.002 {
            return;
        }
        let ox = x - m.origin_x;
        let oy = baseline - m.baseline;
        let x0 = ox.max(self.clip.0);
        let y0 = oy.max(self.clip.1);
        let x1 = (ox + m.w).min(self.clip.2);
        let y1 = (oy + m.h).min(self.clip.3);
        let k = a / 255.0;
        for py in y0..y1 {
            let row = ((py - oy) * m.w) as usize;
            for px in x0..x1 {
                let c = m.data[row + (px - ox) as usize];
                if c != 0 {
                    self.blend(px, py, color, c as f32 * k);
                }
            }
        }
    }

    /// Premultiplied BGRA sprite (for the field dots).
    #[inline]
    pub fn sprite(&mut self, s: &[u8], sw: i32, sh: i32, x: i32, y: i32) {
        let x0 = x.max(self.clip.0);
        let y0 = y.max(self.clip.1);
        let x1 = (x + sw).min(self.clip.2);
        let y1 = (y + sh).min(self.clip.3);
        for py in y0..y1 {
            let srow = ((py - y) * sw) as usize * 4;
            let drow = (py * self.w) as usize * 4;
            for px in x0..x1 {
                let si = srow + (px - x) as usize * 4;
                let sa = s[si + 3] as u32;
                if sa == 0 {
                    continue;
                }
                let di = drow + px as usize * 4;
                let k = 255 - sa;
                for c in 0..4 {
                    let d = self.px[di + c] as u32;
                    self.px[di + c] = (s[si + c] as u32 + (d * k + 127) / 255) as u8;
                }
            }
        }
    }

    /// Separable box blur (three passes approximate a Gaussian of `sigma` px) of a region,
    /// written back only where `keep` says so (coverage 0..1).
    pub fn blur_region(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, sigma: f32, tint: (Rgb, f32), keep: impl Fn(i32, i32) -> f32) {
        // A wide blur needs no full resolution: average f x f blocks, blur those, and sample
        // back bilinearly. Keeps a glass panel well under a millisecond at 150 %.
        let f = ((sigma / 3.0).floor() as i32).max(1);
        let r = ((sigma / f as f32).round() as i32).max(1);
        let ex0 = (x0 - 2 * r * f).max(0);
        let ey0 = (y0 - 2 * r * f).max(0);
        let ex1 = (x1 + 2 * r * f).min(self.w);
        let ey1 = (y1 + 2 * r * f).min(self.h);
        if ex1 <= ex0 || ey1 <= ey0 {
            return;
        }
        let w = ((ex1 - ex0 + f - 1) / f) as usize;
        let h = ((ey1 - ey0 + f - 1) / f) as usize;
        let mut buf: Vec<[f32; 3]> = vec![[0.0; 3]; w * h];
        let mut count = vec![0u32; w * h];
        for y in ey0..ey1 {
            let brow = ((y - ey0) / f) as usize * w;
            let row = &self.px[(y * self.w + ex0) as usize * 4..(y * self.w + ex1) as usize * 4];
            for (n, p) in row.chunks_exact(4).enumerate() {
                let cell = brow + n / f as usize;
                let acc = &mut buf[cell];
                acc[0] += p[0] as f32;
                acc[1] += p[1] as f32;
                acc[2] += p[2] as f32;
                count[cell] += 1;
            }
        }
        for (acc, n) in buf.iter_mut().zip(&count) {
            let k = 1.0 / (*n).max(1) as f32;
            acc[0] *= k;
            acc[1] *= k;
            acc[2] *= k;
        }
        let mut tmp = buf.clone();
        for _ in 0..3 {
            box_pass(&buf, &mut tmp, w, h, r as usize, true);
            box_pass(&tmp, &mut buf, w, h, r as usize, false);
        }
        let ff = f as f32;
        let (cx0, cx1) = (x0.max(0), x1.min(self.w));
        // Horizontal sample positions are the same on every row.
        let cols: Vec<(usize, usize, f32)> = (cx0..cx1)
            .map(|x| {
                let gx = ((x - ex0) as f32 + 0.5) / ff - 0.5;
                let ix = (gx.floor() as isize).clamp(0, w as isize - 1) as usize;
                (ix, (ix + 1).min(w - 1), (gx - ix as f32).clamp(0.0, 1.0))
            })
            .collect();
        let tc = [tint.0[2] * tint.1, tint.0[1] * tint.1, tint.0[0] * tint.1];
        let keep_back = 1.0 - tint.1;
        let mut row = vec![[0f32; 3]; w];
        for y in y0.max(0)..y1.min(self.h) {
            let gy = ((y - ey0) as f32 + 0.5) / ff - 0.5;
            let iy = (gy.floor() as isize).clamp(0, h as isize - 1) as usize;
            let iy1 = (iy + 1).min(h - 1);
            let ty = (gy - iy as f32).clamp(0.0, 1.0);
            for (bx, out) in row.iter_mut().enumerate() {
                let (a, c) = (buf[iy * w + bx], buf[iy1 * w + bx]);
                for ch in 0..3 {
                    out[ch] = tc[ch] + (a[ch] + (c[ch] - a[ch]) * ty) * keep_back;
                }
            }
            let base = (y * self.w) as usize * 4;
            for (n, &(ix, ix1, tx)) in cols.iter().enumerate() {
                let x = cx0 + n as i32;
                let k = keep(x, y);
                if k <= 0.0 {
                    continue;
                }
                let (a, b) = (row[ix], row[ix1]);
                let i = base + x as usize * 4;
                if k >= 1.0 {
                    let p = &mut self.px[i..i + 3];
                    p[0] = (a[0] + (b[0] - a[0]) * tx + 0.5) as u8;
                    p[1] = (a[1] + (b[1] - a[1]) * tx + 0.5) as u8;
                    p[2] = (a[2] + (b[2] - a[2]) * tx + 0.5) as u8;
                    continue;
                }
                for ch in 0..3 {
                    let v = a[ch] + (b[ch] - a[ch]) * tx;
                    self.px[i + ch] = (v * k + self.px[i + ch] as f32 * (1.0 - k) + 0.5) as u8;
                }
            }
        }
    }

    /// Multiplies everything by the coverage of a rounded rectangle (the window shape).
    pub fn cut_rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let band = r.ceil() as i32 + 2;
        let (x0, y0) = ((x.floor() as i32).max(0), (y.floor() as i32).max(0));
        let (x1, y1) = (((x + w).ceil() as i32).min(self.w), ((y + h).ceil() as i32).min(self.h));
        for py in y0..y1 {
            let corner_row = py < y0 + band || py >= y1 - band;
            if corner_row || py < y0 + 2 || py >= y1 - 2 {
                for px in x0..x1 {
                    let cov = (0.5 - rrect_dist(px as f32 + 0.5, py as f32 + 0.5, x, y, w, h, r)).clamp(0.0, 1.0);
                    if cov < 1.0 {
                        let i = ((py * self.w + px) * 4) as usize;
                        for c in 0..4 {
                            self.px[i + c] = (self.px[i + c] as f32 * cov + 0.5) as u8;
                        }
                    }
                }
                continue;
            }
            let span = 2;
            let left = x0..(x0 + span).min(x1);
            let right = (x1 - span).max(x0 + span)..x1;
            for px in left.chain(right) {
                let cov = (0.5 - rrect_dist(px as f32 + 0.5, py as f32 + 0.5, x, y, w, h, r)).clamp(0.0, 1.0);
                if cov < 1.0 {
                    let i = ((py * self.w + px) * 4) as usize;
                    for c in 0..4 {
                        self.px[i + c] = (self.px[i + c] as f32 * cov + 0.5) as u8;
                    }
                }
            }
        }
    }
}

fn box_pass(src: &[[f32; 3]], dst: &mut [[f32; 3]], w: usize, h: usize, r: usize, horizontal: bool) {
    let (n, lines) = if horizontal { (w, h) } else { (h, w) };
    let at = |line: usize, i: usize| if horizontal { line * w + i } else { i * w + line };
    let norm = 1.0 / (2 * r + 1) as f32;
    for line in 0..lines {
        let mut sum = [0f32; 3];
        for k in 0..=(2 * r) {
            let i = (k as isize - r as isize).clamp(0, n as isize - 1) as usize;
            let p = src[at(line, i)];
            for c in 0..3 {
                sum[c] += p[c];
            }
        }
        for i in 0..n {
            let out = &mut dst[at(line, i)];
            for c in 0..3 {
                out[c] = sum[c] * norm;
            }
            let add = (i + r + 1).min(n - 1);
            let sub = (i as isize - r as isize).max(0) as usize;
            let pa = src[at(line, add)];
            let ps = src[at(line, sub)];
            for c in 0..3 {
                sum[c] += pa[c] - ps[c];
            }
        }
    }
}

/// Stroked polylines (lucide grid, 24 units, stroke 2, round caps and joins) as a coverage mask
/// of `size` px. The mask has no baseline: draw it with `baseline = 0` at the top-left corner.
pub fn icon_mask(lines: &[&[(f32, f32)]], size: f32) -> Mask {
    let s = size / 24.0;
    let half = 1.0 * s;
    let n = size.ceil() as i32 + 2;
    let mut data = vec![0u8; (n * n) as usize];
    let segs: Vec<(f32, f32, f32, f32)> = lines
        .iter()
        .flat_map(|l| {
            let pts: Vec<(f32, f32)> = l.iter().map(|(x, y)| (x * s + 1.0, y * s + 1.0)).collect();
            let single = if pts.len() == 1 { vec![(pts[0].0, pts[0].1, pts[0].0, pts[0].1)] } else { vec![] };
            pts.windows(2).map(|w| (w[0].0, w[0].1, w[1].0, w[1].1)).chain(single).collect::<Vec<_>>()
        })
        .collect();
    // 4x4 supersampling keeps thin strokes even at 15 px.
    for py in 0..n {
        for px in 0..n {
            let mut hit = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let fx = px as f32 + (sx as f32 + 0.5) / 4.0;
                    let fy = py as f32 + (sy as f32 + 0.5) / 4.0;
                    let inside = segs.iter().any(|&(ax, ay, bx, by)| {
                        let (dx, dy) = (bx - ax, by - ay);
                        let len2 = dx * dx + dy * dy;
                        let t = if len2 > 0.0 { (((fx - ax) * dx + (fy - ay) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                        let (qx, qy) = (ax + dx * t - fx, ay + dy * t - fy);
                        qx * qx + qy * qy <= half * half
                    });
                    if inside {
                        hit += 1;
                    }
                }
            }
            data[(py * n + px) as usize] = (hit * 255 / 16) as u8;
        }
    }
    // Pen and baseline at the mask's top-left corner minus the 1 px margin.
    Mask { w: n, h: n, origin_x: 1, baseline: 1, data }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounded_rect_is_solid_inside_and_soft_at_the_corner() {
        let mut c = Canvas::new(40, 40);
        c.rrect(5.0, 5.0, 30.0, 30.0, 8.0, [255.0, 255.0, 255.0], 1.0);
        assert_eq!(c.px[((20 * 40 + 20) * 4 + 3) as usize], 255);
        assert_eq!(c.px[((5 * 40 + 5) * 4 + 3) as usize], 0);
        let corner = c.px[((7 * 40 + 7) * 4 + 3) as usize];
        assert!(corner > 0 && corner < 255);
    }
    #[test]
    fn icon_strokes_cover_their_path() {
        let m = icon_mask(super::super::icons::MINUS, 24.0);
        // The minus runs at y = 12 from x = 5 to 19 (+1 px margin).
        assert!(m.data[(13 * m.w + 12) as usize] > 200);
        assert_eq!(m.data[(4 * m.w + 12) as usize], 0);
    }
}
