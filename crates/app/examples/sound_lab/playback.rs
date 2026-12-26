//! The latest sound must reach the player before Listen or Play.
//! Stop uses its reserved space even while a comparison is waiting.

use std::time::Instant;

use syzygy::transport::{Command, PendingCommand};
use syzygy_audio::{Arrangement, Transport};
use syzygy_engine::Step;
use syzygy_player::{AudioError, Player};

pub(super) trait Output {
    fn offer(&mut self, mix: Arrangement) -> Result<(), Arrangement>;
    fn control(&mut self, command: Command) -> Result<(), AudioError>;
    fn listen(&mut self, track: usize) -> Result<(), AudioError>;
}

impl Output for Player {
    fn offer(&mut self, mix: Arrangement) -> Result<(), Arrangement> {
        self.try_set_arrangement(mix)
    }

    fn control(&mut self, command: Command) -> Result<(), AudioError> {
        match command {
            Command::Play => self.play(),
            Command::Stop => self.stop(),
        }
    }

    fn listen(&mut self, track: usize) -> Result<(), AudioError> {
        self.strike(track, Step::Accent)
    }
}

#[derive(PartialEq)]
enum Preview {
    OnChange,
    Listen,
}

struct Selection {
    track: usize,
    unsent: Option<Arrangement>,
}

pub(super) struct Playback {
    selection: Result<Selection, String>,
    waiting: PendingCommand,
    preview: Option<Preview>,
    /// Keep updating the button until the player reports Stop.
    stopping: bool,
}

impl Playback {
    pub(super) fn new(mix: Result<(Arrangement, usize), String>) -> Self {
        Self {
            selection: mix.map(Selection::from),
            waiting: PendingCommand::None,
            preview: None,
            stopping: false,
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.stopping
            || self.selection.as_ref().is_ok_and(|s| s.unsent.is_some())
            || self.preview.is_some()
            || !matches!(self.waiting, PendingCommand::None)
    }

    pub(super) fn problem(&self) -> Option<&str> {
        self.selection.as_ref().err().map(String::as_str)
    }

    pub(super) fn replace(&mut self, mix: Result<(Arrangement, usize), String>, changed: bool) {
        self.selection = mix.map(Selection::from);
        self.preview = changed.then_some(Preview::OnChange);
    }

    pub(super) fn listen(&mut self) {
        self.preview = Some(Preview::Listen);
    }

    pub(super) fn button(&self, reported: Transport) -> Command {
        if reported == Transport::Stopped
            && !matches!(
                self.waiting,
                PendingCommand::PlaySent
                    | PendingCommand::Retry {
                        command: Command::Play,
                        ..
                    }
            )
        {
            Command::Play
        } else {
            Command::Stop
        }
    }

    /// Stop is immediate. Play waits for the edits of this frame.
    pub(super) fn press(&mut self, output: &mut impl Output, command: Command, now: Instant) {
        self.preview = None;
        self.stopping = command == Command::Stop;
        match command {
            Command::Play => self.waiting.hold(command, now),
            Command::Stop => self
                .waiting
                .record(command, &output.control(command), false, now),
        }
    }

    pub(super) fn deliver(
        &mut self,
        output: &mut impl Output,
        reported: Option<Transport>,
        now: Instant,
        pointer_down: bool,
    ) {
        self.stopping &= reported.is_some_and(|state| state != Transport::Stopped);
        if reported.is_none() {
            self.preview = None;
            self.waiting = PendingCommand::None;
            return;
        }
        if self.waiting.due(Command::Stop, now, reported) {
            self.waiting
                .record(Command::Stop, &output.control(Command::Stop), true, now);
        }
        let play = self.waiting.due(Command::Play, now, reported);
        let Ok(current) = &mut self.selection else {
            self.preview = None;
            if play {
                self.waiting = PendingCommand::None;
            }
            return;
        };
        if let Some(mix) = current.unsent.take()
            && let Err(refused) = output.offer(mix)
        {
            current.unsent = Some(refused);
            return;
        }
        if play {
            self.preview = None;
            self.waiting
                .record(Command::Play, &output.control(Command::Play), true, now);
        }
        // An automatic preview must not leak into the groove or follow Stop.
        if self.preview == Some(Preview::OnChange) && !self.waiting.can_preview(reported) {
            self.preview = None;
        }
        if self.preview.is_some()
            && !pointer_down
            && !matches!(output.listen(current.track), Err(AudioError::QueueFull))
        {
            self.preview = None;
        }
    }
}

impl From<(Arrangement, usize)> for Selection {
    fn from((mix, track): (Arrangement, usize)) -> Self {
        Self {
            track,
            unsent: Some(mix),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Audition;
    use std::error::Error;
    use syzygy::transport::RETRY_INTERVAL;
    use syzygy_document::instrument::kit::Kit;
    use syzygy_engine::Articulation::{self, HatPedal, RideBell, RideBow};

    type TestResult = Result<(), Box<dyn Error>>;
    const STOPPED: Option<Transport> = Some(Transport::Stopped);

    #[derive(Debug, PartialEq)]
    enum Heard {
        Accepted,
        Listen(Option<Articulation>),
        Play,
        Stop,
    }

    #[derive(Default)]
    struct Queue {
        calls: Vec<Heard>,
        mixed: Arrangement,
        refuse: bool,
    }

    impl Output for Queue {
        fn offer(&mut self, mix: Arrangement) -> Result<(), Arrangement> {
            if std::mem::take(&mut self.refuse) {
                return Err(mix);
            }
            self.mixed = mix;
            self.calls.push(Heard::Accepted);
            Ok(())
        }
        fn control(&mut self, command: Command) -> Result<(), AudioError> {
            if std::mem::take(&mut self.refuse) {
                return Err(AudioError::QueueFull);
            }
            self.calls.push(match command {
                Command::Play => Heard::Play,
                Command::Stop => Heard::Stop,
            });
            Ok(())
        }
        fn listen(&mut self, track: usize) -> Result<(), AudioError> {
            if std::mem::take(&mut self.refuse) {
                return Err(AudioError::QueueFull);
            }
            let stroke = self
                .mixed
                .pattern()
                .tracks
                .get(track)
                .and_then(|track| track.part.articulation());
            self.calls.push(Heard::Listen(stroke));
            Ok(())
        }
    }

    fn mix(stroke: Articulation) -> Result<(Arrangement, usize), String> {
        let kit = Kit::shipped();
        let selected = kit.preset(stroke).ok_or("no stroke")?.sound(kit);
        let mut stage = Audition::new().map_err(|error| error.to_string())?;
        stage.prepare(kit, stroke.info().instrument, selected, true, 8000)
    }

    #[test]
    fn listen_and_play_must_wait_for_the_selected_sound() -> TestResult {
        let now = Instant::now();
        for play in [false, true] {
            let mut queue = Queue::default();
            let mut lab = Playback::new(mix(RideBow));
            lab.deliver(&mut queue, STOPPED, now, false);
            assert_eq!(queue.calls, [Heard::Accepted]);
            let (mix, place) = mix(RideBell)?;
            let original = mix.sound(place).ok_or("no Bell")?.clone();
            lab.replace(Ok((mix, place)), true);
            queue.refuse = true;
            lab.deliver(&mut queue, STOPPED, now, false);
            assert!(lab.busy());
            assert_eq!(queue.calls, [Heard::Accepted]);
            if play {
                lab.press(&mut queue, Command::Play, now);
            } else {
                lab.listen();
            }
            for _ in 0..2 {
                lab.deliver(&mut queue, STOPPED, now, false);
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
        lab.deliver(&mut queue, STOPPED, now, false);
        queue.refuse = true;
        lab.press(&mut queue, Command::Play, now);
        lab.deliver(&mut queue, STOPPED, now, false);
        assert_eq!(lab.button(Transport::Stopped), Command::Stop);
        lab.replace(mix(RideBell), true);
        lab.deliver(&mut queue, STOPPED, now, false);
        assert_eq!(queue.calls, [Heard::Accepted, Heard::Accepted]);
        let later = now + RETRY_INTERVAL;
        lab.deliver(&mut queue, STOPPED, later, false);
        assert_eq!(lab.button(Transport::Stopped), Command::Stop);
        lab.replace(mix(HatPedal), true);
        lab.deliver(&mut queue, STOPPED, later, false);
        lab.deliver(&mut queue, Some(Transport::Playing), later, false);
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
    fn a_quiet_lab_needs_no_polling_between_button_updates() {
        let mut queue = Queue::default();
        let mut lab = Playback::new(mix(RideBow));
        let now = Instant::now();
        lab.deliver(&mut queue, STOPPED, now, false);
        assert!(!lab.busy());
        for (command, old, new) in [
            (Command::Play, STOPPED, Some(Transport::Playing)),
            (Command::Stop, Some(Transport::Playing), STOPPED),
        ] {
            lab.press(&mut queue, command, now);
            lab.deliver(&mut queue, old, now, false);
            assert!(lab.busy(), "{command:?}");
            lab.deliver(&mut queue, new, now + RETRY_INTERVAL, false);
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
            lab.deliver(&mut queue, STOPPED, now, false);
            if stop {
                lab.press(&mut queue, Command::Stop, now);
            } else {
                lab.deliver(&mut queue, None, now, false);
            }
            lab.deliver(&mut queue, STOPPED, now + RETRY_INTERVAL, false);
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
        lab.deliver(&mut queue, STOPPED, now, false);
        lab.replace(Err("could not load".into()), true);
        lab.listen();
        lab.press(&mut queue, Command::Play, now);
        lab.deliver(&mut queue, STOPPED, now, false);
        assert_eq!(lab.problem(), Some("could not load"));
        assert_eq!(queue.calls, [Heard::Accepted]);
        lab.replace(mix(HatPedal), true);
        lab.deliver(&mut queue, STOPPED, now, true);
        queue.refuse = true;
        lab.deliver(&mut queue, STOPPED, now, false);
        assert_eq!(queue.calls, [Heard::Accepted, Heard::Accepted]);
        lab.deliver(&mut queue, STOPPED, now, false);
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
