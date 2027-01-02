//! What the window sends to the sound output is played into a real
//! [`Sequencer`], so these tests check what would be heard, not only which
//! commands were sent: tempo changes of own-tempo tracks, mute while a long
//! sound rings, and how the pattern lines up again.

use std::error::Error;
use std::rc::Rc;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use syzygy_audio::{Sequencer, Transport};
use syzygy_document::model::{StepChoice, TrackRow};
use syzygy_engine::{Instrument, Tempo};

use super::DrumApp;
use super::test_support::with_model;
use super::ui_tests::{row, window};
use crate::fake::{self, Call, SharedOutput};
use syzygy_document::fixtures::{four_tracks, sixteenths};
use syzygy_document::model::{Model, SoundChoice};

type TestResult = Result<(), Box<dyn Error>>;

/// The sample rate of the fake output: low, so rendering seconds is cheap.
const RATE: u32 = 8_000;

/// A window with a fake sound output at [`RATE`], and a real sequencer that
/// plays whatever the window sends to it.
struct Rig {
    harness: Harness<'static, DrumApp>,
    output: SharedOutput,
    host: fake::SharedHost,
    sequencer: Sequencer,
    /// How many of the output's calls the sequencer has heard.
    heard: usize,
}

impl Rig {
    fn new(model: Model) -> Result<Self, Box<dyn Error>> {
        let output = fake::output();
        output.borrow_mut().sample_rate = RATE;
        let host = fake::host([Ok(Rc::clone(&output))]);
        let app = with_model(Rc::clone(&host), model);
        let mut rig = Self {
            harness: window(app, 1000.0, egui::Theme::Dark),
            output,
            host,
            sequencer: Sequencer::new(RATE, Tempo::new(100)?),
            heard: 0,
        };
        rig.run();
        Ok(rig)
    }

    /// Draws frames until the window is still, and plays what it sent; what
    /// the output then says (playing or not) is drawn in the frame after.
    fn run(&mut self) {
        loop {
            self.harness.run();
            let calls = self.output.borrow().calls.clone();
            let new = calls.len() > self.heard;
            for call in calls.iter().skip(self.heard) {
                self.play(call);
            }
            self.heard = calls.len();
            if !new {
                break;
            }
        }
    }

    fn play(&mut self, call: &Call) {
        match call {
            Call::Play => {
                self.sequencer.play();
                // The real output publishes this a buffer later; the fake is told now.
                self.output.borrow_mut().transport = self.sequencer.transport();
            }
            Call::Stop => {
                self.sequencer.stop();
                self.output.borrow_mut().transport = Transport::Stopped;
            }
            Call::Tempo(bpm) => self.sequencer.set_tempo(Tempo::clamped(*bpm)),
            Call::Arrangement(arrangement) => {
                let _ = self.sequencer.set_arrangement(arrangement.clone());
            }
            Call::OpenPattern(arrangement, bpm, _) => {
                let _ = self.sequencer.set_arrangement(arrangement.clone());
                self.sequencer.set_tempo(Tempo::clamped(*bpm));
            }
            Call::Master(_) => {}
            Call::TrackStrip(track, settings) => {
                self.sequencer.set_track_strip(*track, *settings);
            }
            Call::Strike(track, step) => self.sequencer.strike(*track, *step),
            Call::Metronome(metronome) => {
                let _ = self.sequencer.set_metronome(metronome.clone());
            }
            Call::Click => self.sequencer.click(),
        }
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.run();
    }

    fn set(&mut self, label: &str, value: f64) {
        self.harness.get_by_label(label).set_value_accesskit(value);
        self.run();
    }

    /// Renders `seconds` of audio.
    fn render(&mut self, seconds: f64) -> Vec<f32> {
        let mut out = vec![0.0; frames(seconds)];
        self.sequencer.render(&mut out);
        out
    }

    /// Advance the real clocks, then let the window see where they landed.
    fn publish(&mut self) {
        self.render(0.1);
        self.publish_clocks();
        self.run();
        assert_eq!(
            self.harness.state().playback.has_lost_alignment(),
            !self.output.borrow().shifted.is_empty()
        );
    }

    fn publish_clocks(&self) {
        self.publish_at(std::time::Duration::ZERO);
    }

    fn publish_at(&self, delay: std::time::Duration) {
        let mut out = self.output.borrow_mut();
        let (master, tracks) = self.sequencer.audible_clocks(delay);
        out.position = master.beats;
        out.tempo = master.tempo;
        out.cells.clear();
        out.track_tempos.clear();
        out.track_positions.clear();
        out.steps.clear();
        out.shifted.clear();
        let mut next = master.change_in;
        for track in tracks {
            next = next.into_iter().chain(track.change_in).min();
            out.cells.push((track.id, track.cell_len));
            out.track_tempos.push(track.tempo);
            out.track_positions.push(track.beats);
            out.steps.push(track.step);
            if track.shifted {
                out.shifted.push(track.id);
            }
        }
        out.grid_change = next.map(|frames| {
            std::time::Duration::from_nanos(frames * (1_000_000_000 / u64::from(RATE)))
        });
    }

    /// How many beats the master and the first track advance in one second.
    fn beats_per_second(&mut self) -> (f64, f64) {
        let before = (
            self.sequencer.position_beats_f64(),
            self.sequencer.track_position_beats_f64(0),
        );
        let _ = self.render(1.0);
        (
            self.sequencer.position_beats_f64() - before.0,
            self.sequencer.track_position_beats_f64(0) - before.1,
        )
    }
}

fn frames(seconds: f64) -> usize {
    // A few seconds at most, so the conversion cannot lose anything.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let frames = (seconds * f64::from(RATE)) as usize;
    frames
}

/// One clock to hand from the master to a track and back.
fn one_track() -> Model {
    sixteenths(&[(Instrument::Kick, "X...")])
}

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-3,
        "{actual} is not {expected}"
    );
}

#[test]
fn opening_a_pattern_during_playback_updates_both_clocks_with_one_slot() -> TestResult {
    let mut rig = Rig::new(one_track())?;
    rig.click("Play");
    let mut next = one_track();
    next.bpm = Tempo::new(180)?;
    next.set_own_bpm(0, Some(Tempo::new(90)?));
    rig.output.borrow_mut().queue = fake::Queue::FullAfter(1);
    rig.harness
        .state_mut()
        .replace_pattern(next, super::SavePoint::Recovered);
    rig.run();
    let (master, track) = rig.beats_per_second();
    assert_close(master, 3.0);
    assert_close(track, 1.5);
    Ok(())
}

#[test]
fn unticking_own_tempo_that_equals_the_master_hands_the_track_back_to_the_master() -> TestResult {
    let mut rig = Rig::new(one_track())?;
    rig.click("Play");
    // Ticking the box gives the track the master tempo as its own: the pattern
    // does not change at all, but the track now keeps its own clock.
    rig.click("Track 1 own tempo");
    assert_eq!(row(&rig.harness, 0)?.own_bpm, Some(Tempo::new(100)?));
    rig.set("Tempo in beats per minute", 150.0);
    let (master, track) = rig.beats_per_second();
    assert_close(master, 2.5);
    assert_close(track, 100.0 / 60.0);

    // Back to the master tempo, while it is the same as the track's own.
    rig.set("Tempo in beats per minute", 100.0);
    rig.click("Track 1 own tempo");
    assert_eq!(row(&rig.harness, 0)?.own_bpm, None);
    // The audio must have been told, or it would keep the track on its own clock.
    rig.set("Tempo in beats per minute", 150.0);
    let (master, track) = rig.beats_per_second();
    assert_close(master, 2.5);
    assert_close(track, 2.5);
    Ok(())
}

#[test]
fn unticking_own_tempo_that_differs_from_the_master_also_follows_the_master() -> TestResult {
    let mut rig = Rig::new(one_track())?;
    rig.click("Play");
    rig.click("Track 1 own tempo");
    rig.set("Track 1 own tempo BPM", 60.0);
    let (master, track) = rig.beats_per_second();
    assert_close(master, 100.0 / 60.0);
    assert_close(track, 1.0);
    rig.click("Track 1 own tempo");
    rig.set("Tempo in beats per minute", 150.0);
    let (master, track) = rig.beats_per_second();
    assert_close(master, 2.5);
    assert_close(track, 2.5);
    Ok(())
}

#[test]
fn ticking_own_tempo_without_a_change_of_the_pattern_reaches_the_audio() -> TestResult {
    let mut rig = Rig::new(one_track())?;
    let before = rig.output.borrow().calls.len();
    rig.click("Track 1 own tempo");
    let calls = rig.output.borrow().calls.clone();
    let sent: Vec<_> = calls
        .iter()
        .skip(before)
        .filter_map(Call::arrangement)
        .collect();
    assert_eq!(sent.len(), 1, "{calls:?}");
    Ok(())
}

// ---- a muted track holds no sound back ------------------------------------

/// A ride with its long "Wash" sound struck once, and `crowd` more tracks that
/// strike the same long sound on every 1/32 note: so dense that they fill the
/// audio's voices many times over.
fn ride_and_crowd(crowd: usize) -> Result<Model, Box<dyn Error>> {
    let mut model = sixteenths(&[]);
    let mut ride =
        TrackRow::from_notation(Instrument::Ride, "X...............", StepChoice::Sixteenth)
            .ok_or("ride")?;
    ride.sound = SoundChoice::builtin(2);
    model.rows.push(ride);
    for _ in 0..crowd {
        let thirty_seconds = StepChoice::Tuplet {
            strokes: 32,
            beats: 1,
        };
        let mut dense =
            TrackRow::from_notation(Instrument::Ride, "x", thirty_seconds).ok_or("dense")?;
        dense.sound = SoundChoice::builtin(2);
        model.rows.push(dense);
    }
    Ok(model)
}

#[test]
fn muting_dense_tracks_while_a_long_sound_rings_does_not_cut_it() -> TestResult {
    // The same ride alone: what is heard when nothing else sounds.
    let mut alone = Rig::new(ride_and_crowd(0)?)?;
    alone.click("Play");
    let reference = alone.render(1.9);

    let mut rig = Rig::new(ride_and_crowd(3)?)?;
    rig.click("Play");
    let mut heard = rig.render(0.3);
    for track in 2..=4 {
        // The tuplet controls and repeat length can wrap onto another line.
        let mute = format!("Track {track} mute");
        rig.harness.get_by_label(&mute).scroll_to_me();
        rig.run();
        rig.click(&mute);
        assert!(row(&rig.harness, track - 1)?.muted);
    }
    let muted_from = heard.len();
    heard.extend(rig.render(1.6));

    // The ride lasts 1.6 s: it is still sounding long after the 0.5 s a cut-off voice would have.
    let tail = reference.get(frames(1.2)..).ok_or("short")?;
    assert!(tail.iter().any(|sample| sample.abs() > 1e-4));
    // Once the volume slide of the mute is over (5 ms), everything heard is the ride, all the way.
    let from = muted_from + frames(0.05);
    for (frame, (now, ride)) in heard.iter().zip(&reference).enumerate().skip(from) {
        assert!(
            (now - ride).abs() < 1e-6,
            "frame {frame}: {now} against {ride}"
        );
    }
    Ok(())
}

#[test]
fn tracks_muted_from_the_start_never_touch_the_long_sound() -> TestResult {
    let mut alone = Rig::new(ride_and_crowd(0)?)?;
    alone.click("Play");
    let reference = alone.render(1.9);

    let mut model = ride_and_crowd(3)?;
    for row in model.rows.iter_mut().skip(1) {
        row.muted = true;
    }
    let mut rig = Rig::new(model)?;
    rig.click("Play");
    let heard = rig.render(1.9);
    assert_eq!(heard, reference);
    Ok(())
}

// ---- how the pattern lines up again ----------------------------------------

/// Whether the window says the pattern realigns only after the next Play.
fn says_after_play(rig: &Rig) -> bool {
    rig.harness.query_by_label_contains(AFTER_PLAY).is_some()
}

/// Whether the window says the pattern realigns at its cycle, as from beat 0.
fn says_cycle(rig: &Rig) -> bool {
    rig.harness.query_by_label_contains("bar").is_some()
        && rig
            .harness
            .query_by_label_contains("Realigns every")
            .is_some()
        && !says_after_play(rig)
}

const AFTER_PLAY: &str = "after the next Play (tempo changed while playing)";

#[test]
fn a_plain_pattern_always_realigns_at_its_cycle() -> TestResult {
    let mut rig = Rig::new(four_tracks())?;
    assert!(says_cycle(&rig));
    rig.click("Play");
    rig.set("Tempo in beats per minute", 133.0);
    assert!(says_cycle(&rig));
    Ok(())
}

#[test]
fn changing_rate_only_moves_the_track_when_the_change_reaches_playback() -> TestResult {
    let mut rig = Rig::new(four_tracks())?;
    rig.click("Play");
    rig.publish();
    rig.click("Track 1 own tempo");
    rig.publish();
    assert!(says_cycle(&rig)); // Same rate, same phase.
    rig.set("Track 1 own tempo BPM", 90.0);
    assert!(says_cycle(&rig));
    rig.click("Undo");
    rig.publish();
    assert!(says_cycle(&rig));
    rig.click("Redo");
    rig.publish();
    assert!(says_after_play(&rig));
    // Stopping does not line the tracks up again; starting from beat 0 does.
    rig.click("Stop");
    assert!(says_after_play(&rig));
    rig.click("Play");
    rig.publish();
    assert!(says_cycle(&rig));
    Ok(())
}

#[test]
fn the_master_tempo_while_playing_matters_only_with_an_own_tempo_track() -> TestResult {
    let mut rig = Rig::new(four_tracks())?;
    // Own tempo set while stopped: nothing is out of step before Play.
    rig.click("Track 1 own tempo");
    rig.set("Track 1 own tempo BPM", 80.0);
    assert!(says_cycle(&rig));
    rig.set("Tempo in beats per minute", 120.0);
    assert!(says_cycle(&rig));
    rig.click("Play");
    assert!(says_cycle(&rig));
    // While playing, the master tempo moves the other tracks against the own-tempo one.
    rig.publish();
    rig.set("Tempo in beats per minute", 140.0);
    rig.publish();
    assert!(says_after_play(&rig));
    Ok(())
}

#[test]
fn changing_an_own_tempo_while_playing_says_so_too() -> TestResult {
    let mut rig = Rig::new(four_tracks())?;
    rig.click("Track 1 own tempo");
    rig.click("Play");
    assert!(says_cycle(&rig));
    rig.publish();
    rig.set("Track 1 own tempo BPM", 90.0);
    rig.publish();
    assert!(says_after_play(&rig));
    Ok(())
}

#[test]
fn taking_the_own_tempo_of_the_last_track_away_lines_everything_up_again() -> TestResult {
    let mut rig = Rig::new(four_tracks())?;
    rig.click("Play");
    rig.publish();
    rig.click("Track 1 own tempo");
    rig.set("Track 1 own tempo BPM", 90.0);
    rig.publish();
    assert!(says_after_play(&rig));
    rig.output.borrow_mut().queue = fake::Queue::Full(100);
    rig.click("Track 1 own tempo");
    assert!(says_after_play(&rig));
    rig.output.borrow_mut().queue = fake::Queue::Open;
    rig.run();
    assert!(says_after_play(&rig)); // accepted but not yet heard
    rig.publish();
    assert!(says_cycle(&rig));
    // A second independent track keeps its own phase through the rejoin.
    rig.click("Track 1 own tempo");
    rig.click("Track 2 own tempo");
    rig.set("Track 2 own tempo BPM", 80.0);
    rig.publish();
    rig.click("Track 1 own tempo");
    rig.publish();
    assert!(says_after_play(&rig));
    rig.click("Track 2 own tempo");
    rig.publish();
    assert!(says_cycle(&rig));
    Ok(())
}

// ---- the layout the audio is given ------------------------------------------

/// `base` with the own tempos given for its first rows.
fn with_own_tempos(base: &Model, own: &[Option<u16>]) -> Result<Model, Box<dyn Error>> {
    let mut model = base.clone();
    for (index, bpm) in own.iter().enumerate() {
        model.set_own_bpm(index, bpm.map(Tempo::new).transpose()?);
    }
    Ok(model)
}

// ---- moving a track while playing ---------------------------------------------

#[test]
fn moving_a_track_while_playing_changes_nothing_that_is_heard_and_keeps_every_clock() -> TestResult
{
    // Three speeds: the master, and two tracks on clocks of their own.
    let model = with_own_tempos(&four_tracks(), &[Some(80), None, Some(130)])?;
    let second = syzygy_document::fixtures::row(&model, 1)?.id;
    let mut moved = Rig::new(model.clone())?;
    let mut steady = Rig::new(model)?;
    for rig in [&mut moved, &mut steady] {
        rig.click("Play");
        let _ = rig.render(1.3);
    }
    let before = [0, 1, 2, 3].map(|slot| moved.sequencer.track_position_beats_f64(slot));

    // The first track goes down one place, by its handle's arrow key.
    moved.harness.get_by_label("Track 1 handle").focus();
    moved.run();
    moved.harness.key_press(egui::Key::ArrowDown);
    moved.run();
    assert_eq!(row(&moved.harness, 0)?.id, second);
    // Every clock went with its track.
    for (slot, was) in [1, 0, 2, 3].into_iter().enumerate() {
        let now = moved.sequencer.track_position_beats_f64(slot);
        let then = before.get(was).ok_or("no such track")?;
        assert_close(now, *then);
    }
    // The pattern still realigns at its cycle, as from beat 0.
    assert!(says_cycle(&moved));
    // And what is heard is what would have been heard.
    let (kept, reordered) = (steady.render(3.0), moved.render(3.0));
    assert!(kept.iter().any(|sample| sample.abs() > 1e-3));
    for (frame, (a, b)) in kept.iter().zip(&reordered).enumerate() {
        assert!((a - b).abs() < 1e-5, "frame {frame}: {a} against {b}");
    }
    Ok(())
}

#[test]
fn the_straight_grid_hint_follows_the_tracks_actual_timing() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let shuffle = Swing::Sixteenth(SwingAmount::TRIPLET);
    let mut model = sixteenths(&[(Instrument::Ride, "Xx")]);
    model.swing = shuffle;
    let mut rig = Rig::new(model)?;
    let four = StepChoice::Tuplet {
        strokes: 4,
        beats: 1,
    };
    for (step, own, hint) in [
        (StepChoice::Quarter, None, true),
        (StepChoice::Eighth, None, true),
        (StepChoice::Eighth, Some(Swing::Straight), false),
        (
            StepChoice::Eighth,
            Some(Swing::Eighth(SwingAmount::DEFAULT)),
            false,
        ),
        (StepChoice::EighthTriplet, Some(shuffle), true),
        (four, Some(shuffle), true),
        (StepChoice::Sixteenth, Some(shuffle), false),
        (four, None, true),
        (StepChoice::Sixteenth, None, false),
    ] {
        let track = rig
            .harness
            .state_mut()
            .model
            .rows
            .first_mut()
            .ok_or("ride")?;
        track.step = step;
        track.swing = own;
        rig.run();
        assert_eq!(
            rig.harness
                .query_by_label("Straight on this grid")
                .is_some(),
            hint,
            "{step:?} {own:?}"
        );
        assert_eq!(row(&rig.harness, 0)?.swing, own);
        assert_eq!(rig.harness.state().model.swing, shuffle);
    }
    Ok(())
}

#[test]
fn swing_follows_the_pattern_until_overridden_and_undo_restores_the_link() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut rig = Rig::new(sixteenths(&[
        (Instrument::Kick, ".X.."),
        (Instrument::Snare, "...."),
    ]))?;
    let changes = |rig: &Rig| {
        rig.output
            .borrow()
            .calls
            .iter()
            .filter_map(Call::arrangement)
            .count()
    };
    let before = changes(&rig);
    rig.click("Track 2 swing");
    rig.click("Straight (50%)");
    assert_eq!(row(&rig.harness, 1)?.swing, Some(Swing::Straight));
    assert_eq!(changes(&rig), before);
    rig.click("Pattern swing");
    rig.click("1/16 swing");
    assert_eq!(changes(&rig), before + 1);
    rig.set("Pattern swing percentage", 65.0);
    let global = Swing::Sixteenth(SwingAmount::new(65).ok_or("amount")?);
    assert_eq!(rig.harness.state().model.swing, global);
    rig.click("Play");
    let audio = rig.render(0.25);
    assert_eq!(
        rig.sequencer
            .track_clocks(std::time::Duration::ZERO)
            .next()
            .ok_or("clock")?
            .step
            .swing(),
        global
    );
    assert_eq!(
        rig.sequencer
            .track_clocks(std::time::Duration::ZERO)
            .nth(1)
            .ok_or("clock")?
            .step
            .swing(),
        Swing::Straight
    );
    // 100 bpm at 8 kHz, half a beat is 2400 frames. No earlier sound.
    assert!(audio.iter().take(1_560).all(|s| *s == 0.0));
    assert!(audio.iter().skip(1_560).any(|s| *s != 0.0));
    rig.click("Track 1 swing");
    rig.click("1/8 shuffle · triplet feel (2:1)");
    assert_eq!(
        row(&rig.harness, 0)?.swing,
        Some(Swing::Eighth(SwingAmount::TRIPLET))
    );
    assert_eq!(
        rig.sequencer
            .track_clocks(std::time::Duration::ZERO)
            .next()
            .ok_or("clock")?
            .step
            .swing(),
        global
    );
    rig.render(0.4);
    assert_eq!(
        rig.sequencer
            .track_clocks(std::time::Duration::ZERO)
            .next()
            .ok_or("clock")?
            .step
            .swing(),
        Swing::Eighth(SwingAmount::TRIPLET)
    );
    rig.click("Stop");
    rig.click("Undo");
    assert_eq!(row(&rig.harness, 0)?.swing, None);
    rig.click("Redo");
    assert_eq!(
        row(&rig.harness, 0)?.swing,
        Some(Swing::Eighth(SwingAmount::TRIPLET))
    );
    rig.click("Track 1 swing");
    rig.click("Follow pattern");
    assert_eq!(row(&rig.harness, 0)?.swing, None);
    rig.click("Play");
    assert_eq!(
        rig.sequencer
            .track_clocks(std::time::Duration::ZERO)
            .next()
            .ok_or("clock")?
            .step
            .swing(),
        global
    );
    Ok(())
}

#[test]
fn swing_retries_only_the_last_edit_until_the_queue_accepts_it() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut rig = Rig::new(one_track())?;
    let before = rig.heard;
    rig.output.borrow_mut().queue = fake::Queue::Full(1000);
    rig.click("Pattern swing");
    rig.click("1/8 swing");
    rig.set("Pattern swing percentage", 75.0);
    rig.click("Track 1 swing");
    rig.click("1/16 shuffle · triplet feel (2:1)");
    assert_eq!(rig.heard, before);
    rig.output.borrow_mut().queue = fake::Queue::Open;
    rig.run();
    rig.run();
    let calls = rig.output.borrow();
    let edits = calls
        .calls
        .iter()
        .skip(before)
        .filter_map(Call::arrangement)
        .collect::<Vec<_>>();
    assert_eq!(edits.len(), 1);
    let track = edits
        .first()
        .ok_or("missing edit")?
        .pattern()
        .tracks
        .first()
        .ok_or("track")?;
    assert_eq!(track.step.swing(), Swing::Sixteenth(SwingAmount::TRIPLET));
    Ok(())
}

#[test]
fn swing_percentages_can_be_typed_and_dragged_on_an_independent_track() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut rig = Rig::new(one_track())?;
    rig.click("Track 1 swing");
    rig.click("1/8 swing");
    let name = "Track 1 swing percentage";
    rig.click(name);
    rig.harness.event(egui::Event::Text("75".to_owned()));
    rig.harness.run_steps(2);
    assert_eq!(
        row(&rig.harness, 0)?.swing,
        Some(Swing::Eighth(SwingAmount::DEFAULT))
    );
    rig.harness.key_press(egui::Key::Enter);
    rig.run();
    assert_eq!(
        row(&rig.harness, 0)?.swing,
        Some(Swing::Eighth(SwingAmount::new(75).ok_or("amount")?))
    );
    let mut at = rig.harness.get_by_label(name).rect().center();
    rig.harness.drag_at(at);
    rig.harness.step();
    for _ in 0..20 {
        at.x -= 12.0;
        rig.harness.hover_at(at);
        rig.harness.step();
    }
    rig.harness.drop_at(at);
    rig.run();
    assert_eq!(
        row(&rig.harness, 0)?.swing,
        Some(Swing::Eighth(SwingAmount::new(51).ok_or("amount")?))
    );
    assert_eq!(rig.harness.state().model.swing, Swing::Straight);
    Ok(())
}

#[test]
fn swing_moves_with_the_track_while_the_audio_queue_is_full() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, ".X"), (Instrument::Snare, "..")]);
    for track in &mut model.rows {
        track.step = StepChoice::Eighth;
    }
    model.set_own_bpm(1, Some(Tempo::new(140)?));
    model.rows.first_mut().ok_or("track")?.swing =
        Some(Swing::Eighth(SwingAmount::new(75).ok_or("swing")?));
    let mut rig = Rig::new(model)?;
    rig.click("Play");
    let opening = rig.render(0.36);
    assert!(opening.iter().all(|sample| *sample == 0.0));
    // The device is still publishing the old order at 0.6 beats.
    rig.publish_clocks();
    let heads = |rig: &Rig| -> Result<_, Box<dyn Error>> {
        let app = rig.harness.state();
        let heard = app.heard_position().ok_or("output")?;
        Ok(app
            .model
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| heard.playhead_step(i, row))
            .collect::<Vec<_>>())
    };
    assert_eq!(heads(&rig)?, [0, 1]);
    let before = rig.heard;
    rig.output.borrow_mut().queue = fake::Queue::Full(1000);
    rig.harness.state_mut().model.move_row(0, 1);
    rig.run();
    assert_eq!(rig.heard, before);
    assert_eq!(heads(&rig)?, [1, 0]);
    rig.output.borrow_mut().queue = fake::Queue::Open;
    rig.run();
    assert!(rig.heard > before);
    assert_eq!(heads(&rig)?, [1, 0]);
    rig.publish_clocks();
    assert_eq!(heads(&rig)?, [1, 0]);
    // The kick survives the move and starts at 0.75 beats, 720 frames away.
    let audio = rig.render(0.15);
    assert!(audio.iter().take(720).all(|s| *s == 0.0));
    assert!(audio.iter().skip(720).any(|s| *s != 0.0));
    Ok(())
}

#[test]
fn a_swing_edit_that_misses_a_beat_waits_for_the_next_one() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut rig = Rig::new(sixteenths(&[(Instrument::HiHat, ".X..")]))?;
    rig.click("Play");
    // At 100 BPM the beat at 0.6 seconds passes while the queue is full.
    rig.render(0.45);
    let before = rig.heard;
    rig.output.borrow_mut().queue = fake::Queue::Full(1000);
    rig.click("Pattern swing");
    rig.click("1/16 shuffle · triplet feel (2:1)");
    rig.render(0.2);
    assert_eq!(rig.heard, before);
    rig.output.borrow_mut().queue = fake::Queue::Open;
    rig.run();
    assert_eq!(rig.heard, before + 1);
    // The step at 0.75 seconds is still straight. After the following
    // beat at 1.2 seconds, triplet swing puts the stroke at 1.4 seconds.
    let straight = rig.render(0.55);
    assert!(straight.iter().take(800).all(|s| *s == 0.0));
    assert!(straight.iter().skip(800).take(200).any(|s| *s != 0.0));
    let swung = rig.render(0.25);
    assert_eq!(
        rig.sequencer
            .track_clocks(std::time::Duration::ZERO)
            .next()
            .ok_or("clock")?
            .step
            .swing(),
        Swing::Sixteenth(SwingAmount::TRIPLET)
    );
    assert!(swung.iter().take(1_600).all(|s| *s == 0.0));
    assert!(swung.iter().skip(1_600).any(|s| *s != 0.0));
    Ok(())
}

#[test]
fn the_swing_amount_survives_changing_the_subdivision() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut rig = Rig::new(one_track())?;
    for (name, first, second) in [
        ("Pattern swing", "1/8 swing", "1/16 swing"),
        ("Track 1 swing", "1/16 swing", "1/8 swing"),
    ] {
        rig.click(name);
        rig.click(first);
        rig.set(&format!("{name} percentage"), 71.0);
        rig.click(name);
        rig.click(second);
    }
    let amount = SwingAmount::new(71).ok_or("amount")?;
    let model = &rig.harness.state().model;
    assert_eq!(model.swing, Swing::Sixteenth(amount));
    assert_eq!(
        model.rows.first().ok_or("track")?.swing,
        Some(Swing::Eighth(amount))
    );
    Ok(())
}

#[test]
fn undoing_removal_before_the_next_buffer_keeps_the_sounding_swing() -> TestResult {
    let mut model = sixteenths(&[(Instrument::Kick, ".X"), (Instrument::Snare, "..")]);
    for track in &mut model.rows {
        track.step = StepChoice::Eighth;
    }
    let mut rig = Rig::new(model)?;
    rig.click("Play");
    rig.render(0.315);
    rig.click("Pattern swing");
    rig.click("1/8 shuffle · triplet feel (2:1)");
    rig.render(0.035);
    let id = row(&rig.harness, 0)?.id;
    let before = rig
        .sequencer
        .track_clocks(std::time::Duration::ZERO)
        .next()
        .ok_or("timing")?;
    rig.click("Remove track 1");
    rig.click("Undo");
    assert_eq!(row(&rig.harness, 0)?.id, id);
    let after = rig
        .sequencer
        .track_clocks(std::time::Duration::ZERO)
        .next()
        .ok_or("timing")?;
    assert_eq!(before, after);
    Ok(())
}

#[test]
fn a_whole_cell_offset_leaves_both_playheads_in_phase() -> TestResult {
    for (own, cell, expected) in [
        (180, "X...", true),
        (240, "X....", true),
        (240, "X...", false),
    ] {
        let mut model = sixteenths(&[(Instrument::Kick, cell), (Instrument::Snare, cell)]);
        model.bpm = Tempo::new(120)?;
        model.set_own_bpm(0, Some(Tempo::new(own)?));
        let mut rig = Rig::new(model)?;
        rig.click("Play");
        rig.render(0.5);
        rig.set("Track 1 own tempo BPM", 120.0);
        rig.publish();
        let pos = rig.harness.state().heard_position().ok_or("no position")?;
        let left = pos.playhead_step(0, row(&rig.harness, 0)?);
        let right = pos.playhead_step(1, row(&rig.harness, 1)?);
        assert_eq!(left != right, expected);
        assert_eq!(
            says_after_play(&rig),
            expected,
            "{own} -> 120, {cell}: local {}, master {}, steps {left} vs {right}",
            pos.of_track(0),
            pos.beats
        );
    }
    Ok(())
}

#[test]
fn the_playhead_wraps_at_the_length_heard_during_a_live_edit() -> TestResult {
    use std::time::Duration;
    use syzygy_engine::{Swing, SwingAmount};

    // At 120 bpm the first step of the next cell is at 500 ms, or
    // 400 ms for three swung steps. The removed fourth step is at 375 ms.
    let swung = Swing::Sixteenth(SwingAmount::DEFAULT);
    // When the queue opens 80 ms later, the short swung step has
    // finished (105 ms since the hit). A straight step lasts 125 ms.
    for (cell, swing, hit_ms, button, immediate, delayed) in [
        ("X...", Swing::Straight, 500, "longer", (0, 4), (0, 4)),
        ("X..", swung, 400, "longer", (0, 3), (1, 0)),
        ("...X", Swing::Straight, 375, "shorter", (3, 0), (3, 0)),
    ] {
        for waiting in [false, true] {
            let mut model = sixteenths(&[(Instrument::Kick, cell)]);
            model.bpm = Tempo::new(120)?;
            model.swing = swing;
            let mut rig = Rig::new(model)?;
            rig.click("Play");
            rig.render(f64::from(hit_ms + 25) / 1000.0);
            let delay = Duration::from_millis(100);
            let head = |rig: &Rig| -> Result<_, Box<dyn Error>> {
                let at = rig.harness.state().heard_position().ok_or("position")?;
                Ok(at.playhead_step(0, row(&rig.harness, 0)?))
            };
            rig.publish_at(delay);
            let before = rig.heard;
            if waiting {
                rig.output.borrow_mut().queue = fake::Queue::Full(1000);
            }
            rig.click(&format!("Track 1 {button} cell"));
            assert_eq!(rig.heard == before, waiting);

            // The stroke is 5 ms old at the listener. If its square was
            // removed, its old index matches none of the remaining squares.
            rig.render(0.080);
            rig.publish_at(delay);
            assert_eq!(head(&rig)?, immediate.0, "{cell}, waiting={waiting}");
            rig.run();
            let (_, boxes) = super::ui_tests::painted(&rig.harness);
            let highlight = syzygy::theme::playhead_ring(egui::Theme::Dark);
            assert_eq!(
                boxes.iter().filter(|b| b.stroke == highlight).count(),
                usize::from(button == "longer")
            );
            if waiting {
                rig.output.borrow_mut().queue = fake::Queue::Open;
                rig.run();
                assert_eq!(head(&rig)?, immediate.0);
            }
            let edits = rig
                .output
                .borrow()
                .calls
                .iter()
                .skip(before)
                .filter_map(Call::arrangement)
                .count();
            assert_eq!(edits, 1);
            // The immediate edit has already travelled 80 of the 100 ms.
            let (left, (old, new)) = if waiting {
                (0.100, delayed)
            } else {
                (0.020, immediate)
            };
            rig.publish_at(delay);
            let until = Duration::from_secs_f64(left);
            assert_eq!(rig.output.borrow().grid_change, Some(until));
            // Let the first recheck after acceptance expire. Only the
            // queued short swung step ends before the new repeat arrives.
            fake::advance(&rig.host, super::redraw::FRAME_INTERVAL);
            rig.run();
            let next = if waiting && swing == swung {
                Duration::from_millis(95)
            } else {
                until
            };
            assert_eq!(super::ui_tests::repaint_delay(&rig.harness), Some(next));
            rig.sequencer.render(&mut vec![0.0; frames(left) - 1]);
            rig.publish_at(delay);
            assert_eq!(
                rig.output.borrow().grid_change,
                Some(Duration::from_micros(125))
            );
            assert_eq!(head(&rig)?, old);
            rig.sequencer.render(&mut [0.0]);
            rig.publish_at(delay);
            assert_eq!(rig.output.borrow().grid_change, None);
            assert_eq!(head(&rig)?, new);
        }
    }
    Ok(())
}

#[test]
fn the_overview_wraps_with_the_first_audible_frame_of_a_swung_repeat() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};

    let mut model = sixteenths(&[(Instrument::Kick, "X.")]);
    model.bpm = Tempo::new(117)?;
    model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    let mut rig = Rig::new(model)?;
    rig.click("Play");

    // Half a beat is 2051.28 frames. The first stroke of the repeat
    // sounds on frame 2051, while the master is still short of half a beat.
    for (frames, step) in [(2050, 1), (1, 0)] {
        rig.sequencer.render(&mut vec![0.0; frames]);
        rig.publish_clocks();
        rig.run();
        let app = rig.harness.state();
        let heard = app.heard_position().ok_or("no position")?;
        assert!(heard.beats < 0.5);
        assert_eq!(heard.playhead_step(0, row(&rig.harness, 0)?), step);
        assert_eq!(app.overview.playhead(&heard), Some(heard.of_track(0)));
    }
    Ok(())
}

fn long_file(dir: &std::path::Path) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let wav = dir.join("long.wav");
    let mut writer = hound::WavWriter::create(
        &wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    for _ in 0..RATE {
        writer.write_sample(16384_i16)?;
    }
    writer.finalize()?;
    Ok(wav)
}

#[test]
fn undo_before_a_removal_is_accepted_keeps_the_ringing_file() -> TestResult {
    let dir = tempfile::tempdir()?;
    let wav = long_file(dir.path())?;
    let mut model = sixteenths(&[(Instrument::Kick, "X..."), (Instrument::Snare, "....")]);
    model.set_sound(0, SoundChoice::file(wav));
    let mut rig = Rig::new(model)?;
    rig.click("Play");
    assert!(rig.render(0.03).iter().all(|sample| *sample > 0.0));
    let before = rig.heard;
    rig.output.borrow_mut().queue = fake::Queue::Full(100);
    rig.click("Remove track 1");
    assert_eq!(rig.heard, before);
    assert_eq!(rig.harness.state().model.rows.len(), 1);
    // Export has no reason to refresh a removed track's file.
    std::fs::write(dir.path().join("long.wav"), b"no longer the same file")?;
    super::test_support::answer(&rig.host, dir.path().join("take.wav"));
    let ctx = rig.harness.ctx.clone();
    rig.harness
        .state_mut()
        .request_export(crate::menu::Export::Wav, &ctx);
    assert!(rig.harness.state().export.is_some());
    assert_eq!(rig.harness.state().library.reads(), 1);
    fake::run_jobs(&rig.host);
    rig.click("Undo");
    assert_eq!(rig.heard, before);
    assert_eq!(rig.harness.state().model.rows.len(), 2);
    rig.output.borrow_mut().queue = fake::Queue::Open;
    rig.harness.step();
    rig.run();
    let samples = rig.render(0.1);
    assert_eq!(samples.iter().filter(|x| **x > 0.0).count(), 800);
    assert_eq!(rig.harness.state().library.reads(), 1);
    rig.click("Remove track 1");
    assert_eq!(rig.harness.state().library.cached_files(), 0);
    Ok(())
}

#[test]
fn files_kept_only_for_a_refused_removal_leave_with_the_device() -> TestResult {
    let dir = tempfile::tempdir()?;
    let wav = long_file(dir.path())?;
    for hidden in [true, false] {
        let mut model = sixteenths(&[(Instrument::Kick, "X..."), (Instrument::Snare, "....")]);
        model.set_sound(0, SoundChoice::file(wav.clone()));
        let mut rig = Rig::new(model)?;
        assert_eq!(rig.harness.state().library.cached_files(), 1);
        rig.output.borrow_mut().queue = fake::Queue::Full(100);
        rig.click("Remove track 1");
        assert_eq!(rig.harness.state().library.cached_files(), 1);
        rig.output.borrow_mut().failed = true;
        if hidden {
            let _ = rig
                .harness
                .ctx
                .clone()
                .run_logic(&egui::RawInput::default(), |ctx| {
                    eframe::App::logic(
                        rig.harness.state_mut(),
                        ctx,
                        &mut eframe::Frame::_new_kittest(),
                    );
                });
        } else {
            rig.harness.step();
        }
        assert_eq!(rig.harness.state().library.cached_files(), 0);
    }
    Ok(())
}
