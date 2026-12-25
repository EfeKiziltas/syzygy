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
    /// Multiplies the frequency of every mode.
    pub pitch: f64,
    /// The tones that can be told apart, such as those of a drum head.
    pub modes: &'a [Mode],
    /// How loud the modes are together, next to the other parts.
    pub body: f64,
    /// A drum head that is stretched by a blow sounds higher for a moment.
    pub glide: Glide,
    /// The dense ringing of a cymbal, if it is one.
    pub shimmer: &'a [Shimmer],
    /// The noises: the stick or beater landing, and snare wires.
    pub bursts: &'a [Burst],
    /// Tones above this frequency are weaker, and more so the softer the
    /// hit: a soft stroke touches the drum for longer, which mutes them.
    pub edge_hz: f64,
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

/// How far above its resting pitch a drum starts, and how fast it gets there.
#[derive(Debug, Clone, Copy)]
pub(super) struct Glide {
    /// 0.5 starts half as high again. A softer hit starts lower.
    pub amount: f64,
    /// How long it takes to fall, by the same measure as a decay.
    pub seconds: f64,
}

/// Many tones spread at random over a range, too close to hear one by one.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shimmer {
    pub level: f64,
    pub count: u16,
    pub low_hz: f64,
    pub high_hz: f64,
    /// How the level goes with frequency: below 0 the high tones are weaker.
    pub tilt: f64,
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
    /// How much more of it a harder hit makes: 0 is always the same share.
    pub bite: f64,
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
        bite,
    }
}

/// For everything whose pitch does not move.
const STILL: Glide = Glide {
    amount: 0.0,
    seconds: 0.01,
};

/// What a recipe says when it says nothing else: `..PLAIN` fills in the fields
/// that a sound has no need for.
pub(super) const PLAIN: Recipe<'static> = Recipe {
    seconds: 0.1,
    level: 1.0,
    pitch: 1.0,
    modes: &[],
    body: 1.0,
    glide: STILL,
    shimmer: &[],
    bursts: &[],
    edge_hz: 5_000.0,
    drive: 1.5,
};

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
