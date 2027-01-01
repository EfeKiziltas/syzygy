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
mod articulation;
mod bar;
mod cell;
mod coordination;
mod instrument;
mod overview;
mod part;
mod pattern;
mod step;
mod swing;
mod time;
mod track;

pub use arith::lcm;
pub use articulation::{Articulation, ArticulationInfo, Hat, Limb};
pub use bar::BeatsPerBar;
pub use cell::{Cell, CellError};
pub use coordination::{Assignment, Conflict, ConflictKind};
pub use instrument::Instrument;
pub use overview::{
    Lane, LaneStep, MAX_OVERVIEW_BEATS, MAX_OVERVIEW_STEPS, Meeting, Overview, OverviewError,
};
pub use part::{Part, PercussionKey};
pub use pattern::{Event, Pattern};
pub use step::{ParseStepError, Step};
pub use swing::{ExactRatio, Swing, SwingAmount, SwingPercent};
pub use time::{Beats, StepDuration, StepPosition, Tempo, TimeError, frame_at};
pub use track::{IndexedStroke, Track};

/// Lists every unit variant of an enum once, in the chosen order.
///
/// Leaving out a variant fails even when the array length matches the list.
///
/// ```
/// enum Hand { Left, Right }
/// const HANDS: [Hand; 2] = syzygy_engine::all_variants!(Hand: Right, Left);
/// ```
///
/// ```compile_fail
/// enum Hand { Left, Right }
/// const HANDS: [Hand; 1] = syzygy_engine::all_variants!(Hand: Right);
/// ```
///
/// Repeating a variant also fails.
///
/// ```
/// enum Foot { Left, Right }
/// const FEET: [Foot; 2] = syzygy_engine::all_variants!(Foot: Left, Right);
/// ```
///
/// ```compile_fail
/// enum Foot { Left, Right }
/// const FEET: [Foot; 3] = syzygy_engine::all_variants!(Foot: Left, Right, Left);
/// ```
#[macro_export]
macro_rules! all_variants {
    ($name:ident: $first:ident $(, $rest:ident)* $(,)?) => {{
        // Named imports reject duplicates.
        use $name::{$first, $($rest),*};
        match $first {
            $first $(| $rest)* => [$first, $($rest),*], // Add missing variants at the call site.
        }
    }};
}
