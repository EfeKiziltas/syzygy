use std::io::{Cursor, Seek, Write};
use std::time::Duration;

use hound::{SampleFormat, WavSpec, WavWriter};
use num_traits::ToPrimitive;
use syzygy_audio::{Arrangement, MAX_SOUND_SECONDS, Mixer, StripSettings};
use syzygy_engine::{Beats, Tempo, frame_at};

use crate::error::ExportError;

/// The least number of seconds rendered after the span, so the last hits can decay.
pub const TAIL_SECONDS: u32 = 1;

/// The most seconds rendered after the span: the longest sound the app loads
/// ([`MAX_SOUND_SECONDS`]).
pub const MAX_TAIL_SECONDS: u32 = MAX_SOUND_SECONDS;

/// The longest WAV file that will be rendered, in seconds (30 minutes).
pub const MAX_WAV_SECONDS: u64 = 1800;

/// Frames rendered at a time, so no giant buffer is needed.
const CHUNK_FRAMES: usize = 4096;

/// Converts a sample in `-1.0..=1.0` to 16-bit PCM, clamping anything outside.
fn to_pcm(sample: f32) -> i16 {
    let scaled = sample.clamp(-1.0, 1.0) * f32::from(i16::MAX);
    // The value is within range after clamping; only NaN fails, and becomes silence.
    scaled.round().to_i16().unwrap_or(0)
}

/// Renders `frames` frames in fixed-size chunks and appends them to the WAV writer.
fn render_into<W: Write + Seek>(
    mixer: &mut Mixer,
    writer: &mut WavWriter<W>,
    frames: u64,
    written: &mut impl FnMut(u64),
) -> Result<(), ExportError> {
    let mut buffer = [0.0_f32; CHUNK_FRAMES];
    let mut remaining = frames;
    while remaining > 0 {
        let wanted = usize::try_from(remaining).map_or(CHUNK_FRAMES, |n| n.min(CHUNK_FRAMES));
        // `wanted` is at most the buffer length, so the slice is never the empty fallback.
        let chunk = buffer.get_mut(..wanted).unwrap_or_default();
        mixer.render(chunk);
        for sample in chunk.iter() {
            writer.write_sample(to_pcm(*sample))?;
        }
        let count = u64::try_from(wanted).unwrap_or(u64::MAX);
        remaining = remaining.saturating_sub(count);
        written(count);
    }
    Ok(())
}

/// How many frames are rendered after the span: the longest sound of the
/// arrangement, kept between [`TAIL_SECONDS`] and [`MAX_TAIL_SECONDS`].
fn tail_frames(arrangement: &Arrangement, sample_rate: u32) -> u64 {
    let rate = u64::from(sample_rate);
    let longest = arrangement
        .sounds()
        .map(|sounds| u64::try_from(sounds.frames()).unwrap_or(u64::MAX))
        .max()
        .unwrap_or(0);
    longest.clamp(
        rate * u64::from(TAIL_SECONDS),
        rate * u64::from(MAX_TAIL_SECONDS),
    )
}

/// How long a WAV file goes on after its beats, for the last hits to ring out.
#[must_use]
pub fn ring_out(arrangement: &Arrangement, sample_rate: u32) -> Duration {
    let nanoseconds = tail_frames(arrangement, sample_rate).saturating_mul(1_000_000_000);
    let nanoseconds = nanoseconds.checked_div(u64::from(sample_rate));
    Duration::from_nanos(nanoseconds.unwrap_or(0))
}

/// Renders the first `span` beats of an arrangement to a mono, 16-bit WAV file
/// in memory.
///
/// This is [`write_wav`] into a buffer; use that to write a file, which needs
/// no memory for the whole of it.
///
/// # Errors
///
/// The same as [`write_wav`].
pub fn wav_bytes(
    arrangement: &Arrangement,
    tempo: Tempo,
    span: Beats,
    sample_rate: u32,
    master: StripSettings,
) -> Result<Vec<u8>, ExportError> {
    let mut bytes = Cursor::new(Vec::new());
    write_wav(&mut bytes, arrangement, tempo, span, sample_rate, master)?;
    Ok(bytes.into_inner())
}

/// Renders the first `span` beats of an arrangement to `out` as a mono, 16-bit WAV file.
///
/// The audio is rendered and written a few thousand frames at a time, so the
/// memory needed does not grow with the length of the file. `out` is flushed
/// by the caller (a buffered writer is a good choice), which is also where a
/// failure to write the last bytes shows up.
///
/// The audio comes from the same [`Mixer`] that plays the pattern live,
/// with the sounds the arrangement holds for each track. Those sounds must
/// already be at `sample_rate`. For tracks with their own tempo, use an
/// arrangement converted for `tempo` as in [`Arrangement::with_own_tempo_tracks`].
/// Strokes before `span` play even if they round
/// to the first frame of the tail. Strokes at or after `span` stay out.
/// The tail lets the last hits ring out for as long as the longest sound of the
/// arrangement, but at least [`TAIL_SECONDS`] and at most [`MAX_TAIL_SECONDS`]. The volume and equalizer of each
/// track come from the arrangement; the `master` strip then shapes the whole
/// mix, tail included, as in live playback. All of them take effect from the
/// first sample, with no fade-in, and [`StripSettings::NEUTRAL`] leaves the
/// audio exactly as it was. The last step is the limiter, as in
/// live playback: a mix that passes full scale is bent to fit rather than
/// clipped, and a quieter one is left alone. The file therefore has
/// `frame_at(span, tempo, sample_rate) + tail_frames(arrangement, sample_rate)` samples.
///
/// # Errors
///
/// Returns [`ExportError::EmptyPattern`] when the arrangement has no tracks,
/// [`ExportError::InvalidSampleRate`] when `sample_rate` is zero,
/// [`ExportError::TooLong`] when the audio would overflow or exceed
/// [`MAX_WAV_SECONDS`], or the WAV size or byte rate would overflow, and
/// [`ExportError::Wav`] if the file cannot be written.
pub fn write_wav<W: Write + Seek>(
    out: W,
    arrangement: &Arrangement,
    tempo: Tempo,
    span: Beats,
    sample_rate: u32,
    master: StripSettings,
) -> Result<(), ExportError> {
    write_wav_with_progress(out, arrangement, tempo, span, sample_rate, master, |_| {})
}

/// Like [`write_wav`], reporting changes in the whole percentage of frames
/// written, including the tail. A final chunk can still fail to flush or
/// replace the destination, so only report 1 through 99.
///
/// # Errors
///
/// The same as [`write_wav`].
pub fn write_wav_with_progress<W: Write + Seek>(
    out: W,
    arrangement: &Arrangement,
    tempo: Tempo,
    span: Beats,
    sample_rate: u32,
    master: StripSettings,
    mut progress: impl FnMut(u8),
) -> Result<(), ExportError> {
    // Mono PCM16 needs two bytes per frame. Both byte rate and RIFF size
    // (36 bytes of header plus all samples) must fit the file's 32-bit fields.
    const MAX_FRAMES: u32 = (u32::MAX - 36) / 2;
    if arrangement.pattern().tracks.is_empty() {
        return Err(ExportError::EmptyPattern);
    }
    if sample_rate == 0 {
        return Err(ExportError::InvalidSampleRate);
    }
    let span_frames = frame_at(span, tempo, sample_rate).ok_or(ExportError::TooLong)?;
    let tail_frames = tail_frames(arrangement, sample_rate);
    // The tail includes at least a second, so fitting the samples in
    // the file also guarantees the byte rate fits.
    if span_frames > u64::from(sample_rate) * MAX_WAV_SECONDS
        || span_frames + tail_frames > u64::from(MAX_FRAMES)
    {
        return Err(ExportError::TooLong);
    }

    let mut mixer = Mixer::new(sample_rate, tempo);
    let _ = mixer.sequencer_mut().set_arrangement(arrangement.clone());
    mixer.sequencer_mut().play();
    mixer.snap_master(master);

    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut writer = WavWriter::new(out, spec)?;
    let total = span_frames + tail_frames;
    let mut done = 0;
    let mut last = 0;
    let mut written = |count: u64| {
        done += count;
        // The size limit bounds the product and the tail is at least one frame.
        let percent = u8::try_from(done * 100 / total).unwrap_or(100);
        if percent > last && percent < 100 {
            last = percent;
            progress(percent);
        }
    };
    render_into(&mut mixer, &mut writer, span_frames, &mut written)?;
    mixer.sequencer_mut().finish_export(span);
    render_into(&mut mixer, &mut writer, tail_frames, &mut written)?;
    writer.finalize()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::WavReader;
    use std::error::Error;
    use std::sync::Arc;
    use syzygy_audio::{Design, Drum, EqSettings, Sequencer, Sound, SoundSet, limit};
    use syzygy_engine::{Instrument, Pattern, StepDuration, Track};

    type TestResult = Result<(), Box<dyn Error>>;

    const RATE: u32 = 44_100;

    /// One kick track that sounds like a kick.
    fn kick(text: &str) -> Result<Arrangement, Box<dyn Error>> {
        with_sound(
            text,
            Design::Drum(Drum {
                pitch_hz: 50.0,
                seconds: 0.6,
                click: 0.3,
                level: 1.0,
                ..Drum::default()
            })
            .sounds(RATE),
        )
    }

    /// One kick track that plays `sound`.
    fn with_sound(text: &str, sound: impl Into<SoundSet>) -> Result<Arrangement, Box<dyn Error>> {
        let pattern = Pattern {
            tracks: vec![Track {
                part: Instrument::Kick.into(),
                cell: text.parse()?,
                step: StepDuration::QUARTER,
            }],
        };
        Ok(Arrangement::new(pattern, vec![sound])?)
    }

    /// Four beats at 120 bpm with a neutral master: what most tests render.
    fn four_beats(arrangement: &Arrangement) -> Result<Vec<u8>, Box<dyn Error>> {
        let tempo = Tempo::new(120)?;
        let span = Beats::from_integer(4);
        let bytes = wav_bytes(arrangement, tempo, span, RATE, StripSettings::NEUTRAL)?;
        Ok(bytes)
    }

    fn read(bytes: Vec<u8>) -> Result<(WavSpec, Vec<i16>), Box<dyn Error>> {
        let mut reader = WavReader::new(Cursor::new(bytes))?;
        let samples = reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
        Ok((reader.spec(), samples))
    }

    #[test]
    fn conversion_clamps_and_scales() {
        assert_eq!(to_pcm(0.0), 0);
        assert_eq!(to_pcm(1.0), i16::MAX);
        assert_eq!(to_pcm(-1.0), -i16::MAX);
        assert_eq!(to_pcm(5.0), i16::MAX);
        assert_eq!(to_pcm(-5.0), -i16::MAX);
        assert_eq!(to_pcm(f32::NAN), 0);
    }

    #[test]
    fn spec_and_length() -> TestResult {
        let tempo = Tempo::new(120)?;
        let span = Beats::from_integer(4);
        let bytes = wav_bytes(&kick("X...")?, tempo, span, RATE, StripSettings::NEUTRAL)?;
        let (spec, samples) = read(bytes)?;
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.bits_per_sample, 16);
        assert_eq!(spec.sample_rate, RATE);
        assert_eq!(spec.sample_format, SampleFormat::Int);
        let expected = frame_at(span, tempo, RATE).ok_or("frame overflow")? + u64::from(RATE);
        assert_eq!(u64::try_from(samples.len())?, expected);
        Ok(())
    }

    /// A sound longer than the shortest tail, one second, is not cut off at it.
    #[test]
    fn the_tail_is_as_long_as_the_longest_sound() -> TestResult {
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let span_frames = frame_at(span, tempo, RATE).ok_or("frame overflow")?;
        let rate = usize::try_from(RATE)?;
        // A three second sound: the file is three seconds longer than the span.
        let sound: Sound = Arc::from(vec![0.5; 3 * rate]);
        let (_, samples) = read(four_beats(&with_sound("X...", sound)?)?)?;
        assert_eq!(
            u64::try_from(samples.len())?,
            span_frames + 3 * u64::from(RATE)
        );
        // The last stroke is on beat 0 only, so the whole sound sounds.
        assert_eq!(
            samples.iter().filter(|sample| **sample != 0).count(),
            3 * rate
        );

        // A longer sound than any the app loads is cut at the cap.
        let long: Sound = Arc::from(vec![0.5; 20 * rate]);
        let (_, samples) = read(four_beats(&with_sound("X...", long)?)?)?;
        let cap = u64::from(MAX_TAIL_SECONDS) * u64::from(RATE);
        assert_eq!(u64::try_from(samples.len())?, span_frames + cap);
        Ok(())
    }

    #[test]
    fn swing_stays_in_phase_across_rests_and_ends_before_the_next_cycle() -> TestResult {
        use syzygy_engine::{Swing, SwingAmount};
        let pattern = Pattern {
            tracks: vec![Track {
                part: Instrument::Kick.into(),
                cell: "X..".parse()?,
                step: StepDuration::SIXTEENTH.swung(Swing::Sixteenth(SwingAmount::DEFAULT)),
            }],
        };
        let impulse: Sound = Arc::from([0.5]);
        let arrangement = Arrangement::new(pattern, vec![impulse])?;
        let tempo = Tempo::new(120)?;
        let span = arrangement.pattern().cycle().ok_or("missing cycle")?;
        assert_eq!(span, Beats::new(3, 2));
        let bytes = wav_bytes(&arrangement, tempo, span, 48_000, StripSettings::NEUTRAL)?;
        let (_, samples) = read(bytes)?;
        // 1.5 beats at 120 bpm, followed by one second for the tail.
        assert_eq!(samples.len(), 84_000);
        let frames: Vec<_> = samples
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (*s != 0).then_some(i))
            .collect();
        assert_eq!(frames, [0, 19_200]);
        let mut player = Mixer::new(48_000, tempo);
        let _ = player.sequencer_mut().set_arrangement(arrangement);
        player.sequencer_mut().play();
        let mut live = vec![0.0; 36_001];
        for chunk in live.chunks_mut(256) {
            player.render(chunk);
        }
        let frames: Vec<_> = live
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (*s != 0.0).then_some(i))
            .collect();
        assert_eq!(frames, [0, 19_200, 36_000]);
        Ok(())
    }

    #[test]
    fn wav_and_midi_keep_the_last_ride_that_rounds_to_the_first_tail_frame() -> TestResult {
        use midly::{MidiMessage, Smf, TrackEventKind};

        let (master, own) = (Tempo::new(397)?, Tempo::new(396)?);
        let ride = Track {
            part: Instrument::Ride.into(),
            cell: (".".repeat(29) + "X").parse()?,
            step: StepDuration::tuplet(31, 1)?
                .at_tempo(own, master)
                .ok_or("step")?,
        };
        let kick = Track {
            part: Instrument::Kick.into(),
            cell: ".".parse()?,
            step: StepDuration::QUARTER,
        };
        let hit: Sound = Arc::from(vec![0.25, -0.5]);
        let mix = Arrangement::from_tracks([(ride, hit.clone()), (kick, hit)])?
            .with_own_tempo_tracks(master, vec![Some(own), None]);
        let span = crate::export_span(mix.pattern());
        assert_eq!(span, Beats::from_integer(64));

        let bytes = crate::midi_bytes(mix.pattern(), master, span)?;
        let midi = Smf::parse(&bytes)?;
        let notes = midi.tracks.iter().flatten().filter(|event| {
            matches!(
                event.kind, TrackEventKind::Midi {
                    message: MidiMessage::NoteOn { key, vel }, ..
                } if key.as_int() == 51 && vel.as_int() > 0
            )
        });
        assert_eq!(notes.count(), 66);

        // Hit 66 is step 29 + 65 × 30, at beat 785663/12276.
        // At 48 kHz it falls at frame 464281.525, the end at 464282.116.
        let mut player = Mixer::new(48_000, master);
        let _ = player.sequencer_mut().set_arrangement(mix.clone());
        player.sequencer_mut().play();
        let mut live = vec![0.0; 464_284];
        for chunk in live.chunks_mut(256) {
            player.render(chunk);
        }
        assert_eq!(live.iter().filter(|&&s| s > 0.0).count(), 66);
        assert_eq!(live.get(464_282..), Some([0.25, -0.5].as_slice()));

        let (_, wav) = read(wav_bytes(
            &mix,
            master,
            span,
            48_000,
            StripSettings::NEUTRAL,
        )?)?;
        assert_eq!(wav.len(), 464_282 + 48_000);
        assert_eq!(wav.iter().filter(|&&s| s > 0).count(), 66);
        assert!(
            wav.iter()
                .zip(live)
                .all(|(&sample, heard)| sample == to_pcm(heard))
        );
        Ok(())
    }

    #[test]
    fn only_a_pedal_before_the_end_closes_the_ringing_hat() -> TestResult {
        use syzygy_engine::Articulation::{HatBowOpen, HatPedal};

        let open = Track {
            part: HatBowOpen.into(),
            cell: "X.".parse()?,
            step: StepDuration::QUARTER,
        };
        let pedal = Track {
            part: HatPedal.into(),
            cell: ".X".parse()?,
            step: StepDuration::QUARTER,
        };
        let master = Tempo::new(120)?;
        let mix = Arrangement::from_tracks([
            (open, Arc::from(vec![0.25_f32; 600])),
            (pedal, Arc::from(vec![0.125_f32])),
        ])?
        .with_own_tempo_tracks(master, vec![None, Some(Tempo::new(240)?)]);
        // Two beats at the pedal's tempo take one master beat. At 1 kHz
        // the pedal falls on frame 500 and the fade lasts three frames.
        // All three spans round to 500 frames.
        for (end, first, after) in [
            (4_999, 8_192, 8_192),
            (5_000, 8_192, 8_192),
            (5_001, 12_288, 0),
        ] {
            let span = Beats::new(end, 5_000);
            let bytes = wav_bytes(&mix, master, span, 1_000, StripSettings::NEUTRAL)?;
            let (_, wav) = read(bytes)?;
            assert_eq!(wav.len(), 1_500);
            assert_eq!(wav.get(500), Some(&first), "{span}");
            assert_eq!(wav.get(503), Some(&after), "{span}");
        }
        Ok(())
    }

    #[test]
    fn several_steps_rounding_to_one_frame_still_obey_the_end() -> TestResult {
        use syzygy_engine::Articulation::{HatBowOpen, HatPedal};

        let open = Track {
            part: HatBowOpen.into(),
            cell: "X".parse()?,
            step: StepDuration::new(1, 32)?,
        };
        let pedal = Track {
            part: HatPedal.into(),
            cell: "...X".parse()?,
            step: open.step,
        };
        let mix = Arrangement::from_tracks([
            (open, Arc::from(vec![0.125_f32])),
            (pedal, Arc::from(vec![0.25_f32])),
        ])?;
        let master = Tempo::new(120)?;
        // At 1 Hz everything lands on frame zero. The fourth step
        // closes the hats and takes the place of all three open strokes.
        for (steps, expected) in [(0, 0), (3, 12_288), (4, 8_192)] {
            let span = Beats::new(steps, 32);
            let bytes = wav_bytes(&mix, master, span, 1, StripSettings::NEUTRAL)?;
            let (_, wav) = read(bytes)?;
            assert_eq!(wav, [expected], "{span}");
        }
        Ok(())
    }

    #[test]
    fn the_kick_sounds_at_the_start() -> TestResult {
        let bytes = four_beats(&kick("X...")?)?;
        let (_, samples) = read(bytes)?;
        let start = samples.get(..2_000).ok_or("too short")?;
        assert!(start.iter().any(|sample| sample.abs() > 1_000));
        Ok(())
    }

    #[test]
    fn the_tracks_own_sound_is_what_is_rendered() -> TestResult {
        // A flat 0.5 for ten samples: an accent at full gain gives 0.5 in 16 bits.
        let flat: Sound = Arc::from(vec![0.5; 10]);
        let bytes = four_beats(&with_sound("X...", flat)?)?;
        let (_, samples) = read(bytes)?;
        let start = samples.get(..11).ok_or("too short")?;
        assert_eq!(start.iter().filter(|&&sample| sample == 16_384).count(), 10);
        assert_eq!(start.last(), Some(&0));
        Ok(())
    }

    #[test]
    fn rests_are_silent() -> TestResult {
        let bytes = four_beats(&kick("....")?)?;
        let (_, samples) = read(bytes)?;
        assert!(samples.iter().all(|sample| *sample == 0));
        Ok(())
    }

    #[test]
    fn empty_pattern_is_an_error() -> TestResult {
        let result = wav_bytes(
            &Arrangement::default(),
            Tempo::new(120)?,
            Beats::from_integer(4),
            RATE,
            StripSettings::NEUTRAL,
        );
        assert!(matches!(result, Err(ExportError::EmptyPattern)));
        Ok(())
    }

    #[test]
    fn the_wav_header_must_hold_both_byte_rate_and_ring_out() -> TestResult {
        let mix = kick("X")?;
        // At 1.2 million frames per second the span fits. Its one second tail does not.
        for (rate, beats) in [(1 << 31, 1), (1_200_000, 3579)] {
            let mut bytes = [0; 44];
            let result = write_wav(
                Cursor::new(&mut bytes[..]),
                &mix,
                Tempo::new(120)?,
                Beats::from_integer(beats),
                rate,
                StripSettings::NEUTRAL,
            );
            assert!(matches!(result, Err(ExportError::TooLong)), "{result:?}");
            assert_eq!(bytes, [0; 44]);
        }
        Ok(())
    }

    #[test]
    fn zero_sample_rate_is_an_error() -> TestResult {
        let result = wav_bytes(
            &kick("X")?,
            Tempo::new(120)?,
            Beats::from_integer(4),
            0,
            StripSettings::NEUTRAL,
        );
        assert!(matches!(result, Err(ExportError::InvalidSampleRate)));
        Ok(())
    }

    #[test]
    fn more_than_thirty_minutes_is_too_long() -> TestResult {
        // 4000 beats at 120 bpm is 2000 seconds.
        let result = wav_bytes(
            &kick("X")?,
            Tempo::new(120)?,
            Beats::from_integer(4_000),
            8_000,
            StripSettings::NEUTRAL,
        );
        assert!(matches!(result, Err(ExportError::TooLong)));
        Ok(())
    }

    /// What the sequencer alone renders, with no strip in the path at all.
    fn without_strips(
        arrangement: &Arrangement,
        tempo: Tempo,
        span: Beats,
    ) -> Result<Vec<i16>, Box<dyn Error>> {
        let mut sequencer = Sequencer::new(RATE, tempo);
        let _ = sequencer.set_arrangement(arrangement.clone());
        sequencer.play();
        let span_frames = usize::try_from(frame_at(span, tempo, RATE).ok_or("frame overflow")?)?;
        let mut samples = vec![0.0_f32; span_frames];
        sequencer.render(&mut samples);
        sequencer.stop();
        let mut tail = vec![0.0_f32; usize::try_from(tail_frames(arrangement, RATE))?];
        sequencer.render(&mut tail);
        Ok(samples
            .into_iter()
            .chain(tail)
            .map(|sample| to_pcm(limit(sample)))
            .collect())
    }

    #[test]
    fn a_neutral_mix_changes_nothing() -> TestResult {
        let arrangement = kick("X.x.")?.with_strips(vec![StripSettings::NEUTRAL]);
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let (_, rendered) = read(wav_bytes(
            &arrangement,
            tempo,
            span,
            RATE,
            StripSettings::NEUTRAL,
        )?)?;
        assert_eq!(rendered, without_strips(&arrangement, tempo, span)?);
        Ok(())
    }

    #[test]
    fn a_master_equalizer_changes_the_audio() -> TestResult {
        let arrangement = kick("X.x.")?;
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let boosted = StripSettings::new(1.0, EqSettings::new(12.0, 0.0, -12.0));
        let (_, rendered) = read(wav_bytes(&arrangement, tempo, span, RATE, boosted)?)?;
        let plain = without_strips(&arrangement, tempo, span)?;
        assert_eq!(rendered.len(), plain.len());
        assert_ne!(rendered, plain);
        Ok(())
    }

    /// A flat 0.5 for 10 samples at an accent: 16 384 in 16 bits.
    fn flat_hit() -> Result<Arrangement, Box<dyn Error>> {
        with_sound("X...", Arc::from(vec![0.5; 10]))
    }

    /// Two tracks that both play a flat 0.8 at once: a mix of 1.6.
    fn too_loud() -> Result<Arrangement, Box<dyn Error>> {
        let track = Track {
            part: Instrument::Kick.into(),
            cell: "X...".parse()?,
            step: StepDuration::QUARTER,
        };
        let sound: Sound = Arc::from(vec![0.8; 10]);
        Ok(Arrangement::from_tracks([
            (track.clone(), sound.clone()),
            (track, sound),
        ])?)
    }

    #[test]
    fn the_master_volume_scales_a_mix_that_passes_full_scale() -> TestResult {
        // 25% of 1.6 is 0.4. Clipping the mix first would have left 0.25.
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let quarter = StripSettings::new(0.25, EqSettings::FLAT);
        let (_, samples) = read(wav_bytes(&too_loud()?, tempo, span, RATE, quarter)?)?;
        assert_eq!(samples.first(), Some(&13_107));
        assert_eq!(samples.get(9), Some(&13_107));
        Ok(())
    }

    #[test]
    fn a_mix_that_still_passes_full_scale_is_limited_not_clipped() -> TestResult {
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        // A mix of exactly full scale (1.6 at 62.5%) is bent to about 0.976, not cut at 1.
        let level = StripSettings::new(0.625, EqSettings::FLAT);
        let (_, samples) = read(wav_bytes(&too_loud()?, tempo, span, RATE, level)?)?;
        let first = samples.first().copied().unwrap_or(0);
        assert!((31_900..32_000).contains(&first), "{first}");
        // A mix far beyond full scale approaches it without reaching past.
        let (_, loud) = read(four_beats(&too_loud()?)?)?;
        assert!(loud.first().is_some_and(|sample| *sample >= first));
        // Quiet samples are untouched.
        let neutral = StripSettings::NEUTRAL;
        let (_, quiet) = read(wav_bytes(&flat_hit()?, tempo, span, RATE, neutral)?)?;
        assert_eq!(quiet.first(), Some(&16_384));
        Ok(())
    }

    #[test]
    fn progress_counts_the_tail_once_and_leaves_completion_to_the_caller() -> TestResult {
        let arrangement = flat_hit()?;
        let tempo = Tempo::new(120)?;
        for (rate, expected) in [
            // One second of music and one second of tail, two chunks each.
            (8192, vec![25, 50, 75]),
            // One extra frame ends each phase with a partial chunk.
            (8193, vec![24, 49, 50, 74, 99]),
            // Several chunks per percent, including the first and last.
            (480_000, (1..100).collect()),
        ] {
            let span = Beats::from_integer(2);
            let mut cursor = Cursor::new(Vec::new());
            let mut seen = Vec::new();
            write_wav_with_progress(
                &mut cursor,
                &arrangement,
                tempo,
                span,
                rate,
                StripSettings::NEUTRAL,
                |n| seen.push(n),
            )?;
            assert_eq!(seen, expected);
            let reference = wav_bytes(&arrangement, tempo, span, rate, StripSettings::NEUTRAL)?;
            assert!(cursor.into_inner() == reference);
        }
        Ok(())
    }

    #[test]
    fn a_partial_chunk_does_not_count_as_written() -> TestResult {
        let mut bytes = vec![0_u8; 44 + 2 * CHUNK_FRAMES + 10];
        let mut seen = Vec::new();
        let result = write_wav_with_progress(
            Cursor::new(&mut bytes[..]),
            &flat_hit()?,
            Tempo::new(120)?,
            Beats::from_integer(2),
            8192,
            StripSettings::NEUTRAL,
            |n| seen.push(n),
        );
        assert!(matches!(result, Err(ExportError::Wav(_))));
        assert_eq!(seen, [25]);
        Ok(())
    }

    #[test]
    fn writing_to_a_writer_gives_the_bytes_and_a_failing_writer_an_error() -> TestResult {
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let arrangement = kick("X.x.")?;
        let mut cursor = Cursor::new(Vec::new());
        write_wav(
            &mut cursor,
            &arrangement,
            tempo,
            span,
            RATE,
            StripSettings::NEUTRAL,
        )?;
        assert_eq!(
            cursor.into_inner(),
            wav_bytes(&arrangement, tempo, span, RATE, StripSettings::NEUTRAL)?
        );

        // A writer with room for the header only: the first samples cannot be written.
        let mut small = [0_u8; 44];
        let result = write_wav(
            Cursor::new(&mut small[..]),
            &arrangement,
            tempo,
            span,
            RATE,
            StripSettings::NEUTRAL,
        );
        assert!(matches!(result, Err(ExportError::Wav(_))));
        Ok(())
    }

    #[test]
    fn the_master_volume_applies_from_the_first_sample() -> TestResult {
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let half = StripSettings::new(0.5, EqSettings::FLAT);
        let (_, samples) = read(wav_bytes(&flat_hit()?, tempo, span, RATE, half)?)?;
        // No fade-in: the very first sample is already at half.
        assert_eq!(samples.first(), Some(&8_192));
        assert_eq!(samples.get(9), Some(&8_192));
        assert_eq!(samples.get(10), Some(&0));
        Ok(())
    }

    #[test]
    fn a_track_volume_applies_from_the_first_sample_and_stacks_with_the_master() -> TestResult {
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let arrangement = flat_hit()?.with_strips(vec![StripSettings::new(0.5, EqSettings::FLAT)]);
        let (_, alone) = read(wav_bytes(
            &arrangement,
            tempo,
            span,
            RATE,
            StripSettings::NEUTRAL,
        )?)?;
        assert_eq!(alone.first(), Some(&8_192));
        let half = StripSettings::new(0.5, EqSettings::FLAT);
        let (_, both) = read(wav_bytes(&arrangement, tempo, span, RATE, half)?)?;
        assert_eq!(both.first(), Some(&4_096));
        Ok(())
    }

    #[test]
    fn a_track_equalizer_changes_the_audio() -> TestResult {
        let (tempo, span) = (Tempo::new(120)?, Beats::from_integer(4));
        let arrangement = kick("X.x.")?;
        let shaped = arrangement.clone().with_strips(vec![StripSettings::new(
            1.0,
            EqSettings::new(12.0, 0.0, 0.0),
        )]);
        let plain = read(wav_bytes(
            &arrangement,
            tempo,
            span,
            RATE,
            StripSettings::NEUTRAL,
        )?)?
        .1;
        let boosted = read(wav_bytes(
            &shaped,
            tempo,
            span,
            RATE,
            StripSettings::NEUTRAL,
        )?)?
        .1;
        assert_ne!(plain, boosted);
        Ok(())
    }
}
