//! The link to the audio thread: the sound output, what it was last given,
//! and a Play or Stop it has not taken yet.
//!
//! What has to be sent is not noted when something changes. It is found by
//! comparing what is asked for now ([`Wanted`]) with what the output
//! accepted last, so no change can be forgotten on the way.

use std::time::{Duration, Instant};

use syzygy_audio::{Arrangement, ClickCache, StripSettings, Transport};
use syzygy_document::arrangement::{Playback, Snapshot, Tracks};
use syzygy_document::metronome::MetronomeChoice;
use syzygy_document::model::{Position, StripChoice};
use syzygy_engine::{Step, Tempo};
use syzygy_player::AudioError;

use crate::host::{AudioOutput, Host};
use syzygy::transport::PendingCommand;
pub use syzygy::transport::{Command, RETRY_INTERVAL};

/// While there is no sound output (none could be opened, or it was lost), a
/// new one is tried at most this often, so a device that stays away cannot
/// keep the program busy.
pub const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);
const LOST: &str = "Audio device was lost. Trying to reconnect… You can still edit patterns.";

fn no_sound(error: impl std::fmt::Display) -> String {
    format!("No sound: {error}. You can still edit patterns.")
}

/// Device readings for display. The sequencer already compensates the playhead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    pub latency: Option<Duration>,
    pub buffer: Option<Duration>,
    pub sample_rate: u32,
    pub overruns: u64,
}

/// Everything that the audio thread is to have.
#[derive(Debug, Clone)]
pub struct Wanted {
    /// What the pattern asks for.
    pub pattern: Snapshot,
    /// How the metronome is set.
    pub metronome: MetronomeChoice,
}

/// Until a replacement is ready, keep the old tracks and tempo together.
pub enum Update {
    Unchanged,
    Preparing,
    Replace(Arrangement),
}

/// What the output accepted last, part by part. Keep the last accepted
/// clocks available while a replacement waits for room.
#[derive(Debug, Default)]
struct Sent {
    /// Last accepted tracks, retained even while a replacement is refused.
    arrangement: Option<Tracks>,
    /// A refusal or a file change requires a fresh arrangement even
    /// after Undo restores the last accepted settings.
    rebuild: bool,
    /// Last rate accepted by this device, even during a forced resend.
    tempo: Option<Tempo>,
    resend_tempo: bool,
    /// Keep the accepted gain and EQ until the output takes new ones.
    master: Option<StripChoice>,
    resend_master: bool,
    /// The strip of each track. An arrangement carries every one, so this has
    /// one entry per track of the arrangement.
    strips: Vec<StripSettings>,
    /// The metronome, or `None` when the output has none, like one that is new.
    metronome: Option<MetronomeChoice>,
}

impl Sent {
    fn needs_tempo(&self, bpm: Tempo) -> bool {
        self.resend_tempo || self.tempo != Some(bpm)
    }

    fn needs_master(&self, master: StripChoice) -> bool {
        self.resend_master || self.master != Some(master)
    }

    /// Whether the arrangement given last is the one `wanted` asks for.
    fn has_arrangement(&self, wanted: &Snapshot) -> bool {
        !self.rebuild
            && self
                .arrangement
                .as_ref()
                .is_some_and(|sent| sent.same_playback(wanted.playback().tracks))
    }

    /// Tests compare the accepted state independently of the next delivery.
    #[cfg(test)]
    fn lacks(&self, wanted: &Wanted) -> bool {
        let Wanted { pattern, metronome } = wanted;
        // Every part by its name, so that a new one cannot be forgotten here.
        let Playback {
            tracks: _,
            bpm,
            master,
            strips,
        } = pattern.playback();
        !self.has_arrangement(pattern)
            || self.needs_tempo(bpm)
            || self.needs_master(master)
            || self.strips != strips
            || self.metronome != switched_on(*metronome)
    }

    /// Gives `output` what differs from `wanted`: the `arrangement`, if one is
    /// given, then the tempo, the master, the strips and the metronome. Stops at the first
    /// refusal, and counts only what was accepted as sent.
    ///
    /// An arrangement that is refused is asked for again, even if the model
    /// goes back to what the output has. Building one says which sound files
    /// could not be loaded, and only building the next one takes that back.
    fn send(
        &mut self,
        output: &mut dyn AudioOutput,
        clicks: &mut ClickCache,
        wanted: &Wanted,
        update: Update,
    ) -> Result<(), AudioError> {
        let Wanted {
            pattern: wanted,
            metronome,
        } = wanted;
        let Playback {
            tracks,
            bpm,
            master,
            strips,
        } = wanted.playback();
        let preparing = matches!(update, Update::Preparing);
        if let Update::Replace(arrangement) = update {
            self.rebuild = true;
            output.set_arrangement(arrangement)?;
            self.rebuild = false;
            // Install a new document's master even when it equals the last
            // one. Another Open before the retry still needs the old EQ.
            self.resend_master |= self.arrangement.is_none();
            self.arrangement = Some(tracks.clone());
            // The new arrangement carries every track's strip.
            strips.clone_into(&mut self.strips);
        }
        if !preparing && self.needs_tempo(bpm) {
            output.set_tempo(bpm)?;
            self.tempo = Some(bpm);
            self.resend_tempo = false;
        }
        // A fresh device has no groove or tails to control yet. On Open
        // the old groove can still sound, but its row IDs are unrelated.
        let master = if self.arrangement.is_some() {
            master
        } else if self.tempo.is_some() {
            // Even a boost to just one band can turn the old groove up.
            StripChoice::new(0, self.master.map_or_default(|sent| sent.eq))
        } else {
            return Ok(());
        };
        if self.needs_master(master) {
            output.set_master(master.to_settings())?;
            self.master = Some(master);
            self.resend_master = false;
        }
        for (index, sent) in self.strips.iter_mut().enumerate() {
            let strip = if preparing {
                self.arrangement
                    .as_ref()
                    .and_then(|accepted| wanted.strip_for(accepted, index))
                    .unwrap_or_else(|| StripSettings::new(0.0, (*sent).eq()))
            } else {
                strips.get(index).copied().unwrap_or(*sent)
            };
            if *sent != strip {
                output.set_track_strip(index, strip)?;
                *sent = strip;
            }
        }
        let wanted = switched_on(*metronome);
        if self.metronome != wanted {
            output.set_metronome(metronome.to_play_with(output.sample_rate(), clicks))?;
            self.metronome = wanted;
        }
        Ok(())
    }
}

/// The metronome that the output is to have: how it is set while it is off is
/// nothing to the output.
fn switched_on(metronome: MetronomeChoice) -> Option<MetronomeChoice> {
    metronome.on.then_some(metronome)
}

/// The sound output and everything about the state of the talk with it.
pub struct AudioLink {
    /// The sound output, or `None` when it could not be opened.
    output: Option<Box<dyn AudioOutput>>,
    /// Why there is no sound, or the last audio problem, for the notice.
    error: Option<String>,
    /// When a sound output was last tried while there was none.
    last_reconnect: Option<Instant>,
    /// A command to retry or a Play awaiting the first buffer.
    waiting: PendingCommand,
    /// What the output was last given.
    sent: Sent,
    /// Prepared clicks can be reused even when the queue refused the command.
    clicks: ClickCache,
}

impl AudioLink {
    /// Tries to open the sound output through `host`, at `tempo`. It was given
    /// nothing yet.
    #[must_use]
    pub fn new(host: &mut dyn Host, tempo: Tempo) -> Self {
        let (output, error) = match host.open_audio(tempo) {
            Ok(output) => (Some(output), None),
            Err(error) => (None, Some(no_sound(error))),
        };
        let last_reconnect = output.is_none().then(|| host.now());
        Self {
            output,
            error,
            last_reconnect,
            waiting: PendingCommand::None,
            sent: Sent::default(),
            clicks: ClickCache::default(),
        }
    }

    /// The output, unless there is none or it was lost.
    fn usable(&self) -> Option<&dyn AudioOutput> {
        self.output.as_deref().filter(|output| !output.has_failed())
    }

    /// Whether there is no output that works, so a new one is being looked for.
    #[must_use]
    pub fn searching(&self) -> bool {
        self.usable().is_none()
    }

    /// The sentence for the user, if there is a problem with the sound.
    #[must_use]
    pub fn notice(&self) -> Option<String> {
        if self
            .output
            .as_ref()
            .is_some_and(|output| output.has_failed())
        {
            Some(LOST.to_owned())
        } else {
            self.error.clone()
        }
    }

    /// The window can be hidden when the device goes away. Release the
    /// stream even then, without waiting for the next reconnection attempt.
    pub fn release_failed_output(&mut self) {
        if self.output.take_if(|output| output.has_failed()).is_some() {
            self.error = Some(LOST.to_owned());
            self.waiting = PendingCommand::None;
            self.sent = Sent::default();
        }
    }

    /// If there is no sound output, or it was lost, tries to open a new one, at
    /// most once per [`RECONNECT_INTERVAL`].
    ///
    /// The new output knows nothing yet, so everything is sent to it. It starts
    /// stopped: whoever was playing presses Play again. A command that was still
    /// waiting is given up, so that sound does not start on another device
    /// without being asked for. Release the failed device before trying to
    /// open another stream, keeping its explanation until one works.
    /// Returns whether a new output took its place.
    pub fn reconnect_if_needed(&mut self, host: &mut dyn Host, tempo: Tempo, now: Instant) -> bool {
        self.release_failed_output();
        if self.output.is_some() {
            return false;
        }
        let too_soon = self
            .last_reconnect
            .is_some_and(|last| now.saturating_duration_since(last) < RECONNECT_INTERVAL);
        if too_soon {
            return false;
        }
        self.last_reconnect = Some(now);
        let Ok(output) = host.open_audio(tempo) else {
            return false;
        };
        self.output = Some(output);
        self.error = None;
        self.waiting = PendingCommand::None;
        self.sent = Sent::default();
        true
    }

    /// What the output is doing; `None` without an output that works. A
    /// lost output still says "playing", so it is not asked.
    #[must_use]
    pub fn transport(&self) -> Option<Transport> {
        self.usable().map(AudioOutput::transport)
    }

    /// The action to offer for the output state drawn this frame.
    pub fn button(&self, reported: Transport) -> Command {
        self.waiting.button(reported)
    }

    /// The last press asked for Stop and the queue has yet to accept it.
    pub fn stopping(&self) -> bool {
        self.waiting.command() == Some(Command::Stop)
    }

    /// Play was accepted but the output has not published the first buffer.
    #[must_use]
    pub fn awaiting_play(&self) -> bool {
        matches!(self.waiting, PendingCommand::PlaySent)
    }

    /// Whether a change of sound may be heard on its own. Even after Play
    /// enters the queue, the output says it is stopped until the first buffer.
    /// A preview would then fall between the beats of the count-in or the groove.
    #[must_use]
    pub fn can_preview(&self) -> bool {
        self.waiting.can_preview(self.transport())
    }

    /// Match the already delayed clocks to their rows, including after a move.
    #[must_use]
    pub fn heard_position(&self, model: &syzygy_document::model::Model) -> Option<Position> {
        let clocks = self.usable()?.playback();
        Some(syzygy::transport::heard_position(&clocks, model))
    }

    /// Show readings only for the current working output.
    #[must_use]
    pub fn output_info(&self) -> Option<OutputInfo> {
        let output = self.usable()?;
        Some(OutputInfo {
            latency: output.output_latency(),
            buffer: output.buffer_duration(),
            sample_rate: output.sample_rate(),
            overruns: output.overruns(),
        })
    }

    /// How often the positions are published; zero while that is not known.
    #[must_use]
    pub fn buffer_duration(&self) -> Duration {
        self.output
            .as_ref()
            .and_then(|output| output.buffer_duration())
            .unwrap_or_default()
    }

    /// The sample rate to build an arrangement at, if one has to be built and
    /// sent for `wanted`; `None` without an output that works, too.
    #[must_use]
    pub fn arrangement_needed(&self, wanted: &Snapshot) -> Option<u32> {
        self.usable()
            .filter(|_| !self.sent.has_arrangement(wanted))
            .map(AudioOutput::sample_rate)
    }

    /// The clocks and voices the device accepted, even after a later refusal.
    pub fn accepted_tracks(&self) -> Option<&Tracks> {
        self.sent.arrangement.as_ref()
    }

    /// A new bar or cancellation warrants a fresh count reading.
    #[must_use]
    pub fn accepted_bar(&self) -> Option<syzygy_engine::BeatsPerBar> {
        self.sent.metronome.map(|choice| choice.beats_per_bar)
    }

    /// Last master tempo the output took, even if it has yet to publish it.
    #[must_use]
    pub fn accepted_tempo(&self) -> Option<Tempo> {
        self.sent.tempo
    }

    /// Whether the arrangement given last is the one `wanted` asks for.
    #[must_use]
    pub fn has_arrangement(&self, wanted: &Snapshot) -> bool {
        self.sent.has_arrangement(wanted)
    }

    /// Whether there is something in `wanted` the audio thread has not been given yet.
    #[cfg(test)]
    #[must_use]
    pub fn pending(&self, wanted: &Wanted) -> bool {
        self.sent.lacks(wanted)
    }

    /// Gives the audio thread what it does not have of `wanted`, with the
    /// `arrangement` that [`arrangement_needed`](Self::arrangement_needed)
    /// asked for.
    ///
    /// A part counts as sent only once it was accepted, so a full queue just
    /// means trying again on the next frame. After a refused arrangement, a
    /// new one is asked for whatever the model says by then, because building
    /// one has effects of its own (the warning about a sound file that failed)
    /// that only the next one takes back. Nothing is sent to a lost output:
    /// its replacement gets everything. Returns whether the queue refused
    /// something.
    pub fn send(&mut self, wanted: &Wanted, update: Update) -> bool {
        let Some(output) = self.output.as_mut().filter(|output| !output.has_failed()) else {
            return false;
        };
        let result = self
            .sent
            .send(output.as_mut(), &mut self.clicks, wanted, update);
        let refused = matches!(result, Err(AudioError::QueueFull));
        self.report(result);
        refused
    }

    /// Has the arrangement sent again although the model may not have changed:
    /// a sound file behind it did, or the user asked for its sounds (Play, or a
    /// file that was picked).
    pub fn forget_arrangement(&mut self) {
        self.sent.rebuild = true;
    }

    /// An accepted Play may still need a Stop before the first buffer.
    pub fn cancel_play(&mut self) {
        self.waiting.cancel_play();
    }

    /// Has everything of the pattern sent again, as to an output that was given
    /// nothing. The metronome is no part of it, and the output keeps the one it has.
    pub fn forget_pattern(&mut self) {
        self.cancel_play();
        self.sent = Sent {
            tempo: self.sent.tempo,
            resend_tempo: true,
            master: self.sent.master,
            metronome: self.sent.metronome,
            ..Sent::default()
        };
    }

    /// Has the track at `track` heard once, with a stroke of `step`. Returns
    /// whether the audio thread's queue refused it, so it is worth another try.
    /// Without an output that works there is nothing to try.
    pub fn strike(&mut self, track: usize, step: Step) -> bool {
        self.try_once(|output| output.strike(track, step))
    }

    /// Has the click of the metronome heard once. Returns the same as
    /// [`strike`](Self::strike).
    pub fn click(&mut self) -> bool {
        self.try_once(|output| output.click())
    }

    fn try_once(
        &mut self,
        ask: impl FnOnce(&mut dyn AudioOutput) -> Result<(), AudioError>,
    ) -> bool {
        let Some(output) = self.output.as_mut().filter(|output| !output.has_failed()) else {
            return false;
        };
        let result = ask(output.as_mut());
        let refused = matches!(result, Err(AudioError::QueueFull));
        self.report(result);
        refused
    }

    /// The current sounds must be ready before Play, even on the first beat.
    pub fn wait_for_sounds(&mut self) {
        self.waiting = PendingCommand::PreparingPlay;
    }

    /// Keeps `command` to be sent at `next_try`, in place of one that was waiting.
    pub fn hold(&mut self, command: Command, next_try: Instant) {
        self.waiting.hold(command, next_try);
    }

    /// Sends Play or Stop. If the audio thread's queue is full the command is
    /// dropped, and held to be sent again. `retry` says whether this already is
    /// a second try. Returns whether the output accepted the command.
    pub fn send_transport(&mut self, command: Command, retry: bool, now: Instant) -> bool {
        let Some(output) = self.output.as_mut().filter(|output| !output.has_failed()) else {
            return false;
        };
        let result = match command {
            Command::Play => output.play(),
            Command::Stop => output.stop(),
        };
        self.waiting.record(command, &result, retry, now);
        let accepted = result.is_ok();
        self.report(result);
        accepted
    }

    /// Whether a waiting command needs another attempt on this output.
    pub fn due(&mut self, command: Command, now: Instant) -> bool {
        self.waiting.command() == Some(command) && self.waiting.due(now, self.transport()).is_some()
    }

    /// How long until the next attempt to send a command, if any.
    #[must_use]
    pub fn retry_wait(&self, now: Instant) -> Option<Duration> {
        self.waiting.retry_wait(now)
    }

    /// Keeps a real audio problem for the notice. A full queue is not one: it clears itself.
    fn report(&mut self, result: Result<(), AudioError>) {
        match result {
            Ok(()) | Err(AudioError::QueueFull) => {}
            Err(error) => self.error = Some(no_sound(error)),
        }
    }

    /// Whether there is an output at all, working or not.
    #[cfg(test)]
    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// The last audio notice kept by the window.
    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Forgets the problem, for tests of the rest of the window.
    #[cfg(test)]
    pub fn dismiss_error(&mut self) {
        self.error = None;
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::rc::Rc;

    use super::*;
    use crate::fake::{self, Call, FakeHost, Queue, SharedHost, SharedOutput};
    use syzygy_audio::CountIn;
    use syzygy_document::fixtures::four_tracks;
    use syzygy_document::model::Model;
    use syzygy_document::volume::Volume;
    use syzygy_engine::BeatsPerBar;

    /// A link to a fake output that accepts everything.
    fn linked() -> (AudioLink, SharedOutput, SharedHost) {
        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let link = AudioLink::new(&mut FakeHost(Rc::clone(&host)), Tempo::clamped(100));
        (link, output, host)
    }

    /// What `model` asks for, with a metronome as at the first launch.
    fn of_model(model: &Model) -> Wanted {
        Wanted {
            pattern: Snapshot::of(model),
            metronome: MetronomeChoice::default(),
        }
    }

    /// Sends `wanted` as the window does, with an empty arrangement where one is needed.
    fn send(link: &mut AudioLink, wanted: &Wanted) -> bool {
        let arrangement = link
            .arrangement_needed(&wanted.pattern)
            .map(|_| Arrangement::default());
        link.send(
            wanted,
            arrangement.map_or(Update::Unchanged, Update::Replace),
        )
    }

    /// The names of the calls the output accepted since the last time, in order.
    fn heard(output: &SharedOutput) -> Vec<&'static str> {
        std::mem::take(&mut output.borrow_mut().calls)
            .iter()
            .map(|call| match call {
                Call::Play => "play",
                Call::Stop => "stop",
                Call::Tempo(_) => "tempo",
                Call::Arrangement(_) => "arrangement",
                Call::Master(_) => "master",
                Call::TrackStrip(..) => "strip",
                Call::Strike(..) => "strike",
                Call::Metronome(_) => "metronome",
                Call::Click => "click",
            })
            .collect()
    }

    /// The same with a metronome that is switched on, in bars of 4 beats.
    fn with_metronome(model: &Model) -> Wanted {
        let mut wanted = of_model(model);
        wanted.metronome.on = true;
        wanted
    }

    #[test]
    fn midi_edits_keep_the_accepted_arrangement_and_any_required_retry()
    -> Result<(), Box<dyn Error>> {
        let (mut link, output, _host) = linked();
        let mut model = syzygy_document::fixtures::shared_ride(2)?;
        let initial = of_model(&model);
        assert!(!send(&mut link, &initial));
        heard(&output);
        for note in [46, 47] {
            let before = model.made_of(0).ok_or("no ride")?;
            let mut after = (*before).clone();
            after.sounds.get_mut(0).key = syzygy_engine::PercussionKey::new(note).ok_or("note")?;
            model.edit_instrument(0, &before, &after);
            let wanted = of_model(&model);
            assert!(!link.pending(&wanted));
            assert!(!send(&mut link, &wanted));
            assert_eq!(heard(&output), [] as [&str; 0]);
        }
        link.forget_arrangement();
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &of_model(&model)));
        // Undoing the note edit must still let the fresh sounds through.
        assert!(link.pending(&initial));
        assert!(!send(&mut link, &initial));
        assert_eq!(heard(&output), ["arrangement"]);
        Ok(())
    }

    #[test]
    fn a_metronome_is_sent_while_it_is_on_and_taken_back_when_it_goes_off() {
        let (mut link, output, _host) = linked();
        let model = four_tracks();
        let mut wanted = of_model(&model);
        send(&mut link, &wanted);
        heard(&output);
        // Nobody hears how it is set while it is off.
        wanted.metronome.volume = Volume::clamped(10);
        assert!(!link.pending(&wanted));
        wanted.metronome.on = true;
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        let given = Call::Metronome(wanted.metronome.to_play(44_100));
        assert_eq!(output.borrow().calls, [given]);
        heard(&output);
        assert!(!link.pending(&wanted));
        send(&mut link, &wanted);
        assert_eq!(heard(&output), Vec::<&str>::new());
        send(&mut link, &of_model(&model));
        assert_eq!(output.borrow().calls, [Call::Metronome(None)]);
    }

    #[test]
    fn changing_the_metronome_settings_reuses_the_clicks() -> Result<(), Box<dyn Error>> {
        let (mut link, output, _host) = linked();
        let mut wanted = with_metronome(&four_tracks());
        send(&mut link, &wanted);
        // Keep room in the fake output for the next command.
        output.borrow_mut().calls.clear();

        wanted.metronome.volume = Volume::clamped(30);
        wanted.metronome.beats_per_bar = BeatsPerBar::new(7).ok_or("no bar of 7")?;
        wanted.metronome.count_in = CountIn::TwoBars;
        wanted.metronome.while_playing = false;
        let used = allocation_counter::measure(|| {
            send(&mut link, &wanted);
        });
        assert_eq!(used.count_total, 0);
        let given = Call::Metronome(wanted.metronome.to_play(44_100));
        assert_eq!(output.borrow().calls, [given]);
        Ok(())
    }

    #[test]
    fn a_metronome_that_was_refused_is_sent_again() {
        let (mut link, output, _host) = linked();
        let model = four_tracks();
        send(&mut link, &of_model(&model));
        output.borrow_mut().calls.clear();
        output.borrow_mut().queue = Queue::Full(1);
        let wanted = with_metronome(&model);
        assert!(send(&mut link, &wanted));
        assert!(link.pending(&wanted));
        // A refusal leaves the clicks ready for the next attempt.
        let used = allocation_counter::measure(|| {
            assert!(!send(&mut link, &wanted));
        });
        assert_eq!(used.count_total, 0);
        assert_eq!(heard(&output), ["metronome"]);
    }

    #[test]
    fn another_pattern_leaves_the_metronome_and_another_output_needs_it() {
        let (mut link, output, host) = linked();
        let model = four_tracks();
        let wanted = with_metronome(&model);
        send(&mut link, &wanted);
        heard(&output);
        link.forget_pattern();
        // Switched off in the same frame: the output still has the one from before.
        send(&mut link, &of_model(&model));
        assert_eq!(
            heard(&output),
            ["arrangement", "tempo", "master", "metronome"]
        );
        send(&mut link, &wanted);
        link.forget_pattern();
        heard(&output);
        send(&mut link, &wanted);
        assert_eq!(heard(&output), ["arrangement", "tempo", "master"]);

        output.borrow_mut().failed = true;
        let next = fake::output();
        next.borrow_mut().sample_rate = 48_000;
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        let now = host.borrow().clock;
        link.reconnect_if_needed(&mut FakeHost(host), wanted.pattern.playback().bpm, now);
        assert_eq!(link.accepted_tempo(), None);
        send(&mut link, &wanted);
        let at_new_rate = Call::Metronome(wanted.metronome.to_play(48_000));
        assert!(next.borrow().calls.contains(&at_new_rate));
        assert_eq!(
            heard(&next),
            ["arrangement", "tempo", "master", "metronome"]
        );
    }

    #[test]
    fn everything_is_sent_in_order_and_then_nothing() {
        let (mut link, output, _host) = linked();
        let wanted = of_model(&four_tracks());
        assert_eq!(link.arrangement_needed(&wanted.pattern), Some(44_100));
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), ["arrangement", "tempo", "master"]);
        assert!(link.has_arrangement(&wanted.pattern));
        assert!(!link.pending(&wanted));
        assert_eq!(link.arrangement_needed(&wanted.pattern), None);
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), Vec::<&str>::new());
    }

    #[test]
    fn a_strike_is_worth_another_try_only_when_the_queue_is_full() {
        let (mut link, output, _host) = linked();
        assert!(!link.strike(1, Step::Accent));
        assert_eq!(heard(&output), ["strike"]);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(link.strike(1, Step::Accent));
        output.borrow_mut().failed = true;
        assert!(!link.strike(1, Step::Accent));
        assert_eq!(heard(&output), Vec::<&str>::new());
    }

    #[test]
    fn a_click_is_worth_another_try_only_when_the_queue_is_full() {
        let (mut link, output, _host) = linked();
        assert!(!link.click());
        assert_eq!(heard(&output), ["click"]);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(link.click());
        output.borrow_mut().failed = true;
        assert!(!link.click());
        assert_eq!(heard(&output), Vec::<&str>::new());
    }

    #[test]
    fn sending_stops_at_a_refusal_and_goes_on_from_there() {
        let (mut link, output, _host) = linked();
        let mut model = four_tracks();
        let wanted = of_model(&model);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &wanted));
        assert_eq!(heard(&output), Vec::<&str>::new());
        assert!(!link.has_arrangement(&wanted.pattern));
        // A full queue is no problem to show.
        assert_eq!(link.error(), None);

        // A refusal further down keeps what came before it as sent.
        let arrangement = Update::Replace(Arrangement::default());
        assert!(!link.send(&wanted, arrangement));
        heard(&output);
        model.bpm = Tempo::clamped(73);
        model.master.volume = Volume::clamped(40);
        let wanted = of_model(&model);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &wanted));
        assert_eq!(heard(&output), Vec::<&str>::new());
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), ["tempo", "master"]);
    }

    #[test]
    fn a_refusal_after_the_arrangement_keeps_the_arrangement_as_sent() {
        let (mut link, output, _host) = linked();
        let wanted = of_model(&four_tracks());
        output.borrow_mut().queue = Queue::FullAfter(1);
        assert!(send(&mut link, &wanted));
        assert_eq!(heard(&output), ["arrangement"]);
        assert!(link.has_arrangement(&wanted.pattern));
        assert!(link.pending(&wanted));
        assert_eq!(link.arrangement_needed(&wanted.pattern), None);
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), ["tempo", "master"]);
        assert!(!link.pending(&wanted));
    }

    #[test]
    fn a_refused_arrangement_is_asked_for_again_even_for_the_model_as_it_was() {
        let (mut link, output, _host) = linked();
        let mut model = four_tracks();
        let as_it_was = of_model(&model);
        send(&mut link, &as_it_was);
        heard(&output);
        model.add_row();
        let changed = of_model(&model);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &changed));
        // The change is undone before the audio thread took it.
        assert!(link.arrangement_needed(&as_it_was.pattern).is_some());
        assert!(!send(&mut link, &as_it_was));
        assert_eq!(heard(&output), ["arrangement"]);
        assert!(!link.pending(&as_it_was));
    }

    #[test]
    fn a_strip_that_changed_is_sent_alone_and_again_if_refused() -> Result<(), Box<dyn Error>> {
        let (mut link, output, _host) = linked();
        let mut model = four_tracks();
        send(&mut link, &of_model(&model));
        heard(&output);
        model.rows.get_mut(1).ok_or("no row")?.strip.volume = Volume::clamped(50);
        let wanted = of_model(&model);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &wanted));
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        let strip = wanted
            .pattern
            .playback()
            .strips
            .get(1)
            .copied()
            .ok_or("no strip")?;
        assert_eq!(output.borrow().calls, [Call::TrackStrip(1, strip)]);
        assert_eq!(heard(&output), ["strip"]);
        assert!(!link.pending(&wanted));
        Ok(())
    }

    #[test]
    fn opening_a_pattern_keeps_the_accepted_rate_until_the_retry_succeeds() {
        let (mut link, output, _host) = linked();
        let wanted = of_model(&four_tracks());
        send(&mut link, &wanted);
        heard(&output);
        link.forget_pattern();
        output.borrow_mut().queue = Queue::FullAfter(1);
        assert!(send(&mut link, &wanted));
        assert_eq!(heard(&output), ["arrangement"]);
        assert_eq!(link.accepted_tempo(), Some(wanted.pattern.playback().bpm));
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), ["tempo", "master"]);
        assert!(!link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        assert_eq!(output.borrow().calls, []);
    }

    #[test]
    fn opening_again_before_tempo_or_master_retry_preserves_the_accepted_eq() {
        for accepted in [1, 2] {
            let (mut link, output, _host) = linked();
            let mut model = four_tracks();
            model.master.eq.high = -12;
            send(&mut link, &of_model(&model));
            let muted = StripChoice::new(0, model.master.eq);
            model.master.eq.high = 12;
            let next = of_model(&model);
            link.forget_pattern();
            output.borrow_mut().queue = Queue::FullAfter(accepted);
            assert!(send(&mut link, &next));
            heard(&output);
            link.forget_pattern();
            assert!(!link.send(&next, Update::Preparing));
            assert_eq!(output.borrow().calls, [Call::Master(muted.to_settings())]);
            heard(&output);
            assert!(!send(&mut link, &next));
            assert_eq!(
                output.borrow().calls.last(),
                Some(&Call::Master(model.master.to_settings()))
            );
            assert!(!link.pending(&next));
        }
    }

    #[test]
    fn what_is_forgotten_is_sent_again() {
        let (mut link, output, _host) = linked();
        let wanted = of_model(&four_tracks());
        send(&mut link, &wanted);
        heard(&output);
        link.forget_arrangement();
        send(&mut link, &wanted);
        assert_eq!(heard(&output), ["arrangement"]);
        link.forget_pattern();
        send(&mut link, &wanted);
        assert_eq!(heard(&output), ["arrangement", "tempo", "master"]);
    }

    #[test]
    fn a_lost_output_is_released_even_while_reconnection_waits() {
        let (mut link, output, host) = linked();
        let tempo = Tempo::clamped(100);
        let now = host.borrow().clock;
        let mut machine = FakeHost(Rc::clone(&host));
        let next = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));

        output.borrow_mut().failed = true;
        let notice = link.notice();
        assert!(!link.send_transport(Command::Play, false, now));
        assert_eq!(output.borrow().calls, []);
        assert!(link.reconnect_if_needed(&mut machine, tempo, now));
        assert!(link.notice().is_none());
        assert_eq!(Rc::strong_count(&output), 1);

        // A second loss within one second cannot open another device yet.
        next.borrow_mut().failed = true;
        link.hold(Command::Play, now);
        assert!(!link.reconnect_if_needed(&mut machine, tempo, now));
        assert_eq!(Rc::strong_count(&next), 1);
        assert_eq!(link.notice(), notice);
        assert_eq!(link.retry_wait(now), None);
        assert_eq!(host.borrow().open_attempts.len(), 2);

        // A failed attempt leaves the original explanation in place.
        assert!(!link.reconnect_if_needed(&mut machine, tempo, now + RECONNECT_INTERVAL));
        assert_eq!(host.borrow().open_attempts.len(), 3);
        assert_eq!(link.notice(), notice);
    }

    #[test]
    fn a_new_output_is_given_everything() {
        let (mut link, output, host) = linked();
        let wanted = of_model(&four_tracks());
        send(&mut link, &wanted);
        output.borrow_mut().failed = true;
        assert!(link.searching());
        // Nothing goes to a lost output, and nothing is built for it.
        link.forget_arrangement();
        assert_eq!(link.arrangement_needed(&wanted.pattern), None);
        assert!(!send(&mut link, &wanted));

        let next = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        let now = host.borrow().clock;
        link.reconnect_if_needed(
            &mut FakeHost(Rc::clone(&host)),
            wanted.pattern.playback().bpm,
            now,
        );
        assert!(!link.searching());
        send(&mut link, &wanted);
        assert_eq!(heard(&next), ["arrangement", "tempo", "master"]);
    }

    #[test]
    fn what_a_new_output_needs_is_the_last_arrangement_again() {
        let (mut link, output, host) = linked();
        let model = four_tracks();
        let wanted = of_model(&model);
        send(&mut link, &wanted);
        output.borrow_mut().failed = true;
        host.borrow_mut().outputs.push_back(Ok(fake::output()));
        let now = host.borrow().clock;
        link.reconnect_if_needed(
            &mut FakeHost(Rc::clone(&host)),
            wanted.pattern.playback().bpm,
            now,
        );
        // It has to be built, although nothing asked for another one.
        assert!(link.arrangement_needed(&wanted.pattern).is_some());
    }

    #[test]
    fn a_play_that_waited_does_not_start_on_a_new_output() {
        let (mut link, output, host) = linked();
        let now = host.borrow().clock;
        link.hold(Command::Play, now);
        output.borrow_mut().failed = true;
        host.borrow_mut().outputs.push_back(Ok(fake::output()));
        link.reconnect_if_needed(&mut FakeHost(Rc::clone(&host)), Tempo::clamped(100), now);
        assert!(!link.searching());
        assert_eq!(link.retry_wait(now), None);
        assert!(!link.due(Command::Play, now));
    }

    #[test]
    fn an_accepted_play_blocks_previews_without_being_sent_again() {
        let (mut link, output, host) = linked();
        let now = host.borrow().clock;
        assert!(link.can_preview());
        link.send_transport(Command::Play, false, now);
        assert_eq!(link.retry_wait(now), None);
        assert!(!link.due(Command::Play, now + RETRY_INTERVAL));
        assert!(!link.can_preview());
        output.borrow_mut().transport = Transport::Playing;
        assert!(!link.due(Command::Play, now + RETRY_INTERVAL));
        assert!(!link.can_preview());
        output.borrow_mut().transport = Transport::Stopped;
        assert!(link.can_preview());
        // Only a Play has to be waited for: a Stop that was taken leaves nothing.
        link.send_transport(Command::Stop, false, now);
        assert!(link.can_preview());
    }

    #[test]
    fn only_a_command_that_the_output_took_counts_as_accepted() {
        let (mut link, output, host) = linked();
        let now = host.borrow().clock;
        for (queue, accepted) in [
            (Queue::Open, true),
            (Queue::Full(1), false),
            (Queue::Broken, false),
        ] {
            output.borrow_mut().queue = queue;
            let answer = link.send_transport(Command::Play, false, now);
            assert_eq!(answer, accepted, "{queue:?}");
        }
        // Only the last is a problem to tell, and without an output nobody took it.
        assert!(link.error().is_some());
        let mut silent = AudioLink::new(&mut FakeHost(fake::host([])), Tempo::clamped(100));
        assert!(!silent.send_transport(Command::Play, false, now));
    }

    #[test]
    fn a_dropped_command_is_due_at_once_and_then_every_interval() {
        let (mut link, output, host) = linked();
        let now = host.borrow().clock;
        output.borrow_mut().queue = Queue::Full(2);
        link.send_transport(Command::Play, false, now);
        assert_eq!(link.retry_wait(now), Some(Duration::ZERO));
        // Only the command that waits is due.
        assert!(!link.due(Command::Stop, now));
        assert!(link.due(Command::Play, now));
        link.send_transport(Command::Play, true, now);
        assert_eq!(link.retry_wait(now), Some(RETRY_INTERVAL));
        assert!(!link.due(Command::Play, now));
        assert!(link.due(Command::Play, now + RETRY_INTERVAL));
        link.send_transport(Command::Play, true, now);
        assert_eq!(heard(&output), ["play"]);
        assert_eq!(link.retry_wait(now), None);
        // Stop goes the same way.
        link.send_transport(Command::Stop, false, now);
        assert_eq!(heard(&output), ["stop"]);
    }

    #[test]
    fn a_command_is_given_up_once_heard_or_when_the_output_is_lost() {
        let (mut link, output, host) = linked();
        let now = host.borrow().clock;
        link.hold(Command::Play, now);
        output.borrow_mut().transport = Transport::Playing;
        assert!(!link.due(Command::Play, now));
        assert_eq!(link.retry_wait(now), None);

        link.hold(Command::Stop, now);
        output.borrow_mut().failed = true;
        assert!(!link.due(Command::Stop, now));
        assert_eq!(link.retry_wait(now), None);
    }
}
