//! The guide: a short walk through the window that lights up one part at a
//! time. The lit part keeps working, so each step can be tried on the spot.

use crate::ui::{bold, solid_button, BLACK, WHITE};
use eframe::egui::{
    self, pos2, vec2, Align, Area, Color32, FontId, Id, Key, LayerId, Margin, Modifiers, Order, Rect, RichText,
    Sense, Stroke, StrokeKind,
};

/// Parts of the window the guide can point at.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Spot {
    Open,
    Style,
    Fineness,
    Adjust,
    Presets,
    View,
    Export,
}

/// Where each part was drawn in this frame.
#[derive(Clone, Copy)]
pub struct Spots([Rect; 7]);

impl Default for Spots {
    fn default() -> Self {
        Self([Rect::NOTHING; 7])
    }
}

impl Spots {
    pub fn set(&mut self, spot: Spot, rect: Rect) {
        self.0[spot as usize] = rect;
    }

    pub fn get(&self, spot: Spot) -> Rect {
        self.0[spot as usize]
    }
}

struct Step {
    spot: Spot,
    title: &'static str,
    text: &'static str,
}

const STEPS: [Step; 7] = [
    Step {
        spot: Spot::Open,
        title: "Start with a photo",
        text: "Open one here, or drop it anywhere on the window. Drop several to render them all in one go.",
    },
    Step {
        spot: Spot::Style,
        title: "Pick a style",
        text: "Photo keeps the picture behind the characters. Colour draws coloured characters on a plain \
               background. Mono uses a single ink.",
    },
    Step {
        spot: Spot::Fineness,
        title: "Set the size of the characters",
        text: "Drag right for more, smaller characters and a closer likeness. Drag left for fewer, bolder ones.",
    },
    Step {
        spot: Spot::Adjust,
        title: "Adjust the details",
        text: "All optional. Open a section to change colours, characters and font, or brightness and contrast. \
               Double-click a slider to reset it.",
    },
    Step {
        spot: Spot::Presets,
        title: "Keep a look you like",
        text: "Save your settings under a name, then give any other photo the same look with one click.",
    },
    Step {
        spot: Spot::View,
        title: "Look closer",
        text: "Scroll on the picture to zoom and drag to move around. Compare puts your original next to the render.",
    },
    Step {
        spot: Spot::Export,
        title: "Save the result",
        text: "Save PNG keeps every character sharp. Choose 2× to 4× for a larger picture, or take the \
               characters as text. Batch export gives many photos this look.",
    },
];

const CARD_WIDTH: f32 = 320.0;
const MOVE_SECONDS: f64 = 0.22;

pub struct Guide {
    step: usize,
    /// The lit area moves from here to the current step's part of the window.
    from: Option<Rect>,
    lit: Rect,
    /// When the current step was first shown.
    since: Option<f64>,
    /// The step has just changed: bring its part into view.
    arriving: bool,
    card_height: f32,
}

/// What was clicked on the guide's card.
#[derive(PartialEq, Debug)]
pub enum Outcome {
    Stay,
    Close,
    TrySample,
}

impl Guide {
    pub fn new() -> Self {
        Self { step: 0, from: None, lit: Rect::NOTHING, since: None, arriving: true, card_height: 170.0 }
    }

    pub fn spot(&self) -> Spot {
        STEPS[self.step].spot
    }

    /// The part to scroll to, if the step has just changed.
    pub fn arriving_at(&self) -> Option<Spot> {
        self.arriving.then(|| self.spot())
    }

    fn go(&mut self, step: usize) {
        self.step = step;
        self.from = Some(self.lit);
        self.since = None;
        self.arriving = true;
    }

    /// Draw the guide over everything else. `offer_sample`: there is no photo
    /// yet, so the first step offers the sample picture.
    pub fn show(&mut self, ctx: &egui::Context, spots: &Spots, offer_sample: bool) -> Outcome {
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            return Outcome::Close;
        }
        // Keys move through the steps unless they are needed elsewhere, such
        // as on a slider that is being tried out.
        let mut turn = 0;
        if self.arriving {
            if let Some(focused) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(focused));
            }
        } else if ctx.memory(|m| m.focused()).is_none() {
            turn = ctx.input(|i| {
                let next = i.key_pressed(Key::Enter) || i.key_pressed(Key::ArrowRight);
                next as i32 - i.key_pressed(Key::ArrowLeft) as i32
            });
        }
        let screen = ctx.content_rect();
        let goal = spots.get(self.spot()).expand(8.0).intersect(screen.shrink(2.0));
        let now = ctx.input(|i| i.time);
        let t = ((now - *self.since.get_or_insert(now)) / MOVE_SECONDS).min(1.0) as f32;
        self.lit = match self.from {
            Some(from) if t < 1.0 => {
                ctx.request_repaint();
                let eased = 1.0 - (1.0 - t).powi(4);
                Rect::from_min_max(from.min.lerp(goal.min, eased), from.max.lerp(goal.max, eased))
            }
            _ => goal,
        };
        self.dim_surroundings(ctx, screen);
        let (outcome, clicked) = self.card(ctx, screen, offer_sample);
        self.arriving = false;
        match if turn == 0 { clicked } else { turn } {
            1 if self.step + 1 == STEPS.len() => return Outcome::Close,
            1 => self.go(self.step + 1),
            -1 if self.step > 0 => self.go(self.step - 1),
            _ => return outcome,
        }
        // The side panel is already drawn: it scrolls in the next frame.
        ctx.request_repaint();
        outcome
    }

    /// Darken, and block, everything but the lit area.
    fn dim_surroundings(&self, ctx: &egui::Context, screen: Rect) {
        let lit = self.lit;
        let around = [
            Rect::from_min_max(screen.min, pos2(screen.right(), lit.top())),
            Rect::from_min_max(pos2(screen.left(), lit.bottom()), screen.max),
            Rect::from_min_max(pos2(screen.left(), lit.top()), pos2(lit.left(), lit.bottom())),
            Rect::from_min_max(pos2(lit.right(), lit.top()), pos2(screen.right(), lit.bottom())),
        ];
        for (i, rect) in around.into_iter().enumerate() {
            if !rect.is_positive() {
                continue;
            }
            Area::new(Id::new(("guide-dim", i)))
                .order(Order::Middle)
                .fixed_pos(rect.min)
                .constrain(false)
                .fade_in(false)
                .show(ctx, |ui| {
                    let (rect, _) = ui.allocate_exact_size(rect.size(), Sense::CLICK | Sense::DRAG);
                    ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(178));
                });
        }
        ctx.layer_painter(LayerId::new(Order::Middle, Id::new("guide-ring"))).rect_stroke(
            lit,
            6.0,
            Stroke::new(1.5, WHITE),
            StrokeKind::Inside,
        );
    }

    /// The explanation and its buttons. Also returns which way to turn: 1 for
    /// "Next", -1 for "Back", 0 to stay.
    fn card(&mut self, ctx: &egui::Context, screen: Rect, offer_sample: bool) -> (Outcome, i32) {
        let step = &STEPS[self.step];
        let last = self.step + 1 == STEPS.len();
        let gap = 14.0;
        // Beside the lit area when there is room, otherwise below or above it.
        let width = CARD_WIDTH.min(screen.width() - 2.0 * gap);
        let beside = self.lit.right() + gap + width <= screen.right() - gap;
        let wanted = if beside {
            pos2(self.lit.right() + gap, self.lit.top())
        } else if screen.bottom() - self.lit.bottom() > self.lit.top() {
            pos2(self.lit.right() - width, self.lit.bottom() + gap)
        } else {
            pos2(self.lit.right() - width, self.lit.top() - gap - self.card_height)
        };
        let pos = pos2(
            wanted.x.max(gap),
            wanted.y.min(screen.bottom() - gap - self.card_height).max(gap),
        );

        let mut outcome = Outcome::Stay;
        let mut turn = 0;
        let shown = Area::new(Id::new("guide-card"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                egui::Frame::new().fill(WHITE).corner_radius(10).inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(width - 36.0);
                    ui.label(RichText::new(step.title).font(bold(17.0)).color(BLACK));
                    ui.label(RichText::new(step.text).size(13.5).line_height(Some(20.0)).color(Color32::from_gray(64)));
                    if step.spot == Spot::Open && offer_sample {
                        ui.add_space(2.0);
                        let wide = vec2(ui.available_width(), 34.0);
                        let label = "No photo at hand? Use the sample";
                        if solid_button(ui, wide, label, Color32::from_gray(226), BLACK).clicked() {
                            outcome = Outcome::TrySample;
                        }
                    }
                    ui.add_space(8.0);
                    let row = vec2(ui.available_width(), 32.0);
                    ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_height(32.0);
                        let place = format!("{} of {}", self.step + 1, STEPS.len());
                        ui.label(RichText::new(place).font(FontId::proportional(12.5)).color(Color32::from_gray(96)));
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            let next = solid_button(ui, vec2(70.0, 32.0), if last { "Done" } else { "Next" }, BLACK, WHITE);
                            if next.clicked() {
                                turn = 1;
                            }
                            if self.step > 0 && solid_button(ui, vec2(58.0, 32.0), "Back", WHITE, BLACK).clicked() {
                                turn = -1;
                            }
                            if !last && solid_button(ui, vec2(54.0, 32.0), "Skip", WHITE, BLACK).clicked() {
                                outcome = Outcome::Close;
                            }
                        });
                    });
                });
            });
        self.card_height = shown.response.rect.height();
        (outcome, turn)
    }
}
