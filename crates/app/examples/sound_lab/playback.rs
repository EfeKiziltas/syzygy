//! The latest sound must reach the player before Listen or Play.
//! Stop uses its reserved space even while a comparison is waiting.

use super::audition::{Audition, Mix, Plan};
use std::time::Instant;
use syzygy::background::Reply;
use syzygy_document::arrangement::Tracks;
use syzygy_document::sound_library::{Prepared, Synthesis};

use syzygy::focus::Press;
use syzygy::transport::{Command, PendingCommand, RETRY_INTERVAL};
use syzygy_audio::{Arrangement, Transport};
use syzygy_engine::Step;
use syzygy_player::{AudioError, Player};

pub(super) trait Output {
    fn offer(&mut self, mix: Arrangement) -> Result<(), Arrangement>;
    fn control(&mut self, command: Command) -> Result<(), AudioError>;
    fn listen(&mut self, track: usize) -> Result<(), AudioError>;
}

impl Output for Option<Player> {
    fn offer(&mut self, mix: Arrangement) -> Result<(), Arrangement> {
        let Some(player) = self else {
            return Err(mix);
        };
        player.try_set_arrangement(mix)
    }

    fn control(&mut self, command: Command) -> Result<(), AudioError> {
        let player = self.as_mut().ok_or(AudioError::NoOutputDevice)?;
        match command {
            Command::Play => player.play(),
            Command::Stop => player.stop(),
        }
    }

    fn listen(&mut self, track: usize) -> Result<(), AudioError> {
        self.as_mut()
            .ok_or(AudioError::NoOutputDevice)?
            .strike(track, Step::Accent)
    }
}

#[derive(PartialEq)]
enum Preview {
    OnChange,
    Listen,
}

pub(super) enum Selection {
    Preparing(Plan),
    Ready {
        track: usize,
        unsent: Option<(Arrangement, Tracks)>,
    },
    Failed(String),
}

/// A report from the frame of the press may predate even the preceding Play.
/// Start waiting for a fresh report only after the frame finishes its edits.
enum StopCheck {
    Idle,
    ThisFrame,
    After(Instant),
}

pub(super) struct Playback {
    selection: Selection,
    accepted: Option<Tracks>,
    waiting: PendingCommand,
    preview: Option<Preview>,
    stop_check: StopCheck,
}

impl Playback {
    pub(super) fn new(mix: impl Into<Selection>) -> Self {
        Self {
            selection: mix.into(),
            accepted: None,
            waiting: PendingCommand::None,
            preview: None,
            stop_check: StopCheck::Idle,
        }
    }

    pub(super) fn accepted(&self) -> Option<&Tracks> {
        self.accepted.as_ref()
    }

    pub(super) fn prepare(
        &mut self,
        audition: &mut Audition,
        rate: u32,
        launch: impl FnOnce(Synthesis) -> Reply<Prepared>,
    ) {
        if let Selection::Preparing(plan) = &self.selection {
            if audition.ready(plan, rate, launch) {
                self.selection = audition.finish(plan, rate).into();
            }
        } else {
            audition.keep_comparison(rate);
        }
    }

    pub(super) fn busy(&self) -> bool {
        if !matches!(self.stop_check, StopCheck::Idle)
            || matches!(self.waiting, PendingCommand::PlaySent)
        {
            return true;
        }
        // A synthesis result wakes the window. Only the queue needs a timer.
        !matches!(self.selection, Selection::Preparing(_))
            && (matches!(
                self.selection,
                Selection::Ready {
                    unsent: Some(_),
                    ..
                }
            ) || self.preview.is_some()
                || !matches!(self.waiting, PendingCommand::None))
    }

    pub(super) fn problem(&self) -> Option<&str> {
        if let Selection::Failed(text) = &self.selection {
            Some(text)
        } else {
            None
        }
    }

    pub(super) fn cancel_start(&mut self) {
        self.preview = None;
        self.waiting.cancel_play();
    }

    pub(super) fn replace(&mut self, mix: impl Into<Selection>, changed: bool) {
        self.selection = mix.into();
        // Updating the MIDI note or backing groove leaves this stroke alone.
        if changed {
            self.preview = Some(Preview::OnChange);
        }
    }

    pub(super) fn listen(&mut self) {
        self.preview = Some(Preview::Listen);
    }

    pub(super) fn button(&self, reported: Transport) -> Command {
        self.waiting.button(reported)
    }

    /// Stop is immediate. Play waits for the edits of this frame.
    pub(super) fn press(&mut self, output: &mut impl Output, command: Command, now: Instant) {
        self.preview = None;
        match command {
            Command::Play => {
                self.stop_check = StopCheck::Idle;
                self.waiting.hold(command, now);
            }
            Command::Stop => self.stop(output, now, false),
        }
    }

    fn stop(&mut self, output: &mut impl Output, now: Instant, retry: bool) {
        self.stop_check = StopCheck::ThisFrame;
        self.waiting
            .record(Command::Stop, &output.control(Command::Stop), retry, now);
    }

    pub(super) fn stopping(&self) -> bool {
        self.waiting.command() == Some(Command::Stop)
    }

    pub(super) fn deliver(
        &mut self,
        output: &mut impl Output,
        reported: Option<Transport>,
        now: Instant,
        press: Press,
    ) {
        if reported.is_none() {
            self.stop_check = StopCheck::Idle;
            self.preview = None;
            self.waiting = PendingCommand::None;
            return;
        }
        let due = self.waiting.due(now, reported);
        if due == Some(Command::Stop) {
            self.stop(output, now, true);
        }
        match self.stop_check {
            StopCheck::ThisFrame => {
                // Listen can arrive after Stop in the same frame.
                self.preview = None;
                self.stop_check = StopCheck::After(now + RETRY_INTERVAL);
            }
            StopCheck::After(at) if reported == Some(Transport::Stopped) && now >= at => {
                self.stop_check = StopCheck::Idle;
            }
            StopCheck::Idle | StopCheck::After(_) => {}
        }
        // A Stop can finish an edit. Drop its automatic preview even when
        // the queue cannot take the new mix until a later frame.
        if self.preview == Some(Preview::OnChange)
            && (!matches!(self.stop_check, StopCheck::Idle) || !self.waiting.can_preview(reported))
        {
            self.preview = None;
        }
        let play = due == Some(Command::Play);
        let (track, unsent) = match &mut self.selection {
            Selection::Preparing(_) => return,
            Selection::Failed(_) => {
                self.cancel_start();
                return;
            }
            Selection::Ready { track, unsent } => (*track, unsent),
        };
        if let Some((mix, tracks)) = unsent.take() {
            if let Err(refused) = output.offer(mix) {
                *unsent = Some((refused, tracks));
                return;
            }
            self.accepted = Some(tracks);
        }
        if play && !press.holds_play() {
            self.preview = None;
            self.waiting
                .record(Command::Play, &output.control(Command::Play), true, now);
        }
        if self.preview.is_some()
            && press == Press::None
            && !matches!(output.listen(track), Err(AudioError::QueueFull))
        {
            self.preview = None;
        }
    }
}

impl From<Result<Mix, String>> for Selection {
    fn from(result: Result<Mix, String>) -> Self {
        match result {
            Ok(mix) => Self::Ready {
                track: mix.place,
                unsent: Some((mix.arrangement, mix.tracks)),
            },
            Err(text) => Self::Failed(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Audition, Comparison};
    use std::error::Error;
    use syzygy_document::instrument::kit::Kit;
    use syzygy_engine::Articulation::{self, HatPedal, RideBell, RideBow};

    type TestResult = Result<(), Box<dyn Error>>;
    const STOPPED: Option<Transport> = Some(Transport::Stopped);

    use crate::fake::{Heard, Queue};

    fn mix(stroke: Articulation) -> Result<Mix, String> {
        let kit = Kit::shipped();
        let selected = kit.preset(stroke).ok_or("no stroke")?.sound(kit);
        let mut stage = Audition::new().map_err(|error| error.to_string())?;
        let plan = stage.plan(
            kit,
            Comparison::Own(stroke.info().instrument),
            selected,
            true,
            None,
        );
        stage.finish(&plan, 8000)
    }

    #[test]
    fn a_silent_edit_preserves_a_listen_waiting_for_the_queue() {
        let now = Instant::now();
        let mut queue = Queue::default();
        let mut lab = Playback::new(mix(RideBell));
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        lab.listen();
        queue.refuse = true;
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert!(lab.busy());
        lab.replace(mix(RideBell), false);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert_eq!(
            queue.calls,
            [
                Heard::Accepted,
                Heard::Accepted,
                Heard::Listen(Some(RideBell))
            ]
        );
        assert!(!lab.busy());
    }

    #[test]
    fn a_slow_edit_does_not_make_the_report_from_before_stop_current() {
        let now = Instant::now();
        let mut queue = Queue::default();
        let mut lab = Playback::new(mix(RideBow));
        lab.press(&mut queue, Command::Play, now);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        queue.calls.clear();
        lab.press(&mut queue, Command::Stop, now);
        lab.replace(mix(RideBell), true);
        // The sound took time to build. The frame still has the old report.
        let later = now + RETRY_INTERVAL;
        lab.deliver(&mut queue, STOPPED, later, Press::None);
        assert_eq!(queue.calls, [Heard::Stop, Heard::Accepted]);
        assert!(lab.busy());
        lab.deliver(&mut queue, STOPPED, later + RETRY_INTERVAL, Press::None);
        assert!(!lab.busy());
    }

    #[test]
    fn stop_does_not_preview_the_edit_it_finishes() {
        for (refuse_play, refuse_mix, report) in [
            (true, false, STOPPED),
            (false, false, STOPPED),
            (false, true, Some(Transport::Playing)),
        ] {
            let now = Instant::now();
            let mut queue = Queue::default();
            let mut lab = Playback::new(mix(RideBow));
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            queue.refuse = refuse_play;
            lab.press(&mut queue, Command::Play, now);
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            queue.calls.clear();
            lab.press(&mut queue, Command::Stop, now);
            lab.replace(mix(RideBell), true);
            queue.refuse = refuse_mix;
            lab.deliver(&mut queue, report, now, Press::None);
            lab.deliver(&mut queue, STOPPED, now + RETRY_INTERVAL, Press::None);
            assert_eq!(queue.calls, [Heard::Stop, Heard::Accepted]);
            assert!(!lab.busy());
        }
    }

    #[test]
    fn listen_and_play_must_wait_for_the_selected_sound() -> TestResult {
        let now = Instant::now();
        for play in [false, true] {
            let mut queue = Queue::default();
            let mut lab = Playback::new(mix(RideBow));
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            assert_eq!(queue.calls, [Heard::Accepted]);
            let mix = mix(RideBell)?;
            let place = mix.place;
            let original = mix.arrangement.sound(place).ok_or("no Bell")?.clone();
            lab.replace(Ok(mix), true);
            queue.refuse = true;
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            assert!(lab.busy());
            assert_eq!(queue.calls, [Heard::Accepted]);
            if play {
                lab.press(&mut queue, Command::Play, now);
            } else {
                lab.listen();
            }
            for _ in 0..2 {
                lab.deliver(&mut queue, STOPPED, now, Press::None);
            }
            assert!(
                queue
                    .mixed
                    .sound(place)
                    .is_some_and(|sent| sent.is_same(&original))
            );
            let hit = if play {
                Heard::Play
            } else {
                Heard::Listen(Some(RideBell))
            };
            assert_eq!(queue.calls, [Heard::Accepted, Heard::Accepted, hit]);
        }
        Ok(())
    }

    #[test]
    fn a_retried_play_takes_the_last_edit_and_suppresses_previews_until_reported() {
        let mut queue = Queue::default();
        let mut lab = Playback::new(mix(RideBow));
        let now = Instant::now();
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        queue.refuse = true;
        lab.press(&mut queue, Command::Play, now);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert_eq!(lab.button(Transport::Stopped), Command::Stop);
        lab.replace(mix(RideBell), true);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert_eq!(queue.calls, [Heard::Accepted, Heard::Accepted]);
        let later = now + RETRY_INTERVAL;
        lab.deliver(&mut queue, STOPPED, later, Press::None);
        assert_eq!(lab.button(Transport::Stopped), Command::Stop);
        lab.replace(mix(HatPedal), true);
        lab.deliver(&mut queue, STOPPED, later, Press::None);
        lab.deliver(&mut queue, Some(Transport::Playing), later, Press::None);
        assert_eq!(
            queue.calls,
            [
                Heard::Accepted,
                Heard::Accepted,
                Heard::Play,
                Heard::Accepted
            ]
        );
        assert!(!lab.busy());
    }

    #[test]
    fn a_stop_has_to_outlive_the_stale_report_from_before_play() {
        let now = Instant::now();
        for refuse in [false, true] {
            let mut queue = Queue::default();
            let mut lab = Playback::new(mix(RideBow));
            lab.press(&mut queue, Command::Play, now);
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            assert_eq!(lab.button(Transport::Stopped), Command::Stop);
            queue.refuse = refuse;
            lab.press(&mut queue, Command::Stop, now);
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            assert!(lab.busy());
            let next = now + RETRY_INTERVAL;
            lab.deliver(&mut queue, Some(Transport::Playing), next, Press::None);
            assert!(lab.busy());
            lab.deliver(&mut queue, STOPPED, next + RETRY_INTERVAL, Press::None);
            assert!(!lab.busy());
            assert_eq!(lab.button(Transport::Stopped), Command::Play);
            assert_eq!(queue.calls, [Heard::Accepted, Heard::Play, Heard::Stop]);
        }
    }

    #[test]
    fn a_quiet_lab_needs_no_polling_between_button_updates() {
        let mut queue = Queue::default();
        let mut lab = Playback::new(mix(RideBow));
        let now = Instant::now();
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert!(!lab.busy());
        for (command, old, new) in [
            (Command::Play, STOPPED, Some(Transport::Playing)),
            (Command::Stop, Some(Transport::Playing), STOPPED),
        ] {
            lab.press(&mut queue, command, now);
            lab.deliver(&mut queue, old, now, Press::None);
            assert!(lab.busy(), "{command:?}");
            lab.deliver(&mut queue, new, now + RETRY_INTERVAL, Press::None);
            assert!(!lab.busy(), "{command:?}");
        }
    }

    #[test]
    fn stopping_and_losing_output_both_cancel_waiting_play_and_listen() {
        for stop in [true, false] {
            let mut queue = Queue {
                refuse: true,
                ..Queue::default()
            };
            let mut lab = Playback::new(mix(RideBow));
            let now = Instant::now();
            lab.press(&mut queue, Command::Play, now);
            lab.listen();
            lab.deliver(&mut queue, STOPPED, now, Press::None);
            if stop {
                lab.press(&mut queue, Command::Stop, now);
            } else {
                lab.deliver(&mut queue, None, now, Press::None);
            }
            lab.deliver(&mut queue, STOPPED, now + RETRY_INTERVAL, Press::None);
            let mut expected = Vec::new();
            if stop {
                expected.push(Heard::Stop);
            }
            expected.push(Heard::Accepted);
            assert_eq!(queue.calls, expected);
            assert_eq!(lab.button(Transport::Stopped), Command::Play);
        }
    }

    #[test]
    fn a_failed_mix_cannot_play_the_previous_one_and_a_later_choice_recovers() {
        let mut queue = Queue::default();
        let mut lab = Playback::new(mix(RideBell));
        let now = Instant::now();
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        lab.replace(Err("could not load".into()), true);
        lab.listen();
        lab.press(&mut queue, Command::Play, now);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert_eq!(lab.problem(), Some("could not load"));
        assert_eq!(queue.calls, [Heard::Accepted]);
        lab.replace(mix(HatPedal), true);
        lab.deliver(&mut queue, STOPPED, now, Press::Held);
        queue.refuse = true;
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert_eq!(queue.calls, [Heard::Accepted, Heard::Accepted]);
        lab.deliver(&mut queue, STOPPED, now, Press::None);
        assert_eq!(
            queue.calls,
            [
                Heard::Accepted,
                Heard::Accepted,
                Heard::Listen(Some(HatPedal))
            ]
        );
        assert_eq!(lab.problem(), None);
        assert!(!lab.busy());
    }
}
