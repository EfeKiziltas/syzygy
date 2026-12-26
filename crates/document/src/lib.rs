//! What a Syzygy user works on, without the window it is shown in.
//!
//! - A [`Model`](model::Model) is the pattern as it is edited, and
//!   [`history`] undoes and redoes the changes.
//! - An [`instrument`] is one of the kit or one that somebody made, and the
//!   [`sound_library`] has the sound of each ready to play.
//! - [`arrange`](arrangement::arrange) prepares playback, and [`exports`] prepares
//!   the files a user can take away.
//! - [`storage`] reads and writes patterns, and what the next launch starts with.
//! - A [`SavePoint`](save_point::SavePoint) says what is saved and where, and a
//!   [`RecoveryCopy`](recovery::RecoveryCopy) keeps what is not.
//! - The [`settings`] are about the user and not about a pattern.
//!
//! Nothing here draws, plays or asks: a window does that, and so could a program
//! without one.

pub mod arrangement;
pub mod colours;
pub mod exports;
pub mod files;
#[cfg(any(test, feature = "test-support"))]
pub mod fixtures;
pub mod history;
pub mod instrument;
pub mod metronome;
pub mod model;
pub mod recovery;
pub mod save_point;
pub mod settings;
pub mod sound_library;
mod sound_path;
pub mod storage;
pub mod volume;
