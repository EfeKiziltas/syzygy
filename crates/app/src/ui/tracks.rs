//! The list of tracks: its rows, moving them by drag, and adding more.

use std::sync::Arc;

use eframe::egui::{self, Rect, ScrollArea};
use syzygy_audio::MAX_TRACKS;
use syzygy_document::instrument::kit::{Kit, Preset};

use super::audible_tracks;
use super::handle::{Drag, Grip, drag_of, paint_drop_line, scroll_towards};
use super::overview::overview_panel;
use super::pickers::Choices;
use super::row::{RowContext, RowOutput, row_ui};
use super::row_edit::{RowEdit, apply_edits};
use crate::reorder::{self, Extent};
use syzygy::focus::scroll_list;
use syzygy::maker::new_instrument_list;
use syzygy::maker_footer::Choice;
use syzygy::theme;
use syzygy::widgets::leave_list;
use syzygy_document::instrument::shelf::Shelf;
use syzygy_document::instrument::{MadeInstrument, MadeSound, TrackInstrument, Voice};
use syzygy_document::model::{Model, OverviewCache, Position, RowId, SoundChoice, TrackRow};

/// The stroke a player asked to hear or replace. A delayed request follows the
/// track and sound across reordering, but never moves to a different stroke.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundTarget {
    row: RowId,
    instrument: TrackInstrument,
    sound: SoundChoice,
}

impl SoundTarget {
    pub fn of(row: &TrackRow) -> Self {
        Self {
            row: row.id,
            instrument: row.instrument.clone(),
            sound: row.sound.clone(),
        }
    }

    /// A Listen in the same frame as an edit may take the finished
    /// knobs, but not a different slot or a newly selected track WAV.
    fn still_selected(&self, model: &Model) -> Option<usize> {
        let place = model.place_of(self.row)?;
        let row = model.rows.get(place)?;
        (self.sound.source(&self.instrument) == row.sound.source(&row.instrument)).then_some(place)
    }

    /// A change of name, colour or MIDI note leaves the audible stroke alone.
    pub fn place_in(&self, model: &Model) -> Option<usize> {
        let place = self.still_selected(model)?;
        let MadeSound {
            file,
            design,
            articulation,
            name: _,
            use_preset_name: _,
            key: _,
        } = self.instrument.sounds().get(self.sound.variant);
        let now = model.rows.get(place)?.selected_sound();
        (file == &now.file && *design == now.design && *articulation == now.articulation)
            .then_some(place)
    }

    /// A track WAV also inherits the selected sound's MIDI note.
    pub fn wav_place_in(&self, model: &Model) -> Option<usize> {
        let place = self.place_in(model)?;
        let original = self.instrument.sounds().get(self.sound.variant);
        (original.key == model.rows.get(place)?.selected_sound().key).then_some(place)
    }
}

/// What the user asked for that the app has to do: it is about files, or there is
/// something to tell the user about it. It is answered after the edits of the same
/// frame, so it names a track by its id: its place may be another one by then.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// The WAV takes the stroke, note and stand-in that the player chose.
    LoadSound(SoundTarget),
    /// Do this only if the track still holds the instrument shown to the user.
    Shelf(RowId, Arc<MadeInstrument>, Choice),
    /// Add a track with a new instrument made from this start.
    NewInstrument(Preset),
}

impl Request {
    /// Saving from one track can end a knob edit on another. Take the
    /// finished sound after all rows have been read, before a possible Undo.
    /// Removal always requires the exact instrument shown on the button.
    fn include_edits(&mut self, model: &Model) {
        if let Self::Shelf(row, shown, Choice::Keep | Choice::KeepAs(_)) = self
            && let Some(place) = model.place_of(*row)
            && let Some(finished) = model.made_of(place)
            && finished.name == shown.name
            && finished.sounds.same_sound_ids(&shown.sounds)
        {
            *shown = finished;
        }
    }
}

/// What the track list says after one frame.
pub struct TrackListOutput {
    /// What the app has to do, if anything.
    pub request: Option<Request>,
    /// The track that the user asked to hear once.
    pub listen: Option<RowId>,
    /// The track that the user changed the sound of.
    pub changed: Option<RowId>,
}

/// Draws one row per track, the ways to add one and the overview.
///
/// `position` is the playback position in beats while playing, `None` otherwise.
/// `shelf` has the instruments that can be chosen besides the kit.
pub fn track_list(
    ui: &mut egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    position: Option<&Position>,
    overview: &mut OverviewCache,
    pattern_revision: u64,
    follow: &mut bool,
) -> TrackListOutput {
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    list_ui(
                        ui,
                        model,
                        shelf,
                        position,
                        overview,
                        pattern_revision,
                        follow,
                    )
                })
                .inner
        })
        .inner
}

/// What is in the scrolled list, from the top.
fn list_ui(
    ui: &mut egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    position: Option<&Position>,
    overview: &mut OverviewCache,
    pattern_revision: u64,
    follow: &mut bool,
) -> TrackListOutput {
    ui.spacing_mut().item_spacing.y = theme::GRID;
    let mut rows = rows_ui(ui, model, shelf, position);
    let drag = drag_of(ui.ctx(), &rows.grips, &rows.cards, &rows.grabs);
    let lifted = drag.filter(|drag| !drag.dropped);
    if let Some(drag) = lifted {
        paint_landing(ui, &rows.cards, drag);
    }
    let dropped = drag.filter(|drag| drag.dropped);
    if let Some(drag) = dropped
        && let Some(row) = model.rows.get(drag.from)
    {
        rows.edits.push((row.id, RowEdit::MoveTo(drag.to)));
    }
    apply_edits(ui, model, shelf, rows.edits);
    if let Some(request) = &mut rows.request {
        request.include_edits(model);
    }
    let changed = first_changed(model, &rows.touched);
    let new = add_controls(ui, model, pattern_revision);
    let score = overview_panel(ui, overview, model, position, pattern_revision, follow);
    // Keep a newly focused control in sight even if it fits right now.
    // The Follow switch itself invites the view to move.
    if *follow
        && let Some(control) = ui
            .memory(egui::Memory::focused)
            .and_then(|id| ui.ctx().read_response(id))
        && Some(control.id) != score.follow_button
        && control.gained_focus()
        && control.layer_id == ui.layer_id()
        && ui
            .min_rect()
            .intersect(ui.clip_rect())
            .contains(control.rect.center())
    {
        *follow = false;
    }
    ui.add_space(theme::GRID);
    if scroll_list(
        ui,
        score.heading.or(rows.shown),
        score.line.filter(|_| *follow),
    ) {
        *follow = false;
    }
    if let Some(drag) = lifted {
        scroll_towards(ui, drag.pointer, &rows.cards);
    }
    TrackListOutput {
        request: new.map(Request::NewInstrument).or(rows.request),
        listen: rows
            .listen
            .and_then(|target| target.still_selected(model).map(|_| target.row)),
        changed,
    }
}

/// What all the rows say after one frame.
#[derive(Default)]
struct Rows {
    /// Where their cards are, from the top.
    cards: Vec<Extent>,
    /// What is being done with their handles.
    grips: Vec<Grip>,
    /// Where their handles were grabbed, see [`drag_of`].
    grabs: Vec<f32>,
    /// The changes for the model, each with its row.
    edits: Vec<(RowId, RowEdit)>,
    /// What the app is asked for, if anything.
    request: Option<Request>,
    /// The track that is to be heard once.
    listen: Option<SoundTarget>,
    /// What the list is to be scrolled to, if anything asked for it.
    shown: Option<Rect>,
    /// The rows that the user did something to, as they sounded before.
    touched: Vec<(RowId, Voice)>,
}

impl Rows {
    /// Takes in what the row says.
    fn add(&mut self, row: &TrackRow, output: RowOutput) {
        let id = row.id;
        let done = output.done;
        self.cards.push(output.card);
        self.grips.push(done.grip);
        self.grabs.push(output.grab);
        if done.listen {
            self.listen = Some(SoundTarget::of(row));
        }
        self.shown = output.shown.or(self.shown);
        self.request = done.request.or(self.request.take());
        self.edits
            .extend(done.edits.into_iter().map(|edit| (id, edit)));
    }
}

/// Draws the cards of all the tracks.
fn rows_ui(
    ui: &mut egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    position: Option<&Position>,
) -> Rows {
    let audible = audible_tracks(model);
    let choices = Choices {
        pattern: model
            .made_with_track()
            .map(|(i, made)| (i, Arc::clone(made)))
            .collect(),
        shelf,
    };
    let mut rows = Rows::default();
    let master_bpm = model.bpm;
    let count = model.rows.len();
    for (index, row) in model.rows.iter_mut().enumerate() {
        let context = RowContext {
            index,
            count,
            audible: audible.get(index) == Some(&true),
            playhead: position.map(|position| position.playhead_step(index, row)),
            master_bpm,
            pattern_swing: model.swing,
            choices: &choices,
        };
        let before = row.voice();
        let output = row_ui(ui, context, row);
        if !output.done.edits.is_empty() || row.voice() != before {
            rows.touched.push((row.id, before));
        }
        rows.add(row, output);
    }
    rows
}

/// Draws the line that shows where the dragged track would land.
fn paint_landing(ui: &egui::Ui, cards: &[Extent], drag: Drag) {
    let half_gap = theme::GRID / 2.0;
    if let Some(y) = reorder::drop_line(cards, drag.from, drag.to, half_gap) {
        paint_drop_line(ui, y);
    }
}

/// The first of the `touched` rows that does not sound as it did.
fn first_changed(model: &Model, touched: &[(RowId, Voice)]) -> Option<RowId> {
    let changed = touched.iter().find(|(id, before)| {
        let mut rows = model.rows.iter();
        rows.any(|row| row.id == *id && row.voice() != *before)
    });
    changed.map(|(id, _)| *id)
}

/// Why no track can be added.
fn no_room() -> String {
    format!("A pattern has at most {MAX_TRACKS} tracks")
}

/// The button that adds a track, and the list that adds one with a new
/// instrument. Returns the start that was picked for such a one.
fn add_controls(ui: &mut egui::Ui, model: &mut Model, revision: u64) -> Option<Preset> {
    // Keep both targets when tracks move or disappear, until the pattern
    // changes or the controls are greyed out.
    let enabled = ui.is_enabled() && model.rows.len() < MAX_TRACKS;
    let id = ui.scope_id().with(("add", revision, enabled));
    ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
        ui.horizontal(|ui| {
            ui.add_space(f32::from(theme::SIDE_MARGIN));
            if ui
                .add_enabled(enabled, egui::Button::new("Add track"))
                .on_disabled_hover_text(no_room())
                .clicked()
            {
                model.add_row();
            }
            let list = ui
                .add_enabled_ui(enabled, |ui| new_instrument_list(ui, Kit::shipped()))
                .inner;
            // The track that it adds gets the keyboard.
            if list.inner.is_some() {
                let _ = leave_list(ui, &list.response);
            }
            list.response.on_disabled_hover_text(no_room());
            list.inner
        })
        .inner
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use syzygy_document::fixtures::{four_tracks, knob, row, shared_ride};
    use syzygy_engine::Articulation;

    #[test]
    fn the_cards_and_overview_can_read_all_mutes_and_solos_without_allocating()
    -> Result<(), Box<dyn Error>> {
        use syzygy_document::fixtures::{row_mut, sixteenths};
        use syzygy_engine::Instrument;

        let mut model = sixteenths(&[(Instrument::Ride, "X"); MAX_TRACKS]);
        row_mut(&mut model, 0)?.muted = true;
        row_mut(&mut model, 1)?.solo = true;
        row_mut(&mut model, MAX_TRACKS - 1)?.solo = true;
        for count in [MAX_TRACKS, 4, 1, 0] {
            model.rows.truncate(count);
            let mut heard = [false; MAX_TRACKS];
            let measured = allocation_counter::measure(|| {
                heard = audible_tracks(&model);
            });
            assert_eq!(measured.count_total, 0);
            for (index, active) in heard.into_iter().enumerate() {
                assert_eq!(active, model.is_audible(index));
            }
        }
        Ok(())
    }

    #[test]
    fn changing_just_the_row_wav_cancels_the_old_target() -> Result<(), Box<dyn Error>> {
        let mut model = four_tracks();
        model.set_sound(0, SoundChoice::file("first.wav".into()));
        let target = SoundTarget::of(row(&model, 0)?);
        assert_eq!(target.place_in(&model), Some(0));
        model.set_sound(0, SoundChoice::file("next.wav".into()));
        assert_eq!(target.place_in(&model), None);
        Ok(())
    }

    #[test]
    fn changing_only_the_playing_area_invalidates_a_waiting_preview() -> Result<(), Box<dyn Error>>
    {
        let mut model = four_tracks();
        model.make_instrument(0, &|_| false);
        let target = SoundTarget::of(row(&model, 0)?);
        let before = model.made_of(0).ok_or("no instrument")?;
        let mut edited = before.as_ref().clone();
        edited
            .sounds
            .get_mut(0)
            .set_articulation(Some(Articulation::RideEdge));
        model.edit_instrument(0, &before, &edited);
        let now = model.made_of(0).ok_or("no instrument")?;
        assert_eq!(before.sounds.id(0), now.sounds.id(0));
        assert_eq!(before.sounds.get(0).key, now.sounds.get(0).key);
        assert_eq!(before.sounds.get(0).design, now.sounds.get(0).design);
        assert_eq!(target.place_in(&model), None);
        Ok(())
    }

    #[test]
    fn remove_refers_to_what_was_shown_even_if_another_row_edits_it() -> Result<(), Box<dyn Error>>
    {
        let mut model = shared_ride(1)?;
        let before = model.made_of(0).ok_or("no instrument")?;
        let id = row(&model, 0)?.id;
        let mut remove = Request::Shelf(id, Arc::clone(&before), Choice::Forget);
        let mut save = Request::Shelf(id, Arc::clone(&before), Choice::Keep);
        let mut edited = before.as_ref().clone();
        *knob(&mut edited.sounds.get_mut(0).design, "level")? = 0.37;
        model.edit_instrument(1, &before, &edited);
        let current = model.made_of(0).ok_or("no instrument")?;
        assert_ne!(before, current);
        remove.include_edits(&model);
        save.include_edits(&model);
        assert_eq!(remove, Request::Shelf(id, before, Choice::Forget));
        assert_eq!(save, Request::Shelf(id, current, Choice::Keep));
        Ok(())
    }
}
