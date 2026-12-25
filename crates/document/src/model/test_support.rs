//! Helpers that several of the tests use.

use syzygy_engine::{Instrument, Tempo};

use super::Model;
use crate::fixtures::sixteenths;

/// Two different cells for edits and independent playheads.
pub(super) fn ride_and_hat() -> Model {
    sixteenths(&[(Instrument::Ride, "X.x"), (Instrument::HiHat, "X...")])
}

pub(super) fn tempo(bpm: u16) -> Tempo {
    Tempo::clamped(bpm)
}

/// Which of the four rows are heard.
pub(super) fn heard(model: &Model) -> Vec<bool> {
    (0..4).map(|index| model.is_audible(index)).collect()
}
