//! The look of the app: a black and white theme, and the widgets built on it.
//!
//! Colour only appears where it is information (swatches, pickers, the photo).
//! One rule carries the flow: the solid white button is always the next step,
//! and whatever is selected has a white outline.

use crate::engine::{Filter, Style, Typeface};
use crate::sample;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Painter, Rect, RichText, Sense, Stroke, StrokeKind, Vec2,
};
use std::sync::Arc;

/// Behind the picture.
pub const CANVAS: Color32 = Color32::from_gray(20);
pub const PANEL: Color32 = Color32::from_gray(10);
pub const SURFACE: Color32 = Color32::from_gray(30);
pub const SURFACE_HOVER: Color32 = Color32::from_gray(46);
pub const SELECTED: Color32 = Color32::from_gray(58);
pub const LINE: Color32 = Color32::from_gray(44);
pub const TEXT: Color32 = Color32::from_gray(232);
pub const MUTED: Color32 = Color32::from_gray(156);
pub const WHITE: Color32 = Color32::WHITE;
pub const BLACK: Color32 = Color32::from_gray(10);

const RADIUS: u8 = 6;

/// Semibold text, for headings and the main buttons.
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let regular = FontData::from_static(include_bytes!("../assets/fonts/Geist-Regular.ttf"));
    let semibold = FontData::from_static(include_bytes!("../assets/fonts/Geist-SemiBold.ttf"));
    fonts.font_data.insert("geist".to_owned(), Arc::new(regular));
    fonts.font_data.insert("geist-semibold".to_owned(), Arc::new(semibold));
    // The default fonts stay behind Geist for characters it does not have.
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, name) in
        [(FontFamily::Proportional, "geist"), (FontFamily::Name("semibold".into()), "geist-semibold")]
    {
        let mut stack = vec![name.to_owned()];
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(family, stack);
    }
    fonts
}

pub fn apply_theme(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0, SELECTED);
    v.window_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = Color32::from_gray(4);
    v.faint_bg_color = SURFACE;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = Color32::from_gray(78);
    v.selection.stroke = Stroke::new(1.0, WHITE);
    v.hyperlink_color = WHITE;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(RADIUS);
        w.expansion = 0.0;
        w.fg_stroke = Stroke::new(1.0, WHITE);
        w.bg_fill = SURFACE_HOVER;
        w.weak_bg_fill = SURFACE_HOVER;
        w.bg_stroke = Stroke::NONE;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    // An open drop-down, and the title bar of a window.
    v.widgets.open.weak_bg_fill = PANEL;
    v.widgets.open.bg_stroke = Stroke::new(1.0, MUTED);
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    // Also the keyboard focus ring.
    v.widgets.active.bg_stroke = Stroke::new(1.0, WHITE);
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(10.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.slider_rail_height = 3.0;
        // A thin bar that stays visible, so it is clear when there is more.
        s.spacing.scroll.floating_width = 3.0;
        s.spacing.scroll.bar_width = 6.0;
        s.spacing.scroll.dormant_handle_opacity = 0.5;
        s.interaction.selectable_labels = false;
        use egui::{FontFamily::*, TextStyle};
        s.text_styles.insert(TextStyle::Heading, bold(16.0));
        s.text_styles.insert(TextStyle::Body, FontId::new(13.5, Proportional));
        s.text_styles.insert(TextStyle::Button, FontId::new(13.5, Proportional));
        s.text_styles.insert(TextStyle::Small, FontId::new(12.0, Proportional));
        s.text_styles.insert(TextStyle::Monospace, FontId::new(12.5, Monospace));
    });
}

/// Window icon: a white "@" on a black tile.
pub fn icon() -> egui::IconData {
    let size = 64usize;
    let face = Typeface::builtin();
    let cw = 36usize;
    let ch = face.cell_h(cw);
    let mut mask = vec![0u8; cw * ch];
    face.raster('@', cw, ch, 0.6, &mut mask);
    let (ox, oy) = ((size - cw) / 2, size.saturating_sub(ch) / 2);
    let mut rgba = vec![255u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let inside = x >= ox && x < ox + cw && y >= oy && y < oy + ch;
            let ink = if inside { mask[(y - oy) * cw + (x - ox)] } else { 0 };
            let i = (y * size + x) * 4;
            rgba[i..i + 3].fill(ink.max(PANEL.r()));
        }
    }
    egui::IconData { rgba, width: size as u32, height: size as u32 }
}

// ---------------------------------------------------------------- text --

pub fn hint(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(MUTED));
}

/// A measurement: sizes, counts and slider values.
pub fn readout(text: impl Into<String>) -> RichText {
    RichText::new(text).font(FontId::monospace(11.5)).color(MUTED)
}

pub fn heading(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).font(bold(13.5)).color(WHITE));
}

pub fn value_row(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.label(readout(value).color(TEXT));
        });
    });
}

// -------------------------------------------------------------- buttons --

/// A solid button of any colour with its own hover, pressed, focused and
/// disabled states.
pub fn solid_button(ui: &mut egui::Ui, size: Vec2, label: &str, fill: Color32, ink: Color32) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        // Hovering moves the fill towards the middle: white dims, black lifts.
        let shade = |amount: f32| {
            let v = fill.r() as f32;
            Color32::from_gray((v + (128.0 - v) * amount) as u8)
        };
        let (fill, ink) = if !ui.is_enabled() {
            (SURFACE, MUTED)
        } else if response.is_pointer_button_down_on() {
            (shade(0.45), ink)
        } else if response.hovered() {
            (shade(0.22), ink)
        } else {
            (fill, ink)
        };
        let painter = ui.painter();
        painter.rect_filled(rect, RADIUS, fill);
        if response.has_focus() {
            painter.rect_stroke(rect.shrink(3.0), RADIUS - 2, Stroke::new(1.0, ink), StrokeKind::Inside);
        }
        painter.text(rect.center(), Align2::CENTER_CENTER, label, bold(13.5), ink);
    }
    response
}

/// The next step. The side panel shows one of these at a time.
pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    solid_button(ui, vec2(ui.available_width(), 38.0), label, WHITE, BLACK)
}

/// Background of something that can be picked. Returns the colour for its text.
fn paint_choice(painter: &Painter, rect: Rect, selected: bool, response: &egui::Response) -> Color32 {
    let fill = match (selected, response.hovered()) {
        (true, _) => SELECTED,
        (false, true) => SURFACE_HOVER,
        (false, false) => SURFACE,
    };
    painter.rect_filled(rect, RADIUS, fill);
    if selected {
        painter.rect_stroke(rect, RADIUS, Stroke::new(1.0, WHITE), StrokeKind::Inside);
    }
    if response.has_focus() {
        painter.rect_stroke(rect.shrink(3.0), RADIUS - 2, Stroke::new(1.0, WHITE), StrokeKind::Inside);
    }
    if selected { WHITE } else { TEXT }
}

/// A button that stays down while `selected`.
pub fn choice_button(ui: &mut egui::Ui, size: Vec2, selected: bool, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let mut color = paint_choice(ui.painter(), rect, selected, &response);
        if !ui.is_enabled() {
            color = MUTED;
        }
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(13.5), color);
    }
    response
}

pub fn segmented<T: PartialEq + Copy>(ui: &mut egui::Ui, value: &mut T, options: &[(T, &str)]) {
    ui.horizontal(|ui| {
        let gap = 4.0;
        ui.spacing_mut().item_spacing.x = gap;
        let w = (ui.available_width() - gap * (options.len() - 1) as f32) / options.len() as f32;
        for &(option, label) in options {
            if choice_button(ui, vec2(w, 30.0), *value == option, label).clicked() {
                *value = option;
            }
        }
    });
}

// ------------------------------------------------------------ sections --

/// A section that opens when its header is clicked. While closed, `summary`
/// says what is set inside. Returns the area it takes up.
pub fn fold(ui: &mut egui::Ui, title: &str, summary: &str, add_body: impl FnOnce(&mut egui::Ui)) -> Rect {
    use egui::collapsing_header::CollapsingState;
    let id = ui.make_persistent_id(("fold", title));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
    if response.clicked() {
        state.toggle(ui);
    }
    let openness = state.openness(ui.ctx());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
        let hot = response.hovered() || response.has_focus();
        if hot {
            painter.rect_filled(rect.shrink2(vec2(0.0, 4.0)).expand2(vec2(6.0, 0.0)), RADIUS, SURFACE);
        }
        if response.has_focus() {
            let ring = rect.shrink2(vec2(0.0, 4.0)).expand2(vec2(6.0, 0.0));
            painter.rect_stroke(ring, RADIUS, Stroke::new(1.0, WHITE), StrokeKind::Inside);
        }
        let y = rect.center().y;
        let name = painter.text(pos2(rect.left(), y), Align2::LEFT_CENTER, title, bold(13.5), WHITE);
        // The arrow turns from "right" to "down" as the section opens.
        let tip = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
        let center = pos2(rect.right() - 7.0, y);
        let points = [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)].map(|p| center + tip * p);
        painter.line(points.to_vec(), Stroke::new(1.5, if hot { WHITE } else { MUTED }));
        let room = Rect::from_min_max(pos2(name.right() + 12.0, rect.top()), pos2(center.x - 12.0, rect.bottom()));
        painter.with_clip_rect(room.intersect(ui.clip_rect())).text(
            pos2(room.right(), y),
            Align2::RIGHT_CENTER,
            summary,
            FontId::proportional(12.5),
            MUTED.gamma_multiply(1.0 - openness),
        );
    }
    let body = state.show_body_unindented(ui, |ui| {
        add_body(ui);
        ui.add_space(12.0);
    });
    body.map_or(rect, |body| rect.union(body.response.rect))
}

// ------------------------------------------------------------- sliders --

/// Labelled slider with its value on the right. Double-click resets it.
pub fn slider(ui: &mut egui::Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32) {
    slider_with(ui, label, value, range, default, |v| format!("{v:.2}"));
}

/// Like [`slider`], with a custom readout.
pub fn slider_with(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    default: f32,
    readout: impl Fn(f32) -> String,
) {
    let text = readout(*value);
    let response = slider_block(ui, label, &text, |ui| ui.add(egui::Slider::new(value, range).show_value(false)));
    if response.on_hover_text("Double-click to reset").double_clicked() {
        *value = default;
    }
}

/// A label + readout line with a full-width slider tucked right under it.
pub fn slider_block(
    ui: &mut egui::Ui,
    label: impl Into<egui::WidgetText>,
    value: &str,
    add_slider: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 20.0;
        ui.horizontal(|ui| {
            ui.label(label);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(readout(value));
            });
        });
        ui.spacing_mut().slider_width = ui.available_width();
        // A white ring on a grey rail; it fills in when it is used.
        let on = Color32::from_gray(214);
        let v = ui.visuals_mut();
        v.selection.bg_fill = on;
        v.widgets.inactive.bg_fill = SELECTED;
        v.widgets.inactive.fg_stroke = Stroke::new(1.5, on);
        v.widgets.hovered.bg_fill = WHITE;
        v.widgets.active.bg_fill = WHITE;
        let response = add_slider(ui);
        ui.add_space(3.0);
        response
    })
    .inner
}

// -------------------------------------------------------- style and filter --

/// The three styles, each shown as a tiny render of the sample picture.
pub fn style_picker(ui: &mut egui::Ui, current: &mut Style, ink: [u8; 3], paper: [u8; 3], backdrop: [u8; 3]) {
    ui.horizontal(|ui| {
        let gap = 8.0;
        ui.spacing_mut().item_spacing.x = gap;
        let w = (ui.available_width() - gap * 2.0) / 3.0;
        for (style, label, about) in [
            (Style::Photo, "Photo", "Glyphs over a dimmed copy of the photo. Colours match the original exactly."),
            (Style::Color, "Colour", "Coloured characters on a solid background."),
            (Style::Mono, "Mono", "One ink colour: the classic terminal look."),
        ] {
            let (rect, response) = ui.allocate_exact_size(vec2(w, 88.0), Sense::click());
            let response = response.on_hover_text(about);
            if response.clicked() {
                *current = style;
            }
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let color = paint_choice(ui.painter(), rect, *current == style, &response);
            let picture = Rect::from_min_max(rect.min + Vec2::splat(5.0), rect.max - vec2(5.0, 24.0));
            style_thumbnail(ui.painter(), picture, style, ink, paper, backdrop);
            let text = pos2(rect.center().x, rect.bottom() - 12.5);
            ui.painter().text(text, Align2::CENTER_CENTER, label, FontId::proportional(13.0), color);
        }
    });
}

fn style_thumbnail(painter: &Painter, rect: Rect, style: Style, ink: [u8; 3], paper: [u8; 3], backdrop: [u8; 3]) {
    const RAMP: &[u8] = b" .:;+ox%#@";
    let (cols, rows) = (((rect.width() / 4.5) as usize).max(1), 9);
    let cell = vec2(rect.width() / cols as f32, rect.height() / rows as f32);
    let rgb = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let ground = match style {
        Style::Mono => rgb(paper),
        Style::Color => rgb(backdrop),
        Style::Photo => Color32::BLACK,
    };
    painter.rect_filled(rect, 3.0, ground);
    let font = FontId::monospace(cell.y * 1.05);
    // The part of the sample around the sphere, in the shape of the thumbnail.
    let tall = 0.74;
    let wide = tall * (rect.width() / rect.height()) * 3.0 / 4.0;
    for row in 0..rows {
        for col in 0..cols {
            let u = 0.5 + ((col as f32 + 0.5) / cols as f32 - 0.5) * wide;
            let v = 0.5 + ((row as f32 + 0.5) / rows as f32 - 0.5) * tall;
            let color = sample::scene(u, v);
            let light = 0.30 * color[0] + 0.59 * color[1] + 0.11 * color[2];
            let tint = |gain: f32| {
                let c = color.map(|k| (k * gain * 255.0).min(255.0) as u8);
                Color32::from_rgb(c[0], c[1], c[2])
            };
            let min = rect.min + vec2(col as f32 * cell.x, row as f32 * cell.y);
            if style == Style::Photo {
                painter.rect_filled(Rect::from_min_size(min, cell + Vec2::splat(0.4)), 0.0, tint(0.6));
            }
            let glyph = RAMP[(((light - 0.14) * 1.5 * RAMP.len() as f32).max(0.0) as usize).min(RAMP.len() - 1)] as char;
            let glyph_color = if style == Style::Mono { rgb(ink) } else { tint(1.35) };
            painter.text(min + cell * 0.5, Align2::CENTER_CENTER, glyph, font.clone(), glyph_color);
        }
    }
}

/// Two-column grid of filter chips, each with a swatch of its colours.
pub fn filter_grid(ui: &mut egui::Ui, current: &mut Filter, duotone: [[u8; 3]; 2]) {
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
    let color = paint_choice(painter, rect, selected, &response);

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

    painter.text(
        pos2(bar.right() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        color,
    );
    response
}

// ---------------------------------------------------------------- rows --

/// A saved preset: click to apply it, or the cross on the right to delete it.
/// Returns (apply clicked, delete clicked).
pub fn preset_row(ui: &mut egui::Ui, name: &str, current: bool, changed: bool) -> (bool, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let cross_rect = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(22.0));
    let cross = ui.interact(cross_rect, response.id.with("delete"), Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let color = paint_choice(painter, rect, current, &response);
        // Long names are cut off before the cross.
        let room = Rect::from_min_max(rect.min, pos2(cross_rect.left() - 4.0, rect.bottom()));
        let text = painter.with_clip_rect(room.intersect(ui.clip_rect()));
        let y = rect.center().y;
        let drawn = text.text(pos2(rect.left() + 10.0, y), Align2::LEFT_CENTER, name, FontId::proportional(13.0), color);
        if changed {
            text.text(pos2(drawn.right() + 7.0, y), Align2::LEFT_CENTER, "edited", FontId::proportional(12.0), MUTED);
        }
        let hot = cross.hovered() || cross.has_focus();
        if hot {
            painter.rect_filled(cross_rect, 4.0, SELECTED);
        }
        let (c, r) = (cross_rect.center(), 4.0);
        let stroke = Stroke::new(1.5, if hot { WHITE } else { MUTED });
        painter.line_segment([c + vec2(-r, -r), c + vec2(r, r)], stroke);
        painter.line_segment([c + vec2(-r, r), c + vec2(r, -r)], stroke);
    }
    let delete = cross.on_hover_text("Delete this preset").clicked();
    (response.clicked() && !delete, delete)
}

/// A line in the batch window: what it is, the current choice, and a button
/// to change it. Hovering the choice shows `full`. Returns whether the button
/// was clicked.
pub fn pick_row(ui: &mut egui::Ui, label: &str, value: &str, full: &str) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        row_label(ui, label);
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            clicked = ui.button("Choose…").clicked();
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(readout(value).color(TEXT)).truncate()).on_hover_text(full);
            });
        });
    });
    clicked
}

/// The left column of the batch window's rows.
pub fn row_label(ui: &mut egui::Ui, text: &str) {
    ui.allocate_ui_with_layout(vec2(62.0, 20.0), egui::Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(62.0);
        ui.label(text);
    });
}

/// Something went wrong: black on white, so it cannot be missed.
pub fn error_notice(ui: &mut egui::Ui, text: &str) {
    egui::Frame::new().fill(WHITE).corner_radius(4).inner_margin(egui::Margin::symmetric(8, 2)).show(ui, |ui| {
        ui.spacing_mut().interact_size.y = 18.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let (rect, _) = ui.allocate_exact_size(vec2(13.0, 12.0), Sense::hover());
            let corners = vec![rect.center_top(), rect.right_bottom(), rect.left_bottom()];
            ui.painter().add(egui::Shape::closed_line(corners, Stroke::new(1.3, BLACK)));
            let x = rect.center().x;
            ui.painter().vline(x, rect.top() + 4.2..=rect.top() + 7.6, Stroke::new(1.3, BLACK));
            ui.painter().vline(x, rect.top() + 9.0..=rect.top() + 10.3, Stroke::new(1.3, BLACK));
            ui.add(egui::Label::new(RichText::new(text).color(BLACK)).truncate()).on_hover_text(text);
        });
    });
}

pub fn check_mark(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    let c = rect.center();
    let points = vec![c + vec2(-4.5, 0.5), c + vec2(-1.5, 3.5), c + vec2(4.5, -3.5)];
    ui.painter().line(points, Stroke::new(1.6, WHITE));
}

// -------------------------------------------------------------- canvas --

/// The line with a round handle between an original and its render.
pub fn compare_divider(painter: &Painter, x: f32, rect: Rect, radius: f32) {
    painter.vline(x, rect.y_range(), Stroke::new(2.0, WHITE));
    let knob = pos2(x, rect.center().y);
    painter.circle(knob, radius, WHITE, Stroke::new(1.0, BLACK));
    for dir in [-1.0, 1.0] {
        let tip = knob + vec2(dir * radius * 0.62, 0.0);
        let base = knob + vec2(dir * radius * 0.25, 0.0);
        let half = vec2(0.0, radius * 0.34);
        painter.add(egui::Shape::convex_polygon(vec![tip, base - half, base + half], BLACK, Stroke::NONE));
    }
}

pub fn drop_overlay(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, 0.0, Color32::from_black_alpha(200));
    painter.rect_stroke(rect.shrink(12.0), 10.0, Stroke::new(2.0, WHITE), StrokeKind::Inside);
    painter.text(rect.center(), Align2::CENTER_CENTER, "Drop to open", bold(24.0), WHITE);
}
