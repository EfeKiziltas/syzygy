//! Tests of moving a track by its handle, with the pointer and with the keys.

use std::error::Error;

use eframe::egui::{self};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::handle::{AUTO_SCROLL_MARGIN, DROP_LINE_WIDTH, grip_id, to_be_shown};
use super::track_list;
use crate::reorder::REACH;
use crate::theme;
use eframe::egui::Rect;
use syzygy_document::instrument::shelf::Shelf;
use syzygy_document::model::{Model, OverviewCache};

/// What the track list is given.
struct Panel {
    model: Model,
    overview: OverviewCache,
}

/// A harness of `height` points that draws a list of four tracks.
fn panel(height: f32) -> Harness<'static, Panel> {
    let model = syzygy_document::fixtures::four_tracks();
    let overview = OverviewCache::of(&model);
    let panel = Panel { model, overview };
    let harness = Harness::builder()
        .with_size(egui::vec2(1000.0, height))
        .build_ui_state(
            |ui, panel: &mut Panel| {
                track_list(
                    ui,
                    &mut panel.model,
                    &Shelf::default(),
                    None,
                    &mut panel.overview,
                    0,
                    &mut false,
                );
            },
            panel,
        );
    theme::install(&harness.ctx);
    harness
}

// ---- reordering the tracks by their handles --------------------------------

/// The names of the rows, top to bottom.
fn ids(harness: &Harness<'static, Panel>) -> Vec<u64> {
    harness
        .state()
        .model
        .rows
        .iter()
        .map(|row| row.id.get())
        .collect()
}

/// The notation texts of the rows, top to bottom.
fn notations(harness: &Harness<'static, Panel>) -> Vec<String> {
    harness
        .state()
        .model
        .rows
        .iter()
        .map(|row| row.notation.clone())
        .collect()
}

/// The same names in the order `order` (indexes of `before`) picks.
fn picked(before: &[u64], order: &[usize]) -> Vec<u64> {
    order
        .iter()
        .filter_map(|index| before.get(*index).copied())
        .collect()
}

/// The middle of the handle of track `number`.
fn handle(harness: &Harness<'static, Panel>, number: usize) -> egui::Pos2 {
    harness
        .get_by_label(&format!("Track {number} handle"))
        .rect()
        .center()
}

/// Adds tracks until there are `count`.
fn grow(harness: &mut Harness<'static, Panel>, count: usize) {
    while harness.state().model.rows.len() < count {
        harness.state_mut().model.add_row();
    }
    harness.run();
}

/// Every shape of the last frame, with the clip rectangle it is drawn in.
fn shapes(harness: &Harness<'static, Panel>) -> Vec<(egui::Shape, Rect)> {
    fn flatten(shape: &egui::Shape, clip: Rect, found: &mut Vec<(egui::Shape, Rect)>) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    flatten(shape, clip, found);
                }
            }
            other => found.push((other.clone(), clip)),
        }
    }
    let mut found = Vec::new();
    for clipped in &harness.output().shapes {
        flatten(&clipped.shape, clipped.clip_rect, &mut found);
    }
    found
}

/// A line the last frame painted, and the rectangle it was clipped to.
struct Line {
    from: egui::Pos2,
    to: egui::Pos2,
    clip: Rect,
}

impl Line {
    /// Whether the whole line, as thick as it is, is inside what is shown.
    fn is_visible(&self) -> bool {
        let half = DROP_LINE_WIDTH / 2.0;
        let y = self.from.y;
        self.clip.top() <= y - half
            && y + half <= self.clip.bottom()
            && self.clip.x_range().contains(self.from.x)
            && self.clip.x_range().contains(self.to.x)
    }
}

/// The lines that show where a dragged track would land: level, as thick as
/// that line is and in the accent colour.
fn drop_lines(harness: &Harness<'static, Panel>) -> Vec<Line> {
    let accent = theme::palette(harness.ctx.theme()).accent;
    shapes(harness)
        .into_iter()
        .filter_map(|(shape, clip)| match shape {
            egui::Shape::LineSegment {
                points: [from, to],
                stroke,
            } if stroke.width.to_bits() == DROP_LINE_WIDTH.to_bits()
                && stroke.color == accent
                && from.y.to_bits() == to.y.to_bits() =>
            {
                Some(Line { from, to, clip })
            }
            _ => None,
        })
        .collect()
}

/// The one line that shows the landing place; an error if there is none, and a failure if more.
fn the_drop_line(harness: &Harness<'static, Panel>) -> Result<Line, Box<dyn Error>> {
    let mut lines = drop_lines(harness);
    let line = lines.pop().ok_or("no line")?;
    assert!(lines.is_empty(), "more than one line");
    Ok(line)
}

/// The cards of the first `count` rows as painted, from the top down.
fn cards(harness: &Harness<'static, Panel>, count: usize) -> Vec<Rect> {
    let mut found: Vec<Rect> = shapes(harness)
        .into_iter()
        .filter_map(|(shape, _)| match shape {
            egui::Shape::Rect(rect)
                if rect.corner_radius == egui::CornerRadius::same(theme::CARD_RADIUS)
                    && rect.blur_width <= 0.0
                    && rect.fill.a() > 0 =>
            {
                Some(rect.rect)
            }
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| a.top().total_cmp(&b.top()));
    found.truncate(count);
    found
}

/// Presses on the handle of track `from` and moves to `to` in two steps,
/// the way a hand does, and leaves the button down.
fn drag_between(harness: &mut Harness<'static, Panel>, from: usize, to: egui::Pos2) {
    let start = handle(harness, from);
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + (to - start) * 0.5);
    harness.step();
    harness.hover_at(to);
    harness.run();
}

/// Lets go of the button at `at`, in one frame, and does not draw another.
fn release(harness: &mut Harness<'static, Panel>, at: egui::Pos2) {
    harness.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

#[test]
fn dragging_a_handle_onto_another_handle_puts_the_row_in_that_place() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    // The cards are of one height and the handles are at one place in them.
    // So the middle of the dragged card lands on the middle of the fourth.
    let target = handle(&harness, 4);
    drag_between(&mut harness, 1, target);
    // Nothing moves until the button is let go.
    assert_eq!(ids(&harness), before);
    harness.drop_at(target);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
    harness.get_by_label("Track 4 handle");
}

#[test]
fn dragging_a_handle_up_moves_the_row_before_the_one_it_is_over() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    let target = handle(&harness, 2) - egui::vec2(0.0, 20.0);
    drag_between(&mut harness, 4, target);
    harness.drop_at(target);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[0, 3, 1, 2]));
}

#[test]
fn dragging_to_the_very_end_puts_the_row_last_and_to_the_top_first() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    let below = handle(&harness, 4) + egui::vec2(0.0, 300.0);
    drag_between(&mut harness, 1, below);
    harness.drop_at(below);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
    let above = handle(&harness, 1) - egui::vec2(0.0, 10.0);
    drag_between(&mut harness, 4, above);
    harness.drop_at(above);
    harness.run();
    assert_eq!(ids(&harness), before);
}

/// Where the drop line is expected when track 1 is dragged onto the handle
/// of track `to`: next to the card it lands by, half a gap away.
fn expected_line(harness: &Harness<'static, Panel>, to: usize) -> Result<f32, Box<dyn Error>> {
    let card = *cards(harness, 4).get(to - 1).ok_or("no card")?;
    Ok(card.bottom() + theme::GRID / 2.0)
}

#[test]
fn the_line_is_painted_in_the_gap_below_the_card_the_row_lands_by() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    assert!(drop_lines(&harness).is_empty());
    for to in [2, 3, 4] {
        let target = handle(&harness, to);
        drag_between(&mut harness, 1, target);
        let line = the_drop_line(&harness)?;
        let expected = expected_line(&harness, to)?;
        assert!(
            (line.from.y - expected).abs() < 1.5,
            "{to}: {} is not {expected}",
            line.from.y
        );
        // It spans the cards' width, at both ends inside the window.
        assert!(line.to.x - line.from.x > 500.0);
        // The next drag starts from here.
        release(&mut harness, target);
        harness.run();
    }
    Ok(())
}

#[test]
fn dragging_up_paints_the_line_above_the_card_the_row_lands_by() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    let target = handle(&harness, 2) - egui::vec2(0.0, 20.0);
    drag_between(&mut harness, 4, target);
    let line = the_drop_line(&harness)?;
    let card = *cards(&harness, 4).get(1).ok_or("no card")?;
    assert!((line.from.y - (card.top() - theme::GRID / 2.0)).abs() < 1.5);
    Ok(())
}

#[test]
fn the_line_shows_only_while_a_row_is_dragged_to_another_place() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    assert!(drop_lines(&harness).is_empty());
    let own_place = handle(&harness, 2);
    drag_between(&mut harness, 2, own_place);
    // Over its own place the row would not move, so there is nothing to show.
    assert!(drop_lines(&harness).is_empty());
    let other = handle(&harness, 4);
    harness.hover_at(other);
    harness.run();
    assert!(the_drop_line(&harness)?.from.y > own_place.y);
    // Back over its own place the line goes again.
    harness.hover_at(own_place);
    harness.run();
    assert!(drop_lines(&harness).is_empty());
    harness.hover_at(other);
    harness.run();
    assert_eq!(drop_lines(&harness).len(), 1);
    // Neither is it drawn in the frame in which the row is let go of, nor after.
    release(&mut harness, other);
    assert!(drop_lines(&harness).is_empty());
    harness.run();
    assert!(drop_lines(&harness).is_empty());
    Ok(())
}

#[test]
fn the_line_can_be_seen_at_the_first_place_in_the_middle_and_at_the_last()
-> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    // The first place: the line would be above the top of the list.
    let top = handle(&harness, 1) - egui::vec2(0.0, 10.0);
    drag_between(&mut harness, 3, top);
    let first = the_drop_line(&harness)?;
    assert!(first.is_visible(), "{:?}", first.from);
    release(&mut harness, top);
    harness.run();
    // A middle place.
    let middle = handle(&harness, 3);
    drag_between(&mut harness, 1, middle);
    assert!(the_drop_line(&harness)?.is_visible());
    release(&mut harness, middle);
    harness.run();
    // The last place, with the window ending right after the last card.
    let last = cards(&harness, 4).last().copied().ok_or("no card")?;
    harness.set_size(egui::vec2(1000.0, last.bottom() + 1.0));
    harness.run();
    let bottom = handle(&harness, 4);
    drag_between(&mut harness, 1, bottom);
    let line = the_drop_line(&harness)?;
    // The place is below what is shown, so the line is kept to its lower edge.
    assert!(last.bottom() + theme::GRID / 2.0 > line.clip.bottom());
    assert!(line.from.y > line.clip.bottom() - 2.0 * DROP_LINE_WIDTH);
    assert!(line.is_visible(), "{:?} in {:?}", line.from, line.clip);
    Ok(())
}

#[test]
fn the_dragged_row_is_drawn_faintly_and_only_while_it_is_held() {
    let mut harness = panel(900.0);
    harness.run();
    let usual = faint_texts(&harness);
    let target = handle(&harness, 3);
    drag_between(&mut harness, 1, target);
    assert!(
        faint_texts(&harness) > usual,
        "nothing is faint while dragging"
    );
    harness.drop_at(target);
    harness.run();
    assert_eq!(faint_texts(&harness), usual);
}

/// How many texts of the last frame are not fully opaque. Dimming a card
/// makes all of its texts so.
fn faint_texts(harness: &Harness<'static, Panel>) -> usize {
    shapes(harness)
        .iter()
        .filter(
            |(shape, _)| matches!(shape, egui::Shape::Text(text) if text.fallback_color.a() < 255),
        )
        .count()
}

#[test]
fn escape_cancels_a_drag_and_letting_go_afterwards_moves_nothing() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    let usual = faint_texts(&harness);
    let target = handle(&harness, 4);
    drag_between(&mut harness, 1, target);
    assert!(the_drop_line(&harness).is_ok());
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(drop_lines(&harness).is_empty());
    assert_eq!(faint_texts(&harness), usual);
    harness.drop_at(target);
    harness.run();
    assert_eq!(ids(&harness), before);
    // The next drag is not cancelled by the one before.
    drag_between(&mut harness, 1, target);
    harness.drop_at(target);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
}

/// Puts the keyboard on the handle of track `number`.
fn focus_handle(harness: &mut Harness<'static, Panel>, number: usize) {
    harness
        .get_by_label(&format!("Track {number} handle"))
        .focus();
    harness.run();
}

#[test]
fn the_handle_is_drawn_as_six_dots_and_rings_itself_while_it_has_the_keyboard() {
    let mut harness = panel(900.0);
    harness.run();
    let area = harness.get_by_label("Track 2 handle").rect();
    let dots = |harness: &Harness<'static, Panel>| {
        shapes(harness)
            .iter()
            .filter(|(shape, _)| {
                matches!(shape, egui::Shape::Circle(circle) if area.contains(circle.center))
            })
            .count()
    };
    let ring = |harness: &Harness<'static, Panel>| {
        let colour = harness
            .ctx
            .style_of(harness.ctx.theme())
            .visuals
            .selection
            .stroke
            .color;
        shapes(harness)
            .iter()
            .filter(|(shape, _)| {
                matches!(shape, egui::Shape::Rect(rect)
                if rect.stroke.color == colour && rect.rect.shrink(1.0).center() == area.center()
                    && rect.rect.width() < area.width())
            })
            .count()
    };
    assert_eq!(dots(&harness), 6);
    assert_eq!(ring(&harness), 0);
    focus_handle(&mut harness, 2);
    assert_eq!(dots(&harness), 6);
    assert_eq!(ring(&harness), 1);
    // Another handle having the keyboard rings that one, not this.
    focus_handle(&mut harness, 3);
    assert_eq!(ring(&harness), 0);
}

#[test]
fn the_handle_says_in_words_that_the_arrow_keys_move_the_row() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    let node = harness.get_by_label("Track 1 handle");
    let description = node
        .accesskit_node()
        .description()
        .ok_or("no description")?;
    assert!(description.contains("Drag to reorder"), "{description}");
    assert!(description.contains("arrow keys"), "{description}");
    Ok(())
}

#[test]
fn the_arrow_keys_on_a_handle_move_the_row_one_place_and_the_handle_keeps_the_keyboard() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    focus_handle(&mut harness, 2);
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[0, 2, 1, 3]));
    // The same track's handle has the keyboard: it is the third now.
    assert!(harness.get_by_label("Track 3 handle").is_focused());
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 0, 2, 3]));
    assert!(harness.get_by_label("Track 1 handle").is_focused());
}

#[test]
fn the_arrow_keys_at_the_ends_of_the_list_change_nothing() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    focus_handle(&mut harness, 1);
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(ids(&harness), before);
    assert!(harness.get_by_label("Track 1 handle").is_focused());
    focus_handle(&mut harness, 4);
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(ids(&harness), before);
    assert!(harness.get_by_label("Track 4 handle").is_focused());
}

#[test]
fn the_arrow_keys_do_nothing_to_a_row_unless_its_handle_has_the_keyboard() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(ids(&harness), before);
}

#[test]
fn a_row_moved_far_down_by_the_keys_is_kept_in_view() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(300.0);
    grow(&mut harness, 10);
    let window = 300.0;
    assert!(harness.get_by_label("Track 9 handle").rect().top() > window);
    let moved = harness.state().model.rows.first().ok_or("no row")?.id;
    focus_handle(&mut harness, 1);
    for _ in 0..8 {
        harness.key_press(egui::Key::ArrowDown);
        harness.run_steps(40);
    }
    // The first track is the ninth now, and its handle is in the window.
    assert_eq!(
        harness.state().model.rows.get(8).map(|row| row.id),
        Some(moved)
    );
    let rect = harness.get_by_label("Track 9 handle").rect();
    assert!(rect.top() >= 0.0 && rect.bottom() <= window, "{rect:?}");
    assert!(harness.get_by_label("Track 9 handle").is_focused());
    Ok(())
}

// ---- rows that are not alike ---------------------------------------------------

/// A panel whose second row has its equalizer open, so it is taller than the others.
fn with_tall_second_row() -> Harness<'static, Panel> {
    let mut harness = panel(1200.0);
    harness.run();
    harness.get_by_label("Track 2 equalizer").click();
    harness.run();
    harness
}

/// How far tracks `upper` and `upper + 1` have to be dragged to pass each other: the
/// gap between them, and half of each card as far as it counts.
fn travel(harness: &Harness<'static, Panel>, upper: usize) -> Result<f32, &'static str> {
    let cards = cards(harness, 4);
    let card = |number: usize| cards.get(number - 1).copied().ok_or("no card");
    let (upper, lower) = (card(upper)?, card(upper + 1)?);
    let half = |card: Rect| card.height().min(REACH) / 2.0;
    Ok(half(upper) + lower.top() - upper.bottom() + half(lower))
}

/// Drags track `from` by `by` points, down if positive, lets go, and says
/// the new order as the places the tracks were in before.
fn dragged_by(from: usize, by: f32) -> Vec<usize> {
    let mut harness = with_tall_second_row();
    let before = ids(&harness);
    let target = handle(&harness, from) + egui::vec2(0.0, by);
    drag_between(&mut harness, from, target);
    harness.drop_at(target);
    harness.run();
    ids(&harness)
        .iter()
        .filter_map(|id| before.iter().position(|was| was == id))
        .collect()
}

#[test]
fn passing_a_neighbour_takes_the_same_travel_down_as_up_whatever_the_heights()
-> Result<(), Box<dyn Error>> {
    let harness = with_tall_second_row();
    let pitch = |number: usize| handle(&harness, number + 1).y - handle(&harness, number).y;
    // The tall row really is taller than the first.
    assert!(pitch(2) > pitch(1) + 20.0, "{} {}", pitch(1), pitch(2));
    let (first, second) = (travel(&harness, 1)?, travel(&harness, 2)?);
    // Track 1 down past the tall track 2, and track 2 up past track 1: one distance.
    assert_eq!(dragged_by(1, first - 3.0), [0, 1, 2, 3]);
    assert_eq!(dragged_by(1, first + 3.0), [1, 0, 2, 3]);
    assert_eq!(dragged_by(2, -(first - 3.0)), [0, 1, 2, 3]);
    assert_eq!(dragged_by(2, -(first + 3.0)), [1, 0, 2, 3]);
    // Track 2 down past track 3, and track 3 up past track 2: the other distance.
    assert_eq!(dragged_by(2, second - 3.0), [0, 1, 2, 3]);
    assert_eq!(dragged_by(2, second + 3.0), [0, 2, 1, 3]);
    assert_eq!(dragged_by(3, -(second - 3.0)), [0, 1, 2, 3]);
    assert_eq!(dragged_by(3, -(second + 3.0)), [0, 2, 1, 3]);
    Ok(())
}

#[test]
fn a_track_whose_instrument_is_open_is_moved_by_a_short_drag() -> Result<(), Box<dyn Error>> {
    let open = || -> Result<_, Box<dyn Error>> {
        let mut harness = panel(1400.0);
        harness.run();
        let row = harness.state().model.rows.get(1).ok_or("no row")?.id;
        harness.state_mut().model.make_instrument(1, &|_| false);
        crate::ui::Section::Instrument.set_open(&harness.ctx, row, true);
        harness.run();
        let card = cards(&harness, 4).get(1).copied().ok_or("no card")?;
        assert!(card.height() > 250.0, "{card}");
        // What counts of it is about a card with its panels closed.
        let closed = cards(&harness, 4).first().copied().ok_or("no card")?;
        assert!((closed.height() - REACH).abs() < 10.0, "{closed}");
        Ok(harness)
    };
    // Track 2 down past 3, then 4 as well, and up past 1; then its neighbours past it.
    for (from, by, order) in [
        (2, 135.0, [0, 2, 1, 3]),
        (2, 240.0, [0, 2, 1, 3]),
        (2, 270.0, [0, 2, 3, 1]),
        (2, -135.0, [1, 0, 2, 3]),
        (1, 135.0, [1, 0, 2, 3]),
        (3, -135.0, [0, 2, 1, 3]),
        (2, 50.0, [0, 1, 2, 3]),
        (2, -50.0, [0, 1, 2, 3]),
    ] {
        let mut harness = open()?;
        let before = ids(&harness);
        let target = handle(&harness, from) + egui::vec2(0.0, by);
        drag_between(&mut harness, from, target);
        harness.drop_at(target);
        harness.run();
        assert_eq!(ids(&harness), picked(&before, &order), "{from} by {by}");
    }
    Ok(())
}

// ---- the keyboard and the text fields ---------------------------------------

/// The id the notation field of the track with this name is kept under.
fn notation_id(row: syzygy_document::model::RowId) -> egui::Id {
    egui::Id::NULL.with(("notation", row))
}

#[test]
fn a_moved_tracks_text_field_does_not_lend_its_undo_to_the_one_that_took_its_place() {
    let mut harness = panel(900.0);
    harness.run();
    let before = notations(&harness);
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Track 1 notation").type_text(".");
    harness.run();
    let typed = notations(&harness);
    assert_ne!(typed.first(), before.first());
    // The first track goes down one place; the second is the first now.
    harness.state_mut().model.move_row(0, 1);
    harness.run();
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    let after = notations(&harness);
    assert_eq!(after.first(), before.get(1), "the other track was changed");
    assert_eq!(after.get(1), typed.first(), "the moved track was changed");
}

#[test]
fn a_field_being_edited_keeps_its_text_and_caret_with_its_track_when_it_moves()
-> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Track 1 notation").type_text("..");
    harness.run();
    let id = notation_id(harness.state().model.rows.first().ok_or("no row")?.id);
    let caret = egui::TextEdit::load_state(&harness.ctx, id)
        .and_then(|state| state.cursor.char_range())
        .ok_or("no caret")?;
    let typed = notations(&harness).first().cloned().ok_or("no text")?;
    harness.state_mut().model.move_row(0, 1);
    harness.run();
    let field = harness.get_by_label("Track 2 notation");
    assert!(field.is_focused(), "the keyboard did not follow the track");
    assert_eq!(field.value().as_deref(), Some(typed.as_str()));
    let now = egui::TextEdit::load_state(&harness.ctx, id)
        .and_then(|state| state.cursor.char_range())
        .ok_or("no caret after the move")?;
    assert_eq!(now, caret);
    Ok(())
}

#[test]
fn every_control_of_a_row_keeps_the_keyboard_with_its_track_when_the_track_moves() {
    let mut harness = panel(900.0);
    harness.run();
    // These are named by what egui counts, not by anything of ours, unless the row is named.
    for control in [
        "own tempo",
        "shorter cell",
        "longer cell",
        "mute",
        "equalizer",
    ] {
        let label = |number: usize| format!("Track {number} {control}");
        harness.get_by_label(&label(1)).focus();
        harness.run();
        harness.state_mut().model.move_row(0, 1);
        harness.run();
        assert!(harness.get_by_label(&label(2)).is_focused(), "{control}");
        assert!(!harness.get_by_label(&label(1)).is_focused(), "{control}");
        harness.state_mut().model.move_row(1, 0);
        harness.run();
    }
}

// ---- scrolling while dragging -----------------------------------------------

/// How many frames the list is held at the edge of a window of 300 points
/// in the tests below.
const WINDOW: f32 = 300.0;

#[test]
fn holding_a_handle_at_the_bottom_edge_scrolls_the_list_to_places_that_were_out_of_view()
-> Result<(), Box<dyn Error>> {
    let mut harness = panel(WINDOW);
    grow(&mut harness, 10);
    let in_view_at_first = (1..=10)
        .filter(|number| {
            harness
                .get_by_label(&format!("Track {number} handle"))
                .rect()
                .bottom()
                <= WINDOW
        })
        .count();
    assert!(in_view_at_first < 5, "{in_view_at_first}");
    let moved = *ids(&harness).first().ok_or("no row")?;
    let start = handle(&harness, 1);
    let second_at_first = handle(&harness, 2).y;
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + egui::vec2(0.0, 30.0));
    harness.step();
    // Nothing scrolls while the handle is far from the edge.
    harness.run_steps(5);
    assert!((handle(&harness, 2).y - second_at_first).abs() < 1.0);
    // The pointer is held still at the bottom edge; the list goes on its own.
    let edge = egui::pos2(start.x, WINDOW - 4.0);
    harness.hover_at(edge);
    harness.step();
    let mut offsets = Vec::new();
    for _ in 0..6 {
        harness.step();
        offsets.push(handle(&harness, 2).y);
    }
    assert!(
        offsets
            .windows(2)
            .all(|pair| matches!(pair, [before, after] if *after < *before - 1.0)),
        "{offsets:?}"
    );
    // A row that was out of view at the start is within reach now.
    let reachable = |harness: &Harness<'static, Panel>| {
        ((in_view_at_first + 1)..=10)
            .map(|number| (number, handle(harness, number)))
            .find(|(_, at)| at.y > 40.0 && at.y < WINDOW - 60.0)
    };
    assert!(handle(&harness, 2).y < second_at_first - 100.0);
    let (_, target) = reachable(&harness).ok_or("no row came within reach")?;
    harness.hover_at(target);
    harness.run_steps(3);
    harness.drop_at(target);
    harness.run();
    let place = ids(&harness)
        .iter()
        .position(|id| *id == moved)
        .ok_or("the track is gone")?;
    assert!(place >= in_view_at_first, "{place}");
    Ok(())
}

#[test]
fn holding_a_handle_at_the_top_edge_scrolls_back_up() {
    let mut harness = panel(WINDOW);
    grow(&mut harness, 10);
    harness.get_by_label("Track 6 handle").scroll_to_me();
    harness.run_steps(40);
    let scrolled = handle(&harness, 6).y;
    let start = handle(&harness, 6);
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + egui::vec2(0.0, -10.0));
    harness.step();
    harness.hover_at(egui::pos2(start.x, 3.0));
    harness.run_steps(40);
    assert!(handle(&harness, 6).y > scrolled + 100.0);
}

#[test]
fn nothing_scrolls_while_every_card_is_in_view_however_long_the_page_is_below()
-> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    // A window that ends a little under the last card, and so cuts the
    // button and the overview below it.
    let last = cards(&harness, 4).last().copied().ok_or("no card")?;
    let height = last.bottom() + 2.0 * theme::GRID + 16.0;
    harness.set_size(egui::vec2(1000.0, height));
    harness.run();
    let below = harness.get_by_label("Add track").rect().bottom();
    assert!(
        below > height - AUTO_SCROLL_MARGIN,
        "the page must go on below"
    );
    let (first_at, last_at) = (handle(&harness, 1), handle(&harness, 4));
    harness.hover_at(first_at);
    harness.step();
    harness.drag_at(first_at);
    harness.step();
    harness.hover_at(first_at + egui::vec2(0.0, 20.0));
    harness.step();
    harness.hover_at(egui::pos2(first_at.x, height - 4.0));
    harness.run_steps(60);
    assert!((handle(&harness, 1).y - first_at.y).abs() < 0.5);
    assert!((handle(&harness, 4).y - last_at.y).abs() < 0.5);
    // The frames that follow are not asked for to scroll.
    assert_ne!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
    Ok(())
}

#[test]
fn scrolling_stops_when_the_last_card_is_in_view() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(WINDOW);
    grow(&mut harness, 10);
    let start = handle(&harness, 1);
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + egui::vec2(0.0, 30.0));
    harness.step();
    harness.hover_at(egui::pos2(start.x, WINDOW - 4.0));
    harness.run_steps(300);
    let at = handle(&harness, 10);
    let last = cards(&harness, 20)
        .into_iter()
        .find(|card| card.contains(at))
        .ok_or("no card")?;
    // The last card is whole in the window: the list went that far and no
    // further than the card, whatever there is below it. (The test's frames
    // are long, so it may go a little over before it stops.)
    assert!(last.top() >= 0.0 && last.bottom() <= WINDOW, "{last:?}");
    Ok(())
}

/// Holds the handle of track 1 down on that of track 4, presses `keys`, and says the pointer.
fn hold_and_press(harness: &mut Harness<'static, Panel>, keys: &[egui::Key]) -> egui::Pos2 {
    let target = handle(harness, 4);
    drag_between(harness, 1, target);
    for key in keys {
        harness.key_press(*key);
        harness.run();
    }
    target
}

#[test]
fn the_arrow_keys_do_nothing_while_a_handle_is_dragged() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    let target = hold_and_press(&mut harness, &[egui::Key::ArrowDown]);
    assert_eq!(ids(&harness), before);
    // A drop is exactly what the drop says.
    harness.drop_at(target);
    harness.run();
    assert_eq!(ids(&harness), picked(&before, &[1, 2, 3, 0]));
}

#[test]
fn the_arrow_keys_during_a_drag_do_not_survive_the_escape_that_cancels_it() {
    let mut harness = panel(900.0);
    harness.run();
    let before = ids(&harness);
    let target = hold_and_press(&mut harness, &[egui::Key::ArrowDown, egui::Key::Escape]);
    harness.drop_at(target);
    harness.run();
    assert_eq!(ids(&harness), before);
}

/// The pause the last frame asked for before the next one, if it asked.
fn repaint_delay(harness: &Harness<'static, Panel>) -> Option<std::time::Duration> {
    harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|output| output.repaint_delay)
}

#[test]
fn a_frame_is_asked_for_while_scrolling_and_not_when_the_handle_is_held_elsewhere() {
    let mut harness = panel(WINDOW);
    grow(&mut harness, 10);
    let start = handle(&harness, 1);
    harness.hover_at(start);
    harness.step();
    harness.drag_at(start);
    harness.step();
    harness.hover_at(start + egui::vec2(0.0, 30.0));
    harness.run_steps(8);
    assert_ne!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
    harness.hover_at(egui::pos2(start.x, WINDOW - 4.0));
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
}

/// Whether the handle of track `number` was to be shown in the next frame, after a
/// move by the keys. It is not any more after this.
fn takes_reveal(harness: &Harness<'static, Panel>, number: usize) -> Option<bool> {
    let row = harness.state().model.rows.get(number - 1)?.id;
    Some(to_be_shown(row).take(&harness.ctx))
}

/// Puts the keyboard on the handle of track `number` and presses `key` down
/// for exactly one frame.
fn key_down_on_handle(harness: &mut Harness<'static, Panel>, number: usize, key: egui::Key) {
    harness
        .get_by_label(&format!("Track {number} handle"))
        .focus();
    harness.run();
    harness.event(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

#[test]
fn arrow_down_on_the_last_handle_asks_for_no_move() {
    let mut harness = panel(900.0);
    harness.run();
    // A key that does move a row has its handle shown...
    key_down_on_handle(&mut harness, 1, egui::Key::ArrowDown);
    assert_eq!(takes_reveal(&harness, 2), Some(true));
    harness.run();
    // ...and is not made for one that has nowhere to move the row to.
    let before = ids(&harness);
    key_down_on_handle(&mut harness, 4, egui::Key::ArrowDown);
    assert_eq!(takes_reveal(&harness, 4), Some(false));
    assert_eq!(ids(&harness), before);
    // The key was the handle's all the same.
    let left = harness
        .ctx
        .input(|input| input.key_pressed(egui::Key::ArrowDown));
    assert!(!left);
}

#[test]
fn a_drag_measures_its_grab_anew_whatever_was_left_from_before() -> Result<(), Box<dyn Error>> {
    let mut harness = panel(900.0);
    harness.run();
    let row = harness.state().model.rows.first().ok_or("no row")?.id;
    let card = cards(&harness, 4).first().copied().ok_or("no card")?;
    let start = handle(&harness, 1);
    harness.hover_at(start);
    harness.step();
    // As left by a drag whose row was removed while it was held.
    harness
        .ctx
        .data_mut(|data| data.insert_temp(grip_id(row), 1000.0_f32));
    harness.drag_at(start);
    harness.step();
    let kept = harness
        .ctx
        .data_mut(|data| data.get_temp::<f32>(grip_id(row)))
        .ok_or("no grab kept")?;
    let expected = card.center().y - start.y;
    assert!(
        (kept - expected).abs() < 0.5,
        "{kept} instead of {expected}"
    );
    Ok(())
}
