//! The built-in sounds of the cowbell.

use super::{Builtin, Burst, Mode, PLAIN, Recipe, burst, mode, recipe};
use crate::synth::{Bell, Design};

/// The tones of a cowbell. The two lowest are the ones it is known by: they
/// are nearly a fifth apart, but not quite, which is what makes it clank.
static COWBELL_MODES: [Mode; 9] = [
    mode(562.0, 1.0, 0.34),
    mode(836.0, 0.9, 0.3),
    mode(1_395.0, 0.35, 0.18),
    mode(1_870.0, 0.45, 0.16),
    mode(2_510.0, 0.35, 0.13),
    mode(3_290.0, 0.3, 0.11),
    mode(4_180.0, 0.25, 0.09),
    mode(5_350.0, 0.18, 0.07),
    mode(6_900.0, 0.12, 0.05),
];

static COWBELL_STICK: [Burst; 1] = [burst(0.35, (1_500.0, 8_000.0), 0.01, 0.9)];

pub(super) static SOUNDS: &[Builtin] = &[
    recipe(
        "Medium",
        Design::Bell(Bell {
            pitch_hz: 562.0,
            seconds: 0.4,
            brightness: 0.5,
            level: 0.7,
            ..Bell::COWBELL
        }),
        Recipe {
            seconds: 0.4,
            level: 0.7,
            modes: &COWBELL_MODES,
            bursts: &COWBELL_STICK,
            edge_hz: 7_000.0,
            drive: 1.6,
            ..PLAIN
        },
    ),
    // A long bell, like the one a bongo player holds.
    recipe(
        "Low",
        Design::Bell(Bell {
            pitch_hz: 393.0,
            seconds: 0.4,
            brightness: 0.4,
            level: 0.8,
            ..Bell::COWBELL
        }),
        Recipe {
            seconds: 0.4,
            level: 0.8,
            pitch: 0.7,
            modes: &COWBELL_MODES,
            bursts: &COWBELL_STICK,
            edge_hz: 5_000.0,
            drive: 1.6,
            ..PLAIN
        },
    ),
    // A small bell for quick patterns.
    recipe(
        "High",
        Design::Bell(Bell {
            pitch_hz: 815.0,
            seconds: 0.25,
            brightness: 0.6,
            level: 0.6,
            ..Bell::COWBELL
        }),
        Recipe {
            seconds: 0.25,
            level: 0.6,
            pitch: 1.45,
            modes: &[
                mode(562.0, 1.0, 0.2),
                mode(836.0, 0.85, 0.18),
                mode(1_395.0, 0.35, 0.12),
                mode(1_870.0, 0.4, 0.1),
                mode(2_510.0, 0.3, 0.08),
                mode(3_290.0, 0.25, 0.07),
                mode(4_180.0, 0.18, 0.05),
            ],
            bursts: &COWBELL_STICK,
            edge_hz: 9_000.0,
            drive: 1.6,
            ..PLAIN
        },
    ),
];
