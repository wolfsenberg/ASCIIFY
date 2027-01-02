//! The desktop UI: controls on the left, live zoomable preview on the right.

use crate::batch::{self, Output, Recipe, Report};
use crate::engine::{
    self, Atlas, Faces, Filter, Geometry, GlyphSet, Grid, ImageFormat, Params, Source, Style, Typeface,
};
use crate::guide::{Guide, Outcome, Spot, Spots};
use crate::intro::Intro;
use crate::preset::{self, same_name, Look, Preset, CHARSETS, CUSTOM_SET};
use crate::sample;
use crate::ui::{
    apply_theme, bold, check_mark, choice_button, compare_divider, drop_overlay, error_notice, filter_grid, fold,
    heading, hint, pick_row, preset_row, primary_button, readout, row_label, segmented, slider, slider_block,
    slider_with, style_picker, value_row, CANVAS, MUTED, PANEL, TEXT, WHITE,
};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, ColorImage, CursorIcon, FontId, Id, Key, Margin, Rect, RichText,
    Sense, Stroke, TextureHandle, TextureOptions, Vec2,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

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
    Sample,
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
                IoJob::Sample => {
                    let picture = sample::picture();
                    let size = [picture.width() as usize, picture.height() as usize];
                    let source = Source::from_image(sample::NAME.to_owned(), &picture);
                    Msg::Loaded(Ok((source, ColorImage::from_rgb(size, picture.as_raw()))))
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

// --------------------------------------------------------------- layout --

/// How the window is arranged at its current size.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Layout {
    /// Too narrow for two columns: the controls go under the picture.
    stacked: bool,
    /// Short of height: the controls keep only the next step in place, and
    /// the other export choices become a section.
    compact: bool,
    /// Width of the side panel, or height of the controls when stacked.
    controls: f32,
}

impl Layout {
    fn for_window(size: Vec2) -> Self {
        let stacked = size.x < 640.0;
        Self {
            stacked,
            compact: stacked || size.y < 680.0,
            controls: match stacked {
                true => (size.y * 0.5).clamp(226.0, 520.0),
                false if size.x < 860.0 => 288.0,
                false => 324.0,
            },
        }
    }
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
    /// Something the user asked for is finished.
    Done(String),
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

    layout: Layout,
    /// Until the opening animation is over.
    intro: Option<Intro>,
    guide: Option<Guide>,
    spots: Spots,
    hero: Option<Hero>,
}

/// The picture on the start screen: a sphere, and the app's own render of it.
struct Hero {
    /// Width in points and pixels per point this was rendered for.
    key: (u32, u32),
    original: TextureHandle,
    ascii: TextureHandle,
    size: Vec2,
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
            status: Status::Idle(String::new()),
            layout: Layout::for_window(cc.egui_ctx.content_rect().size()),
            intro: Some(Intro::new()),
            guide: None,
            spots: Spots::default(),
            hero: None,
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

    /// Open the built-in sample picture, to try the app without a photo.
    fn load_sample(&mut self) {
        self.source_dir = None;
        self.status = Status::Working("Opening the sample…".to_owned());
        self.loading = true;
        let _ = self.io_jobs.send(IoJob::Sample);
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
            None => Status::Done(format!("Applied preset “{}”", preset.name)),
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
                self.status = Status::Done(format!("Saved preset “{}”", preset.name));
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
            Ok(()) => Status::Done(format!("Deleted preset “{}”", preset.name)),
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
            Ok(()) => Status::Done(format!("Saved {}", file_name(&path))),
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
                        Ok(path) => Status::Done(format!("Saved {}", file_name(&path))),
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
                        Ok(report) if report.failed.is_empty() => Status::Done(batch_summary(report)),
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
        let version = concat!("v", env!("CARGO_PKG_VERSION"));
        let title = RichText::new("ASCIIFY").font(FontId::monospace(20.0)).color(WHITE);
        // Opening a photo is the next step until there is one; then saving is.
        let first = self.source.is_none();
        let open_button = |ui: &mut egui::Ui| match first {
            true => primary_button(ui, "Open photo…"),
            false => choice_button(ui, vec2(ui.available_width(), 34.0), false, "Open another photo…"),
        };
        ui.add_space(if self.layout.compact { 10.0 } else { 14.0 });
        let open = if self.layout.compact {
            ui.horizontal(|ui| {
                ui.set_min_height(38.0);
                ui.label(title).on_hover_text(version);
                ui.add_space(8.0);
                open_button(ui)
            })
            .inner
        } else {
            ui.horizontal(|ui| {
                ui.label(title);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(version).size(12.0).color(MUTED));
                });
            });
            ui.add_space(6.0);
            open_button(ui)
        };
        self.spots.set(Spot::Open, open.rect);
        if open.on_hover_text("Ctrl+O, or drop a photo on the window").clicked() {
            self.open_dialog(&ctx);
        }
        ui.add_space(4.0);

        // Export stays pinned to the bottom; everything else scrolls above it.
        let export = egui::Panel::bottom(Id::new("export"))
            .resizable(false)
            .show_separator_line(true)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin { left: 0, right: 0, top: 2, bottom: 14 }))
            .show(ui, |ui| self.export_controls(ui));
        let pinned = export.response.rect;
        self.spots.set(Spot::Export, pinned);
        let mut export = export.inner;

        let mut load_font = false;
        let arriving = self.guide.as_ref().and_then(Guide::arriving_at);
        // The scroll bar sits in the margin, beside the controls.
        let width = ui.available_width();
        let mut area = ui.available_rect_before_wrap();
        area.max.x += 12.0;
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
            ui.set_max_width(width);
            let mut spots = self.spots;
            let mut place = |ui: &mut egui::Ui, spot: Spot, rect: Rect| {
                if arriving == Some(spot) {
                    ui.scroll_to_rect(rect.expand(8.0), None);
                }
                spots.set(spot, rect.intersect(ui.clip_rect()));
            };

            let face_index = self.face_index();
            let faces = self.faces.list();
            let s = &mut self.settings;

            let style = ui.scope(|ui| {
                heading(ui, "Style");
                let p = &mut s.params;
                style_picker(ui, &mut p.style, p.ink, p.paper, p.backdrop);
                match s.params.style {
                    Style::Photo => {
                        slider(ui, "Glyph contrast", &mut s.params.glyph_contrast, 0.0..=1.0, 0.55);
                    }
                    Style::Color => {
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
            });
            place(ui, Spot::Style, style.response.rect);

            let finest = match &self.source {
                Some(src) => engine::max_cols(src.width, src.height, faces[face_index].aspect),
                None => engine::MAX_COLS,
            };
            let count = match self.geo {
                Some(g) => format!("{} × {} characters", g.cols, g.rows),
                None => format!("{} characters wide", s.cols),
            };
            // The slider shows what this photo can take, but the look keeps
            // the fineness that was asked for, so a small photo does not
            // lower it for the next, larger one.
            let coarsest = engine::MIN_COLS.min(finest);
            let mut cols = s.cols.clamp(coarsest, finest);
            let fineness = ui.scope(|ui| {
                ui.add_space(12.0);
                let title = RichText::new("Fineness").font(bold(13.5)).color(WHITE);
                let slider = slider_block(ui, title, &count, |ui| {
                    ui.add(egui::Slider::new(&mut cols, coarsest..=finest).logarithmic(true).show_value(false))
                });
                if slider.on_hover_text("More characters = finer render, closer to the photo").changed() {
                    s.cols = cols;
                }
                ui.spacing_mut().interact_size.y = 14.0;
                ui.add_space(-8.0);
                ui.horizontal(|ui| {
                    hint(ui, "Fewer, bolder");
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| hint(ui, "More, finer"));
                });
            });
            place(ui, Spot::Fineness, fineness.response.rect);
            ui.add_space(8.0);

            ui.spacing_mut().item_spacing.y = 0.0;
            let inner = |ui: &mut egui::Ui| ui.spacing_mut().item_spacing.y = 8.0;
            let filter = fold(ui, "Colour filter", &filter_summary(&s.params), |ui| {
                inner(ui);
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
                let posterize = slider_block(ui, "Posterize", &steps, |ui| {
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
            });

            let characters = fold(ui, "Characters", charset_name(s.charset), |ui| {
                inner(ui);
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
            });

            let tone = fold(ui, "Tone", tone_summary(&s.params), |ui| {
                inner(ui);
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
            });
            place(ui, Spot::Adjust, filter.union(characters).union(tone));

            let summary = self.preset_summary();
            let presets = fold(ui, "Presets", &summary, |ui| {
                inner(ui);
                self.preset_controls(ui);
            });
            place(ui, Spot::Presets, presets);

            if self.layout.compact {
                let more = fold(ui, "More export options", &self.output_size(), |ui| {
                    inner(ui);
                    self.export_size(ui);
                    export = export.or(self.other_exports(ui));
                });
                place(ui, Spot::Export, more);
                // Together with the button pinned right below it.
                let seen = spots.get(Spot::Export);
                spots.set(Spot::Export, if seen.is_positive() { seen.union(pinned) } else { pinned });
            }
            ui.add_space(8.0);
            self.spots = spots;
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
                    self.status =
                        Status::Done(format!("Copied {} × {} characters", grid.geo.cols, grid.geo.rows));
                }
            }
            Some(Export::Batch) => {
                self.batch.open = true;
                self.guide = None;
            }
            None => {}
        }
    }

    /// Saved looks: click one to apply it, or save the current look as one.
    fn preset_controls(&mut self, ui: &mut egui::Ui) {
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
                        if ui.button(RichText::new("Delete").color(WHITE)).clicked() {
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
            .frame(egui::Frame::window(&ctx.global_style()).inner_margin(Margin::same(18)))
            .show(ctx, |ui| {
                let window = ctx.content_rect().size();
                ui.set_width((window.x - 76.0).clamp(240.0, 430.0));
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
                        if report.failed.is_empty() {
                            ui.horizontal(|ui| {
                                check_mark(ui);
                                ui.label(RichText::new(batch_summary(report)).color(WHITE));
                            });
                        } else {
                            error_notice(ui, &batch_summary(report));
                            egui::ScrollArea::vertical().max_height((window.y - 380.0).clamp(40.0, 120.0)).show(ui, |ui| {
                                for (path, reason) in &report.failed {
                                    hint(ui, &format!("{}: {reason}", file_name(path)));
                                }
                            });
                        }
                    }
                    Some(Err(e)) => {
                        ui.add_space(6.0);
                        error_notice(ui, e);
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

    /// What the closed Presets section says: the preset in use, or how many
    /// there are.
    fn preset_summary(&self) -> String {
        let active = self.active_preset.as_deref();
        let in_use = self
            .presets
            .iter()
            .find(|p| active.is_some_and(|name| same_name(name, &p.name)) && p.look == self.settings);
        match (in_use, self.presets.len()) {
            (Some(preset), _) => preset.name.clone(),
            (None, 0) => "None saved".to_owned(),
            (None, n) => format!("{n} saved"),
        }
    }

    fn output_size(&self) -> String {
        match self.geo {
            Some(g) => format!("{} × {} px", g.out_w(), g.out_h()),
            None => "—".to_owned(),
        }
    }

    /// The part that stays in place. Returns what the user asked for, if
    /// anything.
    fn export_controls(&mut self, ui: &mut egui::Ui) -> Option<Export> {
        ui.add_space(8.0);
        let compact = self.layout.compact;
        if !compact {
            self.export_size(ui);
        }
        let save = ui
            .add_enabled_ui(self.can_export(), |ui| primary_button(ui, "Save PNG"))
            .inner
            .on_hover_text("Ctrl+S. Never smaller than your photo; glyphs are redrawn at full size, so they stay sharp.");
        if save.clicked() {
            Some(Export::Png)
        } else if !compact {
            self.other_exports(ui)
        } else {
            None
        }
    }

    fn can_export(&self) -> bool {
        self.grid.is_some() && !self.exporting
    }

    fn export_size(&mut self, ui: &mut egui::Ui) {
        value_row(ui, "Output size", &self.output_size());
        segmented(ui, &mut self.settings.export_scale, &[(1, "1×"), (2, "2×"), (3, "3×"), (4, "4×")]);
    }

    /// Everything but PNG.
    fn other_exports(&mut self, ui: &mut egui::Ui) -> Option<Export> {
        let mut action = None;
        ui.add_enabled_ui(self.can_export(), |ui| {
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 16.0) / 3.0;
                let others =
                    [("Save JPG", Export::Jpeg), ("Save text", Export::TextFile), ("Copy text", Export::Clipboard)];
                for (label, export) in others {
                    if choice_button(ui, vec2(w, 30.0), false, label).clicked() {
                        action = Some(export);
                    }
                }
            });
        });
        let many = choice_button(ui, vec2(ui.available_width(), 30.0), false, "Batch export…")
            .on_hover_text("Render many photos with this look. You can also drop several photos on the window.");
        if many.clicked() {
            action = Some(Export::Batch);
        }
        action
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let guide = choice_button(ui, vec2(66.0, 30.0), self.guide.is_some(), "Guide")
                .on_hover_text("A short tour of the app (F1)");
            if guide.clicked() {
                self.guide = Some(self.start_guide());
            }
            ui.add_space(4.0);
            let view = ui.add_enabled_ui(self.grid.is_some(), |ui| {
                let ppp = ui.ctx().pixels_per_point();
                let compare = choice_button(ui, vec2(82.0, 30.0), self.compare, "Compare")
                    .on_hover_text("Drag the divider to compare with the original");
                if compare.clicked() {
                    self.compare = !self.compare;
                }
                if choice_button(ui, vec2(40.0, 30.0), false, "1:1")
                    .on_hover_text("One output pixel per screen pixel")
                    .clicked()
                {
                    self.view.zoom = 1.0 / (self.fit_scale * ppp).max(1e-6);
                }
                if choice_button(ui, vec2(40.0, 30.0), false, "Fit").on_hover_text("Double-click the image").clicked() {
                    self.view = View::fit();
                }
                if self.grid.is_some() {
                    let percent = self.fit_scale * self.view.zoom * ppp * 100.0;
                    ui.label(readout(format!("{percent:.0}%")));
                }
                compare.rect
            });
            self.spots.set(Spot::View, Rect::from_x_y_ranges(view.response.rect.x_range(), view.inner.y_range()));
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                let Some(src) = &self.source else { return };
                // The size comes first in the layout so that a long name is
                // what gets cut off.
                let size = readout(format!("{} × {} px", src.width, src.height));
                let name = RichText::new(&src.name).font(bold(13.5)).color(WHITE);
                let wide = ui.available_width();
                if wide < 50.0 {
                    return;
                }
                let with_size = wide > 210.0;
                let room = if with_size { wide - 120.0 } else { wide };
                ui.scope(|ui| {
                    ui.set_max_width(room);
                    ui.add(egui::Label::new(name).truncate()).on_hover_text(&src.name);
                });
                if with_size {
                    ui.add(egui::Label::new(size).truncate());
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            if let Some(run) = &self.batch.running {
                ui.label(RichText::new(format!("Batch: {} of {}", run.done + 1, run.total)).size(12.5).color(WHITE));
            } else if ui.available_width() < 560.0 {
                // The message on the left needs the room.
            } else if self.grid.is_some() {
                hint(ui, "Scroll to zoom, drag to move, double-click to fit");
            } else {
                hint(ui, "F1 opens the guide");
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                let pending = self.loading || self.exporting || self.sent_generation > self.shown_generation;
                if pending && self.source.is_some() || self.loading || self.batch.running.is_some() {
                    ui.add(egui::Spinner::new().size(12.0).color(WHITE));
                }
                let (text, color) = match &self.status {
                    Status::Error(text) => return error_notice(ui, text),
                    Status::Done(text) => {
                        check_mark(ui);
                        (text, WHITE)
                    }
                    Status::Working(text) => (text, TEXT),
                    Status::Idle(text) => (text, MUTED),
                };
                ui.add(egui::Label::new(RichText::new(text).size(12.5).color(color)).truncate());
            });
        });
    }

    // ------------------------------------------------------------- guide --

    fn start_guide(&mut self) -> Guide {
        // Only one thing on top at a time. A running batch carries on.
        self.batch.open = false;
        Guide::new()
    }

    fn show_guide(&mut self, ctx: &egui::Context) {
        let offer_sample = self.source.is_none() && !self.loading;
        let Some(guide) = &mut self.guide else { return };
        match guide.show(ctx, &self.spots, offer_sample) {
            Outcome::Stay => {}
            Outcome::Close => self.guide = None,
            Outcome::TrySample => self.load_sample(),
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, CANVAS);

        if !rect.is_positive() {
            return; // Nothing to draw on, as while minimized.
        }

        let Some(grid) = self.grid.clone() else {
            self.empty_state(ui, &painter, rect, &response);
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
            compare_divider(&painter, x, rect, 13.0);
            let knob = pos2(x, rect.center().y);
            let font = bold(12.0);
            let y = rect.top() + 14.0;
            for (anchor, dx, label) in [(Align2::RIGHT_CENTER, -12.0, "Original"), (Align2::LEFT_CENTER, 12.0, "ASCII")] {
                let pos = pos2(x + dx, y);
                let text_rect = painter.text(pos, anchor, label, font.clone(), Color32::TRANSPARENT);
                painter.rect_filled(text_rect.expand2(vec2(6.0, 3.0)), 4.0, Color32::from_black_alpha(190));
                painter.text(pos, anchor, label, font.clone(), WHITE);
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

    fn empty_state(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, response: &egui::Response) {
        let ctx = ui.ctx().clone();
        let hovering_file = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if self.source.is_some() || self.loading {
            painter.text(rect.center(), Align2::CENTER_CENTER, "Rendering…", FontId::proportional(14.0), MUTED);
            return;
        }

        let zone = rect.shrink(if self.layout.compact { 12.0 } else { 20.0 });
        let hot = hovering_file || response.hovered();
        let stroke = Stroke::new(1.0, if hot { WHITE } else { Color32::from_gray(70) });
        let corners = [zone.left_top(), zone.right_top(), zone.right_bottom(), zone.left_bottom(), zone.left_top()];
        painter.extend(egui::Shape::dashed_line(&corners, stroke, 6.0, 6.0));

        // The sphere shows what the app does: photo on the left of the
        // divider, characters on the right. The divider follows the pointer.
        // It makes way for the words and buttons when there is little room.
        let text_height = 136.0;
        let room = (zone.height() - text_height - 24.0).min(zone.width() - 40.0);
        let wanted = (room.min(zone.height() * 0.5) / 20.0).floor() * 20.0;
        let mut below = zone.center().y;
        if wanted >= 80.0 {
            let hero = self.hero(&ctx, wanted.min(360.0));
            let (original, ascii, size) = (hero.original.id(), hero.ascii.id(), hero.size);
            let top = zone.center().y - (size.y + text_height) / 2.0;
            let picture = Rect::from_min_size(pos2(zone.center().x - size.x / 2.0, top), size);
            let split = match response.hover_pos() {
                Some(p) => ((p.x - picture.left()) / picture.width()).clamp(0.0, 1.0),
                None => 0.5,
            };
            let split = ctx.animate_value_with_time(Id::new("hero-split"), split, 0.12);
            let x = picture.left() + picture.width() * split;
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let left = Rect::from_min_max(picture.min, pos2(x, picture.bottom()));
            let right = Rect::from_min_max(pos2(x, picture.top()), picture.max);
            painter.with_clip_rect(left.intersect(rect)).image(original, picture, uv, Color32::WHITE);
            painter.with_clip_rect(right.intersect(rect)).image(ascii, picture, uv, Color32::WHITE);
            compare_divider(painter, x, picture, 10.0);
            below = picture.bottom();
        }

        let line = |y: f32| pos2(zone.center().x, below + y);
        let about = match zone.width() {
            w if w > 440.0 => "or click to choose one. JPG, PNG, WEBP, BMP, GIF and TIFF all work.",
            _ => "or click to choose one",
        };
        // Heights of the title, the line under it and the buttons: under the
        // sphere, centred without it, or squeezed into a strip.
        let (title, subtitle, buttons) = match zone.height() {
            _ if wanted >= 80.0 => (38.0, Some(66.0), 114.0),
            h if h >= 136.0 => (-43.0, Some(-15.0), 33.0),
            _ => (-22.0, None, 19.0),
        };
        painter.text(line(title), Align2::CENTER_CENTER, "Drop a photo here", bold(24.0), WHITE);
        if let Some(subtitle) = subtitle {
            painter.text(line(subtitle), Align2::CENTER_CENTER, about, FontId::proportional(13.5), MUTED);
        }
        if response.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let browse = response.clicked();

        let gap = 10.0;
        let width = ((zone.width() - 16.0 - gap) / 2.0).min(136.0);
        let row = Rect::from_center_size(line(buttons), vec2(width * 2.0 + gap, 34.0));
        let mut pressed = [false; 2];
        ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (pressed, label) in pressed.iter_mut().zip(["Try a sample", "Show me around"]) {
                    *pressed = choice_button(ui, vec2(width, 34.0), false, label).clicked();
                }
            });
        });
        match pressed {
            [true, _] => self.load_sample(),
            [_, true] => self.guide = Some(self.start_guide()),
            _ if browse => self.open_dialog(&ctx),
            _ => {}
        }
    }

    /// The start screen's sphere, rendered by the engine so that it is exactly
    /// what the app produces, at the sharpness of this screen.
    fn hero(&mut self, ctx: &egui::Context, width: f32) -> &Hero {
        let ppp = ctx.pixels_per_point();
        let key = (width as u32, (ppp * 100.0) as u32);
        if self.hero.as_ref().is_none_or(|hero| hero.key != key) {
            let face = Typeface::builtin();
            let cw = (6.5f32.min(width / 32.0) * ppp).round().max(3.0);
            let cols = (width * ppp / cw).round() as u32;
            let side = (width * ppp) as u32;
            let source = Source::from_image(String::new(), &sample::orb(side, 0));
            let geo = engine::geometry(side, side, cols, face.aspect, 1);
            let chars = face.resolve_chars(&(' '..='~').collect::<String>());
            let paper = [CANVAS.r(); 3];
            let params = Params { style: Style::Mono, ink: [255; 3], paper, ..Params::default() };
            let set = GlyphSet::new(&face, &chars, params.weight);
            let grid = engine::build_grid(&source, &face, &set, geo, &params);
            let atlas = Atlas::new(&grid.face, &grid.chars, cw as usize, grid.weight);
            let ascii = engine::render(&grid, &atlas, 0, 0, geo.cols as usize, geo.rows as usize);
            let size = vec2(ascii.w as f32, ascii.h as f32) / ppp;
            let original = sample::orb(side, CANVAS.r());
            let original = ColorImage::from_rgb([side as usize; 2], original.as_raw());
            let ascii = ColorImage::from_rgb([ascii.w, ascii.h], &ascii.data);
            self.hero = Some(Hero {
                key,
                original: ctx.load_texture("hero-original", original, TextureOptions::LINEAR),
                ascii: ctx.load_texture("hero-ascii", ascii, TextureOptions::LINEAR),
                size,
            });
        }
        self.hero.as_ref().expect("the hero was just made")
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
        if ctx.input(|i| i.key_pressed(Key::F1)) {
            self.guide = match self.guide {
                Some(_) => None,
                None => Some(self.start_guide()),
            };
        }
        if save && !self.exporting {
            self.export_image(ImageFormat::Png);
        }

        if ctx.input(|i| i.key_pressed(Key::F11)) {
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        }

        self.layout = Layout::for_window(ctx.content_rect().size());
        let controls = egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(18, 0));
        if !self.layout.stacked {
            egui::Panel::left(Id::new("controls"))
                .exact_size(self.layout.controls)
                .resizable(false)
                .show_separator_line(true)
                .frame(controls)
                .show(ui, |ui| self.controls(ui));
        }
        egui::Panel::top(Id::new("toolbar"))
            .exact_size(50.0)
            .show_separator_line(true)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(16, 0)))
            .show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom(Id::new("status"))
            .exact_size(34.0)
            .show_separator_line(true)
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(16, 0)))
            .show(ui, |ui| self.status_bar(ui));
        if self.layout.stacked {
            egui::Panel::bottom(Id::new("controls-below"))
                .exact_size(self.layout.controls)
                .resizable(false)
                .show_separator_line(true)
                .frame(controls)
                .show(ui, |ui| self.controls(ui));
        }

        // Settings may have changed above: request the matching render now so
        // the canvas never waits an extra frame.
        self.sync();

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(CANVAS))
            .show(ui, |ui| self.canvas(ui));

        self.batch_window(&ctx);
        self.show_guide(&ctx);
        if self.intro.as_mut().is_some_and(|intro| intro.show(&ctx)) {
            self.intro = None;
        }
    }
}

// -------------------------------------------------------------- helpers --

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// What the closed "Colour filter" section says.
fn filter_summary(p: &Params) -> String {
    let d = Params::default();
    let posterized = p.posterize > 1;
    if p.style == Style::Mono {
        return if posterized { "Posterized" } else { "Not used in Mono" }.to_owned();
    }
    let adjusted = p.hue != d.hue || p.warmth != d.warmth || posterized;
    match (p.filter, adjusted) {
        (Filter::None, false) => "None".to_owned(),
        (Filter::None, true) => "Adjusted".to_owned(),
        (filter, false) => filter.label().to_owned(),
        (filter, true) => format!("{}, adjusted", filter.label()),
    }
}

/// What the closed "Characters" section says: the set's name on its own.
fn charset_name(charset: usize) -> &'static str {
    let label = CHARSETS[charset].1;
    label.split(" ·").next().unwrap_or(label).trim_end_matches('…')
}

/// What the closed "Tone" section says.
fn tone_summary(p: &Params) -> &'static str {
    let d = Params::default();
    let same = p.brightness == d.brightness
        && p.contrast == d.contrast
        && p.saturation == d.saturation
        && p.edge == d.edge
        && p.density == d.density
        && p.invert == d.invert;
    if same { "Default" } else { "Adjusted" }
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

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
