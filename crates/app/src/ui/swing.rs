//! The pattern and each track share a swing menu. Only tracks can follow.

use eframe::egui::{ComboBox, Ui, UiBuilder};
use syzygy::widgets::{drop_down, whole_number};
use syzygy_engine::{ExactRatio, Swing, SwingAmount};

use super::control_name;
use super::pickers::unit_label;

const HELP: &str = "1/8 swing delays the second eighth of each beat, including on a 1/16 grid. 1/16 swing delays every second sixteenth. Shuffle plays the first and third parts of a triplet. Quarters and tuplets stay straight. Each track changes swing on a beat.";

pub(super) fn pattern_swing(ui: &mut Ui, swing: &mut Swing, revision: u64) {
    *swing = picker(ui, None, Some(*swing), revision).unwrap_or_default();
}

pub(super) fn track_swing(ui: &mut Ui, index: usize, swing: &mut Option<Swing>) {
    *swing = picker(ui, Some(index), *swing, 0);
}

fn picker(
    ui: &mut Ui,
    track: Option<usize>,
    current: Option<Swing>,
    revision: u64,
) -> Option<Swing> {
    let name = track.map_or_else(|| "Pattern swing".to_owned(), |i| control_name(i, "swing"));
    let (label, amount) = match current {
        None => ("Swing · Follow", None),
        Some(Swing::Straight) => ("Swing · Straight", None),
        Some(Swing::Eighth(SwingAmount::Exact(ratio))) => (exact_labels(ratio).eighth, None),
        Some(Swing::Sixteenth(SwingAmount::Exact(ratio))) => (exact_labels(ratio).sixteenth, None),
        Some(Swing::Eighth(value)) => ("Swing · 1/8", Some(value)),
        Some(Swing::Sixteenth(value)) => ("Swing · 1/16", Some(value)),
    };
    // A percentage belongs beside its menu, including on a narrow card.
    if amount.is_some() && ui.available_size_before_wrap().x < 215.0 {
        ui.end_row();
    }
    let percent = amount.unwrap_or(SwingAmount::DEFAULT);
    let list = ComboBox::from_id_salt(("swing", revision))
        .selected_text(label)
        .width(122.0);
    let choice = drop_down(ui, list, &name, |ui| {
        let mut picked = None;
        if track.is_some()
            && ui
                .selectable_label(current.is_none(), "Follow pattern")
                .clicked()
        {
            picked = Some(None);
        }
        let mut offer = |setting, text: &str| {
            if ui
                .selectable_label(current == Some(setting), text)
                .clicked()
            {
                picked = Some(Some(setting));
            }
        };
        offer(Swing::Straight, "Straight (50%)");
        offer(Swing::Eighth(percent), "1/8 swing");
        for ratio in ExactRatio::ALL {
            offer(
                Swing::Eighth(SwingAmount::Exact(ratio)),
                exact_labels(ratio).eighth_menu,
            );
        }
        offer(Swing::Sixteenth(percent), "1/16 swing");
        for ratio in ExactRatio::ALL {
            offer(
                Swing::Sixteenth(SwingAmount::Exact(ratio)),
                exact_labels(ratio).sixteenth_menu,
            );
        }
        picked
    });
    choice.response.on_hover_text(HELP);
    let mut next = current;
    // Finish a typed number even when the press that ends it opens the
    // menu. A new menu choice still takes precedence.
    if let Some(Swing::Eighth(value) | Swing::Sixteenth(value)) = &mut next
        && let SwingAmount::Percent(percent) = *value
    {
        let mut number = percent.get();
        // The row keeps its scope when moved. Inserting tuplet or tempo
        // controls must never give them a delayed edit of this percentage.
        let id = ui.scope_id().with(("swing percentage", revision));
        ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
            whole_number(ui, &mut number, SwingAmount::RANGE)
                .accessible_name(format!("{name} percentage"))
                .on_hover_text(
                    "Share of the pair taken by its first note. Drag or type a percentage.",
                );
        });
        unit_label(ui, "%");
        *value = SwingAmount::new(number).unwrap_or(*value);
    } else {
        ui.skip_ahead_auto_ids(2);
    }
    let next = choice.inner.unwrap_or(next);
    if next != current {
        ui.ctx().request_repaint();
    }
    next
}

struct Labels {
    eighth: &'static str,
    sixteenth: &'static str,
    eighth_menu: &'static str,
    sixteenth_menu: &'static str,
}

fn exact_labels(ratio: ExactRatio) -> Labels {
    match ratio {
        ExactRatio::Triplet => Labels {
            eighth: "Swing · 1/8  2:1",
            sixteenth: "Swing · 1/16  2:1",
            eighth_menu: "1/8 shuffle · triplet feel (2:1)",
            sixteenth_menu: "1/16 shuffle · triplet feel (2:1)",
        },
    }
}
