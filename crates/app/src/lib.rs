//! What the Syzygy window is made of, apart from the window itself.
//!
//! The window lives in the `syzygy` binary. What is here is shared with the
//! benchmarks and the sound lab: the editable state, which is plain logic, and
//! the look of the window with the panel that instruments are made in.

pub mod files;
pub mod history;
pub mod instrument;
pub mod maker;
pub mod model;
pub mod notice;
pub mod sound_library;
pub mod sound_path;
pub mod theme;
pub mod widgets;

#[cfg(test)]
mod fixtures;
