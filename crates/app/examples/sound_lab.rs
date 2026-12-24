//! The panel that instruments are made in, on its own, for those who work on
//! the app.
//!
//! It is the panel of the app, with three things that only make sense here: the
//! instrument plays alone or in the starter groove, it can be compared with the
//! sounds of the kit, and it can be added to the instruments that come with the
//! app.
//!
//! ```sh
//! cargo run -p syzygy --example sound_lab
//! ```

use std::error::Error;
use std::fmt::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, ComboBox, Id, Key, RichText};
use syzygy::files::write_atomically;
use syzygy::instrument::shelf::{list_from_json, list_to_json, put};
use syzygy::instrument::{MadeInstrument, MadeSound, Name, OwnSound, SoundList, Tint, Voice};
use syzygy::maker::{SoundEdit, instrument_maker};
use syzygy::model::{Model, StepChoice, TrackRow};
use syzygy::theme;
use syzygy_audio::{Arrangement, Design, Player, builtin_names};
use syzygy_engine::{Instrument, Tempo};

/// What the instrument plays when it is alone: every strength is in it.
const ALONE: &str = "X.x.x.g.X.xgx.g.";
/// The instruments that come with the app.
const SHIPPED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/instruments.json");

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Syzygy sound lab")
            .with_inner_size([900.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Syzygy sound lab",
        options,
        Box::new(|context| {
            theme::install(&context.egui_ctx);
            Ok(Box::new(Lab::new()?))
        }),
    )
}

/// The entry for the sound bank that makes `design` one of the sounds of an
/// instrument of the kit.
fn code(name: &Name, mut design: Design) -> String {
    // A kind is called as its type is, in small letters.
    let mut family = design.kind().to_owned();
    if let Some(first) = family.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let mut code = format!(
        "design(\n    {:?},\n    Design::{family}({family} {{\n",
        name.as_str()
    );
    for knob in design.knobs() {
        // Writing to a string cannot fail.
        let _ = writeln!(code, "        {}: {:?},", knob.id, knob.value);
    }
    code.push_str("    }),\n),\n");
    code
}

/// Does what the panel asked of the sounds, and returns the chosen place.
fn edit_sounds(sounds: &mut SoundList, chosen: usize, edit: SoundEdit) -> usize {
    match edit {
        SoundEdit::Choose(place) => place,
        SoundEdit::Add => sounds.add_like(chosen).unwrap_or(chosen),
        SoundEdit::Remove(place) => {
            sounds.remove(place);
            chosen.min(sounds.last())
        }
    }
}

/// Adds `made` to the list in the file at `path`, in the place of one with the same name.
fn add_to_app(path: &Path, made: Arc<MadeInstrument>) -> Result<String, Box<dyn Error>> {
    let mut list = list_from_json(&std::fs::read(path)?)?;
    let done = format!(
        "{} comes with the app now. Start the app again to find it in the list of instruments.",
        made.name
    );
    put(&mut list, made);
    write_atomically(path, list_to_json(&list)?.as_bytes())?;
    Ok(done)
}

struct Lab {
    player: Player,
    made: MadeInstrument,
    /// The sound of it that is changed and heard.
    chosen: usize,
    in_groove: bool,
    /// The instrument of the kit that it is compared with, and stands in for in the groove.
    rival: Instrument,
    /// A sound of the rival to hear in its place.
    instead: Option<usize>,
    /// What went wrong with the sound output last, if anything.
    problem: Option<String>,
    /// How adding it to the app went.
    added: Option<Result<String, String>>,
}

impl Lab {
    fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let rival = Instrument::Ride;
        let mut lab = Self {
            player: Player::new(Tempo::new(100)?)?,
            made: MadeInstrument {
                name: Name::new("My instrument")?,
                tint: Tint::Sand,
                key: rival.key(),
                sounds: MadeSound::like(rival, 0).into(),
            },
            chosen: 0,
            in_groove: false,
            rival,
            instead: None,
            problem: None,
            added: None,
        };
        lab.refresh();
        Ok(lab)
    }

    /// Makes the sound again and hands it to the player.
    fn refresh(&mut self) {
        self.problem = self.arrange().err().map(|error| error.to_string());
    }

    fn arrange(&mut self) -> Result<(), Box<dyn Error>> {
        let rate = self.player.sample_rate();
        let sound = match self.instead {
            Some(variant) => OwnSound::Builtin(self.rival, variant),
            None => OwnSound::Made(self.made.sounds.get(self.chosen).design),
        }
        .sounds(rate);
        let made = Arc::new(self.made.clone());
        // Alone, or in the place of its rival in the groove that the app starts with.
        let groove = Model::default();
        let mut rows = if self.in_groove {
            groove.rows
        } else {
            Vec::new()
        };
        if rows.iter().all(|row| row.instrument != self.rival) {
            rows.extend(TrackRow::from_notation(
                self.rival,
                ALONE,
                StepChoice::Sixteenth,
            ));
        }
        let mut tracks = Vec::new();
        let mut strips = Vec::new();
        for mut row in rows {
            let sounds = if row.instrument == self.rival {
                row.set_instrument(Arc::clone(&made));
                sound.clone()
            } else if let Voice::Own(own) = row.voice() {
                own.sounds(rate)
            } else {
                // A sound from a file, which the starter groove has none of.
                continue;
            };
            strips.push(row.strip.to_settings());
            tracks.push((row.to_track(groove.bpm), sounds));
        }
        let arrangement = Arrangement::from_tracks(tracks)?.with_strips(strips);
        Ok(self.player.set_arrangement(arrangement)?)
    }

    fn toggle(&mut self) {
        let done = if self.player.is_playing() {
            self.player.stop()
        } else {
            self.player.play()
        };
        self.problem = done.err().map(|error| error.to_string());
    }

    /// Draws Play and what is heard. Returns whether that changed.
    fn listening(&mut self, ui: &mut egui::Ui) -> bool {
        let before = (self.in_groove, self.rival, self.instead);
        ui.horizontal_wrapped(|ui| {
            let label = if self.player.is_playing() {
                "Stop"
            } else {
                "Play"
            };
            if ui.button(label).on_hover_text("Space").clicked() {
                self.toggle();
            }
            ui.selectable_value(&mut self.in_groove, false, "Alone");
            ui.selectable_value(&mut self.in_groove, true, "In the groove");
            ui.separator();
            ui.selectable_value(&mut self.instead, None, "This instrument");
            ui.label("or");
            ComboBox::from_id_salt("rival")
                .selected_text(self.rival.name())
                .show_ui(ui, |ui| {
                    for instrument in Instrument::ALL {
                        ui.selectable_value(&mut self.rival, instrument, instrument.name());
                    }
                })
                .response
                .accessible_name("Compare with");
            for (variant, name) in builtin_names(self.rival).enumerate() {
                ui.selectable_value(&mut self.instead, Some(variant), name);
            }
        });
        if self.rival != before.1 {
            self.instead = None;
        }
        (self.in_groove, self.rival, self.instead) != before
    }

    /// Draws what can be done with the instrument when it is good.
    fn finished(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Add to the app")
                .on_hover_text("Writes it into crates/app/assets/instruments.json")
                .clicked()
            {
                let added = add_to_app(Path::new(SHIPPED), Arc::new(self.made.clone()));
                self.added = Some(added.map_err(|error| error.to_string()));
            }
            if ui
                .button("Copy code")
                .on_hover_text(
                    "To make it one of the sounds of a kit instrument, in the sound bank",
                )
                .clicked()
            {
                let sound = self.made.sounds.get(self.chosen);
                ui.ctx().copy_text(code(&sound.name, sound.design));
            }
        });
        match &self.added {
            Some(Ok(done)) => ui.label(done),
            Some(Err(problem)) => ui.colored_label(ui.visuals().error_fg_color, problem),
            None => ui.label(RichText::new("Adding it changes a file of this project.").weak()),
        };
    }
}

impl eframe::App for Lab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let typing = ui.ctx().egui_wants_keyboard_input();
        if !typing && ui.input(|input| input.key_pressed(Key::Space)) {
            self.toggle();
        }
        let mut changed = false;
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().window_fill()))
            .show(ui, |ui| {
                changed |= self.listening(ui);
                ui.separator();
                let id = Id::NULL.with("sound lab");
                let chosen = Some(self.chosen);
                let panel = instrument_maker(ui, id, "Lab", &self.made, chosen, &|_| false);
                // Whoever changes something wants to hear it.
                if panel.made.is_some() || panel.sound.is_some() {
                    self.instead = None;
                    changed = true;
                }
                if let Some(made) = panel.made {
                    self.made = made;
                }
                if let Some(edit) = panel.sound {
                    self.chosen = edit_sounds(&mut self.made.sounds, self.chosen, edit);
                }
                ui.separator();
                self.finished(ui);
                if let Some(problem) = &self.problem {
                    ui.colored_label(ui.visuals().error_fg_color, problem);
                }
            });
        if changed {
            self.refresh();
        }
        // The player answers Play and Stop a moment later.
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(name: &str, design: Design) -> Result<Arc<MadeInstrument>, Box<dyn Error>> {
        Ok(Arc::new(MadeInstrument {
            name: Name::new(name)?,
            tint: Tint::Brown,
            key: Instrument::Snare.key(),
            sounds: MadeSound {
                name: Name::new("Dry")?,
                design,
                file: None,
            }
            .into(),
        }))
    }

    #[test]
    fn an_instrument_can_be_added_to_the_app() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join("instruments.json");
        std::fs::copy(SHIPPED, &path)?;
        let before = list_from_json(&std::fs::read(&path)?)?;
        let [first, second, ..] = Design::STARTS;
        add_to_app(&path, made("Lab one", first.1)?)?;
        add_to_app(&path, made("Lab two", first.1)?)?;
        // The same name again is a new version of it.
        add_to_app(&path, made("Lab one", second.1)?)?;
        let after = list_from_json(&std::fs::read(&path)?)?;
        let (kept, new) = after.split_at(before.len());
        assert_eq!(kept, before);
        assert_eq!(new, [made("Lab one", second.1)?, made("Lab two", first.1)?]);
        Ok(())
    }

    #[test]
    fn sounds_are_added_chosen_and_removed() {
        let mut sounds = SoundList::from(MadeSound::like(Instrument::Ride, 0));
        assert_eq!(edit_sounds(&mut sounds, 0, SoundEdit::Add), 1);
        assert_eq!(edit_sounds(&mut sounds, 1, SoundEdit::Choose(0)), 0);
        assert_eq!(edit_sounds(&mut sounds, 1, SoundEdit::Remove(1)), 0);
        assert_eq!(sounds.count(), 1);
    }

    #[test]
    fn the_code_is_an_entry_for_the_sound_bank() -> Result<(), Box<dyn Error>> {
        let bell = Design::from_knobs("bell", [("pitch_hz", 562.0), ("level", 0.75)])?;
        let expected = r#"design(
    "Dry",
    Design::Bell(Bell {
        pitch_hz: 562.0,
        seconds: 0.05,
        clank: 0.0,
        overtones: 0.0,
        stick: 0.0,
        brightness: 0.0,
        level: 0.75,
    }),
),
"#;
        assert_eq!(code(&Name::new("Dry")?, bell), expected);
        Ok(())
    }
}
