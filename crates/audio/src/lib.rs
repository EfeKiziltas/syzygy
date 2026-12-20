//! Audio playback for drumapp.
//!
//! Turns the strokes scheduled by `drumapp-engine` into sound. The audio
//! callback must stay real-time safe: no allocation, no locks and no I/O.
