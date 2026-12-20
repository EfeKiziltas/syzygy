//! Pattern engine for drumapp.
//!
//! Each limb gets a short, freely defined cell that loops on its own. This
//! crate works out when every stroke falls and when the cells realign. It does
//! no audio and no drawing, so everything here is plain, testable logic.
//!
//! # Example
//!
//! ```
//! use drumapp_engine::{Cell, cycle_length};
//!
//! # fn main() -> Result<(), drumapp_engine::CellError> {
//! let cells = ["X...", "X..", "X.xx."]
//!     .iter()
//!     .map(|text| text.parse::<Cell>())
//!     .collect::<Result<Vec<_>, _>>()?;
//! assert_eq!(cycle_length(&cells), Some(60));
//! # Ok(())
//! # }
//! ```

mod cell;
mod cycle;
mod pattern;
mod step;
mod time;
mod track;

pub use cell::{Cell, CellError};
pub use cycle::cycle_length;
pub use pattern::{Event, Pattern};
pub use step::{ParseStepError, Step};
pub use time::{Beats, StepDuration, Tempo, TimeError, frame_at};
pub use track::{Instrument, Track};
