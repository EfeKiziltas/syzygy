//! Stand-ins for the machine, so the window can be tested without a sound
//! card, a file dialog or waiting: a recording sound output and a host that
//! gives scripted answers and a clock the test moves by hand.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use syzygy_audio::{Arrangement, Metronome, StripSettings, Transport};
use syzygy_document::model::{Position, TrackTiming};
use syzygy_engine::{Step, Tempo};
use syzygy_player::AudioError;

use crate::host::{AudioOutput, FileRequest, Host, Suggestion};

/// One command the window sent to the sound output.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Play,
    Stop,
    Tempo(u16),
    Arrangement(Arrangement),
    OpenPattern(Arrangement, u16, StripSettings),
    Master(StripSettings),
    TrackStrip(usize, StripSettings),
    Strike(usize, Step),
    Metronome(Option<Metronome>),
    Click,
}

impl Call {
    /// The tracks sent on an edit or Open.
    pub fn arrangement(&self) -> Option<&Arrangement> {
        if let Self::Arrangement(arrangement) | Self::OpenPattern(arrangement, ..) = self {
            Some(arrangement)
        } else {
            None
        }
    }
}

/// How the fake output answers commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queue {
    /// Every command is accepted.
    Open,
    /// The next this many commands are refused as if the audio thread were behind.
    Full(usize),
    /// The next this many commands are accepted, and the one after them is refused.
    FullAfter(usize),
    /// Every command fails with a real audio error.
    Broken,
}

/// A cell as published by the test device before any later edit.
pub fn cell(row: &syzygy_document::model::TrackRow) -> (syzygy_audio::TrackId, NonZeroUsize) {
    (syzygy_audio::TrackId(row.id.get()), row.cell.len())
}

/// What the fake sound output was told and what it will say about itself.
#[derive(Debug)]
pub struct OutputState {
    /// The commands that were accepted, in order.
    pub calls: Vec<Call>,
    pub transport: Transport,
    /// What the transport is once it was asked for, as when the first buffer is
    /// played in the middle of a frame.
    pub then: Option<Transport>,
    pub position: f64,
    /// Where the last Play began: 0, or before that by the count-in.
    pub start: f64,
    /// Bar the fake listener last heard. Tests can advance to the next click.
    pub count_bar: Option<syzygy_engine::BeatsPerBar>,
    pub cells: Vec<(syzygy_audio::TrackId, NonZeroUsize)>,
    pub tempo: Tempo,
    pub track_tempos: Vec<Tempo>,
    pub steps: Vec<syzygy_engine::StepDuration>,
    /// The position of each track on its own clock; a track without an entry is at `position`.
    pub track_positions: Vec<f64>,
    /// The sequencer decides phase before playhead rounding, by track identity.
    pub shifted: Vec<syzygy_audio::TrackId>,
    /// How often the positions are published; `None` is not known yet.
    pub buffer: Option<Duration>,
    /// The device was lost.
    pub failed: bool,
    pub sample_rate: u32,
    /// What the output reports as its latency; `None` is not known yet.
    pub latency: Option<Duration>,
    /// Overruns reported by this device.
    pub overruns: u64,
    pub cached: bool,
    pub grid_change: Option<Duration>,
    pub queue: Queue,
}

/// A fake output that is shared with the test, which reads and changes its state.
pub type SharedOutput = Rc<RefCell<OutputState>>;

/// A new fake output at 44.1 kHz that accepts everything.
pub fn output() -> SharedOutput {
    Rc::new(RefCell::new(OutputState {
        calls: Vec::new(),
        transport: Transport::Stopped,
        then: None,
        position: 0.0,
        start: 0.0,
        count_bar: None,
        cells: Vec::new(),
        tempo: Tempo::clamped(100),
        track_tempos: Vec::new(),
        steps: Vec::new(),
        track_positions: Vec::new(),
        shifted: Vec::new(),
        buffer: None,
        failed: false,
        sample_rate: 44_100,
        latency: None,
        overruns: 0,
        cached: false,
        grid_change: None,
        queue: Queue::Open,
    }))
}

/// The window's end of a [`SharedOutput`].
pub struct FakeOutput(SharedOutput);

impl FakeOutput {
    fn accept(&self, call: Call) -> Result<(), AudioError> {
        let mut state = self.0.borrow_mut();
        match state.queue {
            Queue::Open => {
                state.calls.push(call);
                Ok(())
            }
            Queue::Full(refused) => {
                state.queue = if refused <= 1 {
                    Queue::Open
                } else {
                    Queue::Full(refused - 1)
                };
                Err(AudioError::QueueFull)
            }
            Queue::FullAfter(0) => {
                state.queue = Queue::Open;
                Err(AudioError::QueueFull)
            }
            Queue::FullAfter(accepted) => {
                state.queue = Queue::FullAfter(accepted - 1);
                state.calls.push(call);
                Ok(())
            }
            Queue::Broken => Err(AudioError::NoOutputDevice),
        }
    }
}

impl AudioOutput for FakeOutput {
    fn play(&mut self) -> Result<(), AudioError> {
        self.accept(Call::Play)
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        self.accept(Call::Stop)
    }
    fn set_tempo(&mut self, tempo: Tempo) -> Result<(), AudioError> {
        self.accept(Call::Tempo(tempo.bpm()))
    }
    fn open_pattern(
        &mut self,
        arrangement: Arrangement,
        tempo: Tempo,
        master: StripSettings,
    ) -> Result<(), AudioError> {
        self.accept(Call::OpenPattern(arrangement, tempo.bpm(), master))
    }
    fn set_arrangement(&mut self, arrangement: Arrangement) -> Result<(), AudioError> {
        self.accept(Call::Arrangement(arrangement))
    }
    fn set_master(&mut self, settings: StripSettings) -> Result<(), AudioError> {
        self.accept(Call::Master(settings))
    }
    fn set_track_strip(&mut self, track: usize, settings: StripSettings) -> Result<(), AudioError> {
        self.accept(Call::TrackStrip(track, settings))
    }
    fn strike(&mut self, track: usize, step: Step) -> Result<(), AudioError> {
        self.accept(Call::Strike(track, step))
    }
    fn set_metronome(&mut self, metronome: Option<Metronome>) -> Result<(), AudioError> {
        let bar = metronome.as_ref().map(Metronome::beats_per_bar);
        self.accept(Call::Metronome(metronome))?;
        let mut state = self.0.borrow_mut();
        if state.transport == Transport::Stopped {
            state.count_bar = bar;
        }
        Ok(())
    }
    fn click(&mut self) -> Result<(), AudioError> {
        self.accept(Call::Click)
    }
    fn playback(&self) -> syzygy_player::Playback {
        let state = self.0.borrow();
        // The test device supplies a single steady clock per track. Like a
        // real device it reports the audible instant to the window.
        let raw = Position {
            start: state.start,
            tracks: std::array::from_fn(|i| {
                state
                    .track_positions
                    .get(i)
                    .copied()
                    .unwrap_or(state.position)
            }),
            timing: std::array::from_fn(|i| {
                let &(_, cell_len) = state.cells.get(i)?;
                Some(TrackTiming {
                    cell_len,
                    tempo: state.track_tempos.get(i).copied().unwrap_or(state.tempo),
                    step: state
                        .steps
                        .get(i)
                        .copied()
                        .unwrap_or(syzygy_engine::StepDuration::EIGHTH),
                })
            }),
            ..Position::steady(state.position)
        };
        let heard = raw.delayed(state.latency.unwrap_or_default(), state.tempo, &[]);
        syzygy_player::Playback {
            count_bar: state.count_bar,
            beats: heard.beats,
            start: state.start,
            latency: state.latency,
            grid_change: state.grid_change,
            cached: state.cached,
            tempo: state.tempo,
            tracks: std::array::from_fn(|i| {
                let timing = heard.timing.get(i).copied().flatten()?;
                let &(id, _) = state.cells.get(i)?;
                Some(syzygy_player::TrackPosition {
                    cell_len: timing.cell_len,
                    shifted: !heard.is_counting_in() && state.shifted.contains(&id),
                    id,
                    beats: heard.of_track(i),
                    tempo: timing.tempo,
                    step: timing.step,
                })
            }),
        }
    }
    fn buffer_duration(&self) -> Option<Duration> {
        self.0.borrow().buffer
    }
    fn transport(&self) -> Transport {
        let mut state = self.0.borrow_mut();
        let asked = state.transport;
        state.transport = state.then.take().unwrap_or(asked);
        asked
    }
    fn has_failed(&self) -> bool {
        self.0.borrow().failed
    }
    fn output_latency(&self) -> Option<Duration> {
        self.0.borrow().latency
    }
    fn overruns(&self) -> u64 {
        self.0.borrow().overruns
    }
    fn sample_rate(&self) -> u32 {
        self.0.borrow().sample_rate
    }
}

/// Control when the window sees a result, including failure to start.
#[derive(Clone)]
pub enum SynthesisMode {
    Immediate,
    Delayed(eframe::egui::Context),
    Disconnected,
}

/// What the fake host was asked and what it will answer.
pub struct HostState {
    /// The answers to the next attempts to open the sound output, oldest
    /// first. When they run out, opening fails with "no audio output device
    /// available".
    pub outputs: VecDeque<Result<SharedOutput, String>>,
    /// The tempo of every attempt to open the sound output.
    pub open_attempts: Vec<u16>,
    /// The answers to the next questions for a file, oldest first. When they
    /// run out, the user cancels.
    pub answers: VecDeque<PathBuf>,
    /// Every file the window asked for.
    pub asked: Vec<FileRequest>,
    /// A sound output to look at whenever a file is asked for, if the test
    /// wants to know what it had been told by then.
    pub watched: Option<SharedOutput>,
    /// What the watched output had been told at each of those questions.
    pub heard_when_asked: Vec<Vec<Call>>,
    /// What was proposed with each of those questions.
    pub suggested: Vec<Suggestion>,
    /// What the clock says; tests move it forward.
    pub clock: Instant,
    /// The folder for the app's own files, if the test wants one.
    pub data_folder: Option<PathBuf>,
    /// The jobs that were handed over to run on another thread, oldest first.
    /// A test runs them when it wants to, or never.
    pub jobs: Vec<syzygy::background::Job>,
    /// A worker finishing while the window waits for a file choice.
    pub during_picker: Option<syzygy::background::Job>,
    pub synthesis: SynthesisMode,
}

/// A fake host that is shared with the test.
pub type SharedHost = Rc<RefCell<HostState>>;

/// A new fake host with the given answers for opening the sound output.
pub fn host(outputs: impl IntoIterator<Item = Result<SharedOutput, String>>) -> SharedHost {
    Rc::new(RefCell::new(HostState {
        outputs: outputs.into_iter().collect(),
        open_attempts: Vec::new(),
        answers: VecDeque::new(),
        asked: Vec::new(),
        watched: None,
        heard_when_asked: Vec::new(),
        suggested: Vec::new(),
        clock: Instant::now(),
        data_folder: None,
        jobs: Vec::new(),
        during_picker: None,
        synthesis: SynthesisMode::Immediate,
    }))
}

/// Runs every job the window handed over, in order, as the other thread would.
pub fn run_jobs(host: &SharedHost) {
    let jobs = std::mem::take(&mut host.borrow_mut().jobs);
    for job in jobs {
        job();
    }
}

/// Moves the fake host's clock forward.
pub fn advance(host: &SharedHost, by: Duration) {
    let mut state = host.borrow_mut();
    state.clock += by;
}

/// The window's end of a [`SharedHost`].
pub struct FakeHost(pub SharedHost);

impl Host for FakeHost {
    fn open_audio(&mut self, tempo: Tempo) -> Result<Box<dyn AudioOutput>, String> {
        let mut state = self.0.borrow_mut();
        state.open_attempts.push(tempo.bpm());
        match state.outputs.pop_front() {
            Some(Ok(output)) => Ok(Box::new(FakeOutput(output))),
            Some(Err(reason)) => Err(reason),
            None => Err("no audio output device available".to_owned()),
        }
    }

    fn pick_file(&mut self, request: FileRequest, suggestion: &Suggestion) -> Option<PathBuf> {
        let mut state = self.0.borrow_mut();
        state.asked.push(request);
        if let Some(job) = state.during_picker.take() {
            job();
        }
        let heard = state
            .watched
            .as_ref()
            .map(|output| output.borrow().calls.clone());
        state.heard_when_asked.extend(heard);
        state.suggested.push(suggestion.clone());
        state.answers.pop_front()
    }

    fn now(&self) -> Instant {
        self.0.borrow().clock
    }

    fn data_folder(&self) -> Option<PathBuf> {
        self.0.borrow().data_folder.clone()
    }

    fn synthesise(
        &mut self,
        work: syzygy_document::sound_library::Synthesis,
    ) -> syzygy::background::Reply<syzygy_document::sound_library::Prepared> {
        let mode = self.0.borrow().synthesis.clone();
        let ctx = match &mode {
            SynthesisMode::Delayed(ctx) => ctx,
            SynthesisMode::Immediate | SynthesisMode::Disconnected => {
                &eframe::egui::Context::default()
            }
        };
        let (job, reply) = syzygy::background::for_window(ctx, move || work.run());
        match mode {
            SynthesisMode::Immediate => job(),
            SynthesisMode::Delayed(_) => self.spawn(job),
            SynthesisMode::Disconnected => drop(job),
        }
        reply
    }

    fn spawn(&mut self, job: syzygy::background::Job) {
        self.0.borrow_mut().jobs.push(job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempo(bpm: u16) -> Result<Tempo, syzygy_engine::TimeError> {
        Tempo::new(bpm)
    }

    #[test]
    fn the_output_refuses_as_many_commands_as_it_was_told_to()
    -> Result<(), Box<dyn std::error::Error>> {
        let state = output();
        let mut fake = FakeOutput(Rc::clone(&state));
        state.borrow_mut().queue = Queue::Full(2);
        assert!(matches!(fake.play(), Err(AudioError::QueueFull)));
        assert!(matches!(fake.stop(), Err(AudioError::QueueFull)));
        fake.set_tempo(tempo(90)?)?;
        assert_eq!(state.borrow().calls, vec![Call::Tempo(90)]);
        assert_eq!(state.borrow().queue, Queue::Open);
        Ok(())
    }

    #[test]
    fn a_broken_output_fails_every_command() {
        let state = output();
        state.borrow_mut().queue = Queue::Broken;
        let mut fake = FakeOutput(Rc::clone(&state));
        assert!(matches!(fake.play(), Err(AudioError::NoOutputDevice)));
        assert_eq!(state.borrow().calls.len(), 0);
    }

    #[test]
    fn the_host_answers_as_scripted() -> Result<(), Box<dyn std::error::Error>> {
        let state = host([Err("device busy".to_owned())]);
        let mut fake = FakeHost(Rc::clone(&state));
        assert!(matches!(fake.open_audio(tempo(100)?), Err(reason) if reason == "device busy"));
        // Nothing scripted any more.
        assert!(matches!(fake.open_audio(tempo(120)?), Err(reason) if reason.contains("no audio")));
        assert_eq!(state.borrow().open_attempts, vec![100, 120]);
        Ok(())
    }

    #[test]
    fn calls_know_whether_they_hold_an_arrangement() {
        assert!(Call::Play.arrangement().is_none());
        assert!(
            Call::Arrangement(Arrangement::default())
                .arrangement()
                .is_some()
        );
    }

    #[test]
    fn a_track_cannot_be_shifted_while_the_listener_still_hears_the_count()
    -> Result<(), Box<dyn std::error::Error>> {
        let output = output();
        let mut state = output.borrow_mut();
        let id = syzygy_audio::TrackId(1);
        state.transport = Transport::Playing;
        state.start = -4.0;
        state.position = 0.1;
        state.cells = vec![(id, std::num::NonZeroUsize::MIN)];
        state.track_positions = vec![0.1];
        state.tempo = tempo(120)?;
        state.track_tempos = vec![tempo(240)?];
        state.shifted = vec![id];
        state.latency = Some(Duration::from_millis(100));
        drop(state);
        let fake = FakeOutput(Rc::clone(&output));
        let shown = fake.playback();
        assert!(shown.beats < 0.0);
        let shifted =
            |p: syzygy_player::Playback| p.tracks.first().copied().flatten().map(|t| t.shifted);
        assert_eq!(shifted(shown), Some(false));
        output.borrow_mut().latency = None;
        assert_eq!(shifted(fake.playback()), Some(true));
        output.borrow_mut().shifted.clear();
        assert_eq!(shifted(fake.playback()), Some(false));
        Ok(())
    }
}
