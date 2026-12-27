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
    assert_eq!(
        advice.suggestion,
        "Choose Either hand on one track or move a hit."
    );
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
