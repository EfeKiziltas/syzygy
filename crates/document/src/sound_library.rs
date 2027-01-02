//! A cache of ready-to-play sounds, so each is made or read only once.
//!
//! Synthesising a cymbal or decoding a WAV file takes a moment, and the
//! sounds are needed again every time the pattern changes. This module is
//! plain logic, with no drawing and no audio device, so it can be tested alone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use syzygy_audio::{Design, Sound, SoundSet, decode_wav};

use crate::files::{ReadError, display_name, read_limited};
use crate::instrument::Voice;
use crate::model::TrackRow;

/// The biggest WAV file that is read, in bytes (50 MB).
///
/// The audio crate only keeps the first ten seconds, but the whole file would
/// be read into memory first, so a huge file is refused before that.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// Loaded files are identified by path and sample rate.
type FileKey = (PathBuf, u32);
/// The length and last change of a file, or `None` when the system cannot
/// tell, such as for a file that is not there.
type Stamp = Option<(u64, Option<SystemTime>)>;

/// What the system tells about a file besides its length and last change:
/// which file on which disk it is, and when anything about it last changed.
/// A program can set the time of the last change back, but not these.
type Identity = Option<(u64, u64, i64, i64)>;

/// How a file looks from outside, to tell later whether it is still the same.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    /// Its length and the time of its last change.
    stamp: Stamp,
    /// What else tells it apart from a file put in its place.
    identity: Identity,
}

/// How the file at `path` looks right now. This does not read the file.
fn look(path: &Path) -> Look {
    let metadata = std::fs::metadata(path).ok();
    Look {
        stamp: metadata
            .as_ref()
            .map(|metadata| (metadata.len(), metadata.modified().ok())),
        identity: metadata.as_ref().map(identity),
    }
}

/// The disk, the number of the file on it, and the time anything about the
/// file last changed, in seconds and nanoseconds.
#[cfg(unix)]
fn identity(metadata: &std::fs::Metadata) -> (u64, u64, i64, i64) {
    use std::os::unix::fs::MetadataExt as _;
    (
        metadata.dev(),
        metadata.ino(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

/// Other systems do not tell these the same way: the length and the time of
/// the last change have to do.
#[cfg(not(unix))]
fn identity(_metadata: &std::fs::Metadata) -> (u64, u64, i64, i64) {
    (0, 0, 0, 0)
}

/// How long after its last change a file's look can still not be trusted.
///
/// A disk writes the time of a change down coarsely, as coarsely as two
/// seconds on some. A file written twice within that time looks the same
/// both times, so a file read this soon after its last change is read again
/// at the next check instead of being trusted.
const UNSETTLED: Duration = Duration::from_secs(3);

/// Whether a file with this look, read at `read_at`, had been left alone long
/// enough for its look to tell a later change.
fn settled(look: &Look, read_at: SystemTime) -> bool {
    let Some((_, changed)) = look.stamp else {
        // Not there: a file that appears always looks different.
        return true;
    };
    changed
        .and_then(|changed| changed.checked_add(UNSETTLED))
        .is_some_and(|trusted_from| trusted_from <= read_at)
}

/// What is known of a file from the moment it was read.
struct Seen {
    /// How the file looked just before it was read.
    look: Look,
    /// When it was read.
    read_at: SystemTime,
}

impl Seen {
    /// A file that looked like `look` just before it was read a moment ago.
    fn just_now(look: Look) -> Self {
        Self {
            look,
            read_at: SystemTime::now(),
        }
    }

    /// Whether a file that looks like `now` is surely still the one that was
    /// read: it looks the same, and that look can be trusted (see
    /// [`UNSETTLED`]). This is the one rule for a loaded file and for a
    /// failure when files are checked.
    fn still_holds(&self, now: &Look) -> bool {
        self.look == *now && settled(&self.look, self.read_at)
    }

    /// Whether a failure can be given again at the time `at` without reading
    /// the file that looks like `now`.
    ///
    /// As [`still_holds`](Self::still_holds), and also while the file's look
    /// can still not be trusted at all: reading it again for every track that
    /// uses it would tell nothing new. Once it could be trusted, it is read
    /// once more.
    fn failure_holds(&self, now: &Look, at: SystemTime) -> bool {
        self.look == *now && (settled(&self.look, self.read_at) || !settled(&self.look, at))
    }
}

/// What becomes of a loaded sound when its file can no longer be loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lost {
    /// It goes: the pattern is opened anew.
    Drop,
    /// It stays, for what is playing it: somebody else asked about the file.
    Keep,
}

/// A sound read from a file.
struct Loaded {
    /// What is known of the file it was read from.
    seen: Seen,
    /// The sound.
    sound: Sound,
    /// Another playback rate has since been decoded from this file.
    superseded: bool,
}

/// Distinct missing designs for one output. No pattern, file or device
/// state crosses the thread boundary.
pub struct Synthesis {
    designs: Vec<Design>,
    rate: u32,
}

/// A finished batch. Only [`Synthesis::run`] can associate buffers with a key.
pub struct Prepared {
    sounds: Vec<(Design, SoundSet)>,
    rate: u32,
}

impl Prepared {
    /// The output rate these buffers were built for.
    #[must_use]
    pub const fn sample_rate(&self) -> u32 {
        self.rate
    }
}

impl Synthesis {
    /// Make the missing sounds without accessing the library.
    #[must_use]
    pub fn run(self) -> Prepared {
        let Self { designs, rate } = self;
        Prepared {
            sounds: designs
                .into_iter()
                .map(|design| (design, design.sounds(rate)))
                .collect(),
            rate,
        }
    }
}

/// Hands out the sounds of tracks, remembering the files it has already read and
/// the sounds it has already made.
///
/// A repeated request returns the very same buffers. That matters beyond speed:
/// the audio thread lets a ringing sound finish only if its track still has
/// the same buffer after a pattern edit.
#[derive(Default)]
pub struct SoundLibrary {
    /// The loaded files, each with how it looked just before it was read.
    files: HashMap<FileKey, Loaded>,
    /// What is known of a file that could not be loaded, and why it could
    /// not, so it is not read again while it stays the same.
    failures: HashMap<FileKey, (Seen, String)>,
    /// The synthesised sounds, each at the sample rate it was made for. There are
    /// at most the pattern's designs and one accepted design per track while a
    /// change waits, for each sample rate. Sound Lab can keep a comparison too.
    made: Vec<(Design, u32, SoundSet)>,
    /// How many times a file was read from the disk.
    reads: usize,
    #[cfg(feature = "test-support")]
    synchronous_builds: usize,
}

fn row_files(rows: &[TrackRow]) -> impl Iterator<Item = &Path> {
    let tracks = rows.iter().filter_map(|row| row.sound.file.as_deref());
    let sounds = rows.iter().flat_map(|row| row.instrument.sounds().iter());
    tracks.chain(sounds.filter_map(|sound| sound.file.as_deref()))
}

/// Rust callers can pass NaN even though the editor and files cannot.
/// Use the synthesiser's limits for a key that would never match itself.
pub(crate) fn sound_key(design: Design) -> Design {
    if design.eq(&design) {
        design
    } else {
        design.settled()
    }
}

impl SoundLibrary {
    /// An empty library.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The sounds of `voice`, at `sample_rate`. A sound file is one sound,
    /// which every strength of stroke then plays.
    ///
    /// # Errors
    ///
    /// For a sound from a file, returns a sentence for the user when the
    /// file is missing, unreadable, bigger than [`MAX_FILE_BYTES`] or not a
    /// usable WAV file. A failure is remembered and returned again without
    /// reading the file, for as long as the file looks the same from outside.
    /// A file that appeared, changed or was replaced is tried again, as is
    /// one passed to [`reread`](Self::reread). So is one that was read too
    /// soon after it was written for its look to be trusted (within three
    /// seconds): once, when that time has passed, and whenever
    /// [`reread_changed`](Self::reread_changed) is asked.
    pub fn sound_for(&mut self, voice: &Voice, sample_rate: u32) -> Result<SoundSet, String> {
        self.resolve(voice, sample_rate, false)
            .map_err(|(_, text)| text)
    }

    /// Keep the failing path with the reason. Playback can use the previous
    /// buffer after a failed refresh, but a WAV needs the current file.
    pub(crate) fn resolve<'a>(
        &mut self,
        voice: &'a Voice,
        sample_rate: u32,
        require_current: bool,
    ) -> Result<SoundSet, (&'a Path, String)> {
        match voice {
            Voice::Own(sound) => Ok(self.own(*sound, sample_rate)),
            Voice::File(path) => self
                .file(path, sample_rate, require_current)
                .map(SoundSet::from)
                .map_err(|text| (path.as_path(), text)),
        }
    }

    fn known(&self, design: Design, sample_rate: u32) -> Option<&SoundSet> {
        self.made.iter().find_map(|(known, rate, set)| {
            (*known == design && *rate == sample_rate).then_some(set)
        })
    }

    /// Can an edit or Undo bypass a busy worker without touching the disk?
    /// A failed file still needs a fresh check before using its stand-in.
    #[must_use]
    pub fn cached(&self, tracks: &crate::arrangement::Tracks, rate: u32) -> bool {
        tracks.voices().iter().all(|(voice, _)| match voice {
            Voice::Own(design) => self.known(*design, rate).is_some(),
            Voice::File(path) => self
                .files
                .keys()
                .any(|(file, at)| file == path && *at == rate),
        })
    }

    /// What still needs synthesising for playback, including stand-ins for
    /// unreadable files. A usable file needs no synthesis. File loading and
    /// failure caching follow the same rules as [`Self::sound_for`].
    pub fn synthesis(
        &mut self,
        tracks: &crate::arrangement::Tracks,
        rate: u32,
    ) -> Option<Synthesis> {
        let mut designs = Vec::new();
        for (voice, stand_in) in tracks.voices() {
            // The stand-in is also the design of a voice without a file.
            // If it is ready, either outcome of a file check can play.
            if self.known(*stand_in, rate).is_some() || designs.contains(stand_in) {
                continue;
            }
            if let Voice::File(path) = voice
                && self.file(path, rate, false).is_ok()
            {
                continue;
            }
            designs.push(*stand_in);
        }
        (!designs.is_empty()).then_some(Synthesis { designs, rate })
    }

    /// Keep just the current tracks and the other side of a comparison.
    /// An export may have populated the cache meanwhile. Preserve that
    /// buffer's identity even if the worker has finished another copy.
    pub fn accept(
        &mut self,
        prepared: Prepared,
        tracks: Option<&crate::arrangement::Tracks>,
        rate: u32,
        comparison: Option<Design>,
    ) {
        if prepared.rate != rate {
            return;
        }
        let comparison = comparison.map(sound_key);
        let voices = tracks.map_or_default(crate::arrangement::Tracks::voices);
        for (design, sounds) in prepared.sounds {
            let wanted =
                comparison == Some(design) || voices.iter().any(|(_, current)| *current == design);
            if wanted && self.known(design, rate).is_none() {
                self.made.push((design, rate, sounds));
            }
        }
    }

    /// The sound that `design` describes, made now or before.
    pub(crate) fn own(&mut self, design: Design, sample_rate: u32) -> SoundSet {
        let design = sound_key(design);
        if let Some(sounds) = self.known(design, sample_rate) {
            return sounds.clone();
        }
        #[cfg(feature = "test-support")]
        {
            self.synchronous_builds += 1;
        }
        let sounds = design.sounds(sample_rate);
        self.made.push((design, sample_rate, sounds.clone()));
        sounds
    }

    /// Reads the file at `path` again now, however it looks, for every rate
    /// it was loaded at, and forgets that it could not be loaded.
    ///
    /// Used when the user picks a file again, which usually means it changed.
    /// A sound that turns out to be the same keeps the very buffer it had, so
    /// what is ringing on any track that uses the file rings on.
    pub fn reread(&mut self, path: &Path) {
        self.failures.retain(|(failed, _), _| failed != path);
        let rates: Vec<u32> = self
            .files
            .keys()
            .filter(|(cached, _)| cached == path)
            .map(|(_, sample_rate)| *sample_rate)
            .collect();
        if !rates.is_empty() {
            self.reread_file(path, &look(path), rates, Lost::Drop);
        }
    }

    /// Reads again every loaded file that may have changed: one that no
    /// longer looks as it did when it was read, or whose look could not be
    /// trusted then (it was read within three seconds of its last change).
    /// Returns whether any sound is, or may be, different now. `lost` says what
    /// becomes of a sound whose file can no longer be loaded.
    ///
    /// A file whose sound turns out to be the same keeps the very buffer it
    /// had, so a sound that is ringing is not cut off: the audio thread lets
    /// one finish only on the same buffer.
    ///
    /// A failure that may no longer be true, by the same rule, is forgotten
    /// and counts as a difference: the next request tries the file again.
    ///
    /// The files are read one at a time, each once, and decoded for every
    /// rate it was loaded at, so that no more than one file is held in memory
    /// as it is on disk. A file that looks the same and can be trusted is not
    /// read. This is not done on every request: playing must not keep looking
    /// at the disk.
    pub fn reread_changed(&mut self, lost: Lost) -> bool {
        self.refresh(lost, |_| true)
    }

    /// Like [`Self::reread_changed`], but leave files kept only for the
    /// previous playback arrangement alone while an edit is pending.
    pub fn refresh_for_export(&mut self, rows: &[TrackRow]) -> bool {
        self.refresh(Lost::Keep, |path| row_files(rows).any(|file| file == path))
    }

    fn refresh(&mut self, lost: Lost, used: impl Fn(&Path) -> bool) -> bool {
        // The files to read again: how each looks now, and the rates it was loaded at.
        let mut stale: HashMap<PathBuf, (Look, Vec<u32>)> = HashMap::new();
        let mut looks: HashMap<&Path, Look> = HashMap::new();
        for ((path, sample_rate), loaded) in &self.files {
            if !used(path) {
                continue;
            }
            let now = looks.entry(path).or_insert_with(|| look(path));
            if !loaded.seen.still_holds(now) {
                let (_, rates) = stale
                    .entry(path.clone())
                    .or_insert_with(|| (now.clone(), Vec::new()));
                rates.push(*sample_rate);
            }
        }
        let failures = self.failures.len();
        self.failures
            .retain(|(path, _), (seen, _)| !used(path) || seen.still_holds(&look(path)));
        let mut different = self.failures.len() != failures;

        for (path, (look, rates)) in stale {
            different |= self.reread_file(&path, &look, rates, lost);
        }
        different
    }

    /// Reads the file at `path`, which looks like `look`, once, and decodes
    /// it for each of the `rates` it was loaded at. Returns whether any of
    /// those sounds is different now. One that is the same keeps its buffer;
    /// one that can no longer be loaded becomes a failure, and `lost` says
    /// whether its sound is kept beside it.
    fn reread_file(&mut self, path: &Path, look: &Look, rates: Vec<u32>, lost: Lost) -> bool {
        self.reads += 1;
        let bytes = Self::read(path);
        let mut different = false;
        for sample_rate in rates {
            let key = (path.to_path_buf(), sample_rate);
            let old = self.files.remove(&key);
            let sound = match &bytes {
                Ok(bytes) => Self::decode(path, bytes, sample_rate),
                Err(failure) => Err(failure.clone()),
            };
            let seen = Seen::just_now(look.clone());
            match sound {
                Ok(sound) => {
                    // Refreshing every rate does not change which one replaced which.
                    let superseded = old.as_ref().is_some_and(|loaded| loaded.superseded);
                    let same = old.filter(|old| old.sound == sound);
                    different |= same.is_none();
                    let sound = same.map_or(sound, |old| old.sound);
                    self.files.insert(
                        key,
                        Loaded {
                            seen,
                            sound,
                            superseded,
                        },
                    );
                }
                Err(failure) => {
                    self.failures.insert(key.clone(), (seen, failure));
                    match old.filter(|_| lost == Lost::Keep) {
                        Some(old) => {
                            self.files.insert(key, old);
                        }
                        None => different = true,
                    }
                }
            }
        }
        different
    }

    /// Keep the export rate and the last usable playback buffer per file.
    /// A cached export or an unselected sound tells us nothing about whether
    /// the file can be read again on a return to the previous device.
    pub fn retain_rates(&mut self, playback: u32, export: u32) {
        let needed = |rate: u32| rate == playback || rate == export;
        self.made.retain(|(_, rate, _)| needed(*rate));
        self.failures.retain(|(_, rate), _| needed(*rate));
        self.files
            .retain(|(_, rate), loaded| needed(*rate) || !loaded.superseded);
    }

    /// Drops every cached file, failure and made sound that no row uses any more.
    ///
    /// Without this the cache would only grow: each WAV is up to 10 seconds of
    /// audio (about 2 MB), and opening pattern files that name different
    /// sounds, or picking many files, would keep every one of them for the whole
    /// session.
    ///
    /// Every sound of an instrument in the pattern counts as used, so that going
    /// from one to another gives back the very same buffers.
    pub fn retain_used(&mut self, rows: &[TrackRow]) {
        self.retain(rows, None, &[]);
    }

    /// Keep a single comparison sound too, so switching back to it needs
    /// no synthesis. The most recent edit replaces the old comparison.
    pub fn retain_used_with(
        &mut self,
        rows: &[TrackRow],
        comparison: Option<Design>,
        accepted: Option<&crate::arrangement::Tracks>,
    ) {
        self.retain(
            rows,
            comparison,
            accepted.map_or(&[], |tracks| tracks.voices()),
        );
    }

    /// Keep the last accepted voices until their replacements reach the queue.
    /// Undo can then give a still-ringing track its original buffer back.
    pub fn retain_playback(
        &mut self,
        rows: &[TrackRow],
        accepted: Option<&crate::arrangement::Tracks>,
    ) {
        self.retain_used_with(rows, None, accepted);
    }

    fn retain(
        &mut self,
        rows: &[TrackRow],
        comparison: Option<Design>,
        accepted: &[(Voice, Design)],
    ) {
        let comparison = comparison.map(sound_key);
        let sounds = || rows.iter().flat_map(|row| row.instrument.sounds().iter());
        let playing = accepted.iter().filter_map(|(voice, _)| match voice {
            Voice::File(path) => Some(path.as_path()),
            Voice::Own(_) => None,
        });
        let files: Vec<&Path> = row_files(rows).chain(playing).collect();
        self.files
            .retain(|(cached, _), _| files.contains(&cached.as_path()));
        self.failures
            .retain(|(failed, _), _| files.contains(&failed.as_path()));
        // Those of sounds with a file too: they stand in while it is not there.
        self.made.retain(|(known, _, _)| {
            comparison == Some(*known)
                || sounds().any(|sound| sound_key(sound.design) == *known)
                || accepted.iter().any(|(_, design)| design == known)
        });
    }

    /// How many decoded files are cached (one per file and sample rate).
    #[must_use]
    pub fn cached_files(&self) -> usize {
        self.files.len()
    }

    /// Cache misses built by the caller instead of a preparation job.
    #[cfg(feature = "test-support")]
    #[must_use]
    pub fn synchronous_builds(&self) -> usize {
        self.synchronous_builds
    }

    /// How many times a file was read from the disk so far.
    #[must_use]
    pub fn reads(&self) -> usize {
        self.reads
    }

    /// The sound of the file at `path`, from the cache or from the disk.
    fn file(
        &mut self,
        path: &Path,
        sample_rate: u32,
        require_current: bool,
    ) -> Result<Sound, String> {
        let key = (path.to_path_buf(), sample_rate);
        if require_current && let Some((_, failure)) = self.failures.get(&key) {
            return Err(failure.clone());
        }
        if let Some(loaded) = self.files.get(&key) {
            return Ok(Arc::clone(&loaded.sound));
        }
        // Taken before the file is read, so a change during the read is noticed next time.
        let look = look(path);
        if let Some((seen, failure)) = self.failures.get(&key)
            && seen.failure_holds(&look, SystemTime::now())
        {
            return Err(failure.clone());
        }
        self.reads += 1;
        let seen = Seen::just_now(look);
        match Self::read(path).and_then(|bytes| Self::decode(path, &bytes, sample_rate)) {
            Ok(sound) => {
                self.failures.remove(&key);
                // Only a successful playback read can retire a previous rate.
                // Export reads must leave even a disconnected device's sound alone.
                if !require_current {
                    for ((source, _), old) in &mut self.files {
                        if source == path {
                            old.superseded = true;
                        }
                    }
                }
                let loaded = Loaded {
                    seen,
                    sound: Arc::clone(&sound),
                    superseded: false,
                };
                self.files.insert(key, loaded);
                Ok(sound)
            }
            Err(failure) => {
                self.failures.insert(key, (seen, failure.clone()));
                Err(failure)
            }
        }
    }

    /// Reads the file at `path`, unless it is too big.
    fn read(path: &Path) -> Result<Vec<u8>, String> {
        let name = display_name(path);
        // Not `std::fs::read`: the path may come from a pattern file and name a
        // device or a pipe, which would never end or never open.
        read_limited(path, MAX_FILE_BYTES).map_err(|error| match error {
            ReadError::TooBig { size, .. } => format!(
                "{name} is too big ({} MB); the limit is {} MB",
                size / (1024 * 1024),
                MAX_FILE_BYTES / (1024 * 1024)
            ),
            other => format!("could not read {name}: {other}"),
        })
    }

    /// Checks and decodes the content of the WAV file at `path` for `sample_rate`.
    fn decode(path: &Path, bytes: &[u8], sample_rate: u32) -> Result<Sound, String> {
        decode_wav(bytes, sample_rate)
            .map(Arc::from)
            .map_err(|error| format!("could not use {}: {error}", display_name(path)))
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use hound::{SampleFormat, WavSpec, WavWriter};

    use super::*;
    use crate::instrument::kit::Kit;
    use crate::model::{SoundChoice, StepChoice};
    use syzygy_engine::Instrument;

    type TestResult = Result<(), Box<dyn Error>>;

    /// A short mono 16-bit WAV file at 22,050 Hz in `directory`.
    fn write_wav(directory: &Path, name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let path = directory.join(name);
        write_samples(&path, &[0, 8_000, -8_000, 16_000])?;
        Ok(path)
    }

    /// Writes a mono 16-bit WAV file at 22,050 Hz with these samples.
    fn write_samples(path: &Path, samples: &[i16]) -> TestResult {
        let spec = WavSpec {
            channels: 1,
            sample_rate: 22_050,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(path, spec)?;
        for &sample in samples {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(())
    }

    fn row_with(sound: SoundChoice) -> Result<TrackRow, Box<dyn Error>> {
        let mut row = TrackRow::from_notation(Instrument::Snare, "X", StepChoice::Quarter)
            .ok_or("bad notation")?;
        row.sound = sound;
        Ok(row)
    }

    #[test]
    fn synthesis_only_prepares_distinct_misses_still_needed_at_this_rate() -> TestResult {
        use crate::arrangement::{Snapshot, arrange};
        use crate::fixtures::sixteenths;
        let mut model = sixteenths(&[(Instrument::Ride, "X"), (Instrument::Ride, "x")]);
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        let mut library = SoundLibrary::new();
        let work = library.synthesis(tracks, 8000).ok_or("missing work")?;
        assert_eq!(work.designs.len(), 1);
        library.accept(work.run(), Some(tracks), 16000, None);
        assert_eq!(library.made, []);
        let work = library.synthesis(tracks, 8000).ok_or("wrong rate cached")?;
        model.set_sound(0, SoundChoice::builtin(1));
        model.set_sound(1, SoundChoice::builtin(1));
        library.accept(
            work.run(),
            Some(Snapshot::of(&model).playback().tracks),
            8000,
            None,
        );
        assert_eq!(library.made, []);
        let work = library
            .synthesis(tracks, 8000)
            .ok_or("obsolete sound cached")?;
        let (mix, _) = arrange(&wanted, &mut library, 8000);
        library.accept(work.run(), Some(tracks), 8000, None);
        assert_eq!(library.made.len(), 1);
        assert!(library.synthesis(tracks, 8000).is_none());
        assert!(library.synthesis(tracks, 16000).is_some());
        assert!(
            mix.sound(0)
                .ok_or("ride")?
                .is_same(&library.own(tracks.voices().first().ok_or("voice")?.1, 8000))
        );
        Ok(())
    }

    #[test]
    fn a_late_comparison_only_keeps_the_other_side_at_its_own_rate() -> TestResult {
        use crate::arrangement::Snapshot;
        use crate::fixtures::{row, sixteenths};
        let model = sixteenths(&[(Instrument::Ride, "X"), (Instrument::Kick, "x")]);
        let wanted = Snapshot::of(&model);
        let mut library = SoundLibrary::new();
        let other = row(&model, 0)?.stand_in();
        for rate in [16000, 8000] {
            let work = library
                .synthesis(wanted.playback().tracks, 8000)
                .ok_or("no work")?;
            library.accept(work.run(), None, rate, Some(other));
            assert_eq!(library.made.len(), usize::from(rate == 8000));
        }
        assert!(library.known(other, 8000).is_some());
        Ok(())
    }

    #[test]
    fn a_partial_edit_reuses_the_finished_buffers_for_surviving_voices() -> TestResult {
        use crate::arrangement::{Snapshot, arrange};
        use crate::fixtures::sixteenths;
        use Instrument::{Kick, Ride, Snare};
        let mut model = sixteenths(&[(Ride, "X"), (Kick, "x"), (Ride, "X"), (Snare, "g")]);
        let wanted = Snapshot::of(&model);
        let mut library = SoundLibrary::new();
        let batch = library
            .synthesis(wanted.playback().tracks, 8000)
            .ok_or("no work")?
            .run();
        assert_eq!(batch.sounds.len(), 3);
        model.set_sound(1, SoundChoice::builtin(1));
        let current = Snapshot::of(&model);
        let tracks = current.playback().tracks;
        let old = batch.sounds.clone();
        library.accept(batch, Some(tracks), 8000, None);
        assert_eq!(library.made.len(), 2);
        assert!(!library.cached(tracks, 8000));
        let replacement = library.synthesis(tracks, 8000).ok_or("no replacement")?;
        assert_eq!(
            replacement.designs,
            [crate::fixtures::row(&model, 1)?.stand_in()]
        );
        library.accept(replacement.run(), Some(tracks), 8000, None);
        assert!(library.cached(tracks, 8000));
        let (mix, _) = arrange(&current, &mut library, 8000);
        for (original, index) in [(0, 0), (0, 2), (2, 3)] {
            assert!(
                old.get(original)
                    .ok_or("no original")?
                    .1
                    .is_same(mix.sound(index).ok_or("no sound")?)
            );
        }
        Ok(())
    }

    #[test]
    fn only_a_failed_file_needs_a_synthesised_stand_in() -> TestResult {
        use crate::arrangement::{Snapshot, arrange};
        use crate::fixtures::{row_mut, sixteenths};
        let folder = tempfile::tempdir()?;
        let mut model = sixteenths(&[(Instrument::Kick, "X"), (Instrument::Snare, "x")]);
        let file = write_wav(folder.path(), "kick.wav")?;
        row_mut(&mut model, 0)?.sound = SoundChoice::file(file);
        let snare = row_mut(&mut model, 1)?;
        snare.sound = SoundChoice::file(folder.path().join("gone.wav"));
        let design = snare.stand_in();
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        let mut library = SoundLibrary::new();
        assert!(!library.cached(tracks, 8000));
        let work = library.synthesis(tracks, 8000).ok_or("no stand-in")?;
        assert_eq!(work.designs, [design]);
        library.accept(work.run(), Some(tracks), 8000, None);
        assert!(library.synthesis(tracks, 8000).is_none());
        let (mix, problems) = arrange(&wanted, &mut library, 8000);
        assert_eq!(problems.len(), 1);
        assert_eq!(mix.sound(1), Some(&design.sounds(8000)));
        assert_eq!(library.reads(), 2);
        Ok(())
    }

    #[test]
    fn a_sound_of_the_kit_is_made_once_and_forgotten_when_no_track_has_it() -> TestResult {
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::builtin(1))?;
        let sound = library.sound_for(&row.voice(), 48_000)?;
        let fat = Kit::shipped().sounds(Instrument::Snare).get(1).design;
        assert_eq!(sound, fat.sounds(48_000));
        // One sound does not stand for another.
        let other = row_with(SoundChoice::builtin(0))?;
        assert_ne!(sound, library.sound_for(&other.voice(), 48_000)?);
        // A track that plays another one of its sounds may go back to this one.
        library.retain_used(&[row_with(SoundChoice::builtin(0))?]);
        assert!(sound.is_same(&library.sound_for(&row.voice(), 48_000)?));
        library.retain_used(&[]);
        assert!(!sound.is_same(&library.sound_for(&row.voice(), 48_000)?));
        Ok(())
    }

    #[test]
    fn refreshing_a_sample_does_not_revive_obsolete_output_rates() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let voice = Voice::File(path.clone());
        let mut library = SoundLibrary::new();
        for rate in [44_100, 96_000, 192_000] {
            let sound = library.sound_for(&voice, rate)?;
            library.reread(&path);
            library.retain_rates(rate, 48_000);
            assert_eq!(library.cached_files(), 1);
            assert!(sound.is_same(&library.sound_for(&voice, rate)?));
        }
        Ok(())
    }

    #[test]
    fn a_file_is_read_once_and_resampled() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path.clone()))?;
        let first = library.sound_for(&row.voice(), 44_100)?;
        let second = library.sound_for(&row.voice(), 44_100)?;
        assert!(first.is_same(&second));
        // 4 samples at 22,050 Hz become about 8 at 44,100 Hz.
        assert!(first.frames().abs_diff(8) <= 1, "{}", first.frames());

        // Another rate is another sound.
        let other = library.sound_for(&row.voice(), 48_000)?;
        assert!(!first.is_same(&other));

        // A file that is picked again is read again, at every rate, in one
        // reading. It is the same, so the very same buffers stay.
        let reads = library.reads();
        library.reread(&path);
        assert_eq!(library.reads(), reads + 1);
        assert!(first.is_same(&library.sound_for(&row.voice(), 44_100)?));
        assert!(other.is_same(&library.sound_for(&row.voice(), 48_000)?));

        // Another take in the file, picked again: other sounds.
        write_samples(&path, &[700, -700, 700, -700])?;
        library.reread(&path);
        assert_eq!(library.reads(), reads + 2);
        assert_ne!(first, library.sound_for(&row.voice(), 44_100)?);
        assert_ne!(other, library.sound_for(&row.voice(), 48_000)?);
        assert_eq!(library.reads(), reads + 2);
        Ok(())
    }

    #[test]
    fn a_missing_file_is_an_error() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(directory.path().join("nothing.wav")))?;
        let message = library
            .sound_for(&row.voice(), 48_000)
            .err()
            .ok_or("it loaded")?;
        assert!(
            message.starts_with("could not read nothing.wav"),
            "{message}"
        );
        Ok(())
    }

    #[test]
    fn a_file_that_is_not_a_wav_is_an_error() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("notes.wav");
        std::fs::write(&path, b"just some text")?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path))?;
        let message = library
            .sound_for(&row.voice(), 48_000)
            .err()
            .ok_or("it loaded")?;
        assert!(message.starts_with("could not use notes.wav"), "{message}");
        Ok(())
    }

    /// Writes a file at `path` that is as long as the one [`write_wav`] makes
    /// but is not a WAV file, and gives it the time `changed`.
    fn write_bad(path: &Path, changed: SystemTime) -> TestResult {
        let length =
            std::fs::metadata(write_wav(path.parent().ok_or("no folder")?, "length.wav")?)?.len();
        std::fs::write(path, vec![b'x'; usize::try_from(length)?])?;
        set_changed(path, changed)
    }

    /// Sets the time of the last change of the file at `path`.
    fn set_changed(path: &Path, changed: SystemTime) -> TestResult {
        std::fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(changed)?;
        Ok(())
    }

    #[test]
    fn a_failure_is_not_read_again_while_the_file_looks_the_same() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hit.wav");
        let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        write_bad(&path, changed)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path.clone()))?;
        let first = library
            .sound_for(&row.voice(), 48_000)
            .err()
            .ok_or("it loaded")?;
        assert_eq!(library.reads(), 1);

        assert_eq!(
            library.sound_for(&row.voice(), 48_000).err(),
            Some(first.clone())
        );
        // A row that still uses the file keeps the failure.
        library.retain_used(std::slice::from_ref(&row));
        assert_eq!(
            library.sound_for(&row.voice(), 48_000).err(),
            Some(first.clone())
        );
        assert_eq!(library.reads(), 1);

        // Another rate has not tried it yet.
        assert_eq!(
            library.sound_for(&row.voice(), 44_100).err(),
            Some(first.clone())
        );
        assert_eq!(library.reads(), 2);

        // Only the time differs now: it is tried again, and is as bad.
        set_changed(&path, changed + Duration::from_secs(60))?;
        assert_eq!(library.sound_for(&row.voice(), 48_000).err(), Some(first));
        assert_eq!(library.reads(), 3);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_bad_file_replaced_by_a_good_one_that_looks_alike_is_tried_again() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hit.wav");
        let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        write_bad(&path, changed)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path.clone()))?;
        assert!(library.sound_for(&row.voice(), 44_100).is_err());
        assert!(library.sound_for(&row.voice(), 48_000).is_err());

        // A good file of the same length and time is moved into its place.
        let take = write_wav(directory.path(), "take.wav")?;
        set_changed(&take, changed)?;
        assert_eq!(look(&take).stamp, look(&path).stamp);
        std::fs::rename(&take, &path)?;
        assert!(library.sound_for(&row.voice(), 44_100).is_ok());
        assert!(library.sound_for(&row.voice(), 48_000).is_ok());
        Ok(())
    }

    #[test]
    fn a_file_that_appears_or_changes_is_tried_again_at_every_rate() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hit.wav");
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path.clone()))?;

        // Missing, then there.
        assert!(library.sound_for(&row.voice(), 44_100).is_err());
        write_wav(directory.path(), "hit.wav")?;
        assert!(library.sound_for(&row.voice(), 48_000).is_ok());
        assert!(library.sound_for(&row.voice(), 44_100).is_ok());

        // Bad when it is picked again, then replaced by a file of another length.
        std::fs::write(&path, b"just some text")?;
        library.reread(&path);
        assert!(library.sound_for(&row.voice(), 44_100).is_err());
        write_wav(directory.path(), "hit.wav")?;
        assert!(library.sound_for(&row.voice(), 44_100).is_ok());
        Ok(())
    }

    #[test]
    fn a_failure_is_dropped_when_the_file_is_forgotten_or_unused() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hit.wav");
        let changed = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        write_bad(&path, changed)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path.clone()))?;
        let drop_failure: [fn(&mut SoundLibrary, &Path); 2] =
            [SoundLibrary::reread, |library, _| library.retain_used(&[])];

        for drop_it in drop_failure {
            assert!(library.sound_for(&row.voice(), 48_000).is_err());
            let reads = library.reads();
            assert!(library.sound_for(&row.voice(), 48_000).is_err());
            assert_eq!(library.reads(), reads);
            drop_it(&mut library, &path);
            assert!(library.sound_for(&row.voice(), 48_000).is_err());
            assert_eq!(library.reads(), reads + 1);
        }
        Ok(())
    }

    #[test]
    fn a_replaced_file_is_read_again_once_for_every_rate() -> TestResult {
        let loaded = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        // The new take is longer with the same time, or as long with another time.
        let replacements: [(&[i16], SystemTime); 2] = [
            (&[500, -500, 500, -500, 500, -500], loaded),
            (&[500, -500, 500, -500], loaded + Duration::from_secs(60)),
        ];
        for (samples, changed) in replacements {
            let directory = tempfile::tempdir()?;
            let path = write_wav(directory.path(), "hit.wav")?;
            set_changed(&path, loaded)?;
            let other = write_wav(directory.path(), "other.wav")?;
            set_changed(&other, loaded)?;
            let row = row_with(SoundChoice::file(path.clone()))?;
            let kept = row_with(SoundChoice::file(other))?;
            let mut library = SoundLibrary::new();
            let old_low = library.sound_for(&row.voice(), 44_100)?;
            let old_high = library.sound_for(&row.voice(), 48_000)?;
            let unchanged = library.sound_for(&kept.voice(), 48_000)?;
            assert!(!library.reread_changed(Lost::Drop));
            assert_eq!(library.reads(), 3);
            assert!(old_low.is_same(&library.sound_for(&row.voice(), 44_100)?));

            write_samples(&path, samples)?;
            set_changed(&path, changed)?;
            // Nothing is looked at until asked.
            assert!(old_low.is_same(&library.sound_for(&row.voice(), 44_100)?));
            // A rate first asked for now reads the new file, and is up to date.
            let late = library.sound_for(&row.voice(), 22_050)?;
            assert_eq!(library.reads(), 4);

            // One reading of the file serves both rates that are out of date.
            assert!(library.reread_changed(Lost::Drop));
            assert_eq!(library.reads(), 5);
            assert_ne!(old_low, library.sound_for(&row.voice(), 44_100)?);
            assert_ne!(old_high, library.sound_for(&row.voice(), 48_000)?);
            assert!(late.is_same(&library.sound_for(&row.voice(), 22_050)?));
            assert!(unchanged.is_same(&library.sound_for(&kept.voice(), 48_000)?));
            assert!(!library.reread_changed(Lost::Drop));
            assert_eq!(library.reads(), 5);
        }
        Ok(())
    }

    #[test]
    fn a_file_that_can_no_longer_be_loaded_becomes_a_failure() -> TestResult {
        let loaded = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        set_changed(&path, loaded)?;
        let row = row_with(SoundChoice::file(path.clone()))?;
        let mut library = SoundLibrary::new();
        library.sound_for(&row.voice(), 44_100)?;
        library.sound_for(&row.voice(), 48_000)?;

        // Not a WAV file any more: both rates fail, from one reading.
        write_bad(&path, loaded + Duration::from_secs(60))?;
        assert!(library.reread_changed(Lost::Drop));
        assert_eq!(library.cached_files(), 0);
        let reads = library.reads();
        assert_eq!(reads, 3);
        for rate in [44_100, 48_000] {
            let message = library
                .sound_for(&row.voice(), rate)
                .err()
                .ok_or("it loaded")?;
            assert!(message.starts_with("could not use hit.wav"), "{message}");
        }
        assert_eq!(library.reads(), reads);
        // There is nothing loaded to look at again.
        assert!(!library.reread_changed(Lost::Drop));

        // Good again, then gone.
        write_wav(directory.path(), "hit.wav")?;
        set_changed(&path, loaded)?;
        library.sound_for(&row.voice(), 48_000)?;
        std::fs::remove_file(&path)?;
        assert!(library.reread_changed(Lost::Drop));
        let message = library
            .sound_for(&row.voice(), 48_000)
            .err()
            .ok_or("it loaded")?;
        assert!(message.starts_with("could not read hit.wav"), "{message}");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_file_put_in_place_with_the_same_length_and_time_is_noticed() -> TestResult {
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        set_changed(&path, old)?;
        let row = row_with(SoundChoice::file(path.clone()))?;
        let mut library = SoundLibrary::new();
        let first = library.sound_for(&row.voice(), 48_000)?;
        assert!(!library.reread_changed(Lost::Drop));

        // Another take of the same length, given the same time, is moved into place.
        let take = directory.path().join("take.wav");
        write_samples(&take, &[500, -500, 500, -500])?;
        set_changed(&take, old)?;
        assert_eq!(look(&take).stamp, look(&path).stamp);
        std::fs::rename(&take, &path)?;
        assert!(library.reread_changed(Lost::Drop));
        assert_ne!(first, library.sound_for(&row.voice(), 48_000)?);

        // The same file written again, with its time set back: also noticed.
        let second = library.sound_for(&row.voice(), 48_000)?;
        assert!(!library.reread_changed(Lost::Drop));
        // Some systems note the time of a change only every few milliseconds.
        std::thread::sleep(Duration::from_millis(50));
        write_samples(&path, &[900, -900, 900, -900])?;
        set_changed(&path, old)?;
        assert!(library.reread_changed(Lost::Drop));
        assert_ne!(second, library.sound_for(&row.voice(), 48_000)?);
        Ok(())
    }

    #[test]
    fn a_file_read_right_after_it_was_written_is_read_again_and_keeps_its_buffer() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let row = row_with(SoundChoice::file(path.clone()))?;
        let mut library = SoundLibrary::new();

        // Written just now: a second writing in the same moment would look
        // the same, so the look is not trusted and the file is read again.
        // It is the same, so nothing changed and the very same buffer stays.
        let fresh = library.sound_for(&row.voice(), 48_000)?;
        assert_eq!(library.reads(), 1);
        assert!(!library.reread_changed(Lost::Drop));
        assert_eq!(library.reads(), 2);
        assert!(fresh.is_same(&library.sound_for(&row.voice(), 48_000)?));
        // As long as it was read that soon after it was written.
        assert!(!library.reread_changed(Lost::Drop));
        assert_eq!(library.reads(), 3);

        // Read once it has been left alone for long enough: trusted from then on.
        set_changed(&path, SystemTime::now() - UNSETTLED)?;
        assert!(!library.reread_changed(Lost::Drop));
        assert_eq!(library.reads(), 4);
        assert!(!library.reread_changed(Lost::Drop));
        assert_eq!(library.reads(), 4);
        assert!(fresh.is_same(&library.sound_for(&row.voice(), 48_000)?));
        Ok(())
    }

    #[test]
    fn only_a_look_that_can_be_trusted_and_is_the_same_still_holds() {
        let now = SystemTime::now();
        let at = |changed| Look {
            stamp: Some((4, changed)),
            identity: Some((1, 2, 3, 4)),
        };
        // No time, or too soon after the last change: not trusted.
        assert!(!settled(&at(None), now));
        assert!(!settled(&at(Some(now)), now));
        assert!(settled(&at(Some(now - UNSETTLED)), now));
        // A file that is not there: one that appears always looks different.
        let missing = Look {
            stamp: None,
            identity: None,
        };
        assert!(settled(&missing, now));

        let old = at(Some(now - UNSETTLED));
        let trusted = Seen {
            look: old.clone(),
            read_at: now,
        };
        assert!(trusted.still_holds(&old));
        assert!(trusted.failure_holds(&old, now));
        // Another file in its place, with the same length and time.
        let moved = Look {
            identity: Some((1, 9, 3, 4)),
            ..old.clone()
        };
        assert!(!trusted.still_holds(&moved));
        assert!(!trusted.failure_holds(&moved, now));
        assert!(!trusted.still_holds(&missing));

        // Read a second after it was written: not trusted when files are
        // checked. A failure is given again until the look could be trusted,
        // and from then on the file is read once more.
        let second = Duration::from_secs(1);
        let fresh = at(Some(now - second));
        let doubtful = Seen {
            look: fresh.clone(),
            read_at: now,
        };
        assert!(!doubtful.still_holds(&fresh));
        assert!(doubtful.failure_holds(&fresh, now + second));
        assert!(!doubtful.failure_holds(&fresh, now + UNSETTLED));
        assert!(!doubtful.failure_holds(&moved, now + second));
    }

    #[test]
    fn a_bad_file_written_just_now_is_read_once_for_all_who_ask() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hit.wav");
        std::fs::write(&path, b"just some text")?;
        let row = row_with(SoundChoice::file(path))?;
        let mut library = SoundLibrary::new();
        for _ in 0..3 {
            assert!(library.sound_for(&row.voice(), 48_000).is_err());
        }
        assert_eq!(library.reads(), 1);

        // A check of the files does not trust it, and has it tried again.
        assert!(library.reread_changed(Lost::Drop));
        for _ in 0..3 {
            assert!(library.sound_for(&row.voice(), 48_000).is_err());
        }
        assert_eq!(library.reads(), 2);
        Ok(())
    }

    #[test]
    fn a_sound_whose_file_is_gone_can_be_kept_with_the_reason() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let row = row_with(SoundChoice::file(path.clone()))?;
        let mut library = SoundLibrary::new();
        let before = library.sound_for(&row.voice(), 48_000)?;
        assert_eq!(
            library.resolve(&row.voice(), 48_000, true),
            Ok(before.clone())
        );
        std::fs::remove_file(&path)?;
        // Nothing that is heard is different, but the file is not there.
        assert!(!library.reread_changed(Lost::Keep));
        let model = crate::model::Model {
            rows: vec![row.clone()],
            ..crate::model::Model::default()
        };
        let wanted = crate::arrangement::Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        assert!(library.cached(tracks, 48_000));
        assert!(library.synthesis(tracks, 48_000).is_none());
        assert!(library.sound_for(&row.voice(), 48_000)?.is_same(&before));
        let voice = row.voice();
        let (failed_path, failure) = library
            .resolve(&voice, 48_000, true)
            .err()
            .ok_or("no reason")?;
        assert_eq!(failed_path, path);
        assert!(failure.contains("hit.wav"), "{failure}");
        let kit = row_with(SoundChoice::builtin(0))?;
        assert!(library.resolve(&kit.voice(), 48_000, true).is_ok());
        // For a pattern that is opened anew it is gone.
        assert!(library.reread_changed(Lost::Drop));
        assert!(library.sound_for(&row.voice(), 48_000).is_err());
        Ok(())
    }

    #[test]
    fn a_missing_file_that_comes_back_is_news_at_the_next_check() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("hit.wav");
        let row = row_with(SoundChoice::file(path))?;
        let mut library = SoundLibrary::new();
        assert!(library.sound_for(&row.voice(), 44_100).is_err());
        // Still missing: nothing is new, and nothing is read.
        assert!(!library.reread_changed(Lost::Drop));
        assert!(library.sound_for(&row.voice(), 44_100).is_err());
        assert_eq!(library.reads(), 1);

        write_wav(directory.path(), "hit.wav")?;
        assert!(library.reread_changed(Lost::Drop));
        assert!(library.sound_for(&row.voice(), 44_100).is_ok());
        // It is read again, being so new, and is the same: nothing more to tell.
        assert!(!library.reread_changed(Lost::Drop));
        Ok(())
    }

    #[test]
    fn a_file_over_the_size_cap_is_refused_before_it_is_read() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("huge.wav");
        // A sparse file: it claims to be one byte over the cap without using the disk.
        let file = std::fs::File::create(&path)?;
        file.set_len(MAX_FILE_BYTES + 1)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path))?;
        let message = library
            .sound_for(&row.voice(), 48_000)
            .err()
            .ok_or("it loaded")?;
        assert!(message.contains("huge.wav is too big"), "{message}");
        assert!(message.contains("50 MB"), "{message}");
        Ok(())
    }

    #[test]
    fn a_file_at_the_size_cap_is_read() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("edge.wav");
        let file = std::fs::File::create(&path)?;
        file.set_len(MAX_FILE_BYTES)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::file(path))?;
        // It is read and then rejected for not being a WAV file, not for its size.
        let message = library
            .sound_for(&row.voice(), 48_000)
            .err()
            .ok_or("it loaded")?;
        assert!(message.starts_with("could not use edge.wav"), "{message}");
        Ok(())
    }

    #[test]
    fn every_sound_of_an_instrument_keeps_its_buffer_while_another_plays() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let mut made = crate::fixtures::shaker()?;
        made.sounds.add_like(0);
        made.sounds.get_mut(1).design = Kit::shipped().start(Instrument::Tom);
        made.sounds.add_file(path, 0);
        let mut row = row_with(SoundChoice::builtin(0))?;
        row.set_instrument(Arc::new(made));
        let mut library = SoundLibrary::new();
        let mut first = Vec::new();
        for place in 0..3 {
            row.sound = SoundChoice::builtin(place);
            first.push(library.sound_for(&row.voice(), 8_000)?);
            library.retain_used(std::slice::from_ref(&row));
        }
        for (place, sounds) in first.iter().enumerate() {
            row.sound = SoundChoice::builtin(place);
            assert!(
                sounds.is_same(&library.sound_for(&row.voice(), 8_000)?),
                "{place}"
            );
        }
        assert_eq!(library.reads(), 1);
        // The one that stands in for the file is that of its own knobs.
        assert_eq!(Some(&library.own(row.stand_in(), 8_000)), first.first());
        assert!(library.resolve(&row.voice(), 8_000, true).is_ok());
        Ok(())
    }

    #[test]
    fn a_refused_edit_keeps_only_the_requested_and_accepted_voices() -> TestResult {
        use crate::arrangement::Snapshot;
        let dir = tempfile::tempdir()?;
        let mut library = SoundLibrary::new();
        let mut model = crate::fixtures::four_tracks();
        let accepted_file = write_wav(dir.path(), "playing.wav")?;
        model.set_sound(0, SoundChoice::file(accepted_file));
        let snapshot = Snapshot::of(&model);
        let tracks = snapshot.playback().tracks;
        let mut heard = Vec::new();
        for (voice, _) in tracks.voices() {
            heard.push(library.sound_for(voice, 8000)?);
        }
        let mut row = row_with(SoundChoice::builtin(0))?;
        for name in ["first.wav", "second.wav", "third.wav"] {
            row.sound = SoundChoice::file(write_wav(dir.path(), name)?);
            library.sound_for(&row.voice(), 8000)?;
            library.retain_playback(std::slice::from_ref(&row), Some(tracks));
            assert_eq!(library.cached_files(), 2);
        }
        for ((voice, _), original) in tracks.voices().iter().zip(heard) {
            assert!(library.sound_for(voice, 8000)?.is_same(&original));
        }
        assert_eq!(library.reads(), 4);
        library.retain_used(&[]);
        assert_eq!(library.cached_files(), 0);
        assert_eq!(library.made, []);
        Ok(())
    }

    #[test]
    fn what_stands_in_for_the_file_of_a_sound_is_made_once() -> TestResult {
        let mut made = crate::fixtures::shaker()?;
        made.sounds.get_mut(0).file = Some(PathBuf::from("/nothing.wav"));
        let mut row = row_with(SoundChoice::builtin(0))?;
        row.set_instrument(Arc::new(made));
        let mut library = SoundLibrary::new();
        library.own(row.stand_in(), 8_000);
        library.retain_used(std::slice::from_ref(&row));
        assert_eq!(library.made.len(), 1);
        Ok(())
    }

    #[test]
    fn a_made_sound_is_made_once_and_forgotten_with_its_last_track() -> Result<(), Box<dyn Error>> {
        let mut library = SoundLibrary::new();
        let mut row = row_with(SoundChoice::builtin(0))?;
        row.set_instrument(Arc::new(crate::fixtures::shaker()?));
        let first = library.sound_for(&row.voice(), 8_000)?;
        let again = library.sound_for(&row.voice(), 8_000)?;
        assert_eq!(first, again);
        assert!(Arc::ptr_eq(
            first.of(syzygy_engine::Step::Accent),
            again.of(syzygy_engine::Step::Accent)
        ));
        let other_rate = library.sound_for(&row.voice(), 16_000)?;
        assert_ne!(first, other_rate);
        assert_eq!(library.made.len(), 2);
        // It stands in for a file that is not there, so it stays then.
        row.sound = SoundChoice::file(PathBuf::from("/nothing.wav"));
        assert_eq!(library.own(row.stand_in(), 8_000), first);
        library.retain_used(std::slice::from_ref(&row));
        assert_eq!(library.made.len(), 2);
        library.retain_rates(8_000, 48_000);
        assert_eq!(library.made.len(), 1);
        assert_eq!(library.own(row.stand_in(), 8_000), first);
        row.set_instrument(syzygy_engine::Instrument::Kick);
        library.retain_used(&[row]);
        assert_eq!(library.made.len(), 0);
        Ok(())
    }

    #[test]
    fn a_refused_export_neither_makes_a_substitute_nor_reads_later_files() -> TestResult {
        use crate::exports::{Refusal, WavFile};
        let folder = tempfile::tempdir()?;
        let gone = folder.path().join("gone.wav");
        let later = write_wav(folder.path(), "later.wav")?;
        let mut model = crate::fixtures::four_tracks();
        model.set_sound(0, SoundChoice::file(gone.clone()));
        model.set_sound(1, SoundChoice::file(later));
        let mut library = SoundLibrary::new();
        assert!(matches!(WavFile::of(&model, &mut library),
            Err(Refusal::Sound(problem)) if problem.file == Some(gone)));
        assert_eq!(library.reads(), 1);
        assert_eq!(library.made, []);
        Ok(())
    }
}
