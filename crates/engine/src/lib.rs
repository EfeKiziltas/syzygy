//! Pattern engine for drumapp.
//!
//! Each limb gets a short, freely defined cell that loops on its own. This
//! crate works out when every stroke falls and when the cells realign. It does
//! no audio and no drawing, so everything here is plain, testable logic.
