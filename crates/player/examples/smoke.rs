//! Plays a three-limb pattern for three seconds and prints the position.

#![expect(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    reason = "a program for the terminal: only the player's own thread must not wait"
)]

use std::error::Error;
use std::thread::sleep;
use std::time::Duration;

use syzygy_audio::{Arrangement, SoundSet, builtin_name, builtin_sound};
use syzygy_engine::{Cell, Instrument, Pattern, StepDuration, Tempo, Track};
use syzygy_player::Player;

fn track(instrument: Instrument, cell: &str) -> Result<Track, Box<dyn Error>> {
    Ok(Track {
        part: instrument.into(),
        cell: cell.parse::<Cell>()?,
        step: StepDuration::SIXTEENTH,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut player = Player::new(Tempo::new(100)?)?;
    let rate = player.sample_rate();
    println!("sample rate: {rate} Hz");
    let parts = [
        (Instrument::Kick, "X..."),
        (Instrument::HiHat, "X.."),
        (Instrument::RideBell, "X.xx."),
    ];
    let mut tracks = Vec::new();
    let mut sounds: Vec<SoundSet> = Vec::new();
    for (instrument, cell) in parts {
        // Each track picks one of its instrument's built-in sounds (the second one here).
        println!("{instrument}: {}", builtin_name(instrument, 1));
        tracks.push(track(instrument, cell)?);
        sounds.push(builtin_sound(instrument, 1, rate));
    }
    let pattern = Pattern { tracks };
    player.set_arrangement(Arrangement::new(pattern, sounds)?)?;
    player.play()?;
    for _ in 0..6 {
        sleep(Duration::from_millis(500));
        println!(
            "playing: {}, position: {:.3} beats",
            player.is_playing(),
            player.position_beats()
        );
    }
    player.stop()?;
    sleep(Duration::from_millis(300));
    println!("stopped, playing: {}", player.is_playing());
    Ok(())
}
