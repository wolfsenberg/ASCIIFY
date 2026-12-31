//! The desktop UI: controls on the left, live zoomable preview on the right.

use crate::batch::{self, Output, Recipe, Report};
use crate::engine::{
    self, Atlas, Faces, Filter, Geometry, GlyphSet, Grid, ImageFormat, Params, Source, Style, Typeface,
};
use crate::preset::{self, same_name, Look, Preset, CHARSETS, CUSTOM_SET};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Id, Key,
    Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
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
const DANGER: Color32 = Color32::from_rgb(255, 120, 110);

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
    /// A batch is about to render photo number `done` (counting from 0).
    BatchProgress { done: usize, name: String },
    BatchDone(Result<Report, String>),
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
    Batch,
}

enum PresetAction {
    Apply(usize),
    AskDelete(usize),
    Delete(usize),
    KeepIt,
    Save(String),
}

enum BatchAction {
    ChoosePhotos,
    ChooseFolder,
    Start,
}

/// The batch export window and the batch it may be running.
struct BatchState {
    open: bool,
    files: Vec<PathBuf>,
    out_dir: Option<PathBuf>,
    output: Output,
    running: Option<Running>,
    report: Option<Result<Report, String>>,
}

struct Running {
    done: usize,
    total: usize,
    current: String,
    cancel: Arc<AtomicBool>,
}

enum Status {
    Idle(String),
    Working(String),
    Error(String),
}

pub struct App {
    faces: Faces,
    /// The look being edited: what the preview shows and what gets exported.
    settings: Look,

    presets: Vec<Preset>,
    preset_dir: Option<PathBuf>,
    /// Name being typed for a new preset.
    preset_name: String,
    /// The preset applied or saved last, so later changes can update it.
    active_preset: Option<String>,
    /// The preset whose deletion is waiting for a second click.
    confirm_delete: Option<String>,
    batch: BatchState,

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
    /// For workers started later (a batch) to report back on.
    outbox: Sender<Msg>,
    loading: bool,
    exporting: bool,
    status: Status,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, initial: Vec<PathBuf>) -> Self {
        apply_theme(&cc.egui_ctx);
        let (msg_tx, inbox) = channel();
        let (grid_jobs, grid_rx) = channel();
        let (io_jobs, io_rx) = channel();
        spawn_grid_worker(grid_rx, msg_tx.clone(), cc.egui_ctx.clone());
        spawn_io_worker(io_rx, msg_tx.clone(), cc.egui_ctx.clone());

        let preset_dir = preset::default_dir();
        let mut app = Self {
            faces: Faces::discover(),
            settings: Look::default(),
            presets: Vec::new(),
            preset_dir,
            preset_name: String::new(),
            active_preset: None,
            confirm_delete: None,
            batch: BatchState {
                open: false,
                files: Vec::new(),
                out_dir: None,
                output: Output::Png,
                running: None,
                report: None,
            },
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
            outbox: msg_tx,
            loading: false,
            exporting: false,
            status: Status::Idle("Open a photo to begin".to_owned()),
        };
        app.reload_presets();
        app.open_paths(&cc.egui_ctx, &initial);
        app
    }

    /// Open what was dropped on the window or passed on the command line:
    /// one photo is loaded, several photos or a folder are offered as a batch.
    fn open_paths(&mut self, ctx: &egui::Context, paths: &[PathBuf]) {
        match paths {
            [] => {}
            [photo] if !photo.is_dir() => self.load(ctx, photo.clone()),
            many => {
                if self.batch.running.is_none() {
                    self.set_batch_photos(batch::collect_inputs(many));
                }
                self.batch.open = true;
            }
        }
    }

    fn load(&mut self, ctx: &egui::Context, path: PathBuf) {
        let max_preview_side = ctx.input(|i| i.max_texture_side).clamp(1024, 4096) as u32;
        self.source_dir = path.parent().map(Path::to_path_buf);
        self.status = Status::Working(format!("Opening {}…", file_name(&path)));
        self.loading = true;
        let _ = self.io_jobs.send(IoJob::Load { path, max_preview_side });
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog =
            rfd::FileDialog::new().set_title("Open a photo").add_filter("Images", &batch::IMAGE_EXTENSIONS);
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
        match self.faces.add_file(&path) {
            Ok(index) => self.use_face(index),
            Err(e) => self.status = Status::Error(e),
        }
    }

    fn face_index(&self) -> usize {
        self.faces.index_of(&self.settings.font, self.settings.font_file.as_deref()).unwrap_or(0)
    }

    fn use_face(&mut self, index: usize) {
        let face = &self.faces.list()[index];
        self.settings.font = face.name.clone();
        self.settings.font_file = face.path.clone();
    }

    // ----------------------------------------------------------- presets --

    fn reload_presets(&mut self) {
        self.presets = self.preset_dir.as_deref().map(|dir| preset::list(dir).0).unwrap_or_default();
    }

    fn apply_preset(&mut self, index: usize) {
        let Some(preset) = self.presets.get(index).cloned() else { return };
        let (face, warning) = self.faces.resolve(&preset.look.font, preset.look.font_file.as_deref());
        self.settings = preset.look;
        self.status = match warning {
            Some(warning) => {
                // The preset's font is not on this computer.
                self.use_face(face);
                Status::Error(warning)
            }
            None => Status::Idle(format!("Applied preset “{}”", preset.name)),
        };
        self.active_preset = Some(preset.name);
        self.confirm_delete = None;
    }

    fn save_preset(&mut self, name: &str) {
        let Some(dir) = self.preset_dir.clone() else {
            self.status = Status::Error("Could not find a folder to keep presets in".to_owned());
            return;
        };
        match preset::save(&dir, name, &self.settings) {
            Ok(preset) => {
                self.status = Status::Idle(format!("Saved preset “{}”", preset.name));
                self.active_preset = Some(preset.name);
                self.preset_name.clear();
                self.reload_presets();
            }
            Err(e) => self.status = Status::Error(e),
        }
    }

    fn delete_preset(&mut self, index: usize) {
        let Some(preset) = self.presets.get(index) else { return };
        self.status = match preset::delete(preset) {
            Ok(()) => Status::Idle(format!("Deleted preset “{}”", preset.name)),
            Err(e) => Status::Error(e),
        };
        if self.active_preset.as_deref().is_some_and(|active| same_name(active, &preset.name)) {
            self.active_preset = None;
        }
        self.confirm_delete = None;
        self.reload_presets();
    }

    // ------------------------------------------------------------- batch --

    fn choose_batch_photos(&mut self) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Choose the photos to render")
            .add_filter("Images", &batch::IMAGE_EXTENSIONS);
        if let Some(dir) = &self.source_dir {
            dialog = dialog.set_directory(dir);
        }
        if let Some(files) = dialog.pick_files() {
            self.set_batch_photos(files);
        }
    }

    fn set_batch_photos(&mut self, files: Vec<PathBuf>) {
        let files: Vec<PathBuf> = files.into_iter().map(|f| std::path::absolute(&f).unwrap_or(f)).collect();
        // Suggest a folder next to the photos. Nothing is created until the
        // batch starts.
        if self.batch.out_dir.is_none() {
            self.batch.out_dir = files.first().and_then(|f| f.parent()).map(|dir| dir.join("ascii"));
        }
        self.batch.files = files;
        self.batch.report = None;
    }

    fn choose_batch_folder(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Choose where to save the renders");
        if let Some(dir) = self.batch.out_dir.as_ref().or(self.source_dir.as_ref()) {
            dialog = dialog.set_directory(dir);
        }
        if let Some(dir) = dialog.pick_folder() {
            self.batch.out_dir = Some(dir);
        }
    }

    /// Render every chosen photo with the current look, on its own thread.
    fn start_batch(&mut self, ctx: &egui::Context) {
        let Some(dir) = self.batch.out_dir.clone() else { return };
        let files = self.batch.files.clone();
        if files.is_empty() || self.batch.running.is_some() {
            return;
        }
        let (recipe, _) = Recipe::from_look(&self.settings, &mut self.faces);
        let cancel = Arc::new(AtomicBool::new(false));
        self.batch.report = None;
        self.batch.running =
            Some(Running { done: 0, total: files.len(), current: file_name(&files[0]), cancel: cancel.clone() });
        let (out, ctx, kind) = (self.outbox.clone(), ctx.clone(), self.batch.output);
        std::thread::spawn(move || {
            let result = batch::run(&recipe, &files, &dir, kind, &cancel, |done, input| {
                let _ = out.send(Msg::BatchProgress { done, name: file_name(input) });
                ctx.request_repaint();
            });
            let _ = out.send(Msg::BatchDone(result));
            ctx.request_repaint();
        });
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
                Msg::BatchProgress { done, name } => {
                    if let Some(run) = &mut self.batch.running {
                        run.done = done;
                        run.current = name;
                    }
                }
                Msg::BatchDone(result) => {
                    self.batch.running = None;
                    self.status = match &result {
                        Ok(report) if report.failed.is_empty() => Status::Idle(batch_summary(report)),
                        Ok(report) => Status::Error(batch_summary(report)),
                        Err(e) => Status::Error(e.clone()),
                    };
                    self.batch.report = Some(result);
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
        let face = &self.faces.list()[self.face_index()];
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
            self.preset_controls(ui);

            let face_index = self.face_index();
            let faces = self.faces.list();
            let s = &mut self.settings;

            section(ui, "DETAIL");
            let finest = match &self.source {
                Some(src) => engine::max_cols(src.width, src.height, faces[face_index].aspect),
                None => engine::MAX_COLS,
            };
            let readout = match self.geo {
                Some(g) => format!("{} × {} characters", g.cols, g.rows),
                None => format!("{} characters wide", s.cols),
            };
            // The slider shows what this photo can take, but the look keeps
            // the fineness that was asked for, so a small photo does not
            // lower it for the next, larger one.
            let coarsest = engine::MIN_COLS.min(finest);
            let mut cols = s.cols.clamp(coarsest, finest);
            let fineness = slider_block(ui, "Fineness", &readout, ACCENT, |ui| {
                ui.add(egui::Slider::new(&mut cols, coarsest..=finest).logarithmic(true).show_value(false))
            });
            if fineness.on_hover_text("More characters = finer render, closer to the photo").changed() {
                s.cols = cols;
            }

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
                .selected_text(CHARSETS[s.charset].1)
                .show_ui(ui, |ui| {
                    for (i, (_, label, _)) in CHARSETS.iter().enumerate() {
                        ui.selectable_value(&mut s.charset, i, *label);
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
                let mut picked = face_index;
                egui::ComboBox::from_id_salt("font")
                    .width(width - 74.0)
                    .selected_text(faces[face_index].name.clone())
                    .show_ui(ui, |ui| {
                        for (i, face) in faces.iter().enumerate() {
                            ui.selectable_value(&mut picked, i, face.name.clone());
                        }
                    });
                if picked != face_index {
                    s.font = faces[picked].name.clone();
                    s.font_file = faces[picked].path.clone();
                }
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
            Some(Export::Batch) => self.batch.open = true,
            None => {}
        }
    }

    /// Saved looks: click one to apply it, or save the current look as one.
    fn preset_controls(&mut self, ui: &mut egui::Ui) {
        section(ui, "PRESETS");
        let mut action = None;
        if self.presets.is_empty() {
            hint(ui, "Save the look you have now, then apply it to any other photo.");
        }
        let active = self.active_preset.as_deref();
        let mut edited = None;
        for (i, preset) in self.presets.iter().enumerate() {
            if self.confirm_delete.as_deref() == Some(preset.name.as_str()) {
                ui.horizontal(|ui| {
                    ui.set_height(30.0);
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Keep").clicked() {
                            action = Some(PresetAction::KeepIt);
                        }
                        if ui.button(RichText::new("Delete").color(DANGER)).clicked() {
                            action = Some(PresetAction::Delete(i));
                        }
                        ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(format!("Delete “{}”?", preset.name)).truncate());
                        });
                    });
                });
                continue;
            }
            let current = preset.look == self.settings;
            let changed = !current && active.is_some_and(|name| same_name(name, &preset.name));
            if changed {
                edited = Some(preset.name.clone());
            }
            let (apply, delete) = preset_row(ui, &preset.name, current, changed);
            if delete {
                action = Some(PresetAction::AskDelete(i));
            } else if apply {
                action = Some(PresetAction::Apply(i));
            }
        }
        // Changes made after applying a preset can be folded back into it.
        if let Some(name) = edited {
            ui.horizontal(|ui| {
                hint(ui, "Changed since it was applied");
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if ui.small_button("Update preset").clicked() {
                        action = Some(PresetAction::Save(name));
                    }
                });
            });
        }

        ui.horizontal(|ui| {
            let button_width = 70.0;
            let edit = ui.add(
                egui::TextEdit::singleline(&mut self.preset_name)
                    .hint_text("Name this look")
                    .desired_width(ui.available_width() - button_width - ui.spacing().item_spacing.x),
            );
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let typed = preset::clean_name(&self.preset_name);
            let exists = typed.as_ref().is_ok_and(|name| self.presets.iter().any(|p| same_name(&p.name, name)));
            let label = if exists { "Replace" } else { "Save" };
            let button = ui
                .add_enabled(typed.is_ok(), egui::Button::new(label).min_size(vec2(button_width, 0.0)))
                .on_hover_text(match &self.preset_dir {
                    Some(dir) => format!("Saves fineness, style, filter, characters and tone.\nKept in {}", dir.display()),
                    None => "Saves fineness, style, filter, characters and tone.".to_owned(),
                });
            if button.clicked() || entered {
                match typed {
                    Ok(name) => action = Some(PresetAction::Save(name)),
                    Err(e) if !self.preset_name.trim().is_empty() => self.status = Status::Error(e),
                    Err(_) => {}
                }
            }
        });

        match action {
            Some(PresetAction::Apply(i)) => self.apply_preset(i),
            Some(PresetAction::AskDelete(i)) => self.confirm_delete = self.presets.get(i).map(|p| p.name.clone()),
            Some(PresetAction::Delete(i)) => self.delete_preset(i),
            Some(PresetAction::KeepIt) => self.confirm_delete = None,
            Some(PresetAction::Save(name)) => self.save_preset(&name),
            None => {}
        }
    }

    /// The batch export window: one look, many photos.
    fn batch_window(&mut self, ctx: &egui::Context) {
        if !self.batch.open {
            return;
        }
        let mut open = true;
        let mut action = None;
        // Name the preset in use: the one applied last if it still matches,
        // otherwise any saved preset with exactly this look.
        let matches = |p: &&Preset| p.look == self.settings;
        let applied = self.active_preset.as_deref();
        let preset = self
            .presets
            .iter()
            .find(|p| applied.is_some_and(|name| same_name(name, &p.name)))
            .filter(matches)
            .or_else(|| self.presets.iter().find(matches))
            .map(|p| p.name.as_str());
        let batch = &mut self.batch;
        egui::Window::new("Batch export")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(egui::Frame::window(&ctx.global_style()).fill(PANEL).inner_margin(Margin::same(16)))
            .show(ctx, |ui| {
                ui.set_width(430.0);
                hint(
                    ui,
                    &match preset {
                        Some(name) => format!("Every photo is rendered with the preset “{name}”, so they all match."),
                        None => "Every photo is rendered with the look set in the side panel, so they all match."
                            .to_owned(),
                    },
                );
                ui.add_space(8.0);

                ui.add_enabled_ui(batch.running.is_none(), |ui| {
                    let photos = match batch.files.as_slice() {
                        [] => "none chosen".to_owned(),
                        [one] => file_name(one),
                        many => format!("{} photos", many.len()),
                    };
                    if pick_row(ui, "Photos", &photos, &photos) {
                        action = Some(BatchAction::ChoosePhotos);
                    }
                    let (folder, full) = match &batch.out_dir {
                        Some(dir) => (short_path(dir), dir.display().to_string()),
                        None => ("choose a folder".to_owned(), "No folder chosen yet".to_owned()),
                    };
                    if pick_row(ui, "Save to", &folder, &full) {
                        action = Some(BatchAction::ChooseFolder);
                    }
                    ui.horizontal(|ui| {
                        row_label(ui, "Format");
                        segmented(
                            ui,
                            &mut batch.output,
                            &[(Output::Png, "PNG"), (Output::Jpeg, "JPG"), (Output::Text, "Text")],
                        );
                    });
                });
                hint(ui, "Saved as name-ascii. Files already in the folder are kept, never replaced.");
                ui.add_space(8.0);

                match &batch.running {
                    Some(run) => {
                        let text = format!("{} of {} · {}", run.done + 1, run.total, run.current);
                        ui.add(egui::ProgressBar::new(run.done as f32 / run.total as f32).text(text));
                        let stopping = run.cancel.load(Ordering::Relaxed);
                        let label = if stopping { "Stopping after this photo…" } else { "Stop" };
                        if ui.add_enabled(!stopping, egui::Button::new(label)).clicked() {
                            run.cancel.store(true, Ordering::Relaxed);
                        }
                    }
                    None => {
                        let ready = !batch.files.is_empty() && batch.out_dir.is_some();
                        let label = match batch.files.len() {
                            0 => "Render photos".to_owned(),
                            1 => "Render 1 photo".to_owned(),
                            n => format!("Render {n} photos"),
                        };
                        ui.add_enabled_ui(ready, |ui| {
                            if primary_button(ui, &label).clicked() {
                                action = Some(BatchAction::Start);
                            }
                        });
                    }
                }

                match &batch.report {
                    Some(Ok(report)) => {
                        ui.add_space(6.0);
                        let color = if report.failed.is_empty() { ACCENT } else { DANGER };
                        ui.label(RichText::new(batch_summary(report)).color(color));
                        if !report.failed.is_empty() {
                            egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                                for (path, reason) in &report.failed {
                                    hint(ui, &format!("{}: {reason}", file_name(path)));
                                }
                            });
                        }
                    }
                    Some(Err(e)) => {
                        ui.add_space(6.0);
                        ui.label(RichText::new(e).color(DANGER));
                    }
                    None => {}
                }
            });
        if !open {
            self.batch.open = false;
        }
        match action {
            Some(BatchAction::ChoosePhotos) => self.choose_batch_photos(),
            Some(BatchAction::ChooseFolder) => self.choose_batch_folder(),
            Some(BatchAction::Start) => self.start_batch(ctx),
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
        let many = ui
            .add_sized([ui.available_width(), 28.0], egui::Button::new("Batch export…"))
            .on_hover_text("Render many photos with this look. You can also drop several photos on the window.");
        if many.clicked() {
            action = Some(Export::Batch);
        }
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
            if pending && self.source.is_some() || self.loading || self.batch.running.is_some() {
                ui.add(egui::Spinner::new().size(12.0).color(ACCENT));
            }
            let (text, color) = match &self.status {
                Status::Idle(t) => (t.as_str(), MUTED),
                Status::Working(t) => (t.as_str(), TEXT),
                Status::Error(t) => (t.as_str(), DANGER),
            };
            ui.label(RichText::new(text).color(color));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let (note, color) = match &self.batch.running {
                    Some(run) => (format!("batch: {} of {}", run.done + 1, run.total), ACCENT),
                    None => ("scroll: zoom · drag: pan · double-click: fit".to_owned(), MUTED),
                };
                ui.label(RichText::new(note).font(FontId::monospace(11.0)).color(color));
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

        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        self.open_paths(&ctx, &dropped);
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

        self.batch_window(&ctx);
    }
}

// -------------------------------------------------------------- widgets --

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// One line saying what a batch did.
fn batch_summary(report: &Report) -> String {
    let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let mut text = format!("Batch: {} saved", count(report.saved.len(), "render"));
    if !report.failed.is_empty() {
        text.push_str(&format!(", {} failed", count(report.failed.len(), "photo")));
    }
    if report.skipped > 0 {
        text.push_str(&format!(", {} not started (stopped)", count(report.skipped, "photo")));
    }
    text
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

/// A saved preset: click to apply it, or the cross on the right to delete it.
/// Returns (apply clicked, delete clicked).
fn preset_row(ui: &mut egui::Ui, name: &str, current: bool, changed: bool) -> (bool, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let cross_rect = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(22.0));
    let cross = ui.interact(cross_rect, response.id.with("delete"), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = match (current, response.hovered() || cross.hovered()) {
            (true, _) => ACCENT_DIM,
            (false, true) => SURFACE_HOVER,
            (false, false) => SURFACE,
        };
        painter.rect_filled(rect, 6.0, fill);
        if current {
            painter.rect_stroke(rect, 6.0, Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }
        // Long names are cut off before the cross.
        let room = Rect::from_min_max(rect.min, pos2(cross_rect.left() - 4.0, rect.bottom()));
        let text = painter.with_clip_rect(room.intersect(ui.clip_rect()));
        let y = rect.center().y;
        let color = if current { ACCENT } else { TEXT };
        let drawn = text.text(pos2(rect.left() + 10.0, y), Align2::LEFT_CENTER, name, FontId::proportional(13.0), color);
        if changed {
            text.text(pos2(drawn.right() + 7.0, y), Align2::LEFT_CENTER, "edited", FontId::proportional(11.0), MUTED);
        }
        let (c, r) = (cross_rect.center(), 4.0);
        let stroke = Stroke::new(1.5, if cross.hovered() { DANGER } else { MUTED });
        painter.line_segment([c + vec2(-r, -r), c + vec2(r, r)], stroke);
        painter.line_segment([c + vec2(-r, r), c + vec2(r, -r)], stroke);
    }
    let delete = cross.on_hover_text("Delete this preset").clicked();
    (response.clicked() && !delete, delete)
}

/// A line in the batch window: what it is, the current choice, and a button
/// to change it. Hovering the choice shows `full`. Returns whether the button
/// was clicked.
fn pick_row(ui: &mut egui::Ui, label: &str, value: &str, full: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        row_label(ui, label);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            clicked = ui.button("Choose…").clicked();
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                let text = RichText::new(value).font(FontId::monospace(11.5)).color(ACCENT);
                ui.add(egui::Label::new(text).truncate()).on_hover_text(full);
            });
        });
    });
    clicked
}

/// The left column of the batch window's rows.
fn row_label(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(vec2(62.0, 20.0), egui::Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(62.0);
        ui.label(text);
    });
}

/// A folder path that fits on one line: when it is long, only its last two
/// parts, which are the ones that tell folders apart.
fn short_path(path: &Path) -> String {
    let full = path.display().to_string();
    if full.chars().count() <= 42 {
        return full;
    }
    let mut tail: Vec<_> = path.components().rev().take(2).collect();
    tail.reverse();
    let tail: PathBuf = tail.into_iter().collect();
    format!("…{}{}", std::path::MAIN_SEPARATOR, tail.display())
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
