//! What is left to hear of sounds whose buffers are gone.
//!
//! When a new arrangement replaces the sound of a track or removes the track,
//! the old buffer leaves the audio thread at once and cannot be read later. So
//! the next few milliseconds of what was ringing are worked out at the swap,
//! fading to nothing, and kept here to be played in the blocks that follow.

use super::{MAX_TRACKS, Sources};
use crate::strip::ChannelStrip;

/// The end of one or more sounds, already faded, waiting to be played.
#[derive(Debug)]
pub(crate) struct Tail {
    /// The track slot it belongs to.
    pub(super) track: usize,
    samples: Box<[f32]>,
    /// How many of `samples` have been played: all of them when there is
    /// nothing to hear.
    played: usize,
}

impl Tail {
    pub(super) fn silent(frames: u16) -> Self {
        let samples = vec![0.0; usize::from(frames)].into_boxed_slice();
        Self {
            track: 0,
            played: samples.len(),
            samples,
        }
    }

    const fn is_active(&self) -> bool {
        self.played < self.samples.len()
    }

    /// The samples from the next frame on, at full length, to add more to:
    /// what was not played yet comes first and silence follows it.
    fn open(&mut self) -> &mut [f32] {
        let played = self.played.min(self.samples.len());
        for sample in self.samples.iter_mut().take(played) {
            *sample = 0.0;
        }
        self.samples.rotate_left(played);
        self.played = 0;
        &mut self.samples
    }

    /// Adds the next samples to `target`, and moves on.
    pub(crate) fn add_to(&mut self, target: &mut [f32]) {
        let rest = self.samples.get(self.played..).unwrap_or_default();
        for (slot, sample) in target.iter_mut().zip(rest) {
            *slot += sample;
        }
        self.played += rest.len().min(target.len());
    }
}

/// One tail for each track, and one for all that belongs to no track any more.
///
/// The memory is set aside once, when the sequencer is made. A track never
/// needs a second tail: when its sound is replaced again before the first
/// tail is over, the new end is added to what is left of it.
#[derive(Debug)]
pub(super) struct Tails {
    /// Not in track order. These still have to go through the strip of their
    /// track, so its volume, mute and equalizer act on them as on any sound.
    tracks: [Tail; MAX_TRACKS],
    /// This goes through no strip: that of a removed track is gone, so what was left
    /// of its sounds has been through it already. A click of the metronome never has one.
    loose: Tail,
}

impl Tails {
    /// Tails that last `frames` frames, all silent.
    pub(super) fn new(frames: u16) -> Self {
        Self {
            tracks: std::array::from_fn(|_| Tail::silent(frames)),
            loose: Tail::silent(frames),
        }
    }

    /// The tail of the track in the slot `track`, or a free one that becomes
    /// its tail, to add the end of a sound to.
    pub(super) fn open(&mut self, track: usize) -> &mut [f32] {
        let mut tails = self.tracks.iter();
        let index = tails
            .position(|tail| tail.is_active() && tail.track == track)
            .or_else(|| self.tracks.iter().position(|tail| !tail.is_active()));
        // There are as many tails as slots, so there is always one.
        let tail = index.and_then(|index| self.tracks.get_mut(index));
        tail.map_or_else(Default::default, |tail| {
            tail.track = track;
            tail.open()
        })
    }

    /// Follows the tracks to their slots in a new arrangement.
    ///
    /// `strips` are still those of the old one. The tail of a track that was
    /// removed goes through its strip here, for the last time. An equalizer
    /// rings on after its input has ended, so its output is faded as well.
    pub(super) fn carry(&mut self, sources: &Sources, strips: &mut [ChannelStrip]) {
        for (track, strip) in strips.iter_mut().enumerate() {
            let silent = strip.is_idle() && self.sounding().all(|sounding| sounding != track);
            if silent || sources.contains(&Some(track)) {
                continue;
            }
            let end = self.open(track);
            if !strip.is_bypassed() {
                strip.process(end);
                fade(end);
            }
            let tails = self.tracks.iter_mut();
            for tail in tails.filter(|tail| tail.is_active() && tail.track == track) {
                tail.add_to(self.loose.open());
            }
        }
        for tail in self.active() {
            let now = sources
                .iter()
                .position(|source| *source == Some(tail.track));
            tail.track = now.unwrap_or(tail.track);
        }
    }

    /// The track slots that have a tail to play.
    pub(super) fn sounding(&self) -> impl Iterator<Item = usize> {
        self.tracks
            .iter()
            .filter(|tail| tail.is_active())
            .map(|tail| tail.track)
    }

    /// The tails of the tracks that have something left to play.
    pub(super) fn active(&mut self) -> impl Iterator<Item = &mut Tail> {
        self.tracks.iter_mut().filter(|tail| tail.is_active())
    }

    /// The tail that goes through no strip, to add the end of a sound to.
    pub(super) fn open_loose(&mut self) -> &mut [f32] {
        self.loose.open()
    }

    /// The finished fade belongs to the outgoing master. Several quick
    /// replacements can contribute to the same few milliseconds.
    pub(super) fn finish(&mut self, master: &mut ChannelStrip, outgoing: &mut Tail) {
        if !master.is_bypassed() {
            // The equalizer can still be ringing after the voice faded.
            let end = self.loose.open();
            master.process(end);
            fade(end);
        }
        self.loose.add_to(outgoing.open());
    }

    /// Adds the next samples of the tail that goes through no strip to `out`.
    pub(super) fn add_loose_to(&mut self, out: &mut [f32]) {
        self.loose.add_to(out);
    }
}

/// Lets `samples` fall in a straight line to nothing.
fn fade(samples: &mut [f32]) {
    let frames = u16::try_from(samples.len()).unwrap_or(u16::MAX);
    for (sample, left) in samples.iter_mut().zip((1..=frames).rev()) {
        *sample *= f32::from(left) / f32::from(frames);
    }
}
