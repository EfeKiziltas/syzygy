//! The link to the audio thread: the sound output, what it was last given,
//! and a Play or Stop it has not taken yet.
//!
//! What has to be sent is not noted when the model changes. It is found by
//! comparing what the model asks for now ([`Snapshot`]) with what the output
//! accepted last, so no change can be forgotten on the way.

use std::time::{Duration, Instant};

use syzygy::model::{Model, Position, StripChoice, TrackRow, Voice};
use syzygy_audio::{Arrangement, AudioError, StripSettings, TrackId};
use syzygy_engine::{Pattern, Tempo};

use crate::host::{AudioOutput, Host};

/// While there is no sound output (none could be opened, or it was lost), a
/// new one is tried at most this often, so a device that stays away cannot
/// keep the program busy.
pub const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);
/// A Play or Stop that the audio thread did not take is sent again, but not
/// more often than this, so a thread that stays behind cannot keep the program busy.
pub const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// Everything of the model that goes into the arrangement besides the sounds and strips.
///
/// The arrangement is built from it, and so is the check whether the audio
/// thread must be given a new one, so a part of the model that reaches the
/// audio cannot be left out of that check.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The tracks as the audio plays them, in master beats.
    pub pattern: Pattern,
    /// The name of each track, which the audio keeps its clock and its sound under.
    pub ids: Vec<TrackId>,
    /// The own tempo of each track, if it has one.
    pub own_tempos: Vec<Option<Tempo>>,
    /// The master tempo the steps of the own-tempo tracks were converted for;
    /// `None` when no track has an own tempo, as nothing then depends on it.
    pub converted_for: Option<Tempo>,
}

impl Layout {
    /// The layout `model` asks for.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        let own_tempos: Vec<Option<Tempo>> = model.rows.iter().map(|row| row.own_bpm).collect();
        Self {
            pattern: model.pattern(),
            ids: model.rows.iter().map(|row| TrackId(row.id.get())).collect(),
            converted_for: own_tempos.iter().any(Option::is_some).then_some(model.bpm),
            own_tempos,
        }
    }

    /// Whether any track has an own tempo.
    #[must_use]
    pub fn has_own_tempo(&self) -> bool {
        self.converted_for.is_some()
    }

    /// Whether going from this layout to `later`, while playing, moves a track
    /// with its own tempo against the others: the master tempo changed with
    /// such a track around, or a track that is still there got, lost or
    /// changed its own tempo. From then on the tracks no longer line up as
    /// they would have from beat 0, until the next Play.
    #[must_use]
    pub fn shifts_alignment(&self, later: &Self) -> bool {
        let master_moved = later.has_own_tempo() && self.converted_for != later.converted_for;
        let own_moved = later.ids.iter().zip(&later.own_tempos).any(|(id, own)| {
            match self.ids.iter().position(|before| before == id) {
                Some(index) => self.own_tempos.get(index) != Some(own),
                None => own.is_some(),
            }
        });
        master_moved || own_moved
    }
}

/// What the model asks of the audio thread at one moment: all of it that
/// reaches the sound.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The tracks and their timing.
    pub layout: Layout,
    /// What each track sounds like.
    pub voices: Vec<Voice>,
    /// The master tempo.
    pub bpm: Tempo,
    /// The master volume and equalizer.
    pub master: StripChoice,
    /// The strip of each track as the audio plays it, so a mute or a solo
    /// somewhere else changes it too.
    pub strips: Vec<StripSettings>,
}

impl Snapshot {
    /// What `model` asks for now.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        Self {
            layout: Layout::of(model),
            voices: model.rows.iter().map(TrackRow::voice).collect(),
            bpm: model.bpm,
            master: model.master,
            strips: (0..model.rows.len())
                .filter_map(|index| model.strip_settings(index))
                .collect(),
        }
    }
}

/// What the output accepted last, part by part. A part that was never given,
/// or has to be given again, is `None`.
#[derive(Debug, Default)]
struct Sent {
    /// What the arrangement offered last was built from, whether the output
    /// took it or not; `None` once something asked for another one.
    offered: Option<(Layout, Vec<Voice>)>,
    /// Whether the output has that arrangement.
    accepted: bool,
    /// The tempo.
    tempo: Option<Tempo>,
    /// The master volume and equalizer.
    master: Option<StripChoice>,
    /// The strip of each track. An arrangement carries every one, so this has
    /// one entry per track of the arrangement.
    strips: Vec<StripSettings>,
}

impl Sent {
    /// Whether the arrangement offered last was built from what `wanted` asks for.
    fn offered(&self, wanted: &Snapshot) -> bool {
        self.offered
            .as_ref()
            .is_some_and(|(layout, voices)| *layout == wanted.layout && *voices == wanted.voices)
    }

    /// Whether the arrangement given last is the one `wanted` asks for.
    fn has_arrangement(&self, wanted: &Snapshot) -> bool {
        self.accepted && self.offered(wanted)
    }

    /// Whether [`send`](Self::send) has something of `wanted` to give.
    fn lacks(&self, wanted: &Snapshot) -> bool {
        !self.has_arrangement(wanted)
            || self.tempo != Some(wanted.bpm)
            || self.master != Some(wanted.master)
            || self.strips != wanted.strips
    }

    /// Gives `output` what differs from `wanted`: the `arrangement`, if one is
    /// given, then the tempo, the master and the strips. Stops at the first
    /// refusal, and counts only what was accepted as sent.
    ///
    /// An arrangement that is refused is asked for again, even if the model
    /// goes back to what the output has. Building one says which sound files
    /// could not be loaded, and only building the next one takes that back.
    fn send(
        &mut self,
        output: &mut dyn AudioOutput,
        wanted: &Snapshot,
        arrangement: Option<Arrangement>,
    ) -> Result<(), AudioError> {
        if let Some(arrangement) = arrangement {
            self.offered = Some((wanted.layout.clone(), wanted.voices.clone()));
            self.accepted = false;
            output.set_arrangement(arrangement)?;
            self.accepted = true;
            // The new arrangement carries every track's strip.
            self.strips.clone_from(&wanted.strips);
        }
        if self.tempo != Some(wanted.bpm) {
            output.set_tempo(wanted.bpm)?;
            self.tempo = Some(wanted.bpm);
        }
        if self.master != Some(wanted.master) {
            output.set_master(wanted.master.to_settings())?;
            self.master = Some(wanted.master);
        }
        let strips = self.strips.iter_mut().zip(&wanted.strips);
        for (index, (sent, &strip)) in strips.enumerate() {
            if *sent != strip {
                output.set_track_strip(index, strip)?;
                *sent = strip;
            }
        }
        Ok(())
    }
}

/// What the transport can be told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Start playing.
    Play,
    /// Stop playing.
    Stop,
}

/// A Play or Stop the audio thread did not take, which is sent again until it is heard.
#[derive(Debug, Clone, Copy)]
struct Transport {
    /// Which of the two it is.
    command: Command,
    /// The earliest moment to send it again.
    next_try: Instant,
}

/// The sound output and everything about the state of the talk with it.
pub struct AudioLink {
    /// The sound output, or `None` when it could not be opened.
    output: Option<Box<dyn AudioOutput>>,
    /// Why there is no sound, or the last audio problem, for the banner.
    error: Option<String>,
    /// When a sound output was last tried while there was none.
    last_reconnect: Option<Instant>,
    /// The last Play or Stop the audio thread did not take, to be sent again.
    transport: Option<Transport>,
    /// What the output was last given.
    sent: Sent,
}

impl AudioLink {
    /// Tries to open the sound output through `host`, at `tempo`. It was given
    /// nothing yet.
    #[must_use]
    pub fn new(host: &mut dyn Host, tempo: Tempo) -> Self {
        let (output, error) = match host.open_audio(tempo) {
            Ok(output) => (Some(output), None),
            Err(error) => (None, Some(error)),
        };
        let last_reconnect = output.is_none().then(|| host.now());
        Self {
            output,
            error,
            last_reconnect,
            transport: None,
            sent: Sent::default(),
        }
    }

    /// The output, unless there is none or it was lost.
    fn usable(&self) -> Option<&dyn AudioOutput> {
        self.output.as_deref().filter(|output| !output.has_failed())
    }

    /// Whether the sound output reported that it is gone, such as unplugged headphones.
    #[must_use]
    pub fn output_lost(&self) -> bool {
        self.output
            .as_ref()
            .is_some_and(|output| output.has_failed())
    }

    /// Whether there is no output that works, so a new one is being looked for.
    #[must_use]
    pub fn searching(&self) -> bool {
        self.usable().is_none()
    }

    /// The sentence for the banner at the top, if there is a problem with the sound.
    #[must_use]
    pub fn notice(&self) -> Option<String> {
        if self.output_lost() {
            Some(
                "Audio device was lost. Trying to reconnect… You can still edit patterns."
                    .to_owned(),
            )
        } else {
            self.error
                .as_ref()
                .map(|error| format!("No sound: {error}. You can still edit patterns."))
        }
    }

    /// If there is no sound output, or it was lost, tries to open a new one, at
    /// most once per [`RECONNECT_INTERVAL`].
    ///
    /// The new output knows nothing yet, so everything is sent to it. It starts
    /// stopped: whoever was playing presses Play again. A command that was still
    /// waiting is given up, so that sound does not start on another device
    /// without being asked for. Until it works, the old
    /// output stays in place so the banner keeps saying why there is no sound.
    pub fn reconnect_if_needed(&mut self, host: &mut dyn Host, tempo: Tempo, now: Instant) {
        if !self.searching() {
            return;
        }
        let too_soon = self
            .last_reconnect
            .is_some_and(|last| now.saturating_duration_since(last) < RECONNECT_INTERVAL);
        if too_soon {
            return;
        }
        self.last_reconnect = Some(now);
        if let Ok(output) = host.open_audio(tempo) {
            self.output = Some(output);
            self.error = None;
            self.transport = None;
            // Nothing asked for another arrangement: the one that is built for
            // the new output is the last one again, unless the model changed.
            self.sent = Sent {
                offered: self.sent.offered.take(),
                ..Sent::default()
            };
        }
    }

    /// Whether the output is playing; `None` without an output that works. A
    /// lost output still says "playing", so it is not asked.
    #[must_use]
    pub fn playing(&self) -> Option<bool> {
        self.usable().map(AudioOutput::is_playing)
    }

    /// The position the audio thread published for the master and for every
    /// track; `None` without an output that works.
    #[must_use]
    pub fn rendered_position(&self) -> Option<Position> {
        self.usable().map(|output| Position {
            beats: output.position_beats(),
            tracks: std::array::from_fn(|track| output.track_position_beats(track)),
        })
    }

    /// How long a sound takes to be heard, if an output that works knows.
    #[must_use]
    pub fn latency(&self) -> Option<Duration> {
        self.usable().and_then(AudioOutput::output_latency)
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

    /// Whether the arrangement given last is the one `wanted` asks for.
    #[must_use]
    pub fn has_arrangement(&self, wanted: &Snapshot) -> bool {
        self.sent.has_arrangement(wanted)
    }

    /// Whether there is something in `wanted` the audio thread has not been given yet.
    #[must_use]
    pub fn pending(&self, wanted: &Snapshot) -> bool {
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
    pub fn send(&mut self, wanted: &Snapshot, arrangement: Option<Arrangement>) -> bool {
        let Some(output) = self.output.as_mut().filter(|output| !output.has_failed()) else {
            return false;
        };
        let result = self.sent.send(output.as_mut(), wanted, arrangement);
        let refused = matches!(result, Err(AudioError::QueueFull));
        self.report(result);
        refused
    }

    /// Has the arrangement sent again because something asked about its
    /// sounds, although the model may not have changed: Play, or a sound file
    /// that was picked. The next one is a new one, whatever it is built from.
    pub fn forget_arrangement(&mut self) {
        self.sent.offered = None;
        self.sent.accepted = false;
    }

    /// Has the arrangement sent again because a sound file behind it changed,
    /// without anything having asked about the sounds. Built from the same
    /// pattern and sounds, the next one is still the last one again.
    pub fn resend_arrangement(&mut self) {
        self.sent.accepted = false;
    }

    /// Whether the arrangement that `wanted` needs now was built from the
    /// same pattern and sounds once already, and is only needed again because
    /// the audio thread refused it, the output was replaced, or an export
    /// looked at a sound file again
    /// ([`resend_arrangement`](Self::resend_arrangement)). Nothing asked for
    /// it, so building it has nothing new to say unless a sound file changed
    /// meanwhile.
    #[must_use]
    pub fn repeats_the_last_offer(&self, wanted: &Snapshot) -> bool {
        !self.sent.accepted && self.sent.offered(wanted)
    }

    /// Has everything sent again, as to an output that was given nothing.
    pub fn forget_everything(&mut self) {
        self.sent = Sent::default();
    }

    /// Keeps `command` to be sent at `next_try`, in place of one that was waiting.
    pub fn hold(&mut self, command: Command, next_try: Instant) {
        self.transport = Some(Transport { command, next_try });
    }

    /// Sends Play or Stop. If the audio thread's queue is full the command is
    /// dropped, and held to be sent again. `retry` says whether this already is
    /// a second try.
    pub fn send_transport(&mut self, command: Command, retry: bool, now: Instant) {
        let Some(output) = self.output.as_mut() else {
            return;
        };
        let result = match command {
            Command::Play => output.play(),
            Command::Stop => output.stop(),
        };
        // The first retry is on the next frame; after that, every `RETRY_INTERVAL`.
        let next_try = if retry { now + RETRY_INTERVAL } else { now };
        self.transport =
            matches!(result, Err(AudioError::QueueFull)).then_some(Transport { command, next_try });
        self.report(result);
    }

    /// Whether `command` is waiting and is to be sent again now.
    ///
    /// It waits until it is heard: that is, until the output says what it asked
    /// for. It is given up when the output is gone.
    pub fn due(&mut self, command: Command, now: Instant) -> bool {
        let Some(transport) = self.transport.filter(|waiting| waiting.command == command) else {
            return false;
        };
        let heard = self
            .playing()
            .is_none_or(|playing| playing == (command == Command::Play));
        if heard {
            self.transport = None;
        }
        !heard && now >= transport.next_try
    }

    /// How long from `now` until the waiting command is sent again, if one waits.
    #[must_use]
    pub fn retry_wait(&self, now: Instant) -> Option<Duration> {
        self.transport
            .map(|transport| transport.next_try.saturating_duration_since(now))
    }

    /// Shows a real audio problem in the banner. A full queue is not one: it clears itself.
    fn report(&mut self, result: Result<(), AudioError>) {
        match result {
            Ok(()) | Err(AudioError::QueueFull) => {}
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    /// Whether there is an output at all, working or not.
    #[cfg(test)]
    pub fn has_output(&self) -> bool {
        self.output.is_some()
    }

    /// The problem the banner shows, without its frame.
    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Takes the problem off the banner, for tests of the rest of the window.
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
    use crate::fixtures::four_tracks;

    /// A link to a fake output that accepts everything.
    fn linked() -> (AudioLink, SharedOutput, SharedHost) {
        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let link = AudioLink::new(&mut FakeHost(Rc::clone(&host)), Tempo::clamped(100));
        (link, output, host)
    }

    /// Sends `wanted` as the window does, with an empty arrangement where one is needed.
    fn send(link: &mut AudioLink, wanted: &Snapshot) -> bool {
        let arrangement = link
            .arrangement_needed(wanted)
            .map(|_| Arrangement::default());
        link.send(wanted, arrangement)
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
            })
            .collect()
    }

    #[test]
    fn everything_is_sent_in_order_and_then_nothing() {
        let (mut link, output, _host) = linked();
        let wanted = Snapshot::of(&four_tracks());
        assert_eq!(link.arrangement_needed(&wanted), Some(44_100));
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), ["arrangement", "tempo", "master"]);
        assert!(link.has_arrangement(&wanted));
        assert!(!link.pending(&wanted));
        assert_eq!(link.arrangement_needed(&wanted), None);
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), Vec::<&str>::new());
    }

    #[test]
    fn sending_stops_at_a_refusal_and_goes_on_from_there() {
        let (mut link, output, _host) = linked();
        let mut model = four_tracks();
        let wanted = Snapshot::of(&model);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &wanted));
        assert_eq!(heard(&output), Vec::<&str>::new());
        assert!(!link.has_arrangement(&wanted));
        // A full queue is no problem to show.
        assert_eq!(link.error(), None);

        // A refusal further down keeps what came before it as sent.
        let arrangement = Some(Arrangement::default());
        assert!(!link.send(&wanted, arrangement));
        heard(&output);
        model.bpm = Tempo::clamped(73);
        model.master.volume = 40;
        let wanted = Snapshot::of(&model);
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
        let wanted = Snapshot::of(&four_tracks());
        output.borrow_mut().queue = Queue::FullAfter(1);
        assert!(send(&mut link, &wanted));
        assert_eq!(heard(&output), ["arrangement"]);
        assert!(link.has_arrangement(&wanted));
        assert!(link.pending(&wanted));
        assert_eq!(link.arrangement_needed(&wanted), None);
        assert!(!send(&mut link, &wanted));
        assert_eq!(heard(&output), ["tempo", "master"]);
        assert!(!link.pending(&wanted));
    }

    #[test]
    fn a_refused_arrangement_is_asked_for_again_even_for_the_model_as_it_was() {
        let (mut link, output, _host) = linked();
        let mut model = four_tracks();
        let as_it_was = Snapshot::of(&model);
        send(&mut link, &as_it_was);
        heard(&output);
        model.add_row();
        let changed = Snapshot::of(&model);
        assert!(!link.repeats_the_last_offer(&changed));
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &changed));
        // The same one again would be a repeat. The one before it is not: the
        // change is undone before the audio thread took it.
        assert!(link.repeats_the_last_offer(&changed));
        assert!(!link.repeats_the_last_offer(&as_it_was));
        assert!(link.arrangement_needed(&as_it_was).is_some());
        assert!(!send(&mut link, &as_it_was));
        assert_eq!(heard(&output), ["arrangement"]);
        assert!(!link.pending(&as_it_was));
        // What the output has is not needed again.
        assert!(!link.repeats_the_last_offer(&as_it_was));

        // One that is asked for after a refusal is no repeat.
        output.borrow_mut().queue = Queue::Full(1);
        link.forget_arrangement();
        assert!(send(&mut link, &as_it_was));
        assert!(link.repeats_the_last_offer(&as_it_was));
        link.forget_arrangement();
        assert!(!link.repeats_the_last_offer(&as_it_was));
    }

    #[test]
    fn a_strip_that_changed_is_sent_alone_and_again_if_refused() -> Result<(), Box<dyn Error>> {
        let (mut link, output, _host) = linked();
        let mut model = four_tracks();
        send(&mut link, &Snapshot::of(&model));
        heard(&output);
        model.rows.get_mut(1).ok_or("no row")?.strip.volume = 50;
        let wanted = Snapshot::of(&model);
        output.borrow_mut().queue = Queue::Full(1);
        assert!(send(&mut link, &wanted));
        assert!(link.pending(&wanted));
        assert!(!send(&mut link, &wanted));
        let strip = model.strip_settings(1).ok_or("no strip")?;
        assert_eq!(output.borrow().calls, [Call::TrackStrip(1, strip)]);
        assert_eq!(heard(&output), ["strip"]);
        assert!(!link.pending(&wanted));
        Ok(())
    }

    #[test]
    fn what_is_forgotten_is_sent_again() {
        let (mut link, output, _host) = linked();
        let wanted = Snapshot::of(&four_tracks());
        send(&mut link, &wanted);
        heard(&output);
        link.forget_arrangement();
        send(&mut link, &wanted);
        assert_eq!(heard(&output), ["arrangement"]);
        link.forget_everything();
        send(&mut link, &wanted);
        assert_eq!(heard(&output), ["arrangement", "tempo", "master"]);
        // Sent again without being asked for, it is the last one again.
        assert!(!link.repeats_the_last_offer(&wanted));
        link.resend_arrangement();
        assert!(link.repeats_the_last_offer(&wanted));
        send(&mut link, &wanted);
        assert_eq!(heard(&output), ["arrangement"]);
    }

    #[test]
    fn a_new_output_is_given_everything() {
        let (mut link, output, host) = linked();
        let wanted = Snapshot::of(&four_tracks());
        send(&mut link, &wanted);
        output.borrow_mut().failed = true;
        assert!(link.searching());
        // Nothing goes to a lost output, and nothing is built for it.
        link.forget_arrangement();
        assert_eq!(link.arrangement_needed(&wanted), None);
        assert!(!send(&mut link, &wanted));

        let next = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        let now = host.borrow().clock;
        link.reconnect_if_needed(&mut FakeHost(Rc::clone(&host)), wanted.bpm, now);
        assert!(!link.searching());
        // The arrangement was asked for before the output was lost.
        assert!(!link.repeats_the_last_offer(&wanted));
        send(&mut link, &wanted);
        assert_eq!(heard(&next), ["arrangement", "tempo", "master"]);
    }

    #[test]
    fn what_a_new_output_needs_is_the_last_arrangement_again() {
        let (mut link, output, host) = linked();
        let mut model = four_tracks();
        let wanted = Snapshot::of(&model);
        send(&mut link, &wanted);
        output.borrow_mut().failed = true;
        host.borrow_mut().outputs.push_back(Ok(fake::output()));
        let now = host.borrow().clock;
        link.reconnect_if_needed(&mut FakeHost(Rc::clone(&host)), wanted.bpm, now);
        // It has to be built, although nothing asked for another one.
        assert!(link.arrangement_needed(&wanted).is_some());
        assert!(link.repeats_the_last_offer(&wanted));
        // A pattern that changed meanwhile is another one.
        model.add_row();
        assert!(!link.repeats_the_last_offer(&Snapshot::of(&model)));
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
        output.borrow_mut().playing = true;
        assert!(!link.due(Command::Play, now));
        assert_eq!(link.retry_wait(now), None);

        link.hold(Command::Stop, now);
        output.borrow_mut().failed = true;
        assert!(!link.due(Command::Stop, now));
        assert_eq!(link.retry_wait(now), None);
    }
}
