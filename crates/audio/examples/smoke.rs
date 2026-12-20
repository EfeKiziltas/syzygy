//! Plays a three-limb pattern for three seconds and prints the position.

use std::error::Error;
use std::thread::sleep;
use std::time::Duration;

use drumapp_audio::Player;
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
    println!("sample rate: {} Hz", player.sample_rate());
    player.set_pattern(Pattern {
        tracks: vec![
            track(Instrument::Kick, "X...")?,
            track(Instrument::HiHat, "X..")?,
            track(Instrument::RideBell, "X.xx.")?,
        ],
    })?;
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
