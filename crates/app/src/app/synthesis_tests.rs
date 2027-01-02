//! Hold the real synthesis job across edits, transport and output changes.

use std::{error::Error, rc::Rc, time::Duration};

use super::playback::Delivery;
use super::test_support::{calls, harness_for, tempo, with_sound};
use super::{DrumApp, SavePoint};
use crate::audio_link::{Command, RETRY_INTERVAL};
use crate::fake::{self, Call, Queue, SharedHost, SharedOutput};
use syzygy::focus::Press;
use syzygy_audio::Transport;
use syzygy_document::fixtures::{row, row_mut};
use syzygy_document::model::SoundChoice;
use syzygy_engine::{Step, Swing, SwingAmount};

type TestResult = Result<(), Box<dyn Error>>;

fn delayed() -> (DrumApp, SharedOutput, SharedHost) {
    let (app, output, host) = with_sound();
    host.borrow_mut().synthesis = fake::SynthesisMode::Delayed(eframe::egui::Context::default());
    (app, output, host)
}

fn frame(app: &mut DrumApp) -> Delivery {
    let now = app.host.now();
    app.retry_stop(now);
    app.deliver_frame(&app.wanted(), false, Press::None, now)
}

#[test]
fn the_first_hit_uses_the_final_groove_and_mix_even_after_a_queue_refusal() -> TestResult {
    let (mut app, output, host) = delayed();
    app.toggle_play();
    assert_eq!(host.borrow().jobs.len(), 1);
    assert_eq!(app.audio.retry_wait(app.host.now()), None);
    assert_eq!(app.audio.button(Transport::Stopped), Command::Stop);
    app.model.bpm = tempo(145);
    app.model.swing = Swing::Eighth(SwingAmount::TRIPLET);
    app.model.move_row(0, 3);
    row_mut(&mut app.model, 3)?.muted = true;
    assert_eq!(frame(&mut app), Delivery::Preparing);
    assert_eq!(calls(&output), []);
    fake::run_jobs(&host);
    output.borrow_mut().queue = Queue::Full(1);
    assert_eq!(frame(&mut app), Delivery::QueueFull);
    assert_eq!(calls(&output), []);
    fake::advance(&host, RETRY_INTERVAL);
    assert_eq!(frame(&mut app), Delivery::Complete);
    frame(&mut app);
    let events = calls(&output);
    let [
        Call::Arrangement(mix),
        Call::Tempo(145),
        Call::Master(_),
        Call::Play,
    ] = events.as_slice()
    else {
        return Err("expected one complete batch before Play".into());
    };
    assert_eq!(mix.pattern(), &app.model.pattern());
    assert_eq!(mix.strip(3).gain(), 0.0);
    assert_eq!(
        mix.sound(3),
        Some(&row(&app.model, 3)?.stand_in().sounds(44_100))
    );
    assert_eq!(host.borrow().jobs.len(), 0);
    Ok(())
}

#[test]
fn stop_and_a_fresh_play_while_waiting_do_not_queue_up() {
    for restart in [false, true] {
        let (mut app, output, host) = delayed();
        app.toggle_play();
        output.borrow_mut().queue = Queue::Full(1);
        app.toggle_play();
        assert_eq!(frame(&mut app), Delivery::Preparing);
        assert_eq!(calls(&output), [Call::Stop]);
        if restart {
            app.toggle_play();
        }
        fake::run_jobs(&host);
        frame(&mut app);
        frame(&mut app);
        assert_eq!(
            calls(&output).iter().filter(|c| **c == Call::Play).count(),
            usize::from(restart)
        );
    }
}

#[test]
fn same_or_different_rate_reconnection_cancels_the_waiting_play_and_preview() -> TestResult {
    for (rate, delay) in [(44_100, false), (96_000, true)] {
        for play in [true, false] {
            let (mut app, output, host) = delayed();
            if play {
                app.toggle_play();
            } else {
                app.hear_change(Some(row(&app.model, 0)?.id));
                frame(&mut app);
            }
            let mut h = harness_for(app);
            let fresh = fake::output();
            fresh.borrow_mut().sample_rate = rate;
            output.borrow_mut().failed = true;
            if delay {
                h.step();
                fake::advance(&host, Duration::from_secs(2));
            }
            host.borrow_mut().outputs.push_back(Ok(Rc::clone(&fresh)));
            h.step();
            fake::run_jobs(&host);
            h.step();
            assert_eq!(host.borrow().jobs.len(), usize::from(rate != 44_100));
            fake::run_jobs(&host);
            h.run_steps(2);
            let sent = calls(&fresh);
            let [Call::Arrangement(mix), Call::Tempo(_), Call::Master(_)] = sent.as_slice() else {
                return Err("replacement must start silently".into());
            };
            assert_eq!(
                mix.sound(0),
                Some(&row(&h.state().model, 0)?.stand_in().sounds(rate))
            );
            h.state_mut().toggle_play();
            assert_eq!(calls(&fresh).last(), Some(&Call::Play));
        }
    }
    Ok(())
}

#[test]
fn a_reopened_pattern_cannot_inherit_a_late_play_or_listen() -> TestResult {
    for play in [true, false] {
        let (mut app, output, host) = delayed();
        if play {
            app.toggle_play();
        } else {
            app.hear_change(Some(row(&app.model, 0)?.id));
            frame(&mut app);
        }
        let same = app.model.clone();
        app.replace_pattern(same.clone(), SavePoint::Untitled(same));
        fake::run_jobs(&host);
        let mut h = harness_for(app);
        h.run_steps(3);
        assert!(matches!(
            calls(&output).as_slice(),
            [Call::Arrangement(_), Call::Tempo(_), Call::Master(_)]
        ));
    }
    Ok(())
}

#[test]
fn a_late_preview_follows_the_row_and_respects_mute() -> TestResult {
    for mute in [false, true] {
        let (mut app, output, host) = delayed();
        app.hear_change(Some(row(&app.model, 0)?.id));
        let mut h = harness_for(app);
        h.run_steps(2);
        h.state_mut().model.move_row(0, 2);
        row_mut(&mut h.state_mut().model, 2)?.muted = mute;
        fake::run_jobs(&host);
        h.run_steps(3);
        let strikes: Vec<_> = calls(&output)
            .into_iter()
            .filter(|c| matches!(c, Call::Strike(..)))
            .collect();
        assert_eq!(
            strikes,
            if mute {
                vec![]
            } else {
                vec![Call::Strike(2, Step::Accent)]
            }
        );
    }
    Ok(())
}

#[test]
fn undo_uses_the_ringing_buffer_even_while_an_obsolete_job_runs() -> TestResult {
    let (mut app, output, host) = delayed();
    frame(&mut app);
    fake::run_jobs(&host);
    frame(&mut app);
    let first = calls(&output);
    let ride = first
        .first()
        .and_then(Call::arrangement)
        .and_then(|a| a.sound(0))
        .ok_or("no Ride")?;
    output.borrow_mut().calls.clear();
    app.model.set_sound(0, SoundChoice::builtin(1));
    assert_eq!(frame(&mut app), Delivery::Preparing);
    app.model.set_sound(0, SoundChoice::builtin(0));
    app.model.set_notation(2, "Xxx.");
    assert_eq!(frame(&mut app), Delivery::Complete);
    fake::run_jobs(&host);
    frame(&mut app);
    let sent = calls(&output);
    let [Call::Arrangement(mix)] = sent.as_slice() else {
        return Err("obsolete edit delivered".into());
    };
    assert!(ride.is_same(mix.sound(0).ok_or("missing Ride")?));
    assert_eq!(host.borrow().jobs.len(), 0);
    Ok(())
}

#[test]
fn the_old_mix_obeys_live_faders_and_mutes_by_track_id_until_the_new_one_arrives() -> TestResult {
    use syzygy_document::volume::Volume;
    let (mut app, output, host) = delayed();
    frame(&mut app);
    fake::run_jobs(&host);
    frame(&mut app);
    output.borrow_mut().calls.clear();
    output.borrow_mut().transport = Transport::Playing;
    app.model.set_sound(0, SoundChoice::builtin(1));
    app.model.move_row(0, 3);
    row_mut(&mut app.model, 3)?.muted = true;
    row_mut(&mut app.model, 0)?.strip.volume = Volume::clamped(40);
    app.model.master.volume = Volume::clamped(35);
    app.model.bpm = tempo(113);
    output.borrow_mut().queue = Queue::FullAfter(1);
    frame(&mut app);
    assert!(
        matches!(calls(&output).as_slice(), [Call::Master(m)] if *m == app.model.master.to_settings())
    );
    frame(&mut app);
    frame(&mut app);
    let events = calls(&output);
    let [
        Call::Master(_),
        Call::TrackStrip(0, ride),
        Call::TrackStrip(1, hat),
    ] = events.as_slice()
    else {
        return Err("wrong order or duplicate strip command".into());
    };
    assert_eq!(ride.gain(), 0.0);
    assert_eq!(*hat, row(&app.model, 0)?.strip.to_settings());
    app.model.remove_row(0);
    frame(&mut app);
    assert!(
        matches!(calls(&output).last(), Some(Call::TrackStrip(1, removed)) if removed.gain() == 0.0)
    );
    fake::run_jobs(&host);
    frame(&mut app);
    assert!(
        matches!(calls(&output).as_slice(), [.., Call::Arrangement(mix), Call::Tempo(113)] if mix.strip(2).gain()==0.0)
    );
    Ok(())
}

#[test]
fn the_click_can_cancel_a_count_before_the_worker_finishes() {
    let (mut app, output, host) = delayed();
    app.settings.metronome.on = true;
    frame(&mut app);
    fake::run_jobs(&host);
    frame(&mut app);
    output.borrow_mut().calls.clear();
    output.borrow_mut().transport = Transport::CountingIn;
    app.model.set_sound(0, SoundChoice::builtin(1));
    app.settings.metronome.on = false;
    output.borrow_mut().queue = Queue::Full(1);
    assert_eq!(frame(&mut app), Delivery::QueueFull);
    assert_eq!(frame(&mut app), Delivery::Preparing);
    assert_eq!(calls(&output), [Call::Metronome(None)]);
    assert!(app.playback.look_again(app.host.now()).is_some());
}

#[test]
fn a_new_document_can_quiet_the_old_groove_without_reusing_its_track_ids() -> TestResult {
    let (mut app, output, host) = delayed();
    app.model.master.eq.high = -12;
    let mut muted = app.model.master;
    muted.volume = syzygy_document::volume::Volume::clamped(0);
    frame(&mut app);
    fake::run_jobs(&host);
    frame(&mut app);
    output.borrow_mut().calls.clear();
    let mut next = app.model.clone();
    next.set_sound(0, SoundChoice::builtin(1));
    row_mut(&mut next, 0)?.muted = true;
    next.master.eq.high = 12;
    next.master.volume = syzygy_document::volume::Volume::clamped(0);
    app.replace_pattern(next.clone(), SavePoint::Untitled(next));
    output.borrow_mut().queue = Queue::Full(1);
    assert_eq!(frame(&mut app), Delivery::QueueFull);
    assert_eq!(frame(&mut app), Delivery::Preparing);
    assert_eq!(calls(&output), [Call::Master(muted.to_settings())]);
    fake::run_jobs(&host);
    assert_eq!(frame(&mut app), Delivery::Complete);
    assert!(
        matches!(calls(&output).last(), Some(Call::OpenPattern(_,_,master)) if *master == app.model.master.to_settings())
    );
    Ok(())
}

#[test]
fn undoing_the_whole_edit_drops_its_temporary_wav() -> TestResult {
    let (mut app, _, host) = delayed();
    frame(&mut app);
    fake::run_jobs(&host);
    frame(&mut app);
    let initial = app.model.clone();
    let folder = tempfile::tempdir()?;
    let file = super::test_support::write_wav(folder.path(), "sample.wav")?;
    row_mut(&mut app.model, 0)?.set_instrument(syzygy_engine::Instrument::Cowbell);
    app.model.set_sound(0, SoundChoice::file(file));
    app.model.set_sound(2, SoundChoice::builtin(1));
    assert_eq!(frame(&mut app), Delivery::Preparing);
    assert_eq!(app.library.cached_files(), 1);
    app.model = initial;
    assert_eq!(frame(&mut app), Delivery::Complete);
    fake::run_jobs(&host);
    frame(&mut app);
    assert_eq!(app.library.cached_files(), 0);
    Ok(())
}

#[test]
fn a_question_or_final_export_close_cancels_an_unsent_start_or_preview() -> TestResult {
    use super::closing::{Phase, Then};
    for asking in [true, false] {
        for play in [true, false] {
            let (mut app, output, host) = delayed();
            app.model.set_notation(0, "x.x.");
            if play {
                app.toggle_play();
            } else {
                app.hear_change(Some(row(&app.model, 0)?.id));
                frame(&mut app);
            }
            if asking {
                app.ask_first(Then::Quit, &eframe::egui::Context::default());
                assert!(app.is_asking());
            } else {
                app.window.phase = Phase::AfterExport(Box::new(app.model.clone()));
            }
            fake::run_jobs(&host);
            let mut h = harness_for(app);
            h.step();
            if asking {
                h.state_mut().window.phase = Phase::Editing;
                h.step();
                assert_eq!(h.state().audio.button(Transport::Stopped), Command::Play);
            } else {
                assert_eq!(h.state().window.phase, Phase::Closing);
            }
            assert!(
                !calls(&output)
                    .iter()
                    .any(|c| matches!(c, Call::Play | Call::Strike(..)))
            );
        }
    }
    Ok(())
}

#[test]
fn a_hidden_window_finishes_a_delayed_play_and_retries_a_refused_mix() -> TestResult {
    use eframe::egui;
    let (mut app, output, host) = delayed();
    app.toggle_play();
    fake::advance(&host, Duration::from_secs(2));
    fake::run_jobs(&host);
    output.borrow_mut().queue = Queue::Full(1);
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .ok_or("missing window")?
        .occluded = Some(true);
    for _ in 0..3 {
        let _ = ctx.run_logic(&input, |ctx| {
            eframe::App::logic(&mut app, ctx, &mut eframe::Frame::_new_kittest());
        });
        fake::advance(&host, RETRY_INTERVAL);
    }
    assert!(matches!(
        calls(&output).as_slice(),
        [
            Call::Arrangement(_),
            Call::Tempo(_),
            Call::Master(_),
            Call::Play
        ]
    ));
    Ok(())
}

#[test]
fn successive_partial_batches_release_files_without_waiting_for_a_complete_mix() -> TestResult {
    let (mut app, output, host) = delayed();
    let folder = tempfile::tempdir()?;
    row_mut(&mut app.model, 0)?.set_instrument(syzygy_engine::Instrument::Cowbell);
    for (n, name) in ["a.wav", "b.wav", "c.wav"].into_iter().enumerate() {
        let path = super::test_support::write_wav(folder.path(), name)?;
        app.model.set_sound(0, SoundChoice::file(path));
        app.model.set_sound(2, SoundChoice::builtin(n));
        fake::run_jobs(&host);
        assert_eq!(frame(&mut app), Delivery::Preparing);
        assert_eq!(app.library.reads(), n + 1);
        assert_eq!(app.library.cached_files(), 1);
        assert_eq!(host.borrow().jobs.len(), 1);
    }
    assert_eq!(calls(&output), []);
    fake::run_jobs(&host);
    assert_eq!(frame(&mut app), Delivery::Complete);
    Ok(())
}

#[test]
fn opening_a_silent_pattern_does_not_turn_up_the_outgoing_groove() {
    use syzygy_document::volume::Volume;
    let (mut app, output, host) = delayed();
    app.model.master.volume = Volume::clamped(0);
    frame(&mut app);
    fake::run_jobs(&host);
    frame(&mut app);
    output.borrow_mut().calls.clear();
    output.borrow_mut().transport = Transport::Playing;
    let mut next = app.model.clone();
    next.master.volume = Volume::clamped(100);
    next.set_sound(0, SoundChoice::builtin(1));
    for track in &mut next.rows {
        track.muted = true;
    }
    app.replace_pattern(next.clone(), SavePoint::Untitled(next));
    assert_eq!(frame(&mut app), Delivery::Preparing);
    assert!(
        !calls(&output)
            .iter()
            .any(|c| matches!(c,Call::Master(m) if m.gain()>0.0))
    );
    fake::run_jobs(&host);
    frame(&mut app);
    assert!(
        matches!(calls(&output).as_slice(), [..,Call::OpenPattern(mix,_,m)] if mix.strip(0).gain()==0.0 && m.gain()>0.0)
    );
}

#[test]
fn a_menu_stop_while_minimised_precedes_worker_completion_and_is_consumed_once() -> TestResult {
    use crate::menu::MenuAction;
    use eframe::egui;
    let (app, output, host) = delayed();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = app.with_menu_events(rx);
    app.toggle_play();
    tx.send(MenuAction::TogglePlay)?;
    fake::run_jobs(&host);
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .minimized = Some(true);
    let _ = ctx.run_logic(&input, |ctx| {
        eframe::App::logic(&mut app, ctx, &mut eframe::Frame::_new_kittest());
    });
    assert_eq!(calls(&output).first(), Some(&Call::Stop));
    let mut h = harness_for(app);
    h.run_steps(3);
    let commands: Vec<_> = calls(&output)
        .into_iter()
        .filter(|c| matches!(c, Call::Play | Call::Stop))
        .collect();
    assert_eq!(commands, [Call::Stop]);
    Ok(())
}

#[test]
fn pending_quit_keeps_play_quiet_even_before_the_question_can_open() {
    for exporting in [false, true] {
        let (mut app, output, host) = delayed();
        app.toggle_play();
        if exporting {
            app.window.phase = super::Phase::AfterExport(Box::new(app.model.clone()));
        } else {
            app.window.request_quit();
        }
        fake::run_jobs(&host);
        frame(&mut app);
        assert!(!calls(&output).contains(&Call::Play));
        assert_eq!(app.audio.button(Transport::Stopped), Command::Play);
    }
}

#[test]
fn an_idle_play_wakes_once_then_follows_the_first_buffer() {
    use super::{
        redraw::{FRAME_INTERVAL, MAX_WAIT},
        test_support::activity,
    };
    use eframe::egui;
    let (mut app, output, host) = delayed();
    let ctx = egui::Context::default();
    let (tx, rx) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |info| {
        let _ = tx.send(info.delay);
    });
    host.borrow_mut().synthesis = fake::SynthesisMode::Delayed(ctx);
    let now = app.host.now();
    assert_eq!(
        app.deliver_frame(&app.wanted(), true, Press::None, now),
        Delivery::Preparing
    );
    let wait = |app: &DrumApp| {
        let mut state = activity(Transport::Stopped, None);
        state.awaiting_play = app.audio.awaiting_play();
        state.settling = app.playback.is_settling();
        state.retrying = app.audio.retry_wait(app.host.now());
        app.repaint_wait(state)
    };
    fake::advance(&host, Duration::from_secs(2));
    app.playback.expire(app.host.now());
    assert_eq!(wait(&app), None);
    assert_eq!(rx.try_iter().count(), 0);
    fake::run_jobs(&host);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Duration::ZERO]);
    frame(&mut app);
    assert_eq!(wait(&app), Some(FRAME_INTERVAL));
    fake::advance(&host, Duration::from_secs(2));
    app.playback.expire(app.host.now());
    frame(&mut app);
    assert_eq!(wait(&app), Some(MAX_WAIT));
    assert_eq!(
        calls(&output).iter().filter(|c| **c == Call::Play).count(),
        1
    );
}

#[test]
fn a_hidden_close_never_polls_a_blocked_start_but_retries_stop() {
    use eframe::egui;
    let (mut app, output, _) = delayed();
    let ctx = egui::Context::default();
    let (tx, rx) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |info| {
        let _ = tx.send(info.delay);
    });
    let pass = |app: &mut DrumApp| {
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| app.deliver_hidden(ctx));
        rx.try_iter().collect::<Vec<_>>()
    };
    app.window.phase = super::Phase::AfterExport(Box::new(app.model.clone()));
    app.audio.hold(Command::Play, app.host.now());
    pass(&mut app);
    assert_eq!(pass(&mut app), []);
    assert_eq!(calls(&output), []);
    app.audio.hold(Command::Stop, app.host.now());
    output.borrow_mut().queue = Queue::Full(1);
    assert_eq!(pass(&mut app), [RETRY_INTERVAL]);
}

#[test]
fn hiding_the_window_preserves_listen_until_delivered_or_stopped() -> TestResult {
    use eframe::egui;
    for (queue, stop) in [
        (Queue::Open, false),
        (Queue::Full(1), false),
        (Queue::FullAfter(3), false),
        (Queue::Open, true),
    ] {
        let (mut app, output, host) = delayed();
        app.hear_tracks(&crate::ui::TrackListOutput {
            listen: Some(row(&app.model, 0)?.id),
            changed: None,
            request: None,
        });
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .ok_or("no viewport")?
            .occluded = Some(true);
        output.borrow_mut().queue = queue;
        for stage in 0..4 {
            if stage == 1 {
                if stop {
                    app.press_transport(Some(Command::Stop));
                }
                fake::run_jobs(&host);
            }
            let _ = ctx.run_logic(&input, |ctx| {
                eframe::App::logic(&mut app, ctx, &mut eframe::Frame::_new_kittest());
            });
            fake::advance(&host, RETRY_INTERVAL);
        }
        let count = || {
            calls(&output)
                .iter()
                .filter(|c| matches!(c, Call::Strike(0, Step::Accent)))
                .count()
        };
        assert_eq!(count(), usize::from(!stop));
        harness_for(app).run_steps(2);
        assert_eq!(count(), usize::from(!stop));
    }
    Ok(())
}

#[test]
fn a_menu_play_while_hidden_waits_for_the_window_and_the_current_mix() -> TestResult {
    use crate::menu::MenuAction;
    use eframe::egui;
    let (app, output, host) = delayed();
    let (tx, rx) = std::sync::mpsc::channel();
    let mut app = app.with_menu_events(rx);
    assert_eq!(frame(&mut app), Delivery::Preparing);
    tx.send(MenuAction::TogglePlay)?;
    fake::run_jobs(&host);
    let ctx = egui::Context::default();
    let mut input = egui::RawInput::default();
    input
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .minimized = Some(true);
    let _ = ctx.run_logic(&input, |ctx| {
        eframe::App::logic(&mut app, ctx, &mut eframe::Frame::_new_kittest());
    });
    assert_eq!(calls(&output), []);
    assert_eq!(app.window.deferred, [MenuAction::TogglePlay]);
    harness_for(app).run_steps(3);
    assert!(matches!(
        calls(&output).as_slice(),
        [
            Call::Arrangement(_),
            Call::Tempo(_),
            Call::Master(_),
            Call::Play
        ]
    ));
    Ok(())
}

#[test]
fn a_worker_that_cannot_start_still_delivers_the_first_hit_once() -> TestResult {
    let (mut app, output, host) = with_sound();
    host.borrow_mut().synthesis = fake::SynthesisMode::Disconnected;
    output.borrow_mut().queue = Queue::Full(1);
    app.toggle_play();
    assert_eq!(calls(&output), []);
    // The failed launch must have populated the cache synchronously.
    // Hold any duplicate work. It would leave the first beat waiting.
    host.borrow_mut().synthesis = fake::SynthesisMode::Delayed(eframe::egui::Context::default());
    fake::advance(&host, RETRY_INTERVAL);
    assert_eq!(frame(&mut app), Delivery::Complete);
    frame(&mut app);
    assert_eq!(host.borrow().jobs.len(), 0);
    let events = calls(&output);
    let [
        Call::Arrangement(mix),
        Call::Tempo(_),
        Call::Master(_),
        Call::Play,
    ] = events.as_slice()
    else {
        return Err("expected one mix and one Play after the refusal".into());
    };
    assert_eq!(
        mix.sound(0),
        Some(&row(&app.model, 0)?.stand_in().sounds(44_100))
    );
    Ok(())
}

fn finish_in_picker(host: &SharedHost) -> TestResult {
    let mut state = host.borrow_mut();
    state.during_picker = Some(state.jobs.pop().ok_or("no synthesis job")?);
    Ok(())
}

#[test]
fn a_refused_wav_still_leaves_the_finished_batch_for_playback() -> TestResult {
    let (mut app, output, host) = delayed();
    output.borrow_mut().sample_rate = syzygy_document::exports::EXPORT_SAMPLE_RATE;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("take.wav");
    std::fs::write(&path, b"old take")?;
    app.toggle_play();
    finish_in_picker(&host)?;
    app.model
        .set_sound(0, SoundChoice::file(directory.path().join("gone.wav")));
    super::test_support::export(&mut app, &host, crate::menu::Export::Wav, &path);
    assert_eq!(frame(&mut app), Delivery::Complete);
    assert_eq!(calls(&output).last(), Some(&Call::Play));
    assert_eq!(app.library.synchronous_builds(), 0);
    assert!(host.borrow().jobs.is_empty());
    assert!(super::test_support::status_text(&app)?.starts_with("Could not export take.wav"));
    assert_eq!(std::fs::read(path)?, b"old take");
    Ok(())
}

#[test]
fn wav_export_reuses_the_finished_playback_batch_only_at_the_matching_rate() -> TestResult {
    use syzygy_document::exports::{EXPORT_SAMPLE_RATE, WavFile};
    for (rate, changed, expected) in [
        (EXPORT_SAMPLE_RATE, false, 0),
        (EXPORT_SAMPLE_RATE, true, 1),
        (96_000, false, 4),
    ] {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.wav");
        let (mut app, output, host) = delayed();
        output.borrow_mut().sample_rate = rate;
        app.toggle_play();
        finish_in_picker(&host)?;
        if changed {
            app.model.set_sound(0, SoundChoice::builtin(1));
        }
        super::test_support::export(&mut app, &host, crate::menu::Export::Wav, &path);
        assert_eq!(app.library.synchronous_builds(), expected);
        let mut reference = std::io::Cursor::new(Vec::new());
        WavFile::of(
            &app.model,
            &mut syzygy_document::sound_library::SoundLibrary::new(),
        )?
        .write(&mut reference)?;
        assert!(std::fs::read(path)? == reference.into_inner());
        assert_eq!(frame(&mut app), Delivery::Complete);
        let events = calls(&output);
        let [
            Call::Arrangement(mix),
            Call::Tempo(_),
            Call::Master(_),
            Call::Play,
        ] = events.as_slice()
        else {
            return Err("export lost the pending start".into());
        };
        assert_eq!(
            mix.sound(0),
            Some(&row(&app.model, 0)?.stand_in().sounds(rate))
        );
        assert_eq!(app.library.synchronous_builds(), expected);
        assert!(host.borrow().jobs.is_empty());
    }
    Ok(())
}

#[test]
fn a_failed_export_on_the_quit_frame_cannot_release_a_pending_play_or_preview() -> TestResult {
    use crate::menu::{Export, MenuAction};
    for (play, typing) in [(true, true), (false, true), (true, false), (false, false)] {
        let directory = tempfile::tempdir()?;
        let (mut app, output, host) = delayed();
        if play {
            app.toggle_play();
        } else {
            app.hear_change(Some(row(&app.model, 0)?.id));
            assert_eq!(frame(&mut app), Delivery::Preparing);
        }
        let missing = directory.path().join("gone").join("beat.mid");
        super::test_support::answer(&host, missing);
        app.request_export(Export::Midi, &eframe::egui::Context::default());
        assert_eq!(host.borrow().jobs.len(), 2);
        let (menu, events) = std::sync::mpsc::channel();
        let mut h = harness_for(app.with_menu_events(events));
        fake::run_jobs(&host);
        if typing {
            menu.send(MenuAction::Quit)?;
            h.input_mut()
                .events
                .push(eframe::egui::Event::Text("x".into()));
        } else {
            h.state_mut().window.request_quit();
        }
        h.run_steps(3);
        assert!(
            super::test_support::status_text(h.state())?.starts_with("Could not export beat.mid")
        );
        let events = calls(&output);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Call::Play | Call::Strike(..))),
            "pending Play={play}, typing={typing}"
        );
        output.borrow_mut().calls.clear();
        h.state_mut().toggle_play();
        assert_eq!(calls(&output), [Call::Play]);
    }
    Ok(())
}
