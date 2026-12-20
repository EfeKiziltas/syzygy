//! Plays a three-limb pattern for three seconds and prints the position.

use std::error::Error;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use drumapp_audio::{Arrangement, Player, Sound, synthesise, variant_name};
use drumapp_engine::{Cell, Instrument, Pattern, StepDuration, Tempo, Track};

fn track(instrument: Instrument, cell: &str) -> Result<Track, Box<dyn Error>> {
    Ok(Track {
        instrument,
        cell: cell.parse::<Cell>()?,
        step: StepDuration::SIXTEENTH,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut player = Player::new(Tempo::new(100)?)?;
    let rate = player.sample_rate();
    println!("sample rate: {rate} Hz");
    let pattern = Pattern {
        tracks: vec![
            track(Instrument::Kick, "X...")?,
            track(Instrument::HiHat, "X..")?,
            track(Instrument::RideBell, "X.xx.")?,
        ],
    };
    // Each track picks one of its instrument's built-in sounds (the second one here).
    let sounds: Vec<Sound> = pattern
        .tracks
        .iter()
        .map(|track| {
            println!(
                "{}: {}",
                track.instrument,
                variant_name(track.instrument, 1)
            );
            Arc::from(synthesise(track.instrument, 1, rate))
        })
        .collect();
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
