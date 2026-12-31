# Changelog

## 1.2.0

### Added
- Presets: save the current look (fineness, style, filter, characters, font
  and tone) under a name and apply it to any other photo with one click.
  Presets can be updated after further changes, replaced or deleted, and are
  kept as small text files that can be copied to another computer.
- Batch export: render any number of photos with the same look into a folder,
  as PNG, JPG or text. Choose the photos in the window or drop several photos
  (or a folder) on it. Existing files are never replaced, a photo that cannot
  be read is reported without stopping the rest, and a batch can be stopped.
- `--batch` command-line mode: render photos or whole folders with a saved
  preset.

### Changed
- Fineness is remembered as it was set. A small photo is still limited to one
  character per pixel, but it no longer lowers the setting for the next photo.

## 1.1.0

### Added
- Colour filters: B&W, Sepia, eight gradient maps (Synthwave, Cyber, Matrix,
  Thermal, Ice, Sunset, Amber, Forest) and a custom two-colour Duotone, each
  with adjustable strength.
- Hue shift, warmth and posterize controls.
- `[filter]` argument for the `--cli` mode.
- The app shows its version under the title.

### Changed
- Fineness now goes up to 2400 characters across (was 1000). The limit adapts
  to the photo: never more than one character per pixel, and always within a
  100 megapixel export with legible glyphs.
- The photo is sampled from a higher-resolution working copy (up to 12
  megapixels, was about 2.7), so fine settings pick up real detail.
- Default fineness raised from 260 to 400 characters.
- Export controls stay pinned at the bottom of the side panel.
- Sampling runs in parallel, so fine settings update faster.

### Fixed
- Very tall or wide photos could exceed the output size limit at fine settings.

## 1.0.0

First release: shape-aware ASCII rendering in Photo, Colour and Mono styles,
live zoomable preview with compare, and PNG, JPG and text export.
