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
//!   "sound": { "kind": "cymbal", "knobs": { "seconds": 0.12, "wash": 1.0 } }
//! }
//! ```
//!
//! The kinds and their knobs are those of [`Design`]. A knob that is left out
//! stands at its lowest.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use syzygy_audio::Design;
use syzygy_engine::{Instrument, PercussionKey};

use super::{InstrumentName, MadeInstrument, Tint, TrackInstrument};

/// The instrument of a track, as a file has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value", into = "Written")]
pub struct InstrumentDto(pub TrackInstrument);

/// A made instrument, as a file has it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "MadeDto", into = "MadeDto")]
pub struct MadeInstrumentDto(pub Arc<MadeInstrument>);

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
    sound: DesignDto,
}

/// What makes the sound: the kind of instrument and where its knobs stand.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DesignDto {
    kind: String,
    #[serde(default)]
    knobs: BTreeMap<String, f64>,
}

impl From<InstrumentDto> for Written {
    fn from(InstrumentDto(instrument): InstrumentDto) -> Self {
        match instrument {
            TrackInstrument::Kit(instrument) => Self::Kit(instrument.id()),
            TrackInstrument::Made(made) => Self::Made(MadeInstrumentDto(made)),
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
            return Ok(Self(made.0.into()));
        };
        let kit = Instrument::from_id(&id).ok_or_else(|| {
            let known = Instrument::ALL.map(Instrument::id).join(", ");
            format!("unknown instrument \"{id}\"; this version knows {known}")
        })?;
        Ok(Self(kit.into()))
    }
}

impl From<MadeInstrumentDto> for MadeDto {
    fn from(MadeInstrumentDto(made): MadeInstrumentDto) -> Self {
        // A knob outside its range sounds like the nearest end, so that is what is written.
        let mut design = made.design.settled();
        let knobs = design.knobs();
        let knobs = knobs.iter().map(|knob| (knob.id.to_owned(), *knob.value));
        Self {
            name: made.name.to_string(),
            colour: made.tint.id().to_owned(),
            midi_key: made.key.number(),
            sound: DesignDto {
                knobs: knobs.collect(),
                kind: made.design.kind().to_owned(),
            },
        }
    }
}

impl TryFrom<MadeDto> for MadeInstrumentDto {
    type Error = String;

    fn try_from(dto: MadeDto) -> Result<Self, String> {
        let name = InstrumentName::new(&dto.name).map_err(|error| error.to_string())?;
        let tint = Tint::from_id(&dto.colour).ok_or_else(|| {
            let known = Tint::ALL.map(Tint::id).join(", ");
            format!(
                "unknown colour \"{}\"; this version knows {known}",
                dto.colour
            )
        })?;
        let key = PercussionKey::new(dto.midi_key).ok_or_else(|| {
            format!(
                "MIDI key {} is not between {} and {}",
                dto.midi_key,
                PercussionKey::FIRST,
                PercussionKey::LAST
            )
        })?;
        let knobs = dto
            .sound
            .knobs
            .iter()
            .map(|(id, value)| (id.as_str(), *value));
        let design =
            Design::from_knobs(&dto.sound.kind, knobs).map_err(|error| error.to_string())?;
        Ok(Self(Arc::new(MadeInstrument {
            name,
            tint,
            key,
            design,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::shaker;
    use std::error::Error;

    fn read(text: &str) -> Result<TrackInstrument, serde_json::Error> {
        serde_json::from_str(text).map(|InstrumentDto(instrument)| instrument)
    }

    #[test]
    fn an_instrument_of_the_kit_is_its_id() -> Result<(), Box<dyn Error>> {
        for kit in Instrument::ALL {
            let text = serde_json::to_string(&InstrumentDto(kit.into()))?;
            assert_eq!(text, format!("\"{}\"", kit.id()));
            assert_eq!(read(&text)?, kit);
        }
        Ok(())
    }

    #[test]
    fn a_made_instrument_is_written_out_in_full() -> Result<(), Box<dyn Error>> {
        let shaker = TrackInstrument::from(Arc::new(shaker()?));
        let text = serde_json::to_string_pretty(&InstrumentDto(shaker.clone()))?;
        // Saved patterns depend on this: an old one must be read for ever.
        let expected = r#"{
  "name": "Shaker",
  "colour": "sand",
  "midi_key": 70,
  "sound": {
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
}"#;
        assert_eq!(text, expected);
        assert_eq!(read(&text)?, shaker);
        Ok(())
    }

    #[test]
    fn any_place_of_a_knob_is_read_back_as_the_same_number() -> Result<(), Box<dyn Error>> {
        for (_, mut design) in Design::STARTS {
            for knob in design.knobs() {
                let (low, high) = (*knob.range.start(), *knob.range.end());
                *knob.value = low + (high - low) / 3.0;
            }
            let made = Arc::new(MadeInstrument {
                design,
                ..shaker()?
            });
            let text = serde_json::to_string(&MadeInstrumentDto(Arc::clone(&made)))?;
            let MadeInstrumentDto(back) = serde_json::from_str(&text)?;
            assert_eq!(back, made);
        }
        Ok(())
    }

    #[test]
    fn what_is_written_can_always_be_read() -> Result<(), Box<dyn Error>> {
        let mut made = shaker()?;
        for knob in made.design.knobs() {
            *knob.value = f64::NAN;
        }
        let text = serde_json::to_string(&MadeInstrumentDto(Arc::new(made)))?;
        let MadeInstrumentDto(mut back) = serde_json::from_str(&text)?;
        for knob in Arc::make_mut(&mut back).design.knobs() {
            assert!((*knob.value - knob.range.start()).abs() < f64::EPSILON);
        }
        Ok(())
    }

    #[test]
    fn a_problem_is_told_in_words() {
        let sound = r#""sound": { "kind": "bell" }"#;
        let problem = |text: &str| {
            read(text)
                .err()
                .map_or_else(String::new, |error| error.to_string())
        };
        let cases = [
            (r#""gong""#.to_owned(), "unknown instrument \"gong\"; this version knows kick, snare"),
            ("7".to_owned(), "invalid type: integer `7`"),
            (r#"{ "name": "Gong" }"#.to_owned(), "missing field `colour`"),
            (
                format!(r#"{{ "name": " ", "colour": "sand", "midi_key": 50, {sound} }}"#),
                "an instrument needs a name",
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
                format!(r#"{{ "name": "Gong", "colour": "sand", "midi_key": 50, {sound}, "pan": 1 }}"#),
                "unknown field `pan`",
            ),
            (
                r#"{ "name": "Gong", "colour": "sand", "midi_key": 50, "sound": { "kind": "gong" } }"#
                    .to_owned(),
                "unknown kind of instrument \"gong\"",
            ),
        ];
        for (text, expected) in cases {
            let problem = problem(&text);
            assert!(problem.contains(expected), "{text}: {problem}");
        }
    }
}
