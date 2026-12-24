//! The built-in sounds of the bell of the ride cymbal.

use super::{Builtin, Burst, Mode, PLAIN, Recipe, Shimmer, burst, mode, recipe};
use crate::synth::{Bell, Design};

/// The tones of the cup of a ride cymbal.
static BELL_MODES: [Mode; 8] = [
    mode(612.0, 0.55, 1.5),
    mode(1_046.0, 0.7, 1.4),
    mode(1_585.0, 1.0, 1.2),
    mode(2_190.0, 0.75, 1.0),
    mode(2_935.0, 0.65, 0.8),
    mode(3_870.0, 0.5, 0.6),
    mode(5_120.0, 0.35, 0.45),
    mode(6_740.0, 0.22, 0.3),
];

/// The rest of the cymbal, which rings along quietly when its cup is hit.
const BELL_SHIMMER: Shimmer = Shimmer {
    level: 0.18,
    count: 200,
    low_hz: 350.0,
    high_hz: 13_000.0,
    tilt: -0.4,
    low_seconds: 1.8,
    high_seconds: 0.5,
    rise_seconds: 0.008,
};

static BELL_STICK: [Burst; 1] = [burst(0.3, (3_000.0, 11_000.0), 0.008, 0.9)];

pub(super) static SOUNDS: &[Builtin] = &[
    recipe(
        "Clear",
        Design::Bell(Bell::RIDE_BELL),
        Recipe {
            seconds: 1.5,
            level: 0.75,
            modes: &BELL_MODES,
            shimmer: &[BELL_SHIMMER],
            bursts: &BELL_STICK,
            edge_hz: 5_500.0,
            drive: 1.2,
            ..PLAIN
        },
    ),
    // A bigger cup.
    recipe(
        "Low",
        Design::Bell(Bell {
            pitch_hz: 428.0,
            seconds: 1.6,
            brightness: 0.35,
            level: 0.8,
            ..Bell::RIDE_BELL
        }),
        Recipe {
            seconds: 1.6,
            level: 0.8,
            pitch: 0.7,
            modes: &BELL_MODES,
            shimmer: &[BELL_SHIMMER],
            bursts: &BELL_STICK,
            edge_hz: 4_000.0,
            drive: 1.2,
            ..PLAIN
        },
    ),
    // A small, thick cup that stops early.
    recipe(
        "Ping",
        Design::Bell(Bell {
            pitch_hz: 949.0,
            seconds: 0.7,
            brightness: 0.5,
            level: 0.7,
            ..Bell::RIDE_BELL
        }),
        Recipe {
            seconds: 0.7,
            level: 0.7,
            pitch: 1.55,
            modes: &[
                mode(612.0, 0.4, 0.6),
                mode(1_046.0, 0.6, 0.6),
                mode(1_585.0, 1.0, 0.55),
                mode(2_190.0, 0.7, 0.45),
                mode(2_935.0, 0.5, 0.35),
                mode(3_870.0, 0.35, 0.25),
            ],
            bursts: &BELL_STICK,
            edge_hz: 6_500.0,
            drive: 1.2,
            ..PLAIN
        },
    ),
];
