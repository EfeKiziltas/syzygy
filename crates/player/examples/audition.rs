//! Plays every built-in sound of one instrument, to listen to while working on
//! them: for each sound a bar of ghost strokes, one of strokes and one of
//! accents, then a rhythm that mixes the three.
//!
//! ```sh
//! cargo run -p syzygy-player --example audition -- cowbell
//! ```

#![expect(
    clippy::disallowed_macros,
    clippy::disallowed_methods,
    reason = "a program for the terminal: only the player's own thread must not wait"
)]

use std::error::Error;
use std::thread::sleep;
use std::time::Duration;

use syzygy_audio::{Arrangement, builtin_names, builtin_sound};
use syzygy_engine::{Instrument, Pattern, StepDuration, Tempo, Track};
use syzygy_player::Player;

/// Three bars of quarter notes and one of sixteenths, all in sixteenth steps.
const CELL: &str = "g...g...g...g...x...x...x...x...X...X...X...X...X.ggx.g.X.ggxgx.";
/// How long the cell takes at [`BPM`].
const LENGTH: Duration = Duration::from_secs(8);
const BPM: u16 = 120;

fn main() -> Result<(), Box<dyn Error>> {
    let id = std::env::args().nth(1).unwrap_or_default();
    let known = Instrument::ALL.map(Instrument::id).join(", ");
    let instrument = Instrument::from_id(&id).ok_or(format!("name one of: {known}"))?;

    let mut player = Player::new(Tempo::new(BPM)?)?;
    for (variant, name) in builtin_names(instrument).enumerate() {
        println!("{instrument}: {name}");
        let track = Track {
            part: instrument.into(),
            cell: CELL.parse()?,
            step: StepDuration::SIXTEENTH,
        };
        let sounds = builtin_sound(instrument, variant, player.sample_rate());
        let pattern = Pattern {
            tracks: vec![track],
        };
        player.set_arrangement(Arrangement::new(pattern, vec![sounds])?)?;
        player.play()?;
        sleep(LENGTH);
        player.stop()?;
        sleep(Duration::from_millis(700));
    }
    Ok(())
}
