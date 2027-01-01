//! The sounds of the kit, which are made in the sound lab like those of any other
//! instrument.
//!
//! They are in `assets/kit.json` in the source code, by the id of their instrument.
//! What else there is to say of an instrument of the kit (its name, its MIDI key and
//! its colour) is in the code, as saved patterns and the starter groove go by it.

use std::path::Path;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use syzygy_audio::{Design, Drum, Flaw};
use syzygy_engine::{Articulation, Instrument};
use thiserror::Error;

use super::file::SoundsDto;
use super::{MadeSound, Name, SoundChecks, SoundList};
use crate::files::{ReadError, lock_changes, read_limited, write_atomically};

/// The biggest file that is read, in bytes. A sound takes about 300.
const MAX_BYTES: u64 = 1024 * 1024;
/// The kit that this app is built with.
const SHIPPED: &str = include_str!("../../assets/kit.json");
/// Where it is in the source code, for the sound lab, which writes it.
pub const KIT_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/kit.json");

/// The sounds of each instrument of the kit.
///
/// A saved pattern has a sound by its place in the list. So a new one goes at the
/// end, and none is ever taken out: [`Kit::keep`] sees to that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "KitFile")]
pub struct Kit(KitFile);

/// The slots in the file, before checking that each stroke is on its instrument.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KitFile {
    kick: SoundsDto,
    snare: SoundsDto,
    hi_hat: SoundsDto,
    ride: SoundsDto,
    cowbell: SoundsDto,
    tom: SoundsDto,
}

/// One sound in the kit. The menus pass its place, just as a track does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Preset {
    /// Whose name and MIDI note a new instrument takes.
    pub instrument: Instrument,
    variant: usize,
}

impl Preset {
    /// Where to start when only the instrument is known.
    #[must_use]
    pub const fn first(instrument: Instrument) -> Self {
        Self {
            instrument,
            variant: 0,
        }
    }

    /// The place of the sound within its instrument.
    #[must_use]
    pub const fn variant(self) -> usize {
        self.variant
    }

    /// The sound as it is in the open kit.
    #[must_use]
    pub fn sound(self, kit: &Kit) -> &MadeSound {
        kit.sounds(self.instrument).get(self.variant)
    }
}

/// Why a kit cannot be read or written.
#[derive(Debug, Error)]
pub enum KitError {
    /// The file could not be read.
    #[error("could not read the kit: {0}")]
    Read(#[from] ReadError),
    /// The file could not be written.
    #[error("could not write the kit: {0}")]
    Write(#[from] std::io::Error),
    /// The file is not a kit.
    #[error("not a kit: {0}")]
    Json(#[from] serde_json::Error),
    /// Every user would get a sound that is not good enough.
    #[error("not saved: {0} {1}")]
    Flawed(Name, Flaw),
    /// A sound would lose its playing technique, file or MIDI note.
    #[error("{0} needs a {1} stroke with its usual note and no WAV file")]
    Stroke(Name, Instrument),
    /// The names differ but the presets would sound identical.
    #[error("{0} and {1} have the same sound. Change the knobs or keep just one")]
    Duplicate(Name, Name),
    /// The same button label would describe two different presets.
    #[error("Two sounds would be called {0}. Choose a different name")]
    Ambiguous(String),
    /// The file has other sounds of this instrument than were shown here.
    #[error(
        "not saved: the {0} was changed elsewhere: compare the two, and save again if this one is to stay"
    )]
    Changed(Instrument),
    /// Saved patterns would play another sound, or none.
    #[error(
        "not saved: {0} is not in its place any more, and saved patterns go by that. A new sound goes at the end"
    )]
    Moved(String),
}

impl SoundsDto {
    /// One plain sound, as a list is never empty.
    fn plain(instrument: Instrument) -> Self {
        Self(SoundList::from(MadeSound {
            key: instrument.key(),
            articulation: Some(instrument.default_stroke()),
            name: Name::free("Main", |_| false),
            use_preset_name: true,
            // Shipped presets are still being decoded here. A plain short
            // drum lets playback continue if that file was damaged.
            design: Design::Drum(Drum {
                pitch_hz: 120.0,
                seconds: 0.3,
                click: 0.6,
                level: 0.8,
                ..Drum::default()
            }),
            file: None,
        }))
    }
}

impl Default for Kit {
    fn default() -> Self {
        Self(KitFile {
            kick: SoundsDto::plain(Instrument::Kick),
            snare: SoundsDto::plain(Instrument::Snare),
            hi_hat: SoundsDto::plain(Instrument::HiHat),
            ride: SoundsDto::plain(Instrument::Ride),
            cowbell: SoundsDto::plain(Instrument::Cowbell),
            tom: SoundsDto::plain(Instrument::Tom),
        })
    }
}

impl TryFrom<KitFile> for Kit {
    type Error = KitError;

    fn try_from(file: KitFile) -> Result<Self, KitError> {
        let kit = Self(file);
        for instrument in Instrument::ALL {
            check_slots(instrument, kit.sounds(instrument))?;
        }
        Ok(kit)
    }
}

impl Kit {
    /// The kit that this app is built with.
    #[must_use]
    pub fn shipped() -> &'static Self {
        // A test sees to it that it can be read.
        static KIT: LazyLock<Kit> =
            LazyLock::new(|| Kit::from_json(SHIPPED.as_bytes()).unwrap_or_default());
        &KIT
    }

    /// The kit in `file`.
    ///
    /// # Errors
    ///
    /// Returns a [`KitError`] if the file cannot be read or is not a kit.
    pub fn open(file: &Path) -> Result<Self, KitError> {
        Self::from_json(&read_limited(file, MAX_BYTES)?)
    }

    fn from_json(text: &[u8]) -> Result<Self, KitError> {
        Self::try_from(serde_json::from_slice::<KitFile>(text)?)
    }

    fn to_json(&self) -> Result<String, KitError> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    /// The sounds of `instrument`.
    #[must_use]
    pub const fn sounds(&self, instrument: Instrument) -> &SoundList {
        let SoundsDto(sounds) = match instrument {
            Instrument::Kick => &self.0.kick,
            Instrument::Snare => &self.0.snare,
            Instrument::HiHat => &self.0.hi_hat,
            Instrument::Ride => &self.0.ride,
            Instrument::Cowbell => &self.0.cowbell,
            Instrument::Tom => &self.0.tom,
        };
        sounds
    }

    /// All its sounds in menu order, including any added in the sound lab.
    pub fn presets(&self, instrument: Instrument) -> impl Iterator<Item = Preset> {
        (0..self.sounds(instrument).count()).map(move |variant| Preset {
            instrument,
            variant,
        })
    }

    /// The first sound that plays this stroke, if the kit has one.
    #[must_use]
    pub fn preset(&self, stroke: Articulation) -> Option<Preset> {
        self.presets(stroke.info().instrument)
            .find(|preset| preset.sound(self).articulation == Some(stroke))
    }

    /// The default sound when only the instrument is known.
    #[must_use]
    pub fn start(&self, instrument: Instrument) -> Design {
        Preset::first(instrument).sound(self).design
    }

    const fn sounds_mut(&mut self, instrument: Instrument) -> &mut SoundList {
        let SoundsDto(sounds) = match instrument {
            Instrument::Kick => &mut self.0.kick,
            Instrument::Snare => &mut self.0.snare,
            Instrument::HiHat => &mut self.0.hi_hat,
            Instrument::Ride => &mut self.0.ride,
            Instrument::Cowbell => &mut self.0.cowbell,
            Instrument::Tom => &mut self.0.tom,
        };
        sounds
    }

    /// Makes `sounds` those of `instrument`, in `file` first. The other instruments
    /// become what they are in there by now.
    ///
    /// # Errors
    ///
    /// Returns a [`KitError`] if a sound has a [`Flaw`], if one that is in the file is
    /// not in its place any more, or if the file cannot be read or written. It stays
    /// as it was then. So does the file if another window changed the same instrument
    /// there; this kit then becomes what the file has, to decide by.
    pub fn keep(
        &mut self,
        file: &Path,
        instrument: Instrument,
        sounds: &SoundList,
    ) -> Result<(), KitError> {
        self.keep_with_checks(file, instrument, sounds, &mut SoundChecks::default())
    }

    /// Like [`Self::keep`], reusing successful sound checks between edits.
    /// A change to a knob or the design kind always requires a new check.
    ///
    /// # Errors
    ///
    /// As for [`Self::keep`]. Every write checks the slots and the file again.
    pub fn keep_with_checks(
        &mut self,
        file: &Path,
        instrument: Instrument,
        sounds: &SoundList,
        checks: &mut SoundChecks,
    ) -> Result<(), KitError> {
        let original = self.sounds(instrument);
        for (place, old) in original.iter().enumerate() {
            let new = sounds.get(place);
            if place > sounds.last() || new.name != old.name || new.articulation != old.articulation
            {
                return Err(KitError::Moved(old.name.to_string()));
            }
        }
        let mut next = sounds.clone();
        next.settle();
        // The kit defines the preset names. Only personal instruments
        // can opt out of following them, so the kit file omits this flag.
        for sound in next.iter_mut() {
            sound.use_preset_name = true;
        }
        check_slots(instrument, &next)?;
        if let Some((name, flaw)) = checks.flaw(&next) {
            return Err(KitError::Flawed(name.clone(), flaw));
        }
        // Do the expensive listening checks before taking the lock.
        let _writer = lock_changes(file)?;
        let mut kit = Self::open(file)?;
        let there = kit.sounds(instrument);
        if there != &next && there != original {
            *self = kit;
            return Err(KitError::Changed(instrument));
        }
        *kit.sounds_mut(instrument) = next;
        write_atomically(file, kit.to_json()?.as_bytes())?;
        *self = kit;
        Ok(())
    }
}

/// Shared by the reader and the lab. Only made instruments can override a
/// stroke's note, use a WAV or be left without a playing technique.
fn check_slots(instrument: Instrument, sounds: &SoundList) -> Result<(), KitError> {
    let mut labels = Vec::with_capacity(sounds.count());
    for (place, sound) in sounds.iter().enumerate() {
        let fits = sound.articulation.is_some_and(|stroke| {
            let info = stroke.info();
            info.instrument == instrument && info.key == sound.key
        });
        if !fits || sound.file.is_some() {
            return Err(KitError::Stroke(sound.name.clone(), instrument));
        }
        if let Some(same) = sounds
            .iter()
            .take(place)
            .find(|other| other.design == sound.design)
        {
            return Err(KitError::Duplicate(same.name.clone(), sound.name.clone()));
        }
        let label = sound.kit_label();
        if labels.contains(&label) {
            return Err(KitError::Ambiguous(label.into_owned()));
        }
        labels.push(label);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use syzygy_engine::Step;

    use super::*;
    use crate::fixtures::knob;

    #[test]
    fn the_kit_that_comes_with_the_app_can_be_read_and_is_good() -> Result<(), Box<dyn Error>> {
        let kit = Kit::from_json(SHIPPED.as_bytes())?;
        assert_eq!(*Kit::shipped(), kit);
        assert_eq!(Kit::open(Path::new(KIT_FILE))?, kit);
        for instrument in Instrument::ALL {
            let sounds = kit.sounds(instrument);
            assert_eq!(sounds.flaw(), None, "{instrument}");
            // A file of this machine would be nowhere on the next.
            assert!(sounds.iter().all(|sound| sound.file.is_none()));
            // Two that sound the same would be one too many.
            let heard: Vec<_> = sounds.iter().map(|sound| sound.design).collect();
            for (place, design) in heard.iter().enumerate() {
                assert!(!heard.iter().skip(place + 1).any(|other| other == design));
            }
        }
        Ok(())
    }

    #[test]
    fn every_stroke_is_playable_and_the_kit_orders_are_stable() -> Result<(), Box<dyn Error>> {
        use Articulation::{
            Cowbell, HatBellClosed, HatBellHalfOpen, HatBellOpen, HatBowClosed, HatBowHalfOpen,
            HatBowOpen, HatEdgeClosed, HatEdgeHalfOpen, HatEdgeOpen, HatPedal, HatSplash, Kick,
            RideBell, RideBow, RideEdge, SnareCentre, SnareCrossStick, SnareEdge, SnareRim,
            SnareRimshot, TomHighCentre, TomHighEdge, TomLowCentre, TomLowEdge, TomMidCentre,
            TomMidEdge,
        };
        let kit = Kit::shipped();
        // A lab addition may follow the sounds used by existing patterns.
        // Inserting, renaming or moving one would change a saved choice.
        let original = |instrument, slots: &[(&str, Articulation, u8)]| {
            let actual: Vec<_> = kit
                .sounds(instrument)
                .iter()
                .map(|s| (s.name.as_str(), s.articulation, s.key.number()))
                .collect();
            let wanted: Vec<_> = slots
                .iter()
                .map(|&(name, stroke, note)| (name, Some(stroke), note))
                .collect();
            assert!(actual.starts_with(&wanted), "{instrument}: {actual:?}");
        };
        original(
            Instrument::Kick,
            &[
                ("Deep", Kick, 36),
                ("Punchy", Kick, 36),
                ("Tight", Kick, 36),
            ],
        );
        original(
            Instrument::Snare,
            &[
                ("Crack", SnareCentre, 38),
                ("Fat", SnareCentre, 38),
                ("Rim", SnareRim, 38),
                ("Rimshot", SnareRimshot, 38),
                ("Edge", SnareEdge, 38),
                ("Cross-stick", SnareCrossStick, 37),
            ],
        );
        original(
            Instrument::HiHat,
            &[
                ("Closed", HatBowClosed, 42),
                ("Half-open", HatBowHalfOpen, 46),
                ("Open", HatBowOpen, 46),
                ("Edge closed", HatEdgeClosed, 42),
                ("Edge half-open", HatEdgeHalfOpen, 46),
                ("Edge open", HatEdgeOpen, 46),
                ("Bell closed", HatBellClosed, 42),
                ("Bell half-open", HatBellHalfOpen, 46),
                ("Bell open", HatBellOpen, 46),
                ("Chick", HatPedal, 44),
                ("Splash", HatSplash, 46),
            ],
        );
        original(
            Instrument::Ride,
            &[
                ("Bright", RideBow, 51),
                ("Dark", RideBow, 51),
                ("Wash", RideBow, 51),
                ("Clear", RideBell, 53),
                ("Low", RideBell, 53),
                ("Ping", RideBell, 53),
                ("Crash", RideEdge, 51),
            ],
        );
        original(
            Instrument::Cowbell,
            &[
                ("Medium", Cowbell, 56),
                ("Low", Cowbell, 56),
                ("High", Cowbell, 56),
            ],
        );
        original(
            Instrument::Tom,
            &[
                ("Low", TomLowCentre, 45),
                ("Mid", TomMidCentre, 47),
                ("High", TomHighCentre, 50),
                ("Low edge", TomLowEdge, 45),
                ("Mid edge", TomMidEdge, 47),
                ("High edge", TomHighEdge, 50),
            ],
        );
        for instrument in Instrument::ALL {
            assert_eq!(
                kit.sounds(instrument).get(0).articulation,
                Some(instrument.default_stroke())
            );
        }
        for stroke in Articulation::ALL {
            let preset = kit.preset(stroke).ok_or("missing preset")?;
            assert_eq!(preset.sound(kit).articulation, Some(stroke));
        }
        Ok(())
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|sample| sample * sample).sum()
    }

    fn brightness(samples: &[f32]) -> f32 {
        let differences = samples
            .array_windows()
            .map(|[a, b]| (a - b).powi(2))
            .sum::<f32>();
        differences / energy(samples)
    }

    #[test]
    fn a_crack_has_more_top_than_a_fat_snare_and_the_rim_dies_sooner() {
        let snares = Kit::shipped().sounds(Instrument::Snare);
        let [crack, fat, rim] = [0, 1, 2].map(|i| snares.get(i).design.sounds(48_000));
        for step in Step::strengths() {
            let [crack, fat, rim] = [&crack, &fat, &rim].map(|set| set.of(step));
            let bite = |x: &[f32]| brightness(x.get(..1_920).unwrap_or_default());
            assert!(bite(crack) > bite(fat), "{step:?}");
            assert!(rim.len() * 2 < crack.len().min(fat.len()), "{step:?}");
        }
    }

    #[test]
    fn each_start_is_still_playable_on_a_low_rate_device() {
        for instrument in Instrument::ALL {
            let design = Kit::shipped().start(instrument);
            assert_eq!(design, design.settled());
            for rate in [0, 8_000] {
                let sounds = design.sounds(rate);
                for step in Step::strengths() {
                    let samples = sounds.of(step);
                    assert!(samples.iter().all(|sample| sample.abs() <= 1.0));
                    if rate > 0 {
                        assert!(
                            samples.iter().any(|sample| sample.abs() > 0.1),
                            "{instrument}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_file_has_each_instrument_by_the_id_that_patterns_use() -> Result<(), Box<dyn Error>> {
        let file: serde_json::Value = serde_json::from_str(SHIPPED)?;
        for instrument in Instrument::ALL {
            let first = file.get(instrument.id()).and_then(|sounds| sounds.get(0));
            let name = first.and_then(|sound| sound.get("name"));
            let sound = Kit::shipped().sounds(instrument).get(0);
            assert_eq!(name, Some(&sound.name.as_str().into()), "{instrument}");
        }
        Ok(())
    }

    /// Two crossings of zero per cycle for a pure tone.
    fn crossings(sound: &[f32]) -> usize {
        sound
            .array_windows()
            .filter(|[a, b]| (*a < 0.0) != (*b < 0.0))
            .count()
    }

    #[test]
    fn what_a_sound_is_called_is_how_it_sounds() {
        let accents = |instrument, first| {
            [first, first + 1, first + 2].map(|place| {
                let design = Kit::shipped().sounds(instrument).get(place).design;
                design.sounds(48_000).of(Step::Accent).clone()
            })
        };
        let [closed, half_open, open] = accents(Instrument::HiHat, 0).map(|sound| sound.len());
        assert!(closed * 2 < half_open && half_open * 2 < open);
        assert!(open > closed * 4, "{open} and {closed}");
        // The more often a sound goes through zero, the higher it is.
        let high = |instrument, first| {
            accents(instrument, first).map(|sound| crossings(&sound) * 48_000 / sound.len())
        };
        let [clear, low, ping] = high(Instrument::Ride, 3);
        assert!(low < clear && clear < ping, "{low} {clear} {ping}");
        let [deep, punchy, tight] = high(Instrument::Kick, 0);
        assert!(deep < punchy && deep < tight, "{deep} {punchy} {tight}");
        let [low, mid, top] = high(Instrument::Tom, 0);
        assert!(low < mid && mid < top, "{low} {mid} {top}");
        let [medium, low, high] = high(Instrument::Cowbell, 0);
        assert!(low < medium && medium < high, "{low} {medium} {high}");
    }

    #[test]
    fn a_tom_edge_keeps_the_same_tuning_with_a_brighter_ring() -> Result<(), Box<dyn Error>> {
        use Articulation::{
            TomHighCentre, TomHighEdge, TomLowCentre, TomLowEdge, TomMidCentre, TomMidEdge,
        };

        let kit = Kit::shipped();
        for (middle, edge) in [
            (TomLowCentre, TomLowEdge),
            (TomMidCentre, TomMidEdge),
            (TomHighCentre, TomHighEdge),
        ] {
            let centre = kit.preset(middle).ok_or("no centre")?.sound(kit).design;
            let rim = kit.preset(edge).ok_or("no edge")?.sound(kit).design;
            assert!(
                matches!((centre, rim), (Design::Drum(head), Design::Drum(side))
                    if head.pitch_hz.to_bits() == side.pitch_hz.to_bits()),
                "{middle:?} and {edge:?} should be the same drum"
            );
            for rate in [44_100, 48_000] {
                let [centre, rim] = [centre, rim].map(|d| d.sounds(rate));
                let after_stick = usize::try_from(rate / 20)?;
                for step in Step::strengths() {
                    let [round, bright] = [&centre, &rim]
                        .map(|s| brightness(s.of(step).get(after_stick..).unwrap_or_default()));
                    assert!(bright > round, "{middle:?} {step:?} {rate}");
                }
            }
        }
        Ok(())
    }

    #[test]
    fn the_edge_of_a_closed_hat_splashes_longer_than_the_tip_on_the_bow()
    -> Result<(), Box<dyn Error>> {
        let kit = Kit::shipped();
        let bow = kit
            .preset(Articulation::HatBowClosed)
            .ok_or("no bow")?
            .sound(kit);
        let edge = kit
            .preset(Articulation::HatEdgeClosed)
            .ok_or("no edge")?
            .sound(kit);
        for rate in [44_100, 48_000] {
            let [bow, edge] = [bow, edge].map(|s| s.design.sounds(rate));
            let after_stick = usize::try_from(rate / 40)?;
            for step in Step::strengths() {
                let [tip, splash] = [&bow, &edge].map(|s| {
                    let hit = s.of(step);
                    energy(hit.get(after_stick..).unwrap_or_default()) / energy(hit)
                });
                // More than 3 dB of separation after the first 25 ms.
                assert!(splash > 2.0 * tip, "{rate} {step:?} {tip} {splash}");
            }
        }
        Ok(())
    }

    #[test]
    fn the_balance_of_ride_and_pedal_survives_a_change_of_output_rate() -> Result<(), Box<dyn Error>>
    {
        let kit = Kit::shipped();
        let ride = kit.preset(Articulation::RideBow).ok_or("no bow")?;
        let pedal = kit.preset(Articulation::HatPedal).ok_or("no pedal")?;
        let balance = |rate| {
            let [stick, foot] = [ride, pedal].map(|preset| preset.sound(kit).design.sounds(rate));
            move |step| 10.0 * (energy(stick.of(step)) / energy(foot.of(step))).log10()
        };
        let reference = balance(48_000);
        for rate in [44_100, 88_200, 96_000, 176_400, 192_000] {
            let at_rate = balance(rate);
            for step in Step::strengths() {
                let change = at_rate(step) - reference(step);
                assert!(
                    change.abs() < 1.5,
                    "{step:?} at {rate} Hz changed the balance by {change} dB"
                );
            }
        }
        Ok(())
    }

    /// What is still ringing from all earlier strokes over one sixteenth.
    fn rolling_wash(tail: &[f32], sixteenth: usize) -> Vec<f32> {
        let mut wash = vec![0.0; sixteenth];
        for previous in tail.chunks(sixteenth) {
            for (sum, sample) in wash.iter_mut().zip(previous) {
                *sum += sample;
            }
        }
        wash
    }

    #[test]
    fn repeated_sixteenths_on_the_ride_do_not_build_up_a_whistle() -> Result<(), Box<dyn Error>> {
        // At 140 bpm each sixteenth is exactly 4,725 samples at 44.1 kHz.
        const SIXTEENTH: usize = 44_100 * 60 / (140 * 4);
        let rides = Kit::shipped().sounds(Instrument::Ride);
        for sound in rides
            .iter()
            .filter(|s| s.articulation == Some(Articulation::RideBow))
        {
            let set = sound.design.sounds(44_100);
            for step in Step::strengths() {
                let tail = set.of(step).get(SIXTEENTH..).ok_or("no wash")?;
                let wash = rolling_wash(tail, SIXTEENTH);
                // Allow up to 3 dB of reinforcement over the separate tails.
                let gain = energy(&wash) / energy(tail);
                assert!(gain < 2.0, "{} {step:?} {gain}", sound.name);
            }
        }
        Ok(())
    }

    #[test]
    fn a_single_pitch_cannot_take_over_the_bright_ride_at_practice_tempos()
    -> Result<(), Box<dyn Error>> {
        let bright = Kit::shipped()
            .sounds(Instrument::Ride)
            .get(0)
            .design
            .sounds(44_100);
        // Around 140 and 188 bpm, 2,679 and 1,704 Hz respectively locked
        // to the pulse even when the total energy of the wash stayed level.
        for (frames, cycles) in [(4_725, 287.0), (3_519, 136.0)] {
            let length = f64::from(u32::try_from(frames)?);
            let turn = std::f64::consts::TAU * cycles / length;
            for step in Step::strengths() {
                let tail = bright.of(step).get(frames..).ok_or("no wash")?;
                let wash = rolling_wash(tail, frames);
                // Project onto both phases of the tone to measure its energy.
                let (mut x, mut y) = (0.0, 0.0);
                for (i, &sample) in (0_u32..).zip(&wash) {
                    let (sin, cos) = (turn * f64::from(i)).sin_cos();
                    x += f64::from(sample) * cos;
                    y += f64::from(sample) * sin;
                }
                let share = 2.0 * (x * x + y * y) / (length * f64::from(energy(&wash)));
                assert!(share < 0.25, "{frames} {step:?} {share}");
            }
        }
        Ok(())
    }

    #[test]
    fn the_ride_settles_into_a_lower_wash_after_the_stick_lands() -> Result<(), Box<dyn Error>> {
        let rides = Kit::shipped().sounds(Instrument::Ride);
        for rate in [44_100, 48_000] {
            let quarter = usize::try_from(rate / 4)?;
            let contact = usize::try_from(rate / 50)?;
            let [bright, dark, wash] = [0, 1, 2].map(|i| rides.get(i).design.sounds(rate));
            for step in Step::strengths() {
                let [
                    (high, bright_tail, tip),
                    (low, dark_tail, dark_tip),
                    (_, wash_tail, soft),
                ] = [&bright, &dark, &wash].map(|set| {
                    let sound = set.of(step);
                    let total = energy(sound);
                    let stick = energy(sound.get(..contact).unwrap_or_default()) / total;
                    // A quarter of a second after the stroke the short ping is over.
                    let tail = sound.get(quarter..).unwrap_or_default();
                    let share = energy(tail) / total;
                    let turns = crossings(tail.get(..quarter).unwrap_or_default());
                    assert!(share > 0.03, "{step:?} {share}");
                    // The wash still has pitch, below the hiss of a 7 kHz band.
                    assert!((1..3_500).contains(&turns), "{step:?} {turns}");
                    (turns, share, stick)
                });
                assert!(low < high, "{step:?}");
                assert!(wash_tail > bright_tail.max(dark_tail), "{step:?}");
                // Both timekeeping sounds put at least a fifth of the energy
                // into the first 20 ms, even on ghost strokes.
                assert!(
                    tip.min(dark_tip) > 0.2 && soft < tip.min(dark_tip),
                    "{step:?} {rate}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn there_is_a_sound_for_each_instrument_even_without_a_file() {
        let kit = Kit::default();
        for instrument in Instrument::ALL {
            assert_eq!(kit.sounds(instrument).flaw(), None, "{instrument}");
        }
    }

    /// A copy of the kit in a folder of its own.
    fn copy() -> Result<(tempfile::TempDir, std::path::PathBuf), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("kit.json");
        std::fs::write(&file, SHIPPED)?;
        Ok((folder, file))
    }

    /// Leave space to add a sound even when a shipped instrument is full.
    fn one_each() -> Result<(tempfile::TempDir, std::path::PathBuf, Kit), Box<dyn Error>> {
        let (folder, file) = copy()?;
        let mut kit = Kit::shipped().clone();
        for instrument in Instrument::ALL {
            let first = kit.sounds(instrument).get(0).clone();
            *kit.sounds_mut(instrument) = SoundList::from(first);
        }
        std::fs::write(&file, kit.to_json()?)?;
        Ok((folder, file, kit))
    }

    #[test]
    fn a_kit_save_keeps_preset_naming_in_step_with_the_file() -> Result<(), Box<dyn Error>> {
        let (_folder, file) = copy()?;
        let mut kit = Kit::open(&file)?;
        let mut kicks = kit.sounds(Instrument::Kick).clone();
        let mut checks = SoundChecks::default();
        for place in 0..kicks.count() {
            kicks.get_mut(place).use_preset_name = false;
        }
        kit.keep_with_checks(&file, Instrument::Kick, &kicks, &mut checks)?;
        assert!(
            kit.sounds(Instrument::Kick)
                .iter()
                .all(|sound| sound.use_preset_name)
        );
        assert_eq!(kit, Kit::open(&file)?);

        // A subsequent knob edit must not look like a second writer.
        *knob(&mut kicks.get_mut(0).design, "pitch_hz")? += 1.0;
        kit.keep_with_checks(&file, Instrument::Kick, &kicks, &mut checks)?;
        assert_eq!(
            kit.sounds(Instrument::Kick).get(0).design,
            kicks.get(0).design
        );
        assert_eq!(kit, Kit::open(&file)?);
        Ok(())
    }

    #[test]
    fn a_duplicate_after_the_knobs_are_limited_must_not_break_the_kit() -> Result<(), Box<dyn Error>>
    {
        let (_folder, file, mut kit) = one_each()?;
        let before = kit.clone();
        let mut kicks = kit.sounds(Instrument::Kick).clone();
        *knob(&mut kicks.get_mut(0).design, "level")? = 1.0;
        let place = kicks.add_like(0).ok_or("no spare slot")?;
        *knob(&mut kicks.get_mut(place).design, "level")? = 1.1;
        assert_ne!(kicks.get(0).design, kicks.get(place).design);
        assert!(matches!(
            kit.keep(&file, Instrument::Kick, &kicks),
            Err(KitError::Duplicate(..))
        ));
        assert_eq!(kit, before);
        assert_eq!(std::fs::read_to_string(&file)?, before.to_json()?);
        assert_eq!(Kit::open(&file)?, kit);
        *knob(&mut kicks.get_mut(place).design, "pitch_hz")? += 1.0;
        kit.keep(&file, Instrument::Kick, &kicks)?;
        assert_eq!(Kit::open(&file)?, kit);
        Ok(())
    }

    #[test]
    fn kit_buttons_must_be_distinguishable_after_the_zone_is_shown() -> Result<(), Box<dyn Error>> {
        let (_folder, file, mut kit) = one_each()?;
        let before = kit.clone();
        let mut hats = kit.sounds(Instrument::HiHat).clone();
        let added = hats.add_like(0).ok_or("no room")?;
        let other = kit.sounds(Instrument::Ride).get(0).design;
        hats.get_mut(added).design = other;
        hats.get_mut(added).name = Name::new("Bow")?;
        assert_eq!(hats.get(added).kit_label(), hats.get(0).kit_label());
        let error = kit
            .keep(&file, Instrument::HiHat, &hats)
            .err()
            .ok_or("same label twice")?;
        assert!(error.to_string().contains("Bow · Closed"));
        assert_eq!(std::fs::read_to_string(&file)?, before.to_json()?);
        Ok(())
    }

    #[test]
    fn the_lab_refuses_a_second_identical_sound_before_touching_the_file()
    -> Result<(), Box<dyn Error>> {
        let (_folder, file) = copy()?;
        let mut kit = Kit::open(&file)?;
        let ride = Instrument::Ride;
        let mut sounds = kit.sounds(ride).clone();
        sounds.get_mut(0).design = sounds.get(1).design;
        let message = kit
            .keep(&file, ride, &sounds)
            .err()
            .ok_or("duplicate saved")?
            .to_string();
        assert!(
            message.contains("Bright") && message.contains("Dark"),
            "{message}"
        );
        assert_eq!(kit, *Kit::shipped());
        assert_eq!(std::fs::read_to_string(&file)?, SHIPPED);
        Ok(())
    }

    #[test]
    fn a_kit_cannot_save_a_missing_or_misplaced_stroke_a_note_override_or_a_file()
    -> Result<(), Box<dyn Error>> {
        let (_folder, file) = copy()?;
        let mut kit = Kit::open(&file)?;
        for fault in 0..4 {
            let mut sounds = kit.sounds(Instrument::Kick).clone();
            let sound = sounds.get_mut(1);
            match fault {
                0 => sound.articulation = None,
                1 => {
                    sound.articulation = Some(syzygy_engine::Articulation::RideBow);
                    sound.key = Instrument::Ride.key();
                }
                2 => sound.key = Instrument::Snare.key(),
                _ => sound.file = Some("/a.wav".into()),
            }
            assert!(
                kit.keep(&file, Instrument::Kick, &sounds).is_err(),
                "fault {fault}"
            );
            assert_eq!(kit, *Kit::shipped());
            assert_eq!(std::fs::read_to_string(&file)?, SHIPPED);
        }
        Ok(())
    }

    #[test]
    fn a_kit_on_disk_needs_valid_strokes_in_the_right_place() -> Result<(), Box<dyn Error>> {
        for (field, problem) in [
            ("", "needs a stroke"),
            (r#""articulation": "not_real","#, "unknown stroke"),
            (r#""articulation": "hat_pedal","#, "needs a Kick stroke"),
            (
                r#""articulation": "kick", "file": "my.wav","#,
                "cannot override",
            ),
            (
                r#""articulation": "kick", "midi_key": 37,"#,
                "cannot override",
            ),
        ] {
            let bad = SHIPPED.replacen(r#""articulation": "kick","#, field, 1);
            let error = Kit::from_json(bad.as_bytes()).err().ok_or("kit accepted")?;
            assert!(error.to_string().contains(problem), "{error}");
            assert!(serde_json::from_str::<Kit>(&bad).is_err(), "{field}");
        }
        Ok(())
    }

    #[test]
    fn the_lab_keeps_the_stroke_even_when_two_strokes_share_a_note() -> Result<(), Box<dyn Error>> {
        let (_folder, file) = copy()?;
        let mut kit = Kit::open(&file)?;
        let mut sounds = kit.sounds(Instrument::Snare).clone();
        sounds.get_mut(0).articulation = Some(Articulation::SnareRimshot);
        assert!(matches!(
            kit.keep(&file, Instrument::Snare, &sounds),
            Err(KitError::Moved(_))
        ));
        assert_eq!(std::fs::read_to_string(&file)?, SHIPPED);
        Ok(())
    }

    #[test]
    fn each_instrument_is_saved_in_its_own_place() -> Result<(), Box<dyn Error>> {
        for instrument in Instrument::ALL {
            let (_folder, file, mut kit) = one_each()?;
            let before = kit.clone();
            let mut sounds = kit.sounds(instrument).clone();
            let added = sounds.add_like(0).ok_or("no room")?;
            *knob(&mut sounds.get_mut(added).design, "level")? *= 0.99;
            kit.keep(&file, instrument, &sounds)?;
            assert_eq!(Kit::open(&file)?, kit);
            assert!(std::fs::read_to_string(&file)?.ends_with("}\n"));
            for other in Instrument::ALL {
                let expected = if other == instrument {
                    &sounds
                } else {
                    before.sounds(other)
                };
                assert_eq!(kit.sounds(other), expected, "{other} after {instrument}");
            }
        }
        Ok(())
    }

    #[test]
    fn what_was_saved_elsewhere_meanwhile_stays() -> Result<(), Box<dyn Error>> {
        let (_folder, file) = copy()?;
        let [mut one, mut other] = [Kit::open(&file)?, Kit::open(&file)?];
        let tom = SoundList::from(MadeSound {
            name: Name::new("Tom")?,
            ..Kit::shipped().sounds(Instrument::Tom).get(0).clone()
        });
        let mut kicks = one.sounds(Instrument::Kick).clone();
        kicks.get_mut(0).design = tom.get(0).design;
        one.keep(&file, Instrument::Kick, &kicks)?;
        let mut snares = other.sounds(Instrument::Snare).clone();
        snares.get_mut(0).design = tom.get(0).design;
        other.keep(&file, Instrument::Snare, &snares)?;
        assert_eq!(other.sounds(Instrument::Kick), &kicks);
        assert_eq!(Kit::open(&file)?, other);
        Ok(())
    }

    #[test]
    fn another_writer_can_finish_before_a_kit_save_is_retried() -> Result<(), Box<dyn Error>> {
        let (folder, file, mut kit) = one_each()?;
        let mut sounds = kit.sounds(Instrument::Ride).clone();
        sounds.get_mut(0).design = Kit::shipped().sounds(Instrument::Ride).get(1).design;
        let writer = std::fs::File::create(folder.path().join(".kit.json.lock"))?;
        writer.try_lock()?;
        let busy = kit.keep(&file, Instrument::Ride, &sounds);
        assert!(
            matches!(busy, Err(KitError::Write(ref e)) if e.kind() == std::io::ErrorKind::WouldBlock),
            "{busy:?}"
        );
        assert_eq!(kit, Kit::open(&file)?);
        assert_ne!(kit.sounds(Instrument::Ride), &sounds);
        writer.unlock()?;
        kit.keep(&file, Instrument::Ride, &sounds)?;
        assert_eq!(Kit::open(&file)?.sounds(Instrument::Ride), &sounds);
        Ok(())
    }

    #[test]
    fn two_windows_do_not_undo_what_the_other_saved_to_an_instrument() -> Result<(), Box<dyn Error>>
    {
        let (_folder, file) = copy()?;
        let [mut one, mut other] = [Kit::open(&file)?, Kit::open(&file)?];
        let changed = |place| {
            let mut snares = Kit::shipped().sounds(Instrument::Snare).clone();
            snares.get_mut(place).design = Kit::shipped().start(Instrument::Tom);
            snares
        };
        one.keep(&file, Instrument::Snare, &changed(0))?;
        let refused = other.keep(&file, Instrument::Snare, &changed(1));
        assert!(matches!(refused, Err(KitError::Changed(Instrument::Snare))));
        assert_eq!(Kit::open(&file)?, one);
        // It shows what is there now, and who saves again means it.
        assert_eq!(other, one);
        other.keep(&file, Instrument::Snare, &changed(1))?;
        assert_eq!(Kit::open(&file)?.sounds(Instrument::Snare), &changed(1));
        // What is there already does no harm.
        one.keep(&file, Instrument::Snare, &changed(1))?;
        assert_eq!(one, other);
        Ok(())
    }

    #[test]
    fn a_checked_kit_still_checks_the_level_and_the_current_file() -> Result<(), Box<dyn Error>> {
        let (_folder, file, mut kit) = one_each()?;
        let mut checks = SoundChecks::default();
        let instrument = Instrument::Kick;
        let saved = kit.sounds(instrument).clone();
        kit.keep_with_checks(&file, instrument, &saved, &mut checks)?;
        let before = std::fs::read(&file)?;
        let mut quiet = saved.clone();
        *knob(&mut quiet.get_mut(0).design, "level")? = 0.1;
        assert!(matches!(
            kit.keep_with_checks(&file, instrument, &quiet, &mut checks),
            Err(KitError::Flawed(_, Flaw::Quiet))
        ));
        assert_eq!(std::fs::read(&file)?, before);
        kit.keep_with_checks(&file, instrument, &saved, &mut checks)?;
        std::fs::write(&file, "{}")?;
        assert!(
            kit.keep_with_checks(&file, instrument, &saved, &mut checks)
                .is_err()
        );
        assert_eq!(std::fs::read_to_string(&file)?, "{}");
        Ok(())
    }

    #[test]
    fn what_would_harm_the_kit_is_refused() -> Result<(), Box<dyn Error>> {
        let (_folder, file) = copy()?;
        let mut kit = Kit::open(&file)?;
        let said = |done: Result<(), KitError>| {
            done.err()
                .map_or_else(String::new, |error| error.to_string())
        };
        for (gone, name) in [(1, "Punchy"), (2, "Tight")] {
            let mut sounds = kit.sounds(Instrument::Kick).clone();
            sounds.remove(gone);
            let expected = format!(
                "not saved: {name} is not in its place any more, and saved patterns go by that. \
                 A new sound goes at the end"
            );
            let kept = kit.keep(&file, Instrument::Kick, &sounds);
            assert_eq!(said(kept), expected);
            // As many as before are not the same ones.
            sounds.add_like(0);
            let kept = kit.keep(&file, Instrument::Kick, &sounds);
            assert_eq!(said(kept), expected);
        }
        let mut sounds = kit.sounds(Instrument::Kick).clone();
        sounds.get_mut(1).design = Design::Drum(Drum {
            level: 0.1,
            pitch_hz: 50.0,
            seconds: 0.3,
            click: 0.6,
            ..Drum::default()
        });
        assert_eq!(
            said(kit.keep(&file, Instrument::Kick, &sounds)),
            "not saved: Punchy is too quiet next to the kit: turn up its level"
        );
        assert_eq!(kit, *Kit::shipped());
        assert_eq!(std::fs::read_to_string(&file)?, SHIPPED);

        // Nothing is written over a file that is no kit.
        std::fs::write(&file, "{}")?;
        let sounds = kit.sounds(Instrument::Kick).clone();
        let problem = said(kit.keep(&file, Instrument::Kick, &sounds));
        assert!(problem.starts_with("not a kit: missing field"), "{problem}");
        assert_eq!(std::fs::read_to_string(&file)?, "{}");
        // Nor over one with more in it than this app knows, which would be lost.
        let newer = SHIPPED.replacen('{', r#"{ "gong": [],"#, 1);
        std::fs::write(&file, &newer)?;
        let problem = said(kit.keep(&file, Instrument::Kick, &sounds));
        assert!(problem.contains("unknown field `gong`"), "{problem}");
        assert_eq!(std::fs::read_to_string(&file)?, newer);
        std::fs::remove_file(&file)?;
        let problem = said(kit.keep(&file, Instrument::Kick, &sounds));
        assert!(problem.starts_with("could not read the kit: "), "{problem}");
        Ok(())
    }

    #[test]
    fn a_bad_stroke_on_a_new_slot_is_rejected_even_without_moving_an_existing_sound()
    -> Result<(), Box<dyn Error>> {
        let (_folder, file, mut kit) = one_each()?;
        let original = kit.clone();
        let unchanged = std::fs::read(&file)?;
        let donor = Kit::shipped().sounds(Instrument::Kick).get(1);
        for misplaced in [false, true] {
            for appended in [false, true] {
                let mut sounds = kit.sounds(Instrument::Kick).clone();
                let place = if appended {
                    sounds.add_copy(donor.clone()).ok_or("no slot")?
                } else {
                    0
                };
                let sound = sounds.get_mut(place);
                if misplaced {
                    sound.articulation = Some(syzygy_engine::Articulation::RideBow);
                    sound.key = Instrument::Ride.key();
                } else {
                    sound.articulation = None;
                }
                let result = kit.keep(&file, Instrument::Kick, &sounds);
                if appended {
                    assert!(
                        matches!(result, Err(KitError::Stroke(_, Instrument::Kick))),
                        "{result:?}"
                    );
                } else {
                    assert!(matches!(result, Err(KitError::Moved(_))), "{result:?}");
                }
                assert_eq!(original, kit);
                assert_eq!(unchanged, std::fs::read(&file)?);
            }
        }
        Ok(())
    }
}
