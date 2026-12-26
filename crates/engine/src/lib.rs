//! Pattern engine for Syzygy.
//!
//! Each limb gets a short, freely defined cell that loops on its own. This
//! crate works out when every stroke falls and when the cells realign. It does
//! no audio and no drawing, so everything here is plain, testable logic.
//!
//! # Example
//!
//! ```
//! use syzygy_engine::{Beats, Cell, Instrument, Pattern, StepDuration, Track};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let tracks = ["X...", "X..", "X.xx."]
//!     .iter()
//!     .map(|text| {
//!         Ok(Track {
//!             part: Instrument::Ride.into(),
//!             cell: text.parse::<Cell>()?,
//!             step: StepDuration::SIXTEENTH,
//!         })
//!     })
//!     .collect::<Result<Vec<_>, Box<dyn std::error::Error>>>()?;
//! assert_eq!(Pattern { tracks }.cycle(), Some(Beats::from_integer(15)));
//! # Ok(())
//! # }
//! ```

mod arith;
mod bar;
mod cell;
mod instrument;
mod overview;
mod part;
mod pattern;
mod step;
mod time;
mod track;

pub use arith::lcm;
pub use bar::BeatsPerBar;
pub use cell::{Cell, CellError};
pub use instrument::Instrument;
pub use overview::{
    Lane, LaneStep, MAX_OVERVIEW_BEATS, MAX_OVERVIEW_STEPS, Meeting, Overview, OverviewError,
};
pub use part::{Part, PercussionKey};
pub use pattern::{Event, Pattern};
pub use step::{ParseStepError, Step};
pub use time::{Beats, StepDuration, Tempo, TimeError, frame_at};
pub use track::Track;

/// Lists every unit variant of an enum once, in the chosen order.
///
/// ```
/// enum Hand { Left, Right }
/// const HANDS: [Hand; 2] = syzygy_engine::all_variants!(Hand: Right, Left);
/// assert!(matches!(HANDS, [Hand::Right, Hand::Left]));
/// ```
///
/// Leaving out a variant fails even if the array length is inferred.
///
/// ```compile_fail,E0004
/// enum Hand { Left, Right }
/// let _ = syzygy_engine::all_variants!(Hand: Left);
/// ```
///
/// Repeating a variant also fails.
///
/// ```compile_fail,E0252
/// enum Hand { Left, Right }
/// let _ = syzygy_engine::all_variants!(Hand: Left, Right, Left);
/// ```
#[macro_export]
macro_rules! all_variants {
    ($name:ident: $first:ident $(, $rest:ident)* $(,)?) => {{
        // The imports reject duplicates. Rust checks the match against the whole enum.
        use $name::{$first, $($rest),*};
        match $first {
            $first $(| $rest)* => [$first, $($rest),*],
        }
    }};
}
