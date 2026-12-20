use std::io::Cursor;

use drumapp_audio::{Arrangement, ChannelStrip, Sequencer, StripSettings};
use drumapp_engine::{Beats, Tempo, frame_at};
use hound::{SampleFormat, WavSpec, WavWriter};
use num_traits::ToPrimitive;

use crate::error::ExportError;

/// Seconds rendered after the span, so the last hits can decay.
pub const TAIL_SECONDS: u32 = 1;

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
fn render_into(
    sequencer: &mut Sequencer,
    master: &mut ChannelStrip,
    writer: &mut WavWriter<&mut Cursor<Vec<u8>>>,
    frames: u64,
) -> Result<(), ExportError> {
    let mut buffer = [0.0_f32; CHUNK_FRAMES];
    let mut remaining = frames;
    while remaining > 0 {
        let wanted = usize::try_from(remaining).map_or(CHUNK_FRAMES, |n| n.min(CHUNK_FRAMES));
        // `wanted` is at most the buffer length, so the slice is never the empty fallback.
        let chunk = buffer.get_mut(..wanted).unwrap_or_default();
        sequencer.render(chunk);
        // The same place the live player applies it, so the file matches what is heard.
        master.process(chunk);
        for sample in chunk.iter() {
            writer.write_sample(to_pcm(*sample))?;
        }
        remaining = remaining.saturating_sub(u64::try_from(wanted).unwrap_or(u64::MAX));
    }
    Ok(())
}

/// Renders the first `span` beats of an arrangement to a mono, 16-bit WAV file.
///
/// The audio comes from the same [`Sequencer`] that plays the pattern live,
/// with the sounds the arrangement holds for each track. Those sounds must
/// already be at `sample_rate`. After the span, scheduling stops and [`TAIL_SECONDS`] more
/// are rendered so the last hits ring out. The volume and equalizer of each
/// track come from the arrangement; the `master` strip then shapes the whole
/// mix, tail included, as in live playback. All of them take effect from the
/// first sample, with no fade-in, and [`StripSettings::NEUTRAL`] leaves the
/// audio exactly as it was. The file therefore has
/// `frame_at(span, tempo, sample_rate) + sample_rate * TAIL_SECONDS` samples.
///
/// # Errors
///
/// Returns [`ExportError::EmptyPattern`] when the arrangement has no tracks,
/// [`ExportError::InvalidSampleRate`] when `sample_rate` is zero,
/// [`ExportError::TooLong`] when the audio would overflow or exceed
/// [`MAX_WAV_SECONDS`], and [`ExportError::Wav`] if the file cannot be written.
pub fn wav_bytes(
    arrangement: &Arrangement,
    tempo: Tempo,
    span: Beats,
    sample_rate: u32,
    master: StripSettings,
) -> Result<Vec<u8>, ExportError> {
    if arrangement.pattern().tracks.is_empty() {
        return Err(ExportError::EmptyPattern);
    }
    if sample_rate == 0 {
        return Err(ExportError::InvalidSampleRate);
    }
    let span_frames = frame_at(span, tempo, sample_rate).ok_or(ExportError::TooLong)?;
    let tail_frames = u64::from(sample_rate) * u64::from(TAIL_SECONDS);
    // Within the cap the frame counts are far below `u64::MAX`, so nothing below overflows.
    if span_frames > u64::from(sample_rate) * MAX_WAV_SECONDS {
        return Err(ExportError::TooLong);
    }

    let mut sequencer = Sequencer::new(sample_rate, tempo);
    let _ = sequencer.set_arrangement(arrangement.clone());
    sequencer.play();
    let mut master_strip = ChannelStrip::new(sample_rate);
    master_strip.snap(master);

    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut bytes, spec)?;
        render_into(&mut sequencer, &mut master_strip, &mut writer, span_frames)?;
        sequencer.stop();
        render_into(&mut sequencer, &mut master_strip, &mut writer, tail_frames)?;
        writer.finalize()?;
    }
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use drumapp_audio::{EqSettings, Sound, synthesise};
    use drumapp_engine::{Instrument, Pattern, StepDuration, Track};
    use hound::WavReader;
    use std::error::Error;
    use std::sync::Arc;

    type TestResult = Result<(), Box<dyn Error>>;

    const RATE: u32 = 44_100;

    /// One kick track playing the built-in kick.
    fn kick(text: &str) -> Result<Arrangement, Box<dyn Error>> {
        with_sound(text, Arc::from(synthesise(Instrument::Kick, 0, RATE)))
    }

    /// One kick track that plays `sound` instead of the built-in kick.
    fn with_sound(text: &str, sound: Sound) -> Result<Arrangement, Box<dyn Error>> {
        let pattern = Pattern {
            tracks: vec![Track {
                instrument: Instrument::Kick,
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
        let mut tail = vec![0.0_f32; usize::try_from(RATE * TAIL_SECONDS)?];
        sequencer.render(&mut tail);
        Ok(samples.into_iter().chain(tail).map(to_pcm).collect())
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
