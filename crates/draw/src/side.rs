//! The panel at the side. In Fileflop it only finds words. (From Excalidraw RS's `side.rs`.)

use crate::app::{App, Toolbar};
use crate::icons;
use crate::lang::t;
use crate::ui::icon_button;
use egui::{Color32, Context, Order, PointerButton, Sense, Ui, vec2};

/// How wide it is.
pub const PANEL: f32 = 264.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Find,
}

impl App {
    /// Which one is on the screen.
    pub fn shown_side(&self) -> Option<Side> {
        (self.find.open && !self.prefs.zen && !self.view).then_some(Side::Find)
    }

    /// Whether it's there until there's a click somewhere else.
    pub fn side_is_loose(&self) -> bool {
        self.shown_side().is_some() && !self.prefs.side_pinned
    }

    pub fn open_side(&mut self, side: Option<Side>) {
        self.find.open = side == Some(Side::Find);
    }

    /// Closes it if it isn't pinned and there was a click outside of it.
    pub fn close_loose_side(&mut self, ctx: &Context) {
        if !self.side_is_loose() || self.dialog.is_some() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let panel = self.side_rect;
        let pressed = ctx.input(|i| {
            let mut all = i.events.iter().filter_map(|e| match e {
                egui::Event::PointerButton { pos, pressed: true, button, .. } => Some((*pos, *button)),
                _ => None,
            });
            all.find(|(p, b)| !panel.contains(*p) && !(*b == PointerButton::Primary && self.side_button.contains(*p)))
        });
        let below = |l: egui::LayerId| matches!(l.order, Order::Background | Order::Middle);
        if pressed.is_some_and(|(p, _)| ctx.layer_id_at(p).is_none_or(below)) {
            self.open_side(None);
        }
    }

    /// Whether it's at the left: away from the toolbar.
    pub fn side_at_left(&self) -> bool {
        self.prefs.toolbar == Toolbar::Right
    }

    pub fn side_panel(&mut self, ui: &mut Ui, side: Side) {
        let (r, at_left) = (self.side_rect, self.side_at_left());
        ui.set_width(r.width());
        ui.set_height(r.height());
        // or clicks would go to the canvas
        ui.interact(r, ui.scope_id().with("panel"), Sense::click_and_drag());
        if !self.prefs.side_pinned {
            let shadow = egui::Shadow { offset: [if at_left { 2 } else { -2 }, 0], blur: 16, spread: 0, color: Color32::from_black_alpha(40) };
            ui.painter().add(shadow.as_shape(r, 0.0));
        }
        ui.painter().rect_filled(r, 0.0, ui.visuals().panel_fill);
        ui.painter().vline(if at_left { r.right() } else { r.left() }, r.y_range(), ui.visuals().window_stroke);
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 10.0))));
        let ui = &mut inner;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if icon_button(ui, icons::CLOSE, t("buttons.close", "Close"), false, true, 28.0, "").clicked() {
                self.open_side(None);
            }
        });
        ui.add_space(6.0);
        match side {
            Side::Find => ui.push_id("find", |ui| self.find_panel(ui)),
        };
    }
}
