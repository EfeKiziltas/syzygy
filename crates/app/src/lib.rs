//! The editable state of the Syzygy window, without any drawing.
//!
//! The window itself lives in the `syzygy` binary. The parts that are plain
//! logic are a library so they can be benchmarked on their own.

pub mod files;
pub mod history;
pub mod model;
pub mod sound_library;

#[cfg(test)]
mod fixtures;
