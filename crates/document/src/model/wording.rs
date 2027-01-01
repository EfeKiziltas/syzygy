//! Lengths and times in words.

use std::time::Duration;

use syzygy_engine::{Beats, BeatsPerBar, Pattern};

use super::Position;

/// How the pattern lines up again, in words, for the top bar. The time is given
/// in beats, and in bars of the length that somebody counts.
///
/// This describes a pattern that started at beat 0 and was not changed in
/// its timing since. After a tempo change while playing, use
/// [`realignment_after_play_text`].
#[must_use]
pub fn realignment_text(pattern: &Pattern, bar: BeatsPerBar) -> String {
    realignment(pattern, Some(bar))
}

/// How the pattern lines up again when it is not lined up now: a tempo changed
/// while playing, so a track with its own tempo no longer sits where it would
/// have from beat 0. The pattern realigns at its usual interval, but only from
/// the next Play, which starts every track from beat 0 again.
#[must_use]
pub fn realignment_after_play_text(pattern: &Pattern) -> String {
    realignment(pattern, None)
}

/// With a `bar` the pattern is lined up now, else from the next Play.
fn realignment(pattern: &Pattern, bar: Option<BeatsPerBar>) -> String {
    if pattern.tracks.is_empty() {
        return "Overview needs a track".to_owned();
    }
    let Some(cycle) = pattern.cycle() else {
        return "Never realigns in a reasonable time".to_owned();
    };
    let beats = mixed_number(cycle);
    let when = bar.map_or_else(
        || "after the next Play (tempo changed while playing)".to_owned(),
        |bar| {
            let bars = cycle / bar.length();
            format!("({} {} of {bar})", mixed_number(bars), unit(bars, "bar"))
        },
    );
    format!("Realigns every {beats} {} {when}", unit(cycle, "beat"))
}

/// Beat number during playback or count-in, with a cue in the final bar.
///
/// Musicians count from beat 1. Whole beats only: what changed every tenth would
/// force ten redraws per beat.
#[must_use]
pub fn place_text(position: &Position, bar: BeatsPerBar) -> String {
    let beat = position.beats.floor();
    if position.is_counting_in() {
        let bar = f64::from(position.count_bar.unwrap_or(bar).get());
        // The first track beat is zero. Count back from there using
        // the bar heard at the output, even during a settings change.
        let cue = if beat >= -bar {
            "Last bar ·"
        } else {
            "Count-in"
        };
        format!("{cue} {:.0}", beat.rem_euclid(bar) + 1.0)
    } else {
        format!("Beat {:.0}", beat + 1.0)
    }
}

/// `noun`, pluralised unless `amount` is one or less.
#[must_use]
pub fn unit(amount: Beats, noun: &str) -> String {
    if amount <= Beats::from_integer(1) {
        noun.to_owned()
    } else {
        format!("{noun}s")
    }
}

/// Writes a fraction as a mixed number: `4`, `3¾`, `½` or `2 3/7`.
#[must_use]
pub fn mixed_number(value: Beats) -> String {
    with_fraction(value.to_integer(), value.fract())
}

/// Add one to the whole part alone. Adding it to a ratio with a large
/// denominator could overflow, even for a short cycle.
pub(super) fn beat_number(offset: Beats) -> String {
    with_fraction(offset.to_integer().saturating_add(1), offset.fract())
}

fn with_fraction(whole: u64, fraction: Beats) -> String {
    let (numer, denom) = (*fraction.numer(), *fraction.denom());
    if numer == 0 {
        return whole.to_string();
    }
    let glyph = vulgar_fraction(numer, denom);
    let fraction_text = glyph.map_or_else(|| format!("{numer}/{denom}"), String::from);
    match (whole, glyph) {
        (0, _) => fraction_text,
        (_, Some(_)) => format!("{whole}{fraction_text}"),
        (_, None) => format!("{whole} {fraction_text}"),
    }
}

/// The single unicode character for a fraction, if there is one.
const fn vulgar_fraction(numer: u64, denom: u64) -> Option<char> {
    match (numer, denom) {
        (1, 2) => Some('½'),
        (1, 3) => Some('⅓'),
        (2, 3) => Some('⅔'),
        (1, 4) => Some('¼'),
        (3, 4) => Some('¾'),
        (1, 5) => Some('⅕'),
        (2, 5) => Some('⅖'),
        (3, 5) => Some('⅗'),
        (4, 5) => Some('⅘'),
        (1, 6) => Some('⅙'),
        (5, 6) => Some('⅚'),
        (1, 8) => Some('⅛'),
        (3, 8) => Some('⅜'),
        (5, 8) => Some('⅝'),
        (7, 8) => Some('⅞'),
        _ => None,
    }
}

/// The text for the output latency in the window, or `None` while it is unknown.
#[must_use]
pub fn latency_text(latency: Option<Duration>) -> Option<String> {
    latency.map(|latency| format!("Output latency {:.1} ms", latency.as_secs_f64() * 1000.0))
}
