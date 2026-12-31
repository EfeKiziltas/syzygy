use std::io::Write;

use midly::num::{u7, u15, u24, u28};
use midly::{
    Format, Header, MetaMessage, MidiMessage, Timing, Track as MidiTrack, TrackEvent,
    TrackEventKind,
};
use syzygy_engine::{Beats, IndexedStroke, Pattern, Step, StepDuration, Tempo, lcm};

use crate::error::ExportError;

/// The General MIDI percussion channel, counted from zero (channel 10).
const DRUM_CHANNEL: u8 = 9;

/// The tick resolution used when no exact one fits in a MIDI file.
const FALLBACK_TICKS_PER_BEAT: u16 = 30_240;

/// The largest tick resolution a MIDI file can store (15 bits).
const MAX_TICKS_PER_BEAT: u64 = 32_767;

/// The smallest resolution we aim for, so that other software shows a fine grid.
const MIN_TICKS_PER_BEAT: u64 = 96;

/// The longest a note sounds: an eighth of a beat.
const MAX_NOTE_BEATS: Beats = Beats::new_raw(1, 8);

/// The most strokes a MIDI export will write.
///
/// The worst pattern the app allows (16 tracks of 32-over-1 tuplets, one of
/// them at 400 bpm against a master of 20, over 512 beats) would hold about
/// 4.9 million strokes and need close to 800 MB of memory. A million strokes
/// is far more than anyone can read in a score and needs about a sixth of that.
pub const MAX_MIDI_STROKES: usize = 1_000_000;

/// The MIDI velocity for a step: ghost 30, stroke 80, accent 120, and 0 for a rest.
#[must_use]
pub const fn midi_velocity(step: Step) -> u8 {
    match step {
        Step::Rest => 0,
        Step::Ghost => 30,
        Step::Stroke => 80,
        Step::Accent => 120,
    }
}

/// How many MIDI ticks make up one beat for this pattern.
///
/// The rule:
///
/// 1. Take the least common multiple of the denominators of every track's step
///    duration. At that resolution every stroke lands on a whole tick.
/// 2. Multiply it by the smallest whole number that brings it to at least 96,
///    which keeps it exact and gives editors a finer grid.
/// 3. If that does not fit in the 15 bits MIDI allows (32767), use 30240
///    instead. Strokes are then rounded to the nearest tick.
///
/// 30240 is divisible by every number from 1 to 10, so common tuplets stay exact.
#[must_use]
pub fn ticks_per_beat(pattern: &Pattern) -> u16 {
    exact_ticks_per_beat(pattern).unwrap_or(FALLBACK_TICKS_PER_BEAT)
}

fn exact_ticks_per_beat(pattern: &Pattern) -> Option<u16> {
    let base = pattern.tracks.iter().try_fold(1, |acc, track| {
        (0..track.step.period()).try_fold(acc, |ticks, i| {
            lcm(ticks, *track.step.duration_at(i)?.denom())
        })
    })?;
    let scaled = base.checked_mul(MIN_TICKS_PER_BEAT.div_ceil(base))?;
    if scaled <= MAX_TICKS_PER_BEAT {
        u16::try_from(scaled).ok()
    } else {
        None
    }
}

/// The tick at which `time` falls, rounded to the nearest, or `None` if it exceeds MIDI's range.
fn tick_at(time: Beats, ticks_per_beat: u16) -> Option<u32> {
    let numerator = u128::from(*time.numer()) * u128::from(ticks_per_beat);
    let denominator = u128::from(*time.denom());
    // Adding half the denominator before dividing rounds halves up.
    let ticks = (numerator * 2 + denominator).checked_div(denominator * 2)?;
    let ticks = u32::try_from(ticks).ok()?;
    (ticks <= u28::max_value().as_int()).then_some(ticks)
}

/// A note-on or note-off at an absolute tick.
#[derive(Debug, Clone, Copy)]
struct Note {
    tick: u32,
    key: u7,
    /// The velocity of a note-on, or `None` for a note-off.
    velocity: Option<u7>,
}

/// Turns notes sorted by tick into events with delta times, then ends the track.
fn with_deltas<'a>(
    notes: &[Note],
    end_tick: u32,
    mut events: MidiTrack<'a>,
) -> Result<MidiTrack<'a>, ExportError> {
    let mut previous = 0;
    for note in notes {
        let message = match note.velocity {
            Some(vel) => MidiMessage::NoteOn { key: note.key, vel },
            None => MidiMessage::NoteOff {
                key: note.key,
                vel: u7::new(0),
            },
        };
        events.push(TrackEvent {
            delta: delta(previous, note.tick)?,
            kind: TrackEventKind::Midi {
                channel: DRUM_CHANNEL.into(),
                message,
            },
        });
        previous = note.tick;
    }
    // No note is later than the span's end, so the track ends exactly there.
    events.push(TrackEvent {
        delta: delta(previous, end_tick)?,
        kind: TrackEventKind::Meta(MetaMessage::EndOfTrack),
    });
    Ok(events)
}

fn delta(from: u32, to: u32) -> Result<u28, ExportError> {
    u28::try_from(to.saturating_sub(from)).ok_or(ExportError::TooLong)
}

/// The notes of one pattern track: every stroke with its note-off.
///
/// `strokes` are the absolute step indices, times and strengths, and `key` is what it
/// plays. Nothing lies after `end_tick`, the end of the span, so that the file is as long as the span: a
/// note that would end later ends there, and a stroke that rounds to the end
/// or past it is moved one tick before it.
fn track_notes(
    strokes: impl Iterator<Item = IndexedStroke>,
    key: u7,
    grid: StepDuration,
    ticks_per_beat: u16,
    end_tick: u32,
) -> Result<Vec<Note>, ExportError> {
    let mut hits = Vec::new();
    for IndexedStroke { index, time, step } in strokes {
        let tick = tick_at(time, ticks_per_beat).ok_or(ExportError::TooLong)?;
        let duration = grid.duration_at(index).ok_or(ExportError::TooLong)?;
        let length = tick_at(duration.min(MAX_NOTE_BEATS), ticks_per_beat)
            .ok_or(ExportError::TooLong)?
            .max(1);
        hits.push((tick.min(end_tick.saturating_sub(1)), step, length));
    }
    // Only when rounding is needed can two strokes share a tick; keep the first.
    hits.dedup_by_key(|(tick, _, _)| *tick);

    let mut notes = Vec::new();
    for (index, (tick, step, length)) in hits.iter().enumerate() {
        // A note ends after its length, but never after the next stroke starts
        // or the span ends.
        let next = hits.get(index + 1).map_or(u32::MAX, |(next, _, _)| *next);
        let off = tick.saturating_add(*length).min(next).min(end_tick);
        notes.push(Note {
            tick: *tick,
            key,
            velocity: Some(u7::new(midi_velocity(*step))),
        });
        notes.push(Note {
            tick: off,
            key,
            velocity: None,
        });
    }
    // At the same tick a note-off (`None`) must come before a note-on.
    notes.sort_by_key(|note| (note.tick, note.velocity.is_some()));
    Ok(notes)
}

/// Writes the first `span` beats of a pattern as a Standard MIDI File (format 1).
///
/// Track 0 holds the tempo and a 4/4 time signature. Each pattern track then
/// gets one MIDI track, named after its instrument, with all notes on channel
/// 10 (General MIDI drums). See [`ticks_per_beat`] for the timing resolution.
/// Track and master volume and equalizer are not part of a MIDI file; only
/// the WAV export applies them. Positive spans round to at least one tick.
///
/// The file is built in memory. To write a file use [`write_midi`], which
/// needs room for one track at a time rather than the whole file.
///
/// # Errors
///
/// The same as [`write_midi`].
pub fn midi_bytes(pattern: &Pattern, tempo: Tempo, span: Beats) -> Result<Vec<u8>, ExportError> {
    let mut bytes = Vec::new();
    write_midi(&mut bytes, pattern, tempo, span)?;
    Ok(bytes)
}

/// [`midi_bytes`], written to `out` one MIDI track at a time.
///
/// Only the strokes and notes of one track exist at any moment, so a dense
/// pattern does not need memory for every track at once. The bytes are exactly
/// those of [`midi_bytes`]. A buffered writer is a good choice for `out`.
///
/// # Errors
///
/// Returns [`ExportError::EmptyPattern`] when the pattern has no tracks,
/// [`ExportError::TooLong`] when a time does not fit in MIDI's 28-bit ticks,
/// [`ExportError::TooLong`] as well when the span holds more than
/// [`MAX_MIDI_STROKES`] strokes (checked before anything is written), and
/// [`ExportError::Midi`] if `out` cannot be written. After an error `out` may
/// hold part of a file.
pub fn write_midi(
    out: impl Write,
    pattern: &Pattern,
    tempo: Tempo,
    span: Beats,
) -> Result<(), ExportError> {
    write_midi_limited(out, pattern, tempo, span, MAX_MIDI_STROKES)
}

/// Whether the first `span` beats of `pattern` hold more than `limit` strokes.
///
/// Counts one step at a time without keeping any, and stops at the first
/// stroke over the limit, so it never needs more memory than a counter.
fn has_more_strokes_than(pattern: &Pattern, span: Beats, limit: usize) -> bool {
    pattern
        .tracks
        .iter()
        .flat_map(|track| track.strokes(Beats::from_integer(0), span))
        .nth(limit)
        .is_some()
}

/// The length of the header chunk of a Standard MIDI File, in bytes.
const HEADER_BYTES: usize = 14;

/// [`write_midi`] with the stroke limit as a parameter, so a test can use a small one.
fn write_midi_limited(
    mut out: impl Write,
    pattern: &Pattern,
    tempo: Tempo,
    span: Beats,
    max_strokes: usize,
) -> Result<(), ExportError> {
    if pattern.tracks.is_empty() {
        return Err(ExportError::EmptyPattern);
    }
    let resolution = ticks_per_beat(pattern);
    // Even the shortest positive span needs a tick to release its first hit.
    let end_tick = tick_at(span, resolution)
        .ok_or(ExportError::TooLong)?
        .max(u32::from(*span.numer() != 0));
    if has_more_strokes_than(pattern, span, max_strokes) {
        return Err(ExportError::TooLong);
    }
    let timing = Timing::Metrical(u15::try_from(resolution).ok_or(ExportError::TooLong)?);
    let header = Header::new(Format::Parallel, timing);

    // The header chunk: "MThd", its length (6), the format (1: parallel
    // tracks), the number of tracks and the ticks per beat.
    let tracks = u16::try_from(pattern.tracks.len() + 1).map_err(|_| ExportError::TooLong)?;
    out.write_all(b"MThd\0\0\0\x06\0\x01")
        .map_err(ExportError::Midi)?;
    out.write_all(&tracks.to_be_bytes())
        .map_err(ExportError::Midi)?;
    out.write_all(&resolution.to_be_bytes())
        .map_err(ExportError::Midi)?;

    // Microseconds per quarter note, rounded. At 20 to 400 bpm it fits in 24 bits.
    let bpm = u32::from(tempo.bpm());
    let micros = (60_000_000 + bpm / 2) / bpm;
    let conductor = vec![
        TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(micros))),
        },
        TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::TimeSignature(4, 2, 24, 8)),
        },
    ];
    let mut chunk = Vec::new();
    let events = with_deltas(&[], end_tick, conductor)?;
    write_track(&mut out, header, &events, &mut chunk)?;
    for track in &pattern.tracks {
        let strokes = track.indexed_strokes(Beats::from_integer(0), span);
        let label = track.part.label();
        let name = vec![TrackEvent {
            delta: u28::new(0),
            kind: TrackEventKind::Meta(MetaMessage::TrackName(label.as_bytes())),
        }];
        let key = u7::new(track.part.key().number());
        let notes = track_notes(strokes, key, track.step, resolution, end_tick)?;
        let events = with_deltas(&notes, end_tick, name)?;
        write_track(&mut out, header, &events, &mut chunk)?;
    }
    Ok(())
}

/// Writes one MIDI track as a chunk of the file.
///
/// `midly` writes a whole file, so the track goes through a file of its own
/// (in `scratch`, which is reused) whose header is left off.
fn write_track(
    out: &mut impl Write,
    header: Header,
    events: &[TrackEvent<'_>],
    scratch: &mut Vec<u8>,
) -> Result<(), ExportError> {
    scratch.clear();
    midly::write_std(&header, [events], &mut *scratch).map_err(ExportError::Midi)?;
    out.write_all(scratch.get(HEADER_BYTES..).unwrap_or_default())
        .map_err(ExportError::Midi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use midly::Smf;
    use proptest::prelude::TestCaseError;
    use std::error::Error;
    use syzygy_engine::{Articulation, Cell, Instrument, Part, Track};

    type TestResult = Result<(), Box<dyn Error>>;

    fn track(
        instrument: impl Into<Part>,
        text: &str,
        step: StepDuration,
    ) -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            part: instrument.into(),
            cell: text.parse()?,
            step,
        })
    }

    fn kick(text: &str, step: StepDuration) -> Result<Pattern, Box<dyn Error>> {
        Ok(Pattern {
            tracks: vec![track(Instrument::Kick, text, step)?],
        })
    }

    fn tempo(bpm: u16) -> Result<Tempo, Box<dyn Error>> {
        Ok(Tempo::new(bpm)?)
    }

    /// [`midi_bytes`] with a stroke limit of the test's choosing.
    fn midi_bytes_limited(
        pattern: &Pattern,
        tempo: Tempo,
        span: Beats,
        max_strokes: usize,
    ) -> Result<Vec<u8>, ExportError> {
        let mut bytes = Vec::new();
        write_midi_limited(&mut bytes, pattern, tempo, span, max_strokes)?;
        Ok(bytes)
    }

    /// The file built in another way: every track as a list of events in one `Smf`,
    /// written in a piece, with the strokes of all tracks found at once.
    fn whole_file_bytes(
        pattern: &Pattern,
        tempo: Tempo,
        span: Beats,
    ) -> Result<Vec<u8>, Box<dyn Error>> {
        let resolution = ticks_per_beat(pattern);
        let end_tick = tick_at(span, resolution).ok_or("ticks")?;
        let timing = Timing::Metrical(u15::try_from(resolution).ok_or("resolution")?);
        let mut smf = Smf::new(Header::new(Format::Parallel, timing));
        let bpm = u32::from(tempo.bpm());
        let micros = (60_000_000 + bpm / 2) / bpm;
        let conductor = vec![
            TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::Tempo(u24::new(micros))),
            },
            TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::TimeSignature(4, 2, 24, 8)),
            },
        ];
        smf.tracks.push(with_deltas(&[], end_tick, conductor)?);
        let strokes = pattern.events(Beats::from_integer(0), span);
        let labels: Vec<_> = pattern
            .tracks
            .iter()
            .map(|track| track.part.label())
            .collect();
        for (index, (track, label)) in pattern.tracks.iter().zip(&labels).enumerate() {
            let name = vec![TrackEvent {
                delta: u28::new(0),
                kind: TrackEventKind::Meta(MetaMessage::TrackName(label.as_bytes())),
            }];
            let of_track = strokes
                .iter()
                .filter(|event| event.track == index)
                .map(|event| {
                    let index = track.first_step_at_or_after(event.time)?;
                    Some(IndexedStroke {
                        index,
                        time: event.time,
                        step: event.step,
                    })
                })
                .collect::<Option<Vec<_>>>()
                .ok_or(ExportError::TooLong)?;
            let notes = track_notes(
                of_track.into_iter(),
                u7::new(track.part.key().number()),
                track.step,
                resolution,
                end_tick,
            )?;
            smf.tracks.push(with_deltas(&notes, end_tick, name)?);
        }
        let mut bytes = Vec::new();
        smf.write_std(&mut bytes)?;
        Ok(bytes)
    }

    #[test]
    fn writing_track_by_track_gives_the_very_same_bytes_as_writing_the_whole_file() -> TestResult {
        let patterns = [
            kick("X.xg", StepDuration::SIXTEENTH)?,
            Pattern {
                tracks: vec![
                    track(Instrument::Kick, "Xxg.", StepDuration::SIXTEENTH)?,
                    track(Instrument::Snare, "..Xg.x..", StepDuration::EIGHTH)?,
                    track(Instrument::HiHat, "xgx", StepDuration::EIGHTH_TRIPLET)?,
                    track(Articulation::RideBell, "Xx.gx", StepDuration::tuplet(5, 4)?)?,
                    track(Instrument::Ride, "x", StepDuration::new(1, 256)?)?,
                ],
            },
            // Strokes that share a rounded tick and a resolution that is not exact.
            kick("X", step(1, 40_000)?)?,
        ];
        for pattern in patterns {
            for (bpm, span) in [(120, Beats::from_integer(4)), (73, Beats::new(7, 3))] {
                let streamed = midi_bytes(&pattern, tempo(bpm)?, span)?;
                let whole = whole_file_bytes(&pattern, tempo(bpm)?, span)?;
                assert_eq!(streamed, whole);
                // And midly reads the same events back from both.
                assert_eq!(Smf::parse(&streamed)?.tracks, Smf::parse(&whole)?.tracks);
            }
        }
        Ok(())
    }

    #[test]
    fn a_writer_that_fails_gives_a_midi_error() -> TestResult {
        // Room for four bytes: the header does not fit.
        let mut full = [0_u8; 4];
        let pattern = kick("X...", StepDuration::SIXTEENTH)?;
        let result = write_midi(&mut full[..], &pattern, tempo(120)?, Beats::from_integer(4));
        assert!(matches!(result, Err(ExportError::Midi(_))));
        Ok(())
    }

    /// One note event of a parsed file: absolute tick, key, velocity (0 for off), channel.
    type Parsed = (u32, u8, u8, u8, bool);

    /// The track of a parsed file at `index`.
    fn track_at<'a>(smf: &'a Smf<'a>, index: usize) -> Result<&'a [TrackEvent<'a>], &'static str> {
        smf.tracks
            .get(index)
            .map(Vec::as_slice)
            .ok_or("no such track")
    }

    fn notes_of(track: &[TrackEvent<'_>]) -> Vec<Parsed> {
        let mut tick = 0;
        let mut notes = Vec::new();
        for event in track {
            tick += event.delta.as_int();
            if let TrackEventKind::Midi {
                channel,
                message: MidiMessage::NoteOn { key, vel },
            } = event.kind
            {
                notes.push((tick, key.as_int(), vel.as_int(), channel.as_int(), true));
            } else if let TrackEventKind::Midi {
                channel,
                message: MidiMessage::NoteOff { key, vel },
            } = event.kind
            {
                notes.push((tick, key.as_int(), vel.as_int(), channel.as_int(), false));
            }
        }
        notes
    }

    fn ons(notes: &[Parsed]) -> Vec<&Parsed> {
        notes.iter().filter(|note| note.4).collect()
    }

    fn step(numer: u64, denom: u64) -> Result<StepDuration, Box<dyn Error>> {
        Ok(StepDuration::new(numer, denom)?)
    }

    fn pattern_of(steps: &[StepDuration]) -> Result<Pattern, Box<dyn Error>> {
        let mut tracks = Vec::new();
        for duration in steps {
            tracks.push(track(Instrument::Kick, "X", *duration)?);
        }
        Ok(Pattern { tracks })
    }

    #[test]
    fn sixteenths_use_96_ticks() -> TestResult {
        assert_eq!(ticks_per_beat(&pattern_of(&[StepDuration::SIXTEENTH])?), 96);
        Ok(())
    }

    #[test]
    fn eighth_triplets_with_sixteenths_use_a_multiple_of_12() -> TestResult {
        let ticks = ticks_per_beat(&pattern_of(&[
            StepDuration::SIXTEENTH,
            StepDuration::EIGHTH_TRIPLET,
        ])?);
        assert_eq!(ticks % 12, 0);
        assert!(ticks >= 96);
        Ok(())
    }

    #[test]
    fn a_five_tuplet_uses_a_multiple_of_5() -> TestResult {
        let ticks = ticks_per_beat(&pattern_of(&[StepDuration::tuplet(5, 4)?])?);
        assert_eq!(ticks % 5, 0);
        assert!(ticks >= 96);
        Ok(())
    }

    #[test]
    fn large_denominators_are_kept_when_they_fit() -> TestResult {
        assert_eq!(ticks_per_beat(&pattern_of(&[step(1, 200)?])?), 200);
        Ok(())
    }

    #[test]
    fn an_impossible_resolution_falls_back() -> TestResult {
        assert_eq!(ticks_per_beat(&pattern_of(&[step(1, 40_000)?])?), 30_240);
        Ok(())
    }

    #[test]
    fn instruments_and_velocities() {
        assert_eq!(midi_velocity(Step::Rest), 0);
        assert_eq!(midi_velocity(Step::Ghost), 30);
        assert_eq!(midi_velocity(Step::Stroke), 80);
        assert_eq!(midi_velocity(Step::Accent), 120);
    }

    #[test]
    fn header_and_conductor_track() -> TestResult {
        let pattern = kick("X...", StepDuration::SIXTEENTH)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(4))?;
        let smf = Smf::parse(&bytes)?;
        assert_eq!(smf.header.format, Format::Parallel);
        assert_eq!(smf.header.timing, Timing::Metrical(u15::new(96)));
        assert_eq!(smf.tracks.len(), 2);

        let conductor = track_at(&smf, 0)?;
        assert!(conductor.iter().any(|event| matches!(
            event.kind,
            TrackEventKind::Meta(MetaMessage::Tempo(micros)) if micros.as_int() == 500_000
        )));
        assert!(conductor.iter().any(|event| matches!(
            event.kind,
            TrackEventKind::Meta(MetaMessage::TimeSignature(4, 2, _, _))
        )));
        assert!(track_at(&smf, 1)?.iter().any(|event| matches!(
            event.kind,
            TrackEventKind::Meta(MetaMessage::TrackName(b"Kick"))
        )));
        Ok(())
    }

    #[test]
    fn a_ride_keeps_its_bow_and_bell_on_distinct_named_midi_tracks() -> TestResult {
        let pattern = Pattern {
            tracks: vec![
                track(Articulation::RideBow, "X.", StepDuration::EIGHTH)?,
                track(Articulation::RideBell, ".x", StepDuration::EIGHTH)?,
                track(Articulation::RideEdge, "..X.", StepDuration::SIXTEENTH)?,
            ],
        };
        let file = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(1))?;
        let parsed = Smf::parse(&file)?;
        for (index, label, tick, key) in [
            (1, "Ride · Bow", 0, 51),
            (2, "Ride · Bell", 48, 53),
            (3, "Ride · Edge", 48, 51),
        ] {
            let track = track_at(&parsed, index)?;
            assert!(
                track.iter().any(|event| matches!(event.kind,
                    TrackEventKind::Meta(MetaMessage::TrackName(bytes)) if bytes == label.as_bytes()
                )),
                "{label}"
            );
            let notes = notes_of(track);
            let played: Vec<_> = ons(&notes).into_iter().map(|n| (n.0, n.1)).collect();
            assert_eq!(played, [(tick, key)]);
        }
        Ok(())
    }

    #[test]
    fn simultaneous_hat_and_pedal_strokes_both_reach_the_midi_kit() -> TestResult {
        use Articulation::{HatBowOpen, HatPedal};

        for (first, second, keys) in [
            (HatBowOpen, HatPedal, [46, 44]),
            (HatPedal, HatBowOpen, [44, 46]),
        ] {
            let pattern = Pattern {
                tracks: vec![
                    track(first, "X...", StepDuration::SIXTEENTH)?,
                    track(second, "X...", StepDuration::SIXTEENTH)?,
                ],
            };
            let file = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(1))?;
            let parsed = Smf::parse(&file)?;
            for (index, key) in (1..).zip(keys) {
                let notes = notes_of(track_at(&parsed, index)?);
                assert_eq!(ons(&notes), [&(0, key, 120, 9, true)]);
            }
        }
        Ok(())
    }

    #[test]
    fn kick_on_every_beat() -> TestResult {
        let pattern = kick("X...", StepDuration::SIXTEENTH)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(4))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        let on = ons(&notes);
        assert_eq!(on.len(), 4);
        for (beat, note) in (0..).zip(&on) {
            assert_eq!(**note, (beat * 96, 36, 120, 9, true));
        }
        Ok(())
    }

    #[test]
    fn velocities_follow_the_steps() -> TestResult {
        let pattern = kick("Xxg.", StepDuration::SIXTEENTH)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(1))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        let velocities: Vec<u8> = ons(&notes).iter().map(|note| note.2).collect();
        assert_eq!(velocities, vec![120, 80, 30]);
        Ok(())
    }

    #[test]
    fn notes_alternate_on_and_off_and_never_overlap() -> TestResult {
        // Dense strokes: every note must end before the next one starts.
        let pattern = kick("XxxxXxgx", StepDuration::new(1, 16)?)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(2))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        assert_eq!(notes.len(), 64);
        for (index, note) in notes.iter().enumerate() {
            assert_eq!(note.4, index % 2 == 0, "on and off must alternate");
        }
        assert!(
            notes
                .iter()
                .zip(notes.iter().skip(1))
                .all(|(a, b)| a.0 <= b.0)
        );
        Ok(())
    }

    #[test]
    fn swing_uses_the_denominator_of_the_short_note_too() -> TestResult {
        use syzygy_engine::{Swing, SwingAmount};
        // Sixteenths at 90 over 120 take a third of a master beat.
        // Swing makes them 2/5 and 4/15. The first alone would suggest 100 ticks.
        let step = StepDuration::SIXTEENTH
            .swung(Swing::Sixteenth(SwingAmount::DEFAULT))
            .at_tempo(tempo(90)?, tempo(120)?)
            .ok_or("step")?;
        let pattern = kick("X", step)?;
        assert_eq!(ticks_per_beat(&pattern), 105);
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::new(4, 3))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        assert_eq!(
            ons(&notes).iter().map(|note| note.0).collect::<Vec<_>>(),
            [0, 42, 70, 112]
        );
        Ok(())
    }

    #[test]
    fn swing_uses_exact_ticks_for_the_long_and_short_steps() -> TestResult {
        use syzygy_engine::{Swing, SwingAmount};
        for (swing, ticks, starts) in [
            (Swing::Sixteenth(SwingAmount::DEFAULT), 100, [0, 30, 50, 80]),
            (Swing::Eighth(SwingAmount::TRIPLET), 96, [0, 32, 64, 80]),
            (
                Swing::Eighth(SwingAmount::new(67).ok_or("amount")?),
                200,
                [0, 67, 134, 167],
            ),
        ] {
            let pattern = kick("X", StepDuration::SIXTEENTH.swung(swing))?;
            assert_eq!(ticks_per_beat(&pattern), ticks);
            let bytes = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(1))?;
            let smf = Smf::parse(&bytes)?;
            let notes = notes_of(track_at(&smf, 1)?);
            assert_eq!(
                ons(&notes).iter().map(|note| note.0).collect::<Vec<_>>(),
                starts
            );
        }
        Ok(())
    }

    #[test]
    fn five_over_four_lands_on_exact_ticks() -> TestResult {
        let pattern = Pattern {
            tracks: vec![
                track(Instrument::Kick, "X", StepDuration::QUARTER)?,
                track(Instrument::Ride, "X", StepDuration::tuplet(5, 4)?)?,
            ],
        };
        let resolution = u32::from(ticks_per_beat(&pattern));
        assert_eq!(resolution % 5, 0);
        let bytes = midi_bytes(&pattern, tempo(100)?, Beats::from_integer(4))?;
        let smf = Smf::parse(&bytes)?;
        assert_eq!(smf.tracks.len(), 3);

        let kicks = notes_of(track_at(&smf, 1)?);
        let rides = notes_of(track_at(&smf, 2)?);
        assert_eq!(ons(&kicks).len(), 4);
        assert_eq!(ons(&rides).len(), 5);
        assert!(ons(&kicks).iter().all(|note| note.0 % resolution == 0));
        let ride_step = resolution * 4 / 5;
        for (index, note) in (0..).zip(ons(&rides)) {
            assert_eq!(note.0, index * ride_step);
            assert_eq!(note.1, 51);
        }
        Ok(())
    }

    #[test]
    fn rounded_strokes_never_collide() -> TestResult {
        // 1/40000 beat steps force the 30240 fallback, so ticks are rounded and shared.
        let pattern = kick("X", step(1, 40_000)?)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::new(1, 100))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        for (index, note) in notes.iter().enumerate() {
            assert_eq!(note.4, index % 2 == 0);
        }
        Ok(())
    }

    #[test]
    fn track_ends_at_the_span() -> TestResult {
        let pattern = kick("X...", StepDuration::SIXTEENTH)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(4))?;
        let smf = Smf::parse(&bytes)?;
        for track in &smf.tracks {
            let length: u32 = track.iter().map(|event| event.delta.as_int()).sum();
            assert_eq!(length, 4 * 96);
            assert!(matches!(
                track.last().map(|event| event.kind),
                Some(TrackEventKind::Meta(MetaMessage::EndOfTrack))
            ));
        }
        Ok(())
    }

    /// Every event's absolute tick, ending with the End-of-Track.
    fn length_of(track: &[TrackEvent<'_>]) -> u32 {
        track.iter().map(|event| event.delta.as_int()).sum()
    }

    /// Checks that every track of the file ends at `end`, and that every note
    /// starts before it and ends later than it started.
    fn ends_with_the_span(smf: &Smf<'_>, end: u32) -> TestResult {
        for track in &smf.tracks {
            assert_eq!(length_of(track), end);
        }
        for index in 1..smf.tracks.len() {
            let notes = notes_of(track_at(smf, index)?);
            assert_eq!(notes.len() % 2, 0);
            for pair in notes.chunks(2) {
                let [on, off] = <&[Parsed; 2]>::try_from(pair)?;
                assert!(on.4 && !off.4 && on.1 == off.1, "{on:?} {off:?}");
                assert!(on.0 < end && on.0 < off.0 && off.0 <= end, "{on:?} {off:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_note_that_would_cross_the_end_ends_with_the_span() -> TestResult {
        // Sixteenths at 120 bpm under a master tempo of 100: the last stroke
        // that starts within 64 beats would end after them.
        let step = StepDuration::SIXTEENTH
            .at_tempo(tempo(120)?, tempo(100)?)
            .ok_or("overflow")?;
        let pattern = kick("Xxxxxxxxxxx", step)?;
        let bytes = midi_bytes(&pattern, tempo(100)?, Beats::from_integer(64))?;
        let smf = Smf::parse(&bytes)?;
        let end = 64 * 96;
        ends_with_the_span(&smf, end)?;
        // Every stroke is where it was: each 5/24 of a beat, or 20 ticks.
        let notes = notes_of(track_at(&smf, 1)?);
        let ticks: Vec<u32> = ons(&notes).iter().map(|note| note.0).collect();
        assert_eq!(ticks, (0..308).map(|index| index * 20).collect::<Vec<_>>());
        assert_eq!(notes.last().map(|note| note.0), Some(end));
        Ok(())
    }

    #[test]
    fn a_stroke_that_rounds_to_the_end_is_moved_before_it() -> TestResult {
        // 400 strokes in a hundredth of a beat, at 30240 ticks a beat: the
        // span ends at tick 302, and the last stroke rounds up to it.
        let pattern = kick("X", step(1, 40_000)?)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::new(1, 100))?;
        let smf = Smf::parse(&bytes)?;
        ends_with_the_span(&smf, 302)?;
        let notes = notes_of(track_at(&smf, 1)?);
        assert_eq!(ons(&notes).last().map(|note| note.0), Some(301));
        Ok(())
    }

    /// The ticks of the note-ons and note-offs of a cell over two beats, at 96 ticks a beat.
    fn ons_and_offs(cell: &str, step: StepDuration) -> Result<Vec<(u32, bool)>, Box<dyn Error>> {
        let track = track(Instrument::Kick, cell, step)?;
        let span = Beats::from_integer(2);
        let strokes = track.indexed_strokes(Beats::from_integer(0), span);
        let notes = track_notes(strokes, u7::new(36), step, 96, 192)?;
        let on_or_off = notes
            .iter()
            .map(|note| (note.tick, note.velocity.is_some()));
        Ok(on_or_off.collect())
    }

    #[test]
    fn a_note_lasts_an_eighth_of_a_beat_or_until_the_next_one() -> TestResult {
        let quarters = ons_and_offs("X", StepDuration::QUARTER)?;
        assert_eq!(quarters, [(0, true), (12, false), (96, true), (108, false)]);
        // A tenth of a beat is 9.6 ticks: a note is 10 long, or 9 where the next one
        // is that near.
        let tenths = ons_and_offs("X", StepDuration::tuplet(10, 1)?)?;
        let start = [
            (0, true),
            (10, false),
            (10, true),
            (19, false),
            (19, true),
            (29, false),
        ];
        assert!(tenths.starts_with(&start), "{tenths:?}");
        Ok(())
    }

    #[test]
    fn empty_pattern_is_an_error() -> TestResult {
        let result = midi_bytes(&Pattern::default(), tempo(120)?, Beats::from_integer(4));
        assert!(matches!(result, Err(ExportError::EmptyPattern)));
        Ok(())
    }

    /// Eighth notes over 4 beats are 8 strokes.
    #[test]
    fn the_stroke_cap_is_checked_before_building_notes() -> TestResult {
        let pattern = kick("X", StepDuration::EIGHTH)?;
        let span = Beats::from_integer(4);
        // Exactly 8 strokes: the limit itself is allowed, one fewer is not.
        assert!(midi_bytes_limited(&pattern, tempo(120)?, span, 8).is_ok());
        assert!(matches!(
            midi_bytes_limited(&pattern, tempo(120)?, span, 7),
            Err(ExportError::TooLong)
        ));
        Ok(())
    }

    #[test]
    fn rests_do_not_count_towards_the_cap() -> TestResult {
        // 8 steps, 2 of them strokes.
        let pattern = kick("X...", StepDuration::EIGHTH)?;
        let span = Beats::from_integer(4);
        assert!(midi_bytes_limited(&pattern, tempo(120)?, span, 8).is_ok());
        assert!(midi_bytes_limited(&pattern, tempo(120)?, span, 2).is_ok());
        assert!(matches!(
            midi_bytes_limited(&pattern, tempo(120)?, span, 1),
            Err(ExportError::TooLong)
        ));
        Ok(())
    }

    #[test]
    fn the_cap_counts_every_track() -> TestResult {
        let one = Pattern {
            tracks: vec![track(Instrument::Kick, "X", StepDuration::QUARTER)?],
        };
        let two = Pattern {
            tracks: vec![
                track(Instrument::Kick, "X", StepDuration::QUARTER)?,
                track(Instrument::Snare, "X", StepDuration::QUARTER)?,
            ],
        };
        let span = Beats::from_integer(4);
        assert!(midi_bytes_limited(&one, tempo(120)?, span, 4).is_ok());
        assert!(midi_bytes_limited(&two, tempo(120)?, span, 4).is_err());
        assert!(midi_bytes_limited(&two, tempo(120)?, span, 8).is_ok());
        Ok(())
    }

    /// The worst pattern the app allows is refused with the real cap, without
    /// building millions of events first.
    #[test]
    fn the_worst_allowed_pattern_is_refused() -> TestResult {
        let master = tempo(20)?;
        let fast = StepDuration::tuplet(32, 1)?
            .at_tempo(tempo(400)?, master)
            .ok_or("overflow")?;
        let sixteen = [fast; 16];
        let pattern = pattern_of(&sixteen)?;
        let result = midi_bytes(&pattern, master, Beats::from_integer(512));
        assert!(matches!(result, Err(ExportError::TooLong)));
        Ok(())
    }

    #[test]
    fn a_step_time_that_overflows_ends_the_count() -> TestResult {
        // The third step start (2 x 2^63) overflows: counting must stop there, not loop.
        let pattern = kick("X", step(1 << 63, 1)?)?;
        assert!(!has_more_strokes_than(
            &pattern,
            Beats::from_integer(u64::MAX),
            10
        ));
        Ok(())
    }

    #[test]
    fn a_positive_span_shorter_than_half_a_tick_still_releases_the_key() -> TestResult {
        let pattern = kick("X", StepDuration::QUARTER)?;
        let bytes = midi_bytes(&pattern, tempo(120)?, Beats::new(1, 1000))?;
        let file = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&file, 1)?);
        assert_eq!(notes, [(0, 36, 120, 9, true), (1, 36, 0, 9, false)]);
        ends_with_the_span(&file, 1)?;
        let empty = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(0))?;
        let file = Smf::parse(&empty)?;
        assert_eq!(notes_of(track_at(&file, 1)?), []);
        ends_with_the_span(&file, 0)
    }

    #[test]
    fn a_huge_span_is_too_long() -> TestResult {
        for text in ["X", "."] {
            let pattern = kick(text, StepDuration::QUARTER)?;
            let result = midi_bytes(&pattern, tempo(120)?, Beats::from_integer(u64::MAX));
            assert!(matches!(result, Err(ExportError::TooLong)));
        }
        Ok(())
    }

    type TrackSpec = (Instrument, Vec<Step>, u64, u64, Option<u16>);

    /// A random track the way the app can make one: a cell of up to 32 steps,
    /// a tuplet of 1 to 32 over 1 to 32, and optionally an own tempo against the master.
    fn any_track() -> impl proptest::strategy::Strategy<Value = TrackSpec> {
        use proptest::prelude::*;
        (
            prop::sample::select(&Instrument::ALL),
            prop::collection::vec(prop::sample::select(&Step::ALL), 1..=32),
            1..=32_u64,
            1..=32_u64,
            proptest::option::of(20..=400_u16),
        )
    }

    /// The pattern of `specs` the way the app would build it under `master`.
    fn random_pattern(specs: Vec<TrackSpec>, master: Tempo) -> Result<Pattern, TestCaseError> {
        let mut tracks = Vec::new();
        for (instrument, steps, strokes, beats, own) in specs {
            let plain = StepDuration::tuplet(strokes, beats)?;
            let step = match own {
                Some(bpm) => plain
                    .at_tempo(Tempo::new(bpm)?, master)
                    .ok_or(TestCaseError::fail("overflow"))?,
                None => plain,
            };
            tracks.push(Track {
                part: instrument.into(),
                cell: Cell::new(steps)?,
                step,
            });
        }
        Ok(Pattern { tracks })
    }

    proptest::proptest! {
        /// Exporting gives a file that reads back with every stroke of the pattern.
        #[test]
        fn random_patterns_export_to_files_that_parse_back(
            specs in proptest::collection::vec(any_track(), 1..=16),
            master in 20..=400_u16,
            span_beats in 1..=16_u64,
        ) {
            let master_tempo = Tempo::new(master)?;
            let pattern = random_pattern(specs, master_tempo)?;
            let span = Beats::from_integer(span_beats);
            let bytes = midi_bytes(&pattern, master_tempo, span)?;
            let smf = midly::Smf::parse(&bytes)?;
            let ticks = u64::from(ticks_per_beat(&pattern));
            // The tempo track plus one per pattern track.
            proptest::prop_assert_eq!(smf.tracks.len(), pattern.tracks.len() + 1);
            for (track, midi_track) in pattern.tracks.iter().zip(smf.tracks.iter().skip(1)) {
                let notes = notes_of(midi_track);
                // Every note that starts also ends.
                proptest::prop_assert_eq!(ons(&notes).len() * 2, notes.len());
                // Every stroke is a note, at the tick that is nearest to it.
                let nearest = track.strokes(Beats::from_integer(0), span).map(|(time, step)| {
                    let (over, under) = (time.numer() * ticks * 2 + time.denom(), time.denom() * 2);
                    let tick = (over / under).min(span_beats * ticks - 1);
                    (tick, midi_velocity(step))
                });
                let mut nearest: Vec<_> = nearest.collect();
                nearest.dedup_by_key(|(tick, _)| *tick);
                let played = ons(&notes);
                let played: Vec<_> = played.iter().map(|on| (u64::from(on.0), on.2)).collect();
                proptest::prop_assert_eq!(played, nearest);
            }
        }
    }

    #[test]
    fn grouped_swing_needs_both_halves_of_the_beat_for_midi_resolution() -> TestResult {
        use syzygy_engine::{Swing, SwingAmount};
        let master = tempo(120)?;
        let grid = StepDuration::SIXTEENTH
            .swung(Swing::Eighth(SwingAmount::DEFAULT))
            .at_tempo(tempo(216)?, master)
            .ok_or("grid")?;
        // At 216 over 120 the durations are 1/6, 1/6, 1/9, 1/9 of
        // a master beat. The first multiple of both 6 and 9 above 96 is 108.
        let bytes = midi_bytes(&kick("XXXX", grid)?, master, Beats::new(5, 9))?;
        let smf = Smf::parse(&bytes)?;
        assert_eq!(smf.header.timing, Timing::Metrical(u15::new(108)));
        let notes = notes_of(track_at(&smf, 1)?);
        let starts: Vec<_> = ons(&notes).into_iter().map(|note| note.0).collect();
        assert_eq!(starts, [0, 18, 36, 48]);
        Ok(())
    }

    #[test]
    fn swing_note_off_uses_the_absolute_step_across_rests_and_odd_cells() -> TestResult {
        use syzygy_engine::{Swing, SwingAmount};
        let step = StepDuration::SIXTEENTH
            .swung(Swing::Sixteenth(SwingAmount::DEFAULT))
            .at_tempo(tempo(240)?, tempo(60)?)
            .ok_or("step")?;
        let mut actual = vec![];
        // At 120 ticks per beat the two parts take 9 and 6 ticks.
        // On X.. the second repeat starts on a short step at tick 24.
        for (cell, steps) in [(".X..", 4), ("X...", 4), ("X..", 6)] {
            let pattern = kick(cell, step)?;
            let bytes = midi_bytes(&pattern, tempo(60)?, Beats::new(steps, 16))?;
            let smf = Smf::parse(&bytes)?;
            let notes = notes_of(track_at(&smf, 1)?);
            actual.push(notes.iter().map(|n| n.0).collect::<Vec<_>>());
        }
        assert_eq!(actual, [vec![9, 15], vec![0, 9], vec![0, 9, 24, 30]]);
        // Eighth swing on sixteenths produces 9, 9, 6, 6 ticks. A two-step
        // phase would let the second stroke ring until tick 33.
        let grouped = StepDuration::SIXTEENTH
            .swung(Swing::Eighth(SwingAmount::DEFAULT))
            .at_tempo(tempo(240)?, tempo(60)?)
            .ok_or("grouped")?;
        let bytes = midi_bytes(&kick("X..", grouped)?, tempo(60)?, Beats::new(3, 8))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        assert_eq!(
            notes.iter().map(|n| n.0).collect::<Vec<_>>(),
            [0, 9, 24, 30]
        );
        // A shared tick releases the first note before starting the next.
        let bytes = midi_bytes(&kick(".XX.", grouped)?, tempo(60)?, Beats::new(1, 4))?;
        let smf = Smf::parse(&bytes)?;
        let notes = notes_of(track_at(&smf, 1)?);
        let events: Vec<_> = notes.iter().map(|note| (note.0, note.4)).collect();
        assert_eq!(events, [(9, true), (18, false), (18, true), (24, false)]);
        Ok(())
    }
}
