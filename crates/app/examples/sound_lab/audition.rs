//! Audition one sound on its own or in the starter groove. The track IDs
//! and sound library live as long as the lab, so the band rings on while
//! the player changes one sound.

use super::{ALONE, kit_instrument};
use syzygy::background::Reply;
use syzygy::preparation::Preparation;
use syzygy_audio::{Arrangement, Design};
use syzygy_document::arrangement::{Snapshot, Tracks, arrange};
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_document::instrument::{MadeSound, TrackInstrument};
use syzygy_document::model::{Model, StepChoice, TrackRow};
use syzygy_document::sound_library::{Prepared, SoundLibrary, Synthesis};
use syzygy_engine::{Assignment, CellError, Instrument, Tempo};

/// Both sides play the same part with the same backing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Comparison {
    Own(Instrument),
    Kit(Preset),
}

impl Comparison {
    pub(super) const fn instrument(self) -> Instrument {
        match self {
            Self::Own(instrument) => instrument,
            Self::Kit(preset) => preset.instrument,
        }
    }

    pub(super) fn heard<'a>(self, kit: &'a Kit, own: &'a MadeSound) -> &'a MadeSound {
        match self {
            Self::Own(_) => own,
            Self::Kit(preset) => preset.sound(kit),
        }
    }
}

/// Only the current comparison has a place to play. The worker sees
/// just the missing designs, never a track number or a draft.
pub(super) struct Plan {
    pattern: Snapshot,
    place: usize,
}

pub(super) struct Mix {
    pub(super) arrangement: Arrangement,
    pub(super) place: usize,
    pub(super) tracks: Tracks,
}

pub(super) struct Audition {
    preparation: Preparation,
    starter: Model,
    alone: TrackRow,
    fill: TrackRow,
    sounds: SoundLibrary,
    /// Two sides of an A/B comparison, even on a change of backing.
    recent: [Option<Design>; 2],
}

impl Audition {
    pub(super) fn new() -> Result<Self, CellError> {
        Ok(Self {
            preparation: Preparation::default(),
            starter: Model::default(),
            alone: TrackRow::from_cell(Instrument::Ride, ALONE.parse()?, StepChoice::Sixteenth),
            // Leave a hand free for the snare on the second and fourth beats.
            fill: TrackRow::from_cell(
                Instrument::Tom,
                "X.x...g.X.xg..g.".parse()?,
                StepChoice::Sixteenth,
            ),
            sounds: SoundLibrary::new(),
            recent: [None; 2],
        })
    }

    pub(super) const fn bpm(&self) -> Tempo {
        self.starter.bpm
    }

    /// Leave room for either side of the comparison. A second copy of the
    /// player's own drum can mask it or close an open hi-hat.
    fn backing(&self, kit: &Kit, rival: Instrument, own: &MadeSound) -> (Model, usize) {
        let hand =
            |sound: &MadeSound| Assignment::automatic(sound.articulation) == Assignment::EitherHand;
        let mut band = self.starter.clone();
        if let Some(stroke) = own.articulation {
            band.rows.retain(|row| {
                row.instrument == rival || row.instrument != stroke.info().instrument
            });
        }
        // A stick can take a pedal part, including a comparison between
        // two different hi-hat techniques. Keep the snare if both hands are busy.
        let hands = band
            .rows
            .iter()
            .filter(|row| hand(row.selected_sound()))
            .count();
        let pedal = band
            .rows
            .iter()
            .any(|row| row.instrument == rival && !hand(row.selected_sound()));
        if pedal && hands >= 2 && (hand(own) || kit.sounds(rival).iter().any(hand)) {
            band.rows.retain(|r| r.instrument != Instrument::Ride);
        }
        let place = band
            .rows
            .iter()
            .position(|row| row.instrument == rival)
            .unwrap_or_else(|| {
                band.rows.push(self.fill.clone());
                band.rows.len() - 1
            });
        (band, place)
    }

    /// The audio, technique and note come from one slot.
    pub(super) fn plan(
        &mut self,
        kit: &Kit,
        comparison: Comparison,
        own: &MadeSound,
        in_groove: bool,
        accepted: Option<&Tracks>,
    ) -> Plan {
        let rival = comparison.instrument();
        let selected = comparison.heard(kit, own);
        let (mut model, place) = if in_groove {
            self.backing(kit, rival, own)
        } else {
            (
                Model {
                    rows: vec![self.alone.clone()],
                    ..self.starter
                },
                0,
            )
        };
        for (index, row) in model.rows.iter_mut().enumerate() {
            let (family, sound) = if index == place {
                (rival, selected)
            } else if let TrackInstrument::Kit(other) = row.instrument {
                // Use the kit on disk, including edits made since the last build.
                (other, kit.sounds(other).get(row.sound.variant))
            } else {
                continue;
            };
            row.set_instrument(kit_instrument(family, sound.clone().into()));
        }
        let [last, other] = &mut self.recent;
        if *last != Some(selected.design) {
            *other = last.replace(selected.design);
        }
        self.sounds.retain_used_with(&model.rows, *other, accepted);
        Plan {
            pattern: Snapshot::of(&model),
            place,
        }
    }

    pub(super) fn ready(
        &mut self,
        plan: &Plan,
        rate: u32,
        launch: impl FnOnce(Synthesis) -> Reply<Prepared>,
    ) -> bool {
        let [_, other] = self.recent;
        self.preparation.ready(
            &mut self.sounds,
            plan.pattern.playback().tracks,
            rate,
            other,
            launch,
        )
    }

    pub(super) fn keep_comparison(&mut self, rate: u32) {
        if let Some(Ok(result)) = self.preparation.take_finished() {
            let [_, other] = self.recent;
            self.sounds.accept(result, None, rate, other);
        }
    }

    pub(super) fn finish(&mut self, plan: &Plan, rate: u32) -> Result<Mix, String> {
        let (mix, problems) = arrange(&plan.pattern, &mut self.sounds, rate);
        if let Some(problem) = problems.into_iter().next() {
            return Err(problem.text);
        }
        Ok(Mix {
            arrangement: mix,
            place: plan.place,
            tracks: plan.pattern.playback().tracks.clone(),
        })
    }

    #[cfg(test)]
    pub(super) fn prepare(
        &mut self,
        kit: &Kit,
        comparison: Comparison,
        own: &MadeSound,
        in_groove: bool,
        rate: u32,
    ) -> Result<(Arrangement, usize), String> {
        let plan = self.plan(kit, comparison, own, in_groove, None);
        let mix = self.finish(&plan, rate)?;
        Ok((mix.arrangement, mix.place))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ALONE, Work};
    use super::*;
    use std::error::Error;
    use std::sync::Arc;
    use syzygy_engine::{Articulation, Step};

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn a_comparison_groove_always_fits_two_hands_and_two_feet() -> TestResult {
        let kit = Kit::shipped();
        let mut stage = Audition::new()?;
        for rival in Instrument::ALL {
            let mut unassigned = kit.sounds(rival).get(0).clone();
            unassigned.articulation = None;
            let all = Instrument::ALL
                .into_iter()
                .flat_map(|family| kit.sounds(family).iter());
            for source in all.chain([&unassigned]) {
                let stroke = source.articulation;
                let (mix, place) =
                    stage.prepare(kit, Comparison::Own(rival), source, true, 8_000)?;
                let sheet = syzygy_engine::Overview::new(mix.pattern())?;
                assert_eq!(sheet.conflicts(), [], "{rival} with {stroke:?}");
                let track = mix.pattern().tracks.get(place).ok_or("missing part")?;
                assert_eq!(track.part.articulation(), stroke);
                if stroke.is_some_and(|s| s.info().hat.is_some()) {
                    let hats = mix
                        .pattern()
                        .tracks
                        .iter()
                        .filter_map(|t| t.part.articulation())
                        .filter(|s| s.info().hat.is_some());
                    assert_eq!(
                        hats.count(),
                        1,
                        "the backing should not close the chosen hat"
                    );
                }
                for preset in kit.presets(rival) {
                    let (other, there) =
                        stage.prepare(kit, Comparison::Kit(preset), source, true, 8_000)?;
                    assert_eq!(place, there);
                    let a = mix.pattern();
                    let b = other.pattern();
                    assert_eq!(syzygy_engine::Overview::new(b)?.conflicts(), []);
                    assert_eq!(a.tracks.len(), b.tracks.len());
                    for (i, (one, two)) in a.tracks.iter().zip(&b.tracks).enumerate() {
                        assert_eq!(mix.track_id(i), other.track_id(i));
                        if i == place {
                            assert_eq!(one.cell, two.cell);
                            assert_eq!(two.part.articulation(), preset.sound(kit).articulation);
                        } else {
                            assert_eq!(one, two);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_heard_stroke_note_and_pcm_all_belong_to_the_chosen_slot() -> TestResult {
        let kit = Kit::shipped();
        let mut stage = Audition::new()?;
        for stroke in [
            Articulation::HatPedal,
            Articulation::RideBell,
            Articulation::TomHighEdge,
        ] {
            let family = stroke.info().instrument;
            let source = kit.preset(stroke).ok_or("no stroke")?;
            let work = Work::of_kit(&Arc::new(kit.clone()), family);
            let expected = source.sound(kit).design.sounds(8_000);
            for groove in [false, true] {
                let (mix, place) = stage.prepare(
                    kit,
                    Comparison::Own(family),
                    work.made.sounds.get(source.variant()),
                    groove,
                    8_000,
                )?;
                let track = mix.pattern().tracks.get(place).ok_or("no track")?;
                assert_eq!(track.part.articulation(), Some(stroke));
                assert_eq!(track.part.key(), stroke.info().key);
                assert_eq!(mix.sound(place), Some(&expected));
                if !groove {
                    assert_eq!(mix.pattern().tracks.len(), 1);
                    assert_eq!(track.cell.to_string(), ALONE);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn a_b_a_reuses_both_sets_but_a_third_sound_releases_the_older_one() -> TestResult {
        let kit = Kit::shipped();
        let ride = Instrument::Ride;
        let [a, b, c] = [0, 3, 1].map(|i| kit.sounds(ride).get(i));
        let mut stage = Audition::new()?;
        let mut hear = |sound, groove| -> Result<_, Box<dyn Error>> {
            let (mix, place) = stage.prepare(kit, Comparison::Own(ride), sound, groove, 8_000)?;
            Ok(mix.sound(place).ok_or("missing ride")?.clone())
        };
        let bow = hear(a, false)?;
        let bell = hear(b, false)?;
        assert!(hear(b, true)?.is_same(&bell));
        assert!(hear(a, true)?.is_same(&bow));
        assert!(hear(b, true)?.is_same(&bell));
        hear(c, true)?;
        assert!(!hear(a, true)?.is_same(&bow));
        assert!(!hear(b, true)?.is_same(&bell));
        Ok(())
    }

    #[test]
    fn a_comparison_keeps_the_backing_groove_ringing() -> TestResult {
        let kit = Kit::shipped();
        let mut stage = Audition::new()?;
        let ride = Instrument::Ride;
        let work = Work::of_kit(&Arc::new(kit.clone()), ride);
        let bell = kit.preset(Articulation::RideBell).ok_or("no bell")?;
        let (bow, place) = stage.prepare(
            kit,
            Comparison::Own(ride),
            work.made.sounds.get(0),
            true,
            8_000,
        )?;
        let (bell, next) = stage.prepare(
            kit,
            Comparison::Kit(bell),
            work.made.sounds.get(0),
            true,
            8_000,
        )?;
        assert_eq!(place, next);
        for (index, (first, second)) in bow.sounds().zip(bell.sounds()).enumerate() {
            assert_eq!(bow.track_id(index), bell.track_id(index));
            assert_eq!(first.is_same(second), index != place);
            for step in Step::strengths() {
                assert_eq!(Arc::ptr_eq(first.of(step), second.of(step)), index != place);
            }
        }
        Ok(())
    }
}
