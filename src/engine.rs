//! The ASCII rendering engine.
//!
//! Pipeline: photo -> linear-light working copy -> per-cell samples -> best
//! matching glyph (by shape, not only brightness) + colours -> rasterised
//! image at any resolution. Everything here is independent of the UI.

use ab_glyph::{point, Font, FontArc, PxScale, ScaleFont};
use image::{imageops, DynamicImage, ImageBuffer, ImageEncoder, Rgb, RgbImage};
use std::borrow::Cow;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Each character cell is sampled on a 2 x 3 grid so glyphs can follow the
/// shapes inside the cell (edges, diagonals) instead of only its brightness.
const SUB_X: usize = 2;
const SUB_Y: usize = 3;
const DIMS: usize = SUB_X * SUB_Y;

pub const MIN_COLS: u32 = 30;
/// Finest setting. A photo may allow fewer: see [`max_cols`].
pub const MAX_COLS: u32 = 2400;
const MAX_ROWS: u32 = 4000;

/// Glyph cell width (px) an export aims for, so text is comfortably crisp.
const CELL_W: u32 = 10;
/// Smallest cell width an export may fall back to at the finest settings.
const MIN_CELL_W: u32 = 5;
const MAX_OUT_PIXELS: u64 = 100_000_000;
const MAX_OUT_SIDE: u32 = 30_000;

/// Pixel budget of the working copy of a photo.
const WORK_PIXELS: f64 = 12_000_000.0;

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

pub const BUILTIN_FONT: &str = "Hack (built-in)";

/// A font prepared for cell rendering.
#[derive(Clone)]
pub struct Typeface {
    pub name: String,
    pub id: u32,
    /// Where the font was loaded from; `None` for the built-in one.
    pub path: Option<PathBuf>,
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
        Self::from_font(BUILTIN_FONT.to_owned(), 0, None, font)
    }

    pub fn from_file(path: &Path, name: String, id: u32) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("Could not read font: {e}"))?;
        let font = FontArc::try_from_vec(bytes).map_err(|_| "Not a usable font file".to_owned())?;
        Ok(Self::from_font(name, id, Some(path.to_path_buf()), font))
    }

    fn from_font(name: String, id: u32, path: Option<PathBuf>, font: FontArc) -> Self {
        let scaled = font.as_scaled(PxScale::from(1.0));
        let mut advance = scaled.h_advance(font.glyph_id('M'));
        if !(0.2..=1.5).contains(&advance) {
            advance = 0.55;
        }
        // Slightly tighter than the font's natural line height: denser, more
        // image-like rows without clipping ascenders or descenders.
        let aspect = (0.9 / advance).clamp(1.5, 2.3);
        Self { name, id, path, font, advance, aspect }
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

/// The fonts a render can use: the built-in one, the monospace fonts found on
/// this computer, and any font files loaded since.
pub struct Faces {
    list: Vec<Typeface>,
    next_id: u32,
}

impl Faces {
    pub fn discover() -> Self {
        let mut faces = Self { list: vec![Typeface::builtin()], next_id: 1 };
        if let Some(windir) = std::env::var_os("WINDIR") {
            for (file, name) in [
                ("consola.ttf", "Consolas"),
                ("consolab.ttf", "Consolas Bold"),
                ("CascadiaMono.ttf", "Cascadia Mono"),
                ("cour.ttf", "Courier New"),
                ("courbd.ttf", "Courier New Bold"),
                ("lucon.ttf", "Lucida Console"),
            ] {
                let path = Path::new(&windir).join("Fonts").join(file);
                // A font that is not installed is simply not offered.
                let _ = faces.add(&path, name.to_owned());
            }
        }
        faces
    }

    pub fn list(&self) -> &[Typeface] {
        &self.list
    }

    fn add(&mut self, path: &Path, name: String) -> Result<usize, String> {
        let face = Typeface::from_file(path, name, self.next_id)?;
        self.next_id += 1;
        self.list.push(face);
        Ok(self.list.len() - 1)
    }

    /// Load a font file, named after the file. Returns its index in the list;
    /// a file that is already loaded is not loaded twice.
    pub fn add_file(&mut self, path: &Path) -> Result<usize, String> {
        if let Some(i) = self.list.iter().position(|f| f.path.as_deref() == Some(path)) {
            return Ok(i);
        }
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Custom font".to_owned());
        self.add(path, name)
    }

    /// Index of a font already in the list: the one from `file` if there is
    /// one, otherwise any font called `name`.
    pub fn index_of(&self, name: &str, file: Option<&Path>) -> Option<usize> {
        let exact = self.list.iter().position(|f| f.name == name && f.path.as_deref() == file);
        exact.or_else(|| self.list.iter().position(|f| f.name == name))
    }

    /// Index of the font called `name`, loading `file` if it is not in the
    /// list yet. Falls back to the built-in font, with a message saying so.
    pub fn resolve(&mut self, name: &str, file: Option<&Path>) -> (usize, Option<String>) {
        if let Some(i) = self.index_of(name, file) {
            return (i, None);
        }
        if let Some(i) = file.and_then(|path| self.add_file(path).ok()) {
            return (i, None);
        }
        (0, Some(format!("Font “{name}” is not available here; using the built-in font")))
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
        const KEPT: usize = 128;
        let mean = target.iter().sum::<f32>() / DIMS as f32;
        let mut kept = [0.0f32; KEPT];
        let mut best = 0;
        let mut best_d = f32::MAX;
        for i in 0..self.shape.len() {
            let d = self.distance(i, target, mean);
            if let Some(slot) = kept.get_mut(i) {
                *slot = d;
            }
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
            let d = kept.get(i).copied().unwrap_or_else(|| self.distance(i, target, mean));
            if d <= limit && count < near.len() {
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

type Linear16 = ImageBuffer<Rgb<u16>, Vec<u16>>;

/// A loaded photo, reduced to what the engine needs.
pub struct Source {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Linear-light working copies, each half the size of the one before.
    /// The first holds up to two samples per column at the finest setting;
    /// a render reads the smallest level that still has enough detail.
    levels: Vec<Linear16>,
}

impl Source {
    /// A source from a picture already in memory. Used for the built-in ones,
    /// which are small enough to be their own working copy.
    pub fn from_image(name: String, picture: &RgbImage) -> Self {
        Self::new(name, picture.width(), picture.height(), picture)
    }

    fn new(name: String, width: u32, height: u32, work: &RgbImage) -> Self {
        let table = decode_lut();
        let data: Vec<u16> = work
            .as_raw()
            .par_iter()
            .map(|&v| (table[v as usize] * 65535.0 + 0.5) as u16)
            .collect();
        let first = Linear16::from_raw(work.width(), work.height(), data)
            .expect("buffer matches the image dimensions");
        let mut levels = vec![first];
        loop {
            let last = levels.last().expect("at least one level");
            let (w, h) = last.dimensions();
            if w.min(h) < 128 {
                break;
            }
            let half = imageops::thumbnail(last, w.div_ceil(2), h.div_ceil(2));
            levels.push(half);
        }
        Self { name, width, height, levels }
    }

    /// Smallest level that is at least `w` x `h`, or the largest one.
    fn level_for(&self, w: u32, h: u32) -> &Linear16 {
        self.levels
            .iter()
            .rev()
            .find(|l| l.width() >= w && l.height() >= h)
            .unwrap_or(&self.levels[0])
    }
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
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "photo".to_owned());

    let by_width = (MAX_COLS * SUB_X as u32) as f64 / width as f64;
    let by_area = (WORK_PIXELS / (width as f64 * height as f64)).sqrt();
    let work = shrink(&full, by_width.min(by_area));
    let source = Source::new(name, width, height, &work);
    drop(work);

    let preview = shrink(&full, max_preview_side as f64 / width.max(height) as f64).into_owned();
    Ok((source, preview))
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

/// The source pixels (and their weights) that feed one output coordinate.
struct Taps {
    start: usize,
    weights: Vec<f32>,
}

/// Triangle-filter taps for resizing `src` samples to `dst` samples: plain
/// linear interpolation when enlarging, a wider area average when reducing.
fn filter_taps(src: usize, dst: usize) -> Vec<Taps> {
    let ratio = src as f32 / dst as f32;
    let support = ratio.max(1.0);
    (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * ratio - 0.5;
            let nearest = (center.round().max(0.0) as usize).min(src - 1);
            let first = ((center - support).ceil().max(0.0) as usize).min(nearest);
            let last = ((center + support).floor().max(0.0) as usize).clamp(nearest, src - 1);
            let mut weights: Vec<f32> = (first..=last)
                .map(|j| (1.0 - (j as f32 - center).abs() / support).max(0.0))
                .collect();
            let sum: f32 = weights.iter().sum();
            if sum > 0.0 {
                weights.iter_mut().for_each(|w| *w /= sum);
                Taps { start: first, weights }
            } else {
                Taps { start: nearest, weights: vec![1.0] }
            }
        })
        .collect()
}

/// Resize a working copy to `w` x `h` linear RGB samples (0..=1), in parallel.
fn resample(level: &Linear16, w: usize, h: usize) -> Vec<f32> {
    let src_w = level.width() as usize;
    let src = level.as_raw();
    let xs = filter_taps(src_w, w);
    let ys = filter_taps(level.height() as usize, h);
    let mut out = vec![0.0f32; w * h * 3];
    out.par_chunks_mut(w * 3).zip(ys.par_iter()).for_each(|(row, ty)| {
        for (px, tx) in row.chunks_exact_mut(3).zip(&xs) {
            let mut sum = [0.0f32; 3];
            for (dy, &wy) in ty.weights.iter().enumerate() {
                let base = ((ty.start + dy) * src_w + tx.start) * 3;
                let line = &src[base..base + tx.weights.len() * 3];
                let mut line_sum = [0.0f32; 3];
                for (p, &wx) in line.chunks_exact(3).zip(&tx.weights) {
                    for k in 0..3 {
                        line_sum[k] += p[k] as f32 * wx;
                    }
                }
                for k in 0..3 {
                    sum[k] += line_sum[k] * wy;
                }
            }
            for k in 0..3 {
                px[k] = sum[k] / 65535.0;
            }
        }
    });
    out
}

/// Scale an image down by `factor`; factors of 1 and above leave it untouched.
fn shrink(img: &RgbImage, factor: f64) -> Cow<'_, RgbImage> {
    if factor >= 1.0 {
        return Cow::Borrowed(img);
    }
    let (w, h) = img.dimensions();
    let nw = ((w as f64 * factor).round() as u32).max(1);
    let nh = ((h as f64 * factor).round() as u32).max(1);
    Cow::Owned(imageops::thumbnail(img, nw, nh))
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

impl Geometry {
    fn new(src_w: u32, src_h: u32, cols: u32, cw: u32, aspect: f32) -> Self {
        let ch = ((cw as f32 * aspect).round() as u32).max(1);
        let rows = (cols as f64 * cw as f64 * src_h as f64 / (src_w as f64 * ch as f64))
            .round()
            .max(1.0) as u32;
        Self { cols, rows, cw, ch }
    }

    fn within_limits(&self) -> bool {
        let (w, h) = (self.out_w() as u64, self.out_h() as u64);
        w * h <= MAX_OUT_PIXELS
            && w <= MAX_OUT_SIDE as u64
            && h <= MAX_OUT_SIDE as u64
            && self.rows <= MAX_ROWS
    }
}

/// Finest setting a photo supports: at most one character per pixel (more
/// would be invented detail), and no more than still exports within the
/// output limits with legible glyphs.
pub fn max_cols(src_w: u32, src_h: u32, aspect: f32) -> u32 {
    let fits = |cols| Geometry::new(src_w, src_h, cols, MIN_CELL_W, aspect).within_limits();
    let (mut lo, mut hi) = (1, MAX_COLS.min(src_w.max(MIN_COLS)));
    if fits(hi) {
        return hi;
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// Lay out `cols` characters across a `src_w` x `src_h` photo.
///
/// The output is never smaller than the photo. Glyph cells are `CELL_W` px
/// wide or more (times `scale`), shrinking towards `MIN_CELL_W` only when the
/// render would otherwise exceed the output limits.
pub fn geometry(src_w: u32, src_h: u32, cols: u32, aspect: f32, scale: u32) -> Geometry {
    let cols = cols.clamp(1, max_cols(src_w, src_h, aspect));
    let mut cw = ((src_w as f32 / cols as f32).ceil() as u32).max(CELL_W) * scale.max(1);
    loop {
        let geo = Geometry::new(src_w, src_h, cols, cw, aspect);
        if geo.within_limits() || cw <= MIN_CELL_W {
            return geo;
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

/// Named gradient maps: dark tones take the first colour, light tones the
/// last. Every gradient gets steadily lighter, so the photo keeps its shading.
pub const GRADIENTS: &[(&str, &[[u8; 3]])] = &[
    ("Synthwave", &[[13, 2, 33], [84, 19, 136], [217, 3, 104], [255, 138, 91], [255, 233, 168]]),
    ("Cyber", &[[4, 8, 30], [150, 30, 160], [255, 70, 170], [60, 220, 240], [225, 255, 250]]),
    ("Matrix", &[[0, 10, 2], [0, 90, 30], [0, 220, 90], [200, 255, 215]]),
    ("Thermal", &[[0, 0, 4], [59, 15, 112], [182, 54, 121], [251, 136, 97], [252, 253, 191]]),
    ("Ice", &[[2, 6, 23], [30, 58, 138], [56, 189, 248], [240, 249, 255]]),
    ("Sunset", &[[26, 11, 46], [123, 45, 142], [242, 84, 91], [247, 178, 103], [255, 243, 214]]),
    ("Amber", &[[13, 6, 0], [122, 59, 0], [255, 164, 28], [255, 240, 201]]),
    ("Forest", &[[4, 19, 10], [31, 95, 58], [155, 214, 124], [244, 255, 217]]),
];

/// Colour treatment applied to the photo before it is turned into glyphs.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    /// The photo's own colours.
    None,
    Grayscale,
    Sepia,
    /// Index into [`GRADIENTS`].
    Gradient(usize),
    /// Two-colour gradient map using `Params::duotone`.
    Duotone,
}

impl Filter {
    /// Every filter, in display order.
    pub fn all() -> Vec<Filter> {
        let mut all = vec![Filter::None, Filter::Grayscale, Filter::Sepia];
        all.extend((0..GRADIENTS.len()).map(Filter::Gradient));
        all.push(Filter::Duotone);
        all
    }

    pub fn label(self) -> &'static str {
        match self {
            Filter::None => "Original",
            Filter::Grayscale => "B&W",
            Filter::Sepia => "Sepia",
            Filter::Gradient(i) => GRADIENTS[i].0,
            Filter::Duotone => "Duotone",
        }
    }

    /// Look a filter up by its label, ignoring case (`"bw"` also means B&W).
    pub fn from_name(name: &str) -> Option<Filter> {
        let wanted = name.to_ascii_lowercase();
        if wanted == "bw" || wanted == "none" {
            return Some(if wanted == "bw" { Filter::Grayscale } else { Filter::None });
        }
        Filter::all().into_iter().find(|f| f.label().to_ascii_lowercase() == wanted)
    }

    /// Colours (dark to light, sRGB) that represent the filter, e.g. for a swatch.
    pub fn swatch(self, duotone: [[u8; 3]; 2]) -> Vec<[u8; 3]> {
        match self {
            Filter::None => vec![[66, 99, 235], [224, 49, 98], [250, 176, 5], [64, 192, 87]],
            Filter::Grayscale => vec![[0, 0, 0], [255, 255, 255]],
            Filter::Sepia => vec![[20, 14, 8], [140, 110, 76], [255, 240, 206]],
            Filter::Gradient(i) => GRADIENTS[i].1.to_vec(),
            Filter::Duotone => duotone.to_vec(),
        }
    }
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
    /// Colour filter (ignored by `Style::Mono`, which has one ink colour).
    pub filter: Filter,
    /// 0..=1: blend between the photo's colours and the filtered ones.
    pub filter_strength: f32,
    /// Shadow and highlight colour of `Filter::Duotone` (sRGB).
    pub duotone: [[u8; 3]; 2],
    /// -180..=180 degrees around the colour wheel.
    pub hue: f32,
    /// -1..=1: cooler (blue) to warmer (orange).
    pub warmth: f32,
    /// Tone steps per channel; below 2 leaves tones continuous.
    pub posterize: u32,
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
            filter: Filter::None,
            filter_strength: 1.0,
            duotone: [[24, 12, 64], [255, 214, 130]],
            hue: 0.0,
            warmth: 0.0,
            posterize: 1,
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

/// Linear light <-> the perceptual space the adjustments work in.
#[inline]
fn to_perceptual(v: f32) -> f32 {
    v.max(0.0).powf(1.0 / 2.2)
}

#[inline]
fn to_linear(v: f32) -> f32 {
    v.clamp(0.0, 1.0).powf(2.2)
}

enum ColorMap {
    None,
    Grayscale,
    Sepia,
    /// Evenly spaced gradient stops, dark to light.
    Stops(Vec<[f32; 3]>),
}

/// Tone and colour adjustments, applied to every sample of the photo.
struct Grade {
    brightness: f32,
    contrast: f32,
    saturation: f32,
    invert: bool,
    /// Hue rotation matrix.
    hue: Option<[[f32; 3]; 3]>,
    warmth: f32,
    map: ColorMap,
    strength: f32,
    /// Posterize steps, 0 when off.
    steps: f32,
    neutral: bool,
}

impl Grade {
    fn new(p: &Params) -> Self {
        let contrast = if p.contrast >= 0.0 { 1.0 + p.contrast * 2.0 } else { 1.0 + p.contrast };
        // A single ink colour cannot show colour treatments.
        let colourful = p.style != Style::Mono;
        let strength = p.filter_strength.clamp(0.0, 1.0);
        let stops = |colors: &[[u8; 3]]| {
            ColorMap::Stops(colors.iter().map(|&c| srgb_to_linear(c).map(to_perceptual)).collect())
        };
        let map = match p.filter {
            _ if !colourful || strength == 0.0 => ColorMap::None,
            Filter::None => ColorMap::None,
            Filter::Grayscale => ColorMap::Grayscale,
            Filter::Sepia => ColorMap::Sepia,
            Filter::Gradient(i) => stops(GRADIENTS[i.min(GRADIENTS.len() - 1)].1),
            Filter::Duotone => stops(&p.duotone),
        };
        let hue = (colourful && p.hue != 0.0).then(|| hue_rotation(p.hue));
        let warmth = if colourful { p.warmth.clamp(-1.0, 1.0) } else { 0.0 };
        let steps = if p.posterize >= 2 { p.posterize.min(64) as f32 } else { 0.0 };
        let neutral = p.brightness == 0.0
            && contrast == 1.0
            && p.saturation == 1.0
            && !p.invert
            && hue.is_none()
            && warmth == 0.0
            && matches!(map, ColorMap::None)
            && steps == 0.0;
        Self {
            brightness: p.brightness * 0.5,
            contrast,
            saturation: p.saturation,
            invert: p.invert,
            hue,
            warmth,
            map,
            strength,
            steps,
            neutral,
        }
    }

    /// Linear in, linear out; adjustments happen in a perceptual space.
    fn apply(&self, c: [f32; 3]) -> [f32; 3] {
        if self.neutral {
            return c;
        }
        let mut g = c.map(to_perceptual);
        if self.invert {
            g = g.map(|v| 1.0 - v);
        }
        g = g.map(|v| ((v - 0.5) * self.contrast + 0.5 + self.brightness).clamp(0.0, 1.0));
        let l = luma(g);
        g = g.map(|v| (l + (v - l) * self.saturation).clamp(0.0, 1.0));
        if let Some(m) = &self.hue {
            g = [0, 1, 2].map(|r| (m[r][0] * g[0] + m[r][1] * g[1] + m[r][2] * g[2]).clamp(0.0, 1.0));
        }
        if self.warmth != 0.0 {
            g[0] = (g[0] * (1.0 + 0.18 * self.warmth)).clamp(0.0, 1.0);
            g[2] = (g[2] * (1.0 - 0.18 * self.warmth)).clamp(0.0, 1.0);
        }
        let mapped = match &self.map {
            ColorMap::None => None,
            ColorMap::Grayscale => Some([luma(g); 3]),
            ColorMap::Sepia => Some([
                (0.393 * g[0] + 0.769 * g[1] + 0.189 * g[2]).min(1.0),
                (0.349 * g[0] + 0.686 * g[1] + 0.168 * g[2]).min(1.0),
                (0.272 * g[0] + 0.534 * g[1] + 0.131 * g[2]).min(1.0),
            ]),
            ColorMap::Stops(stops) => Some(sample_gradient(stops, luma(g))),
        };
        if let Some(m) = mapped {
            g = [0, 1, 2].map(|k| g[k] + (m[k] - g[k]) * self.strength);
        }
        if self.steps > 0.0 {
            let n = self.steps - 1.0;
            g = g.map(|v| (v * n).round() / n);
        }
        g.map(to_linear)
    }
}

/// Colour at position `t` (0..=1) along evenly spaced gradient stops.
fn sample_gradient(stops: &[[f32; 3]], t: f32) -> [f32; 3] {
    match stops {
        [] => [t; 3],
        [only] => *only,
        _ => {
            let pos = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
            let i = (pos as usize).min(stops.len() - 2);
            let f = pos - i as f32;
            [0, 1, 2].map(|k| stops[i][k] + (stops[i + 1][k] - stops[i][k]) * f)
        }
    }
}

/// Matrix that rotates hue by `degrees` while keeping brightness.
fn hue_rotation(degrees: f32) -> [[f32; 3]; 3] {
    let (s, c) = degrees.to_radians().sin_cos();
    [
        [0.213 + c * 0.787 - s * 0.213, 0.715 - c * 0.715 - s * 0.715, 0.072 - c * 0.072 + s * 0.928],
        [0.213 - c * 0.213 + s * 0.143, 0.715 + c * 0.285 + s * 0.140, 0.072 - c * 0.072 - s * 0.283],
        [0.213 - c * 0.213 - s * 0.787, 0.715 - c * 0.715 + s * 0.715, 0.072 + c * 0.928 + s * 0.072],
    ]
}

/// Turn the photo into a character grid.
pub fn build_grid(src: &Source, face: &Typeface, set: &GlyphSet, geo: Geometry, p: &Params) -> Grid {
    let cols = geo.cols as usize;
    let rows = geo.rows as usize;
    let (sw, sh) = (cols * SUB_X, rows * SUB_Y);
    let samples = resample(src.level_for(sw as u32, sh as u32), sw, sh);
    let px = &samples;

    let grade = Grade::new(p);
    let edge_gain = 1.0 + p.edge.max(0.0);
    let density_exp = 1.0 / p.density.clamp(0.2, 4.0);
    // Ink density curve; the common neutral setting skips the power function.
    let dense = |t: f32| if density_exp == 1.0 { t } else { t.powf(density_exp) };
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
                    let s = grade.apply([px[i], px[i + 1], px[i + 2]]);
                    for k in 0..3 {
                        avg[k] += s[k] / DIMS as f32;
                    }
                    light[sy * SUB_X + sx] = to_perceptual(luma(s));
                }
            }

            // A little ordered noise blends neighbouring glyph levels, so smooth
            // gradients do not break into bands of one repeated character.
            let noise = (52.982_918 * (0.067_110_56 * c as f32 + 0.005_837_15 * r as f32).fract())
                .fract()
                - 0.5;
            let mean = light.iter().sum::<f32>() / DIMS as f32;
            // Ink amount this cell asks for, before noise and glyph rounding.
            let wanted = dense(if dark_ink { 1.0 - mean } else { mean });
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
                target[k] = (dense(t) + boost).min(1.0);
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
                            for (k, out) in px.iter_mut().enumerate() {
                                *out = encode(lut, cell.bg[k] + (cell.fg[k] - cell.bg[k]) * t);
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
        Source::new("flat".into(), w, h, &RgbImage::from_pixel(w, h, Rgb(srgb)))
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
        for &(w, h, cols) in &[(6000u32, 4000u32, 200u32), (1080, 1920, 400), (800, 600, 800)] {
            let g = geometry(w, h, cols, 1.7, 1);
            assert_eq!(g.cols, cols);
            assert!(g.out_w() >= w, "output must not be smaller than the photo");
            let src = w as f64 / h as f64;
            let out = g.out_w() as f64 / g.out_h() as f64;
            assert!((src / out - 1.0).abs() < 0.01, "aspect drifted: {src} vs {out}");
        }
    }

    #[test]
    fn finest_setting_stays_within_output_limits() {
        let shapes = [(6000u32, 4000u32), (4000, 6000), (1080, 1920), (3840, 2160), (500, 500), (300, 9000), (9000, 300)];
        for &(w, h) in &shapes {
            let most = max_cols(w, h, 1.74);
            assert!((1..=MAX_COLS).contains(&most));
            assert!(most <= w.max(MIN_COLS), "{w}x{h}: more characters than pixels");
            for scale in 1..=4 {
                let g = geometry(w, h, MAX_COLS, 1.74, scale);
                assert_eq!(g.cols, most, "{w}x{h}: finest setting should be reachable");
                assert!(g.within_limits(), "{w}x{h} at {scale}x exceeds limits: {g:?}");
                assert!(g.cw >= MIN_CELL_W, "{w}x{h}: glyphs too small to read: {g:?}");
            }
        }
        assert_eq!(max_cols(6000, 4000, 1.74), MAX_COLS, "a 3:2 photo supports the finest setting");
        assert_eq!(max_cols(1920, 1080, 1.74), 1920, "one character per pixel at most");
    }

    #[test]
    fn smaller_working_copies_give_the_same_render() {
        // A smooth gradient must look the same whichever pyramid level is read.
        let img = RgbImage::from_fn(1600, 1200, |x, y| Rgb([(x / 7) as u8, (y / 5) as u8, 128]));
        let src = Source::new("gradient".into(), 1600, 1200, &img);
        assert!(src.levels.len() >= 3);
        let face = Typeface::builtin();
        let set = GlyphSet::new(&face, &face.resolve_chars(" .:-=+*#%@"), 0.5);
        let geo = geometry(1600, 1200, 60, face.aspect, 1);
        let p = Params { style: Style::Photo, ..Params::default() };
        let from_pyramid = mean_linear(&render_full(&build_grid(&src, &face, &set, geo, &p)));
        let full_only = Source { levels: vec![src.levels[0].clone()], ..flat_source(1600, 1200, [0; 3]) };
        let from_full = mean_linear(&render_full(&build_grid(&full_only, &face, &set, geo, &p)));
        for k in 0..3 {
            assert!((from_pyramid[k] - from_full[k]).abs() < 0.004, "{from_pyramid:?} vs {from_full:?}");
        }
    }

    #[test]
    fn resampling_is_exact() {
        // A flat image stays flat at any size.
        let flat = Linear16::from_pixel(37, 23, Rgb([1000, 30000, 65535]));
        for (w, h) in [(5, 3), (37, 23), (120, 90)] {
            for px in resample(&flat, w, h).chunks_exact(3) {
                let want = [1000.0, 30000.0, 65535.0].map(|v: f32| v / 65535.0);
                for k in 0..3 {
                    assert!((px[k] - want[k]).abs() < 1e-5, "{w}x{h}: {px:?}");
                }
            }
        }
        // Same size in, same size out: every sample is returned unchanged.
        let ramp = Linear16::from_fn(16, 8, |x, y| Rgb([(x * 4000) as u16, (y * 8000) as u16, 7]));
        let same = resample(&ramp, 16, 8);
        for (got, want) in same.iter().zip(ramp.as_raw()) {
            assert!((got - *want as f32 / 65535.0).abs() < 1e-6);
        }
        // Halving a horizontal ramp keeps it a ramp with the same average.
        let half = resample(&ramp, 8, 8);
        let mean = |v: &[f32]| v.iter().step_by(3).sum::<f32>() / (v.len() / 3) as f32;
        assert!((mean(&half) - mean(&same)).abs() < 2e-3);
        assert!(half.chunks_exact(3).take(8).map(|p| p[0]).collect::<Vec<_>>().windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn filters_behave() {
        let colour = [0.6, 0.2, 0.05];
        let graded = |p: Params| Grade::new(&p).apply(colour);
        let base = Params { style: Style::Photo, ..Params::default() };

        // No filter and zero strength both leave colours untouched.
        assert_eq!(graded(base.clone()), colour);
        let off = graded(Params { filter: Filter::Sepia, filter_strength: 0.0, ..base.clone() });
        assert_eq!(off, colour);

        // Grayscale removes colour but keeps brightness.
        let gray = graded(Params { filter: Filter::Grayscale, ..base.clone() });
        assert!((gray[0] - gray[1]).abs() < 1e-6 && (gray[1] - gray[2]).abs() < 1e-6);
        let before = luma(colour.map(to_perceptual));
        assert!((to_perceptual(gray[0]) - before).abs() < 1e-4);

        // Gradient maps send black to the first stop and white to the last.
        for (i, (name, stops)) in GRADIENTS.iter().enumerate() {
            let grade = Grade::new(&Params { filter: Filter::Gradient(i), ..base.clone() });
            let (first, last) = (srgb_to_linear(stops[0]), srgb_to_linear(stops[stops.len() - 1]));
            let (dark, light) = (grade.apply([0.0; 3]), grade.apply([1.0; 3]));
            for k in 0..3 {
                assert!((dark[k] - first[k]).abs() < 1e-3, "{name}: black maps to {dark:?}");
                assert!((light[k] - last[k]).abs() < 1e-3, "{name}: white maps to {light:?}");
            }
            // ...and get steadily lighter in between, so shading survives.
            let lightness: Vec<f32> = stops.iter().map(|&c| luma(srgb_to_linear(c))).collect();
            assert!(lightness.windows(2).all(|w| w[0] < w[1]), "{name} is not dark-to-light");
        }

        // Mono has one ink colour, so colour filters are ignored there.
        let mono = graded(Params { style: Style::Mono, filter: Filter::Gradient(0), hue: 90.0, ..base.clone() });
        assert_eq!(mono, colour);

        // Posterize leaves at most `n` distinct levels.
        let grade = Grade::new(&Params { posterize: 4, ..base.clone() });
        let mut levels: Vec<u32> = (0..=100)
            .map(|i| (to_perceptual(grade.apply([i as f32 / 100.0; 3])[0]) * 1000.0).round() as u32)
            .collect();
        levels.dedup();
        assert_eq!(levels.len(), 4);

        // Every filter can be found again by its label.
        for f in Filter::all() {
            assert_eq!(Filter::from_name(f.label()), Some(f));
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
