use std::sync::Arc;

use syzygy_engine::Step;

/// One sound as mono samples at the output sample rate.
///
/// Sounds are shared, not copied: the UI keeps one in a cache while the audio
/// thread plays it, and cloning an `Arc` only counts a reference.
pub type Sound = Arc<[f32]>;

/// What one track plays: a [`Sound`] for each strength of stroke.
///
/// A drum that is hit harder is not only louder but also brighter, so a
/// built-in instrument has three different sounds. A single sound, such as one
/// read from a file, can be turned into a set with `From`: every stroke then
/// plays that same sound, and only its volume differs.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundSet {
    ghost: Sound,
    stroke: Sound,
    accent: Sound,
}

impl SoundSet {
    /// A set of three sounds, from the softest stroke to the hardest.
    #[must_use]
    pub const fn new(ghost: Sound, stroke: Sound, accent: Sound) -> Self {
        Self {
            ghost,
            stroke,
            accent,
        }
    }

    /// The sound of a stroke of the given strength.
    ///
    /// A rest starts no sound; it is given the softest one here so that there
    /// is always an answer.
    #[must_use]
    pub const fn of(&self, step: Step) -> &Sound {
        match step {
            Step::Rest | Step::Ghost => &self.ghost,
            Step::Stroke => &self.stroke,
            Step::Accent => &self.accent,
        }
    }

    /// How many samples the longest of the sounds has.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.ghost
            .len()
            .max(self.stroke.len())
            .max(self.accent.len())
    }

    /// Whether both sets are the very same sounds in memory, not only equal ones.
    ///
    /// A sound that is ringing rings on across a pattern change only if it is
    /// still the same one in this sense.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.ghost, &other.ghost)
            && Arc::ptr_eq(&self.stroke, &other.stroke)
            && Arc::ptr_eq(&self.accent, &other.accent)
    }
}

impl From<Sound> for SoundSet {
    /// The same sound for every strength.
    fn from(sound: Sound) -> Self {
        Self::new(Arc::clone(&sound), Arc::clone(&sound), sound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(length: usize) -> Sound {
        Arc::from(vec![0.5; length])
    }

    #[test]
    fn each_strength_has_its_own_sound() {
        let (ghost, stroke, accent) = (sound(1), sound(3), sound(2));
        let set = SoundSet::new(ghost.clone(), stroke.clone(), accent.clone());
        assert!(Arc::ptr_eq(set.of(Step::Ghost), &ghost));
        assert!(Arc::ptr_eq(set.of(Step::Stroke), &stroke));
        assert!(Arc::ptr_eq(set.of(Step::Accent), &accent));
        assert!(Arc::ptr_eq(set.of(Step::Rest), &ghost));
        assert_eq!(set.frames(), 3);
    }

    #[test]
    fn one_sound_serves_every_strength() {
        let one = sound(4);
        let set = SoundSet::from(one.clone());
        for step in [Step::Ghost, Step::Stroke, Step::Accent] {
            assert!(Arc::ptr_eq(set.of(step), &one));
        }
    }

    #[test]
    fn a_set_is_the_same_only_if_every_sound_is() {
        let parts = [sound(1), sound(2), sound(3)];
        let [ghost, stroke, accent] = parts.clone();
        let set = SoundSet::new(ghost, stroke, accent);
        assert!(set.is_same(&set.clone()));
        for changed in 0..3 {
            let [ghost, stroke, accent] = std::array::from_fn(|index| {
                parts
                    .get(index)
                    .filter(|_| index != changed)
                    .cloned()
                    .unwrap_or_else(|| sound(index + 1))
            });
            let other = SoundSet::new(ghost, stroke, accent);
            // Equal to the ear, but another buffer.
            assert_eq!(set, other);
            assert!(!set.is_same(&other), "sound {changed}");
        }
    }
}
