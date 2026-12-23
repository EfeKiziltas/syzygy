//! Windows for behaviour tests. Startup and session tests use `DrumApp::new`
//! directly so they exercise the real first launch or restored document.

use std::rc::Rc;

use super::{DrumApp, Model, OverviewCache, SavePoint};
use crate::fake::{self, FakeHost, SharedHost, SharedOutput};
use crate::fixtures::{four_tracks, row_mut};

/// A first launch with a working output, stopped or playing at a fixed beat.
pub(super) fn starter_at(beat: Option<f64>) -> DrumApp {
    let output = fake::output();
    if let Some(position) = beat {
        let mut state = output.borrow_mut();
        state.playing = true;
        state.position = position;
    }
    DrumApp::new(Box::new(FakeHost(fake::host([Ok(output)]))))
}

/// Start with this untitled document, without recording an edit.
pub(super) fn with_model(host: SharedHost, model: Model) -> DrumApp {
    let mut app = DrumApp::new(Box::new(FakeHost(host)));
    app.save_point = SavePoint::Untitled(model.clone());
    app.history.reset(&model);
    app.overview = OverviewCache::of(&model);
    app.model = model;
    app
}

/// No sound output, with the banner explaining why.
pub(super) fn silent_with_host() -> (DrumApp, SharedHost) {
    let host = fake::host([]);
    (with_model(Rc::clone(&host), four_tracks()), host)
}

/// No sound output or banner.
pub(super) fn quiet_with_host() -> (DrumApp, SharedHost) {
    let (mut app, host) = silent_with_host();
    app.audio.dismiss_error();
    (app, host)
}

pub(super) fn quiet_for(model: Model) -> DrumApp {
    let mut app = with_model(fake::host([]), model);
    app.audio.dismiss_error();
    app
}

pub(super) fn quiet() -> DrumApp {
    quiet_with_host().0
}

/// A window with a sound output the test can inspect.
pub(super) fn with_sound() -> (DrumApp, SharedOutput, SharedHost) {
    with_sound_for(four_tracks())
}

/// A non-neutral strip makes a dropped volume change audible.
pub(super) fn with_quieter_ride() -> Result<(DrumApp, SharedOutput, SharedHost), &'static str> {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.strip.volume = 80;
    Ok(with_sound_for(model))
}

pub(super) fn with_sound_for(model: Model) -> (DrumApp, SharedOutput, SharedHost) {
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    (with_model(Rc::clone(&host), model), output, host)
}
