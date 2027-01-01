//! Tests of the overview.

use std::error::Error;
use std::sync::Arc;

use syzygy_engine::{Beats, Instrument, Overview};
use syzygy_export::Sheet;

use super::test_support::tempo;
use super::{Model, OverviewCache, OverviewState, overview_sheet};
use crate::fixtures::{four_tracks, row_mut, shaker, sixteenths};
use crate::instrument::{MadeInstrument, Name};
use crate::volume::Volume;

#[test]
fn the_default_pattern_has_an_overview_with_a_summary() {
    let state = OverviewState::of(&Model::default());
    assert_eq!(
        state.overview().map(Overview::cycle),
        Some(Beats::from_integer(42))
    );
    // It is shown, so there is no reason why it would not be.
    assert_eq!(state.reason(), None);
    assert_eq!(
        state.summary(),
        "Overview: 42 beats, 4 tracks, limbs meet 52 times"
    );
    assert!(state.overview().is_some_and(|o| o.conflicts().is_empty()));
}

#[test]
fn an_open_stick_hat_needs_a_third_hand_only_at_the_nine_triples() -> Result<(), Box<dyn Error>> {
    let mut model = Model::default();
    model.set_sound(1, super::SoundChoice::builtin(2));
    let state = OverviewState::of(&model);
    let score = state.overview().ok_or("no score")?;
    assert_eq!(score.limb_meetings(), 52);
    let when: Vec<_> = score.conflicts().iter().map(|issue| issue.time).collect();
    assert_eq!(
        when,
        [1, 7, 11, 15, 21, 25, 29, 35, 39].map(Beats::from_integer)
    );
    assert!(score.conflicts().iter().all(|c| c.lanes == [0, 1, 2]));
    assert_eq!(
        super::conflict_text(score.conflicts().first().ok_or("no triple")?),
        "Beat 2 · Tracks 1, 2, 3 need more than two hands"
    );
    assert!(state.summary().contains("9 limb conflicts"));
    Ok(())
}

#[test]
fn conflicts_name_the_two_playing_areas_even_when_both_tracks_are_toms()
-> Result<(), Box<dyn Error>> {
    use crate::instrument::kit::Kit;
    use crate::model::SoundChoice;
    use syzygy_engine::{Articulation, Limb};
    let mut model = sixteenths(&[(Instrument::Tom, "x"), (Instrument::Tom, "g")]);
    for (row, area) in model
        .rows
        .iter_mut()
        .zip([Articulation::TomHighCentre, Articulation::TomLowEdge])
    {
        let preset = Kit::shipped().preset(area).ok_or("no tom")?;
        row.sound = SoundChoice::builtin(preset.variant());
        row.limb = Some(Limb::RightHand);
    }
    let mut cache = OverviewCache::of(&model);
    let advice = cache.conflict_at(0).ok_or("no conflict")?;
    assert_eq!(
        advice.steps,
        "Track 1 step 1 (Tom · High · Centre)   /   Track 2 step 1 (Tom · Low · Edge)"
    );
    Ok(())
}

#[test]
fn a_fixed_hand_changes_the_score_without_changing_the_played_pattern() -> Result<(), Box<dyn Error>>
{
    use syzygy_engine::Limb::{LeftHand, RightHand};
    let mut model = sixteenths(&[(Instrument::Ride, ".x"), (Instrument::HiHat, ".g")]);
    let pattern = model.pattern();
    let mut cache = OverviewCache::of(&model);
    let initial = cache.state().summary();
    assert!(initial.contains("limbs meet once"));
    for row in &mut model.rows {
        row.limb = Some(RightHand);
    }
    let state = OverviewState::of(&model);
    assert_eq!(model.pattern(), pattern);
    assert!(cache.refresh(&pattern, &model));
    assert!(!cache.refresh(&pattern, &model));
    assert_eq!(cache.state(), &state);
    let score = state.overview().ok_or("no score")?;
    assert_eq!(
        super::conflict_text(score.conflicts().first().ok_or("no conflict")?),
        "Beat 1¼ · Tracks 1, 2 need the same right hand"
    );
    assert!(state.summary().contains("limbs never meet"));
    assert!(state.summary().ends_with("1 limb conflict"));
    assert_eq!(cache.limb_notice(), Some("1 limb conflict"));
    let advice = cache.conflict_at(0).ok_or("no conflict")?;
    assert_eq!(
        advice.reason,
        "Beat 1¼ · Tracks 1, 2 need the same right hand"
    );
    assert_eq!(
        advice.steps,
        "Track 1 step 2 (Ride · Bow)   /   Track 2 step 2 (Hi-hat · Bow · Closed)",
    );
    assert_eq!(advice.suggestion, "Choose Either hand on track 1.");
    assert_eq!(cache.conflict_at(1), None);
    row_mut(&mut model, 1)?.limb = Some(LeftHand);
    assert!(cache.refresh(&pattern, &model));
    assert_eq!(cache.state().summary(), initial);
    assert_eq!(cache.conflict_at(0), None);
    assert_eq!(cache.limb_notice(), None);
    Ok(())
}

#[test]
fn the_summary_counts_meetings_and_tracks_in_the_singular() {
    // One track that never meets another: a quarter of a beat.
    let mut model = sixteenths(&[(Instrument::Kick, "X")]);
    assert_eq!(
        OverviewState::of(&model).summary(),
        "Overview: ¼ beat, 1 track, limbs never meet"
    );
    model.add_row();
    model.set_notation(0, "X..");
    model.set_notation(1, "X...");
    // 3 and 4 steps meet at the start, and again only when they realign.
    assert_eq!(
        OverviewState::of(&model).summary(),
        "Overview: 3 beats, 2 tracks, limbs meet once"
    );
}

#[test]
fn a_track_with_its_own_tempo_hides_the_overview_and_says_why() {
    let mut model = four_tracks();
    model.set_own_bpm(1, Some(tempo(133)));
    let state = OverviewState::of(&model);
    assert_eq!(state, OverviewState::OwnTempo);
    assert_eq!(state.overview(), None);
    assert!(
        state
            .summary()
            .starts_with("Overview hidden: a track has its own tempo")
    );
}

#[test]
fn a_pattern_that_takes_too_many_steps_hides_the_overview_and_says_why() {
    let mut model = four_tracks();
    for (row, length) in [32, 31, 29, 27].into_iter().enumerate() {
        model.set_length(row, length);
    }
    let state = OverviewState::of(&model);
    assert_eq!(state, OverviewState::TooLong);
    assert!(
        state
            .summary()
            .starts_with("Overview hidden: the pattern takes too many steps or beats")
    );
}

#[test]
fn no_tracks_give_an_empty_overview() {
    let model = sixteenths(&[]);
    let state = OverviewState::of(&model);
    assert_eq!(state, OverviewState::Empty);
    assert_eq!(state.summary(), "Overview: add a track to see it");
    // The panel does not show the reason; an export that is refused does.
    assert_eq!(state.reason(), Some("there are no tracks"));
}

#[test]
fn the_overview_is_built_again_only_when_the_pattern_changes() {
    let mut model = four_tracks();
    let mut cache = OverviewCache::of(&model);
    let first = cache.state().clone();
    assert_eq!(first, OverviewState::of(&model));
    // The same pattern: nothing is built.
    assert!(!cache.refresh(&model.pattern(), &model));
    // Something that is not in the pattern, like the master volume, changes nothing.
    model.master.volume = Volume::clamped(50);
    assert!(!cache.refresh(&model.pattern(), &model));
    model.set_notation(0, "X.x.");
    assert!(cache.refresh(&model.pattern(), &model));
    assert_ne!(*cache.state(), first);
    assert_eq!(*cache.state(), OverviewState::of(&model));
    // The same pattern, but a track now has an own tempo: that is what hides it.
    model.set_own_bpm(1, Some(model.bpm));
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(*cache.state(), OverviewState::OwnTempo);
}

#[test]
fn midi_edits_keep_the_sheet_and_update_every_shared_lane() -> Result<(), Box<dyn Error>> {
    use crate::exports::MidiFile;
    use syzygy_engine::PercussionKey;
    let original = crate::fixtures::shared_ride(2)?;
    let mut model = original.clone();
    let mut cache = OverviewCache::of(&original);
    assert_eq!(cache.sheet(900.0).map(Sheet::width), Some(900.0));
    let mut initial = Vec::new();
    MidiFile::of(&original)?.write(&mut initial)?;
    for note in [46, 47, 51] {
        let before = model.made_of(0).ok_or("no ride")?;
        let mut after = (*before).clone();
        after.sounds.get_mut(0).key = PercussionKey::new(note).ok_or("bad note")?;
        model.edit_instrument(0, &before, &after);
        let mut bytes = Vec::new();
        MidiFile::of(&model)?.write(&mut bytes)?;
        assert_eq!(bytes == initial, note == 51);
        assert_eq!(model == original, note == 51);
        let pattern = model.pattern();
        assert!(!cache.refresh(&pattern, &model));
        assert_eq!(cache.state(), &OverviewState::of(&model));
        // A newly laid out sheet would use 900.5 instead.
        assert_eq!(cache.sheet(900.5).map(Sheet::width), Some(900.0));
    }
    Ok(())
}

#[test]
fn a_midi_edit_keeps_the_sheet_hidden_until_clocks_rejoin() -> Result<(), Box<dyn Error>> {
    let mut model = crate::fixtures::shared_ride(2)?;
    model.set_own_bpm(1, Some(tempo(133)));
    let mut cache = OverviewCache::of(&model);
    let before = model.made_of(0).ok_or("no ride")?;
    let mut after = (*before).clone();
    after.sounds.get_mut(0).key = Instrument::Kick.key();
    model.edit_instrument(0, &before, &after);
    assert!(!cache.refresh(&model.pattern(), &model));
    assert_eq!(*cache.state(), OverviewState::OwnTempo);
    assert!(cache.sheet(900.0).is_none());
    model.set_own_bpm(1, None);
    assert!(cache.refresh(&model.pattern(), &model));
    assert!(cache.sheet(900.0).is_some());
    assert_eq!(cache.state(), &OverviewState::of(&model));
    Ok(())
}

#[test]
fn the_sheet_is_laid_out_again_only_when_the_width_changes() {
    let mut model = four_tracks();
    let mut cache = OverviewCache::of(&model);
    let first = cache.sheet(900.0).map(std::ptr::from_ref);
    assert!(first.is_some());
    // Less than a unit of difference is the same width.
    assert_eq!(cache.sheet(900.5).map(std::ptr::from_ref), first);
    assert_eq!(cache.sheet(900.5).map(Sheet::width), Some(900.0));
    // A new width is laid out again, with room for what it holds.
    assert_eq!(cache.sheet(500.0).map(Sheet::width), Some(500.0));
    // Nothing is laid out when the overview is not shown.
    model.set_own_bpm(0, Some(tempo(133)));
    let mut hidden = OverviewCache::of(&model);
    assert!(hidden.sheet(900.0).is_none());
}

#[test]
fn lanes_are_named_by_track_number_and_instrument() -> Result<(), Box<dyn Error>> {
    let state = OverviewState::of(&four_tracks());
    let overview = state.overview().ok_or("the test pattern has an overview")?;
    let sheet = overview_sheet(overview, 1000.0, 0.0);
    let labels: Vec<String> = sheet
        .shapes()
        .iter()
        .filter_map(|shape| match &shape.role {
            syzygy_export::Role::LaneLabel { text, .. } => Some(text.clone()),
            _ => None,
        })
        .take(4)
        .collect();
    assert_eq!(
        labels,
        [
            "1 Ride · Bow",
            "2 Hi-hat · Bow · Closed",
            "3 Snare · Centre",
            "4 Kick · RF"
        ]
    );
    Ok(())
}

#[test]
fn wide_instrument_names_leave_the_limb_clear_of_the_first_note() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Limb;
    let mut model = sixteenths(&[(Instrument::Cowbell, "X")]);
    // At 11 points in DejaVu Sans. Leave a gap before the first beat too.
    for (name, width) in [
        ("WOODEN COWBELL", 146.22),
        ("ÇÖMLEK DAVUL", 123.34),
        ("WWWWWWWWWWWWWW", 189.16),
        ("ЖЖЖЖЖЖЖЖЖЖЖЖЖЖ", 202.72),
    ] {
        let row = row_mut(&mut model, 0)?;
        row.set_instrument(Arc::new(MadeInstrument {
            name: Name::new(name)?,
            ..shaker()?
        }));
        row.limb = Some(Limb::RightHand);
        let state = OverviewState::of(&model);
        let sheet = overview_sheet(state.overview().ok_or("no score")?, 800.0, 0.0);
        let (label, room) = sheet
            .line_shapes(0)
            .iter()
            .find_map(|shape| {
                if let syzygy_export::Role::LaneLabel { text, .. } = &shape.role {
                    Some((text, shape.rect.width))
                } else {
                    None
                }
            })
            .ok_or("no label")?;
        assert_eq!(label, &format!("1 {name} · RH"));
        assert!(room >= width + 4.0, "{label} gets {room}");
    }
    Ok(())
}

#[test]
fn a_long_name_gets_more_room_in_the_overview() -> Result<(), Box<dyn Error>> {
    let mut model = sixteenths(&[(Instrument::Kick, "X")]);
    let grid_left = |model: &Model| {
        let overview = Overview::new(&model.pattern())?;
        let sheet = overview_sheet(&overview, 800.0, 0.0);
        let line = sheet.line_shapes(0).iter().find_map(|shape| {
            matches!(shape.role, syzygy_export::Role::BeatLine).then_some(shape.rect.x)
        });
        Ok::<f32, Box<dyn Error>>(line.ok_or("no beat line")?)
    };
    let before = grid_left(&model)?;
    let long = MadeInstrument {
        name: Name::new("Fourteen chars")?,
        ..shaker()?
    };
    row_mut(&mut model, 0)?.set_instrument(Arc::new(long));
    assert!(grid_left(&model)? > before);
    Ok(())
}

#[test]
fn the_other_hand_and_foot_may_already_be_busy() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Instrument::{Cowbell, HiHat, Kick, Ride, Snare};
    use syzygy_engine::Limb::{LeftHand, RightHand};
    let mut hands = sixteenths(&[(Ride, "X"), (Snare, "g"), (Cowbell, "x")]);
    for (row, limb) in hands.rows.iter_mut().zip([RightHand, RightHand, LeftHand]) {
        row.limb = Some(limb);
    }
    let mut feet = sixteenths(&[(Kick, "X"), (Kick, "g"), (HiHat, "x")]);
    let pedal = crate::instrument::kit::Kit::shipped()
        .preset(syzygy_engine::Articulation::HatPedal)
        .ok_or("no pedal")?;
    feet.set_sound(2, super::SoundChoice::builtin(pedal.variant()));
    for model in [hands, feet] {
        let mut cache = OverviewCache::of(&model);
        let advice = cache.conflict_at(0).ok_or("no double booking")?;
        assert_eq!(
            advice.suggestion, "Move a hit to another step.",
            "{}",
            advice.reason
        );
    }
    Ok(())
}

#[test]
fn the_other_foot_must_be_free_each_time_that_track_plays() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Instrument::Kick;
    use syzygy_engine::Limb::LeftFoot;
    let mut model = sixteenths(&[(Kick, "Xg"), (Kick, "x."), (Kick, ".x")]);
    row_mut(&mut model, 2)?.limb = Some(LeftFoot);
    let mut cache = OverviewCache::of(&model);
    let advice = cache.conflict_at(0).ok_or("no conflict")?;
    assert_eq!(advice.suggestion, "Choose Left foot on track 2.");
    model.set_notation(1, "xx");
    assert!(cache.refresh(&model.pattern(), &model));
    let advice = cache.conflict_at(0).ok_or("no conflict")?;
    assert_eq!(advice.suggestion, "Move a hit to another step.");
    Ok(())
}

#[test]
fn a_double_booked_hand_can_release_the_hat_to_the_pedal() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Instrument::{HiHat, Ride, Snare};
    use syzygy_engine::Limb::{LeftHand, RightHand};
    let mut model = sixteenths(&[(Ride, "X"), (HiHat, "x"), (Snare, "g")]);
    for (row, limb) in model.rows.iter_mut().zip([RightHand, RightHand, LeftHand]) {
        row.limb = Some(limb);
    }
    let mut cache = OverviewCache::of(&model);
    let advice = cache.conflict_at(0).ok_or("no double booking")?;
    assert_eq!(
        advice.suggestion,
        "Choose the sound Pedal · Chick on track 2."
    );
    // Keep the stick sound when either hand would do.
    model.set_notation(2, ".");
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(
        cache.conflict_at(0).ok_or("no conflict")?.suggestion,
        "Choose Either hand on track 1."
    );
    Ok(())
}

#[test]
fn a_pad_with_no_set_technique_can_use_a_free_foot_or_hand() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Instrument::{Kick, Ride, Snare};
    use syzygy_engine::Limb::{LeftFoot, RightFoot};
    let mut model = sixteenths(&[(Ride, "X"), (Ride, "X"), (Snare, "g"), (Kick, "x")]);
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    let mut cache = OverviewCache::of(&model);
    assert_eq!(
        cache.conflict_at(0).ok_or("no triple")?.suggestion,
        "Choose Left foot on track 2."
    );
    row_mut(&mut model, 1)?.limb = Some(LeftFoot);
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(cache.limb_notice(), None);

    row_mut(&mut model, 1)?.limb = Some(RightFoot);
    model.set_notation(2, ".");
    model.add_row();
    model.set_notation(4, "x");
    row_mut(&mut model, 4)?.set_instrument(Kick);
    row_mut(&mut model, 4)?.limb = Some(LeftFoot);
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(
        cache.conflict_at(0).ok_or("no double booking")?.suggestion,
        "Choose Either hand on track 2."
    );
    Ok(())
}

#[test]
fn a_second_foot_cannot_close_and_release_the_same_hat() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Articulation::{HatPedal, HatSplash};
    use syzygy_engine::Instrument::HiHat;
    let kit = crate::instrument::kit::Kit::shipped();
    for strokes in [[HatPedal, HatSplash], [HatSplash, HatPedal]] {
        let mut model = sixteenths(&[(HiHat, "X"), (HiHat, "x")]);
        for (i, stroke) in strokes.into_iter().enumerate() {
            let sound = kit.preset(stroke).ok_or("missing pedal")?;
            model.set_sound(i, super::SoundChoice::builtin(sound.variant()));
        }
        let mut cache = OverviewCache::of(&model);
        assert_eq!(
            cache.conflict_at(0).ok_or("no clash")?.suggestion,
            "Move a hit to another step."
        );
    }
    Ok(())
}

#[test]
fn a_suggested_pedal_must_agree_with_the_other_foot_throughout_the_cycle()
-> Result<(), Box<dyn Error>> {
    use crate::instrument::SoundList;
    use syzygy_engine::Articulation::{HatBowClosed, HatPedal, HatSplash};
    use syzygy_engine::Instrument::{HiHat, Ride, Snare};
    use syzygy_engine::Limb::{LeftHand, RightFoot, RightHand};
    let kit = crate::instrument::kit::Kit::shipped();
    let splash = kit.preset(HatSplash).ok_or("no splash")?;
    let mut model = sixteenths(&[(Ride, "X."), (HiHat, "XX"), (Snare, "X."), (HiHat, ".X")]);
    model.set_sound(3, super::SoundChoice::builtin(splash.variant()));
    for (row, limb) in model
        .rows
        .iter_mut()
        .zip([RightHand, RightHand, LeftHand, RightFoot])
    {
        row.limb = Some(limb);
    }
    // A chick would silence the splash at the second meeting.
    let mut cache = OverviewCache::of(&model);
    assert_eq!(
        cache.conflict_at(0).ok_or("no hand conflict")?.suggestion,
        "Choose the sound Foot splash on track 2."
    );
    // A made instrument might have no such choice. Only the pedal
    // technique changes between these two menus, not its name or foot.
    let mut made = shaker()?;
    let mut stick = made.sounds.get(0).clone();
    stick.set_articulation(Some(HatBowClosed));
    let mut pedal = stick.clone();
    pedal.name = Name::new("Pedal")?;
    for (stroke, expected) in [
        (HatPedal, "Move a hit to another step."),
        (HatSplash, "Choose the sound Pedal on track 2."),
    ] {
        pedal.set_articulation(Some(stroke));
        made.sounds = SoundList::new(vec![stick.clone(), pedal.clone()])?;
        row_mut(&mut model, 1)?.set_instrument(Arc::new(made.clone()));
        assert!(cache.refresh(&model.pattern(), &model));
        assert_eq!(
            cache.conflict_at(0).ok_or("no hand conflict")?.suggestion,
            expected
        );
    }
    Ok(())
}

#[test]
fn changing_feet_cannot_hide_a_later_clash_of_hat_pedals() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::Articulation::{HatPedal, HatSplash};
    use syzygy_engine::Instrument::{HiHat, Kick};
    use syzygy_engine::Limb::LeftFoot;
    let mut model = sixteenths(&[(HiHat, "XX"), (Kick, "X."), (HiHat, ".X")]);
    for (lane, stroke) in [(0, HatPedal), (2, HatSplash)] {
        let sound = crate::instrument::kit::Kit::shipped()
            .preset(stroke)
            .ok_or("no pedal")?;
        model.set_sound(lane, super::SoundChoice::builtin(sound.variant()));
    }
    row_mut(&mut model, 1)?.limb = Some(LeftFoot);
    let mut cache = OverviewCache::of(&model);
    assert_eq!(
        cache.conflict_at(0).ok_or("no kick conflict")?.suggestion,
        "Choose Right foot on track 2."
    );
    assert_eq!(
        cache.conflict_at(1).ok_or("no hat conflict")?.suggestion,
        "Move a hit to another step."
    );
    Ok(())
}

#[test]
fn a_pedal_must_be_available_on_the_track_and_free_throughout_the_cycle()
-> Result<(), Box<dyn Error>> {
    use syzygy_engine::Instrument::{HiHat, Kick, Ride, Snare};
    use syzygy_engine::Limb::{LeftFoot, RightFoot};
    let mut model = sixteenths(&[(Ride, "X."), (HiHat, "gx"), (Snare, "X."), (Kick, ".x")]);
    let mut cache = OverviewCache::of(&model);
    for (foot, expected) in [
        (RightFoot, "Choose the sound Pedal · Chick on track 2."),
        (LeftFoot, "Move a hit to another step."),
    ] {
        row_mut(&mut model, 3)?.limb = Some(foot);
        assert!(cache.refresh(&model.pattern(), &model));
        assert_eq!(
            cache.conflict_at(0).ok_or("no triple")?.suggestion,
            expected
        );
    }
    // A stick hi-hat can also be the only sound on a made instrument.
    row_mut(&mut model, 3)?.limb = None;
    model.make_instrument(1, &|_| false);
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(
        cache.conflict_at(0).ok_or("no triple")?.suggestion,
        "Move a hit to another step."
    );
    Ok(())
}

// Play the advice back through the editor, then build a fresh score. A shared
// limb that still has two bookings after losing a third is still in trouble.
#[test]
fn every_small_chord_gets_a_safe_choice_or_needs_a_move() -> Result<(), Box<dyn Error>> {
    use super::SoundChoice;
    use syzygy_engine::Instrument::{HiHat, Kick, Ride};
    use syzygy_engine::Limb::{LeftFoot, LeftHand, RightFoot, RightHand};

    let pedal = crate::instrument::kit::Kit::shipped()
        .preset(syzygy_engine::Articulation::HatPedal)
        .ok_or("no pedal")?
        .variant();
    // Every assignment, with and without a pedal sound on the stick track.
    // A rest also covers chords of fewer than four strokes.
    let mut choices = vec![(Kick, ".", 0, None)];
    for instrument in [Ride, HiHat] {
        for pin in [None, Some(RightHand), Some(LeftHand)] {
            choices.push((instrument, "x", 0, pin));
        }
    }
    for (instrument, variant) in [(Kick, 0), (HiHat, pedal)] {
        for pin in [None, Some(RightFoot), Some(LeftFoot)] {
            choices.push((instrument, "X", variant, pin));
        }
    }
    for mut n in 0..choices.len().pow(4) {
        let mut chord = Vec::new();
        for _ in 0..4 {
            chord.push(*choices.get(n % choices.len()).ok_or("missing choice")?);
            n /= choices.len();
        }
        let mut model = sixteenths(
            &chord
                .iter()
                .map(|&(i, cell, _, _)| (i, cell))
                .collect::<Vec<_>>(),
        );
        for (row, &(_, _, variant, pin)) in model.rows.iter_mut().zip(&chord) {
            row.set_sound(SoundChoice::builtin(variant));
            row.limb = pin;
        }
        let mut cache = OverviewCache::of(&model);
        let state = OverviewState::of(&model);
        let before = state.overview().ok_or("no score")?.conflicts();
        for (index, problem) in before.iter().enumerate() {
            let clears = |changed: &Model| {
                OverviewState::of(changed).overview().is_some_and(|score| {
                    score.conflicts().iter().all(|c| {
                        before.contains(c) && (c.time, c.kind) != (problem.time, problem.kind)
                    })
                })
            };
            let mut expected = "Move a hit to another step.".to_owned();
            // Try the limb menu before changing any sounds.
            'actions: for change_sound in [false, true] {
                for &lane in &problem.lanes {
                    let mut changed = model.clone();
                    let row = row_mut(&mut changed, lane)?;
                    let action = if change_sound {
                        if row.instrument != HiHat || !row.can_use(RightHand) {
                            continue;
                        }
                        row.set_sound(SoundChoice::builtin(pedal));
                        "the sound Pedal · Chick"
                    } else if row.can_use(RightHand) {
                        row.limb = None;
                        "Either hand"
                    } else {
                        let current = row.limb.unwrap_or(if row.instrument == Kick {
                            RightFoot
                        } else {
                            LeftFoot
                        });
                        let other = if current == RightFoot {
                            LeftFoot
                        } else {
                            RightFoot
                        };
                        row.limb = Some(other);
                        other.name()
                    };
                    if clears(&changed) {
                        expected = format!("Choose {action} on track {}.", lane + 1);
                        break 'actions;
                    }
                }
            }
            let advice = cache.conflict_at(index).ok_or("missing advice")?;
            assert_eq!(advice.suggestion, expected, "{chord:?}, {problem:?}");
        }
    }
    Ok(())
}

#[test]
fn the_advice_follows_edits_to_an_unselected_pedal_sound() -> Result<(), Box<dyn Error>> {
    use crate::instrument::SoundList;
    use syzygy_engine::Articulation::{HatPedal, Kick as Beater};
    use syzygy_engine::Instrument::{Kick, Ride, Snare};
    let mut model = sixteenths(&[(Ride, "X"), (Ride, "X"), (Snare, "X"), (Kick, "X")]);
    let mut instrument = shaker()?;
    let mut stick = instrument.sounds.get(0).clone();
    stick.set_articulation(Some(syzygy_engine::Articulation::RideBow));
    let mut blocked = stick.clone();
    blocked.name = Name::new("Thump")?;
    blocked.set_articulation(Some(Beater));
    let mut pedal = stick.clone();
    let mut cache = OverviewCache::of(&model);
    for (name, stroke, expected) in [
        ("Chick", HatPedal, "Choose the sound Chick on track 1."),
        ("Short", HatPedal, "Choose the sound Short on track 1."),
        ("Short", Beater, "Move a hit to another step."),
    ] {
        pedal.name = Name::new(name)?;
        pedal.set_articulation(Some(stroke));
        instrument.sounds = SoundList::new(vec![stick.clone(), blocked.clone(), pedal.clone()])?;
        row_mut(&mut model, 0)?.set_instrument(Arc::new(instrument.clone()));
        let pattern = model.pattern();
        assert!(!cache.same_limbs(&model));
        assert!(cache.refresh(&pattern, &model));
        assert_eq!(
            cache.conflict_at(0).ok_or("no triple")?.suggestion,
            expected
        );
        // An independent copy with the same menu keeps the advice.
        row_mut(&mut model, 0)?.set_instrument(Arc::new(instrument.clone()));
        assert!(cache.same_limbs(&model));
        assert!(!cache.refresh(&pattern, &model));
    }
    Ok(())
}

#[test]
fn the_line_waits_for_a_swung_row_to_acquire_its_clock() -> Result<(), Box<dyn Error>> {
    use super::{Position, TrackTiming};
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, "X...")]);
    let mut at = Position::steady(0.30);
    at.master = Some(model.bpm);
    assert_eq!(OverviewCache::of(&model).playhead(&at), Some(0.30));
    model.swing = Swing::Sixteenth(SwingAmount::new(75).ok_or("swing")?);
    let row = model.rows.first().ok_or("track")?;
    let sheet = OverviewCache::of(&model);
    assert_eq!(at.playhead_step(0, row), 1);
    assert_eq!(sheet.playhead(&at), None);
    *at.timing.first_mut().ok_or("clock")? = Some(TrackTiming {
        cell_len: row.cell.len(),
        step: row.timing(model.swing),
        tempo: model.bpm,
    });
    assert_eq!(at.playhead_step(0, row), 0);
    assert_eq!(sheet.playhead(&at), Some(0.30));
    at.shifted = true;
    assert_eq!(sheet.playhead(&at), None);
    at.shifted = false;
    model.set_length(0, 5);
    assert_eq!(OverviewCache::of(&model).playhead(&at), None);
    Ok(())
}

#[test]
fn the_line_uses_the_row_boundary_when_a_repeat_rounds_to_this_sample() -> Result<(), Box<dyn Error>>
{
    use super::{Position, TrackTiming};
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, "X."), (Instrument::Snare, "X..")]);
    row_mut(&mut model, 1)?.step = super::StepChoice::Quarter;
    model.bpm = tempo(112);
    model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    let sheet = OverviewCache::of(&model);
    // 0.5 beats rounds down to frame 12,857. The quarter-note
    // master is just short of that boundary.
    let master = 12_857.0 * 112.0 / (60.0 * 48_000.0);
    let mut at = Position::steady(master);
    at.master = Some(model.bpm);
    for (row, slot) in model.rows.iter().zip(&mut at.timing) {
        *slot = Some(TrackTiming {
            cell_len: row.cell.len(),
            step: row.timing(model.swing),
            tempo: model.bpm,
        });
    }
    *at.tracks.first_mut().ok_or("track")? = 0.5;
    assert_eq!(sheet.playhead(&at), Some(0.5));
    // A row a whole cell ahead must not shift the rest of the sheet.
    *at.tracks.first_mut().ok_or("track")? = master + 0.5;
    assert_eq!(sheet.playhead(&at), Some(master));
    Ok(())
}

#[test]
fn pedal_advice_preserves_a_later_stick_stroke() -> Result<(), Box<dyn Error>> {
    use crate::instrument::kit::Kit;
    use crate::model::SoundChoice;
    use syzygy_engine::Articulation::{HatBowOpen, HatEdgeClosed, HatEdgeOpen};
    use syzygy_engine::Instrument::{HiHat, Ride, Snare};
    use syzygy_engine::Limb::{LeftHand, RightHand};
    let kit = Kit::shipped();
    let mut model = sixteenths(&[(Ride, "X."), (HiHat, "XX"), (Snare, "X."), (HiHat, ".X")]);
    for (i, stroke) in [(1, HatBowOpen), (3, HatEdgeOpen)] {
        model.set_sound(
            i,
            SoundChoice::builtin(kit.preset(stroke).ok_or("hat")?.variant()),
        );
    }
    for (row, limb) in model
        .rows
        .iter_mut()
        .zip([RightHand, RightHand, LeftHand, LeftHand])
    {
        row.limb = Some(limb);
    }
    let mut cache = OverviewCache::of(&model);
    assert_eq!(
        cache.conflict_at(0).ok_or("no hand conflict")?.suggestion,
        "Move a hit to another step."
    );
    // A chick agrees with a closed stroke on that same second step.
    model.set_sound(
        3,
        SoundChoice::builtin(kit.preset(HatEdgeClosed).ok_or("closed hat")?.variant()),
    );
    assert!(cache.refresh(&model.pattern(), &model));
    assert_eq!(
        cache.conflict_at(0).ok_or("no hand conflict")?.suggestion,
        "Choose the sound Pedal · Chick on track 2."
    );
    Ok(())
}
