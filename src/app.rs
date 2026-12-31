//! The desktop UI: controls on the left, live zoomable preview on the right.

use crate::engine::{
    self, Atlas, Filter, Geometry, GlyphSet, Grid, ImageFormat, Params, Source, Style, Typeface,
};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Id, Key,
    Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

// ---------------------------------------------------------------- theme --

const BG: Color32 = Color32::from_rgb(8, 9, 10);
const PANEL: Color32 = Color32::from_rgb(16, 17, 20);
const SURFACE: Color32 = Color32::from_rgb(27, 29, 34);
const SURFACE_HOVER: Color32 = Color32::from_rgb(38, 41, 48);
const LINE: Color32 = Color32::from_rgb(44, 47, 55);
const TEXT: Color32 = Color32::from_rgb(222, 224, 228);
const MUTED: Color32 = Color32::from_rgb(128, 134, 145);
const ACCENT: Color32 = Color32::from_rgb(200, 245, 90);
const ACCENT_DIM: Color32 = Color32::from_rgb(62, 78, 26);
const ON_ACCENT: Color32 = Color32::from_rgb(14, 18, 6);

fn apply_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = SURFACE;
    v.window_stroke = Stroke::new(1.0, LINE);
    v.extreme_bg_color = Color32::from_rgb(10, 11, 13);
    v.faint_bg_color = SURFACE;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    let radius = CornerRadius::same(6);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = radius;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::NONE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.hovered.bg_fill = SURFACE_HOVER;
    v.widgets.hovered.weak_bg_fill = SURFACE_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, MUTED);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.active.bg_fill = SURFACE_HOVER;
    v.widgets.active.weak_bg_fill = SURFACE_HOVER;
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    v.widgets.open.bg_fill = SURFACE_HOVER;
    v.widgets.open.weak_bg_fill = SURFACE_HOVER;
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 7.0);
        s.spacing.button_padding = vec2(10.0, 6.0);
        s.spacing.interact_size.y = 26.0;
        s.spacing.slider_rail_height = 5.0;
        use egui::{FontFamily::*, TextStyle};
        s.text_styles.insert(TextStyle::Body, FontId::new(13.5, Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(13.5, Proportional));
        s.text_styles.insert(TextStyle::Small, FontId::new(11.0, Proportional));
        s.text_styles.insert(TextStyle::Monospace, FontId::new(12.5, Monospace));
    });
}

/// Window icon: an "@" on a dark tile.
pub fn icon() -> egui::IconData {
    let size = 64usize;
    let face = Typeface::builtin();
    let cw = 36usize;
    let ch = face.cell_h(cw);
    let mut mask = vec![0u8; cw * ch];
    face.raster('@', cw, ch, 0.6, &mut mask);
    let (ox, oy) = ((size - cw) / 2, size.saturating_sub(ch) / 2);
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let inside = x >= ox && x < ox + cw && y >= oy && y < oy + ch;
            let a = if inside { mask[(y - oy) * cw + (x - ox)] as f32 / 255.0 } else { 0.0 };
            let mix = |bg: u8, fg: u8| (bg as f32 + (fg as f32 - bg as f32) * a) as u8;
            let i = (y * size + x) * 4;
            rgba[i] = mix(PANEL.r(), ACCENT.r());
            rgba[i + 1] = mix(PANEL.g(), ACCENT.g());
            rgba[i + 2] = mix(PANEL.b(), ACCENT.b());
            rgba[i + 3] = 255;
        }
    }
    egui::IconData { rgba, width: size as u32, height: size as u32 }
}

// ------------------------------------------------------------- settings --

const CUSTOM_SET: usize = 7;

/// Character sets. With shape matching the order does not matter.
const CHARSETS: [(&str, &str); 8] = [
    ("Detailed · all 95 ASCII characters", ""),
    (
        "Classic ramp",
        " .'`^\",:;Il!i><~+_-?][}{1)(|\\/tfjrxnuvczXYUJCLQ0OZmwqpdbkhao*#MW&8%B@$",
    ),
    ("Minimal", " .:-=+*#%@"),
    ("Letters", " abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"),
    ("Digits", " 0123456789"),
    ("Binary", " 01"),
    ("Blocks", " ░▒▓█▀▄▌▐"),
    ("Custom…", ""),
];

#[derive(Clone, PartialEq)]
struct Settings {
    cols: u32,
    export_scale: u32,
    charset: usize,
    custom_chars: String,
    face: usize,
    params: Params,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cols: 400,
            export_scale: 1,
            charset: 0,
            custom_chars: " .:oO0@#".to_owned(),
            face: 0,
            params: Params { style: Style::Photo, ..Params::default() },
        }
    }
}

impl Settings {
    fn charset_text(&self) -> String {
        match self.charset {
            0 => (' '..='~').collect(),
            CUSTOM_SET => self.custom_chars.clone(),
            i => CHARSETS[i].1.to_owned(),
        }
    }
}

/// Everything that determines a render; a change means "recompute".
#[derive(Clone, PartialEq)]
struct Spec {
    source_id: u64,
    face_id: u32,
    chars: Vec<char>,
    geo: Geometry,
    params: Params,
}

// -------------------------------------------------------------- workers --

struct GridJob {
    generation: u64,
    source: Arc<Source>,
    face: Typeface,
    spec: Spec,
}

enum IoJob {
    Load { path: PathBuf, max_preview_side: u32 },
    Export { grid: Arc<Grid>, path: PathBuf, format: ImageFormat },
}

enum Msg {
    Loaded(Result<(Source, ColorImage), String>),
    Grid { generation: u64, grid: Arc<Grid> },
    Exported(Result<PathBuf, String>),
}

fn spawn_grid_worker(jobs: Receiver<GridJob>, out: Sender<Msg>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut cached: Option<(u32, Vec<char>, f32, GlyphSet)> = None;
        while let Ok(mut job) = jobs.recv() {
            // Only the newest request matters while a slider is being dragged.
            while let Ok(newer) = jobs.try_recv() {
                job = newer;
            }
            let (spec, weight) = (&job.spec, job.spec.params.weight);
            let reuse = matches!(&cached, Some((id, chars, w, _))
                if *id == spec.face_id && *chars == spec.chars && *w == weight);
            if !reuse {
                let set = GlyphSet::new(&job.face, &spec.chars, weight);
                cached = Some((spec.face_id, spec.chars.clone(), weight, set));
            }
            let set = &cached.as_ref().expect("glyph set was just built").3;
            let grid = engine::build_grid(&job.source, &job.face, set, spec.geo, &spec.params);
            if out.send(Msg::Grid { generation: job.generation, grid: Arc::new(grid) }).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
}

fn spawn_io_worker(jobs: Receiver<IoJob>, out: Sender<Msg>, ctx: egui::Context) {
    std::thread::spawn(move || {
        while let Ok(job) = jobs.recv() {
            let msg = match job {
                IoJob::Load { path, max_preview_side } => {
                    Msg::Loaded(engine::load_source(&path, max_preview_side).map(|(source, preview)| {
                        let size = [preview.width() as usize, preview.height() as usize];
                        (source, ColorImage::from_rgb(size, preview.as_raw()))
                    }))
                }
                IoJob::Export { grid, path, format } => {
                    let buf = engine::render_full(&grid);
                    Msg::Exported(engine::save_image(&buf, &path, format).map(|()| path))
                }
            };
            if out.send(msg).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
}

// ------------------------------------------------------------------ app --

struct View {
    /// 1.0 = whole image fits the canvas.
    zoom: f32,
    /// Image point at the canvas centre, normalised 0..=1.
    center: Vec2,
}

impl View {
    fn fit() -> Self {
        Self { zoom: 1.0, center: vec2(0.5, 0.5) }
    }
}

#[derive(Clone, Copy)]
enum Export {
    Png,
    Jpeg,
    TextFile,
    Clipboard,
}

enum Status {
    Idle(String),
    Working(String),
    Error(String),
}

pub struct App {
    faces: Vec<Typeface>,
    next_face_id: u32,
    settings: Settings,

    source: Option<Arc<Source>>,
    source_id: u64,
    source_dir: Option<PathBuf>,
    original: Option<TextureHandle>,

    grid: Option<Arc<Grid>>,
    geo: Option<Geometry>,
    last_spec: Option<Spec>,
    sent_generation: u64,
    shown_generation: u64,
    min_generation: u64,

    view: View,
    /// Screen points per output pixel when the image fits the canvas.
    fit_scale: f32,
    compare: bool,
    split: f32,
    texture: Option<TextureHandle>,
    texture_key: Option<(u64, [usize; 5])>,
    texture_cells: [usize; 4],
    atlases: HashMap<(u32, u64, usize, u32), Arc<Atlas>>,

    grid_jobs: Sender<GridJob>,
    io_jobs: Sender<IoJob>,
    inbox: Receiver<Msg>,
    loading: bool,
    exporting: bool,
    status: Status,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Option<PathBuf>) -> Self {
        apply_theme(&cc.egui_ctx);
        let (msg_tx, inbox) = channel();
        let (grid_jobs, grid_rx) = channel();
        let (io_jobs, io_rx) = channel();
        spawn_grid_worker(grid_rx, msg_tx.clone(), cc.egui_ctx.clone());
        spawn_io_worker(io_rx, msg_tx, cc.egui_ctx.clone());

        let mut faces = vec![Typeface::builtin()];
        let mut next_face_id = 1;
        for (file, name) in [
            ("consola.ttf", "Consolas"),
            ("consolab.ttf", "Consolas Bold"),
            ("CascadiaMono.ttf", "Cascadia Mono"),
            ("cour.ttf", "Courier New"),
            ("courbd.ttf", "Courier New Bold"),
            ("lucon.ttf", "Lucida Console"),
        ] {
            let Some(windir) = std::env::var_os("WINDIR") else { break };
            let path = Path::new(&windir).join("Fonts").join(file);
            if let Ok(face) = Typeface::from_file(&path, name.to_owned(), next_face_id) {
                faces.push(face);
                next_face_id += 1;
            }
        }

        let mut app = Self {
            faces,
            next_face_id,
            settings: Settings::default(),
            source: None,
            source_id: 0,
            source_dir: None,
            original: None,
            grid: None,
            geo: None,
            last_spec: None,
            sent_generation: 0,
            shown_generation: 0,
            min_generation: 0,
            view: View::fit(),
            fit_scale: 1.0,
            compare: false,
            split: 0.5,
            texture: None,
            texture_key: None,
            texture_cells: [0; 4],
            atlases: HashMap::new(),
            grid_jobs,
            io_jobs,
            inbox,
            loading: false,
            exporting: false,
            status: Status::Idle("Open a photo to begin".to_owned()),
        };
        if let Some(path) = initial {
            app.load(&cc.egui_ctx, path);
        }
        app
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let max_preview_side = ctx.input(|i| i.max_texture_side).clamp(1024, 4096) as u32;
        self.source_dir = path.parent().map(Path::to_path_buf);
        self.status = Status::Working(format!("Opening {}…", file_name(&path)));
        self.loading = true;
        let _ = self.io_jobs.send(IoJob::Load { path, max_preview_side });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new().set_title("Open a photo").add_filter(
            "Images",
            &["jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff"],
        );
        if let Some(dir) = &self.source_dir {
            dialog = dialog.set_directory(dir);
        }
        if let Some(path) = dialog.pick_file() {
            self.load(ctx, path);
        }
    }

    fn load_font_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Choose a font")
            .add_filter("Fonts", &["ttf", "otf"])
            .pick_file();
        let Some(path) = picked else { return };
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Custom font".to_owned());
        match Typeface::from_file(&path, name, self.next_face_id) {
            Ok(face) => {
                self.next_face_id += 1;
                self.faces.push(face);
                self.settings.face = self.faces.len() - 1;
            }
            Err(e) => self.status = Status::Error(e),
        }
    }

    fn save_path(&self, ext: &str, label: &str) -> Option<PathBuf> {
        let source = self.source.as_ref()?;
        let stem = Path::new(&source.name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "photo".to_owned());
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save ASCII render")
            .set_file_name(format!("{stem}-ascii.{ext}"))
            .add_filter(label, &[ext]);
        if let Some(dir) = &self.source_dir {
            dialog = dialog.set_directory(dir);
        }
        let mut path = dialog.save_file()?;
        if path.extension().is_none() {
            path.set_extension(ext);
        }
        Some(path)
    }

    fn export_image(&mut self, format: ImageFormat) {
        let Some(grid) = self.grid.clone() else { return };
        let (ext, label) = match format {
            ImageFormat::Png => ("png", "PNG image"),
            ImageFormat::Jpeg => ("jpg", "JPEG image"),
        };
        let Some(path) = self.save_path(ext, label) else { return };
        self.status = Status::Working(format!(
            "Saving {} × {} px…",
            grid.geo.out_w(),
            grid.geo.out_h()
        ));
        self.exporting = true;
        let _ = self.io_jobs.send(IoJob::Export { grid, path, format });
    }

    fn export_text(&mut self) {
        let Some(grid) = self.grid.clone() else { return };
        let Some(path) = self.save_path("txt", "Text file") else { return };
        self.status = match std::fs::write(&path, grid.to_text()) {
            Ok(()) => Status::Idle(format!("Saved {}", file_name(&path))),
            Err(e) => Status::Error(format!("Could not save text: {e}")),
        };
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.inbox.try_recv() {
            match msg {
                Msg::Loaded(Ok((source, preview))) => {
                    self.status = Status::Working("Rendering…".to_owned());
                    self.original = Some(ctx.load_texture("original", preview, TextureOptions::LINEAR));
                    self.source = Some(Arc::new(source));
                    self.source_id += 1;
                    self.grid = None;
                    self.last_spec = None;
                    self.min_generation = self.sent_generation + 1;
                    self.view = View::fit();
                    self.loading = false;
                }
                Msg::Loaded(Err(e)) => {
                    self.loading = false;
                    self.status = Status::Error(e);
                }
                Msg::Grid { generation, grid } => {
                    if generation >= self.min_generation && generation > self.shown_generation {
                        self.shown_generation = generation;
                        self.grid = Some(grid);
                        if !self.exporting && generation == self.sent_generation {
                            if let Status::Working(_) = self.status {
                                self.status = Status::Idle("Ready".to_owned());
                            }
                        }
                    }
                }
                Msg::Exported(result) => {
                    self.exporting = false;
                    self.status = match result {
                        Ok(path) => Status::Idle(format!("Saved {}", file_name(&path))),
                        Err(e) => Status::Error(e),
                    };
                }
            }
        }
    }

    /// Request a new render whenever anything that affects it has changed.
    fn sync(&mut self) {
        let Some(source) = self.source.clone() else {
            self.geo = None;
            return;
        };
        self.settings.face = self.settings.face.min(self.faces.len() - 1);
        let face = &self.faces[self.settings.face];
        let geo = engine::geometry(
            source.width,
            source.height,
            self.settings.cols,
            face.aspect,
            self.settings.export_scale,
        );
        self.geo = Some(geo);
        let spec = Spec {
            source_id: self.source_id,
            face_id: face.id,
            chars: face.resolve_chars(&self.settings.charset_text()),
            geo,
            params: self.settings.params.clone(),
        };
        if self.last_spec.as_ref() == Some(&spec) {
            return;
        }
        self.sent_generation += 1;
        let job = GridJob {
            generation: self.sent_generation,
            source,
            face: face.clone(),
            spec: spec.clone(),
        };
        self.last_spec = Some(spec);
        let _ = self.grid_jobs.send(job);
    }

    fn atlas(&mut self, grid: &Grid, cw: usize) -> Arc<Atlas> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        grid.chars.hash(&mut hasher);
        let key = (grid.face.id, hasher.finish(), cw, grid.weight.to_bits());
        if let Some(atlas) = self.atlases.get(&key) {
            return atlas.clone();
        }
        if self.atlases.len() > 48 {
            self.atlases.clear();
        }
        let atlas = Arc::new(Atlas::new(&grid.face, &grid.chars, cw, grid.weight));
        self.atlases.insert(key, atlas.clone());
        atlas
    }

    // ------------------------------------------------------------ panels --

    fn controls(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.add_space(16.0);
        ui.label(RichText::new("ASCIIFY").font(FontId::monospace(24.0)).color(ACCENT));
        ui.label(
            RichText::new(concat!("photo → fine ASCII render · v", env!("CARGO_PKG_VERSION")))
                .font(FontId::monospace(11.0))
                .color(MUTED),
        );
        ui.add_space(10.0);
        if primary_button(ui, "Open photo…").on_hover_text("Ctrl+O, or drop a file on the window").clicked() {
            self.open_dialog(&ctx);
        }
        ui.add_space(4.0);

        // Export stays pinned to the bottom; everything else scrolls above it.
        let export = egui::Panel::bottom(Id::new("export"))
            .resizable(false)
            .show_separator_line(true)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin { left: 0, right: 0, top: 0, bottom: 14 }))
            .show(ui, |ui| self.export_controls(ui))
            .inner;

        let mut load_font = false;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let s = &mut self.settings;

            section(ui, "DETAIL");
            let finest = match &self.source {
                Some(src) => engine::max_cols(src.width, src.height, self.faces[s.face].aspect),
                None => engine::MAX_COLS,
            };
            let readout = match self.geo {
                Some(g) => format!("{} × {} characters", g.cols, g.rows),
                None => format!("{} characters wide", s.cols),
            };
            slider_block(ui, "Fineness", &readout, ACCENT, |ui| {
                ui.add(
                    egui::Slider::new(&mut s.cols, engine::MIN_COLS.min(finest)..=finest)
                        .logarithmic(true)
                        .show_value(false),
                )
            })
            .on_hover_text("More characters = finer render, closer to the photo");

            section(ui, "STYLE");
            segmented(
                ui,
                &mut s.params.style,
                &[(Style::Photo, "Photo"), (Style::Color, "Colour"), (Style::Mono, "Mono")],
            );
            match s.params.style {
                Style::Photo => {
                    hint(ui, "Glyphs over a dimmed copy of the photo. Colours match the original exactly.");
                    slider(ui, "Glyph contrast", &mut s.params.glyph_contrast, 0.0..=1.0, 0.55);
                }
                Style::Color => {
                    hint(ui, "Coloured characters on a solid background.");
                    ui.horizontal(|ui| {
                        ui.label("Background");
                        ui.color_edit_button_srgb(&mut s.params.backdrop);
                        if ui.small_button("Black").clicked() {
                            s.params.backdrop = [0, 0, 0];
                        }
                        if ui.small_button("White").clicked() {
                            s.params.backdrop = [255, 255, 255];
                        }
                    });
                }
                Style::Mono => {
                    hint(ui, "One ink colour: the classic terminal look.");
                    ui.horizontal(|ui| {
                        ui.label("Ink");
                        ui.color_edit_button_srgb(&mut s.params.ink);
                        ui.label("Paper");
                        ui.color_edit_button_srgb(&mut s.params.paper);
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (name, ink, paper) in [
                            ("Light", [236, 236, 236], [8, 8, 8]),
                            ("Dark", [16, 16, 16], [245, 243, 238]),
                            ("Green", [80, 255, 120], [2, 12, 4]),
                            ("Amber", [255, 184, 60], [14, 8, 0]),
                        ] {
                            if ui.small_button(name).clicked() {
                                s.params.ink = ink;
                                s.params.paper = paper;
                            }
                        }
                    });
                }
            }

            section(ui, "FILTER");
            let colourful = s.params.style != Style::Mono;
            if !colourful {
                hint(ui, "Mono draws with one ink colour, so colour filters apply to Photo and Colour only.");
            }
            ui.add_enabled_ui(colourful, |ui| {
                filter_grid(ui, &mut s.params.filter, s.params.duotone);
                if s.params.filter == Filter::Duotone {
                    ui.horizontal(|ui| {
                        ui.label("Shadows");
                        ui.color_edit_button_srgb(&mut s.params.duotone[0]);
                        ui.label("Highlights");
                        ui.color_edit_button_srgb(&mut s.params.duotone[1]);
                    });
                }
                if s.params.filter != Filter::None {
                    slider(ui, "Filter strength", &mut s.params.filter_strength, 0.0..=1.0, 1.0);
                }
                slider_with(ui, "Hue shift", &mut s.params.hue, -180.0..=180.0, 0.0, |v| format!("{v:+.0}°"));
                slider(ui, "Warmth", &mut s.params.warmth, -1.0..=1.0, 0.0);
            });
            let steps = match s.params.posterize {
                0 | 1 => "off".to_owned(),
                n => format!("{n} levels"),
            };
            let posterize = slider_block(ui, "Posterize", &steps, MUTED, |ui| {
                ui.add(egui::Slider::new(&mut s.params.posterize, 1..=8).show_value(false))
            });
            if posterize.on_hover_text("Fewer tone steps for a graphic look. Double-click to reset").double_clicked() {
                s.params.posterize = 1;
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Min), |ui| {
                if ui.small_button("Reset filter").clicked() {
                    let d = Params::default();
                    let p = &mut s.params;
                    p.filter = d.filter;
                    p.filter_strength = d.filter_strength;
                    p.hue = d.hue;
                    p.warmth = d.warmth;
                    p.posterize = d.posterize;
                }
            });

            section(ui, "CHARACTERS");
            let width = ui.available_width();
            egui::ComboBox::from_id_salt("charset")
                .width(width)
                .selected_text(CHARSETS[s.charset].0)
                .show_ui(ui, |ui| {
                    for (i, (name, _)) in CHARSETS.iter().enumerate() {
                        ui.selectable_value(&mut s.charset, i, *name);
                    }
                });
            if s.charset == CUSTOM_SET {
                ui.add(
                    egui::TextEdit::singleline(&mut s.custom_chars)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .hint_text("Type the characters to use"),
                );
            }
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("font")
                    .width(width - 74.0)
                    .selected_text(self.faces[s.face].name.clone())
                    .show_ui(ui, |ui| {
                        for (i, face) in self.faces.iter().enumerate() {
                            ui.selectable_value(&mut s.face, i, face.name.clone());
                        }
                    });
                load_font = ui.button("Load…").on_hover_text("Use any .ttf or .otf font").clicked();
            });
            slider(ui, "Stroke weight", &mut s.params.weight, 0.0..=1.0, 0.5);
            slider(ui, "Variety", &mut s.params.variety, 0.0..=1.0, 0.5);

            section(ui, "TONE");
            slider(ui, "Brightness", &mut s.params.brightness, -1.0..=1.0, 0.0);
            slider(ui, "Contrast", &mut s.params.contrast, -1.0..=1.0, 0.0);
            slider(ui, "Saturation", &mut s.params.saturation, 0.0..=2.0, 1.0);
            slider(ui, "Edge detail", &mut s.params.edge, 0.0..=3.0, 0.6);
            slider(ui, "Ink density", &mut s.params.density, 0.4..=2.5, 1.0);
            ui.horizontal(|ui| {
                ui.checkbox(&mut s.params.invert, "Invert");
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Reset tone").clicked() {
                        let d = Params::default();
                        let p = &mut s.params;
                        p.brightness = d.brightness;
                        p.contrast = d.contrast;
                        p.saturation = d.saturation;
                        p.edge = d.edge;
                        p.density = d.density;
                        p.invert = d.invert;
                    }
                });
            });
            ui.add_space(12.0);
        });

        if load_font {
            self.load_font_dialog();
        }
        match export {
            Some(Export::Png) => self.export_image(ImageFormat::Png),
            Some(Export::Jpeg) => self.export_image(ImageFormat::Jpeg),
            Some(Export::TextFile) => self.export_text(),
            Some(Export::Clipboard) => {
                if let Some(grid) = &self.grid {
                    ctx.copy_text(grid.to_text());
                    self.status = Status::Idle(format!(
                        "Copied {} × {} characters",
                        grid.geo.cols, grid.geo.rows
                    ));
                }
            }
            None => {}
        }
    }

    /// Output size and save buttons. Returns what the user asked for, if anything.
    fn export_controls(&mut self, ui: &mut egui::Ui) -> Option<Export> {
        section(ui, "EXPORT");
        let size = match self.geo {
            Some(g) => format!("{} × {} px", g.out_w(), g.out_h()),
            None => "—".to_owned(),
        };
        value_row(ui, "Output size", &size);
        segmented(ui, &mut self.settings.export_scale, &[(1, "1×"), (2, "2×"), (3, "3×"), (4, "4×")]);

        let mut action = None;
        ui.add_enabled_ui(self.grid.is_some() && !self.exporting, |ui| {
            let save = primary_button(ui, "Save PNG").on_hover_text(
                "Ctrl+S. Never smaller than your photo; glyphs are redrawn at full size, so they stay sharp.",
            );
            if save.clicked() {
                action = Some(Export::Png);
            }
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 16.0) / 3.0;
                let others = [("JPG", Export::Jpeg), ("Text file", Export::TextFile), ("Copy text", Export::Clipboard)];
                for (label, export) in others {
                    if ui.add_sized([w, 28.0], egui::Button::new(label)).clicked() {
                        action = Some(export);
                    }
                }
            });
        });
        action
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_height(30.0);
            match &self.source {
                Some(src) => {
                    ui.label(RichText::new(&src.name).strong());
                    ui.label(
                        RichText::new(format!("{} × {} px", src.width, src.height))
                            .font(FontId::monospace(11.5))
                            .color(MUTED),
                    );
                }
                None => {
                    ui.label(RichText::new("No photo loaded").color(MUTED));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(self.grid.is_some(), |ui| {
                    let ppp = ui.ctx().pixels_per_point();
                    ui.toggle_value(&mut self.compare, "Compare")
                        .on_hover_text("Drag the divider to compare with the original");
                    if ui.button("1:1").on_hover_text("One output pixel per screen pixel").clicked() {
                        self.view.zoom = 1.0 / (self.fit_scale * ppp).max(1e-6);
                    }
                    if ui.button("Fit").on_hover_text("Double-click the image").clicked() {
                        self.view = View::fit();
                    }
                    if self.grid.is_some() {
                        let percent = self.fit_scale * self.view.zoom * ppp * 100.0;
                        ui.label(
                            RichText::new(format!("{percent:.0}%"))
                                .font(FontId::monospace(11.5))
                                .color(MUTED),
                        );
                    }
                });
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_height(24.0);
            let pending = self.loading || self.exporting || self.sent_generation > self.shown_generation;
            if pending && self.source.is_some() || self.loading {
                ui.add(egui::Spinner::new().size(12.0).color(ACCENT));
            }
            let (text, color) = match &self.status {
                Status::Idle(t) => (t.as_str(), MUTED),
                Status::Working(t) => (t.as_str(), TEXT),
                Status::Error(t) => (t.as_str(), Color32::from_rgb(255, 120, 110)),
            };
            ui.label(RichText::new(text).color(color));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new("scroll: zoom · drag: pan · double-click: fit")
                        .font(FontId::monospace(11.0))
                        .color(MUTED),
                );
            });
        });
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, BG);

        let Some(grid) = self.grid.clone() else {
            self.empty_state(&ctx, &painter, rect, &response);
            return;
        };

        let ppp = ctx.pixels_per_point();
        let geo = grid.geo;
        let (cols, rows) = (geo.cols as usize, geo.rows as usize);
        let out = vec2(geo.out_w() as f32, geo.out_h() as f32);
        let room = (rect.size() - Vec2::splat(48.0)).max(Vec2::splat(64.0));
        self.fit_scale = (room.x / out.x).min(room.y / out.y);
        let fit_size = out * self.fit_scale;
        // Allow zooming in until one character is about 56 points wide.
        let max_zoom = (56.0 * cols as f32 / fit_size.x).max(1.0);

        // --- interaction ---
        let zoom_before = self.view.zoom;
        if response.contains_pointer() {
            let (scroll, pinch, pointer) =
                ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let factor = pinch * (scroll * 0.0035).exp();
            if let (true, Some(p)) = (factor != 1.0, pointer) {
                let size = fit_size * self.view.zoom;
                let min = rect.center() - self.view.center * size;
                let anchor = (p - min) / size;
                self.view.zoom = (self.view.zoom * factor).clamp(1.0, max_zoom);
                let size = fit_size * self.view.zoom;
                self.view.center = (rect.center() - (p - anchor * size)) / size;
            }
        }
        self.view.zoom = self.view.zoom.clamp(0.1, max_zoom);
        let size = fit_size * self.view.zoom;
        if response.dragged() {
            self.view.center -= response.drag_delta() / size;
        }
        if response.double_clicked() {
            self.view = View::fit();
        }
        let size = fit_size * self.view.zoom;
        // Keep the image on screen: centred when it fits, edge-locked when not.
        for (axis, extent) in [(0, rect.width()), (1, rect.height())] {
            let half = extent * 0.5 / size[axis];
            self.view.center[axis] = if half >= 0.5 {
                0.5
            } else {
                self.view.center[axis].clamp(half, 1.0 - half)
            };
        }
        let image_rect = Rect::from_min_size(rect.center() - self.view.center * size, size);
        if self.view.zoom != zoom_before {
            // The toolbar above was already drawn with the old zoom level.
            ctx.request_repaint();
        }
        if self.view.zoom > 1.0 {
            ctx.set_cursor_icon(if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }

        // --- render exactly the visible characters at screen resolution ---
        let visible = image_rect.intersect(rect);
        let u0 = ((visible.min - image_rect.min) / size).clamp(Vec2::ZERO, Vec2::splat(1.0));
        let u1 = ((visible.max - image_rect.min) / size).clamp(Vec2::ZERO, Vec2::splat(1.0));
        let c0 = ((u0.x * cols as f32).floor() as usize).min(cols - 1);
        let r0 = ((u0.y * rows as f32).floor() as usize).min(rows - 1);
        let c1 = ((u1.x * cols as f32).ceil() as usize).clamp(c0 + 1, cols);
        let mut r1 = ((u1.y * rows as f32).ceil() as usize).clamp(r0 + 1, rows);

        let max_side = ctx.input(|i| i.max_texture_side).min(8192);
        let mut cw = ((size.x / cols as f32 * ppp).round() as usize).clamp(1, 72);
        while cw > 1 && ((c1 - c0) * cw > max_side || (r1 - r0) * grid.face.cell_h(cw) > max_side) {
            cw -= 1;
        }
        r1 = r1.min(r0 + (max_side / grid.face.cell_h(cw)).max(1));

        let key = (self.shown_generation, [c0, r0, c1, r1, cw]);
        if self.texture_key != Some(key) {
            let atlas = self.atlas(&grid, cw);
            let buf = engine::render(&grid, &atlas, c0, r0, c1, r1);
            let image = ColorImage::from_rgb([buf.w, buf.h], &buf.data);
            match &mut self.texture {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => self.texture = Some(ctx.load_texture("ascii", image, TextureOptions::LINEAR)),
            }
            self.texture_key = Some(key);
            self.texture_cells = [c0, r0, c1, r1];
        }

        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        if let Some(texture) = &self.texture {
            let [c0, r0, c1, r1] = self.texture_cells;
            let cell = vec2(size.x / cols as f32, size.y / rows as f32);
            let dest = Rect::from_min_max(
                image_rect.min + vec2(c0 as f32 * cell.x, r0 as f32 * cell.y),
                image_rect.min + vec2(c1 as f32 * cell.x, r1 as f32 * cell.y),
            );
            painter.image(texture.id(), dest, uv, Color32::WHITE);
        }

        // --- compare with the original ---
        if let (true, Some(original)) = (self.compare, &self.original) {
            let x = rect.left() + rect.width() * self.split;
            let left = Rect::from_min_max(rect.min, pos2(x, rect.bottom()));
            painter.with_clip_rect(left).image(original.id(), image_rect, uv, Color32::WHITE);
            painter.vline(x, rect.y_range(), Stroke::new(2.0, ACCENT));
            let knob = pos2(x, rect.center().y);
            painter.circle_filled(knob, 13.0, ACCENT);
            for dir in [-1.0, 1.0] {
                let tip = knob + vec2(dir * 8.0, 0.0);
                let base = knob + vec2(dir * 3.0, 0.0);
                let arrow = vec![tip, base + vec2(0.0, -4.5), base + vec2(0.0, 4.5)];
                painter.add(egui::Shape::convex_polygon(arrow, ON_ACCENT, Stroke::NONE));
            }
            let font = FontId::monospace(10.5);
            let y = rect.top() + 14.0;
            for (anchor, dx, label) in [(Align2::RIGHT_CENTER, -12.0, "ORIGINAL"), (Align2::LEFT_CENTER, 12.0, "ASCII")] {
                let pos = pos2(x + dx, y);
                let text_rect = painter.text(pos, anchor, label, font.clone(), Color32::TRANSPARENT);
                painter.rect_filled(text_rect.expand2(vec2(6.0, 3.0)), 4.0, Color32::from_black_alpha(190));
                painter.text(pos, anchor, label, font.clone(), ACCENT);
            }
            let handle = Rect::from_center_size(knob, vec2(28.0, rect.height()));
            let drag = ui
                .interact(handle, Id::new("compare-divider"), Sense::drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            if let (true, Some(p)) = (drag.dragged(), drag.interact_pointer_pos()) {
                self.split = ((p.x - rect.left()) / rect.width()).clamp(0.03, 0.97);
            }
        }

        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            drop_overlay(&painter, rect);
        }
    }

    fn empty_state(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, response: &egui::Response) {
        let hovering_file = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if self.source.is_some() || self.loading {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "rendering…",
                FontId::monospace(14.0),
                MUTED,
            );
            return;
        }
        let hot = hovering_file || response.hovered();
        let zone = Rect::from_center_size(rect.center(), vec2(460.0, 260.0).min(rect.size() - Vec2::splat(40.0)));
        let stroke = Stroke::new(1.5, if hot { ACCENT } else { LINE });
        let corners = [zone.left_top(), zone.right_top(), zone.right_bottom(), zone.left_bottom(), zone.left_top()];
        painter.extend(egui::Shape::dashed_line(&corners, stroke, 8.0, 6.0));
        let c = zone.center();
        painter.text(c - vec2(0.0, 58.0), Align2::CENTER_CENTER, "@%#*+=-:. ", FontId::monospace(30.0), if hot { ACCENT } else { MUTED });
        painter.text(c, Align2::CENTER_CENTER, "Drop a photo here", FontId::proportional(22.0), TEXT);
        painter.text(c + vec2(0.0, 30.0), Align2::CENTER_CENTER, "or click to browse", FontId::proportional(14.0), MUTED);
        painter.text(
            c + vec2(0.0, 72.0),
            Align2::CENTER_CENTER,
            "JPG · PNG · WEBP · BMP · GIF · TIFF",
            FontId::monospace(11.0),
            MUTED,
        );
        if response.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if response.clicked() {
            self.open_dialog(ctx);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);

        let dropped = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped {
            self.load(&ctx, path);
        }
        let (open, save) = ctx.input(|i| {
            (i.modifiers.command && i.key_pressed(Key::O), i.modifiers.command && i.key_pressed(Key::S))
        });
        if open {
            self.open_dialog(&ctx);
        }
        if save && !self.exporting {
            self.export_image(ImageFormat::Png);
        }

        egui::Panel::left(Id::new("controls"))
            .exact_size(318.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin { left: 18, right: 14, top: 0, bottom: 0 }))
            .show(ui, |ui| self.controls(ui));
        egui::Panel::top(Id::new("toolbar"))
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(16, 8)))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom(Id::new("status"))
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(BG).inner_margin(Margin::symmetric(16, 5)))
            .show(ui, |ui| self.status_bar(ui));

        // Settings may have changed above: request the matching render now so
        // the canvas never waits an extra frame.
        self.sync();

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG))
            .show(ui, |ui| self.canvas(ui));
    }
}

// -------------------------------------------------------------- widgets --

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(14.0);
    ui.label(RichText::new(title).font(FontId::monospace(10.5)).color(MUTED));
    ui.add_space(1.0);
}

fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(11.5).color(MUTED));
}

fn value_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(value).font(FontId::monospace(11.5)).color(ACCENT));
        });
    });
}

/// Labelled slider with its value on the right. Double-click resets it.
fn slider(ui: &mut egui::Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32) {
    slider_with(ui, label, value, range, default, |v| format!("{v:.2}"));
}

/// Like [`slider`], with a custom readout.
fn slider_with(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    readout: impl Fn(f32) -> String,
) {
    let readout = readout(*value);
    let response = slider_block(ui, label, &readout, MUTED, |ui| {
        ui.add(egui::Slider::new(value, range).show_value(false))
    });
    if response.on_hover_text("Double-click to reset").double_clicked() {
        *value = default;
    }
}

/// A label + readout line with a full-width slider tucked right under it.
fn slider_block(
    ui: &mut egui::Ui,
    label: &str,
    readout: &str,
    readout_color: Color32,
    add_slider: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 20.0;
        ui.horizontal(|ui| {
            ui.label(label);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(readout).font(FontId::monospace(11.5)).color(readout_color));
            });
        });
        ui.spacing_mut().slider_width = ui.available_width();
        let response = add_slider(ui);
        ui.add_space(3.0);
        response
    })
    .inner
}

fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    ui.horizontal(|ui| {
        let gap = 4.0;
        ui.spacing_mut().item_spacing.x = gap;
        let w = (ui.available_width() - gap * (options.len() - 1) as f32) / options.len() as f32;
        for &(option, label) in options {
            let selected = *value == option;
            let text = RichText::new(label).color(if selected { ACCENT } else { TEXT });
            if ui.add_sized([w, 30.0], egui::Button::selectable(selected, text)).clicked() {
                *value = option;
            }
        }
    });
}

/// Two-column grid of filter chips, each with a swatch of its colours.
fn filter_grid(ui: &mut egui::Ui, current: &mut Filter, duotone: [[u8; 3]; 2]) {
    let gap = 6.0;
    let width = (ui.available_width() - gap) / 2.0;
    for pair in Filter::all().chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &filter in pair {
                let selected = filter == *current;
                if filter_chip(ui, width, selected, filter.label(), &filter.swatch(duotone)).clicked() {
                    *current = filter;
                }
            }
        });
    }
}

fn filter_chip(ui: &mut egui::Ui, width: f32, selected: bool, label: &str, swatch: &[[u8; 3]]) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let painter = ui.painter();
    let fill = match (selected, response.hovered()) {
        (true, _) => ACCENT_DIM,
        (false, true) => SURFACE_HOVER,
        (false, false) => SURFACE,
    };
    painter.rect_filled(rect, 6.0, fill);
    if selected {
        painter.rect_stroke(rect, 6.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
    }

    // Swatch: the filter's colours from dark to light, drawn as thin strips.
    let bar = Rect::from_min_size(rect.min + vec2(7.0, 8.0), vec2(26.0, rect.height() - 16.0));
    let strips = 13;
    for i in 0..strips {
        let pos = i as f32 / (strips - 1) as f32 * (swatch.len() - 1) as f32;
        let a = (pos as usize).min(swatch.len().saturating_sub(2));
        let b = (a + 1).min(swatch.len() - 1);
        let f = pos - a as f32;
        let mix = |k: usize| (swatch[a][k] as f32 + (swatch[b][k] as f32 - swatch[a][k] as f32) * f) as u8;
        let x0 = bar.left() + bar.width() * i as f32 / strips as f32;
        let x1 = bar.left() + bar.width() * (i + 1) as f32 / strips as f32 + 0.5;
        let strip = Rect::from_min_max(pos2(x0, bar.top()), pos2(x1.min(bar.right()), bar.bottom()));
        painter.rect_filled(strip, 0.0, Color32::from_rgb(mix(0), mix(1), mix(2)));
    }

    let color = if selected { ACCENT } else { TEXT };
    painter.text(
        pos2(bar.right() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        color,
    );
    response
}

fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let enabled = ui.is_enabled();
    let text = RichText::new(label).strong().color(if enabled { ON_ACCENT } else { MUTED });
    let button = egui::Button::new(text).fill(if enabled { ACCENT } else { SURFACE });
    ui.add_sized([ui.available_width(), 36.0], button)
}

fn drop_overlay(painter: &egui::Painter, rect: Rect) {
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha(190));
    painter.rect_stroke(rect.shrink(12.0), 10.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        "Drop to open",
        FontId::proportional(24.0),
        ACCENT,
    );
}
