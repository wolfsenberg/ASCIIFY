#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod batch;
mod engine;
mod guide;
mod intro;
mod preset;
mod sample;
mod ui;

use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let headless = match args.first().map(String::as_str) {
        Some("--cli") => Some(cli(&args[1..])),
        Some("--batch") => Some(batch_cli(&args[1..])),
        _ => None,
    };
    if let Some(result) = headless {
        let code = match result {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        };
        std::process::exit(code);
    }

    // `asciify <photo>` opens the app with that photo loaded; several photos
    // or a folder open the batch export with them.
    let initial: Vec<PathBuf> = args.iter().map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("ASCIIFY")
            // Starts maximized; this is the size it goes back to.
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([480.0, 420.0])
            .with_maximized(true)
            .with_icon(ui::icon()),
        centered: true,
        ..Default::default()
    };
    let result = eframe::run_native(
        "ASCIIFY",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, initial)))),
    );
    if let Err(e) = result {
        eprintln!("Could not start ASCIIFY: {e}");
        std::process::exit(1);
    }
}

/// Headless render: `asciify --cli <photo> <out.png|jpg|txt> [columns] [color|photo|mono] [scale] [filter]`
fn cli(args: &[String]) -> Result<(), String> {
    let usage = "usage: asciify --cli <photo> <out.png|jpg|txt> [columns] [color|photo|mono] [scale] [filter]";
    let input = args.first().ok_or(usage)?;
    let output = PathBuf::from(args.get(1).ok_or(usage)?);
    let cols: u32 = args.get(2).map(|s| s.parse().map_err(|_| usage)).transpose()?.unwrap_or(200);
    let style = match args.get(3).map(String::as_str) {
        None | Some("color") => engine::Style::Color,
        Some("photo") => engine::Style::Photo,
        Some("mono") => engine::Style::Mono,
        Some(_) => return Err(usage.to_owned()),
    };
    let scale: u32 = args.get(4).map(|s| s.parse().map_err(|_| usage)).transpose()?.unwrap_or(1);
    let filter = match args.get(5) {
        None => engine::Filter::None,
        Some(name) => engine::Filter::from_name(name).ok_or_else(|| {
            let names: Vec<&str> = engine::Filter::all().into_iter().map(engine::Filter::label).collect();
            format!("unknown filter '{name}'. Available: {}", names.join(", "))
        })?,
    };

    let face = engine::Typeface::builtin();
    let chars = face.resolve_chars(&(' '..='~').collect::<String>());
    let params = engine::Params { style, filter, ..engine::Params::default() };
    let recipe = batch::Recipe { face, chars, cols, scale, params };
    let kind = batch::Output::for_path(&output);
    let stats = batch::render_file(&recipe, &recipe.glyph_set(), Path::new(input), &output, kind)?;
    let geo = stats.geo;
    eprintln!(
        "{}x{} chars -> {}x{} px | load {:?} grid {:?} render {:?} save {:?}",
        geo.cols, geo.rows, geo.out_w(), geo.out_h(), stats.load, stats.grid, stats.render, stats.save
    );
    Ok(())
}

/// Headless batch: `asciify --batch <preset> <output folder> <photo or folder>... [--jpg|--txt]`
fn batch_cli(args: &[String]) -> Result<(), String> {
    let usage = "usage: asciify --batch <preset name or file> <output folder> <photo or folder>... [--jpg|--txt]";
    let mut kind = batch::Output::Png;
    let mut plain = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--png" => kind = batch::Output::Png,
            "--jpg" => kind = batch::Output::Jpeg,
            "--txt" => kind = batch::Output::Text,
            other if other.starts_with("--") => return Err(format!("unknown option '{other}'\n{usage}")),
            _ => plain.push(arg.as_str()),
        }
    }
    let [preset, out_dir, photos @ ..] = plain.as_slice() else { return Err(usage.to_owned()) };
    let preset = preset::find(preset)?;
    let paths: Vec<PathBuf> = photos.iter().map(PathBuf::from).collect();
    let inputs = batch::collect_inputs(&paths);
    if inputs.is_empty() {
        return Err(format!("no photos to render\n{usage}"));
    }

    let (recipe, warning) = batch::Recipe::from_look(&preset.look, &mut engine::Faces::discover());
    if let Some(warning) = warning {
        eprintln!("{warning}");
    }
    let never = std::sync::atomic::AtomicBool::new(false);
    let total = inputs.len();
    let report = batch::run(&recipe, &inputs, Path::new(out_dir), kind, &never, |i, input| {
        eprintln!("[{}/{total}] {}", i + 1, input.display());
    })?;
    for (input, reason) in &report.failed {
        eprintln!("failed: {}: {reason}", input.display());
    }
    eprintln!("preset '{}': {} saved to {}, {} failed", preset.name, report.saved.len(), out_dir, report.failed.len());
    if report.failed.is_empty() {
        Ok(())
    } else {
        Err(format!("{} of {total} photos could not be rendered", report.failed.len()))
    }
}
