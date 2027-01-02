# ASCIIFY

Turn a photo into a fine ASCII render that still looks like the photo.

ASCIIFY is a desktop app written in Rust. Open or drop an image, pick how fine
the characters should be, and save the result at full resolution.

## Features

- **Fineness control** from 30 up to 2400 characters across (never more than
  one character per photo pixel), with a live preview.
- **Three styles**
  - **Photo**: glyphs over a dimmed copy of the photo. Every character cell
    averages out to the colour of the original.
  - **Colour**: coloured characters on a solid background.
  - **Mono**: one ink colour on one paper colour, the terminal look.
- **Colour filters**: B&W, Sepia, eight gradient maps (Synthwave, Cyber,
  Matrix, Thermal, Ice, Sunset, Amber, Forest) and a custom Duotone, with
  adjustable strength, plus hue shift, warmth and posterize.
- **Presets**: save a look you like and apply it to any other photo, so a
  whole set gets exactly the same treatment.
- **Batch export**: render many photos with one look in one go.
- **Shape-aware matching**: characters are chosen by how their ink is
  distributed, not only by brightness, so edges and diagonals follow the photo.
- **Sharp exports**: the output is never smaller than the photo, and glyphs are
  redrawn as vectors at the export size (1x to 4x, up to 100 megapixels).
- **Compare** the render with the original using a draggable divider.
- **Export** as PNG, JPG, plain text, or copy the text to the clipboard.
- Character sets, fonts (built-in, system or any `.ttf`/`.otf`), stroke weight,
  brightness, contrast, saturation, edge detail and ink density.

Supported input: JPG, PNG, WEBP, BMP, GIF and TIFF.

## Build and run

Requires Rust 1.92 or newer.

```sh
cargo run --release
```

The executable is written to `target/release/asciify` (`asciify.exe` on Windows).
Passing a file opens it straight away:

```sh
asciify photo.jpg
```

Passing several photos, or a folder, opens the batch export with them.

### Controls

| Action | Input |
| --- | --- |
| Open a photo | `Ctrl+O`, drag and drop, or click the empty canvas |
| Save PNG | `Ctrl+S` |
| Full screen on or off | `F11` |
| Open the guide | `F1`, or the **Guide** button |
| Zoom | Scroll wheel |
| Pan | Drag |
| Fit to window | Double-click |

New to the app? The **Guide** button walks through the window in seven short
steps, and **Try a sample** on the start screen gives you a picture to practise
on.

## Presets and batch export

Once a photo looks the way you want, open **Presets**, type a name and press
**Save**. The preset stores the fineness, style, filter, characters, font and
tone settings, and nothing about the photo itself. Open another photo and click
the preset to give it the same look. If you change something afterwards,
**Update preset** stores the change; the cross deletes a preset.

A photo too small for a preset's fineness is rendered at its own limit of one
character per pixel.

**Batch export…** renders any number of photos with the look currently set:
choose the photos and a folder to save to, pick PNG, JPG or text, and start.
Dropping several photos, or a folder, on the window opens it with those photos.
Each result is saved as `name-ascii`, existing files are never replaced, and a
photo that cannot be read is listed at the end without stopping the others.

Presets are plain text files, one per preset:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\ASCIIFY\presets` |
| macOS | `~/Library/Application Support/ASCIIFY/presets` |
| Linux | `~/.config/asciify/presets` |

Copy a `.preset` file into that folder on another computer to use it there. If
its font is not installed there, the built-in font is used and the app says so.

## Command line

Render without opening the window:

```sh
asciify --cli <photo> <out.png|jpg|txt> [columns] [color|photo|mono] [scale] [filter]
```

For example, a 600-character Synthwave render at twice the base size:

```sh
asciify --cli photo.jpg render.png 600 photo 2 synthwave
```

Render photos, or every photo in a folder, with a saved preset:

```sh
asciify --batch <preset name or file> <output folder> <photo or folder>... [--jpg|--txt]
```

```sh
asciify --batch "Neon portrait" renders shoot/
```

## Tests

```sh
cargo test --release
```

## Fonts

The interface uses [Geist](https://github.com/vercel/geist-font), under the SIL
Open Font License ([assets/fonts/Geist-OFL.txt](assets/fonts/Geist-OFL.txt)).

## Versions

Releases are tagged (`v1.0.0`, `v1.1.0`, `v1.2.0`, ...) and listed in
[CHANGELOG.md](CHANGELOG.md).
