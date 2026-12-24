//! The sound bank: what every built-in sound is called and made of.
//!
//! This is only data, with one file for each instrument. A sound is described
//! either by a [`Recipe`], which says everything, or by a [`Design`], whose few
//! knobs a factory turns into a recipe. How a recipe becomes sound is in
//! `strike.rs`. `CONTRIBUTING.md` shows how to add a sound or an instrument.
//!
//! All decay times are how long something takes to fall by 60 dB. The
//! frequencies are near those of real drums and cymbals. They are not
//! measured from any one instrument or taken from a recording.

mod cowbell;
mod hi_hat;
mod kick;
mod ride;
mod ride_bell;
mod snare;

use syzygy_engine::Instrument;

use super::Design;

/// One built-in sound.
pub(super) struct Builtin {
    /// What the user picks it by, such as "Deep".
    pub name: &'static str,
    pub made_of: MadeOf,
}

/// The ways to describe a sound.
pub(super) enum MadeOf {
    Recipe(Recipe<'static>),
    Design(Design),
}

const fn recipe(name: &'static str, recipe: Recipe<'static>) -> Builtin {
    let made_of = MadeOf::Recipe(recipe);
    Builtin { name, made_of }
}

const fn design(name: &'static str, design: Design) -> Builtin {
    let made_of = MadeOf::Design(design);
    Builtin { name, made_of }
}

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

/// The built-in sounds of an instrument, in the order the app lists them.
///
/// There can be any number of them, but at least one. Saved patterns refer to
/// a sound by its place in the list, so a new one goes at the end.
pub(super) const fn sounds_of(instrument: Instrument) -> &'static [Builtin] {
    match instrument {
        Instrument::Kick => kick::SOUNDS,
        Instrument::Snare => snare::SOUNDS,
        Instrument::HiHat => hi_hat::SOUNDS,
        Instrument::Ride => ride::SOUNDS,
        Instrument::RideBell => ride_bell::SOUNDS,
        Instrument::Cowbell => cowbell::SOUNDS,
    }
}

/// What to start from when making an instrument like this one.
pub(super) const fn start_of(instrument: Instrument) -> Design {
    match instrument {
        Instrument::Kick => kick::START,
        Instrument::Snare => snare::START,
        Instrument::HiHat => hi_hat::START,
        Instrument::Ride => ride::START,
        Instrument::RideBell => ride_bell::START,
        Instrument::Cowbell => cowbell::START,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_what_it_was_made_of() {
        let whole = recipe("Whole", PLAIN);
        assert_eq!(whole.name, "Whole");
        assert!(matches!(whole.made_of, MadeOf::Recipe(_)));
        let knobs = Design::Drum(super::super::Drum::KICK);
        let short = design("Short", knobs);
        assert_eq!(short.name, "Short");
        assert!(matches!(short.made_of, MadeOf::Design(made_of) if made_of == knobs));
    }

    #[test]
    fn the_short_forms_put_each_number_in_its_place() {
        let tone = mode(440.0, 0.5, 2.0);
        assert_eq!((tone.hz, tone.level, tone.seconds), (440.0, 0.5, 2.0));
        let noise = burst(0.3, (100.0, 900.0), 0.02, 1.0);
        assert_eq!((noise.level, noise.seconds, noise.bite), (0.3, 0.02, 1.0));
        assert_eq!((noise.low_hz, noise.high_hz), (100.0, 900.0));
    }
}
