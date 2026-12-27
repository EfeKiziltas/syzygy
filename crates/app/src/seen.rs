//! Where a screen reader finds the controls that are scrolled out of sight.
//!
//! egui tells it the whole place of every control, also of one that the list has
//! scrolled behind the top bar. Asked what is under the pointer there, the screen
//! reader would then name the covered control instead of the one that is seen. Here
//! such a control is told to be just outside the window, as one that is scrolled
//! further is. It stays in the tree, so that it can still be reached and scrolled to.

use std::collections::HashMap;

use eframe::egui::{
    Context, FullOutput, Plugin, Rangef, Rect,
    accesskit::{self, NodeId, TreeUpdate},
};

/// Corrects the places in what egui tells a screen reader.
#[derive(Default)]
pub struct SeenPlaces;

impl SeenPlaces {
    /// Window setup can run on every pass of the UI.
    pub fn install(ctx: &Context) {
        ctx.plugin_or_default::<Self>();
    }
}

impl Plugin for SeenPlaces {
    fn debug_name(&self) -> &'static str {
        "seen places"
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut FullOutput) {
        // There is none when no screen reader is listening.
        let update = output.platform_output.accesskit_update.iter_mut();
        update.for_each(|update| correct(update, &places(ctx)));
    }
}

/// Puts the controls of `update` in their `places`; one that has none there is seen whole.
fn correct(update: &mut TreeUpdate, places: &HashMap<NodeId, accesskit::Rect>) {
    for (id, node) in &mut update.nodes {
        if let Some(place) = places.get(id) {
            node.set_bounds(*place);
        }
    }
}

/// The places of the controls that are not seen whole.
fn places(ctx: &Context) -> HashMap<NodeId, accesskit::Rect> {
    let window = ctx.content_rect();
    ctx.viewport(|viewport| {
        let widgets = viewport.prev_pass.widgets.layers();
        widgets
            .flat_map(|(_, widgets)| widgets)
            .filter(|widget| widget.interact_rect != widget.rect)
            .map(|widget| {
                let place = place(widget.rect, widget.interact_rect, window);
                (widget.id.accesskit_id(), to_accesskit(place))
            })
            .collect()
    })
}

/// The place of a control that covers `whole`, of which `seen` is left after what is
/// cut off. That is negative, with its end before its start, if nothing is left.
fn place(whole: Rect, seen: Rect, window: Rect) -> Rect {
    if seen.is_positive() {
        return seen;
    }
    Rect::from_x_y_ranges(
        out_of_sight(whole.x_range(), seen.x_range(), window.x_range()),
        out_of_sight(whole.y_range(), seen.y_range(), window.y_range()),
    )
}

/// [`place`] in one direction, for a control that is not seen: `whole` moved out of
/// the `window` on the side it went to, unless it is the other direction that hides it.
fn out_of_sight(whole: Rangef, seen: Rangef, window: Rangef) -> Rangef {
    let by = if seen.span() > 0.0 {
        0.0
    } else if seen.max < whole.max {
        (window.max - whole.min).max(0.0)
    } else {
        (window.min - whole.max).min(0.0)
    };
    Rangef::new(whole.min + by, whole.max + by)
}

fn to_accesskit(rect: Rect) -> accesskit::Rect {
    accesskit::Rect {
        x0: rect.min.x.into(),
        y0: rect.min.y.into(),
        x1: rect.max.x.into(),
        y1: rect.max.y.into(),
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Pos2, pos2, vec2};

    use super::*;

    const WINDOW: Rect = Rect::from_min_max(Pos2::ZERO, pos2(1000.0, 700.0));
    /// Below a top bar of 200, with a margin at each side.
    const LIST: Rect = Rect::from_min_max(pos2(20.0, 200.0), pos2(980.0, 690.0));

    /// The place of a control of 100 by 30.
    fn told(x: f32, y: f32) -> Rect {
        let whole = control(x, y);
        place(whole, LIST.intersect(whole), WINDOW)
    }

    fn control(x: f32, y: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(100.0, 30.0))
    }

    #[test]
    fn a_new_pass_reuses_the_installed_screen_reader_plugin() {
        let ctx = Context::default();
        SeenPlaces::install(&ctx);
        let used = allocation_counter::measure(|| {
            for _ in 0..16 {
                SeenPlaces::install(&ctx);
            }
        });
        assert_eq!(used.count_total, 0, "{used:?}");
    }

    #[test]
    fn egui_has_a_name_for_it() {
        assert_eq!(SeenPlaces.debug_name(), "seen places");
    }

    #[test]
    fn of_a_control_that_is_cut_off_only_the_part_that_is_seen_counts() {
        assert_eq!(told(300.0, 400.0), control(300.0, 400.0));
        let top = Rect::from_min_max(pos2(300.0, 200.0), pos2(400.0, 210.0));
        assert_eq!(told(300.0, 180.0), top);
        let right = Rect::from_min_max(pos2(950.0, 400.0), pos2(980.0, 430.0));
        assert_eq!(told(950.0, 400.0), right);
    }

    #[test]
    fn a_control_out_of_sight_is_outside_the_window_on_the_side_it_went_to() {
        // Behind the top bar, and in the margins at the other sides.
        assert_eq!(told(300.0, 100.0), control(300.0, -30.0));
        assert_eq!(told(300.0, 170.0), control(300.0, -30.0));
        assert_eq!(told(300.0, 695.0), control(300.0, 700.0));
        assert_eq!(told(985.0, 400.0), control(1000.0, 400.0));
        assert_eq!(told(-85.0, 400.0), control(-100.0, 400.0));
        // Further away it is outside already.
        assert_eq!(told(300.0, -500.0), control(300.0, -500.0));
        assert_eq!(told(300.0, 900.0), control(300.0, 900.0));
    }
}
