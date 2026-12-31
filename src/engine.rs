//! The ASCII rendering engine.
//!
//! Pipeline: photo -> linear-light working copy -> per-cell samples -> best
//! matching glyph (by shape, not only brightness) + colours -> rasterised
//! image at any resolution. Everything here is independent of the UI.

use ab_glyph::{point, Font, FontArc, PxScale, ScaleFont};
use image::{imageops, DynamicImage, ImageBuffer, ImageEncoder, Rgb, RgbImage};
use rayon::prelude::*;
use std::path::Path;
use std::sync::OnceLock;

/// Each character cell is sampled on a 2 x 3 grid so glyphs can follow the
/// shapes inside the cell (edges, diagonals) instead of only its brightness.
const SUB_X: usize = 2;
const SUB_Y: usize = 3;
const DIMS: usize = SUB_X * SUB_Y;

pub const MIN_COLS: u32 = 30;
pub const MAX_COLS: u32 = 1000;
const MAX_ROWS: u32 = 3000;

/// Smallest glyph cell width (px) used for export, so text is always crisp.
const MIN_CELL_W: u32 = 10;
const MAX_OUT_PIXELS: u64 = 100_000_000;
const MAX_OUT_SIDE: u32 = 30_000;

// ---------------------------------------------------------------- colour --

const LUT_BITS: usize = 14;

fn encode_lut() -> &'static [u8] {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    LUT.get_or_init(|| {
        let n = 1usize << LUT_BITS;
        (0..=n)
            .map(|i| {
                let v = i as f32 / n as f32;
                let s = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                };
                (s * 255.0 + 0.5) as u8
            })
            .collect()
    })
}

fn decode_lut() -> &'static [f32; 256] {
    static LUT: OnceLock<[f32; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, o) in t.iter_mut().enumerate() {
            let s = i as f32 / 255.0;
            *o = if s <= 0.040_45 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            };
        }
        t
    })
}

/// sRGB byte triple -> linear light.
pub fn srgb_to_linear(c: [u8; 3]) -> [f32; 3] {
    let t = decode_lut();
    [t[c[0] as usize], t[c[1] as usize], t[c[2] as usize]]
}

#[inline]
fn encode(lut: &[u8], v: f32) -> u8 {
    let n = (1usize << LUT_BITS) as f32;
    lut[(v.clamp(0.0, 1.0) * n + 0.5) as usize]
}

#[inline]
fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

// -------------------------------------------------------------- typeface --

/// A font prepared for cell rendering.
#[derive(Clone)]
pub struct Typeface {
    pub name: String,
    pub id: u32,
    font: FontArc,
    /// Advance width as a fraction of the font's pixel scale.
    advance: f32,
    /// Cell height / cell width.
    pub aspect: f32,
}

impl Typeface {
    pub fn builtin() -> Self {
        let font = FontArc::try_from_slice(epaint_default_fonts::HACK_REGULAR)
            .expect("built-in font is valid");
        Self::from_font("Hack (built-in)".to_owned(), 0, font)
    }

    pub fn from_file(path: &Path, name: String, id: u32) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Could not read font: {e}"))?;
        let font = FontArc::try_from_vec(bytes).map_err(|_| "Not a usable font file".to_owned())?;
        Ok(Self::from_font(name, id, font))
    }

    fn from_font(name: String, id: u32, font: FontArc) -> Self {
        let scaled = font.as_scaled(PxScale::from(1.0));
        let mut advance = scaled.h_advance(font.glyph_id('M'));
        if !(0.2..=1.5).contains(&advance) {
            advance = 0.55;
        }
        // Slightly tighter than the font's natural line height: denser, more
        // image-like rows without clipping ascenders or descenders.
        let aspect = (0.9 / advance).clamp(1.5, 2.3);
        Self { name, id, font, advance, aspect }
    }

    pub fn cell_h(&self, cw: usize) -> usize {
        ((cw as f32 * self.aspect).round() as usize).max(1)
    }

    /// Characters of `text` this font can draw, de-duplicated, in order.
    pub fn resolve_chars(&self, text: &str) -> Vec<char> {
        let mut out: Vec<char> = Vec::new();
        for c in text.chars() {
            if c.is_control() || out.contains(&c) {
                continue;
            }
            if c != ' ' && self.font.glyph_id(c).0 == 0 {
                continue;
            }
            out.push(c);
        }
        if out.is_empty() {
            out.push(' ');
        }
        out
    }

    /// Rasterise one glyph, centred in a `cw` x `ch` cell, as coverage 0..=255.
    ///
    /// `weight` (0..=1) thickens the strokes: the outline is drawn at four
    /// slightly offset positions and merged, which works for any font.
    pub fn raster(&self, c: char, cw: usize, ch: usize, weight: f32, out: &mut [u8]) {
        out.fill(0);
        let scale = PxScale::from(cw as f32 / self.advance);
        let scaled = self.font.as_scaled(scale);
        let id = self.font.glyph_id(c);
        let x0 = (cw as f32 - scaled.h_advance(id)) * 0.5;
        let baseline = ch as f32 * 0.5 + (scaled.ascent() + scaled.descent()) * 0.5;
        let spread = weight.clamp(0.0, 1.0) * 0.05 * cw as f32;
        let offsets: &[(f32, f32)] = if spread > 0.0 {
            &[(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
        } else {
            &[(0.0, 0.0)]
        };
        for &(ox, oy) in offsets {
            let pos = point(x0 + ox * spread, baseline + oy * spread);
            let glyph = id.with_scale_and_position(scale, pos);
            let Some(outline) = self.font.outline_glyph(glyph) else { continue };
            let bounds = outline.px_bounds();
            let (bx, by) = (bounds.min.x as i32, bounds.min.y as i32);
            outline.draw(|x, y, cov| {
                let (px, py) = (bx + x as i32, by + y as i32);
                if px >= 0 && py >= 0 && (px as usize) < cw && (py as usize) < ch {
                    let v = (cov.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    let slot = &mut out[py as usize * cw + px as usize];
                    *slot = (*slot).max(v);
                }
            });
        }
    }
}

/// How strongly a cell's overall brightness outweighs its internal shape
/// when choosing a glyph. Higher = smoother tones, lower = crisper edges.
const DENSITY_WEIGHT: f32 = 16.0;

/// Colour style: how far vivid cells move towards the ink amount that would
/// reproduce their colour exactly (0 = tone only, 1 = all the way).
const COLOR_INK_PULL: f32 = 0.6;

/// Amplitude of the ordered noise added to each cell's ink target.
const DITHER: f32 = 0.05;

/// Shape descriptors of a character set, used to pick the glyph for a cell.
pub struct GlyphSet {
    pub chars: Vec<char>,
    /// Ink amount relative to the heaviest glyph of the set, 0..=1.
    density: Vec<f32>,
    /// How the ink deviates from that amount in each of the 2 x 3 sub-cells.
    shape: Vec<[f32; DIMS]>,
    /// Fraction of the cell covered by ink.
    coverage: Vec<f32>,
    /// Coverage of the heaviest glyph.
    max_coverage: f32,
}

impl GlyphSet {
    pub fn new(face: &Typeface, chars: &[char], weight: f32) -> Self {
        let cw = 24usize;
        let ch = face.cell_h(cw);
        let mut mask = vec![0u8; cw * ch];
        let mut regions = Vec::with_capacity(chars.len());
        let mut coverage = Vec::with_capacity(chars.len());
        for &c in chars {
            face.raster(c, cw, ch, weight, &mut mask);
            let mut sum = [0.0f32; DIMS];
            let mut count = [0.0f32; DIMS];
            for y in 0..ch {
                for x in 0..cw {
                    let k = (y * SUB_Y / ch) * SUB_X + x * SUB_X / cw;
                    sum[k] += mask[y * cw + x] as f32 / 255.0;
                    count[k] += 1.0;
                }
            }
            let mut region = [0.0f32; DIMS];
            for k in 0..DIMS {
                region[k] = sum[k] / count[k].max(1.0);
            }
            coverage.push(sum.iter().sum::<f32>() / (cw * ch) as f32);
            regions.push(region);
        }
        let max = coverage.iter().copied().fold(0.0f32, f32::max).max(1e-6);
        let density = coverage.iter().map(|&c| c / max).collect();
        let shape = regions
            .iter()
            .zip(&coverage)
            .map(|(region, &cov)| region.map(|v| (v - cov) / max))
            .collect();
        Self { chars: chars.to_vec(), density, shape, coverage, max_coverage: max }
    }

    #[inline]
    fn distance(&self, glyph: usize, target: &[f32; DIMS], mean: f32) -> f32 {
        let dd = self.density[glyph] - mean;
        let shape = &self.shape[glyph];
        let mut d = 0.0;
        for k in 0..DIMS {
            let e = shape[k] - (target[k] - mean);
            d += e * e;
        }
        DENSITY_WEIGHT * dd * dd + d / DIMS as f32
    }

    /// Glyph that best reproduces a cell whose sub-cells should carry
    /// `target` amounts of ink (0 = none, 1 = as much as possible).
    ///
    /// With `tolerance` > 0, any glyph that is nearly as good as the best one
    /// may be chosen (picked by `seed`), which gives flat areas a lively mix
    /// of characters instead of long runs of the same one.
    #[inline]
    fn nearest(&self, target: &[f32; DIMS], tolerance: f32, seed: u32) -> usize {
        let mean = target.iter().sum::<f32>() / DIMS as f32;
        let mut best = 0;
        let mut best_d = f32::MAX;
        for i in 0..self.shape.len() {
            let d = self.distance(i, target, mean);
            if d < best_d {
                best_d = d;
                best = i;
            }
        }
        if tolerance <= 0.0 {
            return best;
        }
        let limit = best_d + tolerance;
        let mut near = [0u16; 16];
        let mut count = 0;
        for i in 0..self.shape.len() {
            if count < near.len() && self.distance(i, target, mean) <= limit {
                near[count] = i as u16;
                count += 1;
            }
        }
        if count == 0 {
            best
        } else {
            near[seed as usize % count] as usize
        }
    }
}

/// Glyph coverage masks rasterised at one specific cell size.
pub struct Atlas {
    pub cw: usize,
    pub ch: usize,
    masks: Vec<u8>,
    blank: Vec<bool>,
}

impl Atlas {
    pub fn new(face: &Typeface, chars: &[char], cw: usize, weight: f32) -> Self {
        let cw = cw.max(1);
        let ch = face.cell_h(cw);
        let size = cw * ch;
        let mut masks = vec![0u8; size * chars.len()];
        masks
            .par_chunks_mut(size)
            .zip(chars.par_iter())
            .for_each(|(mask, &c)| face.raster(c, cw, ch, weight, mask));
        let blank = masks.chunks(size).map(|m| m.iter().all(|&v| v == 0)).collect();
        Self { cw, ch, masks, blank }
    }

    #[inline]
    fn mask(&self, glyph: usize) -> &[u8] {
        let size = self.cw * self.ch;
        &self.masks[glyph * size..(glyph + 1) * size]
    }
}

// ---------------------------------------------------------------- source --

/// A loaded photo, reduced to what the engine needs.
pub struct Source {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Linear-light working copy (at most ~2000 px wide: two samples per
    /// column at the finest setting).
    linear: ImageBuffer<Rgb<f32>, Vec<f32>>,
}

/// Decode a photo. Returns the engine source plus an sRGB preview no larger
/// than `max_preview_side`, for showing the original on screen.
pub fn load_source(path: &Path, max_preview_side: u32) -> Result<(Source, RgbImage), String> {
    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("Could not open file: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("Could not read file: {e}"))?;
    let mut decoder = reader
        .into_decoder()
        .map_err(|e| format!("Unsupported or damaged image: {e}"))?;
    // Phone photos are often stored rotated, with the real orientation in EXIF.
    let orientation = image::ImageDecoder::orientation(&mut decoder)
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("Unsupported or damaged image: {e}"))?;
    img.apply_orientation(orientation);

    let full = flatten(img);
    let (width, height) = full.dimensions();
    if width == 0 || height == 0 {
        return Err("Image is empty".to_owned());
    }

    let preview = shrink_to(full, |w, h| {
        let side = w.max(h) as f64;
        (max_preview_side as f64 / side).min(1.0)
    });
    let work = shrink_to(preview.clone(), |w, h| {
        let by_width = (MAX_COLS * SUB_X as u32) as f64 / w as f64;
        let by_area = (8_000_000.0 / (w as f64 * h as f64)).sqrt();
        by_width.min(by_area).min(1.0)
    });

    let table = decode_lut();
    let data: Vec<f32> = work.as_raw().par_iter().map(|&v| table[v as usize]).collect();
    let linear = ImageBuffer::from_raw(work.width(), work.height(), data)
        .ok_or_else(|| "Image is too large".to_owned())?;

    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "photo".to_owned());
    Ok((Source { name, width, height, linear }, preview))
}

fn flatten(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = RgbImage::new(w, h);
    out.par_chunks_mut(3)
        .zip(rgba.as_raw().par_chunks(4))
        .for_each(|(o, i)| {
            let a = i[3] as u32;
            for k in 0..3 {
                o[k] = ((i[k] as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
            }
        });
    out
}

fn shrink_to(img: RgbImage, factor: impl Fn(u32, u32) -> f64) -> RgbImage {
    let (w, h) = img.dimensions();
    let f = factor(w, h);
    if f >= 1.0 {
        return img;
    }
    let nw = ((w as f64 * f).round() as u32).max(1);
    let nh = ((h as f64 * f).round() as u32).max(1);
    imageops::thumbnail(&img, nw, nh)
}

// -------------------------------------------------------------- geometry --

/// Character grid and output pixel size of a render.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geometry {
    pub cols: u32,
    pub rows: u32,
    /// Glyph cell size in output pixels.
    pub cw: u32,
    pub ch: u32,
}

impl Geometry {
    pub fn out_w(&self) -> u32 {
        self.cols * self.cw
    }
    pub fn out_h(&self) -> u32 {
        self.rows * self.ch
    }
}

/// Lay out `cols` characters across a `src_w` x `src_h` photo.
///
/// The output is never smaller than the photo and never uses glyphs smaller
/// than `MIN_CELL_W`, so the render stays sharp; `scale` multiplies that.
pub fn geometry(src_w: u32, src_h: u32, cols: u32, aspect: f32, scale: u32) -> Geometry {
    let mut cols = cols.clamp(1, MAX_COLS);
    // Extremely tall images: keep the row count sane.
    let est_rows = cols as f64 * src_h as f64 / (src_w as f64 * aspect as f64);
    if est_rows > MAX_ROWS as f64 {
        cols = ((cols as f64 * MAX_ROWS as f64 / est_rows) as u32).max(1);
    }
    let base = ((src_w as f32 / cols as f32).ceil() as u32).max(MIN_CELL_W);
    let mut cw = base * scale.max(1);
    loop {
        let ch = ((cw as f32 * aspect).round() as u32).max(1);
        let rows = (cols as f64 * cw as f64 * src_h as f64 / (src_w as f64 * ch as f64))
            .round()
            .max(1.0) as u32;
        let (w, h) = (cols * cw, rows * ch);
        let fits = w as u64 * h as u64 <= MAX_OUT_PIXELS && w <= MAX_OUT_SIDE && h <= MAX_OUT_SIDE;
        if fits || cw <= 4 {
            return Geometry { cols, rows, cw, ch };
        }
        cw -= 1;
    }
}

// ------------------------------------------------------------------ grid --

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    /// Coloured glyphs on a solid background.
    Color,
    /// Coloured glyphs on a dimmed copy of the photo: exact colour fidelity.
    Photo,
    /// One ink colour on one paper colour.
    Mono,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Params {
    pub style: Style,
    /// Background of `Style::Color` (sRGB).
    pub backdrop: [u8; 3],
    /// Ink and paper of `Style::Mono` (sRGB).
    pub ink: [u8; 3],
    pub paper: [u8; 3],
    /// `Style::Photo`: 0 = flat mosaic, 1 = glyphs on black.
    pub glyph_contrast: f32,
    /// -1..=1
    pub brightness: f32,
    /// -1..=1
    pub contrast: f32,
    /// 0..=2
    pub saturation: f32,
    /// 0..=3: exaggerates detail inside each cell so edges read clearly.
    pub edge: f32,
    /// 0.4..=2.5: above 1 uses heavier glyphs everywhere.
    pub density: f32,
    /// 0..=1: stroke thickness of the glyphs.
    pub weight: f32,
    /// 0..=1: how freely similar-looking characters are mixed.
    pub variety: f32,
    pub invert: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            style: Style::Color,
            backdrop: [0, 0, 0],
            ink: [236, 236, 236],
            paper: [8, 8, 8],
            glyph_contrast: 0.55,
            brightness: 0.0,
            contrast: 0.0,
            saturation: 1.0,
            edge: 0.6,
            density: 1.0,
            weight: 0.5,
            variety: 0.5,
            invert: false,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Cell {
    pub glyph: u16,
    /// Linear-light colours.
    pub fg: [f32; 3],
    pub bg: [f32; 3],
}

/// A finished ASCII render, resolution independent.
pub struct Grid {
    pub geo: Geometry,
    pub cells: Vec<Cell>,
    pub chars: Vec<char>,
    pub face: Typeface,
    pub weight: f32,
}

impl Grid {
    pub fn to_text(&self) -> String {
        let cols = self.geo.cols as usize;
        let mut out = String::with_capacity(self.cells.len() + self.geo.rows as usize);
        for row in self.cells.chunks(cols) {
            let line: String = row.iter().map(|c| self.chars[c.glyph as usize]).collect();
            out.push_str(line.trim_end());
            out.push('\n');
        }
        out
    }
}

struct Tone {
    brightness: f32,
    contrast: f32,
    saturation: f32,
    invert: bool,
}

impl Tone {
    fn new(p: &Params) -> Self {
        let contrast = if p.contrast >= 0.0 { 1.0 + p.contrast * 2.0 } else { 1.0 + p.contrast };
        Self {
            brightness: p.brightness * 0.5,
            contrast,
            saturation: p.saturation,
            invert: p.invert,
        }
    }

    fn is_neutral(&self) -> bool {
        self.brightness == 0.0 && self.contrast == 1.0 && self.saturation == 1.0 && !self.invert
    }

    /// Linear in, linear out; adjustments happen in a perceptual space.
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        if self.is_neutral() {
            return c;
        }
        let mut g = c.map(|v| v.max(0.0).powf(1.0 / 2.2));
        if self.invert {
            g = g.map(|v| 1.0 - v);
        }
        g = g.map(|v| ((v - 0.5) * self.contrast + 0.5 + self.brightness).clamp(0.0, 1.0));
        let l = luma(g);
        g.map(|v| (l + (v - l) * self.saturation).clamp(0.0, 1.0).powf(2.2))
    }
}

/// Turn the photo into a character grid.
pub fn build_grid(src: &Source, face: &Typeface, set: &GlyphSet, geo: Geometry, p: &Params) -> Grid {
    let cols = geo.cols as usize;
    let rows = geo.rows as usize;
    let (sw, sh) = (cols * SUB_X, rows * SUB_Y);
    let small = imageops::resize(&src.linear, sw as u32, sh as u32, imageops::FilterType::Triangle);
    let px = small.as_raw();

    let tone = Tone::new(p);
    let edge_gain = 1.0 + p.edge.max(0.0);
    let density_exp = 1.0 / p.density.clamp(0.2, 4.0);
    let tolerance = p.variety.clamp(0.0, 1.0) * 0.012;
    let backdrop = srgb_to_linear(p.backdrop);
    let ink = srgb_to_linear(p.ink);
    let paper = srgb_to_linear(p.paper);
    // When the ink is darker than what is behind it, more ink means darker.
    let dark_ink = match p.style {
        Style::Color => luma(backdrop) > 0.2,
        Style::Photo => false,
        Style::Mono => luma(ink) < luma(paper),
    };

    let mut cells = vec![Cell::default(); cols * rows];
    cells.par_chunks_mut(cols).enumerate().for_each(|(r, row)| {
        for (c, cell) in row.iter_mut().enumerate() {
            let mut avg = [0.0f32; 3];
            let mut light = [0.0f32; DIMS];
            for sy in 0..SUB_Y {
                for sx in 0..SUB_X {
                    let i = ((r * SUB_Y + sy) * sw + c * SUB_X + sx) * 3;
                    let s = tone.apply([px[i], px[i + 1], px[i + 2]]);
                    for k in 0..3 {
                        avg[k] += s[k] / DIMS as f32;
                    }
                    light[sy * SUB_X + sx] = luma(s).max(0.0).powf(1.0 / 2.2);
                }
            }

            // A little ordered noise blends neighbouring glyph levels, so smooth
            // gradients do not break into bands of one repeated character.
            let noise = (52.982_918 * (0.067_110_56 * c as f32 + 0.005_837_15 * r as f32).fract())
                .fract()
                - 0.5;
            let mean = light.iter().sum::<f32>() / DIMS as f32;
            // Ink amount this cell asks for, before noise and glyph rounding.
            let wanted = (if dark_ink { 1.0 - mean } else { mean }).powf(density_exp);
            // On a solid backdrop a colour can only be as strong as the ink
            // that carries it, so vivid cells get pulled towards heavier glyphs.
            let boost = if p.style == Style::Color {
                let strength = if dark_ink {
                    1.0 - avg[0].min(avg[1]).min(avg[2])
                } else {
                    avg[0].max(avg[1]).max(avg[2])
                };
                let needed = (strength / set.max_coverage).min(1.0);
                COLOR_INK_PULL * (needed - wanted).max(0.0)
            } else {
                0.0
            };
            let mut target = [0.0f32; DIMS];
            for k in 0..DIMS {
                let t = mean + (light[k] - mean) * edge_gain + noise * DITHER;
                let t = t.clamp(0.0, 1.0);
                let t = if dark_ink { 1.0 - t } else { t };
                target[k] = (t.powf(density_exp) + boost).min(1.0);
            }
            let seed = (c as u32).wrapping_mul(0x9E37_79B1) ^ (r as u32).wrapping_mul(0x85EB_CA77);
            let seed = (seed ^ (seed >> 15)).wrapping_mul(0x2C1B_3C6D) >> 8;
            let glyph = set.nearest(&target, tolerance, seed);
            let cov = set.coverage[glyph];

            let (fg, bg) = match p.style {
                Style::Mono => (ink, paper),
                Style::Color => (solve_ink(avg, backdrop, cov), backdrop),
                Style::Photo => photo_colors(avg, cov, wanted * set.max_coverage, p.glyph_contrast),
            };
            *cell = Cell { glyph: glyph as u16, fg, bg };
        }
    });

    Grid { geo, cells, chars: set.chars.clone(), face: face.clone(), weight: p.weight }
}

/// Ink colour that makes a cell with `cov` ink coverage over `bg` average out
/// to `avg`, as far as that is physically possible (hue is kept when it is not).
fn solve_ink(avg: [f32; 3], bg: [f32; 3], cov: f32) -> [f32; 3] {
    if cov < 1e-4 {
        return avg;
    }
    let mut f = [0.0f32; 3];
    for k in 0..3 {
        f[k] = ((avg[k] - (1.0 - cov) * bg[k]) / cov).max(0.0);
    }
    let max = f[0].max(f[1]).max(f[2]);
    if max > 1.0 {
        f = f.map(|v| v / max);
    }
    f
}

/// Ink + background that average out to exactly `avg`: the background is a
/// dimmed copy of the colour and the glyph carries the light that was removed.
///
/// The background is derived from `nominal_cov` (the ink amount the cell
/// *asked* for, which varies smoothly across the photo) rather than from the
/// glyph that was finally picked, so neighbouring cells with different glyphs
/// still share one even backdrop. The ink then absorbs the difference.
fn photo_colors(avg: [f32; 3], cov: f32, nominal_cov: f32, contrast: f32) -> ([f32; 3], [f32; 3]) {
    // Aim a little low: a glyph with more ink than this can always dim its
    // colour to compensate, one with less ink cannot get brighter than white.
    let nominal = (nominal_cov * 0.8).clamp(0.02, 0.95);
    let dim = 1.0 - contrast.clamp(0.0, 1.0);
    let gain = (1.0 - (1.0 - nominal) * dim) / nominal;
    let mut ideal = avg.map(|v| v * gain);
    let max = ideal[0].max(ideal[1]).max(ideal[2]);
    if max > 1.0 {
        ideal = ideal.map(|v| v / max);
    }
    let mut bg = [0.0f32; 3];
    for k in 0..3 {
        bg[k] = ((avg[k] - nominal * ideal[k]) / (1.0 - nominal)).clamp(0.0, 1.0);
    }
    if !(1e-4..=0.999).contains(&cov) {
        return (avg, if cov < 0.5 { avg } else { bg });
    }
    let mut fg = [0.0f32; 3];
    for k in 0..3 {
        fg[k] = ((avg[k] - (1.0 - cov) * bg[k]) / cov).max(0.0);
    }
    let max = fg[0].max(fg[1]).max(fg[2]);
    if max > 1.0 {
        // Too little ink for this backdrop: brighten the backdrop of this one
        // cell instead, so its average still matches the photo.
        for k in 0..3 {
            fg[k] /= max;
            bg[k] = ((avg[k] - cov * fg[k]) / (1.0 - cov)).clamp(0.0, 1.0);
        }
    }
    (fg, bg)
}

// ---------------------------------------------------------------- raster --

pub struct RgbBuf {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

/// Rasterise the cells `[c0, c1) x [r0, r1)` of a grid at the atlas' cell size.
pub fn render(grid: &Grid, atlas: &Atlas, c0: usize, r0: usize, c1: usize, r1: usize) -> RgbBuf {
    let cols = grid.geo.cols as usize;
    let (cw, ch) = (atlas.cw, atlas.ch);
    let w = (c1 - c0) * cw;
    let h = (r1 - r0) * ch;
    let mut data = vec![0u8; w * h * 3];
    if w == 0 || h == 0 {
        return RgbBuf { w, h, data };
    }
    let lut = encode_lut();
    data.par_chunks_mut(w * 3 * ch).enumerate().for_each(|(ri, band)| {
        let r = r0 + ri;
        let row = &grid.cells[r * cols + c0..r * cols + c1];
        for (ci, cell) in row.iter().enumerate() {
            let glyph = cell.glyph as usize;
            let bg8 = cell.bg.map(|v| encode(lut, v));
            let x0 = ci * cw;
            if atlas.blank[glyph] {
                for y in 0..ch {
                    let line = &mut band[(y * w + x0) * 3..(y * w + x0 + cw) * 3];
                    for px in line.chunks_exact_mut(3) {
                        px.copy_from_slice(&bg8);
                    }
                }
                continue;
            }
            let fg8 = cell.fg.map(|v| encode(lut, v));
            let mask = atlas.mask(glyph);
            for y in 0..ch {
                let line = &mut band[(y * w + x0) * 3..(y * w + x0 + cw) * 3];
                let mrow = &mask[y * cw..(y + 1) * cw];
                for (px, &a) in line.chunks_exact_mut(3).zip(mrow) {
                    match a {
                        0 => px.copy_from_slice(&bg8),
                        255 => px.copy_from_slice(&fg8),
                        _ => {
                            // Blend in linear light so partial coverage is exact.
                            let t = a as f32 / 255.0;
                            for k in 0..3 {
                                px[k] = encode(lut, cell.bg[k] + (cell.fg[k] - cell.bg[k]) * t);
                            }
                        }
                    }
                }
            }
        }
    });
    RgbBuf { w, h, data }
}

/// Rasterise the whole grid at its export resolution.
pub fn render_full(grid: &Grid) -> RgbBuf {
    let atlas = Atlas::new(&grid.face, &grid.chars, grid.geo.cw as usize, grid.weight);
    render(grid, &atlas, 0, 0, grid.geo.cols as usize, grid.geo.rows as usize)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ImageFormat {
    Png,
    Jpeg,
}

pub fn save_image(buf: &RgbBuf, path: &Path, format: ImageFormat) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("Could not create file: {e}"))?;
    let writer = std::io::BufWriter::new(file);
    let (w, h) = (buf.w as u32, buf.h as u32);
    let color = image::ExtendedColorType::Rgb8;
    let result = match format {
        ImageFormat::Png => image::codecs::png::PngEncoder::new_with_quality(
            writer,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        )
        .write_image(&buf.data, w, h, color),
        ImageFormat::Jpeg => image::codecs::jpeg::JpegEncoder::new_with_quality(writer, 95)
            .write_image(&buf.data, w, h, color),
    };
    result.map_err(|e| format!("Could not save image: {e}"))
}

// ----------------------------------------------------------------- tests --

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_source(w: u32, h: u32, srgb: [u8; 3]) -> Source {
        let lin = srgb_to_linear(srgb);
        let data: Vec<f32> = (0..w * h).flat_map(|_| lin).collect();
        Source {
            name: "flat".into(),
            width: w,
            height: h,
            linear: ImageBuffer::from_raw(w, h, data).unwrap(),
        }
    }

    fn mean_linear(buf: &RgbBuf) -> [f32; 3] {
        let t = decode_lut();
        let mut sum = [0.0f64; 3];
        for px in buf.data.chunks_exact(3) {
            for k in 0..3 {
                sum[k] += t[px[k] as usize] as f64;
            }
        }
        let n = (buf.w * buf.h) as f64;
        [(sum[0] / n) as f32, (sum[1] / n) as f32, (sum[2] / n) as f32]
    }

    #[test]
    fn geometry_keeps_aspect_and_size() {
        for &(w, h, cols) in &[(6000u32, 4000u32, 200u32), (1080, 1920, 400), (800, 600, 1000)] {
            let g = geometry(w, h, cols, 1.7, 1);
            assert!(g.out_w() >= w, "output must not be smaller than the photo");
            let src = w as f64 / h as f64;
            let out = g.out_w() as f64 / g.out_h() as f64;
            assert!((src / out - 1.0).abs() < 0.01, "aspect drifted: {src} vs {out}");
        }
    }

    #[test]
    fn photo_style_preserves_average_colour() {
        let face = Typeface::builtin();
        let chars = face.resolve_chars(" .:-=+*#%@");
        let set = GlyphSet::new(&face, &chars, 0.5);
        for srgb in [[200u8, 120, 40], [30, 60, 90], [128, 128, 128], [250, 250, 250]] {
            let src = flat_source(400, 300, srgb);
            let geo = geometry(400, 300, 40, face.aspect, 2);
            let p = Params { style: Style::Photo, ..Params::default() };
            let grid = build_grid(&src, &face, &set, geo, &p);
            let got = mean_linear(&render_full(&grid));
            let want = srgb_to_linear(srgb);
            for k in 0..3 {
                assert!((got[k] - want[k]).abs() < 0.02, "{srgb:?}: {got:?} vs {want:?}");
            }
        }
    }

    #[test]
    fn brighter_cells_get_more_ink() {
        let face = Typeface::builtin();
        let chars = face.resolve_chars(" .:-=+*#%@");
        let set = GlyphSet::new(&face, &chars, 0.5);
        let geo = geometry(300, 300, 30, face.aspect, 1);
        let p = Params { style: Style::Mono, ..Params::default() };
        let ink = |v: u8| {
            let grid = build_grid(&flat_source(300, 300, [v, v, v]), &face, &set, geo, &p);
            set.coverage[grid.cells[0].glyph as usize]
        };
        assert_eq!(ink(0), 0.0);
        assert!(ink(90) < ink(170) && ink(170) < ink(255));
    }
}
