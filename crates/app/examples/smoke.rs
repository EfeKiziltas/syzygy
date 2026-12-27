//! Plays a three-limb pattern for three seconds and prints the position.

use std::error::Error;
use std::thread::sleep;
use std::time::Duration;

use syzygy_audio::{Arrangement, SoundSet};
use syzygy_document::instrument::kit::Kit;
use syzygy_engine::{Articulation, Cell, Pattern, StepDuration, Tempo, Track};
use syzygy_player::Player;

fn track(instrument: Articulation, cell: &str) -> Result<Track, Box<dyn Error>> {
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
        (Articulation::Kick, "X..."),
        (Articulation::HatPedal, "X.."),
        (Articulation::RideBell, "X.xx."),
    ];
    let mut tracks = Vec::new();
    let mut sounds: Vec<SoundSet> = Vec::new();
    let kit = Kit::shipped();
    for (stroke, cell) in parts {
        tracks.push(track(stroke, cell)?);
        let preset = kit.preset(stroke).ok_or("stroke missing from the kit")?;
        sounds.push(preset.sound(kit).design.sounds(rate));
    }
    let pattern = Pattern { tracks };
    player.set_arrangement(Arrangement::new(pattern, sounds)?)?;
    player.play()?;
    for _ in 0..6 {
        sleep(Duration::from_millis(500));
        println!(
            "{:?}, position: {:.3} beats",
            player.transport(),
            player.position_beats()
        );
    }
    player.stop()?;
    sleep(Duration::from_millis(300));
    println!("after Stop: {:?}", player.transport());
    Ok(())
}
