use std::any::Any;
use std::cell::Cell;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicU8, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence,
};
use std::time::Duration;

use cpal::{BufferSize, ErrorKind, SampleFormat, SupportedBufferSize};
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use syzygy_audio::{Arrangement, MAX_TRACKS, Metronome, Mixer, StripSettings, TrackId, Transport};
use syzygy_engine::{BeatsPerBar, ExactRatio, Step, StepDuration, Swing, SwingAmount, Tempo};
use thiserror::Error;

/// How many commands can wait for the audio thread, a Stop aside.
const COMMAND_CAPACITY: usize = 64;
/// One more place in the queue, which only a Stop may take.
///
/// A Stop that is refused is sent again by the window, but not while a file
/// dialog keeps the window waiting, and the pattern would play on behind the
/// dialog. So other commands cannot fill the queue against a Stop.
const STOP_RESERVE: usize = 1;
/// How many [`Retired`] things can wait to be dropped on the UI thread.
///
/// The UI empties this queue right before it sends each command that replaces
/// something. Between two of those clear-outs the audio thread can hand back, at
/// most: one thing for a command it had taken off the command queue before the first
/// clear-out and not handed back yet, one for every command that was waiting then
/// (`COMMAND_CAPACITY`), and one for the command the UI sent after it.
/// That is two more than the commands, and with room for them the queue can
/// never be full.
///
/// In a full one the audio thread would have to keep the thing that does
/// not fit, and leave every later command waiting until the UI sends another
/// that replaces something: a Stop would do nothing until the next edit.
const RETIRED_CAPACITY: usize = COMMAND_CAPACITY + 2;
/// Frames rendered at a time; bigger device buffers are processed in chunks.
const SCRATCH_FRAMES: usize = 4096;
/// The device buffer size asked for, in frames: about 5 ms at 48 kHz.
///
/// The default of some devices is several times bigger, which delays every
/// sound by that much.
pub(crate) const REQUESTED_BUFFER_FRAMES: u32 = 256;
/// Called when the audio system reports an error that ends the output, so
/// the creator of a [`Player`] can react at once, for example by repainting.
///
/// Called at most once, on a separate thread. Use it only to wake the
/// caller, which may already have replaced this player.
pub type Notifier = Arc<dyn Fn() + Send + Sync>;

/// Stored in [`Shared::latency_nanos`] until the first callback reports.
const LATENCY_UNKNOWN: u64 = u64::MAX;

/// The buffer size to request from a device that supports `supported`.
///
/// [`REQUESTED_BUFFER_FRAMES`], moved into the supported range when it is
/// known. When the range is not known the request is made as it is, and the
/// caller falls back to the default size if the device refuses it. A range
/// that contradicts itself is not trusted: the default size is used.
pub(crate) fn requested_buffer_size(supported: &SupportedBufferSize) -> BufferSize {
    match *supported {
        SupportedBufferSize::Range { min, max } if min <= max => {
            BufferSize::Fixed(REQUESTED_BUFFER_FRAMES.clamp(min, max))
        }
        SupportedBufferSize::Range { .. } => BufferSize::Default,
        SupportedBufferSize::Unknown => BufferSize::Fixed(REQUESTED_BUFFER_FRAMES),
    }
}

/// Reasons audio playback cannot start or a command cannot be sent.
#[derive(Debug, Error)]
pub enum AudioError {
    /// The system has no default audio output device.
    #[error("no audio output device available")]
    NoOutputDevice,
    /// The output device does not use 32-bit float samples.
    #[error("the output device does not support 32-bit float samples (it uses {0})")]
    UnsupportedFormat(SampleFormat),
    /// The audio thread has too many commands waiting; try again shortly.
    #[error("the audio command queue is full")]
    QueueFull,
    /// The thread that wakes the window on device loss could not start.
    #[error("could not start the audio notifier: {0}")]
    Notifier(#[from] std::io::Error),
    /// The audio system reported an error.
    #[error("audio system error: {0}")]
    Backend(#[from] cpal::Error),
}

/// A request from the UI thread to the audio thread.
enum Command {
    Play,
    Stop,
    SetTempo(Tempo),
    SetTrackStrip(usize, StripSettings),
    SetMaster(StripSettings),
    SetArrangement(Arrangement),
    OpenPattern(Arrangement, Tempo, StripSettings),
    SetMetronome(Option<Metronome>),
    Strike(usize, Step),
    Click,
}

/// What the audio thread is done with. It goes back to the UI thread to be dropped,
/// because the audio thread must not free memory.
#[expect(dead_code, reason = "nobody reads it, it is only to be dropped")]
enum Retired {
    Arrangement(Arrangement),
    Metronome(Metronome),
}

/// The high bit selects sixteenths. Zero is straight and codes
/// below the first valid percentage are reserved for exact ratios.
fn swing_code(swing: Swing) -> u8 {
    let code = |amount| match amount {
        SwingAmount::Percent(p) => p.get(),
        SwingAmount::Exact(ExactRatio::Triplet) => 1,
    };
    match swing {
        Swing::Straight => 0,
        Swing::Eighth(amount) => code(amount),
        Swing::Sixteenth(amount) => code(amount) | 0x80,
    }
}

fn swing_from(code: u8) -> Swing {
    let amount = match code & 0x7f {
        1 => SwingAmount::TRIPLET,
        value => {
            let Some(amount) = SwingAmount::new(value) else {
                return Swing::Straight;
            };
            amount
        }
    };
    if code & 0x80 == 0 {
        Swing::Eighth(amount)
    } else {
        Swing::Sixteenth(amount)
    }
}

/// Fields of one published track. The shared generation protects the
/// complete reading, including the two halves of the nominal step length.
#[derive(Default)]
struct SharedTrack {
    cell_len: AtomicUsize,
    shifted: AtomicBool,
    id: AtomicU64,
    bpm: AtomicU16,
    numerator: AtomicU64,
    denominator: AtomicU64,
    position_bits: AtomicU64,
    audible_bits: AtomicU64,
    swing: AtomicU8,
    four_steps: AtomicBool,
}

impl SharedTrack {
    fn position(&self) -> f64 {
        f64::from_bits(self.position_bits.load(Ordering::Relaxed))
    }

    fn read(&self) -> TrackPosition {
        let step = StepDuration::new(
            self.numerator.load(Ordering::Relaxed),
            self.denominator.load(Ordering::Relaxed),
        );
        // A scaled grid cannot be inferred from its length. Restore the
        // original subdivision before scaling it to the published length.
        let swing = swing_from(self.swing.load(Ordering::Relaxed));
        let grid =
            if self.four_steps.load(Ordering::Relaxed) || matches!(swing, Swing::Sixteenth(_)) {
                StepDuration::SIXTEENTH
            } else {
                StepDuration::EIGHTH
            };
        TrackPosition {
            cell_len: NonZeroUsize::new(self.cell_len.load(Ordering::Relaxed))
                .unwrap_or(NonZeroUsize::MIN),
            shifted: self.shifted.load(Ordering::Relaxed),
            id: TrackId(self.id.load(Ordering::Relaxed)),
            beats: f64::from_bits(self.audible_bits.load(Ordering::Relaxed)),
            tempo: Tempo::clamped(self.bpm.load(Ordering::Relaxed)),
            // A slot can be uninitialised during its first publication.
            // That generation will be discarded by the reader.
            step: grid
                .swung(swing)
                .scaled_to(step.unwrap_or(StepDuration::QUARTER)),
        }
    }
}

/// A device can fail on the rendering thread. Wake a parked thread once
/// so the window's notifier can allocate or take a lock away from it.
struct Failure {
    state: Arc<AtomicU8>,
    worker: Option<std::thread::Thread>,
}

impl Failure {
    const OPEN: u8 = 0;
    const FAILED: u8 = 1;
    const CLOSED: u8 = 2;

    fn new(notifier: Option<Notifier>) -> std::io::Result<Self> {
        let state = Arc::new(AtomicU8::new(Self::OPEN));
        let worker = if let Some(notify) = notifier {
            let status = Arc::clone(&state);
            let wait = move || {
                if Self::wait_for_failure(&status, &mut std::thread::park) {
                    notify();
                }
            };
            let worker = std::thread::Builder::new().spawn(wait)?;
            Some(worker.thread().clone())
        } else {
            None
        };
        Ok(Self { state, worker })
    }

    /// A wake can precede the first park or be spurious. Only the
    /// recorded state decides whether to notify the window.
    fn wait_for_failure(state: &AtomicU8, park: &mut dyn FnMut()) -> bool {
        while state.load(Ordering::Acquire) == Self::OPEN {
            park();
        }
        state.load(Ordering::Acquire) == Self::FAILED
    }

    fn report(&self) {
        if self.state.swap(Self::FAILED, Ordering::Release) == Self::OPEN
            && let Some(worker) = &self.worker
        {
            worker.unpark();
        }
    }

    fn failed(&self) -> bool {
        self.state.load(Ordering::Relaxed) == Self::FAILED
    }
}

impl Drop for Failure {
    fn drop(&mut self) {
        // The worker never owns the stream. Release it even if opening
        // failed before the first callback or the player closed normally.
        if let Some(worker) = &self.worker {
            self.state.store(Self::CLOSED, Ordering::Release);
            worker.unpark();
        }
    }
}

/// Values the audio thread publishes for the UI to read without locking.
pub(crate) struct Shared {
    /// Odd while the single writer publishes a new set of clocks.
    generation: AtomicU64,
    master_bpm: AtomicU16,
    count_bar: AtomicU8,
    tracks: [SharedTrack; MAX_TRACKS],
    /// The `f64` position in beats, stored as its bits.
    position_bits: AtomicU64,
    audible_bits: AtomicU64,
    track_count: AtomicUsize,
    /// First unheard change in frames, zero when there is none.
    grid_frames: AtomicU64,
    /// The `f64` position at which the last Play began, stored as its bits.
    start_bits: AtomicU64,
    audible_start_bits: AtomicU64,
    /// How many frames the last buffer held.
    buffer_frames: AtomicU32,
    /// The [`Transport`], as [`Shared::transport`] reads it.
    transport: AtomicU8,
    /// The audio system reported that the stream can no longer be used.
    failure: Failure,
    /// The output latency in nanoseconds, or [`LATENCY_UNKNOWN`].
    latency_nanos: AtomicU64,
    /// How many times the audio system reported that it ran short of data or time.
    overruns: AtomicU64,
}

impl Shared {
    fn new(failure: Failure) -> Self {
        Self {
            generation: AtomicU64::new(0),
            master_bpm: AtomicU16::new(0),
            count_bar: AtomicU8::new(0),
            tracks: std::array::from_fn(|_| SharedTrack::default()),
            position_bits: AtomicU64::new(0.0_f64.to_bits()),
            audible_bits: AtomicU64::new(0.0_f64.to_bits()),
            track_count: AtomicUsize::new(0),
            grid_frames: AtomicU64::new(0),
            start_bits: AtomicU64::new(0.0_f64.to_bits()),
            audible_start_bits: AtomicU64::new(0.0_f64.to_bits()),
            buffer_frames: AtomicU32::new(0),
            transport: AtomicU8::new(0),
            failure,
            latency_nanos: AtomicU64::new(LATENCY_UNKNOWN),
            overruns: AtomicU64::new(0),
        }
    }

    /// Publishes what the sequencer is doing.
    fn record_transport(&self, transport: Transport) {
        let code = match transport {
            Transport::Stopped => 0,
            Transport::CountingIn => 1,
            Transport::Playing => 2,
        };
        self.transport.store(code, Ordering::Relaxed);
    }

    /// What was published last.
    fn transport(&self) -> Transport {
        match self.transport.load(Ordering::Relaxed) {
            1 => Transport::CountingIn,
            2 => Transport::Playing,
            _ => Transport::Stopped,
        }
    }

    /// Publishes how long the sound being rendered will take to be heard.
    fn record_latency(&self, latency: Duration) {
        let nanos = u64::try_from(latency.as_nanos())
            .unwrap_or(LATENCY_UNKNOWN - 1)
            .min(LATENCY_UNKNOWN - 1);
        self.latency_nanos.store(nanos, Ordering::Relaxed);
    }

    fn latency(&self) -> Option<Duration> {
        match self.latency_nanos.load(Ordering::Relaxed) {
            LATENCY_UNKNOWN => None,
            nanos => Some(Duration::from_nanos(nanos)),
        }
    }

    /// Called by the audio system's error callback.
    ///
    /// The callback can run on the real-time thread for an overload on a
    /// Mac or a lost device on Linux. Only a terminal failure wakes the
    /// thread that runs the [notifier](Notifier).
    ///
    /// A buffer underrun is counted in [`Player::overruns`]. A refused
    /// real-time priority or an automatic switch to another device leave the
    /// stream working, so they do not count at all.
    pub(crate) fn record_error(&self, error: &cpal::Error) {
        match error.kind() {
            ErrorKind::Xrun => {
                self.overruns.fetch_add(1, Ordering::Relaxed);
            }
            ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged => {}
            _ => self.failure.report(),
        }
    }
}

/// Everything the audio callback owns. It is moved onto the audio thread.
pub(crate) struct Callback {
    mixer: Mixer,
    commands: Consumer<Command>,
    retired: Producer<Retired>,
    /// Something that did not fit in `retired`. Keeping it here means it is never
    /// dropped on the audio thread.
    spare: Option<Retired>,
    pub(crate) shared: Arc<Shared>,
    scratch: Vec<f32>,
    channels: usize,
    /// The last published clocks cannot move again without a command.
    stopped_published: bool,
}

impl Callback {
    #[cfg(test)]
    fn process(&mut self, data: &mut [f32]) {
        self.process_with_latency(data, None);
    }

    /// Fills a device buffer. Publish the time until its first frame is
    /// heard together with the clocks for that same frame.
    pub(crate) fn process_with_latency(&mut self, data: &mut [f32], latency: Option<Duration>) {
        // A backend may keep asking for buffers until the window drops
        // the stream. Leave queued commands and ringing voices untouched.
        if self.shared.failure.failed() {
            data.fill(0.0);
            return;
        }
        self.handle_commands();
        self.publish_clocks(latency);
        let frames = data.len() / self.channels;
        self.shared
            .buffer_frames
            .store(u32::try_from(frames).unwrap_or(u32::MAX), Ordering::Relaxed);
        for chunk in data.chunks_mut(SCRATCH_FRAMES * self.channels) {
            // A chunk is at most `SCRATCH_FRAMES` frames, so the scratch always covers it.
            let mono = self
                .scratch
                .get_mut(..chunk.len() / self.channels)
                .unwrap_or_default();
            self.mixer.render(mono);
            for (frame, sample) in chunk.chunks_exact_mut(self.channels).zip(mono.iter()) {
                frame.fill(*sample);
            }
        }
        self.shared
            .record_transport(self.mixer.sequencer().transport());
    }

    fn publish_clocks(&mut self, latency: Option<Duration>) {
        if self.stopped_published {
            // A stopped clock ignores the device delay. The measurement
            // itself can still change while a tail rings out.
            if let Some(latency) = latency {
                self.shared.record_latency(latency);
            }
            return;
        }
        // The device delay is measured from the first frame of the buffer.
        // Keep its raw positions for callers that follow rendering directly.
        let generation = self.shared.generation.load(Ordering::Relaxed);
        self.shared
            .generation
            .store(generation.wrapping_add(1), Ordering::Relaxed);
        // Keep every field between the two generation changes. The UI can
        // use its last complete set if it reads during this publication.
        fence(Ordering::Release);
        if let Some(latency) = latency {
            self.shared.record_latency(latency);
        }
        let sequencer = self.mixer.sequencer();
        let latency = self.shared.latency().unwrap_or_default();
        let (master, clocks) = sequencer.audible_clocks(latency);
        self.shared.count_bar.store(
            master.count_bar.map_or(0, BeatsPerBar::get),
            Ordering::Relaxed,
        );
        self.shared
            .master_bpm
            .store(master.tempo.bpm(), Ordering::Relaxed);
        self.shared
            .audible_bits
            .store(master.beats.to_bits(), Ordering::Relaxed);
        self.shared
            .track_count
            .store(clocks.len(), Ordering::Relaxed);
        self.shared
            .position_bits
            .store(sequencer.position_beats_f64().to_bits(), Ordering::Relaxed);
        let mut next = master.change_in;
        for (index, (slot, clock)) in self.shared.tracks.iter().zip(clocks).enumerate() {
            if let Some(frames) = clock.change_in {
                next = Some(frames.min(next.unwrap_or(frames)));
            }
            slot.cell_len.store(clock.cell_len.get(), Ordering::Relaxed);
            slot.shifted.store(clock.shifted, Ordering::Relaxed);
            slot.id.store(clock.id.0, Ordering::Relaxed);
            slot.audible_bits
                .store(clock.beats.to_bits(), Ordering::Relaxed);
            slot.bpm.store(clock.tempo.bpm(), Ordering::Relaxed);
            let step = clock.step;
            slot.numerator
                .store(*step.beats().numer(), Ordering::Relaxed);
            slot.denominator
                .store(*step.beats().denom(), Ordering::Relaxed);
            let position = sequencer.track_position_beats_f64(index);
            slot.position_bits
                .store(position.to_bits(), Ordering::Relaxed);
            slot.swing
                .store(swing_code(step.swing()), Ordering::Relaxed);
            slot.four_steps.store(step.period() == 4, Ordering::Relaxed);
        }
        self.shared
            .grid_frames
            .store(next.unwrap_or(0), Ordering::Relaxed);
        self.shared
            .audible_start_bits
            .store(master.start.to_bits(), Ordering::Relaxed);
        self.shared.start_bits.store(
            self.mixer.sequencer().start_beats_f64().to_bits(),
            Ordering::Relaxed,
        );
        self.shared
            .generation
            .store(generation.wrapping_add(2), Ordering::Release);
        self.stopped_published = sequencer.transport() == Transport::Stopped;
    }

    fn handle_commands(&mut self) {
        loop {
            self.flush_spare();
            // While something retired is stuck, leave further commands queued
            // (the next one could retire yet another thing).
            if self.spare.is_some() {
                break;
            }
            let Ok(command) = self.commands.pop() else {
                break;
            };
            self.stopped_published = false;
            if let Some(replaced) = self.apply(command) {
                self.retire(replaced);
            }
        }
    }

    /// Carries out one command, and returns what it replaced, if anything, which
    /// must go back to the UI thread to be dropped there.
    fn apply(&mut self, command: Command) -> Option<Retired> {
        match command {
            Command::Play => self.mixer.sequencer_mut().play(),
            Command::Stop => self.mixer.sequencer_mut().stop(),
            Command::SetTempo(tempo) => self.mixer.sequencer_mut().set_tempo(tempo),
            Command::SetTrackStrip(track, settings) => {
                self.mixer.sequencer_mut().set_track_strip(track, settings);
            }
            Command::SetMaster(settings) => self.mixer.set_master(settings),
            Command::Strike(track, step) => self.mixer.sequencer_mut().strike(track, step),
            Command::Click => self.mixer.sequencer_mut().click(),
            Command::OpenPattern(arrangement, tempo, master) => {
                let replaced = self.mixer.open_pattern(arrangement, tempo, master);
                return Some(Retired::Arrangement(replaced));
            }
            Command::SetArrangement(arrangement) => {
                let replaced = self.mixer.set_arrangement(arrangement);
                return Some(Retired::Arrangement(replaced));
            }
            Command::SetMetronome(metronome) => {
                let replaced = self.mixer.sequencer_mut().set_metronome(metronome);
                return replaced.map(Retired::Metronome);
            }
        }
        None
    }

    /// Hands what was replaced back to the UI thread, or parks it in `spare`.
    fn retire(&mut self, replaced: Retired) {
        if let Err(PushError::Full(replaced)) = self.retired.push(replaced) {
            self.spare = Some(replaced);
        }
    }

    fn flush_spare(&mut self) {
        if let Some(replaced) = self.spare.take() {
            self.retire(replaced);
        }
    }
}

/// Clocks reaching the listener when one buffer starts. The output delay
/// has already been applied to positions, tempos and grids.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playback {
    /// Bar of the count-in click reaching the listener, if still counting.
    pub count_bar: Option<BeatsPerBar>,
    /// Master position in beats.
    pub beats: f64,
    /// Position where Play began, including any count-in.
    pub start: f64,
    /// Output delay reported for this position, when known.
    pub latency: Option<Duration>,
    /// Time until the next rendered change of rate, phase, cell length or grid reaches the speakers.
    pub grid_change: Option<Duration>,
    /// A publication overlapped this read. Draw again for a fresh deadline.
    pub cached: bool,
    /// Master tempo reaching the listener.
    pub tempo: Tempo,
    /// Tracks in the order actually playing.
    pub tracks: [Option<TrackPosition>; MAX_TRACKS],
}

/// One local clock and its swing, identified across moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackPosition {
    /// Number of steps in the cell at the audible frame.
    pub cell_len: NonZeroUsize,
    /// Whether this clock has moved away from its phase for a fresh Play.
    /// Only confirmed shifts are reported when history runs short.
    pub shifted: bool,
    /// The name given to this track in its arrangement.
    pub id: TrackId,
    /// Position in local beats.
    pub beats: f64,
    /// Local clock rate.
    pub tempo: Tempo,
    /// The resolved grid at the audible frame, including swing and the output delay.
    pub step: StepDuration,
}

/// Plays an [`Arrangement`] through the default audio output.
///
/// All methods are meant for the UI thread. They talk to the audio thread
/// through a lock-free queue, so they never block it.
pub struct Player {
    /// Keeps the audio stream alive; dropping the player stops the sound.
    /// Type-erased so the tests can build a player that has no device.
    _stream: Box<dyn Any>,
    commands: Producer<Command>,
    retired: Consumer<Retired>,
    last_playback: Cell<Playback>,
    shared: Arc<Shared>,
    sample_rate: u32,
}

impl Player {
    /// Makes the player own `stream`, so the sound stops when the player is dropped.
    pub(crate) fn keep_alive(self, stream: impl Any) -> Self {
        Self {
            _stream: Box::new(stream),
            ..self
        }
    }

    /// Restarts playback from beat 0, after the count-in of the metronome if there
    /// is one.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn play(&mut self) -> Result<(), AudioError> {
        self.send(Command::Play)
    }

    /// Stops new strokes; sounds already playing ring out.
    ///
    /// A place in the queue is kept for it, so other commands that wait
    /// cannot keep a Stop out.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind and
    /// a Stop is already waiting in that place.
    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.send(Command::Stop)
    }

    /// Previews one track through its strip. A Play or Stop that reaches the
    /// same buffer afterwards cancels the unheard preview
    /// (see [`Sequencer::strike`](syzygy_audio::Sequencer::strike)).
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn strike(&mut self, track: usize, step: Step) -> Result<(), AudioError> {
        self.send(Command::Strike(track, step))
    }

    /// Previews the metronome if present. Like [`strike`](Self::strike), the
    /// preview is cancelled by a Play or Stop before the next buffer.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn click(&mut self) -> Result<(), AudioError> {
        self.send(Command::Click)
    }

    /// Changes the tempo without losing the musical position.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_tempo(&mut self, tempo: Tempo) -> Result<(), AudioError> {
        self.send(Command::SetTempo(tempo))
    }

    /// Changes the volume and equalizer of the whole mix, after the tracks'
    /// own. Settings before the first rendered stroke apply immediately.
    /// Later changes slide to avoid a click.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_master(&mut self, settings: StripSettings) -> Result<(), AudioError> {
        self.send(Command::SetMaster(settings))
    }

    /// Changes the volume and equalizer of one track, without a new
    /// arrangement. After playback begins the volume slides, so a slider can be
    /// dragged without clicks.
    ///
    /// A track number past [`MAX_TRACKS`] is ignored. The
    /// next arrangement brings the strips it carries.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_track_strip(
        &mut self,
        track: usize,
        settings: StripSettings,
    ) -> Result<(), AudioError> {
        self.send(Command::SetTrackStrip(track, settings))
    }

    /// Switch documents in one command. A buffer between the arrangement
    /// and master changes could otherwise sound the new tracks at the old gain.
    /// Supply sounds at [`Self::sample_rate`]. Track IDs are local to the new
    /// document. Use [`Self::set_arrangement`] for edits within a document.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] without changing any of the three.
    pub fn open_pattern(
        &mut self,
        arrangement: Arrangement,
        tempo: Tempo,
        master: StripSettings,
    ) -> Result<(), AudioError> {
        self.replace(Command::OpenPattern(arrangement, tempo, master))
            .or(Err(AudioError::QueueFull))
    }

    /// Swaps the pattern and its sounds without losing the musical position.
    ///
    /// The sounds must be at [`sample_rate`](Self::sample_rate). Sounds that
    /// are still ringing keep ringing if their track keeps the same buffer.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_arrangement(&mut self, arrangement: Arrangement) -> Result<(), AudioError> {
        self.try_set_arrangement(arrangement)
            .or(Err(AudioError::QueueFull))
    }

    /// Like [`set_arrangement`](Self::set_arrangement), but the caller can
    /// retry the same prepared mix without rebuilding or cloning it.
    ///
    /// # Errors
    ///
    /// Returns the original arrangement when the command queue is full.
    pub fn try_set_arrangement(&mut self, arrangement: Arrangement) -> Result<(), Arrangement> {
        if let Err(PushError::Full(Command::SetArrangement(refused))) =
            self.replace(Command::SetArrangement(arrangement))
        {
            return Err(refused);
        }
        Ok(())
    }

    /// Switches the metronome on, changes it, or with `None` switches it off, while
    /// playing or not (see
    /// [`Sequencer::set_metronome`](syzygy_audio::Sequencer::set_metronome)).
    ///
    /// Its clicks must be at [`sample_rate`](Self::sample_rate).
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_metronome(&mut self, metronome: Option<Metronome>) -> Result<(), AudioError> {
        self.replace(Command::SetMetronome(metronome))
            .or(Err(AudioError::QueueFull))
    }

    /// Sends a command that replaces something, and drops what earlier ones replaced:
    /// it comes back from the audio thread to be freed here.
    fn replace(&mut self, command: Command) -> Result<(), PushError<Command>> {
        while self.retired.pop().is_ok() {}
        self.offer(command)
    }

    /// The current position in beats, for display. While the metronome counts in it
    /// is negative: how far away beat 0 is.
    #[must_use]
    pub fn position_beats(&self) -> f64 {
        f64::from_bits(self.shared.position_bits.load(Ordering::Relaxed))
    }

    /// The position of one track on its own clock, in its own beats, for display.
    ///
    /// For a track that follows the master tempo it is the master position.
    /// A track with its own tempo keeps its place when that tempo changes. Like
    /// [`position_beats`](Self::position_beats) it is the position at the start
    /// of the last buffer. A track number past [`MAX_TRACKS`]
    /// gets the master position.
    #[must_use]
    pub fn track_position_beats(&self, track: usize) -> f64 {
        self.track(track)
            .map_or_else(|| self.position_beats(), SharedTrack::position)
    }

    fn track(&self, index: usize) -> Option<&SharedTrack> {
        self.shared
            .tracks
            .get(index)
            .filter(|_| index < self.shared.track_count.load(Ordering::Relaxed))
    }

    /// All audible clocks from one publication. If the callback is updating them,
    /// keep the previous complete reading without waiting on either thread.
    #[must_use]
    pub fn playback(&self) -> Playback {
        self.read_playback(self.shared.generation.load(Ordering::Acquire))
    }

    fn read_playback(&self, generation: u64) -> Playback {
        let cached = || Playback {
            cached: true,
            ..self.last_playback.get()
        };
        if generation == 0 || !generation.is_multiple_of(2) {
            return cached();
        }
        let count = self.shared.track_count.load(Ordering::Relaxed);
        let mut reading = Playback {
            count_bar: BeatsPerBar::new(self.shared.count_bar.load(Ordering::Relaxed)),
            beats: f64::from_bits(self.shared.audible_bits.load(Ordering::Relaxed)),
            start: f64::from_bits(self.shared.audible_start_bits.load(Ordering::Relaxed)),
            latency: self.output_latency(),
            cached: false,
            grid_change: self.duration_of(self.shared.grid_frames.load(Ordering::Relaxed)),
            tempo: Tempo::clamped(self.shared.master_bpm.load(Ordering::Relaxed)),
            tracks: [None; MAX_TRACKS],
        };
        for (slot, track) in reading
            .tracks
            .iter_mut()
            .zip(&self.shared.tracks)
            .take(count)
        {
            *slot = Some(track.read());
        }
        // Pair with the writer's release fence. Seeing any data from a
        // newer publication also makes its generation visible here.
        fence(Ordering::Acquire);
        if self.shared.generation.load(Ordering::Relaxed) != generation {
            return cached();
        }
        self.last_playback.set(reading);
        reading
    }

    /// The [position](Self::position_beats) at which the last Play began: 0, or before
    /// that by the length of the count-in.
    ///
    /// It stays when the count is over, because the end of it is still on its way to
    /// the listener by then.
    #[must_use]
    pub fn start_beats(&self) -> f64 {
        f64::from_bits(self.shared.start_bits.load(Ordering::Relaxed))
    }

    /// How long the last buffer was, which is how often the positions are
    /// published, or `None` until the first buffer was rendered.
    #[must_use]
    pub fn buffer_duration(&self) -> Option<Duration> {
        self.duration_of(u64::from(self.shared.buffer_frames.load(Ordering::Relaxed)))
    }

    fn duration_of(&self, frames: u64) -> Option<Duration> {
        (frames > 0 && self.sample_rate > 0).then(|| {
            Duration::from_nanos(frames.saturating_mul(1_000_000_000) / u64::from(self.sample_rate))
        })
    }

    /// What the audio thread was doing at the end of the last buffer,
    /// or Stopped if the stream has since failed.
    #[must_use]
    pub fn transport(&self) -> Transport {
        if self.has_failed() {
            Transport::Stopped
        } else {
            self.shared.transport()
        }
    }

    /// Whether the audio system has reported that the output can no longer be
    /// used, for example because the headphones were unplugged.
    ///
    /// Once true it stays true: open a new [`Player`] to carry on.
    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.shared.failure.failed()
    }

    /// How many times the audio system has reported that the output ran short
    /// of data or time (a buffer underrun or an overload) since the player was
    /// opened. Each one is a click or a dropout; the stream carries on.
    #[must_use]
    pub fn overruns(&self) -> u64 {
        self.shared.overruns.load(Ordering::Relaxed)
    }

    /// How long a sound takes from being rendered to being heard, as last
    /// reported by the audio system, or `None` until it has reported.
    #[must_use]
    pub fn output_latency(&self) -> Option<Duration> {
        self.shared.latency()
    }

    /// The sample rate of the output device, in Hz.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn send(&mut self, command: Command) -> Result<(), AudioError> {
        self.offer(command).or(Err(AudioError::QueueFull))
    }

    fn offer(&mut self, command: Command) -> Result<(), PushError<Command>> {
        // The last free place is for a Stop alone.
        let kept_free = match command {
            Command::Stop => 0,
            _ => STOP_RESERVE,
        };
        if self.commands.slots() <= kept_free {
            return Err(PushError::Full(command));
        }
        self.commands.push(command)
    }
}

/// Builds the audio callback and the player that controls it, for a stream
/// of `channels` interleaved channels at `sample_rate`. The `notifier`, if
/// any, is called when the stream reports a fatal error.
///
/// Everything is allocated here, before the stream starts, so the audio
/// thread never has to. The player's stream is a placeholder until the
/// caller attaches the real one.
pub(crate) fn connect(
    sample_rate: u32,
    channels: usize,
    tempo: Tempo,
    notifier: Option<Notifier>,
) -> Result<(Callback, Player), AudioError> {
    let (command_tx, command_rx) = RingBuffer::new(COMMAND_CAPACITY + STOP_RESERVE);
    let (retired_tx, retired_rx) = RingBuffer::new(RETIRED_CAPACITY);
    let shared = Arc::new(Shared::new(Failure::new(notifier)?));
    let callback = Callback {
        mixer: Mixer::new(sample_rate, tempo),
        commands: command_rx,
        retired: retired_tx,
        spare: None,
        shared: Arc::clone(&shared),
        scratch: vec![0.0; SCRATCH_FRAMES],
        // A device cannot have no channels; zero would divide by zero in `process`.
        channels: channels.max(1),
        stopped_published: false,
    };
    let player = Player {
        _stream: Box::new(()),
        commands: command_tx,
        retired: retired_rx,
        last_playback: Cell::new(Playback {
            count_bar: None,
            beats: 0.0,
            start: 0.0,
            latency: None,
            grid_change: None,
            cached: false,
            tempo,
            tracks: [None; MAX_TRACKS],
        }),
        shared,
        sample_rate,
    };
    Ok((callback, player))
}

#[cfg(test)]
mod tests {
    mod pressure;

    use std::env;
    use std::error::Error;
    use std::sync::mpsc;
    use std::thread::ThreadId;
    use std::time::Instant;

    use syzygy_audio::{ChannelStrip, ClickSound, CountIn, EqSettings, Sound};
    use syzygy_engine::{BeatsPerBar, Cell, Instrument, Pattern, Track};

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    use crate::timing::RATE;
    /// The buffer size the app asks the device for.
    const BUFFER_FRAMES: usize = REQUESTED_BUFFER_FRAMES as usize;
    /// The most of its deadline a buffer may take (median). The busy buffer of
    /// the deadline test takes about 0.22 ms in a debug build on a laptop,
    /// 4% of the 5.33 ms deadline, so a quarter of it (1.33 ms) leaves a
    /// margin of about six, and still catches a serious regression. The
    /// margin is thin on a shared CI machine, so the test only enforces it
    /// where `CI` and `LLVM_PROFILE_FILE` are not set.
    const MAX_SHARE_OF_DEADLINE: f64 = 0.25;

    /// A callback and the player that controls it, with no device in between.
    fn wired() -> Result<(Callback, Player), Box<dyn Error>> {
        Ok(connect(RATE, 2, Tempo::new(120)?, None)?)
    }

    /// One kick sound that is a single full-scale sample, so a stroke is easy to find.
    fn arrangement() -> Result<Arrangement, Box<dyn Error>> {
        let track = Track {
            part: Instrument::Kick.into(),
            cell: "X".parse::<Cell>()?,
            step: StepDuration::QUARTER,
        };
        let pattern = Pattern {
            tracks: vec![track],
        };
        Ok(Arrangement::new(pattern, vec![Arc::from(vec![1.0_f32])])?)
    }

    /// Sixteen tracks of dense sixteenths, each with a one second tail, a volume and
    /// a tone setting, and every other one with a tempo of its own.
    fn busy_arrangement() -> Result<Arrangement, Box<dyn Error>> {
        DenseMix::new().arrange(Tempo::new(300)?, |_| StepDuration::SIXTEENTH)
    }

    struct DenseMix {
        sounds: Vec<Sound>,
        strips: Vec<StripSettings>,
    }

    impl DenseMix {
        fn new() -> Self {
            let sounds = (0..16)
                .map(|index| {
                    let tail: Vec<f32> = (0..RATE)
                        .map(|i| {
                            f32::from(u16::try_from((i + index * 7) % 100).unwrap_or(0)) / 100.0
                                - 0.5
                        })
                        .collect();
                    Arc::from(tail)
                })
                .collect();
            let strips = (0..16_u8)
                .map(|index| {
                    StripSettings::new(0.9, EqSettings::new(3.0, f32::from(index) - 8.0, -4.0))
                })
                .collect();
            Self { sounds, strips }
        }

        fn arrange(
            &self,
            master: Tempo,
            grid: impl Fn(usize) -> StepDuration,
        ) -> Result<Arrangement, Box<dyn Error>> {
            let cell = "XxXxXxXx".parse::<Cell>()?;
            let mut tracks = Vec::new();
            let mut own = Vec::new();
            for lane in 0..self.sounds.len() {
                let tempo = lane.is_multiple_of(2).then(|| Tempo::clamped(290));
                let local = grid(lane);
                let step = match tempo {
                    Some(bpm) => local.at_tempo(bpm, master).ok_or("grid")?,
                    None => local,
                };
                tracks.push(Track {
                    part: Instrument::Snare.into(),
                    cell: cell.clone(),
                    step,
                });
                own.push(tempo);
            }
            Ok(Arrangement::new(Pattern { tracks }, self.sounds.clone())?
                .with_strips(self.strips.clone())
                .with_own_tempo_tracks(master, own))
        }
    }

    /// Runs the callback for `frames` stereo frames and returns what it wrote.
    fn render(callback: &mut Callback, frames: usize) -> Vec<f32> {
        let mut out = vec![0.0_f32; frames * 2];
        callback.process(&mut out);
        out
    }

    fn published_playing(callback: &Callback) -> bool {
        callback.shared.transport() == Transport::Playing
    }

    /// A metronome that counts in for a bar of `beats` beats.
    fn metronome(sound: ClickSound, beats: u8) -> Result<Metronome, Box<dyn Error>> {
        let bar = BeatsPerBar::new(beats).ok_or("no such bar")?;
        Ok(Metronome::new(sound, RATE, 1.0, bar, CountIn::OneBar))
    }

    /// The UI drains the returned arrangements only when it sends a new one. If
    /// the audio thread is busy while it sends many, the returned ones must not
    /// overflow their queue: that would block every later command, Stop included.
    #[test]
    fn a_burst_of_new_arrangements_does_not_block_later_commands() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let burst = COMMAND_CAPACITY - 1;
        for _ in 0..burst {
            player.set_arrangement(arrangement()?)?;
        }
        player.play()?;
        render(&mut callback, 128);
        assert!(published_playing(&callback));
        assert!(callback.spare.is_none());
        // Every replaced arrangement came back for the UI thread to drop.
        let mut returned = 0;
        while player.retired.pop().is_ok() {
            returned += 1;
        }
        assert_eq!(returned, burst);
        Ok(())
    }

    /// What `command` is called. A new one does not compile until it has a line here,
    /// and the coverage check wants every line to run: the test below has to try it.
    const fn name_of(command: &Command) -> &'static str {
        match command {
            Command::Play => "Play",
            Command::Stop => "Stop",
            Command::SetTempo(_) => "SetTempo",
            Command::SetTrackStrip(..) => "SetTrackStrip",
            Command::SetMaster(_) => "SetMaster",
            Command::SetArrangement(_) => "SetArrangement",
            Command::OpenPattern(..) => "OpenPattern",
            Command::SetMetronome(_) => "SetMetronome",
            Command::Strike(..) => "Strike",
            Command::Click => "Click",
        }
    }

    /// The system may take a lock to give memory or to take it back, and the audio
    /// thread would wait for it. What else makes it wait is in `clippy.toml`.
    #[test]
    fn the_audio_thread_allocates_and_frees_nothing() -> TestResult {
        let (mut callback, mut player) = wired()?;
        // More than is rendered at a time.
        let mut out = vec![0.0_f32; (SCRATCH_FRAMES + BUFFER_FRAMES) * 2];
        let overload = cpal::Error::new(ErrorKind::Xrun);
        let mut run = |what: &str| {
            let used = allocation_counter::measure(|| {
                for _ in 0..20 {
                    callback.process_with_latency(&mut out, Some(Duration::from_millis(5)));
                }
                // The audio system reports this one from the same thread.
                callback.shared.record_error(&overload);
            });
            // `count_current` goes below 0 when something older is freed.
            assert_eq!((used.count_total, used.count_current), (0, 0), "{what}");
        };
        player.set_arrangement(busy_arrangement()?)?;
        run("the first arrangement");
        let settings = StripSettings::new(0.5, EqSettings::new(6.0, 0.0, -6.0));
        for command in [
            Command::Play,
            Command::Strike(0, Step::Accent),
            Command::SetTempo(Tempo::new(280)?),
            Command::SetTrackStrip(0, settings),
            Command::SetMaster(settings),
            // Tracks that keep their place while they play, and then all but one go.
            Command::SetArrangement(busy_arrangement()?),
            Command::SetArrangement(arrangement()?),
            Command::OpenPattern(steady_ride(0.25)?, Tempo::new(120)?, settings),
            // Clicks beside the tracks, another sound while one rings, and then the count.
            Command::SetMetronome(Some(metronome(ClickSound::Beep, 1)?)),
            Command::SetMetronome(Some(metronome(ClickSound::Click, 4)?)),
            Command::Click,
            Command::Play,
            Command::SetMetronome(None),
            Command::Stop,
        ] {
            let name = name_of(&command);
            player.send(command)?;
            run(name);
        }
        // Nobody takes back what was replaced, until there is no more room for it.
        for _ in 0..=RETIRED_CAPACITY {
            player.send(Command::SetArrangement(arrangement()?))?;
            run("a replaced arrangement");
        }
        assert_eq!(player.retired.slots(), RETIRED_CAPACITY);
        Ok(())
    }

    #[test]
    fn a_count_is_published_until_the_tracks_play_and_its_length_for_longer() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.set_metronome(Some(metronome(ClickSound::Click, 1)?))?;
        player.play()?;
        // A beat is half a second. The position is that of the start of the buffer.
        render(&mut callback, RATE as usize / 4);
        assert_eq!(player.transport(), Transport::CountingIn);
        assert!((player.start_beats() + 1.0).abs() < 1e-9);
        assert!((player.position_beats() + 1.0).abs() < 1e-9);
        assert!((player.track_position_beats(0) + 1.0).abs() < 1e-9);
        render(&mut callback, RATE as usize / 2);
        assert_eq!(player.transport(), Transport::Playing);
        assert!((player.start_beats() + 1.0).abs() < 1e-9);
        assert!((player.position_beats() + 0.5).abs() < 1e-9);
        render(&mut callback, 64);
        assert!((player.position_beats() - 0.5).abs() < 1e-9);
        // Without a metronome the next Play has nothing to count.
        player.set_metronome(None)?;
        player.play()?;
        render(&mut callback, 64);
        assert_eq!(player.transport(), Transport::Playing);
        assert!((player.start_beats() + 0.0).abs() < 1e-9);
        player.stop()?;
        render(&mut callback, 64);
        assert_eq!(player.transport(), Transport::Stopped);
        Ok(())
    }

    /// Dragging the volume of the metronome sends one after another.
    #[test]
    fn a_burst_of_new_metronomes_does_not_block_later_commands() -> TestResult {
        let (mut callback, mut player) = wired()?;
        for _ in 0..3 {
            for _ in 0..COMMAND_CAPACITY - 1 {
                player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
            }
            player.play()?;
            render(&mut callback, 128);
            assert!(callback.spare.is_none());
            assert_eq!(player.transport(), Transport::CountingIn);
        }
        Ok(())
    }

    /// One sample per hit, with opposite signs so we can tell the tracks apart.
    fn kick_and_snare() -> Result<Arrangement, Box<dyn Error>> {
        let kick = Track {
            part: Instrument::Kick.into(),
            cell: "X.".parse()?,
            step: StepDuration::QUARTER,
        };
        let snare = Track {
            part: Instrument::Snare.into(),
            cell: ".X".parse()?,
            step: StepDuration::QUARTER,
        };
        Ok(Arrangement::from_tracks([
            (kick, Arc::from(vec![0.25_f32])),
            (snare, Arc::from(vec![-0.5_f32])),
        ])?)
    }

    #[test]
    fn a_preview_plays_the_chosen_track_and_strength_while_stopped() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(kick_and_snare()?)?;
        for (track, sound) in [(0, 0.25), (1, -0.5)] {
            for step in Step::ALL {
                let peak = sound
                    * match step {
                        Step::Rest => 0.0,
                        Step::Ghost => 0.2,
                        Step::Stroke => 0.55,
                        Step::Accent => 1.0,
                    };
                player.strike(track, step)?;
                assert_eq!(
                    render(&mut callback, 2),
                    [peak, peak, 0.0, 0.0],
                    "{track} {step}"
                );
                assert_eq!(player.transport(), Transport::Stopped);
            }
        }
        Ok(())
    }

    #[test]
    fn changing_the_snare_volume_or_eq_leaves_the_kick_alone() -> TestResult {
        for settings in [
            StripSettings::new(0.5, EqSettings::FLAT),
            StripSettings::new(1.0, EqSettings::new(0.0, 0.0, -12.0)),
        ] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(kick_and_snare()?)?;
            player.play()?;
            // At 120 bpm, a beat lasts 24 000 frames. Turn the knob after
            // the first kick and let the strip settle before the snare.
            let kick = render(&mut callback, 2);
            assert_eq!(kick, [0.25, 0.25, 0.0, 0.0]);
            player.set_track_strip(1, settings)?;
            render(&mut callback, 24_000 - 2);

            // Compare with the snare through a strip on its own.
            let mut strip = ChannelStrip::new(RATE);
            strip.snap(settings);
            let mut snare = [-0.5, 0.0];
            strip.process(&mut snare);
            let [hit, tail] = snare;
            assert_eq!(
                render(&mut callback, 2),
                [hit, hit, tail, tail],
                "{settings:?}"
            );
            render(&mut callback, 24_000 - 2);
            assert_eq!(render(&mut callback, 2), kick, "{settings:?}");
        }
        Ok(())
    }

    #[test]
    fn a_click_is_heard_without_playing_if_there_is_a_metronome() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.click()?;
        let silence = render(&mut callback, 128);
        assert!(silence.iter().all(|sample| *sample == 0.0));
        player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
        player.click()?;
        let out = render(&mut callback, 128);
        assert!(out.iter().any(|sample| *sample > 0.0));
        assert_eq!(player.transport(), Transport::Stopped);
        Ok(())
    }

    #[test]
    fn commands_apply_in_order() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        player.stop()?;
        render(&mut callback, 128);
        assert!(!published_playing(&callback));
        Ok(())
    }

    #[test]
    fn a_retired_arrangement_that_does_not_fit_waits_and_blocks_later_commands() -> TestResult {
        let (mut callback, mut player) = wired()?;
        // Fill the return queue, which the public calls never do: here
        // nothing empties it before an arrangement is sent.
        for _ in 0..RETIRED_CAPACITY / 2 {
            player.send(Command::SetArrangement(arrangement()?))?;
        }
        render(&mut callback, 64);
        for _ in 0..RETIRED_CAPACITY / 2 {
            player.send(Command::SetArrangement(arrangement()?))?;
        }
        render(&mut callback, 64);
        assert!(callback.spare.is_none());
        assert_eq!(callback.retired.slots(), 0);
        // One more replaced arrangement has nowhere to go, so it is parked, and
        // the command behind it is left alone instead of retiring another.
        player.send(Command::SetArrangement(arrangement()?))?;
        player.send(Command::Play)?;
        render(&mut callback, 64);
        assert!(callback.spare.is_some());
        assert!(!published_playing(&callback));

        // The UI catches up; the parked arrangement is returned and Play goes through.
        while player.retired.pop().is_ok() {}
        render(&mut callback, 64);
        assert!(callback.spare.is_none());
        assert!(published_playing(&callback));
        assert!(player.retired.pop().is_ok());
        Ok(())
    }

    #[test]
    fn a_full_command_queue_is_reported_and_clears_itself() -> TestResult {
        let (mut callback, mut player) = wired()?;
        for _ in 0..COMMAND_CAPACITY {
            player.set_tempo(Tempo::new(100)?)?;
        }
        assert!(matches!(player.play(), Err(AudioError::QueueFull)));
        assert!(matches!(
            player.set_tempo(Tempo::new(90)?),
            Err(AudioError::QueueFull)
        ));
        assert!(matches!(
            player.set_master(StripSettings::NEUTRAL),
            Err(AudioError::QueueFull)
        ));
        assert!(matches!(
            player.set_track_strip(0, StripSettings::NEUTRAL),
            Err(AudioError::QueueFull)
        ));
        assert!(matches!(
            player.strike(0, Step::Accent),
            Err(AudioError::QueueFull)
        ));
        assert!(matches!(
            player.set_arrangement(arrangement()?),
            Err(AudioError::QueueFull)
        ));
        assert!(matches!(
            player.open_pattern(arrangement()?, Tempo::new(90)?, StripSettings::NEUTRAL),
            Err(AudioError::QueueFull)
        ));
        render(&mut callback, 64);
        player.play()?;
        Ok(())
    }

    #[test]
    fn a_refused_arrangement_returns_intact_and_retries_before_the_first_hit() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let mix = arrangement()?;
        let original = mix.sound(0).ok_or("missing kick")?.clone();
        let tracks = mix.pattern().tracks.as_ptr();
        for _ in 0..COMMAND_CAPACITY {
            player.set_tempo(Tempo::new(100)?)?;
        }
        let returned = player
            .try_set_arrangement(mix)
            .err()
            .ok_or("queue had room")?;
        assert_eq!(returned.pattern().tracks.as_ptr(), tracks);
        assert!(original.is_same(returned.sound(0).ok_or("lost kick")?));
        player.stop()?;
        render(&mut callback, 64);
        assert!(player.try_set_arrangement(returned).is_ok(), "still full");
        player.play()?;
        let first = render(&mut callback, 64);
        assert!(first.first().is_some_and(|sample| *sample > 0.0));
        Ok(())
    }

    #[test]
    fn a_place_is_kept_for_stop_when_other_commands_fill_the_queue() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        render(&mut callback, 64);
        assert!(published_playing(&callback));
        for _ in 0..COMMAND_CAPACITY {
            player.set_tempo(Tempo::new(100)?)?;
        }
        assert!(matches!(player.play(), Err(AudioError::QueueFull)));
        // Stop still goes in, behind the commands that wait, and only once.
        player.stop()?;
        assert!(matches!(player.stop(), Err(AudioError::QueueFull)));
        assert!(matches!(player.play(), Err(AudioError::QueueFull)));
        render(&mut callback, 64);
        assert!(!published_playing(&callback));
        player.play()?;
        Ok(())
    }

    /// The most replaced arrangements that can come back between two
    /// clear-outs of the UI: the audio thread is interrupted in the middle of
    /// one arrangement while the UI sends one and begins to send another.
    #[test]
    fn the_return_queue_holds_the_worst_case_so_an_accepted_stop_is_heard() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        render(&mut callback, 64);
        assert!(published_playing(&callback));
        // The audio thread falls behind, and the UI sends all that fits.
        for _ in 0..COMMAND_CAPACITY {
            player.set_arrangement(arrangement()?)?;
        }
        // It takes the first, and is held up before it hands the old one back.
        let taken = callback.commands.pop().ok().ok_or("no command")?;
        let held = callback.apply(taken).ok_or("nothing replaced")?;
        // The UI sends one more into the free place, and begins another:
        // it empties the return queue, which has nothing in it yet.
        player.set_arrangement(arrangement()?)?;
        assert!(player.retired.pop().is_err());
        // The audio thread goes on with that one and the next.
        callback.retire(held);
        let taken = callback.commands.pop().ok().ok_or("no command")?;
        let replaced = callback.apply(taken).ok_or("nothing replaced")?;
        callback.retire(replaced);
        // The UI ends what it began: there is a free place again.
        player.send(Command::SetArrangement(arrangement()?))?;

        // Every one that waits comes back, and exactly fills the queue.
        render(&mut callback, 64);
        assert!(callback.spare.is_none());
        assert_eq!(callback.retired.slots(), 0);
        // So a Stop that is accepted now is heard, with no further edit.
        player.stop()?;
        render(&mut callback, 64);
        assert!(!published_playing(&callback));
        Ok(())
    }

    #[test]
    fn the_position_readouts_follow_the_audio() -> TestResult {
        let (mut callback, mut player) = wired()?;
        assert_eq!(player.sample_rate(), RATE);
        assert_eq!(player.transport(), Transport::Stopped);
        assert!(player.position_beats().abs() < f64::EPSILON);
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        // Half a second at 120 bpm is exactly one beat. Each buffer publishes
        // the position it begins at.
        render(&mut callback, 24_000);
        assert_eq!(player.transport(), Transport::Playing);
        assert!(player.position_beats().abs() < 1e-9);
        render(&mut callback, 24_000);
        assert!((player.position_beats() - 1.0).abs() < 1e-9);
        assert!((player.track_position_beats(0) - 1.0).abs() < 1e-9);

        // Twice as fast: the next half second is two beats.
        player.set_tempo(Tempo::new(240)?)?;
        render(&mut callback, 24_000);
        assert!((player.position_beats() - 2.0).abs() < 1e-9);
        render(&mut callback, 24_000);
        assert!((player.position_beats() - 4.0).abs() < 1e-9);
        assert!((player.track_position_beats(0) - 4.0).abs() < 1e-9);

        player.stop()?;
        render(&mut callback, 64);
        assert_eq!(player.transport(), Transport::Stopped);
        Ok(())
    }

    #[test]
    fn track_names_change_only_after_the_callback_takes_the_arrangement() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let ids = [TrackId(7), TrackId(0)];
        let names = |p: &Player| p.playback().tracks.map(|track| track.map(|t| t.id));
        player.set_arrangement(kick_and_snare()?.with_track_ids(ids.to_vec()))?;
        assert_eq!(names(&player), [None; MAX_TRACKS]);
        callback.handle_commands();
        assert_eq!(names(&player), [None; MAX_TRACKS]);
        render(&mut callback, 64);
        let mut published = names(&player).into_iter();
        assert_eq!(published.next(), Some(Some(TrackId(7))));
        assert_eq!(published.next(), Some(Some(TrackId(0))));
        assert!(published.all(|id| id.is_none()));
        player.set_arrangement(arrangement()?.with_track_ids(vec![TrackId(0)]))?;
        assert_eq!(names(&player).first(), Some(&Some(TrackId(7))));
        render(&mut callback, 64);
        assert_eq!(names(&player).first(), Some(&Some(TrackId(0))));
        assert_eq!(names(&player).get(1), Some(&None));
        let before = player.playback();
        let initial = player.shared.generation.load(Ordering::Acquire);
        let longer = kick_cell("X...", StepDuration::QUARTER)?.with_track_ids(vec![TrackId(0)]);
        player.set_arrangement(longer)?;
        player.set_tempo(Tempo::new(80)?)?;
        callback.process_with_latency(&mut [0.0; 128], Some(Duration::from_millis(7)));
        // A callback that finished during a read invalidates that read.
        assert!(!before.cached);
        let cached = Playback {
            cached: true,
            ..before
        };
        assert_eq!(player.read_playback(initial), cached);
        // The last reading remains available midway through publication.
        let generation = player.shared.generation.load(Ordering::Relaxed);
        player
            .shared
            .generation
            .store(generation - 1, Ordering::Relaxed);
        assert_eq!(player.playback(), cached);
        player
            .shared
            .generation
            .store(generation, Ordering::Relaxed);
        assert!(!player.playback().cached);
        assert_eq!(player.playback().tempo.bpm(), 80);
        assert_eq!(player.playback().latency, Some(Duration::from_millis(7)));
        let length = |at: Playback| {
            at.tracks
                .first()
                .copied()
                .flatten()
                .map(|t| t.cell_len.get())
        };
        assert_eq!(length(cached), Some(1));
        assert_eq!(length(player.playback()), Some(4));
        Ok(())
    }

    fn one_step(step: StepDuration) -> Result<Arrangement, Box<dyn Error>> {
        kick_cell("X", step)
    }

    fn kick_cell(cell: &str, step: StepDuration) -> Result<Arrangement, Box<dyn Error>> {
        let track = Track {
            part: Instrument::Kick.into(),
            cell: cell.parse()?,
            step,
        };
        Ok(Arrangement::new(
            Pattern {
                tracks: vec![track],
            },
            vec![Arc::from([1.0_f32])],
        )?)
    }

    fn published_grid(player: &Player) -> Result<StepDuration, Box<dyn Error>> {
        let track = player
            .playback()
            .tracks
            .first()
            .copied()
            .flatten()
            .ok_or("track")?;
        Ok(track.step)
    }

    #[test]
    fn a_length_edit_is_published_on_its_audible_frame_without_allocating() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        render(&mut callback, 12_000);
        player.set_arrangement(kick_cell("X...", StepDuration::QUARTER)?)?;
        let read = || {
            let at = player.playback();
            (
                at.tracks
                    .first()
                    .copied()
                    .flatten()
                    .map(|t| t.cell_len.get()),
                at.grid_change,
            )
        };
        assert_eq!(read(), (Some(1), None));
        let used = allocation_counter::measure(|| {
            callback.process_with_latency(&mut [0.0; 2], Some(LAG));
        });
        assert_eq!((used.count_total, used.count_current), (0, 0));
        assert_eq!(read(), (Some(1), Some(LAG)));
        render(&mut callback, 4_798);
        callback.process_with_latency(&mut [0.0; 2], Some(LAG));
        assert_eq!(read(), (Some(1), Some(Duration::from_nanos(20_833))));
        callback.process_with_latency(&mut [0.0; 2], Some(LAG));
        assert_eq!(read(), (Some(4), None));
        Ok(())
    }

    #[test]
    fn swing_grid_is_the_one_heard_across_an_output_delay() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let old = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::new(75).ok_or("amount")?));
        player.set_arrangement(one_step(old)?)?;
        player.play()?;
        render(&mut callback, 19_200);
        player.set_arrangement(one_step(StepDuration::SIXTEENTH)?)?;
        let delay = Duration::from_millis(100);
        // The listener is at .6 beats when the callback switches grids at .8.
        callback.process_with_latency(&mut [0.0; 128], Some(delay));
        assert_eq!(published_grid(&player)?, old);
        assert_eq!(player.playback().grid_change, Some(delay));
        render(&mut callback, 4_735);
        callback.process_with_latency(&mut [0.0; 2], Some(delay));
        assert_eq!(published_grid(&player)?, old);
        assert_eq!(
            player.playback().grid_change,
            Some(Duration::from_nanos(20_833))
        );
        callback.process_with_latency(&mut [0.0; 2], Some(delay));
        assert_eq!(published_grid(&player)?, StepDuration::SIXTEENTH);
        assert_eq!(player.playback().grid_change, None);
        Ok(())
    }

    #[test]
    fn scaled_swing_retains_the_original_phase_in_the_published_grid() -> TestResult {
        let swing = Swing::Eighth(SwingAmount::new(75).ok_or("amount")?);
        for step in [StepDuration::EIGHTH, StepDuration::SIXTEENTH] {
            let (mut callback, mut player) = wired()?;
            let scaled = step
                .swung(swing)
                .at_tempo(Tempo::new(60)?, Tempo::new(120)?)
                .ok_or("step")?;
            player.set_arrangement(one_step(scaled)?)?;
            player.play()?;
            render(&mut callback, 128);
            assert_eq!(published_grid(&player)?, scaled);
        }
        Ok(())
    }

    #[test]
    fn a_swing_clock_is_ready_on_the_first_frame_after_a_count() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let own = Tempo::new(400)?;
        let master = Tempo::new(120)?;
        let grid = StepDuration::SIXTEENTH.swung(Swing::Sixteenth(SwingAmount::DEFAULT));
        let converted = grid.at_tempo(own, master).ok_or("step")?;
        let pattern = kick_cell("X..", converted)?.with_own_tempo_tracks(master, vec![Some(own)]);
        player.set_arrangement(pattern)?;
        player.set_metronome(Some(metronome(ClickSound::Click, 1)?))?;
        player.play()?;
        // Publication precedes rendering. Read the count and then the
        // exact downbeat, before the first track clock has advanced.
        for (frames, tempo) in [(24_000, master), (128, own)] {
            render(&mut callback, frames);
            let track = player
                .playback()
                .tracks
                .first()
                .copied()
                .flatten()
                .ok_or("track")?;
            assert_eq!(track.cell_len.get(), 3);
            assert_eq!(track.tempo, tempo);
            assert_eq!(track.step, grid);
        }
        assert_eq!(player.transport(), Transport::Playing);
        Ok(())
    }

    #[test]
    fn swing_codes_preserve_every_amount_and_the_exact_ratio() -> TestResult {
        let percentages =
            SwingAmount::RANGE.map(|percent| SwingAmount::new(percent).ok_or("percent"));
        for amount in percentages.chain(ExactRatio::ALL.map(|ratio| Ok(SwingAmount::Exact(ratio))))
        {
            let amount = amount?;
            for setting in [Swing::Eighth(amount), Swing::Sixteenth(amount)] {
                assert_eq!(swing_from(swing_code(setting)), setting);
            }
        }
        assert_eq!(swing_from(swing_code(Swing::Straight)), Swing::Straight);
        assert_eq!(swing_code(Swing::Eighth(SwingAmount::TRIPLET)), 1);
        assert_eq!(swing_code(Swing::Sixteenth(SwingAmount::DEFAULT)), 0xbc);
        for unknown in [2, 50, 76, 128, 255] {
            assert_eq!(swing_from(unknown), Swing::Straight);
        }
        Ok(())
    }

    #[test]
    fn stopped_clocks_stay_put_while_tails_and_device_reports_continue() -> TestResult {
        let (mut callback, mut player) = wired()?;
        render(&mut callback, 64);
        assert!(!player.playback().cached);
        let track = Track {
            part: Instrument::Kick.into(),
            cell: "X".parse()?,
            step: StepDuration::QUARTER,
        };
        player.set_arrangement(Arrangement::from_tracks([(
            track,
            Sound::from([0.25, 0.125, -0.5, 0.375]),
        )])?)?;
        player.play()?;
        assert_eq!(render(&mut callback, 1), [0.25; 2]);
        player.stop()?;
        assert_eq!(render(&mut callback, 1), [0.125; 2]);
        let stopped = player.playback();
        assert_eq!(player.transport(), Transport::Stopped);
        assert_eq!(stopped.beats, 1.0 / 24_000.0);
        let generation = player.shared.generation.load(Ordering::Acquire);

        let latency = Some(Duration::from_millis(12));
        let mut out = [0.0; 4];
        callback.process_with_latency(&mut out, latency);
        assert_eq!(out, [-0.5, -0.5, 0.375, 0.375]);
        assert_eq!(player.buffer_duration(), Some(Duration::from_nanos(41_666)));
        assert_eq!(player.playback(), Playback { latency, ..stopped });
        assert_eq!(player.shared.generation.load(Ordering::Acquire), generation);

        player.set_tempo(Tempo::new(136)?)?;
        render(&mut callback, 1);
        assert_eq!(player.playback().tempo.bpm(), 136);
        assert_eq!(player.playback().latency, latency);
        Ok(())
    }

    #[test]
    fn stopped_replacement_publishes_the_new_tracks_clock_and_swing() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let (own, master) = (Tempo::new(60)?, Tempo::new(120)?);
        let swing = Swing::Eighth(SwingAmount::TRIPLET);
        let track = Track {
            part: Instrument::Kick.into(),
            cell: "X".parse()?,
            step: StepDuration::EIGHTH
                .swung(swing)
                .at_tempo(own, master)
                .ok_or("step")?,
        };
        let first = Arrangement::new(
            Pattern {
                tracks: vec![track],
            },
            vec![Arc::from([1.0_f32])],
        )?
        .with_track_ids(vec![TrackId(7)])
        .with_own_tempo_tracks(master, vec![Some(own)]);
        player.set_arrangement(first)?;
        player.play()?;
        render(&mut callback, 12_000);
        player.stop()?;
        render(&mut callback, 64);
        let previous = player
            .playback()
            .tracks
            .first()
            .copied()
            .flatten()
            .ok_or("old track")?;
        assert_eq!(
            (previous.id, previous.tempo, previous.step.swing()),
            (TrackId(7), own, swing)
        );
        player.set_arrangement(arrangement()?.with_track_ids(vec![TrackId(3)]))?;
        let mut buffer = [0.0; 128];
        let used = allocation_counter::measure(|| callback.process(&mut buffer));
        assert_eq!((used.count_total, used.count_current), (0, 0));
        let reading = player.playback();
        let current = reading
            .tracks
            .first()
            .copied()
            .flatten()
            .ok_or("new track")?;
        assert_eq!(current.id, TrackId(3));
        assert_eq!(current.tempo, master);
        assert_eq!(current.step, StepDuration::QUARTER);
        assert_eq!(current.step.swing(), Swing::Straight);
        assert_eq!(current.beats, reading.beats);
        Ok(())
    }

    #[test]
    fn swing_is_published_on_the_local_beat_without_allocating_or_freeing() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let (own, master) = (Tempo::new(60)?, Tempo::new(120)?);
        let make = |swing| -> Result<Arrangement, Box<dyn Error>> {
            let step = StepDuration::SIXTEENTH
                .swung(swing)
                .at_tempo(own, master)
                .ok_or("step")?;
            let track = Track {
                part: Instrument::Kick.into(),
                cell: "X".parse()?,
                step,
            };
            Ok(Arrangement::new(
                Pattern {
                    tracks: vec![track],
                },
                vec![Arc::from([1.0_f32])],
            )?
            .with_own_tempo_tracks(master, vec![Some(own)]))
        };
        let mut current = Swing::Straight;
        player.set_arrangement(make(current)?)?;
        player.play()?;
        render(&mut callback, 24_000);
        let mut out = vec![0.0; 48_000];
        for amount in [SwingAmount::DEFAULT, SwingAmount::TRIPLET] {
            for new in [Swing::Eighth(amount), Swing::Sixteenth(amount)] {
                player.set_arrangement(make(new)?)?;
                let used = allocation_counter::measure(|| callback.process(&mut out));
                assert_eq!((used.count_total, used.count_current), (0, 0));
                assert_eq!(published_grid(&player)?.swing(), current);
                // The beat itself falls on the first frame of the next buffer.
                let mut frame = [0.0; 2];
                let used = allocation_counter::measure(|| callback.process(&mut frame));
                assert_eq!((used.count_total, used.count_current), (0, 0));
                render(&mut callback, 23_999);
                let reading = player.playback();
                let track = reading.tracks.first().copied().flatten().ok_or("track")?;
                assert_eq!(reading.tempo, master);
                assert_eq!(track.tempo, own);
                assert_eq!(track.step, StepDuration::SIXTEENTH.swung(new));
                assert_eq!(track.beats, player.track_position_beats(0));
                current = new;
            }
        }
        Ok(())
    }

    #[test]
    fn a_track_position_follows_its_own_tempo_without_a_jump() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let master = Tempo::new(120)?;
        let (slow, fast) = (Tempo::new(60)?, Tempo::new(120)?);
        let with_own = |own: Tempo| -> Result<Arrangement, Box<dyn Error>> {
            let step = StepDuration::QUARTER
                .at_tempo(own, master)
                .ok_or("no step")?;
            let track = Track {
                part: Instrument::Kick.into(),
                cell: "X".parse::<Cell>()?,
                step,
            };
            let sounds = vec![Arc::from(vec![1.0_f32])];
            Ok(Arrangement::new(
                Pattern {
                    tracks: vec![track],
                },
                sounds,
            )?
            .with_own_tempo_tracks(master, vec![Some(own)]))
        };
        player.set_arrangement(with_own(slow)?)?;
        player.play()?;
        // One second in: the master is at beat 2, the track (60 bpm) at beat 1.
        render(&mut callback, 48_000);
        render(&mut callback, 64);
        assert!((player.position_beats() - 2.0).abs() < 1e-3);
        assert!((player.track_position_beats(0) - 1.0).abs() < 1e-3);

        // Its tempo doubles: the position carries on from beat 1.
        player.set_arrangement(with_own(fast)?)?;
        render(&mut callback, 24_000);
        render(&mut callback, 64);
        assert!((player.track_position_beats(0) - 2.0).abs() < 1e-2);
        // A track that does not exist is at the master position.
        let master_position = player.position_beats();
        assert!((player.track_position_beats(MAX_TRACKS) - master_position).abs() < 1e-12);
        Ok(())
    }

    #[test]
    fn the_buffer_length_is_known_after_the_first_buffer() -> TestResult {
        let (mut callback, player) = wired()?;
        assert_eq!(player.buffer_duration(), None);
        render(&mut callback, BUFFER_FRAMES);
        // 256 frames at 48 kHz.
        assert_eq!(
            player.buffer_duration(),
            Some(Duration::from_nanos(5_333_333))
        );
        Ok(())
    }

    /// The latency is the time until the first frame of a buffer is heard, so
    /// the position has to be the one that frame has: the position at the end
    /// of the buffer would put the playhead a whole buffer ahead of the sound.
    #[test]
    fn the_position_is_where_the_buffer_begins() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        let mut out = vec![0.0_f32; 24_000 * 2];
        // The second buffer begins exactly one beat in, and ends two beats in.
        callback.process_with_latency(&mut out, Some(Duration::from_millis(5)));
        callback.process_with_latency(&mut out, Some(Duration::from_millis(5)));
        assert!((player.position_beats() - 1.0).abs() < 1e-9);
        assert!((player.track_position_beats(0) - 1.0).abs() < 1e-9);
        // What is heard at the moment the second buffer is called back (5 ms
        // before its first frame plays) is 10 ms of beats before the start.
        let latency = player.output_latency().ok_or("no latency")?;
        let heard = player.position_beats() - latency.as_secs_f64() * 120.0 / 60.0;
        assert!((heard - 0.99).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn a_stroke_is_copied_to_every_channel() -> TestResult {
        for channels in [1_usize, 2, 6] {
            let (mut callback, mut player) = connect(RATE, channels, Tempo::new(120)?, None)?;
            player.set_arrangement(arrangement()?)?;
            player.play()?;
            let mut out = vec![-9.0_f32; channels * 100];
            callback.process(&mut out);
            // The first frame is the stroke (accent gain), identical on each channel.
            let first = out.first().copied().ok_or("no output")?;
            assert!(first > 0.1, "{channels} channels: {first}");
            assert!(
                out.iter()
                    .take(channels)
                    .all(|sample| sample.to_bits() == first.to_bits())
            );
        }
        Ok(())
    }

    #[test]
    fn a_device_with_no_channels_is_treated_as_mono() -> TestResult {
        let (callback, _player) = connect(RATE, 0, Tempo::new(120)?, None)?;
        assert_eq!(callback.channels, 1);
        Ok(())
    }

    #[test]
    fn buffers_bigger_than_the_scratch_are_rendered_in_pieces() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        let frames = SCRATCH_FRAMES * 2 + 17;
        let mut out = vec![0.0_f32; frames * 2];
        callback.process(&mut out);
        // Strokes every beat (24 000 frames) would be too sparse to see here;
        // what matters is that the clock advanced by exactly the buffer, which
        // the next buffer publishes as its start.
        callback.process(&mut [0.0; 2]);
        let expected = f64::from(u32::try_from(frames)?) / f64::from(RATE) * 2.0;
        let published = f64::from_bits(callback.shared.position_bits.load(Ordering::Relaxed));
        assert!((published - expected).abs() < 1e-9);
        assert!(out.first().is_some_and(|sample| *sample > 0.1));
        Ok(())
    }

    #[test]
    fn a_fresh_device_obeys_the_master_before_the_first_hit_and_listen() -> TestResult {
        for play in [true, false] {
            for gain in [0.0, 0.25] {
                let (mut callback, mut player) = wired()?;
                // Empty buffers can pass while the window waits for synthesis.
                render(&mut callback, 4096);
                player.set_arrangement(arrangement()?)?;
                player.set_master(StripSettings::new(gain, EqSettings::FLAT))?;
                if play {
                    player.play()?;
                } else {
                    player.strike(0, Step::Accent)?;
                }
                let out = render(&mut callback, 32);
                let first = *out.first().ok_or("no frame")?;
                assert!(
                    (first - gain).abs() < 1e-6,
                    "play={play}, gain={gain}, first sample={first}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn changing_the_master_after_a_hit_still_slides_even_after_stop() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let track = Track {
            part: Instrument::Ride.into(),
            cell: "X".parse()?,
            step: StepDuration::QUARTER,
        };
        let long: Sound = Arc::from(vec![0.4_f32; 4800]);
        player.set_arrangement(Arrangement::from_tracks([(track, long)])?)?;
        player.strike(0, Step::Accent)?;
        render(&mut callback, 64);
        player.stop()?;
        player.set_master(StripSettings::new(0.0, EqSettings::FLAT))?;
        let out = render(&mut callback, 512);
        assert!(out.first().is_some_and(|s| *s > 0.39));
        assert!(out.iter().skip(512).all(|s| *s == 0.0));
        Ok(())
    }

    // A flat signal makes level jumps easy to measure. A different ID
    // forces the old voice through the outgoing fade.
    fn steady_ride(level: f32) -> Result<Arrangement, Box<dyn Error>> {
        let track = Track {
            part: Instrument::Ride.into(),
            cell: "X".parse()?,
            step: StepDuration::QUARTER,
        };
        let sound: Sound = Arc::from(vec![level; 4800]);
        Ok(Arrangement::from_tracks([(track, sound)])?.with_track_ids(vec![TrackId(7)]))
    }

    fn muted_replacement() -> Result<Arrangement, Box<dyn Error>> {
        let silent = StripSettings::new(0.0, EqSettings::FLAT);
        Ok(arrangement()?
            .with_track_ids(vec![TrackId(8)])
            .with_strips(vec![silent]))
    }

    #[test]
    fn a_silent_document_cannot_expose_the_previous_muted_tail() -> TestResult {
        for eq in [EqSettings::FLAT, EqSettings::new(6.0, -3.0, 6.0)] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(steady_ride(0.4)?)?;
            player.set_master(StripSettings::new(0.0, eq))?;
            render(&mut callback, 512);
            player.play()?;
            assert!(render(&mut callback, 512).iter().all(|s| *s == 0.0));
            player.set_arrangement(muted_replacement()?)?;
            player.set_master(StripSettings::NEUTRAL)?;
            let out = render(&mut callback, 512);
            assert!(out.iter().all(|s| *s == 0.0));
        }
        Ok(())
    }

    #[test]
    fn one_free_slot_changes_the_groove_before_its_first_sample() -> TestResult {
        for (old, new, id) in [
            (0.0, 0.25, 0),
            (0.25, 0.0, 0),
            (0.0, 0.25, 8),
            (0.25, 0.0, 8),
        ] {
            // Different documents can both have default, positional track IDs.
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(arrangement()?)?;
            player.set_master(StripSettings::new(old, EqSettings::FLAT))?;
            player.play()?;
            // At 120 BPM the next quarter note starts in the next buffer.
            render(&mut callback, 24_000);
            for _ in 1..COMMAND_CAPACITY {
                player.set_tempo(Tempo::new(120)?)?;
            }
            let mix = arrangement()?.with_track_ids(vec![TrackId(id)]);
            let tempo = Tempo::new(180)?;
            let master = StripSettings::new(new, EqSettings::FLAT);
            player.open_pattern(mix, tempo, master)?;
            assert!(matches!(
                player.set_master(master),
                Err(AudioError::QueueFull)
            ));
            let mut out = [0.0; 32];
            let used = allocation_counter::measure(|| callback.process(&mut out));
            assert_eq!((used.count_total, used.count_current), (0, 0));
            let hit = out.first().ok_or("no frame")?;
            assert!((hit - new).abs() < 1e-6, "first sample {hit}, wanted {new}");
            assert_eq!(player.playback().tempo, tempo);
        }
        Ok(())
    }

    #[test]
    fn opening_with_the_same_track_id_restarts_an_independent_clock_at_the_master() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let (master, own) = (Tempo::new(120)?, Tempo::new(60)?);
        let step = StepDuration::QUARTER
            .at_tempo(own, master)
            .ok_or("no step")?;
        let mix = one_step(step)?.with_own_tempo_tracks(master, vec![Some(own)]);
        player.set_arrangement(mix.clone())?;
        player.play()?;
        render(&mut callback, 24_000);
        // Master beat one, halfway through the old track's first beat.
        player.open_pattern(mix, master, StripSettings::NEUTRAL)?;
        let out = render(&mut callback, 16);
        assert!(out.first().is_some_and(|s| *s > 0.9));
        assert_eq!(player.track_position_beats(0), 1.0);
        Ok(())
    }

    #[test]
    fn opening_after_a_cold_wait_starts_the_next_hit_at_its_own_level() -> TestResult {
        for play in [true, false] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(arrangement()?.with_track_ids(vec![TrackId(7)]))?;
            player.play()?;
            render(&mut callback, 16);
            player.stop()?;
            player.set_master(StripSettings::new(0.0, EqSettings::FLAT))?;
            render(&mut callback, 512);
            player.set_arrangement(arrangement()?.with_track_ids(vec![TrackId(8)]))?;
            player.set_master(StripSettings::new(0.25, EqSettings::FLAT))?;
            if play {
                player.play()?;
            } else {
                player.strike(0, Step::Accent)?;
            }
            let out = render(&mut callback, 8);
            let first = *out.first().ok_or("no frame")?;
            assert!((first - 0.25).abs() < 1e-6, "play={play}, first={first}");
        }
        Ok(())
    }

    #[test]
    fn a_replacement_in_one_buffer_keeps_the_outgoing_level_through_its_fade() -> TestResult {
        for wait in [0, 4, 512] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(steady_ride(0.4)?)?;
            player.set_master(StripSettings::new(0.05, EqSettings::FLAT))?;
            player.play()?;
            let last = *render(&mut callback, 512).last().ok_or("no sample")?;
            player.set_master(StripSettings::new(0.0, EqSettings::FLAT))?;
            if wait > 0 {
                render(&mut callback, wait);
            }
            player.set_arrangement(muted_replacement()?)?;
            player.set_master(StripSettings::NEUTRAL)?;
            let out = render(&mut callback, 512);
            let peak = out.iter().copied().fold(0.0_f32, f32::max);
            assert!(peak <= last + 1e-6, "{wait} frames, {last} -> {peak}");
            if wait == 0 {
                assert!(peak > last * 0.7);
            }
            assert!(out.iter().skip(512).all(|s| *s == 0.0));
        }
        Ok(())
    }

    #[test]
    fn a_queued_strip_change_before_the_first_play_sets_the_first_sample() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.set_track_strip(0, StripSettings::new(0.25, EqSettings::FLAT))?;
        player.play()?;
        let first = *render(&mut callback, 8).first().ok_or("no frame")?;
        assert!((first - 0.25).abs() < 1e-6, "{first}");
        Ok(())
    }

    #[test]
    fn opening_a_new_groove_fades_the_outgoing_master_eq_to_silence() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(steady_ride(0.1)?)?;
        player.set_master(StripSettings::new(1.0, EqSettings::new(12.0, 0.0, 0.0)))?;
        player.play()?;
        let last = *render(&mut callback, 512).last().ok_or("no frame")?;
        player.set_arrangement(muted_replacement()?)?;
        player.set_master(StripSettings::NEUTRAL)?;
        let mut out = [0.0; 1024];
        let used = allocation_counter::measure(|| callback.process(&mut out));
        assert_eq!((used.count_total, used.count_current), (0, 0));
        let mut previous = last;
        assert!(last > 0.38);
        for sample in out.iter().step_by(2) {
            assert!((sample - previous).abs() < 0.01, "{previous} -> {sample}");
            previous = *sample;
        }
        assert_eq!(previous.to_bits(), 0.0_f32.to_bits());
        Ok(())
    }

    #[test]
    fn the_master_command_changes_the_sound() -> TestResult {
        let strokes = |settings: Option<StripSettings>| -> Result<Vec<f32>, Box<dyn Error>> {
            let (mut callback, mut player) = wired()?;
            if let Some(settings) = settings {
                player.set_master(settings)?;
            }
            player.set_arrangement(arrangement()?)?;
            player.play()?;
            Ok(render(&mut callback, 512))
        };
        let plain = strokes(None)?;
        let boosted = strokes(Some(StripSettings::new(
            1.0,
            EqSettings::new(12.0, -12.0, 12.0),
        )))?;
        let neutral = strokes(Some(StripSettings::NEUTRAL))?;
        assert_ne!(plain, boosted);
        assert_eq!(plain, neutral);

        // A volume alone changes it too.
        let quiet = strokes(Some(StripSettings::new(0.5, EqSettings::FLAT)))?;
        assert_ne!(plain, quiet);
        Ok(())
    }

    #[test]
    fn a_loud_mix_is_scaled_by_the_master_before_the_limiter_sees_it() -> TestResult {
        // Two tracks at 0.8 each add up to 1.6; a master at 25% must give 0.4,
        // not the 0.25 that clipping the sum first would leave.
        let long: Sound = Arc::from(vec![0.8_f32; 20_000]);
        let loud = || -> Result<Arrangement, Box<dyn Error>> {
            let track = Track {
                part: Instrument::Kick.into(),
                cell: "X".parse::<Cell>()?,
                step: StepDuration::QUARTER,
            };
            Ok(Arrangement::from_tracks([
                (track.clone(), long.clone()),
                (track, long.clone()),
            ])?)
        };
        let (mut callback, mut player) = wired()?;
        player.set_master(StripSettings::new(0.25, EqSettings::FLAT))?;
        player.set_arrangement(loud()?)?;
        player.play()?;
        let out = render(&mut callback, 2_000);
        assert!(out.iter().all(|s| (s - 0.4).abs() < 1e-6));

        // With no master volume, the same mix is limited to below full scale.
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(loud()?)?;
        player.play()?;
        let out = render(&mut callback, 2_000);
        assert!(out.iter().all(|s| *s < 1.0 && *s > 0.9));
        Ok(())
    }

    #[test]
    fn a_settled_master_gain_scales_every_sample() -> TestResult {
        let run = |gain: Option<f32>| -> Result<Vec<f32>, Box<dyn Error>> {
            let (mut callback, mut player) = wired()?;
            let track = Track {
                part: Instrument::Kick.into(),
                cell: "X".parse::<Cell>()?,
                step: StepDuration::QUARTER,
            };
            let long: Vec<f32> = (0..20_000_u16)
                .map(|index| f32::from(index % 100) / 200.0)
                .collect();
            player.set_arrangement(Arrangement::from_tracks([(track, Arc::from(long))])?)?;
            if let Some(gain) = gain {
                player.set_master(StripSettings::new(gain, EqSettings::FLAT))?;
            }
            player.play()?;
            Ok(render(&mut callback, 5_000))
        };
        let plain = run(None)?;
        let quiet = run(Some(0.5))?;
        // After the slide (240 frames, two samples each), every sample is exactly half.
        for (index, (a, b)) in plain.iter().zip(&quiet).enumerate().skip(2 * 300) {
            assert_eq!(b.to_bits(), (a * 0.5).to_bits(), "sample {index}");
        }
        assert!(plain.iter().skip(600).any(|sample| *sample > 0.1));
        Ok(())
    }

    #[test]
    fn the_track_command_changes_only_that_track_without_a_new_arrangement() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        let before = render(&mut callback, 2);
        assert!(before.first().is_some_and(|sample| *sample > 0.1));

        player.set_track_strip(0, StripSettings::new(0.0, EqSettings::FLAT))?;
        // A track that does not exist is ignored.
        player.set_track_strip(MAX_TRACKS + 3, StripSettings::new(0.0, EqSettings::FLAT))?;
        // The kick sounds on every beat: half a second at 120 bpm. After the
        // slide it is silent.
        render(&mut callback, 24_000 - 2);
        let silent = render(&mut callback, 64);
        assert!(silent.iter().all(|sample| *sample == 0.0));
        Ok(())
    }

    #[test]
    fn the_output_latency_is_unknown_until_reported_then_follows_the_callback() -> TestResult {
        let (mut callback, player) = wired()?;
        assert_eq!(player.output_latency(), None);
        // A callback without timestamps leaves it unknown.
        callback.process_with_latency(&mut [0.0; 64], None);
        assert_eq!(player.output_latency(), None);
        callback.process_with_latency(&mut [0.0; 64], Some(Duration::from_micros(5_300)));
        assert_eq!(player.output_latency(), Some(Duration::from_micros(5_300)));
        // A later callback without timestamps keeps the last value.
        callback.process_with_latency(&mut [0.0; 64], None);
        assert_eq!(player.output_latency(), Some(Duration::from_micros(5_300)));
        callback.process_with_latency(&mut [0.0; 64], Some(Duration::ZERO));
        assert_eq!(player.output_latency(), Some(Duration::ZERO));
        // An absurd value is kept apart from "unknown".
        callback.process_with_latency(&mut [0.0; 64], Some(Duration::MAX));
        assert!(player.output_latency().is_some());
        Ok(())
    }

    #[test]
    fn the_buffer_request_stays_inside_what_the_device_supports() {
        let range = |min, max| SupportedBufferSize::Range { min, max };
        let fixed = BufferSize::Fixed;
        assert_eq!(requested_buffer_size(&range(16, 4096)), fixed(256));
        assert_eq!(requested_buffer_size(&range(512, 4096)), fixed(512));
        assert_eq!(requested_buffer_size(&range(16, 128)), fixed(128));
        assert_eq!(requested_buffer_size(&range(256, 256)), fixed(256));
        assert_eq!(
            requested_buffer_size(&SupportedBufferSize::Unknown),
            fixed(256)
        );
        assert_eq!(requested_buffer_size(&range(512, 16)), BufferSize::Default);
    }

    #[test]
    fn any_buffer_length_is_filled_without_changing_the_clock_rate() -> TestResult {
        for frames in [1_usize, 7, 64, 255, 256, 257, 480, 1000] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(arrangement()?)?;
            player.play()?;
            let mut out = vec![-9.0_f32; frames * 2];
            callback.process(&mut out);
            assert!(
                out.iter()
                    .all(|sample| sample.to_bits() != (-9.0_f32).to_bits()),
                "{frames} frames"
            );
            // The next buffer starts where this one ended.
            callback.process(&mut [0.0; 2]);
            let expected = f64::from(u32::try_from(frames)?) / f64::from(RATE) * 2.0;
            assert!((player.position_beats() - expected).abs() < 1e-9);
        }
        Ok(())
    }

    /// A busy pattern must render far inside the time the device allows per
    /// buffer, or the sound would drop out. Runs the same path as the device
    /// callback: sequencer with every track strip active, then an active master strip.
    ///
    /// The timing is only asserted on a quiet machine: neither `CI` (shared
    /// runners) nor `LLVM_PROFILE_FILE` (a coverage run, which slows
    /// everything down) may be set. The buffers are rendered either way. To
    /// run it with the check on: `env -u CI cargo test -p syzygy-player
    /// a_busy_buffer_renders_well_inside_its_deadline -- --nocapture`.
    #[test]
    #[expect(clippy::disallowed_macros, reason = "says what it measured")]
    fn a_busy_buffer_renders_well_inside_its_deadline() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(busy_arrangement()?)?;
        player.set_tempo(Tempo::new(300)?)?;
        player.set_master(StripSettings::new(0.8, EqSettings::new(6.0, -4.0, 8.0)))?;
        player.play()?;

        let mut out = vec![0.0_f32; BUFFER_FRAMES * 2];
        // Let the voices build up before timing.
        for _ in 0..200 {
            callback.process(&mut out);
        }
        let mut times = Vec::with_capacity(2000);
        for _ in 0..2000 {
            let start = Instant::now();
            callback.process(&mut out);
            times.push(start.elapsed());
        }
        assert!(out.iter().any(|sample| *sample != 0.0));
        let median = crate::timing::report(&mut times);
        let deadline = Duration::from_secs(1) * REQUESTED_BUFFER_FRAMES / RATE;
        eprintln!("buffer deadline {deadline:?}");
        let quiet_machine =
            env::var_os("CI").is_none() && env::var_os("LLVM_PROFILE_FILE").is_none();
        assert!(
            !quiet_machine || median < deadline.mul_f64(MAX_SHARE_OF_DEADLINE),
            "median {median:?} of a {deadline:?} deadline"
        );
        Ok(())
    }

    /// Dropping the player must release the stream, or the sound would play on.
    #[test]
    fn dropping_the_player_drops_its_stream() -> TestResult {
        struct Flag(Arc<AtomicBool>);
        impl Drop for Flag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let (_callback, player) = wired()?;
        let player = player.keep_alive(Flag(Arc::clone(&dropped)));
        assert!(!dropped.load(Ordering::Relaxed));
        drop(player);
        assert!(dropped.load(Ordering::Relaxed));
        Ok(())
    }

    #[test]
    fn a_lost_device_marks_the_player_as_failed() -> TestResult {
        let (_callback, player) = wired()?;
        assert!(!player.has_failed());
        player
            .shared
            .record_error(&cpal::Error::new(ErrorKind::DeviceNotAvailable));
        assert!(player.has_failed());
        Ok(())
    }

    #[test]
    fn other_fatal_errors_also_mark_the_player_as_failed() -> TestResult {
        for kind in [ErrorKind::StreamInvalidated, ErrorKind::BackendError] {
            let (_callback, player) = wired()?;
            player.shared.record_error(&cpal::Error::new(kind));
            assert!(player.has_failed(), "{kind:?}");
        }
        Ok(())
    }

    #[test]
    fn errors_that_leave_the_stream_working_are_not_failures() -> TestResult {
        for kind in [
            ErrorKind::Xrun,
            ErrorKind::RealtimeDenied,
            ErrorKind::DeviceChanged,
        ] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(arrangement()?)?;
            player.play()?;
            player.shared.record_error(&cpal::Error::new(kind));
            assert!(!player.has_failed(), "{kind:?}");
            let out = render(&mut callback, 64);
            assert!(out.first().is_some_and(|sample| *sample > 0.0));
            assert_eq!(player.transport(), Transport::Playing);
        }
        Ok(())
    }

    fn recording_notifier() -> (Notifier, mpsc::Receiver<ThreadId>) {
        let (sender, receiver) = mpsc::channel();
        let notify: Notifier = Arc::new(move || {
            let _ = sender.send(std::thread::current().id());
        });
        (notify, receiver)
    }

    /// The error callback can run on the real-time thread, where printing is
    /// not allowed: an overload only counts.
    #[test]
    fn an_overload_is_counted_and_nothing_else() -> TestResult {
        let (notifier, calls) = recording_notifier();
        let (_callback, player) = connect(RATE, 2, Tempo::new(120)?, Some(notifier))?;
        assert_eq!(player.overruns(), 0);
        for _ in 0..3 {
            player
                .shared
                .record_error(&cpal::Error::new(ErrorKind::Xrun));
        }
        assert_eq!(player.overruns(), 3);
        assert!(!player.has_failed());
        // Neither an overload nor a harmless change wakes the creator.
        player
            .shared
            .record_error(&cpal::Error::new(ErrorKind::DeviceChanged));
        assert!(calls.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn a_failed_stream_cannot_play_or_take_another_command() -> TestResult {
        for started in [false, true] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(arrangement()?)?;
            player.play()?;
            if started {
                let first = render(&mut callback, 64);
                assert!(first.first().is_some_and(|sample| *sample > 0.0));
                player.play()?;
            }
            let waiting = player.commands.slots();
            let failure = cpal::Error::new(ErrorKind::BackendError);
            let mut out = [1.0; BUFFER_FRAMES * 2];
            let used = allocation_counter::measure(|| {
                callback.shared.record_error(&failure);
                callback.process(&mut out);
            });
            assert_eq!((used.count_total, used.count_current), (0, 0));
            assert!(out.iter().all(|sample| *sample == 0.0));
            assert_eq!(player.commands.slots(), waiting);
            assert_eq!(player.transport(), Transport::Stopped);
            assert_eq!(player.overruns(), 0);
        }
        Ok(())
    }

    /// The window can take locks and allocate. Neither is safe on the
    /// thread that reports the failure, which can also render the sound.
    #[test]
    fn a_lost_device_wakes_the_creator_once_off_the_audio_thread() -> TestResult {
        let (notify, receiver) = recording_notifier();
        let (mut callback, mut player) = connect(RATE, 2, Tempo::new(120)?, Some(notify))?;
        player.set_arrangement(arrangement()?)?;
        player.play()?;
        render(&mut callback, 256);
        assert!(receiver.try_recv().is_err());

        let error = cpal::Error::new(ErrorKind::DeviceNotAvailable);
        let used = allocation_counter::measure(|| {
            for _ in 0..3 {
                callback.shared.record_error(&error);
            }
        });
        assert!(player.has_failed());
        assert_eq!((used.count_total, used.count_current), (0, 0));
        assert_ne!(receive(&receiver)?, std::thread::current().id());
        assert_eq!(
            receive(&receiver),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        Ok(())
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "only the test waits for the notifier"
    )]
    fn receive(inbox: &mpsc::Receiver<ThreadId>) -> Result<ThreadId, mpsc::RecvTimeoutError> {
        inbox.recv_timeout(Duration::from_secs(5))
    }

    #[test]
    fn a_spurious_wake_leaves_the_notifier_waiting() {
        let state = AtomicU8::new(Failure::OPEN);
        let mut wakes = 0;
        let failed = Failure::wait_for_failure(&state, &mut || {
            wakes += 1;
            if wakes == 2 {
                state.store(Failure::FAILED, Ordering::Release);
            }
        });
        assert!(failed);
        assert_eq!(wakes, 2);
    }

    #[test]
    fn closing_a_healthy_stream_releases_the_notifier_without_a_wake() -> TestResult {
        let (notify, receiver) = recording_notifier();
        let pair = connect(RATE, 2, Tempo::new(120)?, Some(notify))?;
        drop(pair);
        assert_eq!(
            receive(&receiver),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        Ok(())
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(
            AudioError::NoOutputDevice.to_string(),
            "no audio output device available"
        );
        assert!(
            AudioError::UnsupportedFormat(SampleFormat::I16)
                .to_string()
                .contains("32-bit float")
        );
        assert_eq!(
            AudioError::QueueFull.to_string(),
            "the audio command queue is full"
        );
        let thread = AudioError::from(std::io::Error::other("no threads"));
        assert_eq!(
            thread.to_string(),
            "could not start the audio notifier: no threads"
        );
        let backend = AudioError::from(cpal::Error::new(ErrorKind::DeviceBusy));
        assert!(backend.to_string().starts_with("audio system error: "));
    }

    #[test]
    fn a_fractional_frame_of_latency_keeps_the_old_swing_until_the_next_frame() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let old = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::TRIPLET));
        player.set_arrangement(one_step(old)?)?;
        player.play()?;
        render(&mut callback, 14_400);
        player.set_arrangement(one_step(StepDuration::SIXTEENTH)?)?;
        let delay = Some(Duration::from_nanos(5_333_500));
        callback.process_with_latency(&mut [0.0; 512], delay);
        callback.process_with_latency(&mut [0.0; 2], delay);

        assert_eq!(published_grid(&player)?, old);
        // The delay spans 256.008 frames. Truncating to microseconds
        // would show the new grid when only 256 frames have passed.
        assert_eq!(player.playback().latency, delay);
        assert_eq!(
            player.playback().grid_change,
            Some(Duration::from_nanos(20_833))
        );
        callback.process_with_latency(&mut [0.0; 2], delay);
        assert_eq!(published_grid(&player)?, StepDuration::SIXTEENTH);
        assert_eq!(player.playback().grid_change, None);
        Ok(())
    }

    #[test]
    fn a_queued_removal_and_undo_preserve_the_offbeat_without_allocating_or_freeing() -> TestResult
    {
        let (mut callback, mut player) = wired()?;
        let straight = StepDuration::EIGHTH;
        let triplet = straight.swung(Swing::Eighth(SwingAmount::TRIPLET));
        let set = |step| -> Result<_, Box<dyn Error>> {
            Ok(one_step(step)?.with_track_ids(vec![TrackId(45)]))
        };
        player.set_arrangement(set(straight)?)?;
        player.play()?;
        let mut audio = render(&mut callback, 13_000);
        player.set_arrangement(set(triplet)?)?;
        audio.extend(render(&mut callback, 1000));
        player.set_arrangement(Arrangement::default())?;
        player.set_arrangement(set(triplet)?)?;
        let mut next = [0.0; 512];
        let used = allocation_counter::measure(|| callback.process(&mut next));
        assert_eq!((used.count_total, used.count_current), (0, 0));
        audio.extend(next);
        audio.extend(render(&mut callback, 26_001 - 256));
        let frames: Vec<_> = audio
            .iter()
            .step_by(2)
            .enumerate()
            .filter(|(_, v)| v.abs() > 0.000_01)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(frames, [0, 12_000, 24_000, 40_000]);
        Ok(())
    }

    const LAG: Duration = Duration::from_millis(100);

    fn reading_after_edit(frames: usize, bpm: u16) -> Result<(Callback, Player), Box<dyn Error>> {
        let (mut callback, mut player) = wired()?;
        let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::DEFAULT));
        player.set_arrangement(one_step(step)?)?;
        player.play()?;
        render(&mut callback, frames);
        player.set_tempo(Tempo::new(bpm)?)?;
        callback.process_with_latency(&mut [], Some(LAG));
        Ok((callback, player))
    }

    #[test]
    fn heard_clocks_use_only_the_audible_part_of_a_tempo_change() -> TestResult {
        for (frame, bpm, beat, step) in [(20_400, 240, 0.65, 1), (18_000, 60, 0.55, 0)] {
            let (mut callback, player) = reading_after_edit(frame, bpm)?;
            let reading = player.playback();
            let track = reading.tracks.first().copied().flatten().ok_or("track")?;
            assert!((reading.beats - beat).abs() < 1e-12, "{reading:?}");
            assert_eq!(reading.tempo, Tempo::new(120)?);
            assert_eq!(track.tempo, reading.tempo);
            assert_eq!(track.beats, reading.beats);
            assert_eq!(
                track.step.position_at(track.beats).ok_or("step")?.index,
                step
            );
            assert_eq!(reading.grid_change, Some(LAG));
            render(&mut callback, 4_799);
            render(&mut callback, 1);
            assert_eq!(player.playback().tempo, Tempo::new(120)?);
            assert_eq!(
                player.playback().grid_change,
                Some(Duration::from_nanos(20_833))
            );
            render(&mut callback, 1);
            let edge = player.playback();
            assert_eq!(edge.tempo, Tempo::new(bpm)?);
            assert_eq!(edge.grid_change, None);
            assert!((edge.beats - beat - 0.2).abs() < 1e-12);
            render(&mut callback, 1);
            assert!(
                (player.playback().beats - edge.beats - f64::from(bpm) / 2_880_000.0).abs() < 1e-12
            );
        }
        Ok(())
    }

    #[test]
    fn heard_clocks_report_the_oldest_rate_and_recover_after_a_long_drag() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(one_step(StepDuration::QUARTER)?)?;
        player.play()?;
        render(&mut callback, 24_000);
        for bpm in 121..=160 {
            player.set_tempo(Tempo::new(bpm)?)?;
            render(&mut callback, 48);
        }
        // Forty edits a millisecond apart. With 32 previous changes,
        // the oldest retained rate is 128, reached 7 ms after beat one.
        let anchor = 1.0 + (121.0 + 127.0) * 3.5 / 60_000.0;
        callback.process_with_latency(&mut [], Some(LAG));
        let reading = player.playback();
        let row = reading.tracks.first().copied().flatten().ok_or("row")?;
        assert_eq!(reading.tempo, Tempo::new(128)?);
        assert_eq!(reading.grid_change, Some(Duration::from_millis(67)));
        assert!((reading.beats - (anchor - 67.0 * 128.0 / 60_000.0)).abs() < 1e-12);
        assert_eq!((row.tempo, row.beats), (reading.tempo, reading.beats));

        render(&mut callback, 67 * 48);
        render(&mut callback, 1);
        let recovered = player.playback();
        assert!((recovered.beats - anchor).abs() < 1e-12);
        assert_eq!(recovered.grid_change, Some(Duration::from_millis(1)));
        Ok(())
    }

    #[test]
    fn heard_clocks_can_be_halfway_to_the_next_rate() -> TestResult {
        let (mut callback, player) = reading_after_edit(20_400, 240)?;
        render(&mut callback, 2_400);
        render(&mut callback, 1);
        assert_eq!(player.position_beats(), 1.05);
        assert_eq!(player.track_position_beats(0), 1.05);
        let reading = player.playback();
        assert_eq!(reading.beats, 0.75);
        assert_eq!(reading.grid_change, Some(Duration::from_millis(50)));
        Ok(())
    }

    #[test]
    fn heard_clocks_keep_the_phase_before_a_rejoin_at_equal_rates() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let (fast, slow) = (Tempo::new(240)?, Tempo::new(120)?);
        let step = StepDuration::tuplet(5, 2)?;
        let scaled = step.at_tempo(slow, fast).ok_or("scale")?;
        player.set_tempo(fast)?;
        player.set_arrangement(one_step(scaled)?.with_own_tempo_tracks(fast, vec![Some(slow)]))?;
        player.play()?;
        render(&mut callback, 18_000);
        player.set_tempo(slow)?;
        render(&mut callback, 6_000);
        player.set_arrangement(one_step(step)?)?;
        callback.process_with_latency(&mut [0.; 2], Some(LAG));
        let reading = player.playback();
        let track = reading.tracks.first().copied().flatten().ok_or("track")?;
        assert!(track.shifted);
        assert_eq!(track.beats, 0.8);
        assert_eq!(track.step.position_at(track.beats).ok_or("step")?.index, 2);
        assert_eq!(reading.beats, 1.55);
        assert_eq!(reading.grid_change, Some(LAG));
        assert_eq!(player.track_position_beats(0), 1.75);
        Ok(())
    }

    #[test]
    fn heard_clocks_wait_for_a_fractional_count_click() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
        player.set_tempo(Tempo::new(134)?)?;
        player.play()?;
        render(&mut callback, 21_493);
        callback.process_with_latency(&mut [0.0; 2], Some(Duration::from_micros(5)));
        assert!(player.playback().beats < -3.0);
        render(&mut callback, 1);
        assert!(player.playback().beats >= -3.0);
        Ok(())
    }

    #[test]
    fn a_new_bar_is_heard_at_the_next_click_even_if_the_count_was_cancelled() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let bar = |player: &Player| player.playback().count_bar.map(BeatsPerBar::get);
        player.set_metronome(Some(metronome(ClickSound::Click, 3)?))?;
        player.play()?;
        render(&mut callback, 12_000);
        player.set_metronome(Some(metronome(ClickSound::Click, 7)?))?;
        // Cross the next click in the middle of the buffer.
        render(&mut callback, 14_400);
        assert_eq!(bar(&player), Some(3));
        callback.process_with_latency(&mut vec![0.; 4_800], Some(LAG));
        assert_eq!(bar(&player), Some(3));
        assert_eq!(
            player.playback().grid_change,
            Some(Duration::from_millis(50))
        );
        player.set_metronome(None)?;
        render(&mut callback, 4_800);
        assert_eq!(bar(&player), Some(7));
        assert_eq!(player.playback().beats, -2.0);
        assert_eq!(player.playback().grid_change, Some(LAG));
        render(&mut callback, 1);
        assert_eq!(bar(&player), None);
        assert_eq!(player.playback().beats, 0.0);
        Ok(())
    }

    #[test]
    fn a_bar_change_on_the_click_is_published_before_rendering_that_buffer() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_metronome(Some(metronome(ClickSound::Click, 3)?))?;
        player.play()?;
        render(&mut callback, 24_000);
        player.set_metronome(Some(metronome(ClickSound::Click, 7)?))?;
        render(&mut callback, 48_000);
        assert_eq!(player.playback().count_bar, BeatsPerBar::new(7));
        assert_eq!(player.playback().start, -3.0);
        render(&mut callback, 1);
        assert_eq!(player.playback().beats, 0.0);
        assert_eq!(player.playback().count_bar, None);
        Ok(())
    }

    #[test]
    fn heard_clocks_keep_the_original_start_until_a_cancelled_count_is_heard() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
        player.set_tempo(Tempo::new(120)?)?;
        player.play()?;
        render(&mut callback, 12_000);
        player.set_metronome(None)?;
        callback.process_with_latency(&mut vec![0.0; 4_800 * 2], Some(LAG));
        let click = player.playback();
        assert_eq!(player.start_beats(), 0.0);
        assert_eq!((click.start, click.beats), (-4.0, -3.7));
        render(&mut callback, 1);
        assert_eq!(
            (player.playback().start, player.playback().beats),
            (0.0, 0.0)
        );
        Ok(())
    }

    #[test]
    fn heard_clocks_keep_the_count_before_zero_even_without_tracks() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
        player.set_tempo(Tempo::new(240)?)?;
        player.play()?;
        render(&mut callback, 47_400);
        player.set_tempo(Tempo::new(120)?)?;
        callback.process_with_latency(&mut [0.; 2_400], Some(LAG));
        assert_eq!(player.playback().grid_change, Some(LAG));
        render(&mut callback, 2_400);
        let downbeat = player.playback();
        assert!((downbeat.beats + 0.35).abs() < 1e-12);
        assert_eq!(downbeat.tempo, Tempo::new(240)?);
        render(&mut callback, 1);
        let reading = player.playback();
        assert!((reading.beats + 0.15).abs() < 1e-12);
        assert_eq!(reading.tempo, Tempo::new(240)?);
        assert_eq!(reading.grid_change, Some(Duration::from_millis(25)));
        render(&mut callback, 2_399);
        render(&mut callback, 1);
        assert_eq!(player.playback().beats, 0.0);
        assert_eq!(player.playback().tempo, Tempo::new(120)?);
        Ok(())
    }

    #[test]
    fn heard_clocks_distinguish_the_rounded_offbeat_from_its_neighbours() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::new(74).ok_or("74")?));
        player.set_tempo(Tempo::new(134)?)?;
        player.set_arrangement(one_step(step)?)?;
        player.play()?;
        let out = render(&mut callback, 16_383);
        assert!(out.get(15_904 * 2).is_some_and(|sample| *sample > 0.0));
        for expected in [0, 1, 1] {
            callback.process_with_latency(&mut [0.; 2], Some(Duration::from_millis(10)));
            let reading = player.playback();
            let track = reading.tracks.first().copied().flatten().ok_or("track")?;
            assert!(!track.shifted);
            assert_eq!(
                track.step.position_at(track.beats).ok_or("step")?.index,
                expected
            );
        }
        Ok(())
    }

    #[test]
    fn heard_clocks_wait_for_a_stroke_rounded_up_to_the_following_frame() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let step = StepDuration::EIGHTH.swung(Swing::Eighth(SwingAmount::new(74).ok_or("74")?));
        player.set_tempo(Tempo::new(125)?)?;
        player.set_arrangement(one_step(step)?)?;
        player.play()?;
        let out = render(&mut callback, 17_530);
        assert!(out.get(17_050 * 2).is_some_and(|sample| *sample > 0.0));
        // At listener frame 17,049.76 the mathematical boundary has
        // passed, but the impulse on frame 17,050 has not.
        for expected in [0, 1] {
            callback.process_with_latency(&mut [0.; 2], Some(Duration::from_micros(10_005)));
            let reading = player.playback();
            let track = reading.tracks.first().copied().flatten().ok_or("track")?;
            assert!(!track.shifted);
            assert_eq!(
                track.step.position_at(track.beats).ok_or("step")?.index,
                expected
            );
        }
        Ok(())
    }

    fn independent(bpm: u16) -> Result<Arrangement, Box<dyn Error>> {
        let master = Tempo::new(120)?;
        let tempo = Tempo::new(bpm)?;
        let grid = StepDuration::QUARTER
            .at_tempo(tempo, master)
            .ok_or("grid")?;
        Ok(one_step(grid)?.with_own_tempo_tracks(master, vec![Some(tempo)]))
    }

    #[test]
    fn only_a_rendered_rate_change_after_the_count_can_shift_a_track() -> TestResult {
        let (mut callback, mut player) = wired()?;
        let shifted = |player: &Player| {
            player
                .playback()
                .tracks
                .first()
                .copied()
                .flatten()
                .map(|t| t.shifted)
        };
        player.set_arrangement(independent(120)?)?;
        player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
        player.play()?;
        render(&mut callback, 96_000);
        player.set_arrangement(independent(240)?)?;
        render(&mut callback, 1);
        assert_eq!(shifted(&player), Some(false));
        // Undo before a frame of the new tempo is rendered.
        player.set_arrangement(independent(239)?)?;
        player.set_arrangement(independent(240)?)?;
        render(&mut callback, 1);
        assert_eq!(shifted(&player), Some(false));
        // Even a one-BPM change after two frames eventually reaches the listener.
        player.set_arrangement(independent(239)?)?;
        callback.process_with_latency(&mut [0.; 96], Some(Duration::from_millis(1)));
        assert_eq!(shifted(&player), Some(false));
        render(&mut callback, 1);
        assert_eq!(shifted(&player), Some(true));
        player.stop()?;
        player.play()?;
        render(&mut callback, 96_100);
        render(&mut callback, 1);
        assert_eq!(shifted(&player), Some(false));
        Ok(())
    }

    #[test]
    fn extrapolating_an_exhausted_master_clock_cannot_confirm_a_phase_shift() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(independent(90)?)?;
        player.play()?;
        render(&mut callback, 24_000);
        for bpm in 121..=160 {
            player.set_tempo(Tempo::new(bpm)?)?;
            render(&mut callback, 48);
        }
        let shifted = |player: &Player| {
            player
                .playback()
                .tracks
                .first()
                .copied()
                .flatten()
                .map(|t| t.shifted)
        };
        callback.process_with_latency(&mut [0.; 2], Some(LAG));
        assert_eq!(shifted(&player), Some(false));
        // At the oldest retained transition the 90 BPM clock and the
        // edited master once again have exact positions to compare.
        render(&mut callback, 67 * 48 - 1);
        render(&mut callback, 1);
        assert_eq!(shifted(&player), Some(true));
        Ok(())
    }

    #[test]
    fn an_edit_after_the_downbeat_drain_keeps_the_first_buffers_phase() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(independent(120)?)?;
        player.set_metronome(Some(metronome(ClickSound::Click, 4)?))?;
        player.play()?;
        for _ in 0..375 {
            render(&mut callback, 256);
        }
        assert_eq!(player.transport(), Transport::CountingIn);
        // Pause the downbeat callback after its queue drain, and let the window submit a change.
        callback.handle_commands();
        player.set_arrangement(independent(240)?)?;
        assert_eq!(player.transport(), Transport::CountingIn);
        callback.mixer.render(&mut [0.0; 256]);
        callback
            .shared
            .record_transport(callback.mixer.sequencer().transport());
        assert_eq!(player.transport(), Transport::Playing);
        render(&mut callback, 256);
        render(&mut callback, 1);
        let snap = player.playback();
        let row = snap.tracks.first().copied().flatten().ok_or("no track")?;
        assert_eq!(row.tempo, Tempo::new(240)?);
        assert!((snap.beats - 512.0 / 24000.0).abs() < 1e-10);
        assert!((row.beats - 768.0 / 24000.0).abs() < 1e-10);
        assert!((row.beats - 2.0 * snap.beats).abs() > 0.01);
        assert!(row.shifted);
        Ok(())
    }

    #[test]
    fn the_first_deadline_wins_whether_master_or_track_changes_first() -> TestResult {
        for master_first in [true, false] {
            let (mut callback, mut player) = wired()?;
            player.set_arrangement(independent(90)?)?;
            player.play()?;
            render(&mut callback, 24000);
            for is_master in [master_first, !master_first] {
                if is_master {
                    player.set_tempo(Tempo::new(160)?)?;
                } else {
                    player.set_arrangement(independent(150)?)?;
                }
                callback
                    .process_with_latency(&mut vec![0.0; 4800], Some(Duration::from_millis(100)));
            }
            assert_eq!(
                player.playback().grid_change,
                Some(Duration::from_millis(50))
            );
            render(&mut callback, 2400);
            assert_eq!(
                player.playback().grid_change,
                Some(Duration::from_millis(50))
            );
            render(&mut callback, 1);
            assert_eq!(player.playback().grid_change, None);
        }
        Ok(())
    }

    #[test]
    fn restoring_a_track_after_a_buffer_announces_its_first_audible_frame() -> TestResult {
        let (mut callback, mut player) = wired()?;
        player.set_arrangement(independent(60)?)?;
        player.play()?;
        render(&mut callback, 2400);
        player.set_arrangement(Arrangement::default())?;
        render(&mut callback, 9600);
        player.set_arrangement(independent(60)?)?;
        // A 46 ms stereo buffer at 48 kHz. Publication precedes rendering.
        callback.process_with_latency(&mut vec![0.; 4416], Some(Duration::from_millis(100)));
        let first = player.playback();
        render(&mut callback, 2592);
        let second = player.playback();
        render(&mut callback, 1);
        let heard = player.playback();
        let shifted = |p: Playback| p.tracks.first().copied().flatten().map(|t| t.shifted);
        assert_eq!(shifted(first), Some(false));
        assert_eq!(shifted(second), Some(false));
        assert_eq!(shifted(heard), Some(true));
        assert_eq!(heard.grid_change, None);
        assert_eq!(second.grid_change, Some(Duration::from_millis(54)));
        assert_eq!(first.grid_change, Some(Duration::from_millis(100)));
        Ok(())
    }
}
