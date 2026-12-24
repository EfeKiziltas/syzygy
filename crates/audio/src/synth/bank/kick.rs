//! The built-in sounds of the bass drum.

use super::{Builtin, Glide, PLAIN, Recipe, burst, mode, recipe};
use crate::synth::{Design, Drum};

pub(super) static SOUNDS: &[Builtin] = &[
    // A big drum with an open front head and a soft beater: it booms. What
    // makes it deep is the long low tone, with little above it. Small speakers
    // cannot play a tone that low, but the tones at twice and three times its
    // pitch still make the ear hear it.
    recipe(
        "Deep",
        Design::Drum(Drum {
            pitch_hz: 47.0,
            seconds: 0.67,
            drop: 0.4,
            overtones: 0.5,
            click: 0.15,
            wires: 0.0,
            brightness: 0.05,
            punch: 0.7,
            level: 1.0,
        }),
        Recipe {
            seconds: 0.8,
            modes: &[
                mode(47.0, 1.0, 0.8),
                mode(75.0, 0.3, 0.35),
                mode(94.0, 0.75, 0.5),
                mode(141.0, 0.3, 0.25),
            ],
            glide: Glide {
                amount: 0.6,
                seconds: 0.16,
            },
            bursts: &[
                burst(0.14, (300.0, 2_000.0), 0.02, 1.0),
                burst(0.3, (60.0, 260.0), 0.09, 0.3),
            ],
            edge_hz: 600.0,
            drive: 2.4,
            ..PLAIN
        },
    ),
    // A hard beater on a tighter head: more click, a shorter tail.
    recipe(
        "Punchy",
        Design::Drum(Drum {
            pitch_hz: 58.0,
            seconds: 0.28,
            drop: 0.93,
            overtones: 0.5,
            click: 0.65,
            wires: 0.0,
            brightness: 0.4,
            punch: 0.4,
            level: 1.0,
        }),
        Recipe {
            seconds: 0.34,
            modes: &[
                mode(58.0, 1.0, 0.32),
                mode(92.0, 0.5, 0.17),
                mode(124.0, 0.35, 0.12),
                mode(170.0, 0.25, 0.08),
                mode(240.0, 0.18, 0.06),
                mode(390.0, 0.14, 0.04),
            ],
            glide: Glide {
                amount: 1.4,
                seconds: 0.08,
            },
            bursts: &[
                burst(0.65, (1_800.0, 7_000.0), 0.018, 1.0),
                burst(0.35, (150.0, 900.0), 0.05, 0.3),
            ],
            edge_hz: 2_000.0,
            drive: 1.8,
            ..PLAIN
        },
    ),
    // A small drum stuffed with a blanket: a thud.
    recipe(
        "Tight",
        Design::Drum(Drum {
            pitch_hz: 70.0,
            seconds: 0.18,
            drop: 0.47,
            overtones: 0.5,
            click: 0.3,
            wires: 0.0,
            brightness: 0.2,
            punch: 0.3,
            level: 1.0,
        }),
        Recipe {
            seconds: 0.22,
            modes: &[
                mode(70.0, 1.0, 0.19),
                mode(111.0, 0.55, 0.11),
                mode(150.0, 0.35, 0.08),
                mode(204.0, 0.2, 0.06),
                mode(300.0, 0.1, 0.04),
            ],
            glide: Glide {
                amount: 0.7,
                seconds: 0.06,
            },
            bursts: &[
                burst(0.3, (900.0, 3_600.0), 0.016, 1.0),
                burst(0.4, (130.0, 700.0), 0.05, 0.2),
            ],
            edge_hz: 1_000.0,
            drive: 1.6,
            ..PLAIN
        },
    ),
];
