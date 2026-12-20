use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{OutputCallbackInfo, SampleFormat, Stream};
use drumapp_engine::Tempo;
use rtrb::{Consumer, Producer, PushError, RingBuffer};
use thiserror::Error;

use crate::arrangement::Arrangement;
use crate::eq::{EqSettings, Equalizer};
use crate::sequencer::Sequencer;

/// How many commands can wait for the audio thread.
const COMMAND_CAPACITY: usize = 64;
/// How many replaced arrangements can wait to be dropped on the UI thread.
const RETIRED_CAPACITY: usize = 8;
/// Frames rendered at a time; bigger device buffers are processed in chunks.
const SCRATCH_FRAMES: usize = 4096;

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
    /// The audio system reported an error.
    #[error("audio system error: {0}")]
    Backend(#[from] cpal::Error),
}

/// A request from the UI thread to the audio thread.
enum Command {
    Play,
    Stop,
    SetTempo(Tempo),
    SetEq(EqSettings),
    SetArrangement(Arrangement),
}

/// Values the audio thread publishes for the UI to read without locking.
struct Shared {
    /// The `f64` position in beats, stored as its bits.
    position_bits: AtomicU64,
    playing: AtomicBool,
}

/// Everything the audio callback owns. It is moved onto the audio thread.
struct Callback {
    sequencer: Sequencer,
    /// Tone control for the mono mix; a true bypass while flat.
    equalizer: Equalizer,
    commands: Consumer<Command>,
    retired: Producer<Arrangement>,
    /// A replaced arrangement that did not fit in `retired`. Keeping it here
    /// means it is never dropped on the audio thread.
    spare: Option<Arrangement>,
    shared: Arc<Shared>,
    scratch: Vec<f32>,
    channels: usize,
}

impl Callback {
    /// Fills one device buffer of interleaved frames.
    fn process(&mut self, data: &mut [f32]) {
        self.handle_commands();
        for chunk in data.chunks_mut(SCRATCH_FRAMES * self.channels) {
            let frames = chunk.len() / self.channels;
            let Some(mono) = self.scratch.get_mut(..frames) else {
                chunk.fill(0.0);
                continue;
            };
            self.sequencer.render(mono);
            // After the mix, before it is copied to every channel.
            self.equalizer.process(mono);
            for (frame, sample) in chunk.chunks_exact_mut(self.channels).zip(mono.iter()) {
                frame.fill(*sample);
            }
        }
        self.shared.position_bits.store(
            self.sequencer.position_beats_f64().to_bits(),
            Ordering::Relaxed,
        );
        self.shared
            .playing
            .store(self.sequencer.is_playing(), Ordering::Relaxed);
    }

    fn handle_commands(&mut self) {
        loop {
            self.flush_spare();
            // While a retired arrangement is stuck, leave further commands queued
            // (a new arrangement would retire yet another one).
            if self.spare.is_some() {
                break;
            }
            let Ok(command) = self.commands.pop() else {
                break;
            };
            match command {
                Command::Play => self.sequencer.play(),
                Command::Stop => self.sequencer.stop(),
                Command::SetTempo(tempo) => self.sequencer.set_tempo(tempo),
                Command::SetEq(settings) => self.equalizer.set(settings),
                Command::SetArrangement(arrangement) => {
                    let old = self.sequencer.set_arrangement(arrangement);
                    self.retire(old);
                }
            }
        }
    }

    /// Hands a replaced arrangement back to the UI thread, or parks it in `spare`.
    fn retire(&mut self, arrangement: Arrangement) {
        if let Err(PushError::Full(arrangement)) = self.retired.push(arrangement) {
            self.spare = Some(arrangement);
        }
    }

    fn flush_spare(&mut self) {
        if let Some(arrangement) = self.spare.take() {
            self.retire(arrangement);
        }
    }
}

/// Plays an [`Arrangement`] through the default audio output.
///
/// All methods are meant for the UI thread. They talk to the audio thread
/// through a lock-free queue, so they never block it.
pub struct Player {
    /// Keeps the audio stream alive; dropping the player stops the sound.
    _stream: Stream,
    commands: Producer<Command>,
    retired: Consumer<Arrangement>,
    shared: Arc<Shared>,
    sample_rate: u32,
}

impl Player {
    /// Opens the default output device and starts a silent, stopped stream.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::NoOutputDevice`] when there is no output device,
    /// [`AudioError::UnsupportedFormat`] when it does not take `f32` samples,
    /// and [`AudioError::Backend`] when the audio system refuses to open or
    /// start the stream.
    pub fn new(tempo: Tempo) -> Result<Self, AudioError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;
        let supported = device.default_output_config()?;
        if supported.sample_format() != SampleFormat::F32 {
            return Err(AudioError::UnsupportedFormat(supported.sample_format()));
        }
        let config = supported.config();
        let sample_rate = config.sample_rate;

        // Everything is built before the stream starts, so the audio thread
        // never has to allocate.
        let (command_tx, command_rx) = RingBuffer::new(COMMAND_CAPACITY);
        let (retired_tx, retired_rx) = RingBuffer::new(RETIRED_CAPACITY);
        let shared = Arc::new(Shared {
            position_bits: AtomicU64::new(0.0_f64.to_bits()),
            playing: AtomicBool::new(false),
        });
        let mut callback = Callback {
            sequencer: Sequencer::new(sample_rate, tempo),
            equalizer: Equalizer::new(sample_rate),
            commands: command_rx,
            retired: retired_tx,
            spare: None,
            shared: Arc::clone(&shared),
            scratch: vec![0.0; SCRATCH_FRAMES],
            channels: usize::from(config.channels.max(1)),
        };

        let stream = device.build_output_stream(
            config,
            move |data: &mut [f32], _: &OutputCallbackInfo| callback.process(data),
            // Not the audio thread, so printing is fine here.
            |error| eprintln!("audio stream error: {error}"),
            None,
        )?;
        stream.play()?;

        Ok(Self {
            _stream: stream,
            commands: command_tx,
            retired: retired_rx,
            shared,
            sample_rate,
        })
    }

    /// Restarts playback from beat 0.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn play(&mut self) -> Result<(), AudioError> {
        self.send(Command::Play)
    }

    /// Stops new strokes; sounds already playing ring out.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn stop(&mut self) -> Result<(), AudioError> {
        self.send(Command::Stop)
    }

    /// Changes the tempo without losing the musical position.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_tempo(&mut self, tempo: Tempo) -> Result<(), AudioError> {
        self.send(Command::SetTempo(tempo))
    }

    /// Changes the master equalizer. Flat settings leave the sound untouched.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    pub fn set_eq(&mut self, settings: EqSettings) -> Result<(), AudioError> {
        self.send(Command::SetEq(settings))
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
        // Old arrangements come back from the audio thread so they are freed here.
        while self.retired.pop().is_ok() {}
        self.send(Command::SetArrangement(arrangement))
    }

    /// The current position in beats, for display.
    #[must_use]
    pub fn position_beats(&self) -> f64 {
        f64::from_bits(self.shared.position_bits.load(Ordering::Relaxed))
    }

    /// Whether the audio thread is scheduling strokes.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    /// The sample rate of the output device, in Hz.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn send(&mut self, command: Command) -> Result<(), AudioError> {
        self.commands
            .push(command)
            .map_err(|_| AudioError::QueueFull)
    }
}
