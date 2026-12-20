//! The editable state of the drumapp window, without any drawing.
//!
//! The window itself lives in the `drumapp` binary. The parts that are plain
//! logic are a library so they can be benchmarked on their own.

pub mod files;
pub mod model;
pub mod sound_library;
