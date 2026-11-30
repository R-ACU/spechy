//! Text: embedded Inter and JetBrains Mono (OFL), laid out like Chrome lays out the mockup
//! (GPOS pair kerning, CSS letter-spacing after every glyph, optional tabular figures) and
//! rasterized with ab_glyph into coverage masks. A run is always rendered as one mask, never
//! glyph by glyph at rounded positions (same lesson as the pill).
use ab_glyph::{Font as _, FontRef, GlyphId, PxScale};
use std::{cell::RefCell, collections::HashMap, rc::Rc};
use ttf_parser::{
    gpos::{PairAdjustment, PositioningSubtable},
    gsub::{SingleSubstitution, SubstitutionSubtable},
};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Face {
    Regular,
    Medium,
    Semibold,
    Bold,
    Extrabold,
    Mono,
    MonoMedium,
}

const FONT_DATA: [&[u8]; 7] = [
    include_bytes!("../../assets/fonts/inter-latin-400-normal.ttf"),
    include_bytes!("../../assets/fonts/inter-latin-500-normal.ttf"),
    include_bytes!("../../assets/fonts/inter-latin-600-normal.ttf"),
    include_bytes!("../../assets/fonts/inter-latin-700-normal.ttf"),
    include_bytes!("../../assets/fonts/inter-latin-800-normal.ttf"),
    include_bytes!("../../assets/fonts/jetbrains-mono-latin-400-normal.ttf"),
    include_bytes!("../../assets/fonts/jetbrains-mono-latin-500-normal.ttf"),
];

/// A text style in DIP: font size, CSS letter-spacing, tabular figures.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    pub face: Face,
    pub size: f32,
    pub spacing: f32,
    pub tnum: bool,
}

impl Style {
    pub const fn new(face: Face, size: f32, spacing_em: f32) -> Style {
        Style { face, size, spacing: spacing_em * size, tnum: false }
    }
    pub const fn tabular(mut self) -> Style {
        self.tnum = true;
        self
    }
}

struct FontData {
    ab: FontRef<'static>,
    face: ttf_parser::Face<'static>,
    upem: f32,
    ascent: f32,
    descent: f32,
    kern: RefCell<HashMap<(u16, u16), f32>>,
    tnum: HashMap<u16, u16>,
}

impl FontData {
    fn new(data: &'static [u8]) -> FontData {
        let ab = FontRef::try_from_slice(data).expect("embedded font");
        let face = ttf_parser::Face::parse(data, 0).expect("embedded font");
        let upem = face.units_per_em() as f32;
        // The subset keeps only `tnum` in GSUB, so every single substitution of a digit is it.
        let mut tnum = HashMap::new();
        if let Some(gsub) = face.tables().gsub {
            for lookup in gsub.lookups {
                for sub in lookup.subtables.into_iter::<SubstitutionSubtable>() {
                    let SubstitutionSubtable::Single(single) = sub else { continue };
                    for c in '0'..='9' {
                        let Some(id) = face.glyph_index(c) else { continue };
                        let to = match single {
                            SingleSubstitution::Format1 { coverage, delta } => {
                                coverage.get(id).map(|_| (id.0 as i32 + delta as i32) as u16)
                            }
                            SingleSubstitution::Format2 { coverage, substitutes } => {
                                coverage.get(id).and_then(|i| substitutes.get(i)).map(|g| g.0)
                            }
                        };
                        if let Some(to) = to {
                            tnum.insert(id.0, to);
                        }
                    }
                }
            }
        }
        FontData {
            ascent: face.ascender() as f32 / upem,
            descent: -(face.descender() as f32) / upem,
            ab,
            face,
            upem,
            kern: RefCell::new(HashMap::new()),
            tnum,
        }
    }

    /// GPOS pair kerning in font units (the subset keeps only the kern feature in GPOS).
    fn kern(&self, a: u16, b: u16) -> f32 {
        if let Some(v) = self.kern.borrow().get(&(a, b)) {
            return *v;
        }
        let (ga, gb) = (ttf_parser::GlyphId(a), ttf_parser::GlyphId(b));
        let mut value = 0.0;
        if let Some(gpos) = self.face.tables().gpos {
            'outer: for lookup in gpos.lookups {
                for sub in lookup.subtables.into_iter::<PositioningSubtable>() {
                    let PositioningSubtable::Pair(pair) = sub else { continue };
                    match pair {
                        PairAdjustment::Format1 { coverage, sets } => {
                            let Some(i) = coverage.get(ga) else { continue };
                            if let Some((r, _)) = sets.get(i).and_then(|s| s.get(gb)) {
                                value = r.x_advance as f32;
                                break 'outer;
                            }
                        }
                        PairAdjustment::Format2 { coverage, classes, matrix } => {
                            if coverage.get(ga).is_none() {
                                continue;
                            }
                            if let Some((r, _)) = matrix.get((classes.0.get(ga), classes.1.get(gb))) {
                                if r.x_advance != 0 {
                                    value = r.x_advance as f32;
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
            }
        }
        self.kern.borrow_mut().insert((a, b), value);
        value
    }
}

/// Coverage mask of one run at device pixels. `origin_x` is the pen start inside the mask,
/// `baseline` the baseline row.
pub struct Mask {
    pub w: i32,
    pub h: i32,
    pub origin_x: i32,
    pub baseline: i32,
    pub data: Vec<u8>,
}

pub struct Text {
    fonts: Vec<FontData>,
    masks: HashMap<String, Rc<Mask>>,
    gamma: [u8; 256],
}

impl Text {
    pub fn new() -> Text {
        // Light text on a dark ground: Chrome/DirectWrite render it a touch heavier than plain
        // linear coverage. A mild curve brings the stems to the same weight.
        let mut gamma = [0u8; 256];
        for (i, g) in gamma.iter_mut().enumerate() {
            *g = ((i as f32 / 255.0).powf(0.8) * 255.0).round() as u8;
        }
        Text { fonts: FONT_DATA.iter().map(|d| FontData::new(d)).collect(), masks: HashMap::new(), gamma }
    }

    fn font(&self, face: Face) -> &FontData {
        &self.fonts[face as usize]
    }

    /// Ascent and descent in DIP (hhea, what Chrome uses for the line box).
    pub fn metrics(&self, style: Style) -> (f32, f32) {
        let f = self.font(style.face);
        (f.ascent * style.size, f.descent * style.size)
    }

    /// Baseline offset from the top of a CSS line box of height `line`.
    pub fn baseline_in(&self, style: Style, line: f32) -> f32 {
        let (a, d) = self.metrics(style);
        (line - (a + d)) / 2.0 + a
    }

    fn glyphs(&self, style: Style, text: &str) -> (Vec<(GlyphId, f32)>, f32) {
        let f = self.font(style.face);
        let k = style.size / f.upem;
        let tab = if style.tnum {
            ('0'..='9')
                .filter_map(|c| f.face.glyph_index(c))
                .map(|g| {
                    let g = f.tnum.get(&g.0).copied().unwrap_or(g.0);
                    f.face.glyph_hor_advance(ttf_parser::GlyphId(g)).unwrap_or(0) as f32
                })
                .fold(0.0, f32::max)
        } else {
            0.0
        };
        let mut out = Vec::with_capacity(text.len());
        let mut x = 0.0;
        let mut prev: Option<u16> = None;
        for c in text.chars() {
            let mut id = f.face.glyph_index(c).or_else(|| f.face.glyph_index('?')).map(|g| g.0).unwrap_or(0);
            let digit = style.tnum && c.is_ascii_digit();
            if digit {
                id = f.tnum.get(&id).copied().unwrap_or(id);
            }
            if let Some(p) = prev {
                x += f.kern(p, id) * k;
            }
            let adv = f.face.glyph_hor_advance(ttf_parser::GlyphId(id)).unwrap_or(0) as f32;
            if digit && tab > 0.0 {
                out.push((GlyphId(id), x + (tab - adv) * k / 2.0));
                x += tab * k;
            } else {
                out.push((GlyphId(id), x));
                x += adv * k;
            }
            x += style.spacing;
            prev = Some(id);
        }
        (out, x)
    }

    /// Advance width in DIP, letter-spacing after the last glyph included (as in Chrome).
    pub fn width(&self, style: Style, text: &str) -> f32 {
        self.glyphs(style, text).1
    }

    /// The run rasterized at `scale` with the pen starting `frac` (0..1) px into a pixel.
    pub fn mask(&mut self, style: Style, text: &str, scale: f32, frac: f32) -> Rc<Mask> {
        let q = ((frac * 4.0).round() as i32).rem_euclid(4);
        let key = format!(
            "{:?}|{}|{}|{}|{}|{}|{}",
            style.face,
            style.size.to_bits(),
            style.spacing.to_bits(),
            style.tnum as u8,
            scale.to_bits(),
            q,
            text
        );
        if let Some(found) = self.masks.get(&key) {
            return found.clone();
        }
        let (glyphs, width) = self.glyphs(style, text);
        let f = self.font(style.face);
        let px = style.size * scale;
        let px_scale = PxScale::from(px * f.ab.height_unscaled() / f.upem);
        let pad = (px * 0.25).ceil() as i32 + 2;
        let ascent = (f.ascent * px).ceil() as i32 + 1;
        let descent = (f.descent * px).ceil() as i32 + 1;
        let w = (width.abs() * scale).ceil() as i32 + 2 * pad + 2;
        let h = ascent + descent;
        let mut acc = vec![0f32; (w * h) as usize];
        let x0 = pad as f32 + q as f32 / 4.0;
        for (id, x) in glyphs {
            let glyph = id.with_scale_and_position(px_scale, ab_glyph::point(x0 + x * scale, ascent as f32));
            if let Some(outline) = f.ab.outline_glyph(glyph) {
                let b = outline.px_bounds();
                outline.draw(|gx, gy, c| {
                    let xx = b.min.x as i32 + gx as i32;
                    let yy = b.min.y as i32 + gy as i32;
                    if xx >= 0 && yy >= 0 && xx < w && yy < h {
                        let i = (yy * w + xx) as usize;
                        acc[i] = (acc[i] + c).min(1.0);
                    }
                });
            }
        }
        let data = acc.iter().map(|c| self.gamma[(c * 255.0).round() as usize]).collect();
        let mask = Rc::new(Mask { w, h, origin_x: pad, baseline: ascent, data });
        if self.masks.len() > 600 {
            self.masks.clear();
        }
        self.masks.insert(key, mask.clone());
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fonts_parse_and_kern_like_inter() {
        let t = Text::new();
        let s = Style::new(Face::Extrabold, 46.0, 0.0);
        let plain = t.width(s, "T") + t.width(s, "y");
        assert!(t.width(s, "Ty") < plain - 1.0, "GPOS kerning missing");
        let (a, d) = t.metrics(Style::new(Face::Regular, 100.0, 0.0));
        assert!(a > 90.0 && a < 100.0 && d > 20.0 && d < 30.0, "{a} {d}");
    }
    #[test]
    fn tabular_figures_share_one_width() {
        let t = Text::new();
        let s = Style::new(Face::Extrabold, 92.0, 0.0).tabular();
        assert!((t.width(s, "11") - t.width(s, "88")).abs() < 0.01);
    }
    #[test]
    fn letter_spacing_follows_every_glyph() {
        let t = Text::new();
        let a = Style::new(Face::Mono, 11.0, 0.0);
        let b = Style::new(Face::Mono, 11.0, 0.1);
        assert!((t.width(b, "SETUP") - t.width(a, "SETUP") - 5.5).abs() < 0.01);
    }
}
