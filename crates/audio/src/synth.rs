//! The synthesis: a [`Design`] says what an instrument is like, and this makes the
//! sound of it. No sound here comes from a recording.
//!
//! Each is modelled on how the real instrument makes its sound: a blow sets the
//! tones of a drum head or a cymbal ringing, and a stick, a beater or snare wires add
//! noise. A harder blow is brighter. The three strengths have the same peak level, so
//! how loud a stroke is, is up to what plays it.
//!
//! Which sounds the app has, and what they are called, is not known here.

mod design;
mod flaw;
mod recipe;
mod strike;

pub use design::{Bell, Cymbal, Design, DesignError, Drum, Knob, Unit};
pub use flaw::Flaw;

/// The loudest sample of the loudest sounds. Below 1.0 to leave room for
/// strokes that land together; where they still add up past full scale, the
/// master volume can bring the level back down, and the limiter at the end of
/// the chain catches whatever remains.
const PEAK: f32 = 0.45;

/// A tiny xorshift noise source: deterministic and allocation-free.
struct Noise(u32);

impl Noise {
    /// Skip the unused part of a burst without changing later bursts.
    fn skip(&mut self, frames: usize) {
        for _ in 0..frames {
            self.next();
        }
    }

    /// The next value, in `[-1.0, 1.0)`.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0) / 2_147_483_648.0 - 1.0
    }
}
