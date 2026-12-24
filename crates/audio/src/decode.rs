use std::io::Read;

use hound::{SampleFormat, WavReader, WavSpec};
use num_traits::ToPrimitive;
use thiserror::Error;

/// The longest sound that is kept, in seconds. Anything longer is cut off.
pub const MAX_SOUND_SECONDS: u32 = 10;

/// The highest sample rate a file may declare, in Hz.
///
/// Real recordings stop at 192 kHz; this leaves room for rarer formats. A
/// header can claim up to four billion, and the number of frames read is
/// derived from it, so a hostile file could otherwise make the decoder read
/// and hold hundreds of megabytes before the sound is cut to length.
pub const MAX_SOURCE_SAMPLE_RATE: u32 = 768_000;

/// Every decoded sample is multiplied by this.
///
/// The built-in sounds peak at 0.45, so a recording that peaks near full scale
/// gets about the same headroom as they do.
const GAIN: f32 = 0.5;

/// A cut-off sound fades out over `1 / FADE_DIVISOR` of a second, so the cut does not click.
const FADE_DIVISOR: u32 = 20;

/// Reasons a WAV file cannot be turned into a sound.
#[derive(Debug, Error)]
pub enum SoundError {
    /// The bytes are not a WAV file this decoder understands.
    #[error("not a readable WAV file: {0}")]
    Wav(#[source] hound::Error),
    /// It is a WAV file, but its samples are of a kind this decoder does not know.
    #[error("only uncompressed WAV files with 8, 16, 24 or 32 bits work")]
    Unsupported,
    /// The file is shorter than it says.
    #[error("the file ends too early: it may be damaged, or not copied completely")]
    CutShort,
    /// The file holds no audio at all.
    #[error("the sound is empty")]
    Empty,
    /// The file claims a sample rate of zero.
    #[error("the sound's sample rate is zero")]
    ZeroSampleRate,
    /// The file claims a sample rate above [`MAX_SOURCE_SAMPLE_RATE`].
    #[error(
        "the sound's sample rate of {0} Hz is higher than the {MAX_SOURCE_SAMPLE_RATE} Hz supported"
    )]
    SampleRateTooHigh(u32),
    /// The file claims to have no channels.
    #[error("the sound has no channels")]
    NoChannels,
    /// The rate to convert to is zero.
    #[error("the target sample rate must be greater than zero")]
    ZeroTargetRate,
}

impl From<hound::Error> for SoundError {
    fn from(error: hound::Error) -> Self {
        match error {
            hound::Error::Unsupported => Self::Unsupported,
            other => Self::Wav(other),
        }
    }
}

/// The first part of a file, folded down to one channel, before resampling.
struct Mono {
    samples: Vec<f32>,
    /// More audio followed than [`MAX_SOUND_SECONDS`] allows.
    truncated: bool,
}

/// Turns the bytes of a WAV file into a mono sound at `target_sample_rate`.
///
/// Understands 8, 16, 24 and 32-bit integer PCM and 32-bit float PCM with any
/// number of channels. Several channels are averaged into one, the audio is
/// resampled with linear interpolation, and a fixed gain of 0.5 matches the
/// headroom of the built-in sounds. Anything longer than [`MAX_SOUND_SECONDS`]
/// is cut off with a short fade-out.
///
/// The file is untrusted. The length it declares is never used to reserve
/// memory: samples are read one by one and reading stops at the limit.
///
/// # Errors
///
/// Returns [`SoundError::Wav`] for bytes that are not a WAV file,
/// [`SoundError::Unsupported`] for a WAV file with other samples than those above,
/// [`SoundError::CutShort`] for one that ends early, [`SoundError::Empty`] when
/// there is no audio, [`SoundError::SampleRateTooHigh`] for a declared rate above
/// [`MAX_SOURCE_SAMPLE_RATE`] (checked before any sample is read),
/// [`SoundError::ZeroSampleRate`] or [`SoundError::NoChannels`] for a
/// header that says so, and [`SoundError::ZeroTargetRate`] when
/// `target_sample_rate` is zero.
pub fn decode_wav(bytes: &[u8], target_sample_rate: u32) -> Result<Vec<f32>, SoundError> {
    if target_sample_rate == 0 {
        return Err(SoundError::ZeroTargetRate);
    }
    let mut header = Vec::new();
    // What is no WAV file goes to the reader as it is, which says what is wrong.
    let mut samples = bytes;
    if let Some(parts) = Parts::of(bytes) {
        header = parts.header()?;
        samples = parts.samples;
    }
    let mut reader = WavReader::new(header.as_slice().chain(samples))?;
    let spec = reader.spec();
    check_spec(spec)?;
    let channels = usize::from(spec.channels);
    let max_frames = u64::from(spec.sample_rate) * u64::from(MAX_SOUND_SECONDS);
    let max_frames = usize::try_from(max_frames).unwrap_or(usize::MAX);

    let mono = match spec.sample_format {
        SampleFormat::Float => read_mono(&mut reader.samples::<f32>(), channels, max_frames)?,
        SampleFormat::Int => {
            // The largest value of a signed integer with this many bits.
            let bits = u32::from(spec.bits_per_sample);
            let full_scale = f64::from(1_u32.checked_shl(bits.saturating_sub(1)).unwrap_or(1));
            let mut samples = reader
                .samples::<i32>()
                .map(|sample| sample.map(|s| (f64::from(s) / full_scale).to_f32().unwrap_or(0.0)));
            read_mono(&mut samples, channels, max_frames)?
        }
    };

    let max_output = usize::try_from(u64::from(target_sample_rate) * u64::from(MAX_SOUND_SECONDS))
        .unwrap_or(usize::MAX);
    let mut sound = resample(
        &mono.samples,
        spec.sample_rate,
        target_sample_rate,
        max_output,
    );
    if sound.is_empty() {
        return Err(SoundError::Empty);
    }
    for sample in &mut sound {
        *sample *= GAIN;
    }
    if mono.truncated {
        let fade = usize::try_from(target_sample_rate / FADE_DIVISOR).unwrap_or(0);
        fade_out(&mut sound, fade);
    }
    Ok(sound)
}

/// The size that a program gives the samples when it does not know it yet: it
/// writes the file from start to end and cannot go back. Some give a little less.
const SIZE_UNKNOWN: u32 = 0x7fff_0000;

/// The two parts of a WAV file that are needed to play it.
///
/// The WAV reader is strict about what else may be in a file. A comment with an
/// odd number of letters, a size that was not known when it was written or a
/// longer description of the samples are common, and nothing is wrong with the
/// sound. So the reader is given these two parts alone.
struct Parts<'a> {
    /// What the samples are.
    format: &'a [u8],
    samples: &'a [u8],
    /// Fewer samples are there than the file says.
    cut_short: bool,
}

impl<'a> Parts<'a> {
    /// Finds the parts. `None` for what is no WAV file or lacks one of the two.
    fn of(file: &'a [u8]) -> Option<Self> {
        let (size, content) = file.strip_prefix(b"RIFF")?.split_first_chunk::<4>()?;
        // A program that was stopped while it recorded leaves sizes of zero.
        let size = usize::try_from(u32::from_le_bytes(*size)).ok()?;
        let unfinished = size < content.len();
        let mut rest = content.strip_prefix(b"WAVE")?;
        let mut format = None;
        loop {
            let (id, after) = rest.split_first_chunk::<4>()?;
            let (size, after) = after.split_first_chunk::<4>()?;
            let declared = u32::from_le_bytes(*size);
            let length = usize::try_from(declared).ok()?;
            let chunk = after.get(..length);
            if id == b"data" {
                let known = chunk.filter(|chunk| !(chunk.is_empty() && unfinished));
                return Some(Self {
                    format: format?,
                    samples: known.unwrap_or(after),
                    cut_short: chunk.is_none() && declared < SIZE_UNKNOWN,
                });
            }
            if id == b"fmt " {
                format = chunk;
            }
            rest = after.get(length..)?;
            // A zero follows a chunk of an odd length, but some programs forget it.
            if length % 2 == 1 {
                rest = rest.strip_prefix(&[0]).unwrap_or(rest);
            }
        }
    }

    /// A number of two bytes in the description of the samples.
    fn number(&self, at: usize) -> u16 {
        let bytes = self.format.get(at..).and_then(<[u8]>::first_chunk);
        bytes.map_or(0, |bytes| u16::from_le_bytes(*bytes))
    }

    /// The header of a file that has these parts and nothing else.
    fn header(&self) -> Result<Vec<u8>, SoundError> {
        /// Plain samples, which 16 bytes describe: whole numbers and floats.
        const PLAIN: [u16; 2] = [1, 3];
        if self.number(14) > 32 {
            return Err(SoundError::Unsupported);
        }
        if self.cut_short {
            return Err(SoundError::CutShort);
        }
        let format = match self.format.get(..16) {
            Some(short) if PLAIN.contains(&self.number(0)) => short,
            _ => self.format,
        };
        // Bytes after the last whole frame are no sound.
        let frame = usize::from(self.number(12)).max(1);
        let whole = self.samples.len() - self.samples.len() % frame;
        let size = |length: usize| u32::try_from(length).unwrap_or(u32::MAX).to_le_bytes();
        Ok([
            b"RIFF".as_slice(),
            &size(whole),
            b"WAVEfmt ",
            &size(format.len()),
            format,
            b"data",
            &size(whole),
        ]
        .concat())
    }
}

/// Refuses a header that would make the decoder divide by zero or read far too much.
///
/// The WAV reader already rejects most of these; this does not rely on it.
fn check_spec(spec: WavSpec) -> Result<(), SoundError> {
    if spec.sample_rate == 0 {
        return Err(SoundError::ZeroSampleRate);
    }
    if spec.sample_rate > MAX_SOURCE_SAMPLE_RATE {
        return Err(SoundError::SampleRateTooHigh(spec.sample_rate));
    }
    if spec.channels == 0 {
        return Err(SoundError::NoChannels);
    }
    Ok(())
}

/// Reads up to `max_frames` frames and averages each frame's channels.
///
/// Values that are not finite (a float file can hold NaN) become silence, and
/// everything is limited to `-1.0..=1.0`, so a bad file cannot poison the mix.
fn read_mono(
    samples: &mut dyn Iterator<Item = Result<f32, hound::Error>>,
    channels: usize,
    max_frames: usize,
) -> Result<Mono, SoundError> {
    let divisor = channels.to_f32().unwrap_or(1.0);
    // Deliberately no `with_capacity`: the header's length cannot be trusted.
    let mut mono = Vec::new();
    let mut sum = 0.0_f32;
    let mut filled = 0_usize;
    while mono.len() < max_frames {
        let Some(sample) = samples.next() else {
            return Ok(Mono {
                samples: mono,
                truncated: false,
            });
        };
        let value = sample?;
        sum += if value.is_finite() {
            value.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        filled += 1;
        if filled == channels {
            mono.push(sum / divisor);
            sum = 0.0;
            filled = 0;
        }
    }
    Ok(Mono {
        samples: mono,
        truncated: samples.next().is_some(),
    })
}

/// Converts `input` from `from` Hz to `to` Hz by linear interpolation.
///
/// Never returns more than `max_len` samples. The maths is done on integers so
/// positions stay exact however long the sound is.
fn resample(input: &[f32], from: u32, to: u32, max_len: usize) -> Vec<f32> {
    if from == to {
        return input.to_vec();
    }
    let (from, to) = (u128::from(from), u128::from(to));
    let frames = u128::try_from(input.len()).unwrap_or(0);
    let length = usize::try_from(frames * to / from)
        .unwrap_or(usize::MAX)
        .min(max_len);
    let to_f32 = to.to_f32().unwrap_or(1.0);
    (0..length)
        .map(|output_index| {
            // Where output sample `output_index` falls in the input, as
            // `index + remainder / to`.
            let position = u128::try_from(output_index).unwrap_or(0) * from;
            let index = usize::try_from(position / to).unwrap_or(0);
            let fraction = (position % to).to_f32().unwrap_or(0.0) / to_f32;
            let before = input.get(index).copied().unwrap_or(0.0);
            let after = input
                .get(index.saturating_add(1))
                .copied()
                .unwrap_or(before);
            before + (after - before) * fraction
        })
        .collect()
}

/// Fades the last `frames` samples down to silence.
fn fade_out(sound: &mut [f32], frames: usize) {
    let frames = frames.min(sound.len());
    let length = frames.to_f32().unwrap_or(1.0);
    // Walking backwards from the end: the last sample is silent and the
    // sample `frames` from the end is almost untouched.
    for (from_end, sample) in sound.iter_mut().rev().take(frames).enumerate() {
        *sample *= from_end.to_f32().unwrap_or(0.0) / length;
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io::Cursor;

    use hound::WavWriter;
    use proptest::prelude::*;

    use super::*;

    type TestResult = Result<(), Box<dyn Error>>;

    /// The sample at `index`.
    fn at(sound: &[f32], index: usize) -> Result<f32, &'static str> {
        sound.get(index).copied().ok_or("no such sample")
    }

    fn spec(channels: u16, sample_rate: u32, bits: u16, format: SampleFormat) -> WavSpec {
        WavSpec {
            channels,
            sample_rate,
            bits_per_sample: bits,
            sample_format: format,
        }
    }

    /// A WAV file of integer samples, written the same way any other program would.
    fn int_wav(spec: WavSpec, samples: &[i32]) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut bytes = Cursor::new(Vec::new());
        let mut writer = WavWriter::new(&mut bytes, spec)?;
        for &sample in samples {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(bytes.into_inner())
    }

    fn wav16(channels: u16, rate: u32, samples: &[i32]) -> Result<Vec<u8>, Box<dyn Error>> {
        int_wav(spec(channels, rate, 16, SampleFormat::Int), samples)
    }

    fn assert_close(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (a, e) in actual.iter().zip(expected) {
            assert!((a - e).abs() < 1e-4, "{actual:?} != {expected:?}");
        }
    }

    #[test]
    fn between_two_samples_the_sound_goes_straight_from_one_to_the_other() {
        let ramp = [0.0, 0.25, 0.5, 0.75];
        let twice = resample(&ramp, 8_000, 16_000, 100);
        assert_eq!(twice, [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.75]);
    }

    #[test]
    fn a_hostile_sample_rate_is_refused_before_reading_samples() -> TestResult {
        // Four billion Hz: the frame limit derived from it would be 40 billion.
        // The writer cannot make such a file, so patch it in: the rate (bytes
        // 24..28) and, for the reader to accept it, the byte rate (28..32),
        // which for 8-bit mono is the same number.
        let rate = 4_000_000_000_u32.to_le_bytes();
        let valid = int_wav(spec(1, 8_000, 8, SampleFormat::Int), &[1, 2, 3])?;
        let bytes = patched(patched(valid, 24, &rate)?, 28, &rate)?;
        assert!(matches!(
            decode_wav(&bytes, 48_000),
            Err(SoundError::SampleRateTooHigh(4_000_000_000))
        ));
        // Just over the limit is refused, the limit itself is accepted.
        let over = wav16(1, MAX_SOURCE_SAMPLE_RATE + 1, &[1])?;
        assert!(matches!(
            decode_wav(&over, 48_000),
            Err(SoundError::SampleRateTooHigh(_))
        ));
        let at = wav16(1, MAX_SOURCE_SAMPLE_RATE, &[1_000; 64])?;
        // 64 frames at 768 kHz are 4 frames at 48 kHz.
        assert_eq!(decode_wav(&at, 48_000)?.len(), 4);
        Ok(())
    }

    #[test]
    fn a_header_is_checked_whatever_the_wav_reader_lets_through() {
        let good = spec(1, 44_100, 16, SampleFormat::Int);
        assert!(check_spec(good).is_ok());
        assert!(matches!(
            check_spec(WavSpec {
                sample_rate: 0,
                ..good
            }),
            Err(SoundError::ZeroSampleRate)
        ));
        assert!(matches!(
            check_spec(WavSpec {
                channels: 0,
                ..good
            }),
            Err(SoundError::NoChannels)
        ));
        assert!(matches!(
            check_spec(WavSpec {
                sample_rate: MAX_SOURCE_SAMPLE_RATE + 1,
                ..good
            }),
            Err(SoundError::SampleRateTooHigh(_))
        ));
    }

    #[test]
    fn the_sample_rate_error_names_the_rate() {
        let message = SoundError::SampleRateTooHigh(4_000_000_000).to_string();
        assert!(message.contains("4000000000") && message.contains("768000"));
    }

    #[test]
    fn sixteen_bit_mono_round_trips_with_half_gain() -> TestResult {
        let bytes = wav16(1, 44_100, &[16_384, -16_384, 0, -32_768])?;
        let sound = decode_wav(&bytes, 44_100)?;
        assert_close(&sound, &[0.25, -0.25, 0.0, -0.5]);
        Ok(())
    }

    #[test]
    fn other_integer_widths_are_scaled_to_full_scale() -> TestResult {
        // Half of full scale in each width, so each gives 0.25 after the gain.
        for (bits, half) in [(8, 64), (16, 16_384), (24, 4_194_304), (32, 1_073_741_824)] {
            let bytes = int_wav(spec(1, 8_000, bits, SampleFormat::Int), &[half])?;
            assert_close(&decode_wav(&bytes, 8_000)?, &[0.25]);
        }
        Ok(())
    }

    #[test]
    fn float_samples_are_read_and_cleaned() -> TestResult {
        let mut bytes = Cursor::new(Vec::new());
        let mut writer = WavWriter::new(&mut bytes, spec(1, 8_000, 32, SampleFormat::Float))?;
        for sample in [0.5_f32, -0.25, f32::NAN, 4.0] {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        let sound = decode_wav(&bytes.into_inner(), 8_000)?;
        // NaN becomes silence and 4.0 is limited to full scale.
        assert_close(&sound, &[0.25, -0.125, 0.0, 0.5]);
        Ok(())
    }

    #[test]
    fn channels_are_averaged() -> TestResult {
        let bytes = wav16(2, 8_000, &[16_384, 0, -16_384, -16_384, 32_767, 32_767])?;
        let sound = decode_wav(&bytes, 8_000)?;
        assert_close(&sound, &[0.125, -0.25, 0.5]);
        Ok(())
    }

    #[test]
    fn upsampling_doubles_the_length_and_interpolates() -> TestResult {
        let bytes = wav16(1, 22_050, &[0, 32_768 - 1, 0, 0])?;
        let sound = decode_wav(&bytes, 44_100)?;
        assert!(sound.len().abs_diff(8) <= 1, "{}", sound.len());
        // Halfway between 0 and (almost) full scale, then the peak itself.
        assert!((at(&sound, 1)? - 0.25).abs() < 1e-3, "{sound:?}");
        assert!((at(&sound, 2)? - 0.5).abs() < 1e-3, "{sound:?}");
        Ok(())
    }

    #[test]
    fn downsampling_halves_the_length() -> TestResult {
        let bytes = wav16(1, 48_000, &[1_000; 480])?;
        let sound = decode_wav(&bytes, 24_000)?;
        assert!(sound.len().abs_diff(240) <= 1, "{}", sound.len());
        Ok(())
    }

    #[test]
    fn long_sounds_are_cut_at_ten_seconds_with_a_fade() -> TestResult {
        let seconds = MAX_SOUND_SECONDS + 1;
        let samples = vec![16_384; usize::try_from(seconds * 8_000)?];
        let sound = decode_wav(&wav16(1, 8_000, &samples)?, 8_000)?;
        assert_eq!(sound.len(), usize::try_from(MAX_SOUND_SECONDS * 8_000)?);
        assert!((at(&sound, 0)? - 0.25).abs() < 1e-4);
        // Far from the end it is untouched; at the very end it is silent.
        assert!((at(&sound, sound.len() / 2)? - 0.25).abs() < 1e-4);
        assert!(at(&sound, sound.len() - 1)?.abs() < 1e-6);
        assert!(at(&sound, sound.len() - 100)? < 0.25);
        Ok(())
    }

    #[test]
    fn a_sound_of_exactly_ten_seconds_is_not_faded() -> TestResult {
        let samples = vec![16_384; usize::try_from(MAX_SOUND_SECONDS * 8_000)?];
        let sound = decode_wav(&wav16(1, 8_000, &samples)?, 8_000)?;
        assert!((at(&sound, sound.len() - 1)? - 0.25).abs() < 1e-4);
        Ok(())
    }

    #[test]
    fn an_empty_file_is_an_error() -> TestResult {
        let bytes = wav16(1, 8_000, &[])?;
        assert!(matches!(decode_wav(&bytes, 8_000), Err(SoundError::Empty)));
        Ok(())
    }

    #[test]
    fn a_zero_target_rate_is_an_error() -> TestResult {
        let bytes = wav16(1, 8_000, &[1])?;
        assert!(matches!(
            decode_wav(&bytes, 0),
            Err(SoundError::ZeroTargetRate)
        ));
        Ok(())
    }

    /// Overwrites bytes of a file, to say things the WAV writer refuses to write.
    fn patched(mut bytes: Vec<u8>, offset: usize, with: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
        for (index, byte) in with.iter().enumerate() {
            *bytes.get_mut(offset + index).ok_or("file too short")? = *byte;
        }
        Ok(bytes)
    }

    #[test]
    fn a_header_without_rate_or_channels_is_an_error() -> TestResult {
        // The format chunk keeps the channel count at byte 22 and the rate at byte 24.
        // Whether the WAV library or this decoder notices first does not matter.
        let valid = wav16(1, 8_000, &[1, 2])?;
        let silent_rate = patched(valid.clone(), 24, &[0; 4])?;
        assert!(matches!(
            decode_wav(&silent_rate, 8_000),
            Err(SoundError::ZeroSampleRate | SoundError::Wav(_))
        ));
        let no_channels = patched(valid, 22, &[0; 2])?;
        assert!(matches!(
            decode_wav(&no_channels, 8_000),
            Err(SoundError::NoChannels | SoundError::Wav(_))
        ));
        Ok(())
    }

    #[test]
    fn garbage_and_truncated_files_are_errors() -> TestResult {
        assert!(decode_wav(&[], 8_000).is_err());
        assert!(decode_wav(b"this is not a WAV file at all", 8_000).is_err());
        let valid = wav16(1, 8_000, &[1, 2, 3, 4])?;
        for length in [4, 12, 20, 30, valid.len() - 2] {
            assert!(
                decode_wav(valid.get(..length).ok_or("short")?, 8_000).is_err(),
                "{length}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_huge_declared_length_does_not_reserve_memory() -> TestResult {
        // Claim 4 GB of audio in a file that holds four samples.
        let mut bytes = wav16(1, 8_000, &[1, 2, 3, 4])?;
        for (offset, byte) in (40..44).zip([0xFF; 4]) {
            *bytes.get_mut(offset).ok_or("short")? = byte;
        }
        // That is what programs write that cannot go back: what is there counts.
        assert_eq!(decode_wav(&bytes, 8_000)?.len(), 4);
        // Any other number that is too high is a file that is not complete.
        let bytes = patched(bytes, 40, &1_000_000_u32.to_le_bytes())?;
        assert!(matches!(
            decode_wav(&bytes, 8_000),
            Err(SoundError::CutShort)
        ));
        Ok(())
    }

    /// A WAV file of these chunks. `padded` ends one of an odd length with a zero.
    fn chunks(padded: bool, chunks: &[(&[u8; 4], &[u8])]) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        for (id, content) in chunks {
            bytes.extend_from_slice(*id);
            bytes.extend_from_slice(&u32::try_from(content.len())?.to_le_bytes());
            bytes.extend_from_slice(content);
            if padded && content.len() % 2 == 1 {
                bytes.push(0);
            }
        }
        Ok(bytes)
    }

    /// The description of mono samples at 8 kHz of this kind (1 is whole numbers,
    /// 3 is floats), in `length` bytes.
    fn format(kind: u16, bits: u16, length: usize) -> Vec<u8> {
        let frame = bits / 8;
        let mut format = [kind.to_le_bytes(), 1_u16.to_le_bytes()].concat();
        format.extend_from_slice(&8_000_u32.to_le_bytes());
        format.extend_from_slice(&(8_000 * u32::from(frame)).to_le_bytes());
        format.extend_from_slice(&frame.to_le_bytes());
        format.extend_from_slice(&bits.to_le_bytes());
        format.resize(length, 0);
        format
    }

    #[test]
    fn what_other_programs_add_to_a_file_does_not_matter() -> TestResult {
        let half = 16_384_i16.to_le_bytes();
        let plain = format(1, 16, 16);
        for padded in [true, false] {
            let bytes = chunks(
                padded,
                &[
                    (b"LIST", b"odd"),
                    (b"fmt ", &plain),
                    (b"note", b"x"),
                    (b"data", &half),
                ],
            )?;
            assert_close(&decode_wav(&bytes, 8_000)?, &[0.25]);
        }
        // Half a sample at the end.
        let bytes = chunks(
            true,
            &[(b"fmt ", &plain), (b"data", &[half[0], half[1], 7])],
        )?;
        assert_close(&decode_wav(&bytes, 8_000)?, &[0.25]);
        // A description that is longer than it has to be.
        let long = 0.5_f32.to_le_bytes();
        for length in [16, 18, 40] {
            let bytes = chunks(true, &[(b"fmt ", &format(3, 32, length)), (b"data", &long)])?;
            assert_close(&decode_wav(&bytes, 8_000)?, &[0.25]);
        }
        let whole = 1_073_741_824_i32.to_le_bytes();
        let bytes = chunks(true, &[(b"fmt ", &format(1, 32, 18)), (b"data", &whole)])?;
        assert_close(&decode_wav(&bytes, 8_000)?, &[0.25]);
        Ok(())
    }

    #[test]
    fn a_recording_that_was_never_finished_is_heard() -> TestResult {
        // The sizes are written last: until then they are zero.
        let half = 16_384_i16.to_le_bytes();
        let plain = format(1, 16, 16);
        let mut bytes = chunks(true, &[(b"fmt ", &plain), (b"data", &[])])?;
        assert!(matches!(decode_wav(&bytes, 8_000), Err(SoundError::Empty)));
        bytes.extend_from_slice(&half);
        assert_close(&decode_wav(&bytes, 8_000)?, &[0.25]);
        // A finished file without a sound is empty, whatever comes after.
        let bytes = chunks(
            true,
            &[(b"fmt ", &plain), (b"data", &[]), (b"LIST", b"text")],
        )?;
        let size = u32::try_from(bytes.len() - 8)?.to_le_bytes();
        let finished = patched(bytes, 4, &size)?;
        assert!(matches!(
            decode_wav(&finished, 8_000),
            Err(SoundError::Empty)
        ));
        Ok(())
    }

    #[test]
    fn a_kind_of_sample_that_does_not_work_is_told_apart_from_a_broken_file() -> TestResult {
        for (kind, bits) in [(3, 64), (1, 64), (2, 16), (6, 8)] {
            let bytes = chunks(
                true,
                &[(b"fmt ", &format(kind, bits, 16)), (b"data", &[0; 8])],
            )?;
            let result = decode_wav(&bytes, 8_000);
            assert!(
                matches!(result, Err(SoundError::Unsupported)),
                "{kind} {bits}"
            );
        }
        // Without the samples or what they are, it is none.
        for lacking in [chunks(true, &[(b"data", &[0; 8])])?, chunks(true, &[])?] {
            let result = decode_wav(&lacking, 8_000);
            assert!(matches!(result, Err(SoundError::Wav(_))));
        }
        Ok(())
    }

    /// A 22.05 kHz file for the property tests, whose errors are already `Error`s.
    fn wav_bytes(channels: u16, samples: &[i32]) -> Result<Vec<u8>, hound::Error> {
        let mut bytes = Cursor::new(Vec::new());
        let mut writer = WavWriter::new(&mut bytes, spec(channels, 22_050, 16, SampleFormat::Int))?;
        for &sample in samples {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(bytes.into_inner())
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..2_048)) {
            let _ = decode_wav(&bytes, 48_000);
        }

        #[test]
        fn a_damaged_valid_file_never_panics(
            channels in 1..=3_u16,
            edits in prop::collection::vec((0..120_usize, any::<u8>()), 1..6),
            target in prop_oneof![Just(8_000_u32), Just(44_100), Just(48_000)],
        ) {
            let samples: Vec<i32> = (0..60).map(|i| i * 500 - 15_000).collect();
            let mut bytes = wav_bytes(channels, &samples)?;
            for (offset, value) in edits {
                if let Some(byte) = bytes.get_mut(offset) {
                    *byte = value;
                }
            }
            if let Ok(sound) = decode_wav(&bytes, target) {
                let limit = usize::try_from(target * MAX_SOUND_SECONDS)?;
                prop_assert!(sound.len() <= limit);
                prop_assert!(sound.iter().all(|sample| sample.is_finite()));
            }
        }
    }
}
