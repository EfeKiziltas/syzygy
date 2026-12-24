//! Lengths and times in words.

use std::time::Duration;

use syzygy_engine::{Beats, Pattern};

/// How the pattern lines up again, in words, for the top bar.
///
/// This describes a pattern that started at beat 0 and was not changed in
/// its timing since. After a tempo change while playing, use
/// [`realignment_after_play_text`].
#[must_use]
pub fn realignment_text(pattern: &Pattern) -> String {
    realignment(pattern, false)
}

/// How the pattern lines up again when it is not lined up now: a tempo changed
/// while playing, so a track with its own tempo no longer sits where it would
/// have from beat 0. The pattern realigns at its usual interval, but only from
/// the next Play, which starts every track from beat 0 again.
#[must_use]
pub fn realignment_after_play_text(pattern: &Pattern) -> String {
    realignment(pattern, true)
}

fn realignment(pattern: &Pattern, after_play: bool) -> String {
    if pattern.tracks.is_empty() {
        return "Add a track to begin".to_owned();
    }
    let Some(cycle) = pattern.cycle() else {
        return "Never realigns in a reasonable time".to_owned();
    };
    let beats = mixed_number(cycle);
    let bars = mixed_number(cycle / Beats::from_integer(4));
    if after_play {
        return format!(
            "Realigns every {beats} {} after the next Play (tempo changed while playing)",
            unit(cycle, "beat"),
        );
    }
    format!(
        "Realigns every {beats} {} ({bars} {} of 4/4)",
        unit(cycle, "beat"),
        unit(cycle / Beats::from_integer(4), "bar"),
    )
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
    let whole = value.to_integer();
    let fraction = value.fract();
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
