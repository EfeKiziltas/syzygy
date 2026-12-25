//! What the Syzygy window is made of, apart from the window itself.
//!
//! The window lives in the `syzygy` binary. What is here does not need it, and the
//! benchmarks and the sound lab use most of it too: the editable state, which is
//! plain logic, and the look of the window with the panel that instruments are
//! made in.

pub mod files;
pub mod focus;
pub mod history;
pub mod instrument;
pub mod maker;
pub mod maker_footer;
pub mod model;
pub mod notice;
pub mod seen;
pub mod sound_library;
pub mod sound_path;
pub mod theme;
pub mod widgets;

#[cfg(test)]
mod fixtures;
