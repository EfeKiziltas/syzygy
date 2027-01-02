//! Everything between the strokes and the loudspeaker.

use syzygy_engine::Tempo;

use crate::arrangement::Arrangement;
use crate::limiter::limit;
use crate::sequencer::{Sequencer, Tail};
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
    /// Already through the previous master, before the final limiter.
    outgoing: Tail,
}

impl Mixer {
    /// A stopped mixer with nothing to play and a neutral master.
    #[must_use]
    pub fn new(sample_rate: u32, tempo: Tempo) -> Self {
        let sequencer = Sequencer::new(sample_rate, tempo);
        Self {
            outgoing: sequencer.silent_tail(),
            sequencer,
            master: ChannelStrip::new(sample_rate),
        }
    }

    /// What plays the tracks, to read from.
    #[must_use]
    pub const fn sequencer(&self) -> &Sequencer {
        &self.sequencer
    }

    /// What plays the tracks, to control. Use [`Self::set_arrangement`]
    /// for a live swap so the previous fade keeps its own master.
    pub const fn sequencer_mut(&mut self) -> &mut Sequencer {
        &mut self.sequencer
    }

    /// Replaces the tracks for live playback. When no track carries
    /// across, the old fade keeps its own gain and EQ even if a different
    /// master and the first hit arrive before the next buffer.
    #[must_use = "drop the old arrangement off the audio thread"]
    pub fn set_arrangement(&mut self, arrangement: Arrangement) -> Arrangement {
        self.replace(arrangement, None)
    }

    /// Open a new document at the current beat, with fresh track identities
    /// and its own master from the first sample.
    #[must_use = "drop the old arrangement off the audio thread"]
    pub fn open_pattern(
        &mut self,
        arrangement: Arrangement,
        tempo: Tempo,
        master: StripSettings,
    ) -> Arrangement {
        self.replace(arrangement, Some((tempo, master)))
    }

    fn replace(
        &mut self,
        arrangement: Arrangement,
        opening: Option<(Tempo, StripSettings)>,
    ) -> Arrangement {
        let sounded = self.sequencer.sounded();
        let old = self
            .sequencer
            .replace_tracks(arrangement, opening.map(|(tempo, _)| tempo));
        let outgoing = sounded && !self.sequencer.sounded();
        if outgoing {
            self.sequencer
                .finish_mix(&mut self.master, &mut self.outgoing);
        }
        if let Some((_, master)) = opening {
            self.master.snap(master);
        } else if outgoing {
            self.master.snap(self.master.settings());
        }
        old
    }

    /// Initial settings take effect at once. Live changes slide.
    pub fn set_master(&mut self, settings: StripSettings) {
        if self.sequencer.sounded() {
            self.master.set(settings);
        } else {
            self.master.snap(settings);
        }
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
        self.outgoing.add_to(out);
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
