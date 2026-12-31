//! Presets: a look saved under a name, to apply to any other photo.
//!
//! A preset is a small text file of `key = value` lines, one file per preset,
//! named after the preset. Keys that are missing keep their default, and keys
//! this version does not know are skipped, so files stay readable across
//! versions.

use crate::engine::{self, Filter, Params, Style};
use std::path::{Path, PathBuf};

/// Index of the "type your own characters" entry in [`CHARSETS`].
pub const CUSTOM_SET: usize = 7;

/// Character sets: key used in preset files, label, characters.
/// With shape matching the order of the characters does not matter.
pub const CHARSETS: [(&str, &str, &str); 8] = [
    ("detailed", "Detailed · all 95 ASCII characters", ""),
    (
        "classic",
        "Classic ramp",
        " .'`^\",:;Il!i><~+_-?][}{1)(|\\/tfjrxnuvczXYUJCLQ0OZmwqpdbkhao*#MW&8%B@$",
    ),
    ("minimal", "Minimal", " .:-=+*#%@"),
    ("letters", "Letters", " abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"),
    ("digits", "Digits", " 0123456789"),
    ("binary", "Binary", " 01"),
    ("blocks", "Blocks", " ░▒▓█▀▄▌▐"),
    ("custom", "Custom…", ""),
];

/// Largest export scale the app offers.
pub const MAX_EXPORT_SCALE: u32 = 4;

const EXTENSION: &str = "preset";
const MAX_NAME_CHARS: usize = 48;

/// Everything that decides how a render looks, independent of the photo.
#[derive(Clone, PartialEq, Debug)]
pub struct Look {
    /// Characters across. A photo too small for this many uses its own limit.
    pub cols: u32,
    pub export_scale: u32,
    /// Index into [`CHARSETS`].
    pub charset: usize,
    pub custom_chars: String,
    /// Font name, plus the file it came from when it is not a built-in or
    /// system font.
    pub font: String,
    pub font_file: Option<PathBuf>,
    pub params: Params,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            cols: 400,
            export_scale: 1,
            charset: 0,
            custom_chars: " .:oO0@#".to_owned(),
            font: engine::BUILTIN_FONT.to_owned(),
            font_file: None,
            params: Params { style: Style::Photo, ..Params::default() },
        }
    }
}

impl Look {
    /// The characters this look draws with.
    pub fn charset_text(&self) -> String {
        match self.charset {
            0 => (' '..='~').collect(),
            CUSTOM_SET => self.custom_chars.clone(),
            i => CHARSETS[i].2.to_owned(),
        }
    }

    /// The preset file for this look.
    pub fn to_text(&self) -> String {
        let p = &self.params;
        let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
        let style = match p.style {
            Style::Photo => "photo",
            Style::Color => "color",
            Style::Mono => "mono",
        };
        let mut lines: Vec<(&str, String)> = vec![
            ("columns", self.cols.to_string()),
            ("export_scale", self.export_scale.to_string()),
            ("style", style.to_owned()),
            ("glyph_contrast", p.glyph_contrast.to_string()),
            ("backdrop", hex(p.backdrop)),
            ("ink", hex(p.ink)),
            ("paper", hex(p.paper)),
            ("filter", p.filter.label().to_owned()),
            ("filter_strength", p.filter_strength.to_string()),
            ("duotone_shadows", hex(p.duotone[0])),
            ("duotone_highlights", hex(p.duotone[1])),
            ("hue", p.hue.to_string()),
            ("warmth", p.warmth.to_string()),
            ("posterize", p.posterize.to_string()),
            ("charset", CHARSETS[self.charset].0.to_owned()),
            // Quoted, because leading and trailing spaces are characters too.
            ("custom_chars", format!("\"{}\"", self.custom_chars)),
            ("font", self.font.clone()),
        ];
        if let Some(file) = &self.font_file {
            lines.push(("font_file", file.to_string_lossy().into_owned()));
        }
        lines.extend([
            ("weight", p.weight.to_string()),
            ("variety", p.variety.to_string()),
            ("brightness", p.brightness.to_string()),
            ("contrast", p.contrast.to_string()),
            ("saturation", p.saturation.to_string()),
            ("edge", p.edge.to_string()),
            ("density", p.density.to_string()),
            ("invert", p.invert.to_string()),
        ]);
        let mut out = String::from("# ASCIIFY preset\n");
        for (key, value) in lines {
            out.push_str(&format!("{key} = {value}\n"));
        }
        out
    }

    /// Read a preset file. Values outside what the app can produce are pulled
    /// back into range, so a hand-edited file cannot break a render.
    pub fn parse(text: &str) -> Result<Look, String> {
        let mut look = Look::default();
        let mut recognised = 0;
        for (number, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let bad = |what: &str| format!("line {}: {what}", number + 1);
            let (key, value) = line.split_once('=').ok_or_else(|| bad("expected `key = value`"))?;
            let (key, value) = (key.trim(), value.trim());
            let invalid = || bad(&format!("`{value}` is not a valid value for `{key}`"));
            let float = |min: f32, max: f32| -> Result<f32, String> {
                let v: f32 = value.parse().map_err(|_| invalid())?;
                if v.is_finite() { Ok(v.clamp(min, max)) } else { Err(invalid()) }
            };
            let whole = |min: u32, max: u32| -> Result<u32, String> {
                value.parse::<u32>().map(|v| v.clamp(min, max)).map_err(|_| invalid())
            };
            let colour = || parse_hex(value).ok_or_else(invalid);

            let p = &mut look.params;
            match key {
                "columns" => look.cols = whole(engine::MIN_COLS, engine::MAX_COLS)?,
                "export_scale" => look.export_scale = whole(1, MAX_EXPORT_SCALE)?,
                "style" => {
                    p.style = match value.to_ascii_lowercase().as_str() {
                        "photo" => Style::Photo,
                        "color" | "colour" => Style::Color,
                        "mono" => Style::Mono,
                        _ => return Err(invalid()),
                    }
                }
                "glyph_contrast" => p.glyph_contrast = float(0.0, 1.0)?,
                "backdrop" => p.backdrop = colour()?,
                "ink" => p.ink = colour()?,
                "paper" => p.paper = colour()?,
                "filter" => p.filter = Filter::from_name(value).ok_or_else(invalid)?,
                "filter_strength" => p.filter_strength = float(0.0, 1.0)?,
                "duotone_shadows" => p.duotone[0] = colour()?,
                "duotone_highlights" => p.duotone[1] = colour()?,
                "hue" => p.hue = float(-180.0, 180.0)?,
                "warmth" => p.warmth = float(-1.0, 1.0)?,
                "posterize" => p.posterize = whole(1, 8)?,
                "charset" => {
                    look.charset = CHARSETS
                        .iter()
                        .position(|(name, ..)| name.eq_ignore_ascii_case(value))
                        .ok_or_else(invalid)?
                }
                "custom_chars" => {
                    let inner = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'));
                    look.custom_chars = inner.unwrap_or(value).to_owned();
                }
                "font" => look.font = value.to_owned(),
                "font_file" => look.font_file = (!value.is_empty()).then(|| PathBuf::from(value)),
                "weight" => p.weight = float(0.0, 1.0)?,
                "variety" => p.variety = float(0.0, 1.0)?,
                "brightness" => p.brightness = float(-1.0, 1.0)?,
                "contrast" => p.contrast = float(-1.0, 1.0)?,
                "saturation" => p.saturation = float(0.0, 2.0)?,
                "edge" => p.edge = float(0.0, 3.0)?,
                "density" => p.density = float(0.4, 2.5)?,
                "invert" => p.invert = value.parse().map_err(|_| invalid())?,
                // Written by a newer version: skip it.
                _ => continue,
            }
            recognised += 1;
        }
        if recognised == 0 {
            return Err("this is not an ASCIIFY preset".to_owned());
        }
        Ok(look)
    }
}

fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 6 || !digits.is_ascii() {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16).ok();
    Some([channel(0)?, channel(1)?, channel(2)?])
}

// --------------------------------------------------------------- storage --

/// A look saved on disk.
#[derive(Clone, Debug)]
pub struct Preset {
    pub name: String,
    pub look: Look,
    pub path: PathBuf,
}

/// The folder presets are kept in, per user.
pub fn default_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")?.join("ASCIIFY")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/ASCIIFY")
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|home| home.join(".config")))?.join("asciify")
    };
    Some(base.join("presets"))
}

/// Turn what the user typed into a preset name that is also a valid file
/// name on every system. `Err` says what is wrong with it.
pub fn clean_name(typed: &str) -> Result<String, String> {
    let kept: String = typed
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .collect();
    let name: String = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let name: String = name.trim_matches('.').trim().chars().take(MAX_NAME_CHARS).collect();
    let name = name.trim().to_owned();
    if name.is_empty() {
        return Err("Type a name for the preset".to_owned());
    }
    let upper = name.to_ascii_uppercase();
    let device = upper.split('.').next().unwrap_or("");
    let numbered = |prefix: &str| {
        device.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n != "0" && n.chars().all(|c| c.is_ascii_digit()))
    };
    if ["CON", "PRN", "AUX", "NUL"].contains(&device) || numbered("COM") || numbered("LPT") {
        return Err(format!("“{name}” cannot be used as a file name; pick another name"));
    }
    Ok(name)
}

/// Whether two preset names mean the same preset (file names ignore case).
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Read one preset file; the preset is named after the file.
pub fn load(path: &Path) -> Result<Preset, String> {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{} is not a preset file", path.display()))?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("Could not read preset “{name}”: {e}"))?;
    let look = Look::parse(&text).map_err(|e| format!("Preset “{name}”: {e}"))?;
    Ok(Preset { name, look, path: path.to_path_buf() })
}

/// The presets in `dir`, by name, plus how many files could not be read.
/// A folder that does not exist yet has no presets.
pub fn list(dir: &Path) -> (Vec<Preset>, usize) {
    let mut presets = Vec::new();
    let mut unreadable = 0;
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let is_preset = path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION));
        if !is_preset || !path.is_file() {
            continue;
        }
        match load(&path) {
            Ok(preset) => presets.push(preset),
            Err(_) => unreadable += 1,
        }
    }
    presets.sort_by_key(|p| p.name.to_lowercase());
    (presets, unreadable)
}

/// Save `look` as the preset `name` in `dir`, replacing a preset of that name.
pub fn save(dir: &Path, name: &str, look: &Look) -> Result<Preset, String> {
    let name = clean_name(name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not create the presets folder: {e}"))?;
    let path = dir.join(format!("{name}.{EXTENSION}"));
    // Where file names are case-sensitive, "Neon" must still replace "neon".
    for old in list(dir).0 {
        if same_name(&old.name, &name) && old.path != path {
            let _ = std::fs::remove_file(&old.path);
        }
    }
    std::fs::write(&path, look.to_text()).map_err(|e| format!("Could not save preset “{name}”: {e}"))?;
    Ok(Preset { name, look: look.clone(), path })
}

pub fn delete(preset: &Preset) -> Result<(), String> {
    std::fs::remove_file(&preset.path).map_err(|e| format!("Could not delete preset “{}”: {e}", preset.name))
}

/// Find a preset from the command line: a path to a preset file, or the name
/// of a saved preset.
pub fn find(name_or_path: &str) -> Result<Preset, String> {
    let path = Path::new(name_or_path);
    if path.is_file() {
        return load(path);
    }
    let dir = default_dir().ok_or("Could not find the presets folder on this system")?;
    let (presets, _) = list(&dir);
    if let Some(preset) = presets.iter().find(|p| same_name(&p.name, name_or_path)) {
        return Ok(preset.clone());
    }
    let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
    Err(if names.is_empty() {
        format!("no preset or preset file called '{name_or_path}', and no presets are saved in {}", dir.display())
    } else {
        format!("no preset or preset file called '{name_or_path}'. Saved presets: {}", names.join(", "))
    })
}

// ----------------------------------------------------------------- tests --

#[cfg(test)]
mod tests {
    use super::*;

    /// A look with every field away from its default.
    fn unusual_look() -> Look {
        Look {
            cols: 1234,
            export_scale: 3,
            charset: CUSTOM_SET,
            custom_chars: "  .#\"= x ".to_owned(),
            font: "Some Font".to_owned(),
            font_file: Some(PathBuf::from("C:/fonts/Some Font.ttf")),
            params: Params {
                style: Style::Mono,
                backdrop: [1, 2, 3],
                ink: [250, 128, 7],
                paper: [9, 0, 255],
                glyph_contrast: 0.123_456_79,
                brightness: -0.3,
                contrast: 0.7,
                saturation: 1.9,
                edge: 2.25,
                density: 0.45,
                weight: 0.01,
                variety: 0.99,
                invert: true,
                filter: Filter::Gradient(3),
                filter_strength: 0.333_333_34,
                duotone: [[10, 20, 30], [200, 210, 220]],
                hue: -179.5,
                warmth: 0.6,
                posterize: 5,
            },
        }
    }

    fn scratch_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("asciify-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn preset_files_round_trip_exactly() {
        for look in [Look::default(), unusual_look()] {
            assert_eq!(Look::parse(&look.to_text()).unwrap(), look);
        }
        // Every filter and character set survives by name.
        for filter in Filter::all() {
            let mut look = Look::default();
            look.params.filter = filter;
            assert_eq!(Look::parse(&look.to_text()).unwrap().params.filter, filter);
        }
        for charset in 0..CHARSETS.len() {
            let look = Look { charset, ..Look::default() };
            assert_eq!(Look::parse(&look.to_text()).unwrap().charset, charset);
        }
    }

    #[test]
    fn preset_files_are_read_leniently_but_safely() {
        // Missing keys keep their defaults; unknown keys and comments are skipped.
        let look = Look::parse("\u{feff}# note\n\ncolumns = 800\nfrom_the_future = 1\n").unwrap();
        assert_eq!(look, Look { cols: 800, ..Look::default() });

        // Out-of-range values are pulled back into range.
        let look = Look::parse("columns = 999999\nexport_scale = 0\nhue = 900\nposterize = 0\ndensity = -3").unwrap();
        assert_eq!(look.cols, engine::MAX_COLS);
        assert_eq!(look.export_scale, 1);
        assert_eq!(look.params.hue, 180.0);
        assert_eq!(look.params.posterize, 1);
        assert_eq!(look.params.density, 0.4);

        // Nonsense is refused, with the line it is on.
        for (text, line) in [
            ("columns = many", "line 1"),
            ("columns = 400\nink = #12345", "line 2"),
            ("brightness = NaN", "line 1"),
            ("filter = Sparkles", "line 1"),
            ("style = photo\n\njust some words", "line 3"),
        ] {
            let err = Look::parse(text).unwrap_err();
            assert!(err.contains(line), "{text:?} gave {err:?}");
        }
        assert!(Look::parse("").is_err());
        assert!(Look::parse("# only a comment\nunknown = 1").is_err());
    }

    #[test]
    fn preset_names_are_safe_file_names() {
        assert_eq!(clean_name("  Neon   portrait ").unwrap(), "Neon portrait");
        assert_eq!(clean_name("a/b\\c:d*e?f\"g<h>i|j").unwrap(), "abcdefghij");
        assert_eq!(clean_name("..hidden..").unwrap(), "hidden");
        assert_eq!(clean_name(&"x".repeat(200)).unwrap().chars().count(), MAX_NAME_CHARS);
        for bad in ["", "   ", "...", "/\\", "CON", "nul", "com1", "LPT9.old"] {
            assert!(clean_name(bad).is_err(), "{bad:?} should be refused");
        }
        for fine in ["Console", "COM10", "COM0", "Null and void"] {
            assert!(clean_name(fine).is_ok(), "{fine:?} should be allowed");
        }
    }

    #[test]
    fn presets_save_list_replace_and_delete() {
        let dir = scratch_dir("presets");
        assert!(list(&dir).0.is_empty(), "a missing folder has no presets");

        let warm = save(&dir, "Warm film", &unusual_look()).unwrap();
        save(&dir, "clean", &Look::default()).unwrap();
        std::fs::write(dir.join("broken.preset"), "columns = lots").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a preset").unwrap();

        let (presets, unreadable) = list(&dir);
        let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["clean", "Warm film"]);
        assert_eq!(unreadable, 1);
        assert_eq!(presets[1].look, unusual_look());

        // Saving under the same name, in any case, replaces instead of adding.
        save(&dir, "WARM FILM", &Look::default()).unwrap();
        let (presets, _) = list(&dir);
        assert_eq!(presets.len(), 2);
        assert_eq!(presets[1].look, Look::default());
        assert!(same_name(&presets[1].name, &warm.name));

        delete(&presets[0]).unwrap();
        assert_eq!(list(&dir).0.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
