//! The panel that instruments are made in, on its own, for those who work on
//! the app.
//!
//! It works like the panel of the app, and keeps to the list of instruments that
//! come with the app. Only here: the instrument plays alone or in the starter
//! groove, it can be compared with the sounds of the kit, and its sound can be
//! copied as code.
//!
//! ```sh
//! cargo run -p syzygy --example sound_lab
//! ```

use std::error::Error;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, ComboBox, Id};
use syzygy::instrument::shelf::Shelf;
use syzygy::instrument::{MadeInstrument, Name, OwnSound, Voice};
use syzygy::maker::{focus_chosen_sound, instrument_maker, new_instrument_list};
use syzygy::maker_footer::{listen_button, shelf_footer};
use syzygy::model::{Model, StepChoice, TrackRow};
use syzygy::theme;
use syzygy::widgets::{by_key, drop_down, space_was_pressed};
use syzygy_audio::{Arrangement, Design, Player, Start, builtin_names};
use syzygy_engine::{Instrument, Step, Tempo};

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

/// A new instrument made from `start`, as the app makes one, under a name that
/// `shelf` does not have.
fn fresh(start: Start, shelf: &Shelf) -> Option<Arc<MadeInstrument>> {
    let mut model = Model {
        rows: Vec::new(),
        ..Model::default()
    };
    let place = model.add_made(start, &|name| shelf.has(name))?;
    model.made_of(place)
}

struct Lab {
    player: Player,
    /// The instruments that come with the app.
    shelf: Shelf,
    /// Why that list cannot be read, if it cannot.
    unreadable: Option<String>,
    made: Arc<MadeInstrument>,
    /// It is not as it was when it was opened or begun.
    touched: bool,
    /// The last instrument that was left with changes that were not saved.
    left: Option<Arc<MadeInstrument>>,
    /// The sound of it that is changed and heard.
    chosen: usize,
    in_groove: bool,
    /// The instrument of the kit that it is compared with, and stands in for in the groove.
    rival: Instrument,
    /// A sound of the rival to hear in its place.
    instead: Option<usize>,
    /// The track that the instrument is heard on.
    place: usize,
    /// The instrument is to be heard once, when the mouse is let go of.
    hear_next: bool,
    /// What went wrong with the sound output last, if anything.
    problem: Option<String>,
    /// How the last change of the list went.
    said: Option<Result<String, String>>,
}

impl Lab {
    fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let rival = Instrument::Ride;
        let (shelf, problem) = Shelf::open_app(SHIPPED.into());
        let made = fresh(Start::Ride, &shelf).ok_or("there is no room for a track")?;
        let mut lab = Self {
            player: Player::new(Tempo::new(100)?)?,
            shelf,
            unreadable: problem.map(|problem| problem.to_string()),
            made,
            touched: false,
            left: None,
            chosen: 0,
            in_groove: false,
            rival,
            instead: None,
            place: 0,
            hear_next: false,
            problem: None,
            said: None,
        };
        lab.refresh();
        Ok(lab)
    }

    /// The synthesised sound that is heard in the place of the instrument.
    fn heard(&self) -> OwnSound {
        match self.instead {
            Some(variant) => OwnSound::Builtin(self.rival, variant),
            None => OwnSound::Made(self.made.sounds.get(self.chosen).design),
        }
    }

    /// Has the instrument heard once.
    fn listen(&mut self) {
        let done = self.player.strike(self.place, Step::Accent);
        self.problem = done.err().map(|error| error.to_string());
    }

    /// Makes the sound again and hands it to the player.
    fn refresh(&mut self) {
        self.problem = self.arrange().err().map(|error| error.to_string());
    }

    fn arrange(&mut self) -> Result<(), Box<dyn Error>> {
        let rate = self.player.sample_rate();
        let sound = self.heard().sounds(rate);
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
                self.place = tracks.len();
                row.set_instrument(Arc::clone(&self.made));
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

    /// Goes on with `made`. An instrument with changes that were not saved can be
    /// opened again, as there is no Undo here.
    fn change_to(&mut self, made: Arc<MadeInstrument>) {
        let before = std::mem::replace(&mut self.made, made);
        if self.touched && !self.shelf.own().contains(&before) {
            self.left = Some(before);
        }
        (self.touched, self.chosen, self.instead, self.said) = (false, 0, None, None);
    }

    /// The list of the instruments that can be changed again, and which one was picked.
    fn open_list(&self, ui: &mut egui::Ui) -> Option<Arc<MadeInstrument>> {
        let list = ComboBox::from_id_salt("open").selected_text("Open");
        let picked = drop_down(ui, list, "Open", |ui| {
            let left = self.left.iter().map(|made| (made, " (not saved)"));
            let kept = self.shelf.own().iter().map(|made| (made, ""));
            left.chain(kept)
                .filter(|(made, note)| {
                    let name = format!("{}{note}", made.name);
                    ui.selectable_label(**made == self.made, name).clicked()
                })
                .last()
                .map(|(made, _)| Arc::clone(made))
        });
        picked.inner
    }

    /// Draws Play, what is heard and the lists of instruments. Returns whether
    /// the first two changed, and the instrument that was picked.
    fn listening(&mut self, ui: &mut egui::Ui) -> (bool, Option<Arc<MadeInstrument>>) {
        let before = (self.in_groove, self.rival, self.instead);
        let mut picked = None;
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
            let new = new_instrument_list(ui).inner;
            let new = new.and_then(|start| fresh(start, &self.shelf));
            picked = self.open_list(ui).or(new);
        });
        ui.horizontal_wrapped(|ui| {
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
        let changed = (self.in_groove, self.rival, self.instead) != before;
        (changed, picked)
    }

    /// Draws what can be done with the instrument when it is good.
    fn finished(&mut self, ui: &mut egui::Ui, panel: Id) {
        ui.horizontal_wrapped(|ui| {
            if listen_button(ui, "Lab", true) {
                self.hear_next = true;
            }
            let choice = shelf_footer(ui, "Lab", &self.made, &self.shelf, &|_| false);
            if let Some(choice) = choice {
                let done = choice.carry_out(&mut self.shelf, &self.made);
                let done = done.map(|(made, said)| {
                    self.made = made;
                    format!("{said}. Start Syzygy again to see the change.")
                });
                self.said = Some(done.map_err(|error| error.to_string()));
                // The button that was pressed is another one now.
                if by_key(ui) {
                    focus_chosen_sound(ui.ctx(), panel);
                }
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
        match &self.said {
            Some(Ok(done)) => {
                ui.label(done);
            }
            Some(Err(problem)) => {
                ui.colored_label(ui.visuals().error_fg_color, problem);
            }
            None => {}
        }
        for problem in [&self.unreadable, &self.problem].into_iter().flatten() {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
    }
}

impl eframe::App for Lab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let typing = ui.ctx().egui_wants_keyboard_input();
        if !typing && ui.input(space_was_pressed) {
            self.toggle();
        }
        let mut changed = false;
        let mut picked = None;
        let before = self.heard();
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().window_fill()))
            .show(ui, |ui| {
                (changed, picked) = self.listening(ui);
                ui.separator();
                let id = Id::NULL.with("sound lab");
                let chosen = Some(self.chosen);
                let panel = instrument_maker(ui, id, "Lab", &self.made, chosen, &|_| false);
                if panel.made.is_some() || panel.sound.is_some() {
                    self.instead = None;
                    self.touched = true;
                    changed = true;
                }
                if let Some(made) = panel.made {
                    self.made = Arc::new(made);
                }
                if let Some(edit) = panel.sound {
                    let sounds = &mut Arc::make_mut(&mut self.made).sounds;
                    self.chosen = edit.apply(sounds, self.chosen);
                }
                ui.separator();
                self.finished(ui, id);
            });
        let is_other = picked.is_some();
        if let Some(made) = picked {
            self.change_to(made);
            ui.ctx().request_repaint();
        }
        if changed || is_other {
            self.refresh();
            // As in the app: another instrument, or a change of how it sounds, is
            // heard once while stopped.
            let new = is_other || self.heard() != before;
            self.hear_next |= new && self.problem.is_none() && !self.player.is_playing();
        }
        // The press that ends the typing of a number may be on Listen: one stroke.
        if self.hear_next && !ui.input(|input| input.pointer.any_down()) {
            self.hear_next = false;
            self.listen();
        }
        // The player answers Play and Stop a moment later.
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
