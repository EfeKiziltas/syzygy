//! The built-in sounds of the snare drum.

use super::{Builtin, Glide, PLAIN, Recipe, burst, mode, recipe};
use crate::synth::{Design, Drum};

pub(super) static SOUNDS: &[Builtin] = &[
    // A tight metal drum: the head, a ring above it, and crisp wires.
    recipe(
        "Crack",
        Design::Drum(Drum {
            pitch_hz: 196.0,
            seconds: 0.27,
            drop: 0.12,
            overtones: 0.9,
            click: 0.7,
            wires: 0.7,
            brightness: 0.48,
            punch: 0.6,
            level: 1.0,
        }),
        Recipe {
            seconds: 0.32,
            modes: &[
                mode(196.0, 1.0, 0.17),
                mode(322.0, 0.75, 0.14),
                mode(433.0, 0.45, 0.1),
                mode(546.0, 0.35, 0.09),
                mode(735.0, 0.3, 0.09),
                mode(987.0, 0.3, 0.1),
                mode(1_420.0, 0.18, 0.07),
            ],
            body: 0.9,
            glide: Glide {
                amount: 0.18,
                seconds: 0.05,
            },
            bursts: &[
                burst(0.7, (1_500.0, 7_500.0), 0.24, 0.0),
                burst(0.7, (2_200.0, 9_000.0), 0.02, 1.2),
            ],
            edge_hz: 2_600.0,
            drive: 2.2,
            ..PLAIN
        },
    ),
    // A deep wooden drum tuned low, with loose wires.
    recipe(
        "Fat",
        Design::Drum(Drum {
            pitch_hz: 152.0,
            seconds: 0.35,
            drop: 0.15,
            overtones: 0.7,
            click: 0.55,
            wires: 0.6,
            brightness: 0.34,
            punch: 0.6,
            level: 1.0,
        }),
        Recipe {
            seconds: 0.42,
            modes: &[
                mode(152.0, 1.0, 0.26),
                mode(243.0, 0.65, 0.18),
                mode(326.0, 0.4, 0.12),
                mode(410.0, 0.28, 0.1),
                mode(560.0, 0.18, 0.08),
                mode(760.0, 0.12, 0.06),
            ],
            body: 0.95,
            glide: Glide {
                amount: 0.22,
                seconds: 0.07,
            },
            bursts: &[
                burst(0.6, (1_000.0, 6_500.0), 0.34, 0.0),
                burst(0.55, (1_800.0, 8_500.0), 0.022, 1.2),
            ],
            edge_hz: 1_600.0,
            drive: 2.2,
            ..PLAIN
        },
    ),
    // The stick laid across the drum and clicked on its rim: wood, no wires.
    recipe(
        "Rim",
        Design::Drum(Drum {
            pitch_hz: 420.0,
            seconds: 0.1,
            drop: 0.0,
            overtones: 1.0,
            click: 0.4,
            wires: 0.0,
            brightness: 0.54,
            punch: 0.3,
            level: 0.9,
        }),
        Recipe {
            seconds: 0.12,
            level: 0.9,
            modes: &[
                mode(420.0, 0.8, 0.055),
                mode(815.0, 0.7, 0.05),
                mode(1_190.0, 0.6, 0.045),
                mode(1_730.0, 0.8, 0.04),
                mode(2_560.0, 0.5, 0.03),
                mode(3_840.0, 0.3, 0.022),
            ],
            bursts: &[burst(0.4, (1_800.0, 8_000.0), 0.012, 0.8)],
            edge_hz: 3_200.0,
            drive: 1.6,
            ..PLAIN
        },
    ),
];
