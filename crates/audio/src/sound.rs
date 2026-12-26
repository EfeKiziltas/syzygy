use std::sync::Arc;

use syzygy_engine::Step;

/// One sound as mono samples at the output sample rate.
///
/// Sounds are shared, not copied: the UI keeps one in a cache while the audio
/// thread plays it, and cloning an `Arc` only counts a reference.
pub type Sound = Arc<[f32]>;

/// Which contact starts this stroke. All three join the same ringing sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Contact {
    First,
    Second,
    Third,
}

impl Contact {
    pub(crate) fn advance(&mut self) -> Self {
        let current = *self;
        *self = match current {
            Self::First => Self::Second,
            Self::Second => Self::Third,
            Self::Third => Self::First,
        };
        current
    }
}

/// A drumhead or cymbal can be excited more than one way. Only the first
/// few milliseconds differ. Keep the extra samples together across clones.
type Attacks = [Sound; 2];

const fn layer<T>(step: Step, [ghost, stroke, accent]: &[T; 3]) -> &T {
    match step {
        Step::Rest | Step::Ghost => ghost,
        Step::Stroke => stroke,
        Step::Accent => accent,
    }
}

/// What one track plays: a [`Sound`] for each strength of stroke.
///
/// A drum that is hit harder is not only louder but also brighter, so a
/// built-in instrument has three different sounds. A single sound, such as one
/// read from a file, can be turned into a set with `From`: every stroke then
/// plays that same sound, and only its volume differs.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundSet {
    sounds: [Sound; 3],
    attacks: Option<Arc<[Attacks; 3]>>,
}

impl SoundSet {
    /// A set of three sounds, from the softest stroke to the hardest.
    #[must_use]
    pub const fn new(ghost: Sound, stroke: Sound, accent: Sound) -> Self {
        Self {
            sounds: [ghost, stroke, accent],
            attacks: None,
        }
    }

    pub(crate) fn from_hits(hits: [(Sound, Option<Attacks>); 3]) -> Self {
        let [(ghost, g), (stroke, s), (accent, a)] = hits;
        let attacks = match (g, s, a) {
            (Some(g), Some(s), Some(a)) => Some(Arc::new([g, s, a])),
            _ => None,
        };
        Self {
            sounds: [ghost, stroke, accent],
            attacks,
        }
    }

    /// The extra contacts of this strength, for checking a kit before it ships.
    pub(crate) fn alternatives(&self, step: Step) -> &[Sound] {
        self.attacks
            .as_deref()
            .map_or(&[], |all| layer(step, all).as_slice())
    }

    pub(crate) fn attack(&self, step: Step, contact: Contact) -> Option<&[f32]> {
        let [second, third] = layer(step, self.attacks.as_deref()?);
        match contact {
            Contact::First => None,
            Contact::Second => Some(second),
            Contact::Third => Some(third),
        }
    }

    /// The first hit of the given strength. Further hits can vary the attack.
    ///
    /// A rest starts no sound; it is given the softest one here so that there
    /// is always an answer.
    #[must_use]
    pub const fn of(&self, step: Step) -> &Sound {
        layer(step, &self.sounds)
    }

    /// How many samples the longest of the sounds has.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.sounds
            .iter()
            .map(|sound| sound.len())
            .max()
            .unwrap_or(0)
    }

    /// Whether both sets are the very same sounds in memory, not only equal ones.
    ///
    /// A sound that is ringing rings on across a pattern change only if it is
    /// still the same one in this sense.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.same_attacks(other)
            && self
                .sounds
                .iter()
                .zip(&other.sounds)
                .all(|(a, b)| Arc::ptr_eq(a, b))
    }

    pub(crate) fn same_hit(&self, other: &Self, step: Step) -> bool {
        Arc::ptr_eq(self.of(step), other.of(step)) && self.same_attacks(other)
    }

    fn same_attacks(&self, other: &Self) -> bool {
        match (&self.attacks, &other.attacks) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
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
            assert!(set.attack(step, Contact::Second).is_none());
        }
    }

    #[test]
    fn a_ringing_voice_needs_the_same_contact_as_well_as_the_same_tail() {
        let tail = sound(10);
        let varied = || {
            SoundSet::from_hits(std::array::from_fn(|_| {
                (tail.clone(), Some([sound(2), sound(2)]))
            }))
        };
        let set = varied();
        let step = Step::Stroke;
        assert!(set.attack(step, Contact::First).is_none());
        assert!(set.same_hit(&set.clone(), step));
        assert!(!set.same_hit(&varied(), step));
        assert!(!set.is_same(&SoundSet::from(tail.clone())));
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
