//! A sound being worked on in the lab.

use std::{path::Path, sync::Arc};
use syzygy::maker_footer::Choice;
use syzygy_document::instrument::kit::KitError;
use syzygy_document::instrument::shelf::{Shelf, ShelfError};
use syzygy_document::instrument::{
    MadeInstrument, MadeSound, Name, SoundChecks, SoundList, Tint, kit::Kit,
};
use syzygy_engine::Instrument;

/// The version the player edited. Saving another draft in this window
/// can refresh either file while this one is parked.
#[derive(Clone, PartialEq)]
enum Source {
    Kit {
        instrument: Instrument,
        opened: Arc<Kit>,
    },
    List(Arc<MadeInstrument>),
}

/// What the lab works on.
#[derive(Clone, PartialEq)]
pub(super) struct Work {
    pub(super) made: Arc<MadeInstrument>,
    /// The sound to return to when this draft is reopened.
    pub(super) chosen: usize,
    /// An untouched new instrument does not need a place in Open.
    pub(super) touched: bool,
    source: Source,
}

pub(super) fn kit_instrument(instrument: Instrument, sounds: SoundList) -> Arc<MadeInstrument> {
    Arc::new(MadeInstrument {
        name: Name::free(instrument.name(), |_| false),
        tint: Tint::Sand,
        sounds,
    })
}

impl Work {
    pub(super) fn of_kit(kit: &Arc<Kit>, instrument: Instrument) -> Self {
        Self {
            made: kit_instrument(instrument, kit.sounds(instrument).clone()),
            chosen: 0,
            touched: false,
            source: Source::Kit {
                instrument,
                opened: Arc::clone(kit),
            },
        }
    }

    pub(super) fn target(&self) -> Option<Instrument> {
        match self.source {
            Source::Kit { instrument, .. } => Some(instrument),
            Source::List(_) => None,
        }
    }

    pub(super) fn parts(&self) -> syzygy::maker::Parts<'static> {
        use syzygy::maker::Parts;
        match &self.source {
            Source::Kit { instrument, opened } => Parts::Kit {
                instrument: *instrument,
                saved: opened.sounds(*instrument).count(),
            },
            Source::List(_) => Parts::All(&|_| false),
        }
    }

    /// Keep a refusal separate from a successful save. Merge a newer kit
    /// into the draft for comparison, and leave the disk alone until the
    /// player asks to save again.
    pub(super) fn save(
        &mut self,
        kit: &mut Arc<Kit>,
        file: &Path,
        checks: &mut SoundChecks,
    ) -> Result<(), String> {
        let Source::Kit { instrument, opened } = &mut self.source else {
            return Err("not a kit edit".into());
        };
        let instrument = *instrument;
        let mut next = opened.as_ref().clone();
        let result = next.keep_with_checks(file, instrument, &self.made.sounds, checks);
        match result {
            Ok(()) => {
                *kit = Arc::new(next);
                self.made = kit_instrument(instrument, kit.sounds(instrument).clone());
            }
            Err(KitError::Changed(_)) => {
                *kit = Arc::new(next);
                let (sounds, place) = combine(
                    opened.sounds(instrument),
                    &self.made.sounds,
                    kit.sounds(instrument),
                    self.chosen,
                )?;
                self.made = kit_instrument(instrument, sounds);
                self.chosen = place;
            }
            Err(error) => return Err(error.to_string()),
        }
        *opened = Arc::clone(kit);
        result.map_err(|error| error.to_string())
    }

    pub(super) fn save_to_app(
        &mut self,
        list: &mut Shelf,
        choice: Choice,
    ) -> Result<String, String> {
        let Source::List(opened) = &mut self.source else {
            return Err("not a list edit".into());
        };
        // The list checks the file against the latest list. For a resumed
        // draft, first check that list against what the player actually saw.
        if choice == Choice::Keep
            && opened.name == self.made.name
            && let Some(current) = list.namesake(&self.made)
            && current != opened
            && current != &self.made
        {
            *opened = Arc::clone(current);
            return Err(ShelfError::Changed(current.name.clone(), list.list()).to_string());
        }
        match choice.carry_out(list, &self.made) {
            Ok((made, said)) => {
                *opened = Arc::clone(&made);
                self.made = made;
                Ok(said)
            }
            Err(error) => {
                if let ShelfError::Changed(name, _) = &error
                    && *name == self.made.name
                    && let Some(current) = list.namesake(&self.made)
                {
                    *opened = Arc::clone(current);
                }
                Err(error.to_string())
            }
        }
    }

    pub(super) fn selected(&self) -> &MadeSound {
        self.made.sounds.get(self.chosen)
    }

    pub(super) fn family(&self) -> Option<Instrument> {
        self.target()
            .or_else(|| self.selected().articulation.map(|s| s.info().instrument))
    }
}

impl From<Arc<MadeInstrument>> for Work {
    fn from(made: Arc<MadeInstrument>) -> Self {
        Self {
            source: Source::List(Arc::clone(&made)),
            made,
            chosen: 0,
            touched: false,
        }
    }
}

/// Keep the positions already saved to disk. A new local sound follows
/// any new ones saved there, unless both windows made the same addition.
fn combine(
    opened: &SoundList,
    local: &SoundList,
    disk: &SoundList,
    selected: usize,
) -> Result<(SoundList, usize), String> {
    let mut combined = disk.clone();
    for (i, old) in opened.iter().enumerate() {
        let current = combined.get_mut(i);
        if i >= disk.count() || current.name != old.name || current.articulation != old.articulation
        {
            return Err("The kit was reordered elsewhere. Your draft is still here. Compare before reopening it.".into());
        }
        current.design = current.design.with_changes(old.design, local.get(i).design);
    }
    let mut chosen = selected;
    for (i, sound) in local.iter().enumerate().skip(opened.count()) {
        let saved = disk.iter().position(|other| other == sound);
        let place = saved.or_else(|| combined.add_copy(sound.clone())).ok_or(
            "The kit now has too many sounds for both additions. Your draft is still here. Remove a new sound or copy its code first.",
        )?;
        if i == selected {
            chosen = place;
        }
    }
    Ok((combined, chosen))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use syzygy_document::fixtures::knob;
    use syzygy_engine::Instrument::{Kick, Snare};
    type TestResult = Result<(), Box<dyn Error>>;
    fn tune(work: &mut Work, slot: usize, level: f64) -> TestResult {
        let sound = Arc::make_mut(&mut work.made).sounds.get_mut(slot);
        *knob(&mut sound.design, "level")? = level;
        Ok(())
    }

    #[test]
    fn both_save_buttons_reuse_checks_but_reject_a_new_quiet_level() -> TestResult {
        use syzygy::maker_footer::Choice;
        use syzygy_document::instrument::kit::KIT_FILE;
        use syzygy_document::instrument::shelf::Shelf;

        fn twice(mut save: impl FnMut() -> TestResult) -> TestResult {
            let mut measure = || -> Result<u64, Box<dyn Error>> {
                let mut result = Ok(());
                let cost = allocation_counter::measure(|| result = save());
                result?;
                Ok(cost.bytes_total)
            };
            let first = measure()?;
            let second = measure()?;
            // Rewriting the file still allocates. The sample buffers dwarf it.
            assert!(second < first / 4, "{first} then {second} bytes");
            Ok(())
        }

        let folder = tempfile::tempdir()?;
        let file = folder.path().join("kit.json");
        std::fs::copy(KIT_FILE, &file)?;
        let mut kit = Arc::new(Kit::open(&file)?);
        let mut checks = SoundChecks::default();
        let mut work = Work::of_kit(&kit, Kick);
        tune(&mut work, 0, 0.94)?;
        twice(|| Ok(work.save(&mut kit, &file, &mut checks)?))?;
        let saved = work.made.clone();
        tune(&mut work, 0, 0.1)?;
        assert!(work.save(&mut kit, &file, &mut checks).is_err());
        assert_eq!(Kit::open(&file)?.sounds(Kick), &saved.sounds);

        let list = folder.path().join("instruments.json");
        let mut shelf = Shelf::open_app(list.clone()).0;
        twice(|| {
            Choice::Keep.carry_out(&mut shelf, &saved)?;
            Ok(())
        })?;
        assert!(Choice::Keep.carry_out(&mut shelf, &work.made).is_err());
        assert_eq!(Shelf::open_app(list).0.own(), &[saved]);
        Ok(())
    }

    #[test]
    fn saving_a_kick_cannot_approve_someone_elses_snare_over_a_parked_draft() -> TestResult {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("kit.json");
        let mut checks = SoundChecks::default();
        let mut kit = Arc::new(Kit::shipped().clone());
        std::fs::write(&file, serde_json::to_string(&kit.as_ref())?)?;
        let mut parked = Work::of_kit(&kit, Snare);
        tune(&mut parked, 0, 0.842)?;
        let mut kick = Work::of_kit(&kit, Kick);
        tune(&mut kick, 0, 0.847)?;
        let mut other = Work::of_kit(&kit, Snare);
        tune(&mut other, 1, 0.859)?;
        other.save(&mut Arc::clone(&kit), &file, &mut checks)?;
        kick.save(&mut kit, &file, &mut checks)?;
        let latest = std::fs::read(&file)?;
        let local = parked.made.sounds.get(0).clone();
        assert!(parked.save(&mut kit, &file, &mut checks).is_err());
        assert_eq!(std::fs::read(&file)?, latest);
        assert_eq!(parked.made.sounds.get(0), &local);
        assert_eq!(parked.made.sounds.get(1), other.made.sounds.get(1));
        parked.save(&mut kit, &file, &mut checks)?;
        let saved = Kit::open(&file)?;
        assert_eq!(saved.sounds(Snare), &parked.made.sounds);
        assert_eq!(saved.sounds(Kick), &kick.made.sounds);
        Ok(())
    }

    #[test]
    fn a_conflicting_addition_can_be_identical_collide_by_name_or_leave_no_room() -> TestResult {
        let opened = Kit::default().sounds(Snare).clone();
        let mut local = opened.clone();
        let extra = Kit::shipped().sounds(Snare).get(0).clone();
        local.add_copy(extra.clone()).ok_or("no spare slot")?;
        let (same, place) = combine(&opened, &local, &local, 1)?;
        assert_eq!((same, place), (local.clone(), 1));
        let mut disk = local.clone();
        disk.get_mut(1).design = Kit::shipped().sounds(Snare).get(1).design;
        let (both, place) = combine(&opened, &local, &disk, 1)?;
        assert_eq!(place, 2);
        assert_eq!(both.names(), ["Main", "Crack", "Crack 2"]);
        assert_eq!(both.get(place).design, extra.design);
        while disk.add_like(1).is_some() {}
        let reason = combine(&opened, &local, &disk, 1)
            .err()
            .ok_or("addition lost")?;
        assert!(reason.contains("too many sounds"));
        assert_eq!(local.get(1), &extra);
        disk.get_mut(0).name = Name::new("Renamed")?;
        assert!(
            combine(&opened, &local, &disk, 1)
                .err()
                .ok_or("reordered")?
                .contains("reordered")
        );
        Ok(())
    }

    #[test]
    fn adding_two_different_sounds_keeps_both_and_follows_the_local_one() -> TestResult {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("kit.json");
        let mut checks = SoundChecks::default();
        let mut kit = Arc::new(Kit::default());
        std::fs::write(&file, serde_json::to_string(&kit.as_ref())?)?;
        let mut here = Work::of_kit(&kit, Snare);
        let mut there = Work::of_kit(&kit, Snare);
        for (i, work) in [&mut here, &mut there].into_iter().enumerate() {
            let sound = Kit::shipped().sounds(Snare).get(i).clone();
            Arc::make_mut(&mut work.made)
                .sounds
                .add_copy(sound)
                .ok_or("no space")?;
        }
        let mine = here.made.sounds.get(1).clone();
        there.save(&mut Arc::clone(&kit), &file, &mut checks)?;
        here.chosen = 1;
        assert!(here.save(&mut kit, &file, &mut checks).is_err());
        assert_eq!(kit.sounds(Snare), &there.made.sounds);
        assert_eq!(here.chosen, 2);
        assert_eq!(here.made.sounds.get(here.chosen), &mine);
        here.save(&mut kit, &file, &mut checks)?;
        assert_eq!(
            Kit::open(&file)?.sounds(Snare).names(),
            ["Main", "Fat", "Crack"]
        );
        Ok(())
    }

    #[test]
    fn selection_follows_the_first_of_two_local_additions() -> TestResult {
        let opened = Kit::default().sounds(Snare).clone();
        let mut local = opened.clone();
        let mut disk = opened.clone();
        let kit = Kit::shipped().sounds(Snare);
        let selected = local.add_copy(kit.get(0).clone()).ok_or("first")?;
        local.add_copy(kit.get(1).clone()).ok_or("second")?;
        disk.add_copy(kit.get(2).clone()).ok_or("disk")?;
        let (after, index) = combine(&opened, &local, &disk, selected)?;
        assert_eq!(after.get(index), kit.get(0));
        assert_eq!(after.count(), 4);
        Ok(())
    }
}
