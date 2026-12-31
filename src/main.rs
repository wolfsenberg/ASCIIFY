#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod engine;

use std::path::{Path, PathBuf};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--cli") {
        let code = match cli(&args[1..]) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        };
        std::process::exit(code);
    }

    // `asciify <photo>` opens the app with that photo loaded.
    let initial = args.first().map(PathBuf::from);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("ASCIIFY")
            .with_inner_size([1400.0, 880.0])
            .with_min_inner_size([920.0, 600.0])
            .with_icon(app::icon()),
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

    let t = std::time::Instant::now();
    let (source, _) = engine::load_source(Path::new(input), 4096)?;
    let face = engine::Typeface::builtin();
    let chars = face.resolve_chars(&(' '..='~').collect::<String>());
    let params = engine::Params { style, filter, ..engine::Params::default() };
    let set = engine::GlyphSet::new(&face, &chars, params.weight);
    let cols = cols.clamp(engine::MIN_COLS, engine::MAX_COLS);
    let geo = engine::geometry(source.width, source.height, cols, face.aspect, scale);
    let t_load = t.elapsed();
    let grid = engine::build_grid(&source, &face, &set, geo, &params);
    let t_grid = t.elapsed();

    let ext = output.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "txt" {
        std::fs::write(&output, grid.to_text()).map_err(|e| format!("Could not save text: {e}"))?;
    } else {
        let format = if ext == "jpg" || ext == "jpeg" { engine::ImageFormat::Jpeg } else { engine::ImageFormat::Png };
        let buf = engine::render_full(&grid);
        let t_render = t.elapsed();
        engine::save_image(&buf, &output, format)?;
        eprintln!(
            "{}x{} chars -> {}x{} px | load {:?} grid {:?} render {:?} save {:?}",
            geo.cols, geo.rows, buf.w, buf.h, t_load, t_grid - t_load, t_render - t_grid, t.elapsed() - t_render
        );
    }
    Ok(())
}
