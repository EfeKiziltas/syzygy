//! Undo and redo for the pattern.
//!
//! The history keeps whole copies of the [`Model`]. A copy is small (some
//! kilobytes, as made sounds and files are shared) and it carries every row's [`RowId`](crate::model::RowId), so a
//! row that comes back keeps the name the window and the audio know it by.
//!
//! One step is one gesture of the user: a click, or a drag or a stretch of
//! typing or of moving a slider with the keys, from start to end. The window
//! tells [`History::observe`] after every frame what the user is doing, and
//! changes made during one gesture are folded into the step that the gesture
//! opened.

use std::collections::VecDeque;
use std::mem;
use std::time::{Duration, Instant};

use crate::model::Model;

/// How many steps can be undone. The oldest are forgotten first.
pub const MAX_STEPS: usize = 100;

/// While typing, a pause this long starts a new step even if the field still has focus.
pub const TYPING_PAUSE: Duration = Duration::from_secs(1);

/// Which control has the keyboard, as a number that is the control's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field(pub u64);

/// What the user is doing with the pattern while a frame is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// Nothing is held: a change now is a click or a key press of its own.
    Idle,
    /// A mouse button is down, as when dragging a slider or a number.
    Dragging,
    /// This text field has the keyboard.
    Typing(Field),
    /// A key moved this slider in this frame. There is no word of the frames in
    /// between, so the presses of a held key belong together by their time.
    Nudging(Field),
}

/// Whether two patterns are the same for the history: they say the same thing
/// and their rows have the same names in the same order.
///
/// Rows are equal when they say the same thing, so swapping two identical
/// rows is no change to the pattern. It is one to the history, as the audio and
/// the window know the rows by their names, and undo must bring the names back.
fn same_state(a: &Model, b: &Model) -> bool {
    a == b
        && a.rows.len() == b.rows.len()
        && a.rows
            .iter()
            .zip(&b.rows)
            .all(|(one, other)| one.id == other.id)
}

/// The pattern's past and future.
#[derive(Debug)]
pub struct History {
    /// The pattern before each step, the oldest first.
    undo: VecDeque<Model>,
    /// The pattern after each undone step, the most recently undone last.
    redo: Vec<Model>,
    /// What could be redone before the latest step, for when that step comes to nothing.
    redo_before: Vec<Model>,
    /// The pattern as of the last frame.
    current: Model,
    /// The gesture that made the latest step and may still add to it, and when it last changed something.
    open: Option<(Gesture, Instant)>,
}

impl History {
    /// A history that starts at `model`, with nothing to undo.
    #[must_use]
    pub fn new(model: &Model) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            redo_before: Vec::new(),
            current: model.clone(),
            open: None,
        }
    }

    /// Forgets everything and starts again at `model`, as when another file is opened.
    pub fn reset(&mut self, model: &Model) {
        *self = Self::new(model);
    }

    /// Whether there is a step to undo.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether there is an undone step to redo.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Looks at the pattern after a frame, in which the user was doing `gesture`.
    ///
    /// A change starts a new step, unless it continues the gesture that made
    /// the last one: dragging goes on until the button is released, typing
    /// in one field until it loses the keyboard or stops for [`TYPING_PAUSE`], and
    /// the keys that move a slider until they stop for as long. A new
    /// step ends the redo history, as the future it led to no longer exists. A gesture
    /// that comes back to where it started leaves no step, and the redo history as it was.
    pub fn observe(&mut self, model: &Model, gesture: Gesture, now: Instant) {
        if same_state(model, &self.current) {
            // Nothing changed: an idle frame ends the gesture, and so does the
            // keyboard leaving the text field that was typed in.
            self.open = self.open.filter(|(open, _)| match open {
                Gesture::Typing(_) => gesture == *open,
                Gesture::Nudging(_) => gesture == *open || gesture == Gesture::Idle,
                Gesture::Dragging | Gesture::Idle => gesture != Gesture::Idle,
            });
            if self.open.is_none() {
                self.finish_step();
            }
            return;
        }
        let continues = match self.open {
            Some((Gesture::Dragging, _)) => true,
            // The keyboard is at it: only the same control goes on with it.
            Some((open, last)) => {
                gesture == open && now.saturating_duration_since(last) < TYPING_PAUSE
            }
            None => false,
        };
        let previous = mem::replace(&mut self.current, model.clone());
        let mut open = (gesture != Gesture::Idle).then_some((gesture, now));
        if !continues {
            self.finish_step();
            self.undo.push_back(previous);
            self.redo_before = mem::take(&mut self.redo);
        } else if self
            .undo
            .back()
            .is_some_and(|start| same_state(start, model))
        {
            // The gesture came back to where it started, as when a text field
            // undoes its own typing: there is no step left to undo, and the
            // next change starts a new one.
            self.undo.pop_back();
            self.redo = mem::take(&mut self.redo_before);
            open = None;
        }
        self.open = open;
        if self.open.is_none() {
            self.finish_step();
        }
    }

    /// A gesture may still return to its starting point. Keep the oldest
    /// step and the old redo branch until this one is definite.
    fn finish_step(&mut self) {
        if self.undo.len() > MAX_STEPS {
            self.undo.pop_front();
        }
        self.redo_before.clear();
    }

    /// Puts `model` back to what it was before the last step. Returns whether there was one.
    pub fn undo(&mut self, model: &mut Model, now: Instant) -> bool {
        self.observe(model, Gesture::Idle, now);
        // Undo also ends a series of nudges, even between two key presses.
        self.finish_step();
        let Some(previous) = self.undo.pop_back() else {
            return false;
        };
        self.redo
            .push(mem::replace(&mut self.current, previous.clone()));
        *model = previous;
        self.open = None;
        true
    }

    /// Takes back the last undo. Returns whether there was one.
    pub fn redo(&mut self, model: &mut Model, now: Instant) -> bool {
        self.observe(model, Gesture::Idle, now);
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo
            .push_back(mem::replace(&mut self.current, next.clone()));
        *model = next;
        self.open = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::LazyLock;

    use syzygy_engine::Tempo;

    use super::*;
    use crate::fixtures::{four_tracks, twins};

    /// Typing in one text field.
    const TYPING: Gesture = Gesture::Typing(Field(1));

    /// Typing in another text field.
    const TYPING_ELSEWHERE: Gesture = Gesture::Typing(Field(2));

    /// A model whose tempo is `bpm`: a change that is easy to make and to see.
    ///
    /// All of them have the same rows, with the same names.
    fn at(bpm: u16) -> Model {
        static ROWS: LazyLock<Model> = LazyLock::new(four_tracks);
        Model {
            bpm: Tempo::clamped(bpm),
            ..ROWS.clone()
        }
    }

    #[test]
    fn keys_that_move_a_slider_are_one_step_until_they_rest() {
        let start = Instant::now();
        let mut model = at(100);
        let mut history = History::new(&model);
        let nudging = Gesture::Nudging(Field(1));
        let mut now = start;
        for bpm in 101..=130 {
            now += TYPING_PAUSE / 4;
            history.observe(&at(bpm), nudging, now);
            // The frames between two presses.
            history.observe(&at(bpm), Gesture::Idle, now);
        }
        // After a rest, on another slider and by a click it is a new step.
        now += TYPING_PAUSE;
        history.observe(&at(140), nudging, now);
        history.observe(&at(150), Gesture::Nudging(Field(2)), now);
        history.observe(&at(160), Gesture::Idle, now);
        model.clone_from(&at(160));
        for bpm in [150, 140, 130, 100] {
            assert!(history.undo(&mut model, now));
            assert_eq!(model, at(bpm));
        }
        assert!(!history.can_undo());
    }

    #[test]
    fn a_history_starts_with_nothing_to_undo_or_redo() {
        let history = History::new(&four_tracks());
        assert!(!history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn undo_and_redo_with_nothing_to_do_change_nothing() {
        let now = Instant::now();
        let mut model = four_tracks();
        let mut history = History::new(&model);
        assert!(!history.undo(&mut model, now));
        assert!(!history.redo(&mut model, now));
        assert_eq!(model, four_tracks());
    }

    #[test]
    fn every_idle_change_is_a_step_of_its_own() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(110), Gesture::Idle, now);
        history.observe(&at(120), Gesture::Idle, now);
        let mut model = at(120);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(110));
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(100));
        assert!(!history.can_undo());
        assert!(history.redo(&mut model, now));
        assert!(history.redo(&mut model, now));
        assert_eq!(model, at(120));
        assert!(!history.can_redo());
    }

    #[test]
    fn a_drag_is_one_step_however_many_frames_it_takes() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        for bpm in 101..=130 {
            // Longer than a typing pause: a held mouse button does not pause.
            let later = now + TYPING_PAUSE * (u32::from(bpm) - 100);
            history.observe(&at(bpm), Gesture::Dragging, later);
        }
        history.observe(&at(130), Gesture::Idle, now);
        let mut model = at(130);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(100));
        assert!(!history.can_undo());
    }

    #[test]
    fn the_change_after_a_drag_is_a_new_step() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(110), Gesture::Dragging, now);
        history.observe(&at(110), Gesture::Idle, now);
        history.observe(&at(120), Gesture::Idle, now);
        let mut model = at(120);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(110));
    }

    #[test]
    fn typing_is_one_step_until_a_pause() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(102), TYPING, now + TYPING_PAUSE / 2);
        // The pause is counted from the last change, not from the first.
        history.observe(&at(103), TYPING, now + TYPING_PAUSE);
        history.observe(&at(104), TYPING, now + TYPING_PAUSE * 3);
        let mut model = at(104);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(103));
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(100));
        assert!(!history.can_undo());
    }

    #[test]
    fn typing_in_another_field_at_once_is_a_step_of_its_own() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(102), TYPING_ELSEWHERE, now);
        history.observe(&at(103), TYPING_ELSEWHERE, now);
        let mut model = at(103);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(101));
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(100));
        assert!(!history.can_undo());
    }

    #[test]
    fn a_visit_to_another_field_without_a_change_ends_the_step() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(101), TYPING_ELSEWHERE, now);
        history.observe(&at(102), TYPING, now);
        let mut model = at(102);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(101));
    }

    #[test]
    fn leaving_the_text_field_ends_the_step() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        // A frame without a change but without the keyboard.
        history.observe(&at(101), Gesture::Idle, now);
        history.observe(&at(102), TYPING, now);
        let mut model = at(102);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(101));
    }

    #[test]
    fn a_change_made_while_the_keyboard_is_elsewhere_is_a_step_of_its_own() {
        let now = Instant::now();
        let soon = now + TYPING_PAUSE / 10;
        // The keyboard left the field in a frame in which the mouse was down...
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(101), Gesture::Dragging, now);
        history.observe(&at(110), Gesture::Idle, soon);
        let mut model = at(110);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(101));
        assert!(history.can_undo());
        // ...and a change in the very frame it left is not typing either.
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(110), Gesture::Dragging, soon);
        let mut model = at(110);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(101));
        // Typing in another field after the keyboard was away is a step of its own, too.
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(101), Gesture::Dragging, now);
        history.observe(&at(102), TYPING, soon);
        let mut model = at(102);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(101));
    }

    #[test]
    fn a_gesture_that_ends_where_it_began_leaves_no_step() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(101), TYPING, now);
        history.observe(&at(100), TYPING, now);
        assert!(!history.can_undo());
        // The next change in the same gesture starts the step again.
        history.observe(&at(102), TYPING, now);
        let mut model = at(102);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(100));
    }

    #[test]
    fn a_drag_that_ends_where_it_began_leaves_the_redo_history() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(110), Gesture::Idle, now);
        let mut model = at(110);
        assert!(history.undo(&mut model, now));
        for bpm in [105, 107, 100] {
            history.observe(&at(bpm), Gesture::Dragging, now);
        }
        history.observe(&at(100), Gesture::Idle, now);
        assert!(!history.can_undo());
        assert!(history.redo(&mut model, now));
        assert_eq!(model, at(110));
    }

    #[test]
    fn a_new_change_ends_the_redo_history() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(110), Gesture::Idle, now);
        let mut model = at(110);
        assert!(history.undo(&mut model, now));
        assert!(history.can_redo());
        history.observe(&at(120), Gesture::Idle, now);
        assert!(!history.can_redo());
    }

    #[test]
    fn a_change_not_yet_seen_becomes_a_step_before_undo_acts() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        let mut model = at(110);
        assert!(history.undo(&mut model, now));
        assert_eq!(model, at(100));
        assert!(history.redo(&mut model, now));
        assert_eq!(model, at(110));
    }

    #[test]
    fn only_the_newest_steps_are_kept() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        let mut last = 100;
        for bpm in 101..=(100 + 150) {
            history.observe(&at(bpm), Gesture::Idle, now);
            last = bpm;
        }
        let mut model = at(last);
        let mut undone = 0;
        while history.undo(&mut model, now) {
            undone += 1;
        }
        assert_eq!(undone, MAX_STEPS);
        assert_eq!(model, at(last - 100));
    }

    #[test]
    fn resetting_forgets_the_past_and_the_future() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        history.observe(&at(110), Gesture::Idle, now);
        let mut model = at(110);
        assert!(history.undo(&mut model, now));
        history.reset(&at(130));
        assert!(!history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn a_restored_row_keeps_its_name() {
        let now = Instant::now();
        let mut model = four_tracks();
        let ids: Vec<_> = model.rows.iter().map(|row| row.id).collect();
        let mut history = History::new(&model);
        model.remove_row(0);
        history.observe(&model, Gesture::Idle, now);
        assert!(history.undo(&mut model, now));
        let restored: Vec<_> = model.rows.iter().map(|row| row.id).collect();
        assert_eq!(restored, ids);
    }

    /// The names of the rows, top to bottom.
    fn names(model: &Model) -> Vec<crate::model::RowId> {
        model.rows.iter().map(|row| row.id).collect()
    }

    #[test]
    fn swapping_two_identical_rows_is_a_step_that_undo_takes_back() -> Result<(), Box<dyn Error>> {
        let now = Instant::now();
        let mut model = twins();
        let mut history = History::new(&model);
        model.rows.get_mut(2).ok_or("no third row")?.muted = true;
        history.observe(&model, Gesture::Idle, now);
        let before = names(&model);
        model.move_row(0, 1);
        history.observe(&model, Gesture::Idle, now);
        assert_ne!(names(&model), before);
        // The first Undo puts the names back and leaves the mute alone.
        assert!(history.undo(&mut model, now));
        assert_eq!(names(&model), before);
        assert!(model.rows.get(2).ok_or("no third row")?.muted);
        // The second Undo is the mute.
        assert!(history.undo(&mut model, now));
        assert!(!model.rows.get(2).ok_or("no third row")?.muted);
        // And the swap can be done again.
        assert!(history.redo(&mut model, now));
        assert!(history.redo(&mut model, now));
        assert_ne!(names(&model), before);
        Ok(())
    }

    #[test]
    fn a_swap_of_identical_rows_that_is_swapped_back_leaves_no_step() {
        let now = Instant::now();
        let mut model = twins();
        let mut history = History::new(&model);
        model.move_row(0, 1);
        history.observe(&model, Gesture::Dragging, now);
        assert!(history.can_undo());
        model.move_row(0, 1);
        history.observe(&model, Gesture::Dragging, now);
        assert!(!history.can_undo());
    }

    #[test]
    fn cancelling_at_the_history_limit_keeps_the_oldest_step() {
        let now = Instant::now();
        for gesture in [Gesture::Dragging, TYPING, Gesture::Nudging(Field(1))] {
            let mut history = History::new(&at(100));
            for bpm in 101..=200 {
                history.observe(&at(bpm), Gesture::Idle, now);
            }
            history.observe(&at(205), gesture, now);
            history.observe(&at(200), gesture, now);
            let mut model = at(200);
            for expected in (100..200).rev() {
                assert!(history.undo(&mut model, now));
                assert_eq!(model, at(expected));
            }
            assert!(!history.can_undo());
        }
    }

    #[test]
    fn a_gesture_that_rests_on_its_way_back_leaves_the_redo_history() {
        let now = Instant::now();
        for gesture in [Gesture::Dragging, TYPING, Gesture::Nudging(Field(1))] {
            let mut history = History::new(&at(100));
            history.observe(&at(110), Gesture::Idle, now);
            let mut model = at(110);
            assert!(history.undo(&mut model, now));
            // In the second frame nothing changes.
            for bpm in [105, 105, 100] {
                history.observe(&at(bpm), gesture, now);
            }
            assert!(history.redo(&mut model, now));
            assert_eq!(model, at(110));
        }
    }

    #[test]
    fn from_slider_to_slider_only_the_newest_steps_are_kept() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        // No frame without a change comes between two steps.
        for bpm in 101..=250 {
            let slider = Field(u64::from(bpm % 2));
            history.observe(&at(bpm), Gesture::Nudging(slider), now);
        }
        let mut model = at(250);
        for _ in 0..MAX_STEPS {
            assert!(history.undo(&mut model, now));
        }
        assert_eq!(model, at(150));
        assert!(!history.can_undo());
    }

    #[test]
    fn undo_during_a_nudge_keeps_only_the_last_hundred_edits() {
        let now = Instant::now();
        let mut history = History::new(&at(100));
        for bpm in 101..=200 {
            history.observe(&at(bpm), Gesture::Idle, now);
        }
        let mut model = at(201);
        history.observe(&model, Gesture::Nudging(Field(1)), now);
        for _ in 0..MAX_STEPS {
            assert!(history.undo(&mut model, now));
        }
        assert_eq!(model, at(101));
        assert!(!history.can_undo());
    }
}
