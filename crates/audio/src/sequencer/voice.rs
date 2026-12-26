//! The sounds that are ringing.

use syzygy_engine::{Hat, Step};

use super::{Lane, MAX_TRACKS};
use crate::arrangement::Arrangement;
use crate::sound::Contact;

/// One sound currently playing.
#[derive(Debug, Clone, Copy)]
pub(super) struct Voice {
    pub(super) active: bool,
    /// The track whose sound this is. A track number, not the sound itself,
    /// so a voice owns nothing that would have to be freed.
    pub(super) track: usize,
    /// How hard the stroke was: which of the track's sounds this is.
    pub(super) step: Step,
    /// A scheduled stroke waiting to sound or still playing its short
    /// attack. Previews and ringing tails use the original samples.
    pub(super) scheduled: Option<Contact>,
    /// Retain the position at the strike, even if a later edit reuses its WAV.
    pub(super) hat: Option<Hat>,
    /// How many samples of the sound have been played; also its age.
    pub(super) position: usize,
    pub(super) gain: f32,
    /// How many frames of its fade-out are left; it means nothing for a voice
    /// that rings on and is not fading.
    pub(super) fade_left: u16,
}

impl Voice {
    pub(super) const IDLE: Self = Self {
        active: false,
        track: 0,
        step: Step::Rest,
        scheduled: None,
        hat: None,
        position: 0,
        gain: 0.0,
        fade_left: 0,
    };
}

/// A short alternative contact joins the same long tail. A buffer or
/// a fade can end before, at, or after the join.
pub(super) fn mix_voice(
    voice: &mut Voice,
    arrangement: &Arrangement,
    target: &mut [f32],
    fade: u16,
) {
    let Some(sounds) = arrangement.sound(voice.track) else {
        voice.active = false;
        return;
    };
    let add = |voice: &mut Voice, samples: &[f32], out: &mut [f32]| {
        if fade == 0 {
            add_voice(voice, samples, out);
        } else {
            add_fading_voice(voice, samples, out, fade);
        }
    };
    let mut tail = target;
    if let Some(contact) = voice.scheduled {
        if let Some(attack) = sounds.attack(voice.step, contact) {
            let left = attack.len().saturating_sub(voice.position);
            let (first, rest) = tail.split_at_mut(left.min(tail.len()));
            add(voice, attack, first);
            if first.len() < left {
                return;
            }
            tail = rest;
        }
        voice.scheduled = None;
    }
    // Even an empty remainder advances the active flag from the end of
    // the contact to the end of the full sound.
    add(voice, sounds.of(voice.step), tail);
}

/// How loud a stroke of the given strength is played, from 0.0 (silent) to 1.0.
pub(super) const fn gain(step: Step) -> f32 {
    match step {
        Step::Rest => 0.0,
        Step::Ghost => 0.2,
        Step::Stroke => 0.55,
        Step::Accent => 1.0,
    }
}

/// Adds the rest of `sound` that `voice` has not played to `target`, and moves the voice on.
pub(super) fn add_voice(voice: &mut Voice, sound: &[f32], target: &mut [f32]) {
    let heard = sound.get(voice.position..).unwrap_or_default();
    // Count first, add second: a loop whose body only touches the two
    // slices (no counter to bump) is one the compiler turns into SIMD
    // code, whatever the build profile inlines around it.
    let played = target.len().min(heard.len());
    let gain = voice.gain;
    for (slot, sample) in target.iter_mut().zip(heard) {
        *slot += sample * gain;
    }
    voice.position += played;
    voice.active = voice.position < sound.len();
}

/// Like [`add_voice`] for a sound that is fading out over `fade_len` frames:
/// its volume falls in a straight line to nothing over the frames it has left.
pub(super) fn add_fading_voice(
    voice: &mut Voice,
    sound: &[f32],
    target: &mut [f32],
    fade_len: u16,
) {
    let heard = sound.get(voice.position..).unwrap_or_default();
    let length = f32::from(fade_len);
    let mut played = 0;
    for (slot, sample) in target.iter_mut().zip(heard) {
        if voice.fade_left == 0 {
            break;
        }
        *slot += sample * voice.gain * (f32::from(voice.fade_left) / length);
        voice.fade_left -= 1;
        played += 1;
    }
    voice.position += played;
    voice.active = voice.fade_left > 0 && voice.position < sound.len();
}

/// Starts the sound of a stroke in a free voice, or takes one over.
///
/// When every voice is busy, the sound that goes is the oldest one of the
/// track that holds the most voices (the oldest overall among tracks tied for
/// that), so a dense track pays for its own strokes and one long cymbal is
/// not sacrificed to it. The work is bounded by the size of the pool.
///
/// Returns the sound that was taken over, if it was still ringing, so it can
/// fade out instead of stopping with a click.
pub(super) fn start_voice(
    voices: &mut [Voice],
    track: usize,
    step: Step,
    hat: Option<Hat>,
    lane: Option<&mut Lane>,
) -> Option<Voice> {
    let any_free = voices.iter().any(|voice| !voice.active);
    let slot = if any_free {
        voices.iter_mut().find(|voice| !voice.active)
    } else {
        // An accent and a burst of previews can be equally new. The
        // previews can give up a slot before their first sample, but
        // never displace a scheduled stroke due on this very frame.
        let available = |voice: &Voice| voice.position > 0 || voice.scheduled.is_none();
        let mut held = [0_usize; MAX_TRACKS];
        for voice in voices.iter().filter(|v| available(v)) {
            for count in held.iter_mut().skip(voice.track).take(1) {
                *count += 1;
            }
        }
        let most = held.iter().copied().max().unwrap_or(0);
        voices
            .iter_mut()
            .filter(|v| available(v))
            .filter(|voice| held.get(voice.track).is_some_and(|&count| count == most))
            .max_by_key(|voice| voice.position)
    }?;
    // A sound that has not made a sound yet has nothing to fade.
    let stolen = (slot.active && slot.position > 0).then_some(*slot);
    *slot = Voice {
        active: true,
        track,
        step,
        gain: gain(step),
        hat,
        scheduled: lane.map(|lane| lane.next_contact(step)),
        ..Voice::IDLE
    };
    stolen
}

/// Lets a sound that lost its voice fade out in a spare slot, if there is one
/// (otherwise it is cut off, as it would be without a fade).
pub(super) fn fade_out(fading: &mut [Voice], stolen: Voice, frames: u16) {
    if frames == 0 {
        return;
    }
    if let Some(slot) = fading.iter_mut().find(|voice| !voice.active) {
        *slot = Voice {
            fade_left: frames,
            ..stolen
        };
    }
}
