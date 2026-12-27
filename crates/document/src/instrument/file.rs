//! How an instrument is written in a file.
//!
//! There is one way, wherever it is: in a pattern, in the user's own list and in
//! the list that comes with the app. An instrument of the kit is its id, such as
//! `"kick"`. One that somebody made is written out in full, so that a pattern
//! that is passed on has everything it needs:
//!
//! ```json
//! {
//!   "name": "Shaker",
//!   "colour": "sand",
//!   "midi_key": 70,
//!   "sounds": [
//!     { "name": "Dry", "kind": "cymbal", "knobs": { "seconds": 0.12 }, "file": "clap.wav" }
//!   ]
//! }
//! ```
//!
//! The kinds and their knobs are those of [`Design`]. A knob that is left out
//! stands at its lowest. A sound with a `"file"` plays that WAV file instead.
//! Paths are written and read as they are here: whoever owns the file says what
//! they start from, with [`MadeInstrument::map_files`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use syzygy_audio::{Design, Knob};
use syzygy_engine::{Articulation, Instrument, PercussionKey};

use super::{MadeInstrument, MadeSound, Name, SoundList, Tint, TrackInstrument};

/// The instrument of a track, as a file has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value", into = "Written")]
pub enum InstrumentDto {
    /// An instrument in the current kit or made by the player.
    Current(TrackInstrument),
    /// Old files counted the three bell sounds separately, starting at zero.
    RideBell,
}

impl InstrumentDto {
    /// The current instrument even when the file uses its earlier name.
    pub fn instrument(&self) -> &TrackInstrument {
        match self {
            Self::Current(instrument) => instrument,
            Self::RideBell => &TrackInstrument::Kit(Instrument::Ride),
        }
    }
}

/// A made instrument, as a file has it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "MadeDto")]
pub struct MadeInstrumentDto(pub Arc<MadeInstrument>);

/// The sounds of an instrument, as a file has them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Vec<SoundDto>")]
pub struct SoundsDto(pub SoundList);

/// What is written for an [`InstrumentDto`].
#[derive(Serialize)]
#[serde(untagged)]
enum Written {
    Kit(&'static str),
    Made(MadeInstrumentDto),
}

/// The fields of a made instrument, before they are checked.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MadeDto {
    name: String,
    colour: String,
    midi_key: u8,
    sounds: Vec<SoundDto>,
}

/// One sound: its name, the kind of instrument, where its knobs stand and the
/// file it plays, if it has one.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SoundDto {
    name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    use_preset_name: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    articulation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    midi_key: Option<u8>,
    kind: String,
    #[serde(default)]
    knobs: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<PathBuf>,
}

impl MadeInstrument {
    /// Patterns and lists must both flag a sound that an older reader cannot open.
    pub(crate) fn needs_new_format(&self) -> bool {
        let base = self.sounds.get(0).key;
        self.sounds.iter().any(|sound| {
            let MadeSound {
                name: _,
                file: _,
                design,
                articulation,
                key,
                use_preset_name,
            } = sound;
            design.uses_body() || articulation.is_some() || *key != base || *use_preset_name
        })
    }
}

impl SoundDto {
    // The kit takes its note from the stroke. A made instrument keeps the
    // first note at the top level, where older files have their only note.
    fn of(sound: &MadeSound, base: Option<PercussionKey>) -> Self {
        let MadeSound {
            name,
            use_preset_name,
            articulation,
            key,
            design,
            file,
        } = sound;
        // A knob outside its range sounds like the nearest end, so that is what is written.
        let mut design = design.settled();
        // Older readers reject an unknown knob even at its minimum.
        let uses_body = design.uses_body();
        let knobs = design
            .knobs()
            .into_iter()
            .filter(|knob| knob.id != Knob::BODY || uses_body)
            .map(|knob| (knob.id.to_owned(), *knob.value));
        Self {
            name: name.to_string(),
            use_preset_name: base.is_some() && *use_preset_name,
            articulation: articulation.map(|part| part.info().id.to_owned()),
            midi_key: base.filter(|base| base != key).map(|_| key.number()),
            knobs: knobs.collect(),
            kind: design.kind().to_owned(),
            file: file.clone(),
        }
    }

    fn read(self, base: Option<PercussionKey>) -> Result<MadeSound, String> {
        let name = Name::new(&self.name).map_err(|error| error.to_string())?;
        let articulation = self
            .articulation
            .map(|id| Articulation::from_id(&id).ok_or_else(|| format!("unknown stroke \"{id}\"")))
            .transpose()?;
        let key = if let Some(base) = base {
            self.midi_key.map(read_key).transpose()?.unwrap_or(base)
        } else {
            if self.midi_key.is_some() || self.file.is_some() {
                return Err(format!(
                    "the kit sound {name} cannot override its MIDI note or use a file"
                ));
            }
            articulation
                .ok_or_else(|| format!("the kit sound {name} needs a stroke"))?
                .info()
                .key
        };
        let knobs = self.knobs.iter().map(|(id, value)| (id.as_str(), *value));
        let design = Design::from_knobs(&self.kind, knobs).map_err(|error| error.to_string())?;
        Ok(MadeSound {
            name,
            use_preset_name: base.is_none() || self.use_preset_name,
            design,
            file: self.file,
            articulation,
            key,
        })
    }
}

fn read_key(key: u8) -> Result<PercussionKey, String> {
    PercussionKey::new(key).ok_or_else(|| {
        format!(
            "MIDI key {key} is not between {} and {}",
            PercussionKey::FIRST,
            PercussionKey::LAST
        )
    })
}

fn read_sounds(dtos: Vec<SoundDto>, base: Option<PercussionKey>) -> Result<SoundList, String> {
    let sounds = dtos
        .into_iter()
        .map(|dto| dto.read(base))
        .collect::<Result<Vec<_>, _>>()?;
    SoundList::new(sounds).map_err(|error| error.to_string())
}

impl Serialize for SoundsDto {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.check_names().map_err(serde::ser::Error::custom)?;
        serializer.collect_seq(self.0.iter().map(|sound| SoundDto::of(sound, None)))
    }
}

impl TryFrom<Vec<SoundDto>> for SoundsDto {
    type Error = String;

    fn try_from(dtos: Vec<SoundDto>) -> Result<Self, String> {
        read_sounds(dtos, None).map(Self)
    }
}

impl From<InstrumentDto> for Written {
    fn from(dto: InstrumentDto) -> Self {
        match dto {
            InstrumentDto::Current(TrackInstrument::Kit(instrument)) => Self::Kit(instrument.id()),
            InstrumentDto::Current(TrackInstrument::Made(made)) => {
                Self::Made(MadeInstrumentDto(made))
            }
            InstrumentDto::RideBell => Self::Kit("ride_bell"),
        }
    }
}

impl TryFrom<Value> for InstrumentDto {
    type Error = String;

    fn try_from(value: Value) -> Result<Self, String> {
        let Value::String(id) = value else {
            // Any other shape is told what a made instrument looks like.
            let made: MadeInstrumentDto =
                serde_json::from_value(value).map_err(|error| error.to_string())?;
            return Ok(Self::Current(made.0.into()));
        };
        if id == "ride_bell" {
            return Ok(Self::RideBell);
        }
        let kit = Instrument::from_id(&id).ok_or_else(|| {
            let known = Instrument::ALL.map(Instrument::id).join(", ");
            format!("unknown instrument \"{id}\"; this version knows {known}")
        })?;
        Ok(Self::Current(kit.into()))
    }
}

impl Serialize for MadeInstrumentDto {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let MadeInstrument { name, tint, sounds } = self.0.as_ref();
        sounds.check_names().map_err(serde::ser::Error::custom)?;
        let base = sounds.get(0).key;
        MadeDto {
            name: name.to_string(),
            colour: tint.id().to_owned(),
            midi_key: base.number(),
            sounds: sounds
                .iter()
                .map(|sound| SoundDto::of(sound, Some(base)))
                .collect(),
        }
        .serialize(serializer)
    }
}

impl TryFrom<MadeDto> for MadeInstrumentDto {
    type Error = String;

    fn try_from(dto: MadeDto) -> Result<Self, String> {
        let name = Name::new(&dto.name).map_err(|error| error.to_string())?;
        let tint = Tint::from_id(&dto.colour).ok_or_else(|| {
            let known = Tint::ALL.map(Tint::id).join(", ");
            format!(
                "unknown colour \"{}\"; this version knows {known}",
                dto.colour
            )
        })?;
        let sounds = read_sounds(dto.sounds, Some(read_key(dto.midi_key)?))?;
        Ok(Self(Arc::new(MadeInstrument { name, tint, sounds })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::shaker;
    use crate::instrument::kit::Kit;
    use std::error::Error;

    fn read(text: &str) -> Result<TrackInstrument, serde_json::Error> {
        serde_json::from_str::<InstrumentDto>(text).map(|dto| dto.instrument().clone())
    }

    #[test]
    fn an_instrument_of_the_kit_is_its_id() -> Result<(), Box<dyn Error>> {
        let old = r#""ride_bell""#;
        let saved: InstrumentDto = serde_json::from_str(old)?;
        assert_eq!(serde_json::to_string(&saved)?, old);
        for kit in Instrument::ALL {
            let text = serde_json::to_string(&InstrumentDto::Current(kit.into()))?;
            assert_eq!(text, format!("\"{}\"", kit.id()));
            assert_eq!(read(&text)?, kit);
        }
        Ok(())
    }

    #[test]
    fn a_made_instrument_is_written_out_in_full() -> Result<(), Box<dyn Error>> {
        let shaker = TrackInstrument::from(Arc::new(shaker()?));
        let text = serde_json::to_string_pretty(&InstrumentDto::Current(shaker.clone()))?;
        // Saved patterns depend on this: an old one must be read for ever.
        let expected = r#"{
  "name": "Shaker",
  "colour": "sand",
  "midi_key": 70,
  "sounds": [
    {
      "name": "Dry",
      "kind": "cymbal",
      "knobs": {
        "brightness": 0.75,
        "level": 0.6,
        "ping": 0.0,
        "ring": 0.0,
        "seconds": 0.12,
        "stick": 0.1,
        "wash": 1.0
      }
    }
  ]
}"#;
        assert_eq!(text, expected);
        assert_eq!(read(&text)?, shaker);
        Ok(())
    }

    #[test]
    fn any_place_of_a_knob_is_read_back_as_the_same_number() -> Result<(), Box<dyn Error>> {
        for mut design in Instrument::ALL.map(|i| Kit::shipped().start(i)) {
            for knob in design.knobs() {
                let (low, high) = (*knob.range.start(), *knob.range.end());
                *knob.value = low + (high - low) / 3.0;
            }
            let mut made = shaker()?;
            made.sounds.get_mut(0).design = design;
            let made = Arc::new(made);
            let text = serde_json::to_string(&MadeInstrumentDto(Arc::clone(&made)))?;
            let MadeInstrumentDto(back) = serde_json::from_str(&text)?;
            assert_eq!(back, made);
        }
        Ok(())
    }

    #[test]
    fn what_is_written_can_always_be_read() -> Result<(), Box<dyn Error>> {
        let mut made = shaker()?;
        for knob in made.sounds.get_mut(0).design.knobs() {
            *knob.value = f64::NAN;
        }
        let text = serde_json::to_string(&MadeInstrumentDto(Arc::new(made)))?;
        let MadeInstrumentDto(mut back) = serde_json::from_str(&text)?;
        for knob in Arc::make_mut(&mut back).sounds.get_mut(0).design.knobs() {
            assert!((*knob.value - knob.range.start()).abs() < f64::EPSILON);
        }
        Ok(())
    }

    #[test]
    fn several_sounds_and_their_files_are_read_back() -> Result<(), Box<dyn Error>> {
        let mut made = shaker()?;
        made.sounds.add_like(0);
        made.sounds.add_file("clap.wav".into(), 0);
        let made = Arc::new(made);
        let text = serde_json::to_string(&MadeInstrumentDto(Arc::clone(&made)))?;
        // Only the one that has a file says so.
        assert_eq!(text.matches("\"file\"").count(), 1);
        assert!(text.contains("\"file\":\"clap.wav\""), "{text}");
        let MadeInstrumentDto(back) = serde_json::from_str(&text)?;
        assert_eq!(back, made);
        Ok(())
    }

    #[test]
    fn a_problem_is_told_in_words() {
        let bell = r#"{ "name": "Dry", "kind": "bell" }"#;
        let sound = format!(r#""sounds": [ {bell} ]"#);
        let sounds = |list: &[&str]| {
            let list = list.join(", ");
            format!(
                r#"{{ "name": "Gong", "colour": "sand", "midi_key": 50, "sounds": [ {list} ] }}"#
            )
        };
        let problem = |text: &str| {
            read(text)
                .err()
                .map_or_else(String::new, |error| error.to_string())
        };
        let cases = [
            (
                r#""gong""#.to_owned(),
                "unknown instrument \"gong\"; this version knows kick, snare",
            ),
            ("7".to_owned(), "invalid type: integer `7`"),
            (r#"{ "name": "Gong" }"#.to_owned(), "missing field `colour`"),
            (
                format!(r#"{{ "name": " ", "colour": "sand", "midi_key": 50, {sound} }}"#),
                "a name is needed",
            ),
            (
                format!(r#"{{ "name": "Gong", "colour": "beige", "midi_key": 50, {sound} }}"#),
                "unknown colour \"beige\"; this version knows sand",
            ),
            (
                format!(r#"{{ "name": "Gong", "colour": "sand", "midi_key": 5, {sound} }}"#),
                "MIDI key 5 is not between 35 and 81",
            ),
            (
                format!(
                    r#"{{ "name": "Gong", "colour": "sand", "midi_key": 50, {sound}, "pan": 1 }}"#
                ),
                "unknown field `pan`",
            ),
            (
                sounds(&[r#"{ "name": "Dry", "kind": "gong" }"#]),
                "unknown kind of instrument \"gong\"",
            ),
            (
                sounds(&[r#"{ "name": " ", "kind": "bell" }"#]),
                "a name is needed",
            ),
            (
                sounds(&[r#"{ "name": "Dry", "kind": "bell", "reversed": true }"#]),
                "unknown field `reversed`",
            ),
            (sounds(&[]), "an instrument needs a sound"),
            (
                sounds(&[r#"{ "name": "Dry", "kind": "bell", "articulation": "rim_gliss" }"#]),
                "unknown stroke \"rim_gliss\"",
            ),
            (
                sounds(&[r#"{ "name": "Dry", "kind": "bell", "midi_key": 82 }"#]),
                "MIDI key 82 is not between 35 and 81",
            ),
            (
                sounds(&[bell, bell]),
                "two sounds of an instrument are called Dry",
            ),
            (sounds(&[bell; 17]), "an instrument has at most 16 sounds"),
        ];
        for (text, expected) in cases {
            let problem = problem(&text);
            assert!(problem.contains(expected), "{text}: {problem}");
        }
    }
}
