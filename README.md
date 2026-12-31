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

### Controls

| Action | Input |
| --- | --- |
| Open a photo | `Ctrl+O`, drag and drop, or click the empty canvas |
| Save PNG | `Ctrl+S` |
| Zoom | Scroll wheel |
| Pan | Drag |
| Fit to window | Double-click |

## Command line

Render without opening the window:

```sh
asciify --cli <photo> <out.png|jpg|txt> [columns] [color|photo|mono] [scale] [filter]
```

For example, a 600-character Synthwave render at twice the base size:

```sh
asciify --cli photo.jpg render.png 600 photo 2 synthwave
```

## Tests

```sh
cargo test --release
```

## Versions

Releases are tagged (`v1.0.0`, `v1.1.0`, ...) and listed in
[CHANGELOG.md](CHANGELOG.md).
