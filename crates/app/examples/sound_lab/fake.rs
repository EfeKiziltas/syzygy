//! A recording output for both controller and window tests.
use crate::Output;
use syzygy::transport::Command;
use syzygy_audio::Arrangement;
use syzygy_engine::Articulation;
use syzygy_player::AudioError;

#[derive(Debug, PartialEq)]
pub(super) enum Heard {
    Accepted,
    Listen(Option<Articulation>),
    Play,
    Stop,
}

#[derive(Default)]
pub(super) struct Queue {
    pub(super) calls: Vec<Heard>,
    pub(super) mixed: Arrangement,
    pub(super) refuse: bool,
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
