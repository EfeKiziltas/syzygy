//! The colours that the window and the overview file have in common.
//!
//! Each has a shade for dark surroundings and one for light. The file is a light
//! page; the window goes by its theme.

use syzygy_engine::Instrument;
use syzygy_export::Colour;

use crate::instrument::{Tint, TrackInstrument};

/// One colour as it is shown on dark and on light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shades {
    /// On a dark background.
    pub dark: Colour,
    /// On a light background.
    pub light: Colour,
}

impl Shades {
    /// The shades with these values, each as in `0xRR_GG_BB`.
    const fn hex(dark: u32, light: u32) -> Self {
        let [_, red, green, blue] = dark.to_be_bytes();
        let dark = Colour::rgb(red, green, blue);
        let [_, red, green, blue] = light.to_be_bytes();
        let light = Colour::rgb(red, green, blue);
        Self { dark, light }
    }
}

/// Text.
pub const TEXT: Shades = Shades::hex(0xf1_f3_fb, 0x1a_1d_2e);
/// The mark where tracks meet: a lime that is none of the instruments' colours, in
/// a shade that stands out on the dark cards and on the light ones.
pub const MEETING: Shades = Shades::hex(0xb0_ff_4a, 0x5a_8c_00);

/// What gives a track its colour: the instrument of the kit it plays, or the
/// tint of one that somebody made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// The colour of an instrument of the kit.
    Kit(Instrument),
    /// The colour that was picked for a made instrument.
    Tint(Tint),
}

impl Paint {
    /// The colour, so tracks can be told apart at a glance.
    #[must_use]
    pub const fn shades(self) -> Shades {
        match self {
            Self::Kit(Instrument::Kick) => Shades::hex(0xff_6b_5e, 0xe0_4a_3c),
            Self::Kit(Instrument::Snare) => Shades::hex(0xff_b3_40, 0xe8_93_0c),
            Self::Kit(Instrument::HiHat) => Shades::hex(0x2e_d3_b7, 0x12_a8_90),
            Self::Kit(Instrument::Ride) => Shades::hex(0x4c_b4_ff, 0x1f_86_e0),
            Self::Kit(Instrument::RideBell) => Shades::hex(0xc2_80_ff, 0x92_49_dc),
            Self::Kit(Instrument::Cowbell) => Shades::hex(0xff_7a_c8, 0xe2_5a_a8),
            Self::Kit(Instrument::Tom) => Shades::hex(0x7c_f6_c8, 0x64_ab_80),
            Self::Tint(Tint::Sand) => Shades::hex(0xff_f0_b0, 0xb0_98_68),
            Self::Tint(Tint::Silver) => Shades::hex(0xc8_cf_e0, 0x56_60_78),
            Self::Tint(Tint::Indigo) => Shades::hex(0x6a_74_ff, 0x30_38_c0),
            Self::Tint(Tint::Brown) => Shades::hex(0xb0_78_50, 0x7e_38_24),
            Self::Tint(Tint::Crimson) => Shades::hex(0xd0_30_5a, 0xa4_08_44),
            Self::Tint(Tint::Forest) => Shades::hex(0x3f_9a_5a, 0x10_60_38),
        }
    }
}

impl From<Instrument> for Paint {
    fn from(instrument: Instrument) -> Self {
        Self::Kit(instrument)
    }
}

impl From<Tint> for Paint {
    fn from(tint: Tint) -> Self {
        Self::Tint(tint)
    }
}

impl From<&TrackInstrument> for Paint {
    fn from(instrument: &TrackInstrument) -> Self {
        match instrument {
            TrackInstrument::Kit(kit) => Self::Kit(*kit),
            TrackInstrument::Made(made) => Self::Tint(made.tint),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::shaker;

    #[test]
    fn a_colour_is_read_as_it_is_written() {
        let shades = Shades::hex(0x01_02_03, 0xff_fe_fd);
        assert_eq!(shades.dark, Colour::rgb(1, 2, 3));
        assert_eq!(shades.light, Colour::rgb(255, 254, 253));
    }

    #[test]
    fn a_track_has_the_colour_of_its_instrument_or_the_tint_that_was_picked()
    -> Result<(), Box<dyn Error>> {
        let kick = TrackInstrument::Kit(Instrument::Kick);
        assert_eq!(Paint::from(&kick), Paint::Kit(Instrument::Kick));
        let shaker = TrackInstrument::Made(Arc::new(shaker()?));
        assert_eq!(Paint::from(&shaker), Paint::Tint(Tint::Sand));
        Ok(())
    }

    #[test]
    fn no_two_of_them_are_the_same() {
        let kit = Instrument::ALL.into_iter().map(Paint::from);
        let all = kit.chain(Tint::ALL.into_iter().map(Paint::from));
        let mut shades: Vec<Shades> = all.map(Paint::shades).chain([TEXT, MEETING]).collect();
        while let Some(one) = shades.pop() {
            for other in &shades {
                assert_ne!(one.dark, other.dark);
                assert_ne!(one.light, other.light);
            }
        }
    }
}
