//! Clicks through the real window without opening one.

use super::*;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Shape};
use std::time::{Duration, Instant};

struct Rig {
    ctx: egui::Context,
    app: App,
    frame: eframe::Frame,
    size: Vec2,
    time: f64,
    texts: Vec<(String, Rect)>,
}

fn collect_texts(shape: &Shape, clip: Rect, texts: &mut Vec<(String, Rect)>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_texts(s, clip, texts)),
        Shape::Text(text) => {
            let rect = text.visual_bounding_rect();
            if clip.contains(rect.center()) {
                texts.push((text.galley.text().to_owned(), rect));
            }
        }
        _ => {}
    }
}

impl Rig {
    fn new(size: Vec2) -> Self {
        let ctx = egui::Context::default();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), Vec::new());
        // Never touch the presets of whoever runs the tests.
        app.preset_dir = None;
        app.presets.clear();
        app.intro = None;
        let frame = eframe::Frame::_new_kittest();
        Self { ctx, app, frame, size, time: 0.0, texts: Vec::new() }
    }

    fn step(&mut self, events: Vec<Event>) {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            max_texture_side: Some(8192),
            focused: true,
            events,
            ..RawInput::default()
        };
        let (app, frame) = (&mut self.app, &mut self.frame);
        let output = self.ctx.clone().run_ui(input, |ui| eframe::App::ui(app, ui, frame));
        self.texts.clear();
        for shape in &output.shapes {
            collect_texts(&shape.shape, shape.clip_rect, &mut self.texts);
        }
    }

    /// Let animations finish.
    fn settle(&mut self) {
        for _ in 0..20 {
            self.step(Vec::new());
        }
    }

    fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t == text)
    }

    fn point_at(&mut self, pos: Pos2) {
        self.step(vec![Event::PointerMoved(pos)]);
    }

    fn click_at(&mut self, pos: Pos2) {
        self.point_at(pos);
        for pressed in [true, false] {
            let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
            self.step(vec![Event::PointerButton { pos, button, pressed, modifiers }]);
        }
        self.settle();
    }

    /// Click the topmost thing with exactly this text.
    fn click(&mut self, text: &str) {
        let found = self.texts.iter().rev().find(|(t, _)| t == text).map(|(_, rect)| rect.center());
        self.click_at(found.unwrap_or_else(|| panic!("“{text}” is not on screen")));
    }

    /// Scroll the controls until `text` is on screen.
    fn scroll_to(&mut self, text: &str) {
        let over = self.app.spots.get(Spot::Open).center_bottom() + vec2(0.0, 30.0);
        if self.shows(text) {
            return;
        }
        // To the top first, then down in small steps.
        for (i, delta) in [2000.0].into_iter().chain([-60.0; 30]).enumerate() {
            self.point_at(over);
            self.step(vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, delta),
                phase: egui::TouchPhase::Move,
                modifiers: Modifiers::NONE,
            }]);
            // Scrolling is smoothed over a few frames.
            for _ in 0..if i == 0 { 20 } else { 5 } {
                self.step(Vec::new());
            }
            if self.shows(text) {
                return;
            }
        }
        panic!("“{text}” cannot be reached at {:?}", self.size);
    }

    fn press(&mut self, key: Key) {
        for pressed in [true, false] {
            let (physical_key, repeat, modifiers) = (None, false, Modifiers::NONE);
            self.step(vec![Event::Key { key, physical_key, pressed, repeat, modifiers }]);
        }
        self.settle();
    }

    fn wait_for_render(&mut self) {
        let start = Instant::now();
        while self.app.grid.is_none() || self.app.sent_generation > self.app.shown_generation {
            assert!(start.elapsed() < Duration::from_secs(30), "the render never arrived");
            std::thread::sleep(Duration::from_millis(5));
            self.step(Vec::new());
        }
        self.settle();
    }
}

const NORMAL: Vec2 = vec2(1400.0, 880.0);
/// Half of a laptop screen, a short strip, a phone-like column and the
/// smallest the window goes.
const SMALL: [Vec2; 4] = [vec2(683.0, 690.0), vec2(1000.0, 430.0), vec2(520.0, 900.0), vec2(480.0, 420.0)];

#[test]
fn the_guide_walks_through_every_part_of_the_window() {
    for size in SMALL.into_iter().chain([NORMAL, vec2(2560.0, 1400.0)]) {
        let mut rig = Rig::new(size);
        rig.settle();
        rig.click("Guide");
        for (i, spot) in [
            Spot::Open,
            Spot::Style,
            Spot::Fineness,
            Spot::Adjust,
            Spot::Presets,
            Spot::View,
            Spot::Export,
        ]
        .into_iter()
        .enumerate()
        {
            assert!(rig.shows(&format!("{} of 7", i + 1)), "step {} at {size:?}", i + 1);
            assert_eq!(rig.app.guide.as_ref().map(Guide::spot), Some(spot));
            // Whatever is being explained is on screen, and so is the way on.
            let lit = rig.app.spots.get(spot);
            let window = Rect::from_min_size(Pos2::ZERO, size);
            assert!(lit.height() > 20.0 && window.contains_rect(lit), "{spot:?} is at {lit:?} in {size:?}");
            let next = if spot == Spot::Export { "Done" } else { "Next" };
            let button = rig.texts.iter().rev().find(|(t, _)| t == next).expect("a way on").1;
            assert!(window.contains_rect(button) && !lit.intersects(button), "{spot:?}: {next} at {button:?}");
            rig.click(next);
        }
        assert!(rig.app.guide.is_none());
    }
}

#[test]
fn the_guide_works_from_the_keyboard_and_can_be_left_at_any_time() {
    let mut rig = Rig::new(NORMAL);
    rig.settle();
    rig.press(Key::F1);
    assert!(rig.shows("1 of 7"));
    rig.press(Key::Enter);
    assert!(rig.shows("2 of 7"));
    rig.click("Back");
    assert!(rig.shows("1 of 7"));
    for _ in 0..4 {
        rig.press(Key::ArrowRight);
    }
    rig.press(Key::ArrowLeft);
    assert!(rig.shows("4 of 7"));
    rig.press(Key::Escape);
    assert!(rig.app.guide.is_none());
    rig.click("Show me around");
    rig.click("Skip");
    assert!(rig.app.guide.is_none());
}

#[test]
fn only_the_lit_part_reacts_during_the_guide() {
    let mut rig = Rig::new(NORMAL);
    rig.settle();
    rig.click("Guide");
    rig.click("Next");
    rig.click("Mono");
    assert!(rig.app.settings.params.style == Style::Mono);
    // The export size is outside the lit part.
    rig.click("3×");
    assert_eq!(rig.app.settings.export_scale, 1);
    rig.press(Key::Escape);
    rig.click("3×");
    assert_eq!(rig.app.settings.export_scale, 3);
}

#[test]
fn the_sample_opens_like_a_photo() {
    let mut rig = Rig::new(NORMAL);
    rig.settle();
    assert!(rig.shows("Open photo…"));
    rig.click("Try a sample");
    rig.wait_for_render();
    assert!(rig.shows("Open another photo…") && rig.shows(sample::NAME) && rig.shows("1600 × 1200 px"));
    rig.click("Compare");
    assert!(rig.app.compare && rig.shows("Original"));
    rig.click("Copy text");
    assert!(matches!(&rig.app.status, Status::Done(text) if text.starts_with("Copied")));
}

#[test]
fn closed_sections_say_what_is_set_inside() {
    let mut rig = Rig::new(NORMAL);
    rig.settle();
    assert!(rig.shows("None") && rig.shows("Detailed") && rig.shows("Default") && rig.shows("None saved"));
    assert!(!rig.shows("Synthwave"));
    rig.click("Colour filter");
    rig.click("Synthwave");
    assert!(rig.app.settings.params.filter == Filter::Gradient(0));
    rig.click("Colour filter");
    assert!(rig.shows("Synthwave") && !rig.shows("Cyber"));
    rig.app.settings.params.brightness = 0.3;
    rig.app.settings.params.warmth = 0.2;
    rig.settle();
    assert!(rig.shows("Adjusted") && rig.shows("Synthwave, adjusted"));
    rig.app.settings.params.style = Style::Mono;
    rig.settle();
    assert!(rig.shows("Not used in Mono"));
}

#[test]
fn a_look_is_saved_and_applied_from_the_presets_section() {
    let dir = std::env::temp_dir().join(format!("asciify-ui-presets-{}", std::process::id()));
    let mut rig = Rig::new(NORMAL);
    rig.app.preset_dir = Some(dir.clone());
    rig.app.settings.params.style = Style::Mono;
    rig.settle();
    rig.click("Presets");
    rig.click("Name this look");
    rig.step(vec![Event::Text("Newsprint".to_owned())]);
    rig.settle();
    rig.click("Save");
    assert_eq!(rig.app.presets.len(), 1);
    assert!(matches!(&rig.app.status, Status::Done(_)));

    rig.click("Photo");
    assert!(rig.shows("edited") && rig.shows("Update preset"));
    rig.click("Newsprint");
    assert!(rig.app.settings.params.style == Style::Mono);
    // Closed, the section names the preset in use.
    rig.click("Presets");
    assert!(rig.shows("Newsprint") && !rig.shows("Save"));
    std::fs::remove_dir_all(&dir).expect("the presets folder was made by this test");
}

#[test]
fn every_size_keeps_every_control_within_reach() {
    for size in SMALL {
        let mut rig = Rig::new(size);
        rig.settle();
        rig.click("Try a sample");
        rig.wait_for_render();
        let window = Rect::from_min_size(Pos2::ZERO, size);
        for text in ["Open another photo…", "Save PNG", "Guide", "Compare", "Fit", "1:1"] {
            let found = rig.texts.iter().find(|(t, _)| t == text);
            assert!(found.is_some_and(|(_, rect)| window.contains_rect(*rect)), "“{text}” at {size:?}");
        }
        // The rest is reached by scrolling the controls.
        for section in ["Style", "Fineness", "Colour filter", "Characters", "Tone", "Presets"] {
            rig.scroll_to(section);
        }
        if rig.app.layout.compact {
            rig.scroll_to("More export options");
            rig.click("More export options");
        }
        rig.scroll_to("2×");
        rig.click("2×");
        assert_eq!(rig.app.settings.export_scale, 2);
        rig.scroll_to("Batch export…");
        rig.click("Batch export…");
        assert!(rig.app.batch.open);
        for text in ["Batch export", "Render photos", "Text"] {
            let found = rig.texts.iter().rev().find(|(t, _)| t == text);
            assert!(found.is_some_and(|(_, rect)| window.contains_rect(*rect)), "“{text}” at {size:?}");
        }
    }
}

#[test]
fn resizing_keeps_the_photo_and_the_settings() {
    let mut rig = Rig::new(NORMAL);
    rig.settle();
    rig.click("Try a sample");
    rig.wait_for_render();
    rig.click("Mono");
    // Minimized windows report no size at all.
    for size in [vec2(700.0, 500.0), Vec2::ZERO, vec2(1.0, 1.0), vec2(480.0, 420.0), vec2(300.0, 200.0), NORMAL] {
        rig.size = size;
        rig.settle();
    }
    rig.wait_for_render();
    assert!(rig.app.settings.params.style == Style::Mono && rig.shows(sample::NAME) && rig.shows("Save PNG"));
}

#[test]
fn the_intro_ends_by_itself_and_can_be_skipped() {
    let mut rig = Rig::new(NORMAL);
    rig.app.intro = Some(Intro::new());
    rig.step(Vec::new());
    let mut frames = 1;
    while rig.app.intro.is_some() {
        rig.step(Vec::new());
        frames += 1;
        assert!(frames < 60, "the intro should be over within three seconds");
    }
    assert!(frames > 30);

    // The click that skips it must not press what is underneath.
    rig.settle();
    let sample = rig.texts.iter().find(|(t, _)| t == "Try a sample").expect("the start screen").1.center();
    rig.app.intro = Some(Intro::new());
    rig.step(Vec::new());
    rig.click_at(sample);
    assert!(rig.app.intro.is_none() && !rig.app.loading && rig.app.source.is_none());
    rig.click_at(sample);
    rig.wait_for_render();
}
