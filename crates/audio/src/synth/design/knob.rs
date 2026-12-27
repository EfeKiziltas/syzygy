use std::ops::RangeInclusive;

/// One number of a [`Design`](super::Design) that a person can turn.
///
/// This is the one place that says what a knob is called and how far it goes.
/// Sliders, saved files and the synthesis itself all go by it.
#[derive(Debug)]
pub struct Knob<'a> {
    /// What saved files call it. It never changes after a release.
    pub id: &'static str,
    /// What people read next to it.
    pub label: &'static str,
    /// What it does, in a sentence.
    pub help: &'static str,
    /// What its number counts.
    pub unit: Unit,
    /// How far it goes.
    pub range: RangeInclusive<f64>,
    /// Where it stands.
    pub value: &'a mut f64,
}

/// What the number of a [`Knob`] counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// How much of something there is, from 0 to 1.
    Share,
    /// Turns a second.
    Hertz,
    /// Seconds.
    Seconds,
}

impl<'a> Knob<'a> {
    /// Older file formats cannot store this knob.
    pub const BODY: &'static str = "body";

    /// The knob that adds the instrument's own resonance to the strike.
    pub(super) const fn body(help: &'static str, value: &'a mut f64) -> Self {
        Self::share(Self::BODY, "Body", help, value)
    }

    /// How much of something there is: from 0 to 1.
    pub(super) const fn share(
        id: &'static str,
        label: &'static str,
        help: &'static str,
        value: &'a mut f64,
    ) -> Self {
        Self {
            id,
            label,
            help,
            unit: Unit::Share,
            range: 0.0..=1.0,
            value,
        }
    }

    /// The lowest tone of the instrument.
    pub(super) const fn pitch(range: RangeInclusive<f64>, value: &'a mut f64) -> Self {
        Self {
            id: "pitch_hz",
            label: "Pitch",
            help: "Its lowest tone",
            unit: Unit::Hertz,
            range,
            value,
        }
    }

    /// How long the instrument rings.
    pub(super) const fn length(longest: f64, value: &'a mut f64) -> Self {
        Self {
            id: "seconds",
            label: "Length",
            help: "How long it rings",
            unit: Unit::Seconds,
            range: 0.05..=longest,
            value,
        }
    }

    /// How loud the instrument is.
    pub(super) const fn level(value: &'a mut f64) -> Self {
        Self::share(
            "level",
            "Level",
            "How loud it is next to the rest of the kit",
            value,
        )
    }

    /// Brings the value into the range. What is not a number becomes the lowest.
    pub(super) fn settle(&mut self) {
        let (low, high) = (*self.range.start(), *self.range.end());
        // `max` takes the other number when one of them is not a number.
        *self.value = self.value.max(low).min(high);
    }
}
