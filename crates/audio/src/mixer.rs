//! Everything between the strokes and the loudspeaker.

use syzygy_engine::Tempo;

use crate::limiter::limit;
use crate::sequencer::Sequencer;
use crate::strip::{ChannelStrip, StripSettings};

/// A [`Sequencer`] followed by the master strip and the limiter, in that order.
///
/// Live playback and the WAV export both take their samples from here, so a
/// file sounds like what was heard. The limiter comes last, so the master volume
/// can bring a loud mix back before it. Rendering is as real-time safe as the
/// sequencer is.
#[derive(Debug)]
pub struct Mixer {
    sequencer: Sequencer,
    /// Volume and tone control for the whole mix, after every track's own; a
    /// true bypass while neutral.
    master: ChannelStrip,
}

impl Mixer {
    /// A stopped mixer with nothing to play and a neutral master.
    #[must_use]
    pub fn new(sample_rate: u32, tempo: Tempo) -> Self {
        Self {
            sequencer: Sequencer::new(sample_rate, tempo),
            master: ChannelStrip::new(sample_rate),
        }
    }

    /// What plays the tracks, to read from.
    #[must_use]
    pub const fn sequencer(&self) -> &Sequencer {
        &self.sequencer
    }

    /// What plays the tracks, to control.
    pub const fn sequencer_mut(&mut self) -> &mut Sequencer {
        &mut self.sequencer
    }

    /// Changes the master strip, sliding to the new volume.
    pub fn set_master(&mut self, settings: StripSettings) {
        if self.master.at_zero() && settings.gain() > 0.0 {
            // Raising a muted master must not reveal a removed track or
            // the old equalizer's tail. Live voices still ramp up normally.
            self.sequencer.discard_detached_tail();
            self.master.snap(StripSettings::new(0.0, settings.eq()));
        }
        self.master.set(settings);
    }

    /// Changes the master strip at once, for before the first sample.
    pub fn snap_master(&mut self, settings: StripSettings) {
        self.master.snap(settings);
    }

    /// Fills `out` with the finished mix, replacing what was in it, and
    /// advances time by its length.
    pub fn render(&mut self, out: &mut [f32]) {
        self.sequencer.render(out);
        self.master.process(out);
        for sample in out {
            *sample = limit(*sample);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::sync::Arc;

    use syzygy_engine::{Instrument, StepDuration, Track};

    use super::*;
    use crate::arrangement::Arrangement;
    use crate::eq::EqSettings;
    use crate::sound::Sound;
    use crate::transport::Transport;

    /// Two tracks at 0.8 each, so the mix is 1.6: past full scale.
    fn loud(master: f32) -> Result<Vec<f32>, Box<dyn Error>> {
        let long: Sound = Arc::from(vec![0.8_f32; 1_000]);
        let track = Track {
            part: Instrument::Kick.into(),
            cell: "X".parse()?,
            step: StepDuration::QUARTER,
        };
        let tracks = [(track.clone(), long.clone()), (track, long)];
        let mut mixer = Mixer::new(48_000, Tempo::new(120)?);
        let _ = mixer
            .sequencer_mut()
            .set_arrangement(Arrangement::from_tracks(tracks)?);
        mixer.snap_master(StripSettings::new(master, EqSettings::FLAT));
        mixer.sequencer_mut().play();
        let mut out = vec![0.0; 500];
        mixer.render(&mut out);
        assert_eq!(mixer.sequencer().transport(), Transport::Playing);
        Ok(out)
    }

    #[test]
    fn the_master_comes_before_the_limiter() -> Result<(), Box<dyn Error>> {
        // From the first sample on: a snapped master does not slide.
        assert!(loud(0.25)?.iter().all(|s| (s - 0.4).abs() < 1e-6));
        // Left as loud as it is, the mix is bent to fit.
        assert!(loud(1.0)?.iter().all(|s| *s > 0.9 && *s < 1.0));
        Ok(())
    }
}
