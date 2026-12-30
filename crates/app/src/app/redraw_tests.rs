//! Tests of when the window is drawn again.

use std::error::Error;
use std::time::Duration;

use eframe::egui;
use egui_kittest::kittest::Queryable as _;
use syzygy_audio::Transport;
use syzygy_engine::Tempo;

use super::DrumApp;
use super::redraw::{Activity, FRAME_INTERVAL, MAX_WAIT};
use super::test_support::{
    activity, harness_for, quiet, quiet_with_host, silent, steady, with_sound,
};
use super::ui_tests::repaint_delay;
use crate::audio_link::{RECONNECT_INTERVAL, RETRY_INTERVAL};
use crate::fake;
use syzygy_document::arrangement::Layout;
use syzygy_document::model::{Model, OverviewState, Position};
use syzygy_document::volume::Volume;

#[test]
fn a_layout_that_changed_after_the_frame_was_drawn_asks_for_one_more_frame() {
    let (mut app, _host) = quiet_with_host();
    let ctx = egui::Context::default();
    // A frame with no input at all, in which `change` is done to the model after the snapshot.
    let mut delay_after = |change: &dyn Fn(&mut Model)| {
        let before = Layout::of(&app.model);
        change(&mut app.model);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.note_changes(
                &before,
                &Layout::of(&app.model),
                Transport::Stopped,
                ui.ctx(),
            );
        });
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|viewport| viewport.repaint_delay)
    };
    // The first frames of a window ask for more (its fonts, say); let them pass.
    for _ in 0..3 {
        delay_after(&|_| {});
    }
    assert_eq!(delay_after(&|_| {}), Some(Duration::MAX));
    // The master volume is not part of the layout: nothing to draw again.
    assert_eq!(
        delay_after(&|model| model.master.volume = Volume::clamped(50)),
        Some(Duration::MAX)
    );
    // The pattern, and also what is not the pattern but is drawn from the layout.
    assert_eq!(
        delay_after(&|model| model.set_notation(0, "X.x.")),
        Some(Duration::ZERO)
    );
    assert_eq!(
        delay_after(&|model| model.set_own_bpm(1, Some(Tempo::clamped(133)))),
        Some(Duration::ZERO)
    );
    // Bring back the overview and let any requested redraws pass.
    delay_after(&|model| model.set_own_bpm(1, None));
    for _ in 0..3 {
        delay_after(&|_| {});
    }
    assert_eq!(delay_after(&|_| {}), Some(Duration::MAX));

    // An independent track at the master's tempo changes only the layout.
    let delay = delay_after(&|model| {
        let pattern = model.pattern();
        assert!(matches!(OverviewState::of(model), OverviewState::Shown(_)));
        model.set_own_bpm(0, Some(model.bpm));
        assert_eq!(model.pattern(), pattern);
        assert_eq!(OverviewState::of(model), OverviewState::OwnTempo);
    });
    assert_eq!(delay, Some(Duration::ZERO));
}

#[test]
fn nothing_is_drawn_while_standing_still() {
    let app = quiet();
    assert_eq!(app.repaint_wait(activity(Transport::Stopped, None)), None);
}

#[test]
fn settling_and_retries_take_priority_over_waiting_for_the_first_buffer() {
    let app = quiet();
    let waiting = Activity {
        awaiting_play: true,
        ..activity(Transport::Stopped, None)
    };
    assert_eq!(app.repaint_wait(waiting), Some(MAX_WAIT));
    let settling = Activity {
        settling: true,
        ..waiting
    };
    assert_eq!(app.repaint_wait(settling), Some(FRAME_INTERVAL));
    let retry = Activity {
        retrying: Some(RETRY_INTERVAL),
        ..waiting
    };
    assert_eq!(app.repaint_wait(retry), Some(RETRY_INTERVAL));
}

#[test]
fn playing_waits_for_the_next_visible_change() {
    let app = quiet();
    // At 100 bpm each sixteenth lasts 150 ms.
    assert_eq!(
        app.repaint_wait(activity(Transport::Playing, Some(&steady(0.0)))),
        Some(Duration::from_millis(150))
    );
}

#[test]
fn playing_waits_one_buffer_longer_for_the_position_to_be_published() {
    let app = quiet();
    let start = steady(0.0);
    let buffered = Activity {
        buffer: Duration::from_millis(5),
        ..activity(Transport::Playing, Some(&start))
    };
    assert_eq!(app.repaint_wait(buffered), Some(Duration::from_millis(155)));
}

#[test]
fn playing_draws_once_more_when_the_new_order_is_due_even_if_the_next_change_is_far() {
    let app = quiet();
    let start = steady(0.0);
    let due = |look_again| Activity {
        look_again,
        buffer: Duration::from_millis(46),
        ..activity(Transport::Playing, Some(&start))
    };
    let soon = Duration::from_millis(60);
    assert_eq!(app.repaint_wait(due(Some(soon))), Some(soon));
    // Never sooner than a frame, and never later than the usual wait.
    assert_eq!(
        app.repaint_wait(due(Some(Duration::ZERO))),
        Some(FRAME_INTERVAL)
    );
    assert_eq!(
        app.repaint_wait(due(Some(Duration::from_secs(5)))),
        app.repaint_wait(due(None))
    );
    // Not playing, there is nothing to look at again.
    let stopped = Activity {
        look_again: Some(soon),
        ..activity(Transport::Stopped, None)
    };
    assert_eq!(app.repaint_wait(stopped), None);
}

#[test]
fn playing_never_draws_faster_than_the_frame_interval() {
    let app = quiet();
    // A hair before a step: the wait would be microseconds, but is capped.
    assert_eq!(
        app.repaint_wait(activity(Transport::Playing, Some(&steady(0.249_999)))),
        Some(FRAME_INTERVAL)
    );
    let settling = Activity {
        settling: true,
        ..activity(Transport::Stopped, None)
    };
    assert_eq!(
        app.repaint_wait(settling),
        Some(FRAME_INTERVAL),
        "settling after Play or Stop draws at the frame interval too"
    );
}

#[test]
fn playing_without_a_known_position_still_polls() {
    let app = quiet();
    assert_eq!(
        app.repaint_wait(activity(Transport::Playing, None)),
        Some(MAX_WAIT)
    );
    assert_eq!(
        app.repaint_wait(activity(Transport::Playing, Some(&steady(f64::NAN)))),
        Some(MAX_WAIT)
    );
}

/// The window as a person would see it while playing: the audio thread
/// publishes the position once per buffer, and the window draws when its
/// own schedule says. Returns how many frames were drawn, and how many
/// times the playhead of the first track moved.
fn play_for(
    app: &DrumApp,
    seconds: f64,
    buffer: Duration,
    latency: Duration,
) -> Result<(u32, u32), Box<dyn Error>> {
    let published = |at: f64| {
        // The audio thread has published the start of the last buffer
        // that began before `at`, on the clock that began when playback did.
        let length = buffer.as_secs_f64();
        let start = (at / length).floor() * length;
        start * 100.0 / 60.0
    };
    let ride = app.model.rows.first().ok_or("no ride")?;
    let (mut now, mut frames, mut moves) = (0.0_f64, 0_u32, 0_u32);
    let mut shown = None;
    while now < seconds {
        frames += 1;
        let rendered = Position::steady(published(now));
        let heard = rendered.delayed(latency, app.model.bpm, &app.model.rows);
        let step = heard.playhead_step(0, ride);
        if shown != Some(step) {
            moves += u32::from(shown.is_some());
            shown = Some(step);
        }
        let wait = app
            .repaint_wait(Activity {
                buffer,
                ..activity(Transport::Playing, Some(&heard))
            })
            .ok_or("no wake-up")?;
        now += wait.as_secs_f64();
    }
    Ok((frames, moves))
}

/// One move of the playhead costs one frame, however the wake-up falls in
/// relation to the audio thread's buffers: waking at the predicted moment
/// would find the old position (published one buffer too early) and need a
/// second frame for the same move.
#[test]
fn one_playhead_move_draws_one_frame() -> Result<(), Box<dyn Error>> {
    let app = quiet();
    for buffer in [256.0 / 48_000.0, 512.0 / 44_100.0, 1024.0 / 48_000.0] {
        for latency in [0.0, 0.0123, 0.05] {
            let (frames, moves) = play_for(
                &app,
                30.0,
                Duration::from_secs_f64(buffer),
                Duration::from_secs_f64(latency),
            )?;
            // Sixteenths at 100 bpm: 6.67 moves a second. The first frame
            // is not a move, and neither is the last wake-up.
            assert!(moves >= 190, "{moves} moves at {buffer} s buffers");
            assert!(
                frames <= moves + 2,
                "{frames} frames for {moves} moves at {buffer} s buffers, latency {latency}"
            );
        }
    }
    Ok(())
}

#[test]
fn pressing_play_keeps_the_window_looking_for_a_quarter_second() {
    let (app, _output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    assert!(!harness.state().playback.is_settling());

    harness.get_by_label("Play").click();
    harness.step();
    assert!(harness.state().playback.is_settling());

    // Still settling after 100 ms, over after 300 ms.
    fake::advance(&host, Duration::from_millis(100));
    harness.step();
    assert!(harness.state().playback.is_settling());
    fake::advance(&host, Duration::from_millis(200));
    harness.step();
    assert!(!harness.state().playback.is_settling());
}

#[test]
fn without_an_output_a_new_one_is_looked_for_once_a_second_but_standing_still_is_not() {
    let app = silent();
    let searching = Activity {
        searching: true,
        ..activity(Transport::Stopped, None)
    };
    assert_eq!(app.repaint_wait(searching), Some(RECONNECT_INTERVAL));
    assert_eq!(app.repaint_wait(activity(Transport::Stopped, None)), None);
}

#[test]
fn the_buffer_length_reaches_the_schedule_of_the_next_frame() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.buffer = Some(Duration::from_millis(5));
    }
    harness.step();
    // A sixteenth at 100 beats a minute, and the buffer.
    let wait = Some(Duration::from_millis(155));
    assert_eq!(repaint_delay(&harness), wait);
}

#[test]
fn a_delayed_play_wakes_the_window_until_the_transport_catches_up() {
    use super::test_support::{calls, space_bar};
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();
    output.borrow_mut().queue = fake::Queue::Full(6);
    harness.input_mut().events.push(space_bar());
    harness.step();
    for _ in 0..6 {
        fake::advance(&host, Duration::from_millis(50));
        harness.step();
    }
    assert_eq!(calls(&output), [fake::Call::Play]);
    assert_eq!(repaint_delay(&harness), Some(FRAME_INTERVAL));
    // The device may itself take longer than the burst of fast redraws.
    fake::advance(&host, Duration::from_millis(300));
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    output.borrow_mut().transport = Transport::Playing;
    harness.step();
    harness.get_by_label("Stop");
    assert_eq!(calls(&output), [fake::Call::Play]);
    output.borrow_mut().transport = Transport::Stopped;
    harness.run_steps(3);
    assert_eq!(repaint_delay(&harness), Some(Duration::MAX));
}

#[test]
fn a_play_heard_in_the_middle_of_a_frame_is_drawn_by_the_next() {
    use super::test_support::space_bar;
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    harness.input_mut().events.push(space_bar());
    harness.run_steps(3);
    // The fast redraws are over. The pending Play can already be
    // cancelled, but this frame still has no beat to show.
    fake::advance(&host, Duration::from_millis(300));
    output.borrow_mut().then = Some(Transport::Playing);
    harness.step();
    assert_eq!(output.borrow().transport, Transport::Playing);
    harness.get_by_label("Stop");
    assert!(harness.query_by_label_contains("Beat 1").is_none());
    assert_eq!(repaint_delay(&harness), Some(MAX_WAIT));
    harness.step();
    harness.get_by_label("Stop");
    harness.get_by_label_contains("Beat 1");
}

#[test]
fn a_play_that_is_refused_again_and_again_is_drawn_only_when_it_is_tried() {
    use super::test_support::space_bar;
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().queue = fake::Queue::Full(20);
    harness.input_mut().events.push(space_bar());
    harness.step();
    // For longer than the fast redraws after the key.
    for _ in 0..8 {
        fake::advance(&host, RETRY_INTERVAL);
        harness.step();
    }
    assert_ne!(output.borrow().queue, fake::Queue::Open);
    assert_eq!(repaint_delay(&harness), Some(RETRY_INTERVAL));
}

#[test]
fn a_restored_pattern_is_sent_in_the_frame_of_the_answer() -> Result<(), Box<dyn Error>> {
    use super::test_support::calls;
    let (mut app, output, _host) = with_sound();
    let mut lost = app.model.clone();
    lost.set_notation(0, "Xx.x");
    app.recovered = Some(lost.clone());
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Restore it").click();
    harness.step();
    let sent = calls(&output);
    let sent = sent.iter().find_map(fake::Call::arrangement);
    assert_eq!(sent.ok_or("nothing sent")?.pattern(), &lost.pattern());
    Ok(())
}

#[test]
fn a_limb_only_edit_asks_for_a_frame_while_stopped() -> Result<(), &'static str> {
    let (mut app, _host) = quiet_with_host();
    let ctx = egui::Context::default();
    let layout = Layout::of(&app.model);
    let delay = |app: &mut DrumApp| {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.note_changes(
                &layout,
                &Layout::of(&app.model),
                Transport::Stopped,
                ui.ctx(),
            );
        });
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|view| view.repaint_delay)
    };
    for _ in 0..3 {
        delay(&mut app);
    }
    assert_eq!(delay(&mut app), Some(Duration::MAX));
    syzygy_document::fixtures::row_mut(&mut app.model, 0)?.limb =
        Some(syzygy_engine::Limb::LeftHand);
    assert_eq!(layout, Layout::of(&app.model));
    assert_eq!(delay(&mut app), Some(Duration::ZERO));
    Ok(())
}

#[test]
fn a_refused_swing_edit_gets_another_frame_without_play_or_a_preview() {
    use syzygy_engine::{Swing, SwingAmount};
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();
    output.borrow_mut().queue = fake::Queue::Full(20);
    harness.state_mut().model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    for _ in 0..8 {
        fake::advance(&host, RETRY_INTERVAL);
        harness.step();
    }
    assert_eq!(output.borrow().calls, []);
    assert_eq!(repaint_delay(&harness), Some(RETRY_INTERVAL));
    output.borrow_mut().queue = fake::Queue::Open;
    fake::advance(&host, RETRY_INTERVAL);
    harness.step();
    harness.run();
    assert_eq!(output.borrow().calls.len(), 1);
    assert_eq!(repaint_delay(&harness), Some(Duration::MAX));
}
