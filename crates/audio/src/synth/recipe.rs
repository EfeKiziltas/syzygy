//! What the factories turn the knobs of a design into. How it becomes sound is in
//! `strike.rs`.
//!
//! All decay times are how long something takes to fall by 60 dB.

/// Everything that rings or rattles when an instrument is hit.
#[derive(Debug, Clone, Copy)]
pub(super) struct Recipe<'a> {
    /// How long the sound is, in seconds.
    pub seconds: f64,
    /// How loud it is next to the rest of the kit, at the loudest sample.
    pub level: f64,
    /// Parts that ring independently, such as the head and shell of a drum.
    pub resonances: &'a [Resonance<'a>],
    /// The dense ringing of a cymbal, if it is one.
    pub shimmer: &'a [Shimmer],
    /// The noises: the stick or beater landing, and snare wires.
    pub bursts: &'a [Burst],
    /// Tones above this frequency are weaker, and more so the softer the
    /// hit: a soft stroke touches the drum for longer, which mutes them.
    pub edge_hz: f64,
    /// Strength of the first reflections of a close drum.
    pub reflections: f64,
    /// How hard the loudest moments are rounded off (0 is not at all). It
    /// makes the sound fuller at the same peak.
    pub drive: f64,
}

/// One tone of a sound.
#[derive(Debug, Clone, Copy)]
pub(super) struct Mode {
    pub hz: f64,
    pub level: f64,
    pub seconds: f64,
}

/// Tones that move together and have a shared peak level.
#[derive(Debug, Clone, Copy)]
pub(super) struct Resonance<'a> {
    pub modes: &'a [Mode],
    pub level: f64,
    pub motion: Motion,
}

/// What a group of tones does besides dying away.
#[derive(Debug, Clone, Copy)]
pub(super) enum Motion {
    /// A stretched head starts high and relaxes after the hit.
    Glide { amount: f64, seconds: f64 },
    /// A fixed pitch builds up over this many seconds. Zero starts at once.
    Rise(f64),
}

/// Many tones spread at random over a range, too close to hear one by one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shimmer {
    pub level: f64,
    pub count: u16,
    pub low_hz: f64,
    pub high_hz: f64,
    /// How long the lowest tone rings...
    pub low_seconds: f64,
    /// ...and the highest.
    pub high_seconds: f64,
    /// How long the ringing takes to spread through the metal after the hit.
    pub rise_seconds: f64,
}

/// Noise between two frequencies that dies away.
#[derive(Debug, Clone, Copy)]
pub(super) struct Burst {
    pub level: f64,
    pub low_hz: f64,
    pub high_hz: f64,
    pub seconds: f64,
    /// Time for a secondary vibration to build up, zero for direct contact.
    pub rise_seconds: f64,
    /// How much more of it a harder hit makes: 0 is always the same share.
    pub bite: f64,
}

impl Burst {
    pub(super) const fn rising(mut self, seconds: f64) -> Self {
        self.rise_seconds = seconds;
        self
    }
}

pub(super) const fn mode(hz: f64, level: f64, seconds: f64) -> Mode {
    Mode { hz, level, seconds }
}

pub(super) const fn burst(level: f64, band: (f64, f64), seconds: f64, bite: f64) -> Burst {
    Burst {
        level,
        low_hz: band.0,
        high_hz: band.1,
        seconds,
        rise_seconds: 0.0,
        bite,
    }
}

/// The body of an instrument picks up the vibration at its own fixed pitches.
pub(super) const fn resonance(modes: &[Mode], level: f64, rise_seconds: f64) -> Resonance<'_> {
    Resonance {
        modes,
        level,
        motion: Motion::Rise(rise_seconds),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_forms_put_each_number_in_its_place() {
        let tone = mode(440.0, 0.5, 2.0);
        assert_eq!((tone.hz, tone.level, tone.seconds), (440.0, 0.5, 2.0));
        let noise = burst(0.3, (100.0, 900.0), 0.02, 1.0);
        assert_eq!((noise.level, noise.seconds, noise.bite), (0.3, 0.02, 1.0));
        assert_eq!((noise.low_hz, noise.high_hz), (100.0, 900.0));
    }
}
