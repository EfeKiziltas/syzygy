//! What the Syzygy window is made of, apart from the window itself.
//!
//! The window lives in the `syzygy` binary. What is here does not need it, and the
//! sound lab uses most of it too: the look of the window, its controls and the
//! panel that instruments are made in. What the user works on is in
//! `syzygy-document`.

#[cfg(target_os = "macos")]
pub mod apple_menu;
pub mod background;
pub mod focus;
pub mod maker;
pub mod maker_footer;
pub mod notice;
pub mod preparation;
pub mod seen;
pub mod theme;
pub mod transport;
pub mod widgets;
