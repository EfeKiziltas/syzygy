//! Audition one sound on its own or in the starter groove. The track IDs
//! and sound library live as long as the lab, so the band rings on while
//! the player changes one sound.

use super::{ALONE, kit_instrument};
use syzygy_audio::{Arrangement, Design};
use syzygy_document::arrangement::{Snapshot, arrange};
use syzygy_document::instrument::kit::Kit;
use syzygy_document::instrument::{MadeSound, TrackInstrument};
use syzygy_document::model::{Model, StepChoice, TrackRow};
use syzygy_document::sound_library::SoundLibrary;
use syzygy_engine::{CellError, Instrument, Tempo};

pub(super) struct Audition {
    starter: Model,
    alone: TrackRow,
    sounds: SoundLibrary,
    /// Two sides of an A/B comparison, even on a change of backing.
    recent: [Option<Design>; 2],
}

impl Audition {
    pub(super) fn new() -> Result<Self, CellError> {
        Ok(Self {
            starter: Model::default(),
            alone: TrackRow::from_cell(Instrument::Ride, ALONE.parse()?, StepChoice::Sixteenth),
            sounds: SoundLibrary::new(),
            recent: [None; 2],
        })
    }

    pub(super) const fn bpm(&self) -> Tempo {
        self.starter.bpm
    }

    /// The chosen drum takes its own part, or an extra track if the starter
    /// does not include it. Its audio, technique and note come from one slot.
    pub(super) fn prepare(
        &mut self,
        kit: &Kit,
        rival: Instrument,
        selected: &MadeSound,
        in_groove: bool,
        rate: u32,
    ) -> Result<(Arrangement, usize), String> {
        let mut model = self.starter.clone();
        if !in_groove {
            model.rows.clear();
        }
        let place = model
            .rows
            .iter()
            .position(|row| row.instrument == rival)
            .unwrap_or_else(|| {
                model.rows.push(self.alone.clone());
                model.rows.len() - 1
            });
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
        self.sounds.retain_used_with(&model.rows, *other);
        let (mix, problems) = arrange(&Snapshot::of(&model), &mut self.sounds, rate);
        if let Some(problem) = problems.into_iter().next() {
            return Err(problem.text);
        }
        Ok((mix, place))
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
                    family,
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
            let (mix, place) = stage.prepare(kit, ride, sound, groove, 8_000)?;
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
        let (bow, place) = stage.prepare(kit, ride, work.made.sounds.get(0), true, 8_000)?;
        let (bell, next) =
            stage.prepare(kit, ride, work.made.sounds.get(bell.variant()), true, 8_000)?;
        assert_eq!(place, next);
        for (index, (first, second)) in bow.sounds().zip(bell.sounds()).enumerate() {
            assert_eq!(bow.track_id(index), bell.track_id(index));
            assert_eq!(first.is_same(second), index != place);
            for step in [Step::Ghost, Step::Stroke, Step::Accent] {
                assert_eq!(Arc::ptr_eq(first.of(step), second.of(step)), index != place);
            }
        }
        Ok(())
    }
}
