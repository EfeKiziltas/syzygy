//! The chips below the master card that tell the user something.

use eframe::egui::{self, Button, Label, RichText, Theme, Vec2};

use syzygy::notice::{Notice, Notices, Topic};
use syzygy::theme;

/// The size of the cross that dismisses a notice: no higher than its text, so
/// that it does not make the chip higher.
const CROSS: f32 = 18.0;

/// Draws a chip for each of `notices`. Returns the topic of the one that was
/// dismissed, if one was.
pub(super) fn notice_chips(ui: &mut egui::Ui, theme: Theme, notices: &Notices) -> Option<Topic> {
    let mut dismissed = None;
    for (topic, notice) in notices.iter() {
        if chip(ui, theme, topic, notice) {
            dismissed = Some(topic);
        }
    }
    dismissed
}

/// A glass chip with one line of text in the colours of its level, and a cross at
/// its right. Returns whether the cross was clicked.
///
/// A text too long for the line is cut off with "…" rather than wrapped, so it
/// cannot push the rest of the window down. The whole text shows on hover.
fn chip(ui: &mut egui::Ui, theme: Theme, topic: Topic, notice: &Notice) -> bool {
    let ink = theme::chip_ink(theme, notice.level);
    let row = |ui: &mut egui::Ui| {
        let room = ui.available_width() - CROSS - ui.spacing().item_spacing.x;
        ui.scope(|ui| {
            ui.set_max_width(room);
            ui.add(Label::new(RichText::new(&notice.text).color(ink)).truncate());
        });
        let cross = Button::new(RichText::new("×").color(ink))
            .frame_when_inactive(false)
            .min_size(Vec2::splat(CROSS));
        // A late click dismisses only the message the player saw.
        ui.push_id((topic.dismiss_name(), notice.dismiss_key()), |ui| {
            ui.add(cross)
        })
        .inner
        .on_hover_text("Dismiss")
        .accessible_name(topic.dismiss_name())
        .clicked()
    };
    theme::chip_frame(theme, notice.level)
        .show(ui, |ui| {
            let spacing = ui.spacing_mut();
            spacing.interact_size.y = CROSS;
            spacing.button_padding = Vec2::ZERO;
            ui.horizontal(row).inner
        })
        .inner
}
