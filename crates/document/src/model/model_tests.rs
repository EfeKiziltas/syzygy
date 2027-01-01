//! Tests of the pattern and of what can be done to it.

use proptest::prelude::*;
use std::collections::HashSet;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;

use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{Beats, BeatsPerBar, Cell, Instrument, Overview, Step, StepDuration, Tempo};

use super::test_support::{heard, ride_and_hat, tempo};
use super::{
    EqChoice, MAX_CELL_LEN, MAX_DRAFT_LEN, Model, OverviewCache, OverviewState, Position, RowId,
    SoundChoice, StepChoice, StripChoice, TrackRow, realignment_text, seconds_until_visible_change,
};
use crate::arrangement::Snapshot;
use crate::fixtures::{four_tracks, row, row_mut, shaker, sixteenths};
use crate::instrument::kit::{Kit, Preset};
use crate::instrument::{MadeInstrument, Name, SoundList, Tint, Voice};

fn notations(model: &Model) -> Vec<String> {
    model.rows.iter().map(|row| row.notation.clone()).collect()
}

#[test]
fn the_default_is_the_starter_groove_in_the_order_of_drum_notation() {
    use syzygy_engine::Articulation::{HatPedal, Kick, RideBow, SnareCentre};
    use syzygy_engine::Limb::{LeftFoot, LeftHand, RightFoot, RightHand};
    let model = Model::default();
    assert_eq!(model.bpm, tempo(100));
    assert_eq!(model.master, StripChoice::default());
    // Cymbals at the top, the snare in the middle and the kick at the bottom.
    let instruments: Vec<_> = model
        .rows
        .iter()
        .map(|row| row.instrument.clone())
        .collect();
    assert_eq!(
        instruments,
        [
            Instrument::Ride,
            Instrument::HiHat,
            Instrument::Snare,
            Instrument::Kick
        ]
    );
    assert_eq!(notations(&model), ["X.x.x..", "X...", "....X...", "X.."]);
    let strokes: Vec<_> = model
        .rows
        .iter()
        .filter_map(|row| row.selected_sound().articulation)
        .collect();
    assert_eq!(strokes, [RideBow, HatPedal, SnareCentre, Kick]);
    let limbs: Vec<_> = strokes.iter().map(|stroke| stroke.info().limb).collect();
    assert_eq!(limbs, [RightHand, LeftFoot, LeftHand, RightFoot]);
    let keys: Vec<_> = model
        .pattern()
        .tracks
        .iter()
        .map(|track| track.part.key().number())
        .collect();
    assert_eq!(keys, [51, 44, 38, 36]);
    let sounds: Vec<_> = model.rows.iter().map(TrackRow::sound_label).collect();
    assert_eq!(
        sounds,
        ["Bow · Bright", "Pedal · Chick", "Centre · Crack", "Deep"]
    );
    // The ride is a little quieter than the rest, and no equalizer is set.
    let volumes: Vec<_> = model
        .rows
        .iter()
        .map(|row| row.strip.volume.percent())
        .collect();
    assert_eq!(volumes, [80, 100, 100, 100]);
    assert!(model.rows.iter().skip(1).all(|row| row.strip.is_neutral()));
    assert!(model.rows.iter().all(|r| r.strip.eq == EqChoice::default()));
    assert!(model.rows.iter().all(|r| r.step == StepChoice::Sixteenth));
    assert!(model.rows.iter().all(|r| r.notation_error.is_none()));
    assert!(model.rows.iter().all(|r| r.own_bpm.is_none()));
    assert!(model.rows.iter().all(|r| !r.muted && !r.solo));
}

#[test]
fn the_default_pattern_realigns_every_forty_two_beats() {
    // lcm(7, 4, 8, 3) = 168 sixteenths = 42 beats.
    let pattern = Model::default().pattern();
    assert_eq!(pattern.cycle(), Some(Beats::from_integer(42)));
    assert_eq!(
        realignment_text(&pattern, BeatsPerBar::FOUR),
        "Realigns every 42 beats (10½ bars of 4/4)"
    );
    // It is short enough to have an overview.
    assert!(OverviewState::of(&Model::default()).reason().is_none());
}

#[test]
fn a_row_from_a_cell_matches_the_notation_and_has_its_own_id() -> Result<(), Box<dyn Error>> {
    let cell = Cell::new(vec![Step::Accent, Step::Rest, Step::Ghost, Step::Stroke])?;
    let row = TrackRow::from_cell(Instrument::Snare, cell, StepChoice::EighthTriplet);
    let typed = TrackRow::from_notation(Instrument::Snare, "X.gx", StepChoice::EighthTriplet)
        .ok_or("valid notation")?;
    assert_eq!(row.notation, "X.gx");
    assert_eq!(row.notation_error, None);
    assert_eq!(row, typed);
    assert_ne!(row.id, typed.id);
    Ok(())
}

#[test]
fn an_added_row_starts_with_the_first_builtin_sound() {
    let mut model = sixteenths(&[]);
    model.add_row();
    assert_eq!(
        model.rows.first().map(|row| &row.sound),
        Some(&SoundChoice::builtin(0))
    );
}

#[test]
fn set_sound_changes_one_row() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.set_sound(2, SoundChoice::builtin(2));
    assert_eq!(row(&model, 2)?.sound, SoundChoice::builtin(2));
    assert_eq!(row(&model, 2)?.sound_label(), "Rim");
    assert_eq!(row(&model, 0)?.sound, SoundChoice::builtin(0));
    // Too big a variant is the last one; a missing row is ignored.
    model.set_sound(2, SoundChoice::builtin(99));
    assert_eq!(
        row(&model, 2)?.sound,
        SoundChoice::builtin(Kit::shipped().sounds(Instrument::Snare).last())
    );
    let before = model.clone();
    model.set_sound(99, SoundChoice::builtin(1));
    assert_eq!(model, before);
    Ok(())
}

#[test]
fn a_custom_sound_is_labelled_with_its_file_name() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Kick, "X.x")]);
    model.set_sound(0, SoundChoice::file(PathBuf::from("/samples/big kick.wav")));
    assert_eq!(row(&model, 0)?.sound_label(), "big kick.wav");
    // A path without a file name falls back to the whole path.
    assert_eq!(
        SoundChoice::file(PathBuf::from("/")).label(&Instrument::Kick.into()),
        "/"
    );
    Ok(())
}

#[test]
fn choosing_a_pedal_releases_a_pinned_hand_and_the_reverse() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Limb::{LeftFoot, LeftHand, RightFoot, RightHand};
    let mut model = four_tracks();
    let before = model.clone();
    row_mut(&mut model, 1)?.limb = Some(LeftHand);
    assert_ne!(before, model);
    assert_eq!(before.pattern(), model.pattern());
    assert_eq!(
        Snapshot::of(&before).playback().tracks,
        Snapshot::of(&model).playback().tracks
    );
    model.set_sound(1, SoundChoice::builtin(2));
    assert_eq!(row(&model, 1)?.limb, Some(LeftHand));
    let pedal = Kit::shipped()
        .preset(syzygy_engine::Articulation::HatPedal)
        .ok_or("no pedal")?;
    model.set_sound(1, SoundChoice::builtin(pedal.variant()));
    assert_eq!(row(&model, 1)?.limb, None);
    assert!(!row(&model, 1)?.can_use(RightHand));
    row_mut(&mut model, 1)?.limb = Some(RightFoot);
    model.make_instrument(1, &|_| false);
    assert_eq!(row(&model, 1)?.limb, Some(RightFoot));
    let made = model.made_of(1).ok_or("no copy")?;
    let mut updated = (*made).clone();
    updated.sounds.get_mut(0).articulation = Some(syzygy_engine::Articulation::HatBowOpen);
    model.edit_instrument(1, &made, &updated);
    assert_eq!(row(&model, 1)?.limb, None);
    assert!(!row(&model, 1)?.can_use(LeftFoot));
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    assert!(
        syzygy_engine::Limb::ALL
            .into_iter()
            .all(|limb| model.rows.get(1).is_some_and(|r| r.can_use(limb)))
    );
    Ok(())
}

#[test]
fn a_new_instrument_starts_on_its_first_sound_and_keeps_a_track_wav() -> Result<(), Box<dyn Error>>
{
    let mut model = sixteenths(&[(Instrument::Kick, "X"), (Instrument::Snare, "x")]);
    model.set_sound(0, SoundChoice::builtin(1));
    model.set_sound(1, SoundChoice::file(PathBuf::from("/a/snare.wav")));
    assert_eq!(row(&model, 0)?.sound_label(), "Punchy");
    for row in &mut model.rows {
        row.set_instrument(Instrument::Ride);
    }
    assert_eq!(row(&model, 0)?.sound, SoundChoice::builtin(0));
    assert_eq!(row(&model, 0)?.sound_label(), "Bow · Bright");
    assert_eq!(row(&model, 1)?.instrument, Instrument::Ride);
    assert_eq!(row(&model, 1)?.sound_label(), "snare.wav");
    Ok(())
}

#[test]
fn a_choice_past_the_end_gets_the_last_sound() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Cowbell, "X")]);
    model.set_sound(0, SoundChoice::builtin(99));
    let last = Kit::shipped().sounds(Instrument::Cowbell).last();
    assert_eq!(row(&model, 0)?.sound, SoundChoice::builtin(last));
    Ok(())
}

#[test]
fn step_choice_labels_and_durations() {
    assert_eq!(StepChoice::Quarter.label(), "1/4");
    assert_eq!(StepChoice::Eighth.label(), "1/8");
    assert_eq!(StepChoice::EighthTriplet.label(), "1/8 triplet");
    assert_eq!(StepChoice::Sixteenth.label(), "1/16");
    assert_eq!(StepChoice::DEFAULT_TUPLET.label(), "5 over 4");
    assert_eq!(StepChoice::Sixteenth.duration(), StepDuration::SIXTEENTH);
    assert_eq!(
        StepChoice::DEFAULT_TUPLET.duration().beats(),
        Beats::new(4, 5)
    );
}

#[test]
fn every_preset_has_its_label_and_duration() {
    let expected = [
        ("1/4", StepDuration::QUARTER),
        ("1/8", StepDuration::EIGHTH),
        ("1/8 triplet", StepDuration::EIGHTH_TRIPLET),
        ("1/16", StepDuration::SIXTEENTH),
    ];
    assert_eq!(StepChoice::PRESETS.len(), expected.len());
    for (preset, (label, duration)) in StepChoice::PRESETS.into_iter().zip(expected) {
        assert_eq!(preset.label(), label);
        assert_eq!(preset.duration(), duration);
    }
}

#[test]
fn a_cell_never_becomes_empty() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Kick, "X.x")]);
    // Cutting every step is the one edit that would leave nothing: it is ignored.
    let first = model.rows.first_mut().ok_or("no row")?;
    first.edit_steps(Vec::clear);
    assert_eq!(row(&model, 0)?.notation, "X.x");
    Ok(())
}

#[test]
fn tuplet_values_are_clamped() {
    let wild = StepChoice::Tuplet {
        strokes: 0,
        beats: 1000,
    };
    // 0 becomes 1 stroke, 1000 becomes 32 beats.
    assert_eq!(wild.duration().beats(), Beats::from_integer(32));
}

#[test]
fn cycle_step_goes_round() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Kick, "X.x")]);
    let mut seen = Vec::new();
    for _ in 0..5 {
        model.cycle_step(0, 1);
        seen.extend(row(&model, 0)?.cell.steps().get(1).copied());
    }
    assert_eq!(
        seen,
        [
            Step::Stroke,
            Step::Accent,
            Step::Ghost,
            Step::Rest,
            Step::Stroke
        ]
    );
    assert_eq!(row(&model, 0)?.notation, "Xxx");
    Ok(())
}

#[test]
fn clear_step_makes_a_rest() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Kick, "X.x")]);
    model.clear_step(0, 0);
    assert_eq!(row(&model, 0)?.notation, "..x");
    Ok(())
}

#[test]
fn edits_out_of_range_do_nothing() {
    let mut model = sixteenths(&[(Instrument::Kick, "X.x")]);
    let before = model.clone();
    model.cycle_step(0, 99);
    model.cycle_step(99, 0);
    model.clear_step(99, 0);
    model.set_length(99, 4);
    model.set_notation(99, "X");
    model.remove_row(99);
    assert_eq!(model, before);
}

#[test]
fn set_length_pads_truncates_and_clamps() -> Result<(), Box<dyn Error>> {
    let mut model = ride_and_hat();
    model.set_length(1, 6);
    assert_eq!(row(&model, 1)?.notation, "X.....");
    model.set_length(1, 2);
    assert_eq!(row(&model, 1)?.notation, "X.");
    model.set_length(1, 0);
    assert_eq!(row(&model, 1)?.notation, "X");
    model.set_length(1, 500);
    assert_eq!(row(&model, 1)?.cell.len().get(), MAX_CELL_LEN);
    Ok(())
}

#[test]
fn set_notation_accepts_valid_text() -> Result<(), Box<dyn Error>> {
    let mut model = ride_and_hat();
    model.set_notation(1, "Xg.x");
    let hihat = row(&model, 1)?;
    assert_eq!(hihat.cell.to_string(), "Xg.x");
    assert_eq!(hihat.notation, "Xg.x");
    assert_eq!(hihat.notation_error, None);
    Ok(())
}

#[test]
fn set_notation_refuses_a_cell_longer_than_the_limit() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X..")]);
    let before = row(&model, 0)?.cell.clone();
    model.set_notation(0, &"X".repeat(MAX_CELL_LEN + 1));
    let ride = row(&model, 0)?;
    assert_eq!(ride.cell, before);
    // The text is kept whole, so what is shown is what is wrong.
    assert_eq!(ride.notation, "X".repeat(MAX_CELL_LEN + 1));
    assert_eq!(
        ride.notation_error.as_deref(),
        Some("a cell has at most 32 steps")
    );
    // Exactly the limit is fine.
    model.set_notation(0, &"X".repeat(MAX_CELL_LEN));
    assert_eq!(row(&model, 0)?.cell.len().get(), MAX_CELL_LEN);
    assert_eq!(row(&model, 0)?.notation_error, None);
    Ok(())
}

#[test]
fn a_long_draft_is_kept_whole_and_a_huge_one_is_cut() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X..")]);
    let before = row(&model, 0)?.cell.clone();
    model.set_notation(0, &"X".repeat(40));
    assert_eq!(row(&model, 0)?.notation, "X".repeat(40));

    // Characters of more than one byte: the cut is between characters.
    model.set_notation(0, &"é".repeat(100_000));
    let ride = row(&model, 0)?;
    assert_eq!(ride.notation, "é".repeat(MAX_DRAFT_LEN));
    assert_eq!(
        ride.notation_error.as_deref(),
        Some("a cell has at most 32 steps")
    );
    assert_eq!(ride.cell, before);
    Ok(())
}

#[test]
fn set_notation_keeps_the_old_cell_on_error() -> Result<(), Box<dyn Error>> {
    let mut model = ride_and_hat();
    model.set_notation(1, "X.q");
    let hihat = row(&model, 1)?;
    assert_eq!(hihat.cell.to_string(), "X...");
    assert_eq!(hihat.notation, "X.q");
    assert_eq!(
        hihat.notation_error.as_deref(),
        Some("'q' is not a step. Use X accent, x stroke, g ghost or . rest.")
    );

    model.set_notation(1, "");
    assert_eq!(
        row(&model, 1)?.notation_error.as_deref(),
        Some("a cell must have at least one step")
    );
    assert_eq!(row(&model, 1)?.cell.to_string(), "X...");

    // A later grid edit repairs the draft.
    model.cycle_step(1, 1);
    assert_eq!(row(&model, 1)?.notation, "Xx..");
    assert_eq!(row(&model, 1)?.notation_error, None);
    Ok(())
}

#[test]
fn as_saved_drops_invalid_text_and_keeps_the_rows() -> Result<(), Box<dyn Error>> {
    let mut model = ride_and_hat();
    model.set_notation(0, "X.q");
    let saved = model.playable().into_owned();
    let ride = row(&saved, 0)?;
    assert_eq!(ride.notation, "X.x");
    assert_eq!(ride.notation_error, None);
    assert_eq!(ride.id, row(&model, 0)?.id);
    // Nothing else differs, and the model keeps what was typed.
    assert_eq!(saved.rows.get(1..), model.rows.get(1..));
    assert_eq!(row(&model, 0)?.notation, "X.q");
    Ok(())
}

#[test]
fn only_a_model_with_invalid_text_is_copied_to_be_played() {
    let mut model = ride_and_hat();
    assert!(matches!(model.playable(), std::borrow::Cow::Borrowed(_)));
    model.set_notation(0, "X.q");
    assert_eq!(*model.playable(), model.playable().into_owned());
    assert_ne!(*model.playable(), model);
}

#[test]
fn add_row_picks_unused_instruments_then_stops() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.add_row();
    // Ride, hi-hat, snare and kick are taken; the cowbell is free.
    assert_eq!(row(&model, 4)?.instrument, Instrument::Cowbell);
    assert_eq!(row(&model, 4)?.notation, "X...");
    assert_eq!(row(&model, 4)?.step, StepChoice::Sixteenth);
    while model.rows.len() < Instrument::ALL.len() {
        model.add_row();
    }
    let used: HashSet<_> = model
        .rows
        .iter()
        .map(|row| row.instrument.name().to_owned())
        .collect();
    assert_eq!(used.len(), Instrument::ALL.len());
    // All are taken now, so it starts again.
    model.add_row();
    assert_eq!(row(&model, used.len())?.instrument, Instrument::Kick);
    for _ in 0..MAX_TRACKS {
        model.add_row();
    }
    assert_eq!(model.rows.len(), MAX_TRACKS);
    Ok(())
}

#[test]
fn remove_row_shrinks_the_list() {
    let mut model = four_tracks();
    model.remove_row(0);
    assert_eq!(model.rows.len(), 3);
    assert_eq!(notations(&model).first().map(String::as_str), Some("X..."));
}

#[test]
fn pattern_mirrors_the_rows() {
    let pattern = four_tracks().pattern();
    assert_eq!(pattern.tracks.len(), 4);
    assert_eq!(
        pattern.tracks.first().map(|t| t.part.name()),
        Some(Instrument::Ride.name())
    );
}

#[test]
fn the_tracks_with_invalid_notation_are_found() {
    let mut model = four_tracks();
    assert_eq!(model.invalid_notation_rows(), Vec::<usize>::new());
    model.set_notation(1, "X.q");
    model.set_notation(3, "");
    assert_eq!(model.invalid_notation_rows(), vec![1, 3]);
    model.set_notation(1, "X...");
    assert_eq!(model.invalid_notation_rows(), vec![3]);
}

#[test]
fn effective_step_follows_own_tempo() -> Result<(), Box<dyn Error>> {
    let made = TrackRow::from_notation(Instrument::Kick, "X", StepChoice::Quarter);
    let mut row = made.ok_or("row failed")?;
    assert_eq!(row.effective_step(tempo(100)), StepDuration::QUARTER);
    row.own_bpm = Some(tempo(150));
    // 150 against 100 is faster: a beat lasts 2/3 of a master beat.
    assert_eq!(row.effective_step(tempo(100)), StepDuration::new(2, 3)?);
    Ok(())
}

#[test]
fn free_tempo_changes_the_realignment() {
    let rows = (0..2)
        .filter_map(|_| TrackRow::from_notation(Instrument::Kick, "X", StepChoice::Quarter))
        .collect();
    let mut model = Model {
        rows,
        bpm: tempo(100),
        swing: syzygy_engine::Swing::Straight,
        master: StripChoice::default(),
    };
    assert_eq!(
        realignment_text(&model.pattern(), BeatsPerBar::FOUR),
        "Realigns every 1 beat (¼ bar of 4/4)"
    );
    model.set_own_bpm(1, Some(tempo(150)));
    // Steps of 1 and 2/3 beats line up again every 2 beats.
    assert_eq!(model.pattern().cycle(), Some(Beats::from_integer(2)));
    assert_eq!(
        realignment_text(&model.pattern(), BeatsPerBar::FOUR),
        "Realigns every 2 beats (½ bar of 4/4)"
    );
}

#[test]
fn set_own_bpm_sets_and_clears() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Ride, "X..")]);
    let free = model.clone();
    model.set_own_bpm(0, Some(tempo(120)));
    assert_eq!(row(&model, 0)?.own_bpm, Some(tempo(120)));
    assert_ne!(model, free);
    model.set_own_bpm(0, None);
    assert_eq!(row(&model, 0)?.own_bpm, None);
    let before = model.clone();
    model.set_own_bpm(99, Some(tempo(120)));
    assert_eq!(model, before);
    Ok(())
}

#[test]
fn master_tempo_changes_the_pattern_only_for_free_tracks() {
    let mut model = four_tracks();
    let before = model.pattern();
    model.bpm = tempo(140);
    assert_eq!(model.pattern(), before);

    model.set_own_bpm(0, Some(tempo(133)));
    let before = model.pattern();
    model.bpm = tempo(100);
    assert_ne!(model.pattern(), before);
}

/// Four tracks with the rows `muted` and `solo` (by index) switched on.
fn mixed(muted: &[usize], solo: &[usize]) -> Model {
    let mut model = four_tracks();
    for (index, row) in model.rows.iter_mut().enumerate() {
        row.muted = muted.contains(&index);
        row.solo = solo.contains(&index);
    }
    model
}

#[test]
fn every_track_is_heard_unless_something_says_otherwise() {
    assert_eq!(heard(&mixed(&[], &[])), [true; 4]);
    assert_eq!(heard(&mixed(&[1], &[])), [true, false, true, true]);
    assert_eq!(heard(&mixed(&[0, 3], &[])), [false, true, true, false]);
}

#[test]
fn while_a_track_is_soloed_only_soloed_tracks_are_heard() {
    assert_eq!(heard(&mixed(&[], &[2])), [false, false, true, false]);
    assert_eq!(heard(&mixed(&[], &[0, 2])), [true, false, true, false]);
    // A soloed track that is also muted is silent, and the solo still silences the others.
    assert_eq!(heard(&mixed(&[2], &[2])), [false; 4]);
    assert_eq!(heard(&mixed(&[0], &[0, 1])), [false, true, false, false]);
}

#[test]
fn a_track_that_does_not_exist_is_not_heard_and_has_no_strip() {
    let model = four_tracks();
    assert!(!model.is_audible(4));
    assert!(Snapshot::of(&model).playback().strips.get(4).is_none());
}

#[test]
fn a_silenced_track_keeps_its_equalizer_and_its_stored_volume() -> Result<(), Box<dyn Error>> {
    let mut model = mixed(&[1], &[]);
    let heard = StripChoice::new(80, EqChoice::default());
    row_mut(&mut model, 0)?.strip = heard;
    let strip = StripChoice::new(60, EqChoice::new(-4, 2, 5));
    row_mut(&mut model, 1)?.strip = strip;
    let snapshot = Snapshot::of(&model);
    let silent = snapshot
        .playback()
        .strips
        .get(1)
        .copied()
        .ok_or("no strip")?;
    assert!(silent.gain() < f32::EPSILON);
    assert_eq!(silent.eq(), strip.to_settings().eq());
    assert_eq!(row(&model, 1)?.strip, strip);
    // A heard track plays with exactly its own strip: the ride's is at 80.
    assert_eq!(
        snapshot.playback().strips.first(),
        Some(&heard.to_settings())
    );
    row_mut(&mut model, 1)?.muted = false;
    assert_eq!(
        Snapshot::of(&model).playback().strips.get(1),
        Some(&strip.to_settings())
    );
    Ok(())
}

#[test]
fn the_audible_pattern_leaves_out_the_tracks_that_are_not_heard() {
    let model = mixed(&[1], &[]);
    assert_eq!(model.audible_pattern().tracks.len(), 3);
    assert_eq!(model.pattern().tracks.len(), 4);
    assert_eq!(mixed(&[], &[3]).audible_pattern().tracks.len(), 1);
    assert_eq!(mixed(&[0, 1, 2, 3], &[]).audible_pattern().tracks.len(), 0);
    assert_eq!(four_tracks().audible_pattern(), four_tracks().pattern());
}

#[test]
fn muting_and_soloing_make_rows_differ() {
    assert_ne!(mixed(&[0], &[]), four_tracks());
    assert_ne!(mixed(&[], &[0]), four_tracks());
}

/// Everything a user can do to the model, as data, so random sequences can be run.
#[derive(Debug, Clone)]
enum Operation {
    AddRow,
    RemoveRow(usize),
    CycleStep(usize, usize),
    ClearStep(usize, usize),
    SetLength(usize, usize),
    SetOwnBpm(usize, Option<u16>),
    SetSound(usize, usize),
    SetNotation(usize, String),
    SetBpm(u16),
    SetEq(Option<usize>, i8, i8, i8),
    ResetEq(Option<usize>),
    SetVolume(Option<usize>, u8),
    SetStep(usize, u64, u64),
    MoveRow(usize, usize),
}

fn draft_text(extra: &str) -> impl Strategy<Value = String> {
    // Keep the character order of the regular expressions used for saved seeds.
    let mut symbols = Vec::from(Step::ALL.map(Step::symbol));
    symbols.extend(extra.chars());
    symbols.sort_unstable();
    let ranges = symbols.into_iter().map(|symbol| symbol..=symbol).collect();
    let symbol = prop::char::ranges(ranges);
    prop::collection::vec(symbol, 0..=45).prop_map(String::from_iter)
}

fn operation() -> impl Strategy<Value = Operation> {
    use proptest::prelude::{Just, any, prop_oneof};
    let row = 0_usize..20;
    // `None` is the master strip.
    let strip = proptest::option::of(row.clone());
    prop_oneof![
        Just(Operation::AddRow),
        row.clone().prop_map(Operation::RemoveRow),
        (row.clone(), 0_usize..40).prop_map(|(r, s)| Operation::CycleStep(r, s)),
        (row.clone(), 0_usize..40).prop_map(|(r, s)| Operation::ClearStep(r, s)),
        (row.clone(), 0_usize..100).prop_map(|(r, n)| Operation::SetLength(r, n)),
        (row.clone(), proptest::option::of(any::<u16>()))
            .prop_map(|(r, b)| Operation::SetOwnBpm(r, b)),
        (row.clone(), 0_usize..10).prop_map(|(r, v)| Operation::SetSound(r, v)),
        (
            row.clone(),
            prop_oneof![3 => draft_text(""), 1 => draft_text("q ")]
        )
            .prop_map(|(r, t)| Operation::SetNotation(r, t)),
        (20_u16..=400).prop_map(Operation::SetBpm),
        (strip.clone(), any::<i8>(), any::<i8>(), any::<i8>())
            .prop_map(|(s, a, b, c)| Operation::SetEq(s, a, b, c)),
        strip.clone().prop_map(Operation::ResetEq),
        (strip, any::<u8>()).prop_map(|(s, v)| Operation::SetVolume(s, v)),
        (row.clone(), 0_u64..40, 0_u64..40).prop_map(|(r, a, b)| Operation::SetStep(r, a, b)),
        (row.clone(), row).prop_map(|(from, to)| Operation::MoveRow(from, to)),
    ]
}

/// The master strip for `None`, else that row's strip, if the row exists.
fn strip_of(model: &mut Model, row: Option<usize>) -> Option<&mut StripChoice> {
    match row {
        None => Some(&mut model.master),
        Some(row) => model.rows.get_mut(row).map(|row| &mut row.strip),
    }
}

fn apply(model: &mut Model, operation: &Operation) {
    match operation {
        Operation::AddRow => {
            model.add_row();
        }
        Operation::RemoveRow(row) => model.remove_row(*row),
        Operation::MoveRow(from, to) => model.move_row(*from, *to),
        Operation::CycleStep(row, step) => model.cycle_step(*row, *step),
        Operation::ClearStep(row, step) => model.clear_step(*row, *step),
        Operation::SetLength(row, length) => model.set_length(*row, *length),
        Operation::SetOwnBpm(row, bpm) => {
            model.set_own_bpm(*row, bpm.map(Tempo::clamped));
        }
        Operation::SetSound(row, variant) => {
            model.set_sound(*row, SoundChoice::builtin(*variant));
        }
        Operation::SetNotation(row, text) => model.set_notation(*row, text),
        Operation::SetBpm(bpm) => model.bpm = Tempo::clamped(*bpm),
        Operation::SetEq(strip, low, mid, high) => {
            if let Some(strip) = strip_of(model, *strip) {
                strip.set_eq(*low, *mid, *high);
            }
        }
        Operation::ResetEq(strip) => {
            if let Some(strip) = strip_of(model, *strip) {
                strip.reset_eq();
            }
        }
        Operation::SetVolume(strip, volume) => {
            if let Some(strip) = strip_of(model, *strip) {
                *strip = StripChoice::new(*volume, strip.eq);
            }
        }
        Operation::SetStep(row, strokes, beats) => {
            if let Some(row) = model.rows.get_mut(*row) {
                row.step = StepChoice::Tuplet {
                    strokes: *strokes,
                    beats: *beats,
                };
            }
        }
    }
}

#[test]
fn a_pattern_with_few_very_long_steps_is_too_long_too_and_the_reason_fits_both() {
    // Two tracks of 41 steps in all, but they realign only after 285,696 beats.
    let mut model = sixteenths(&[(Instrument::Kick, "X"), (Instrument::Snare, "X")]);
    for (index, length) in [32, 9].into_iter().enumerate() {
        model.set_length(index, length);
    }
    // "1 over 32" and "1 over 31": one step in the space of 32 or 31 beats.
    for (row, beats) in model.rows.iter_mut().zip([32_u64, 31]) {
        row.step = StepChoice::Tuplet { strokes: 1, beats };
    }
    let state = OverviewState::of(&model);
    assert_eq!(state, OverviewState::TooLong);
    // The reason does not name a count of steps as the cause.
    assert_eq!(
        state.summary(),
        "Overview hidden: the pattern takes too many steps or beats to realign to draw in full. Limbs not checked."
    );
}

#[test]
fn the_window_and_export_agree_when_a_track_has_its_own_tempo_at_the_master_bpm() {
    let mut model = four_tracks();
    model.set_own_bpm(1, Some(model.bpm));
    let mut cache = OverviewCache::of(&model);
    assert_eq!(*cache.state(), OverviewState::OwnTempo);
    assert_eq!(*cache.state(), OverviewState::of(&model));

    model.set_own_bpm(1, None);
    assert!(cache.refresh(&model.pattern(), &model));
    assert!(cache.state().overview().is_some());
    assert_eq!(*cache.state(), OverviewState::of(&model));
}

/// The names of the rows, top to bottom.
fn row_ids(model: &Model) -> Vec<RowId> {
    model.rows.iter().map(|row| row.id).collect()
}

/// A model with `count` rows (at least one), all different.
fn model_of(count: usize) -> Model {
    let mut model = four_tracks();
    while model.rows.len() < count {
        model.add_row();
    }
    model.rows.truncate(count);
    model
}

#[test]
fn move_row_takes_the_first_to_the_last_place() {
    let mut model = four_tracks();
    let ids = row_ids(&model);
    model.move_row(0, 3);
    let expected: Vec<RowId> = ids.iter().skip(1).chain(ids.first()).copied().collect();
    assert_eq!(row_ids(&model), expected);
}

#[test]
fn move_row_takes_the_last_to_the_first_place() {
    let mut model = four_tracks();
    let ids = row_ids(&model);
    model.move_row(3, 0);
    let expected: Vec<RowId> = ids
        .last()
        .into_iter()
        .chain(&ids)
        .take(4)
        .copied()
        .collect();
    assert_eq!(row_ids(&model), expected);
}

#[test]
fn move_row_swaps_neighbours_in_either_direction() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    let [a, b, c, d]: [RowId; 4] = row_ids(&model).try_into().map_err(|_| "four rows")?;
    model.move_row(1, 2);
    assert_eq!(row_ids(&model), [a, c, b, d]);
    model.move_row(2, 1);
    assert_eq!(row_ids(&model), [a, b, c, d]);
    Ok(())
}

#[test]
fn move_row_keeps_what_the_row_is_and_changes_only_its_place() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.rows.first_mut().ok_or("no row")?.muted = true;
    let before = model.rows.first().ok_or("no row")?.clone();
    model.move_row(0, 2);
    let moved = model.rows.get(2).ok_or("no row")?;
    assert_eq!(moved, &before);
    assert_eq!(moved.id, before.id);
    Ok(())
}

#[test]
fn move_row_to_the_same_place_or_out_of_range_does_nothing() {
    let mut model = four_tracks();
    let before = model.clone();
    let ids = row_ids(&model);
    for (from, to) in [(2, 2), (0, 4), (4, 0), (99, 1), (1, 99), (usize::MAX, 0)] {
        model.move_row(from, to);
        assert_eq!(model, before);
        assert_eq!(row_ids(&model), ids);
    }
}

#[test]
fn move_row_with_a_single_row_or_none_does_nothing() {
    let mut single = model_of(1);
    let before = single.clone();
    single.move_row(0, 0);
    single.move_row(0, 1);
    assert_eq!(single, before);
    let mut none = sixteenths(&[]);
    none.move_row(0, 0);
    none.move_row(0, 1);
    assert_eq!(none.rows.len(), 0);
}

#[test]
fn a_reorder_changes_the_pattern_and_the_overview_that_is_built_from_it()
-> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    let mut cache = OverviewCache::of(&model);
    let first = cache.state().clone();
    model.move_row(0, 3);
    // The cache is built again, because the pattern is not what it was built for.
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(*cache.state(), OverviewState::of(&model));
    // The same tracks in another order are the same cycle, but the lanes follow the rows.
    assert_eq!(
        cache.state().overview().map(Overview::cycle),
        first.overview().map(Overview::cycle)
    );
    let sheet = cache.sheet(1000.0).ok_or("no sheet")?;
    let labels: Vec<&str> = sheet
        .shapes()
        .iter()
        .filter_map(|shape| match &shape.role {
            syzygy_export::Role::LaneLabel { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .take(4)
        .collect();
    assert_eq!(
        labels,
        [
            "1 Hi-hat · Bow · Closed",
            "2 Snare · Centre",
            "3 Kick · RF",
            "4 Ride · Bow"
        ]
    );
    Ok(())
}

#[test]
fn two_rows_that_say_the_same_swap_without_the_pattern_noticing() -> Result<(), Box<dyn Error>> {
    // Rows are equal when they say the same thing, whatever their names.
    let mut model = model_of(2);
    let [first, second]: [RowId; 2] = row_ids(&model).try_into().map_err(|_| "two rows")?;
    let copy = model.rows.first().ok_or("no row")?.clone();
    let other = model.rows.get_mut(1).ok_or("no row")?;
    *other = TrackRow { id: second, ..copy };
    let pattern = model.pattern();
    model.move_row(0, 1);
    // Nothing the audio plays changed, but the names swapped: the app tells the
    // two apart through the ids (see `Layout`), not through the pattern.
    assert_eq!(model.pattern(), pattern);
    assert_eq!(row_ids(&model), [second, first]);
    Ok(())
}

proptest::proptest! {
    /// A move changes nothing but the place of one row.
    #[test]
    fn move_row_moves_exactly_one_row(
        count in 1..=MAX_TRACKS,
        from in 0_usize..(MAX_TRACKS + 3),
        to in 0_usize..(MAX_TRACKS + 3),
    ) {
        use proptest::prop_assert_eq;
        let mut model = model_of(count);
        let before = row_ids(&model);
        model.move_row(from, to);
        let after = row_ids(&model);
        let mut sorted_before = before.iter().map(|id| id.get()).collect::<Vec<_>>();
        let mut sorted_after = after.iter().map(|id| id.get()).collect::<Vec<_>>();
        sorted_before.sort_unstable();
        sorted_after.sort_unstable();
        prop_assert_eq!(sorted_before, sorted_after);
        if from < count && to < count {
            prop_assert_eq!(after.get(to), before.get(from));
            let others_before: Vec<_> =
                before.iter().enumerate().filter(|(i, _)| *i != from).map(|(_, id)| id).collect();
            let others_after: Vec<_> =
                after.iter().enumerate().filter(|(i, _)| *i != to).map(|(_, id)| id).collect();
            prop_assert_eq!(others_before, others_after);
        } else {
            prop_assert_eq!(before, after);
        }
    }
}

proptest::proptest! {
    /// Whatever the user does, the model stays valid and everything derived from it works.
    #[test]
    fn random_edits_keep_the_model_valid(
        operations in proptest::collection::vec(operation(), 0..60),
        beats in proptest::prelude::any::<f64>(),
    ) {
        use proptest::prop_assert;
        let mut model = four_tracks();
        for operation in &operations {
            apply(&mut model, operation);
            prop_assert!(model.rows.len() <= MAX_TRACKS);
            let strips = model.rows.iter().map(|row| row.strip).chain([model.master]);
            for strip in strips {
                prop_assert!(EqChoice::RANGE.contains(&strip.eq.low));
                prop_assert!(EqChoice::RANGE.contains(&strip.eq.mid));
                prop_assert!(EqChoice::RANGE.contains(&strip.eq.high));
            }
            for row in &model.rows {
                prop_assert!((1..=MAX_CELL_LEN).contains(&row.cell.len().get()));
                prop_assert!(row.notation.chars().count() <= MAX_DRAFT_LEN);
                if row.notation_error.is_none() {
                    prop_assert_eq!(row.notation.clone(), row.cell.to_string());
                    prop_assert!(row.notation.chars().count() <= MAX_CELL_LEN);
                }
                prop_assert!(row.sound.variant <= row.instrument.sounds().last());
                let step = row.effective_step(model.bpm);
                prop_assert!(step.beats() > Beats::from_integer(0));
                prop_assert!(Position::steady(beats).playhead_step(0, row) < row.cell.len().get());
            }
            let pattern = model.pattern();
            prop_assert_eq!(pattern.tracks.len(), model.rows.len());
            // These must not panic, whatever the tuplets and tempos are.
            let _ = realignment_text(&pattern, BeatsPerBar::FOUR);
            let _ = seconds_until_visible_change(
                &Position::steady(beats),
                &model.rows,
                model.bpm,
            );
        }
    }
}

#[test]
fn a_track_gets_an_instrument_of_its_own_that_starts_like_the_one_it_had()
-> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.set_sound(3, SoundChoice::file(PathBuf::from("/kick.wav")));
    for index in 0..4 {
        model.make_instrument(index, &|name| name == "My Kick");
    }
    // There is no such track.
    model.make_instrument(4, &|_| false);
    let made = model.made_instruments();
    let names: Vec<_> = made.iter().map(|made| made.name.as_str()).collect();
    assert_eq!(names, ["My Ride", "My Hi-hat", "My Snare", "My Kick 2"]);
    let tints: HashSet<_> = made.iter().map(|made| made.tint).collect();
    assert_eq!(tints.len(), 4);
    let kick = made.last().ok_or("no kick")?;
    assert_eq!(kick.sounds.get(0).key, Instrument::Kick.key());
    // One sound, which plays the file that the track played.
    assert_eq!(kick.sounds.count(), 1);
    let sound = kick.sounds.get(0);
    assert_eq!(sound.name.as_str(), "kick");
    let kicks = Kit::shipped().sounds(Instrument::Kick);
    assert_eq!(sound.design, kicks.get(0).design);
    assert_eq!(row(&model, 3)?.voice(), Voice::File("/kick.wav".into()));
    assert_eq!(row(&model, 3)?.sound, SoundChoice::builtin(0));
    Ok(())
}

#[test]
fn each_hat_plays_its_own_note_even_when_made_or_replaced_by_a_file() -> Result<(), Box<dyn Error>>
{
    let mut model = four_tracks();
    for (place, key) in [(0, 42), (1, 46), (2, 46)] {
        row_mut(&mut model, 1)?.set_instrument(Instrument::HiHat);
        model.set_sound(1, SoundChoice::builtin(place));
        assert_eq!(
            row(&model, 1)?
                .to_track(model.bpm, model.swing)
                .part
                .key()
                .number(),
            key
        );
        row_mut(&mut model, 1)?.sound.file = Some("/hat.wav".into());
        model.make_instrument(1, &|_| false);
        assert_eq!(
            row(&model, 1)?
                .to_track(model.bpm, model.swing)
                .part
                .key()
                .number(),
            key
        );
    }
    Ok(())
}

#[test]
fn a_new_instrument_starts_with_the_sound_the_track_played() -> Result<(), Box<dyn Error>> {
    for instrument in Instrument::ALL {
        for (place, sound) in Kit::shipped().sounds(instrument).iter().enumerate() {
            let mut model = four_tracks();
            row_mut(&mut model, 3)?.set_instrument(instrument);
            model.set_sound(3, SoundChoice::builtin(place));
            let before = row(&model, 3)?.voice();
            model.make_instrument(3, &|_| false);
            let made = row(&model, 3)?.instrument.made().ok_or("not made")?;
            assert_eq!(made.sounds, SoundList::from(sound.clone()));
            assert_eq!(row(&model, 3)?.voice(), before);
            assert_eq!(before, Voice::Own(sound.design));
        }
    }
    Ok(())
}

#[test]
fn an_instrument_made_from_a_made_one_starts_as_its_copy() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    let shaker = Arc::new(shaker()?);
    row_mut(&mut model, 0)?.set_instrument(Arc::clone(&shaker));
    model.make_instrument(0, &|_| false);
    let copy = row(&model, 0)?.instrument.made().ok_or("not made")?;
    assert_eq!(copy.name.as_str(), "Shaker 2");
    assert_ne!(copy.tint, shaker.tint);
    assert_eq!(copy.sounds, shaker.sounds);
    for i in 0..copy.sounds.count() {
        assert_eq!(shaker.sounds.place_of(copy.sounds.id(i)), None);
    }
    let mut pending = (*shaker).clone();
    pending.name = Name::new("New name")?;
    pending
        .sounds
        .get_mut(0)
        .set_articulation(Some(syzygy_engine::Articulation::HatPedal));
    model.edit_instrument(0, &shaker, &pending);
    let unchanged = model.made_of(0).ok_or("lost the copy")?;
    assert_eq!(unchanged.name.as_str(), "Shaker 2");
    assert_eq!(unchanged.sounds, shaker.sounds);
    Ok(())
}

#[test]
fn a_change_of_an_instrument_reaches_every_track_that_plays_it() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    let shaker = Arc::new(shaker()?);
    for index in [0, 2] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&shaker));
    }
    assert_eq!(model.made_instruments(), [Arc::clone(&shaker)]);
    let brown = MadeInstrument {
        tint: Tint::Brown,
        ..(*shaker).clone()
    };
    model.edit_instrument(2, &shaker, &brown);
    assert_eq!(model.made_instruments(), [Arc::new(brown.clone())]);
    // The kit cannot be changed, and there is no fifth track.
    let before = model.clone();
    model.edit_instrument(1, &shaker, &brown);
    model.edit_instrument(4, &shaker, &brown);
    assert_eq!(model, before);
    // What was changed elsewhere since stays.
    let egg = MadeInstrument {
        name: Name::new("Egg")?,
        ..(*shaker).clone()
    };
    model.edit_instrument(0, &shaker, &egg);
    let both = MadeInstrument {
        name: Name::new("Egg")?,
        ..brown
    };
    assert_eq!(model.made_instruments(), [Arc::new(both)]);
    Ok(())
}

#[test]
fn replacing_a_sound_under_the_same_name_does_not_inherit_pending_edits()
-> Result<(), Box<dyn Error>> {
    let mut model = shared_sounds()?;
    let before = model.made_of(0).ok_or("no shaker")?;
    let mut edited = (*before).clone();
    edited
        .sounds
        .get_mut(2)
        .set_articulation(Some(syzygy_engine::Articulation::HatPedal));
    model.remove_sound(2, 2);
    model.add_sound(2);
    let new = model.made_of(2).ok_or("no shaker")?;
    assert_eq!(new.sounds.names(), before.sounds.names());
    assert_ne!(new.sounds.get(2).design, before.sounds.get(2).design);
    model.edit_instrument(0, &before, &edited);
    assert_eq!(model.made_of(0), Some(new));
    Ok(())
}

#[test]
fn a_stroke_edit_from_a_reordered_draft_follows_the_surviving_sound() -> Result<(), Box<dyn Error>>
{
    let mut model = shared_sounds()?;
    let before = model.made_of(0).ok_or("no shaker")?;
    let mut edited = (*before).clone();
    assert!(edited.sounds.remove(0));
    let mut changed = before.sounds.get(1).clone();
    changed.set_articulation(Some(syzygy_engine::Articulation::RideBell));
    *edited.sounds.get_mut(0) = changed.clone();
    // This is a new copy, even though its name is free again.
    let mut copy = before.sounds.get(0).clone();
    copy.set_articulation(Some(syzygy_engine::Articulation::HatPedal));
    edited.sounds.add_copy(copy).ok_or("full")?;
    model.edit_instrument(0, &before, &edited);
    let after = model.made_of(2).ok_or("no shaker")?;
    assert_eq!(after.sounds.get(0), before.sounds.get(0));
    assert_eq!(after.sounds.get(1), &changed);
    assert_eq!(after.sounds.get(2), before.sounds.get(2));
    Ok(())
}

#[test]
fn a_loaded_preset_follows_its_slot_and_replaces_even_the_unchanged_knobs()
-> Result<(), Box<dyn Error>> {
    use crate::fixtures::knob;
    let mut model = shared_sounds()?;
    let before = model.made_of(0).ok_or("lost shaker")?;
    let mut turned = before.as_ref().clone();
    *knob(&mut turned.sounds.get_mut(1).design, "level")? = 0.27;
    model.edit_instrument(2, &before, &turned);
    model.remove_sound(2, 0);

    let mut preset = before.as_ref().clone();
    preset.sounds.get_mut(1).name = Name::new("Quiet shaker")?;
    preset.sounds.mark_replaced(1);
    model.edit_instrument(0, &before, &preset);
    let replaced = model.made_of(2).ok_or("lost shaker")?;
    assert_eq!(replaced.sounds.get(0), preset.sounds.get(1));
    assert_eq!(replaced.sounds.id(0), preset.sounds.id(1));
    assert_eq!(replaced.sounds.place_of(before.sounds.id(1)), None);
    model.edit_instrument(2, &before, &turned);
    assert_eq!(model.made_of(2), Some(replaced));
    Ok(())
}

#[test]
fn a_sound_edit_follows_its_slot_when_a_neighbour_is_removed() -> Result<(), Box<dyn Error>> {
    let mut model = shared_sounds()?;
    let before = model.made_of(0).ok_or("no shaker")?;
    let mut edited = (*before).clone();
    let sound = edited.sounds.get_mut(2);
    sound.name = Name::new("Pedal")?;
    sound.set_articulation(Some(syzygy_engine::Articulation::HatPedal));
    model.remove_sound(2, 0);
    model.edit_instrument(0, &before, &edited);
    let made = model.made_of(2).ok_or("no shaker")?;
    assert_eq!(made.sounds.get(1), edited.sounds.get(2));
    assert_eq!(made.sounds.get(0), before.sounds.get(1));
    Ok(())
}

#[test]
fn simultaneous_renames_do_not_give_two_sounds_the_same_name() -> Result<(), Box<dyn Error>> {
    let mut model = shared_sounds()?;
    let before = model.made_of(0).ok_or("no shaker")?;
    for (row, place) in [(0, 0), (2, 1)] {
        let mut edited = (*before).clone();
        edited.sounds.get_mut(place).name = Name::new("Wet")?;
        model.edit_instrument(row, &before, &edited);
    }
    let made = model.made_of(2).ok_or("no shaker")?;
    assert_eq!(made.sounds.names(), ["Wet", "Dry 2", "Dry 3"]);
    Ok(())
}

#[test]
fn an_edit_for_a_removed_sound_cannot_put_its_pedal_on_another_pad() -> Result<(), Box<dyn Error>> {
    let mut model = shared_sounds()?;
    let before = model.made_of(0).ok_or("no shaker")?;
    let mut edited = (*before).clone();
    let pedal = syzygy_engine::Articulation::HatPedal;
    let sound = edited.sounds.get_mut(2);
    sound.articulation = Some(pedal);
    sound.key = pedal.info().key;
    model.remove_sound(2, 2);
    let after_removal = model.clone();
    model.edit_instrument(0, &before, &edited);
    assert_eq!(model, after_removal);
    Ok(())
}

/// A model whose first and third track share the shaker with three sounds,
/// "Dry", "Dry 2" and "Dry 3".
fn shared_sounds() -> Result<Model, Box<dyn Error>> {
    let mut made = shaker()?;
    made.sounds.add_like(0);
    made.sounds.add_like(0);
    // Each sounds different.
    made.sounds.get_mut(1).design = Kit::shipped().start(Instrument::Ride);
    made.sounds.get_mut(2).design = Kit::shipped().start(Instrument::Kick);
    let made = Arc::new(made);
    let mut model = four_tracks();
    for index in [0, 2] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&made));
    }
    Ok(model)
}

/// The sounds that the first and the third track have chosen, by name.
fn chosen(model: &Model) -> Result<[String; 2], Box<dyn Error>> {
    Ok([row(model, 0)?.sound_label(), row(model, 2)?.sound_label()])
}

#[test]
fn a_new_sound_is_for_all_who_share_the_instrument_and_chosen_by_one() -> Result<(), Box<dyn Error>>
{
    let mut model = shared_sounds()?;
    model.set_sound(2, SoundChoice::builtin(1));
    model.add_sound(2);
    assert_eq!(chosen(&model)?, ["Dry", "Dry 4"]);
    let shared = model.made_instruments();
    assert_eq!(shared.len(), 1);
    let sounds = &shared.first().ok_or("none")?.sounds;
    assert_eq!(sounds.count(), 4);
    // It is like the one that the track played, not like the first.
    assert_eq!(sounds.get(3).design, sounds.get(1).design);
    assert_ne!(sounds.get(3).design, sounds.get(0).design);
    // There is nothing to add to on a track of the kit, or on none.
    let before = model.clone();
    model.add_sound(1);
    model.add_sound(9);
    assert!(!model.add_sound_file(1, std::path::Path::new("/clap.wav")));
    assert_eq!(model, before);
    Ok(())
}

#[test]
fn reloading_a_file_reuses_it_and_leaves_a_deliberate_copy_selected() -> Result<(), Box<dyn Error>>
{
    let mut model = shared_sounds()?;
    let path = std::path::Path::new("/sounds/clap.wav");
    assert!(model.add_sound_file(0, path));
    assert!(model.add_sound_file(2, path));
    assert_eq!(chosen(&model)?, ["clap", "clap"]);
    assert_eq!(row(&model, 0)?.voice(), Voice::File(path.to_owned()));
    let made = model.made_instruments();
    assert_eq!(made.first().ok_or("none")?.sounds.count(), 4);
    // With no room, only a file that is there already can be chosen.
    for _ in 4..SoundList::MAX {
        model.add_sound(0);
    }
    assert!(!model.add_sound_file(0, std::path::Path::new("/other.wav")));
    let before = chosen(&model)?;
    assert_ne!(before, ["clap", "clap"]);
    assert!(model.add_sound_file(0, path));
    assert_eq!(chosen(&model)?, before);
    Ok(())
}

#[test]
fn every_track_keeps_its_sound_when_one_is_removed() -> Result<(), Box<dyn Error>> {
    // Removed, then what the first and third track play.
    for (place, expected) in [
        (0, ["Dry 2", "Dry 3"]),
        (1, ["Dry", "Dry 3"]),
        (2, ["Dry", "Dry 2"]),
    ] {
        let mut model = shared_sounds()?;
        model.set_sound(2, SoundChoice::builtin(2));
        model.remove_sound(0, place);
        assert_eq!(chosen(&model)?, expected, "{place}");
    }
    // Also with others behind it.
    let mut model = shared_sounds()?;
    model.add_sound(0);
    model.set_sound(0, SoundChoice::builtin(1));
    model.set_sound(2, SoundChoice::builtin(2));
    model.remove_sound(0, 0);
    assert_eq!(chosen(&model)?, ["Dry 2", "Dry 3"]);
    // The one that played the removed one plays what took its place.
    let mut model = shared_sounds()?;
    model.set_sound(0, SoundChoice::builtin(1));
    model.set_sound(2, SoundChoice::file("/own.wav".into()));
    model.remove_sound(0, 1);
    assert_eq!(chosen(&model)?, ["Dry 3", "own.wav"]);
    // Neither the kit, nor a place with no sound, nor the only one.
    let before = model.clone();
    model.remove_sound(1, 0);
    model.remove_sound(0, 7);
    assert_eq!(model, before);
    model.remove_sound(0, 0);
    let before = model.clone();
    model.remove_sound(0, 0);
    assert_eq!(model, before);
    Ok(())
}

#[test]
fn a_file_of_the_track_becomes_a_sound_of_a_new_instrument() -> Result<(), Box<dyn Error>> {
    let mut model = shared_sounds()?;
    model.set_sound(0, SoundChoice::file("/sounds/clap.wav".into()));
    model.make_instrument(0, &|_| false);
    assert_eq!(chosen(&model)?, ["clap", "Dry"]);
    let made = row(&model, 0)?.instrument.made().ok_or("not made")?;
    assert_eq!(made.sounds.count(), 4);
    // With no room the track goes on playing its file.
    let mut model = shared_sounds()?;
    for _ in 3..SoundList::MAX {
        model.add_sound(2);
    }
    let file = SoundChoice::file("/sounds/clap.wav".into());
    model.set_sound(0, file.clone());
    model.make_instrument(0, &|_| false);
    assert_eq!(row(&model, 0)?.sound, file);
    Ok(())
}

#[test]
fn a_sound_added_to_an_instrument_comes_from_the_same_open_kit() -> Result<(), Box<dyn Error>> {
    let kit = Kit::default();
    let mut model = Model::default();
    let row = model
        .add_made(&kit, Preset::first(Instrument::Kick), &|_| false)
        .ok_or("no room")?;
    let ride = Preset::first(Instrument::Ride);
    model.add_preset(row, &kit, ride);
    let made = model.made_of(row).ok_or("not made")?;
    assert_eq!(made.sounds.get(1).design, ride.sound(&kit).design);
    assert_eq!(
        made.sounds.get(1).articulation,
        Some(syzygy_engine::Articulation::RideBow)
    );
    Ok(())
}

#[test]
fn a_new_instrument_is_made_from_each_start_while_there_is_room() -> Result<(), Box<dyn Error>> {
    for instrument in Instrument::ALL {
        for (variant, expected) in Kit::shipped().sounds(instrument).iter().enumerate() {
            let start = Kit::shipped()
                .presets(instrument)
                .nth(variant)
                .ok_or("missing preset")?;
            let mut model = Model::default();
            let place = model
                .add_made(Kit::shipped(), start, &|_| false)
                .ok_or("no room")?;
            assert_eq!(place, 4);
            let made = model.made_of(place).ok_or("not made")?;
            assert_eq!(made.name.as_str(), format!("My {}", instrument.name()));
            assert_eq!(made.tint, Tint::Sand);
            assert_eq!(made.sounds.iter().collect::<Vec<_>>(), [expected]);
        }
    }
    let mut model = Model::default();
    let taken = |name: &str| name == "My Tom";
    model.add_made(Kit::shipped(), Preset::first(Instrument::Tom), &taken);
    model.add_made(Kit::shipped(), Preset::first(Instrument::Tom), &taken);
    let names: Vec<_> = model.made_instruments();
    let names: Vec<_> = names.iter().map(|made| made.name.as_str()).collect();
    assert_eq!(names, ["My Tom 2", "My Tom 3"]);
    while model.add_row().is_some() {}
    assert_eq!(
        model.add_made(Kit::shipped(), Preset::first(Instrument::Kick), &|_| false),
        None
    );
    Ok(())
}

#[test]
fn a_made_ride_reusing_a_wav_on_the_bell_keeps_its_note_and_stroke() -> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let kit = Kit::shipped();
    let bell = kit
        .preset(syzygy_engine::Articulation::RideBell)
        .ok_or("no bell")?;
    model.add_preset(0, kit, bell);
    let path = std::path::Path::new("wood.wav");
    model.set_sound(
        0,
        SoundChoice {
            variant: 1,
            file: Some(path.to_owned()),
        },
    );
    model.make_instrument(0, &|_| false);
    let first = model.rows.first().ok_or("no row")?;
    let chosen = first.selected_sound();
    assert_eq!(chosen.file.as_deref(), Some(path));
    assert_eq!(
        chosen.articulation,
        Some(syzygy_engine::Articulation::RideBell)
    );
    assert_eq!(chosen.key.number(), 53);
    assert_eq!(chosen.design, bell.sound(kit).design);
    Ok(())
}

#[test]
fn the_preset_name_link_can_change_on_its_own_but_stays_with_its_name() -> Result<(), Box<dyn Error>>
{
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let before = model.made_of(0).ok_or("lost Ride")?;
    let mut personal = before.as_ref().clone();
    personal.sounds.get_mut(0).use_preset_name = false;
    assert_eq!(before.with_changes(&before, &personal), personal);

    let mut renamed = before.as_ref().clone();
    renamed.sounds.get_mut(0).name = Name::new("Another name")?;
    assert_eq!(renamed.with_changes(&before, &personal), renamed);
    Ok(())
}

#[test]
fn renaming_a_sound_keeps_its_personal_name_through_edits_and_reopening()
-> Result<(), Box<dyn Error>> {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let before = model.made_of(0).ok_or("no made instrument")?;
    assert!(before.sounds.get(0).use_preset_name);
    let mut now = before.as_ref().clone();
    let sound = now.sounds.get_mut(0);
    sound.name = Name::new("Mine")?;
    sound.use_preset_name = false;
    model.edit_instrument(0, &before, &now);
    let current = model.made_of(0).ok_or("no made instrument")?;
    assert_eq!(current.sounds.get(0).name.as_str(), "Mine");
    assert!(!current.sounds.get(0).use_preset_name);
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("ride.json");
    crate::storage::save(&file, &model)?;
    let reopened = crate::storage::load(&file)?;
    assert_eq!(reopened.made_of(0), Some(current));
    Ok(())
}

#[test]
fn swing_changes_the_score_only_when_the_effective_timing_changes() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = Model::default();
    let mut cache = OverviewCache::of(&model);
    model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    assert!(cache.refresh(&model.pattern(), &model));
    let score = cache.state().overview().ok_or("no score")?;
    assert_eq!(score.cycle(), Beats::from_integer(42));
    assert_eq!(score.meetings().len(), 52);
    row_mut(&mut model, 3)?.swing = Some(model.swing);
    assert!(!cache.refresh(&model.pattern(), &model));
    row_mut(&mut model, 3)?.swing = Some(Swing::Straight);
    assert!(cache.refresh(&model.pattern(), &model));
    let score = cache.state().overview().ok_or("no score")?;
    assert_eq!(score.cycle(), Beats::from_integer(42));
    assert_eq!(score.meetings().len(), 40);
    Ok(())
}

#[test]
fn swing_uses_each_tracks_clock_and_leaves_explicit_tuplets_even() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = four_tracks();
    model.swing = Swing::Eighth(SwingAmount::TRIPLET);
    model.bpm = tempo(120);
    row_mut(&mut model, 0)?.own_bpm = Some(tempo(60));
    row_mut(&mut model, 1)?.step = StepChoice::Tuplet {
        strokes: 4,
        beats: 1,
    };
    row_mut(&mut model, 2)?.step = StepChoice::Tuplet {
        strokes: 2,
        beats: 1,
    };
    row_mut(&mut model, 3)?.swing = Some(Swing::Sixteenth(SwingAmount::DEFAULT));
    row_mut(&mut model, 3)?.muted = true;
    let times = |pattern: syzygy_engine::Pattern| {
        pattern
            .tracks
            .iter()
            .filter_map(|t| t.step_time(1))
            .collect::<Vec<_>>()
    };
    let together = [Beats::new(2, 3), Beats::new(1, 4), Beats::new(1, 2)];
    assert_eq!(times(model.audible_pattern()), together);
    let mut all = together.to_vec();
    all.push(Beats::new(3, 10));
    assert_eq!(times(model.pattern()), all);
    assert_eq!(
        row(&model, 0)?.effective_step(model.bpm),
        StepDuration::EIGHTH
    );
    Ok(())
}

#[test]
fn equivalent_tuplets_keep_the_same_overview_and_arrangement() -> Result<(), Box<dyn Error>> {
    use crate::arrangement::Snapshot;
    let mut model = four_tracks();
    for (grid, strokes) in [
        (StepChoice::Eighth, 2),
        (StepChoice::Sixteenth, 4),
        (StepChoice::EighthTriplet, 3),
    ] {
        row_mut(&mut model, 0)?.step = grid;
        let mut cache = OverviewCache::of(&model);
        let before = Snapshot::of(&model);
        row_mut(&mut model, 0)?.step = StepChoice::Tuplet { strokes, beats: 1 };
        assert!(!cache.refresh(&model.pattern(), &model));
        assert_eq!(
            Snapshot::of(&model).playback().tracks,
            before.playback().tracks
        );
    }
    Ok(())
}
