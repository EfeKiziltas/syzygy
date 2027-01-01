//! Tests of lengths and times in words.

use std::error::Error;
use std::time::Duration;

use syzygy_engine::{Beats, BeatsPerBar, Instrument, Pattern, StepDuration, Track};

use super::{
    DEFAULT_TEMPO, Model, Position, StepChoice, StripChoice, TrackRow, latency_text, mixed_number,
    place_text, realignment_after_play_text, realignment_text,
};
use crate::fixtures::four_tracks;

#[test]
fn the_latency_reads_in_milliseconds_and_is_hidden_while_unknown() {
    assert_eq!(latency_text(None), None);
    assert_eq!(
        latency_text(Some(Duration::from_micros(5_330))).as_deref(),
        Some("Output latency 5.3 ms")
    );
    assert_eq!(
        latency_text(Some(Duration::ZERO)).as_deref(),
        Some("Output latency 0.0 ms")
    );
}

#[test]
fn common_fractions_have_their_own_character() {
    let expected = [
        ((1, 2), "½"),
        ((1, 3), "⅓"),
        ((2, 3), "⅔"),
        ((1, 4), "¼"),
        ((3, 4), "¾"),
        ((1, 5), "⅕"),
        ((2, 5), "⅖"),
        ((3, 5), "⅗"),
        ((4, 5), "⅘"),
        ((1, 6), "⅙"),
        ((5, 6), "⅚"),
        ((1, 8), "⅛"),
        ((3, 8), "⅜"),
        ((5, 8), "⅝"),
        ((7, 8), "⅞"),
    ];
    for ((numer, denom), text) in expected {
        assert_eq!(mixed_number(Beats::new(numer, denom)), text);
        // With a whole part the character follows it directly.
        assert_eq!(
            mixed_number(Beats::new(numer + 2 * denom, denom)),
            format!("2{text}")
        );
    }
    // Anything else is written out.
    assert_eq!(mixed_number(Beats::new(2, 7)), "2/7");
    assert_eq!(mixed_number(Beats::new(23, 7)), "3 2/7");
}

#[test]
fn a_pattern_that_never_realigns_says_so() -> Result<(), Box<dyn Error>> {
    let slow = |numer: u64| -> Result<Track, Box<dyn Error>> {
        Ok(Track {
            part: Instrument::Kick.into(),
            cell: "X".parse()?,
            step: StepDuration::new(numer, 1)?,
        })
    };
    // Two huge, nearly equal step lengths: their common multiple overflows.
    let pattern = Pattern {
        tracks: vec![slow(u64::MAX)?, slow(u64::MAX - 1)?],
    };
    assert_eq!(
        realignment_text(&pattern, BeatsPerBar::FOUR),
        "Never realigns in a reasonable time"
    );
    Ok(())
}

#[test]
fn after_a_tempo_change_the_realignment_waits_for_the_next_play() {
    let pattern = four_tracks().pattern();
    let text = realignment_after_play_text(&pattern);
    assert!(text.starts_with("Realigns every "), "{text}");
    assert!(
        text.ends_with(" beats after the next Play (tempo changed while playing)"),
        "{text}"
    );
    // The cases that are not about alignment read as before.
    assert_eq!(
        realignment_after_play_text(&Pattern::default()),
        realignment_text(&Pattern::default(), BeatsPerBar::FOUR)
    );
}

fn text_for(tracks: &[(&str, StepChoice)]) -> String {
    let rows = tracks
        .iter()
        .filter_map(|(cell, step)| TrackRow::from_notation(Instrument::Kick, cell, *step))
        .collect::<Vec<_>>();
    let model = Model {
        rows,
        bpm: DEFAULT_TEMPO,
        swing: syzygy_engine::Swing::Straight,
        master: StripChoice::default(),
    };
    realignment_text(&model.pattern(), BeatsPerBar::FOUR)
}

#[test]
fn realignment_whole_numbers() {
    // Cells of 4, 3 and 5 sixteenths: lcm = 60 steps = 15 beats.
    assert_eq!(
        text_for(&[
            ("X...", StepChoice::Sixteenth),
            ("X..", StepChoice::Sixteenth),
            ("X.xx.", StepChoice::Sixteenth)
        ]),
        "Realigns every 15 beats (3¾ bars of 4/4)"
    );
    assert_eq!(
        text_for(&[
            ("X", StepChoice::Quarter),
            ("X", StepChoice::DEFAULT_TUPLET)
        ]),
        "Realigns every 4 beats (1 bar of 4/4)"
    );
}

#[test]
fn realignment_fractions() {
    // Cells of 3 and 5 sixteenths: 15 steps = 3¾ beats.
    assert_eq!(
        text_for(&[
            ("X..", StepChoice::Sixteenth),
            ("X.xx.", StepChoice::Sixteenth)
        ]),
        "Realigns every 3¾ beats (15/16 bar of 4/4)"
    );
    assert_eq!(
        text_for(&[("X.xx.", StepChoice::Sixteenth)]),
        "Realigns every 1¼ beats (5/16 bar of 4/4)"
    );
    assert_eq!(
        text_for(&[("X", StepChoice::Eighth)]),
        "Realigns every ½ beat (⅛ bar of 4/4)"
    );
    // 7/4 beats is 7/16 bar: no vulgar fraction exists for sixteenths.
    assert_eq!(
        text_for(&[("X......", StepChoice::Sixteenth)]),
        "Realigns every 1¾ beats (7/16 bar of 4/4)"
    );
    // 11 steps of 1/16 is 11/4 beats = 2¾ beats; as bars 11/16.
    assert_eq!(
        text_for(&[("X..........", StepChoice::Sixteenth)]),
        "Realigns every 2¾ beats (11/16 bar of 4/4)"
    );
    // Mixed number with no unicode glyph for its fraction.
    assert_eq!(mixed_number(Beats::new(17, 7)), "2 3/7");
}

#[test]
fn realignment_without_tracks() {
    assert_eq!(
        realignment_text(&Pattern::default(), BeatsPerBar::FOUR),
        "Overview needs a track"
    );
}

#[test]
fn realignment_in_the_bars_that_are_counted() -> Result<(), Box<dyn Error>> {
    let cell = TrackRow::from_notation(Instrument::Kick, "X.....", StepChoice::Quarter);
    let model = Model {
        rows: cell.into_iter().collect(),
        bpm: DEFAULT_TEMPO,
        swing: syzygy_engine::Swing::Straight,
        master: StripChoice::default(),
    };
    let three = BeatsPerBar::new(3).ok_or("no bar of 3")?;
    assert_eq!(
        realignment_text(&model.pattern(), three),
        "Realigns every 6 beats (2 bars of 3/4)"
    );
    Ok(())
}

#[test]
fn the_place_is_a_beat_or_what_the_metronome_counts() -> Result<(), Box<dyn Error>> {
    let bar = |beats| BeatsPerBar::new(beats).ok_or("no such bar");
    for (beats, bar, text) in [
        (0.0, bar(4)?, "Beat 1"),
        (0.99, bar(4)?, "Beat 1"),
        (41.5, bar(3)?, "Beat 42"),
        (-4.01, bar(4)?, "Count-in 4"),
        (-4.0, bar(4)?, "Last bar · 1"),
        (-3.01, bar(4)?, "Last bar · 1"),
        (-0.01, bar(4)?, "Last bar · 4"),
        // Two bars, so it counts twice to the end of one.
        (-6.0, bar(3)?, "Count-in 1"),
        (-3.5, bar(3)?, "Count-in 3"),
        (-3.0, bar(3)?, "Last bar · 1"),
        (-1.0, bar(1)?, "Last bar · 1"),
    ] {
        assert_eq!(place_text(&Position::steady(beats), bar), text, "{beats}");
    }
    // The bar was changed while a bar of 4 was counted: the click of -3 is the accent.
    let start = Position {
        start: -4.0,
        ..Position::steady(-3.0)
    };
    assert_eq!(place_text(&start, bar(3)?), "Last bar · 1");
    let heard = Position {
        count_bar: Some(bar(3)?),
        ..Position::steady(-3.01)
    };
    assert_eq!(place_text(&heard, bar(7)?), "Count-in 3");
    Ok(())
}
