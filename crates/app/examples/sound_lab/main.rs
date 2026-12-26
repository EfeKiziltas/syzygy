//! The panel that instruments are made in, on its own, for those who work on
//! the app.
//!
//! It works like the panel of the app, and keeps to what comes with the app: the
//! sounds of the kit, and the list of instruments beside it. Only here: the
//! instrument plays alone or in the starter groove, it can be compared with the
//! sounds of the kit, and its sound can be copied as code.
//!
//! ```sh
//! cargo run -p syzygy --example sound_lab
//! ```

mod audition;

use audition::Audition;

use std::error::Error;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, ComboBox, Id};
use syzygy::maker::{
    Parts, instrument_maker, kit_sound_list, new_instrument_list, pass_to_chosen_sound,
};
use syzygy::maker_footer::{listen_button, shelf_footer};
use syzygy::theme;
use syzygy::widgets::{drop_down, space_was_pressed};
use syzygy_audio::{Design, Transport};
use syzygy_document::instrument::kit::{KIT_FILE, Kit, Preset};
use syzygy_document::instrument::shelf::{SHIPPED_FILE, Shelf};
use syzygy_document::instrument::{MadeInstrument, MadeSound, Name, SoundList, Tint};
use syzygy_engine::{Articulation, Instrument, PercussionKey, Step};
use syzygy_player::Player;

/// What the instrument plays when it is alone: every strength is in it.
const ALONE: &str = "X.x.x.g.X.xgx.g.";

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

/// `design` as it is written in the code, for a sound that is no instrument.
fn code(mut design: Design) -> String {
    // A kind is called as its type is, in small letters.
    let mut family = design.kind().to_owned();
    if let Some(first) = family.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let mut code = format!("Design::{family}({family} {{\n");
    for knob in design.knobs() {
        // Writing to a string cannot fail.
        let _ = writeln!(code, "    {}: {:?},", knob.id, knob.value);
    }
    code.push_str("})\n");
    code
}

/// A new instrument made from `start`, as the app makes one, under a name that
/// `shelf` does not have.
fn fresh(kit: &Kit, start: Preset, shelf: &Shelf) -> Arc<MadeInstrument> {
    Arc::new(MadeInstrument::from_preset(kit, start, &[], &|name| {
        shelf.has(name)
    }))
}

/// What the lab works on.
#[derive(Clone, PartialEq)]
struct Work {
    made: Arc<MadeInstrument>,
    /// Which one of the kit it is. `None` is for one that is kept on the list.
    of_kit: Option<Instrument>,
}

fn kit_instrument(instrument: Instrument, sounds: SoundList) -> Arc<MadeInstrument> {
    Arc::new(MadeInstrument {
        name: Name::free(instrument.name(), |_| false),
        tint: Tint::Sand,
        sounds,
    })
}

impl Work {
    fn of_kit(kit: &Kit, instrument: Instrument) -> Self {
        Self {
            made: kit_instrument(instrument, kit.sounds(instrument).clone()),
            of_kit: Some(instrument),
        }
    }

    fn family(&self, chosen: usize) -> Option<Instrument> {
        self.of_kit.or_else(|| {
            self.made
                .sounds
                .get(chosen)
                .articulation
                .map(|s| s.info().instrument)
        })
    }
}

impl From<Arc<MadeInstrument>> for Work {
    fn from(made: Arc<MadeInstrument>) -> Self {
        Self { made, of_kit: None }
    }
}

struct Lab {
    player: Player,
    audition: Audition,
    /// The sounds of the kit, as they are in the source code.
    kit: Kit,
    /// The other instruments that come with the app.
    shelf: Shelf,
    /// Why one of those cannot be read, if it cannot.
    unreadable: Vec<String>,
    work: Work,
    /// It is not as it was when it was opened or begun.
    touched: bool,
    /// The last instrument that was left with changes that were not saved.
    left: Option<Work>,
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

/// Renaming or recolouring an instrument leaves the player alone.
fn tone(sound: &MadeSound) -> (Design, Option<Articulation>, PercussionKey) {
    (sound.design, sound.articulation, sound.key)
}

impl Lab {
    fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let rival = Instrument::Ride;
        let (shelf, problem) = Shelf::open_app(SHIPPED_FILE.into());
        let mut unreadable: Vec<_> = problem.iter().map(ToString::to_string).collect();
        let kit = Kit::open(KIT_FILE.as_ref()).unwrap_or_else(|problem| {
            unreadable.push(problem.to_string());
            Kit::shipped().clone()
        });
        let made = fresh(&kit, Preset::first(rival), &shelf);
        let audition = Audition::new()?;
        let mut lab = Self {
            player: Player::new(audition.bpm())?,
            audition,
            kit,
            shelf,
            unreadable,
            work: made.into(),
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

    fn heard(&self) -> &MadeSound {
        match self.instead {
            Some(place) => self.kit.sounds(self.rival).get(place),
            None => self.work.made.sounds.get(self.chosen),
        }
    }

    /// Has the instrument heard once.
    fn listen(&mut self) {
        let done = self.player.strike(self.place, Step::Accent);
        self.problem = done.err().map(|error| error.to_string());
    }

    fn refresh(&mut self) {
        self.problem = self.arrange().err().map(|error| error.to_string());
    }

    fn arrange(&mut self) -> Result<(), Box<dyn Error>> {
        let selected = self.heard().clone();
        let (mix, place) = self.audition.prepare(
            &self.kit,
            self.rival,
            &selected,
            self.in_groove,
            self.player.sample_rate(),
        )?;
        self.player.set_arrangement(mix)?;
        self.place = place;
        Ok(())
    }

    fn toggle(&mut self) {
        let done = match self.player.transport() {
            Transport::Stopped => self.player.play(),
            Transport::CountingIn | Transport::Playing => self.player.stop(),
        };
        self.problem = done.err().map(|error| error.to_string());
    }

    /// Whether `work` is in the source code as it is now.
    fn is_saved(&self, work: &Work) -> bool {
        match work.of_kit {
            Some(instrument) => *self.kit.sounds(instrument) == work.made.sounds,
            None => self.shelf.own().contains(&work.made),
        }
    }

    /// Goes on with `work`. An instrument with changes that were not saved can be
    /// opened again, as there is no Undo here.
    fn change_to(&mut self, work: Work) {
        // One of the kit plays its own part of the groove.
        self.rival = work.family(0).unwrap_or(self.rival);
        let before = std::mem::replace(&mut self.work, work);
        if self.touched && !self.is_saved(&before) {
            self.left = Some(before);
        }
        (self.touched, self.chosen, self.instead, self.said) = (false, 0, None, None);
    }

    /// The list of the instruments that can be changed again, and which one was picked.
    fn open_list(&self, ui: &mut egui::Ui) -> Option<Work> {
        let list = ComboBox::from_id_salt("open").selected_text("Open");
        let picked = drop_down(ui, list, "Open", |ui| {
            let left = self.left.iter().map(|work| (work.clone(), " (not saved)"));
            let kit = Instrument::ALL.map(|instrument| Work::of_kit(&self.kit, instrument));
            let kit = kit.into_iter().map(|work| (work, " (the kit)"));
            let kept = self.shelf.own().iter().cloned();
            let kept = kept.map(|made| (Work::from(made), ""));
            left.chain(kit)
                .chain(kept)
                .filter(|(work, note)| {
                    let name = format!("{}{note}", work.made.name);
                    ui.selectable_label(*work == self.work, name).clicked()
                })
                .last()
                .map(|(work, _)| work)
        });
        picked.inner
    }

    /// Draws Play, what is heard and the lists of instruments. Returns whether
    /// the first two changed, and the instrument that was picked.
    fn listening(&mut self, ui: &mut egui::Ui) -> (bool, Option<Work>) {
        let before = (self.in_groove, self.rival, self.instead);
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            let label = match self.player.transport() {
                Transport::Stopped => "Play",
                Transport::CountingIn | Transport::Playing => "Stop",
            };
            if ui.button(label).on_hover_text("Space").clicked() {
                self.toggle();
            }
            ui.selectable_value(&mut self.in_groove, false, "Alone");
            ui.selectable_value(&mut self.in_groove, true, "In the groove");
            ui.separator();
            let new = new_instrument_list(ui, &self.kit).inner;
            let new = new.map(|start| fresh(&self.kit, start, &self.shelf));
            picked = self.open_list(ui).or(new.map(Work::from));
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
            if self.rival != before.1 {
                self.instead = None;
            }
            let name = self.instead.map_or_else(
                || "Kit sound…".into(),
                |i| self.kit.sounds(self.rival).get(i).kit_label(),
            );
            let list = ComboBox::from_id_salt("comparison sound")
                .selected_text(name.as_ref())
                .width(168.0)
                .height(340.0)
                .truncate();
            let preset = drop_down(ui, list, "Comparison sound", |ui| {
                kit_sound_list(ui, &self.kit, self.rival, self.instead)
            });
            if let Some(preset) = preset.inner {
                self.instead = Some(preset.variant());
            }
        });
        let changed = (self.in_groove, self.rival, self.instead) != before;
        (changed, picked)
    }

    /// Edit the selected instrument, leaving the comparison on screen until
    /// the sound itself changes. Return whether the backing band changed.
    fn editor(&mut self, ui: &mut egui::Ui) -> bool {
        let id = Id::NULL.with("sound lab");
        let parts = match self.work.of_kit {
            Some(instrument) => Parts::Kit(instrument),
            None => Parts::All(&|_| false),
        };
        let made = &self.work.made;
        let panel = instrument_maker(ui, id, "Lab", made, parts, Some(self.chosen), &self.kit);
        let original = self.work.family(self.chosen);
        let before = tone(made.sounds.get(self.chosen));
        self.touched |= panel.made.is_some() || panel.sound.is_some();
        if let Some(made) = panel.made {
            self.work.made = Arc::new(made);
        }
        if let Some(edit) = panel.sound {
            let sounds = &mut Arc::make_mut(&mut self.work.made).sounds;
            self.chosen = edit.apply(sounds, self.chosen, &self.kit);
        }
        if panel.sound.is_some() || tone(self.work.made.sounds.get(self.chosen)) != before {
            self.instead = None;
        }
        let family = self.work.family(self.chosen);
        if family != original {
            self.rival = family.unwrap_or(self.rival);
        }
        ui.separator();
        self.finished(ui, id) || family != original
    }

    /// Where an instrument stands with the list, and what came of the button that was
    /// pressed.
    fn list_footer(&mut self, ui: &mut egui::Ui) -> Option<Result<String, String>> {
        let choice = shelf_footer(ui, "Lab", &self.work.made, &self.shelf, &|_| false)?;
        let done = choice.carry_out(&mut self.shelf, &self.work.made);
        let done = done.map(|(made, said)| {
            self.work.made = made;
            said
        });
        Some(done.map_err(|error| error.to_string()))
    }

    /// The same for `instrument`, which is one of the kit.
    fn kit_footer(
        &mut self,
        ui: &mut egui::Ui,
        instrument: Instrument,
    ) -> Option<Result<String, String>> {
        if self.is_saved(&self.work) {
            ui.weak("As in the kit");
            return None;
        }
        ui.weak("Not as in the kit");
        let button = ui.button("Save to the kit");
        let help = "Writes it into crates/document/assets/kit.json";
        button.on_hover_text(help).clicked().then(|| {
            let sounds = &self.work.made.sounds;
            let done = self.kit.keep(KIT_FILE.as_ref(), instrument, sounds);
            done.map(|()| format!("{instrument} is saved in the kit"))
                .map_err(|error| error.to_string())
        })
    }

    /// Draws what can be done with the instrument when it is good.
    fn finished(&mut self, ui: &mut egui::Ui, panel: Id) -> bool {
        let mut reread_kit = false;
        ui.horizontal_wrapped(|ui| {
            if listen_button(ui, "Lab", true) {
                self.hear_next = true;
            }
            let done = match self.work.of_kit {
                Some(instrument) => self.kit_footer(ui, instrument),
                None => self.list_footer(ui),
            };
            if let Some(done) = done {
                // Even a refused write can have read a newer kit from disk.
                reread_kit = self.work.of_kit.is_some();
                self.said =
                    Some(done.map(|said| format!("{said}. Start Syzygy again to hear it.")));
                // The button that was pressed is another one now.
                pass_to_chosen_sound(ui.ctx(), panel);
            }
            if ui
                .button("Copy code")
                .on_hover_text("For a sound that is no instrument")
                .clicked()
            {
                let sound = self.work.made.sounds.get(self.chosen);
                ui.ctx().copy_text(code(sound.design));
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
        for problem in self.unreadable.iter().chain(&self.problem) {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
        reread_kit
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
        let before = tone(self.heard());
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().window_fill()))
            .show(ui, |ui| {
                (changed, picked) = self.listening(ui);
                ui.separator();
                let edit = egui::ScrollArea::vertical().show(ui, |ui| self.editor(ui));
                if picked.is_some() {
                    egui::scroll_area::State::default().store(ui.ctx(), edit.id);
                }
                changed |= edit.inner;
            });
        let is_other = picked.is_some();
        if let Some(work) = picked {
            self.change_to(work);
            ui.ctx().request_repaint();
        }
        let new = is_other || tone(self.heard()) != before;
        if changed || new {
            self.refresh();
            // As in the app: another instrument, or a change of how it sounds, is
            // heard once while stopped.
            let stopped = self.player.transport() == Transport::Stopped;
            self.hear_next = (self.hear_next || (new && stopped)) && self.problem.is_none();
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
    fn a_new_tom_plays_its_own_part_even_after_a_ride() -> Result<(), Box<dyn Error>> {
        let kit = Kit::shipped();
        let tom = kit.preset(Articulation::TomHighEdge).ok_or("no high tom")?;
        let work = Work::from(fresh(kit, tom, &Shelf::open(None).0));
        assert_eq!(work.family(0), Some(Instrument::Tom));
        let mut stage = Audition::new()?;
        let source = work.made.sounds.get(0);
        let (mix, place) = stage.prepare(kit, Instrument::Tom, source, true, 8_000)?;
        assert_eq!(mix.pattern().tracks.len(), 5);
        let track = mix.pattern().tracks.get(place).ok_or("no tom")?;
        assert_eq!(track.part.key().number(), 50);
        let backing = mix
            .pattern()
            .tracks
            .iter()
            .filter_map(|t| t.part.articulation());
        assert!(backing.clone().any(|a| a == Articulation::RideBow));
        assert!(backing.into_iter().any(|a| a == Articulation::HatPedal));
        Ok(())
    }

    #[test]
    fn a_new_instrument_uses_the_kit_just_saved_in_the_lab() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("kit.json");
        std::fs::copy(KIT_FILE, &file)?;
        let mut kit = Kit::open(&file)?;
        let ride = Instrument::Ride;
        let mut sounds = kit.sounds(ride).clone();
        let mut changed = sounds.get(1).design;
        let knob = changed
            .knobs()
            .into_iter()
            .find(|k| k.id == "level")
            .ok_or("no level")?;
        *knob.value *= 0.99;
        assert_ne!(changed, Kit::shipped().start(ride));
        sounds.get_mut(0).design = changed;
        kit.keep(&file, ride, &sounds)?;

        let (shelf, _) = Shelf::open(None);
        let new = fresh(&kit, Preset::first(ride), &shelf);
        assert_eq!(new.sounds.get(0).design, changed);
        assert_eq!(Work::of_kit(&kit, ride).made.sounds, sounds);
        Ok(())
    }

    #[test]
    fn the_code_is_the_design_as_rust_has_it() -> Result<(), Box<dyn Error>> {
        let bell = Design::from_knobs("bell", [("pitch_hz", 562.0), ("level", 0.75)])?;
        let expected = "Design::Bell(Bell {
    pitch_hz: 562.0,
    seconds: 0.05,
    clank: 0.0,
    overtones: 0.0,
    stick: 0.0,
    brightness: 0.0,
    body: 0.0,
    level: 0.75,
})
";
        assert_eq!(code(bell), expected);
        Ok(())
    }
}
