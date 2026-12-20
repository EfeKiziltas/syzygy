use std::io::Cursor;

use drumapp_audio::{Kit, Sequencer};
use drumapp_engine::{Beats, Pattern, Tempo, frame_at};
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
    writer: &mut WavWriter<&mut Cursor<Vec<u8>>>,
    frames: u64,
) -> Result<(), ExportError> {
    let mut buffer = [0.0_f32; CHUNK_FRAMES];
    let mut remaining = frames;
    while remaining > 0 {
        let wanted = usize::try_from(remaining).map_or(CHUNK_FRAMES, |n| n.min(CHUNK_FRAMES));
        // `wanted` is at most the buffer length, so this always succeeds.
        let Some(chunk) = buffer.get_mut(..wanted) else {
            break;
        };
        sequencer.render(chunk);
        for sample in chunk.iter() {
            writer.write_sample(to_pcm(*sample))?;
        }
        remaining = remaining.saturating_sub(u64::try_from(wanted).unwrap_or(u64::MAX));
    }
    Ok(())
}

/// Renders the first `span` beats of a pattern to a mono, 16-bit WAV file.
///
/// The audio comes from the same [`Sequencer`] and synthesised kit that play
/// the pattern live. After the span, scheduling stops and [`TAIL_SECONDS`] more
/// are rendered so the last hits ring out. The file therefore has
/// `frame_at(span, tempo, sample_rate) + sample_rate * TAIL_SECONDS` samples.
///
/// # Errors
///
/// Returns [`ExportError::EmptyPattern`] when the pattern has no tracks,
/// [`ExportError::InvalidSampleRate`] when `sample_rate` is zero,
/// [`ExportError::TooLong`] when the audio would overflow or exceed
/// [`MAX_WAV_SECONDS`], and [`ExportError::Wav`] if the file cannot be written.
pub fn wav_bytes(
    pattern: &Pattern,
    tempo: Tempo,
    span: Beats,
    sample_rate: u32,
) -> Result<Vec<u8>, ExportError> {
    if pattern.tracks.is_empty() {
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

    let mut sequencer = Sequencer::new(Kit::synthesised(sample_rate), sample_rate, tempo);
    let _ = sequencer.set_pattern(pattern.clone());
    sequencer.play();

    let spec = WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::new());
    {
        let mut writer = WavWriter::new(&mut bytes, spec)?;
        render_into(&mut sequencer, &mut writer, span_frames)?;
        sequencer.stop();
        render_into(&mut sequencer, &mut writer, tail_frames)?;
        writer.finalize()?;
    }
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use drumapp_engine::{Instrument, StepDuration, Track};
    use hound::WavReader;
    use std::error::Error;

    type TestResult = Result<(), Box<dyn Error>>;

    const RATE: u32 = 44_100;

    fn kick(text: &str) -> Result<Pattern, Box<dyn Error>> {
        Ok(Pattern {
            tracks: vec![Track {
                instrument: Instrument::Kick,
                cell: text.parse()?,
                step: StepDuration::QUARTER,
            }],
        })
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
        let bytes = wav_bytes(&kick("X...")?, tempo, span, RATE)?;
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
        let bytes = wav_bytes(
            &kick("X...")?,
            Tempo::new(120)?,
            Beats::from_integer(4),
            RATE,
        )?;
        let (_, samples) = read(bytes)?;
        let start = samples.get(..2_000).ok_or("too short")?;
        assert!(start.iter().any(|sample| sample.abs() > 1_000));
        Ok(())
    }

    #[test]
    fn rests_are_silent() -> TestResult {
        let bytes = wav_bytes(
            &kick("....")?,
            Tempo::new(120)?,
            Beats::from_integer(4),
            RATE,
        )?;
        let (_, samples) = read(bytes)?;
        assert!(samples.iter().all(|sample| *sample == 0));
        Ok(())
    }

    #[test]
    fn empty_pattern_is_an_error() -> TestResult {
        let result = wav_bytes(
            &Pattern::default(),
            Tempo::new(120)?,
            Beats::from_integer(4),
            RATE,
        );
        assert!(matches!(result, Err(ExportError::EmptyPattern)));
        Ok(())
    }

    #[test]
    fn zero_sample_rate_is_an_error() -> TestResult {
        let result = wav_bytes(&kick("X")?, Tempo::new(120)?, Beats::from_integer(4), 0);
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
        );
        assert!(matches!(result, Err(ExportError::TooLong)));
        Ok(())
    }
}
