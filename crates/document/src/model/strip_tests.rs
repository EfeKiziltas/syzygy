//! Tests of volumes and equalizers.

use syzygy_audio::{EqSettings, MAX_GAIN_DB, StripSettings};

use super::{EqChoice, StripChoice};
use crate::fixtures::sixteenths;

#[test]
fn the_master_and_an_added_track_start_neutral() {
    let mut model = sixteenths(&[]);
    assert!(model.master.is_neutral());
    assert!(model.master.eq.is_flat());
    assert!(model.master.to_settings().is_neutral());
    model.add_row();
    assert_eq!(
        model.rows.first().map(|row| row.strip.is_neutral()),
        Some(true)
    );
}

#[test]
fn eq_values_are_clamped() {
    let mut strip = StripChoice::default();
    strip.set_eq(100, -100, 5);
    assert_eq!(strip.eq, EqChoice::new(12, -12, 5));
    assert_eq!((strip.eq.low, strip.eq.mid, strip.eq.high), (12, -12, 5));
    strip.set_eq(i8::MIN, i8::MAX, 0);
    assert_eq!(strip.eq, EqChoice::new(-12, 12, 0));
}

#[test]
fn the_audio_limit_is_not_tighter_than_the_model_limit() {
    let top = EqChoice::new(i8::MAX, i8::MAX, i8::MAX).to_settings();
    assert_eq!(
        top.low_db().to_bits(),
        f32::from(EqChoice::MAX_DB).to_bits()
    );
    assert!(top.low_db() <= MAX_GAIN_DB);
}

#[test]
fn reset_eq_makes_it_flat() {
    let mut strip = StripChoice::default();
    strip.set_eq(3, -4, 5);
    assert!(!strip.eq.is_flat());
    assert!(!strip.is_neutral());
    strip.reset_eq();
    assert!(strip.eq.is_flat());
    assert_eq!(strip.eq, EqChoice::default());
    assert!(strip.is_neutral());
}

#[test]
fn eq_converts_to_audio_settings() {
    let settings = EqChoice::new(-12, 0, 7).to_settings();
    assert_eq!(settings, EqSettings::new(-12.0, 0.0, 7.0));
    assert!(!settings.is_flat());
    assert!(!EqChoice::new(0, 1, 0).is_flat());
}

#[test]
fn the_audio_side_gets_the_volume_and_the_equalizer() {
    let strip = StripChoice::new(80, EqChoice::new(1, 2, 3));
    let settings = StripSettings::new(strip.volume.gain(), EqSettings::new(1.0, 2.0, 3.0));
    assert_eq!(strip.to_settings(), settings);
    assert_eq!(StripChoice::default().to_settings(), StripSettings::NEUTRAL);
}

#[test]
fn a_neutral_strip_is_full_volume_and_flat() {
    assert!(!StripChoice::new(99, EqChoice::default()).is_neutral());
    assert!(!StripChoice::new(100, EqChoice::new(0, 0, 1)).is_neutral());
}
