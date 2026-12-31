//! Rendering files without the preview: one look applied to one photo or to
//! a whole set, so every result gets exactly the same treatment.

use crate::engine::{self, Faces, Geometry, GlyphSet, ImageFormat, Params, Typeface};
use crate::preset::Look;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// File types the app can open.
pub const IMAGE_EXTENSIONS: [&str; 8] = ["jpg", "jpeg", "png", "webp", "bmp", "gif", "tif", "tiff"];

/// A look with its font and characters resolved: ready to render.
#[derive(Clone)]
pub struct Recipe {
    pub face: Typeface,
    pub chars: Vec<char>,
    pub cols: u32,
    pub scale: u32,
    pub params: Params,
}

impl Recipe {
    /// Resolve `look` against the fonts on this computer. The message, if
    /// any, says that the look's font was missing and the built-in one is
    /// used instead.
    pub fn from_look(look: &Look, faces: &mut Faces) -> (Recipe, Option<String>) {
        let (index, warning) = faces.resolve(&look.font, look.font_file.as_deref());
        let face = faces.list()[index].clone();
        let chars = face.resolve_chars(&look.charset_text());
        let recipe = Recipe { face, chars, cols: look.cols, scale: look.export_scale, params: look.params.clone() };
        (recipe, warning)
    }

    pub fn glyph_set(&self) -> GlyphSet {
        GlyphSet::new(&self.face, &self.chars, self.params.weight)
    }
}

/// What a batch writes for each photo.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Output {
    Png,
    Jpeg,
    Text,
}

impl Output {
    pub fn extension(self) -> &'static str {
        match self {
            Output::Png => "png",
            Output::Jpeg => "jpg",
            Output::Text => "txt",
        }
    }

    /// The output a file name asks for; anything that is not JPG or text is PNG.
    pub fn for_path(path: &Path) -> Output {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "jpg" | "jpeg" => Output::Jpeg,
            "txt" => Output::Text,
            _ => Output::Png,
        }
    }
}

/// Size of a finished render and how long each step took.
pub struct Stats {
    pub geo: Geometry,
    pub load: Duration,
    pub grid: Duration,
    pub render: Duration,
    pub save: Duration,
}

/// Render `input` with `recipe` and write it to `output`.
pub fn render_file(recipe: &Recipe, set: &GlyphSet, input: &Path, output: &Path, kind: Output) -> Result<Stats, String> {
    let start = Instant::now();
    // Only the preview shown on screen needs the second image; keep it tiny.
    let (source, _) = engine::load_source(input, 16)?;
    let cols = recipe.cols.clamp(engine::MIN_COLS, engine::MAX_COLS);
    let geo = engine::geometry(source.width, source.height, cols, recipe.face.aspect, recipe.scale);
    let load = start.elapsed();

    let grid = engine::build_grid(&source, &recipe.face, set, geo, &recipe.params);
    drop(source);
    let grid_done = start.elapsed();

    let format = match kind {
        Output::Text => {
            std::fs::write(output, grid.to_text()).map_err(|e| format!("Could not save text: {e}"))?;
            let save = start.elapsed() - grid_done;
            return Ok(Stats { geo, load, grid: grid_done - load, render: Duration::ZERO, save });
        }
        Output::Png => ImageFormat::Png,
        Output::Jpeg => ImageFormat::Jpeg,
    };
    let buf = engine::render_full(&grid);
    let rendered = start.elapsed();
    engine::save_image(&buf, output, format)?;
    Ok(Stats { geo, load, grid: grid_done - load, render: rendered - grid_done, save: start.elapsed() - rendered })
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The photos named by `paths`: files as given, and for each folder the
/// photos directly inside it, by name.
pub fn collect_inputs(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut inputs = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut inside: Vec<PathBuf> = std::fs::read_dir(path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|p| p.is_file() && is_image(p))
                .collect();
            inside.sort();
            inputs.extend(inside);
        } else {
            inputs.push(path.clone());
        }
    }
    inputs
}

/// `<dir>/<stem>-ascii.<ext>`, or `<stem>-ascii-2.<ext>` and so on when that
/// name is already there: a batch never writes over an existing file.
fn free_path(dir: &Path, input: &Path, extension: &str) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "photo".to_owned());
    let mut path = dir.join(format!("{stem}-ascii.{extension}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-ascii-{n}.{extension}"));
        n += 1;
    }
    path
}

/// What a batch did.
#[derive(Default)]
pub struct Report {
    pub saved: Vec<PathBuf>,
    /// Photos that could not be rendered, each with the reason.
    pub failed: Vec<(PathBuf, String)>,
    /// Photos left untouched because the batch was cancelled.
    pub skipped: usize,
}

/// Render every photo in `inputs` with `recipe` into `out_dir`.
///
/// `progress` is called before each photo with its position in the list.
/// A photo that fails is noted and the batch carries on. Setting `cancel`
/// stops the batch before the next photo.
pub fn run(
    recipe: &Recipe,
    inputs: &[PathBuf],
    out_dir: &Path,
    kind: Output,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, &Path),
) -> Result<Report, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("Could not create {}: {e}", out_dir.display()))?;
    let set = recipe.glyph_set();
    let mut report = Report::default();
    for (i, input) in inputs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            report.skipped = inputs.len() - i;
            break;
        }
        progress(i, input);
        let output = free_path(out_dir, input, kind.extension());
        // One unreadable photo must not take the rest of the batch with it.
        let attempt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_file(recipe, &set, input, &output, kind)
        }));
        let failure = match attempt {
            Ok(Ok(_)) => None,
            Ok(Err(e)) => Some(e),
            Err(_) => Some("This file could not be processed".to_owned()),
        };
        match failure {
            None => report.saved.push(output),
            Some(reason) => {
                // `output` did not exist before this attempt, so anything
                // there now is a half-written file.
                let _ = std::fs::remove_file(&output);
                report.failed.push((input.clone(), reason));
            }
        }
    }
    Ok(report)
}

// ----------------------------------------------------------------- tests --

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbImage;

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asciify-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A small photo with some structure: a diagonal colour gradient.
    fn write_photo(path: &Path, w: u32, h: u32, tint: u8) {
        let img = RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 255 / w) as u8, (y * 255 / h) as u8, tint])
        });
        img.save(path).unwrap();
    }

    fn recipe(look: &Look) -> Recipe {
        Recipe::from_look(look, &mut Faces::discover()).0
    }

    #[test]
    fn a_batch_renders_every_photo_and_never_overwrites() {
        let dir = scratch_dir("batch");
        let out = dir.join("out");
        write_photo(&dir.join("a.png"), 240, 160, 40);
        write_photo(&dir.join("b.png"), 120, 300, 200);
        std::fs::write(dir.join("broken.jpg"), b"not a photo").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();

        let inputs = collect_inputs(std::slice::from_ref(&dir));
        let names: Vec<String> = inputs.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a.png", "b.png", "broken.jpg"], "folders expand to the photos inside");

        let look = Look { cols: 60, ..Look::default() };
        let recipe = recipe(&look);
        let never = AtomicBool::new(false);
        let mut seen = Vec::new();
        let report = run(&recipe, &inputs, &out, Output::Png, &never, |i, _| seen.push(i)).unwrap();
        assert_eq!(seen, [0, 1, 2]);
        assert_eq!(report.saved, [out.join("a-ascii.png"), out.join("b-ascii.png")]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, dir.join("broken.jpg"));
        assert!(!out.join("broken-ascii.png").exists(), "a failed photo leaves no file behind");

        // Renders are never smaller than the photo they came from.
        for (file, (w, h)) in [("a-ascii.png", (240, 160)), ("b-ascii.png", (120, 300))] {
            let (rw, rh) = image::image_dimensions(out.join(file)).unwrap();
            assert!(rw >= w && rh >= h, "{file} is {rw}x{rh}, smaller than the photo");
        }

        // A second run keeps the first results and numbers the new ones.
        let before = std::fs::read(out.join("a-ascii.png")).unwrap();
        let again = run(&recipe, &inputs[..1], &out, Output::Png, &never, |_, _| {}).unwrap();
        assert_eq!(again.saved, [out.join("a-ascii-2.png")]);
        assert_eq!(std::fs::read(out.join("a-ascii.png")).unwrap(), before);
        assert_eq!(std::fs::read(out.join("a-ascii-2.png")).unwrap(), before, "the same look gives the same file");

        // Cancelling stops before the next photo.
        let cancelled = AtomicBool::new(true);
        let report = run(&recipe, &inputs, &out, Output::Png, &cancelled, |_, _| {}).unwrap();
        assert!(report.saved.is_empty() && report.failed.is_empty());
        assert_eq!(report.skipped, 3);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_preset_renders_like_the_look_it_was_saved_from() {
        let dir = scratch_dir("preset-render");
        write_photo(&dir.join("photo.png"), 200, 150, 90);
        let mut look = Look { cols: 80, charset: 2, ..Look::default() };
        look.params.filter = engine::Filter::from_name("synthwave").unwrap();
        look.params.hue = 37.5;
        look.params.contrast = 0.2;

        let saved = crate::preset::save(&dir.join("presets"), "Neon", &look).unwrap();
        let loaded = crate::preset::load(&saved.path).unwrap();
        assert_eq!(loaded.look, look);

        let never = AtomicBool::new(false);
        let inputs = [dir.join("photo.png")];
        for (folder, look) in [("direct", &look), ("preset", &loaded.look)] {
            let report = run(&recipe(look), &inputs, &dir.join(folder), Output::Png, &never, |_, _| {}).unwrap();
            assert_eq!(report.saved.len(), 1);
        }
        let direct = std::fs::read(dir.join("direct/photo-ascii.png")).unwrap();
        let preset = std::fs::read(dir.join("preset/photo-ascii.png")).unwrap();
        assert_eq!(direct, preset);

        // And the look really is applied: the default look gives another file.
        let plain = run(&recipe(&Look { cols: 80, ..Look::default() }), &inputs, &dir.join("plain"), Output::Png, &never, |_, _| {}).unwrap();
        assert_ne!(std::fs::read(&plain.saved[0]).unwrap(), direct);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_font_falls_back_with_a_message() {
        let look = Look { font: "No Such Font".to_owned(), ..Look::default() };
        let (recipe, warning) = Recipe::from_look(&look, &mut Faces::discover());
        assert_eq!(recipe.face.name, engine::BUILTIN_FONT);
        assert!(warning.unwrap().contains("No Such Font"));
        let (_, warning) = Recipe::from_look(&Look::default(), &mut Faces::discover());
        assert!(warning.is_none());
    }
}
