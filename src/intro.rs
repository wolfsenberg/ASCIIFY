//! The opening: the app's name assembles itself out of characters, holds for
//! a moment and gives way to the window behind it. Any click or key skips it.

use crate::engine::{self, GlyphSet, Params, Source, Style, Typeface};
use crate::ui::{BLACK, WHITE};
use eframe::egui::{
    self, pos2, vec2, Align2, Area, Color32, Event, FontId, Id, Order, Rect, Sense, Stroke,
};
use image::{Rgb, RgbImage};

const NAME: &str = "ASCIIFY";
const COLS: u32 = 98;

/// Seconds: when the last character has settled, when the name starts to
/// leave, and how long leaving takes.
const SETTLED: f32 = 1.15;
const LEAVE: f32 = 1.75;
const LEAVING: f32 = 0.55;

/// What a cell flickers through before it settles.
const NOISE: &[u8] = b".:-=+*#%@/\\<>01";

pub struct Intro {
    /// The name as the engine draws it, one row after the other.
    cells: Vec<char>,
    cols: usize,
    /// Height of a cell relative to its width.
    aspect: f32,
    time: f32,
}

/// A steady pseudo-random number in 0..1 for a cell.
fn chance(a: usize, b: usize) -> f32 {
    let mut h = (a as u32).wrapping_mul(0x9E37_79B1) ^ (b as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 / u32::MAX as f32
}

impl Intro {
    pub fn new() -> Self {
        let face = Typeface::builtin();
        // Write the name as a picture, then let the engine turn it into
        // characters like any photo.
        let cw = 84;
        let ch = face.cell_h(cw);
        let mut picture = RgbImage::new((cw * NAME.len()) as u32, ch as u32);
        let mut mask = vec![0u8; cw * ch];
        for (i, letter) in NAME.chars().enumerate() {
            face.raster(letter, cw, ch, 1.0, &mut mask);
            for (at, &ink) in mask.iter().enumerate() {
                picture.put_pixel((i * cw + at % cw) as u32, (at / cw) as u32, Rgb([ink; 3]));
            }
        }
        let geo = engine::geometry(picture.width(), picture.height(), COLS, face.aspect, 1);
        let source = Source::from_image(String::new(), &picture);
        let params = Params { style: Style::Mono, ..Params::default() };
        let chars = face.resolve_chars(&(' '..='~').collect::<String>());
        let set = GlyphSet::new(&face, &chars, params.weight);
        let grid = engine::build_grid(&source, &face, &set, geo, &params);
        let cells = grid.cells.iter().map(|cell| grid.chars[cell.glyph as usize]).collect();
        Self { cells, cols: geo.cols as usize, aspect: face.aspect, time: 0.0 }
    }

    /// Draw the next frame over the whole window. Returns whether it is over.
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        let (dt, skip) = ctx.input(|i| {
            let skip = i.events.iter().any(|e| {
                matches!(e, Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. })
            });
            (i.unstable_dt, skip || !i.raw.dropped_files.is_empty())
        });
        // A slow first frame must not swallow the beginning.
        self.time += dt.min(0.05);
        if skip {
            self.time = self.time.max(LEAVE);
        }
        let leaving = ((self.time - LEAVE) / LEAVING).clamp(0.0, 1.0);
        if leaving >= 1.0 {
            return true;
        }
        ctx.request_repaint();

        let screen = ctx.content_rect();
        Area::new(Id::new("intro")).order(Order::Foreground).fixed_pos(screen.min).constrain(false).fade_in(false).show(
            ctx,
            |ui| {
                // Takes the clicks, so that skipping does not press a button.
                let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::CLICK | Sense::DRAG);
                // The name clears first, then the window shows through, so
                // that the two are never read on top of each other.
                let clearing = (leaving / 0.5).min(1.0);
                let lifting = ((leaving - 0.45) / 0.55).max(0.0);
                let backdrop = 1.0 - lifting * lifting * (3.0 - 2.0 * lifting);
                ui.painter().rect_filled(rect, 0.0, BLACK.gamma_multiply(backdrop));
                self.paint(ui.painter(), rect, clearing);
            },
        );
        false
    }

    fn paint(&self, painter: &egui::Painter, screen: Rect, leaving: f32) {
        let rows = self.cells.len() / self.cols;
        let cell_w = (screen.width() * 0.8 / self.cols as f32).min(9.0);
        let cell = vec2(cell_w, cell_w * self.aspect);
        let size = vec2(cell.x * self.cols as f32, cell.y * rows as f32);
        let name = Rect::from_center_size(screen.center() - vec2(0.0, 16.0), size);
        // The built-in font is 0.6 times as wide as it is high.
        let font = FontId::monospace(cell.x / 0.6);
        let tick = (self.time * 22.0) as usize;

        for (i, &settled) in self.cells.iter().enumerate() {
            let (col, row) = (i % self.cols, i / self.cols);
            let luck = chance(col, row);
            // The name settles from left to right, with a ragged edge.
            let due = 0.28 + (SETTLED - 0.45) * col as f32 / self.cols as f32 + 0.17 * luck;
            let starts = due - 0.28;
            if self.time < starts || luck < leaving * 1.1 {
                continue;
            }
            let (glyph, light) = if self.time >= due {
                // Arrives bright, then rests a little darker.
                let rest = ((self.time - due) / 0.35).min(1.0);
                (settled, 255.0 - 27.0 * rest)
            } else if settled != ' ' || luck < 0.3 {
                let pick = chance(i, tick + (luck * 7.0) as usize);
                let near = (self.time - starts) / 0.28;
                (NOISE[(pick * (NOISE.len() - 1) as f32) as usize] as char, 50.0 + 90.0 * near)
            } else {
                continue;
            };
            if glyph == ' ' {
                continue;
            }
            let at = name.min + vec2((col as f32 + 0.5) * cell.x, (row as f32 + 0.5) * cell.y);
            painter.text(at, Align2::CENTER_CENTER, glyph, font.clone(), Color32::from_gray(light as u8));
        }

        let fade = 1.0 - leaving;
        let line_y = name.bottom() + 20.0;
        let done = (self.time / SETTLED).clamp(0.0, 1.0);
        let done = 1.0 - (1.0 - done).powi(2);
        let span = name.width().min(screen.width() * 0.8);
        let x = name.center().x - span / 2.0;
        painter.hline(x..=x + span, line_y, Stroke::new(1.0, Color32::from_gray(52).gamma_multiply(fade)));
        painter.hline(x..=x + span * done, line_y, Stroke::new(1.0, WHITE.gamma_multiply(fade)));
        let words = ((self.time - 0.55) / 0.4).clamp(0.0, 1.0) * fade;
        painter.text(
            pos2(name.center().x, line_y + 26.0),
            Align2::CENTER_CENTER,
            "Turn photos into characters",
            FontId::proportional(14.0),
            Color32::from_gray(176).gamma_multiply(words),
        );
    }
}
