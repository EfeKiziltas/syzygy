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
#[cfg(test)]
mod fake;
mod playback;
#[cfg(test)]
mod window_tests;
mod work;

use audition::{Audition, Comparison};
use playback::{Output, Playback};
use work::{Work, kit_instrument};

use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, ComboBox, Id};
use syzygy::maker::{
    SoundEdit, instrument_maker, kit_sound_list, new_instrument_list, pass_to_chosen_sound,
};
use syzygy::maker_footer::{listen_button, shelf_footer};
use syzygy::theme;
use syzygy::transport::{Command, RETRY_INTERVAL};
use syzygy::widgets::{drop_down, space_was_pressed};
use syzygy_audio::{Design, Transport};
use syzygy_document::instrument::kit::{KIT_FILE, Kit, Preset};
use syzygy_document::instrument::shelf::{SHIPPED_FILE, Shelf};
use syzygy_document::instrument::{MadeInstrument, MadeSound, SoundChecks};
use syzygy_engine::{Articulation, Instrument};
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
            Ok(Box::new(Lab::new(context.egui_ctx.clone())?))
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

struct Lab {
    player: Player,
    session: Session,
}

#[derive(PartialEq)]
enum Closing {
    Editing,
    Confirm,
    Discard,
}

/// One editing session, independent of the output device.
struct Session {
    sample_rate: u32,
    audition: Audition,
    /// The sounds of the kit, as they are in the source code.
    kit: Arc<Kit>,
    kit_path: PathBuf,
    checks: SoundChecks,
    /// The other instruments that come with the app.
    shelf: Shelf,
    /// Why one of those cannot be read, if it cannot.
    unreadable: Vec<String>,
    work: Work,
    /// Unsaved instruments available under Open for this session.
    drafts: Vec<Work>,
    closing: Closing,
    in_groove: bool,
    comparison: Comparison,
    playback: Playback,
    /// Listen may be what finishes a keyboard edit in the same frame.
    listen: bool,
    /// How the last change of the list went.
    said: Option<Result<String, String>>,
}

/// The technique can change how a hi-hat closes even when the knobs stay put.
fn stroke(sound: &MadeSound) -> (Design, Option<Articulation>) {
    (sound.design, sound.articulation)
}

impl Lab {
    fn new(ctx: egui::Context) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let audition = Audition::new()?;
        let player =
            Player::with_notifier(audition.bpm(), Arc::new(move || ctx.request_repaint()))?;
        let session = Session::open(
            audition,
            player.sample_rate(),
            KIT_FILE.into(),
            SHIPPED_FILE.into(),
        );
        Ok(Self { player, session })
    }
}

impl Session {
    fn open(
        mut audition: Audition,
        sample_rate: u32,
        kit_path: PathBuf,
        shelf_path: PathBuf,
    ) -> Self {
        let (shelf, problem) = Shelf::open_app(shelf_path);
        let mut unreadable: Vec<_> = problem.iter().map(ToString::to_string).collect();
        let kit = Arc::new(Kit::open(&kit_path).unwrap_or_else(|problem| {
            unreadable.push(problem.to_string());
            Kit::shipped().clone()
        }));
        let rival = Instrument::Ride;
        let made = fresh(&kit, Preset::first(rival), &shelf);
        let comparison = Comparison::Own(rival);
        let mix = audition.prepare(&kit, comparison, made.sounds.get(0), false, sample_rate);
        Self {
            sample_rate,
            audition,
            kit,
            kit_path,
            checks: SoundChecks::default(),
            shelf,
            unreadable,
            work: made.into(),
            drafts: Vec::new(),
            closing: Closing::Editing,
            in_groove: false,
            comparison,
            playback: Playback::new(mix),
            listen: false,
            said: None,
        }
    }

    fn heard(&self) -> &MadeSound {
        self.comparison.heard(&self.kit, self.work.selected())
    }

    fn refresh(&mut self, changed: bool) {
        let mix = self.audition.prepare(
            &self.kit,
            self.comparison,
            self.work.selected(),
            self.in_groove,
            self.sample_rate,
        );
        self.playback.replace(mix, changed);
    }

    /// Whether `work` is in the source code as it is now.
    fn is_saved(&self, work: &Work) -> bool {
        match work.target() {
            Some(instrument) => *self.kit.sounds(instrument) == work.made.sounds,
            None => self.shelf.own().contains(&work.made),
        }
    }

    /// Goes on with `work`. An instrument with changes that were not saved can be
    /// opened again, as there is no Undo here.
    fn change_to(&mut self, work: Work) {
        // One of the kit plays its own part of the groove.
        self.comparison = Comparison::Own(work.family().unwrap_or(self.comparison.instrument()));
        self.drafts.retain(|other| other != &work);
        let before = std::mem::replace(&mut self.work, work);
        if before.touched && !self.is_saved(&before) && !self.drafts.contains(&before) {
            self.drafts.push(before);
        }
        self.said = None;
    }

    /// The list of the instruments that can be changed again, and which one was picked.
    fn open_list(&self, ui: &mut egui::Ui) -> Option<Work> {
        let list = ComboBox::from_id_salt("open").selected_text("Open");
        let picked = drop_down(ui, list, "Open", |ui| {
            let mut selected = None;
            for (i, work) in self.drafts.iter().enumerate().rev() {
                let label = format!(
                    "Draft {} · {} · {}",
                    i + 1,
                    work.made.name,
                    work.selected().name
                );
                if ui.selectable_label(false, label).clicked() {
                    selected = Some(work.clone());
                }
            }
            for instrument in Instrument::ALL {
                let active = self.work.target() == Some(instrument) && self.is_saved(&self.work);
                if ui
                    .selectable_label(active, format!("{instrument} (the kit)"))
                    .clicked()
                {
                    selected = Some(Work::of_kit(&self.kit, instrument));
                }
            }
            for made in self.shelf.own() {
                let active = self.work.target().is_none() && *made == self.work.made;
                if ui.selectable_label(active, made.name.as_str()).clicked() {
                    selected = Some(Work::from(Arc::new(made.independent_copy())));
                }
            }
            selected
        });
        picked.inner
    }

    /// Draws Play, what is heard and the lists of instruments. Returns whether
    /// the first two changed, and the instrument that was picked.
    fn listening(
        &mut self,
        ui: &mut egui::Ui,
        space: bool,
        player: &mut impl Output,
        status: Option<Transport>,
    ) -> (bool, Option<Work>) {
        let before = (self.in_groove, self.comparison);
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            let command = self.playback.button(status.unwrap_or_default());
            let label = match command {
                Command::Play => "Play",
                Command::Stop => "Stop",
            };
            let button = ui.add_enabled(status.is_some(), egui::Button::new(label));
            if button.on_hover_text("Space").clicked() || (space && status.is_some()) {
                self.playback.press(player, command, Instant::now());
                ui.ctx().request_repaint();
            }
            ui.selectable_value(&mut self.in_groove, false, "Alone");
            ui.selectable_value(&mut self.in_groove, true, "In the groove");
            ui.separator();
            let new = new_instrument_list(ui, &self.kit).inner;
            let new = new.map(|start| fresh(&self.kit, start, &self.shelf));
            picked = self.open_list(ui).or(new.map(Work::from));
        });
        ui.horizontal_wrapped(|ui| {
            let instrument = self.comparison.instrument();
            ui.selectable_value(
                &mut self.comparison,
                Comparison::Own(instrument),
                "This instrument",
            );
            ui.label("or");
            let rival = ComboBox::from_id_salt("rival").selected_text(instrument.name());
            let picked = drop_down(ui, rival, "Compare with", |ui| {
                let mut picked = None;
                for instrument in Instrument::ALL {
                    if ui
                        .selectable_label(
                            instrument == self.comparison.instrument(),
                            instrument.name(),
                        )
                        .clicked()
                    {
                        picked = Some(instrument);
                    }
                }
                picked
            });
            if let Some(next) = picked.inner
                && next != instrument
            {
                self.comparison = Comparison::Own(next);
            }
            let (name, variant) = match self.comparison {
                Comparison::Own(_) => ("Kit sound…".into(), None),
                Comparison::Kit(preset) => {
                    (preset.sound(&self.kit).kit_label(), Some(preset.variant()))
                }
            };
            let list = ComboBox::from_id_salt("comparison sound")
                .selected_text(name.as_ref())
                .width(168.0)
                .height(340.0)
                .truncate();
            let preset = drop_down(ui, list, "Comparison sound", |ui| {
                kit_sound_list(ui, &self.kit, self.comparison.instrument(), variant)
            });
            if let Some(preset) = preset.inner {
                self.comparison = Comparison::Kit(preset);
            }
        });
        let changed = (self.in_groove, self.comparison) != before;
        (changed, picked)
    }

    /// Edit the selected instrument, leaving the comparison on screen until
    /// the sound itself changes. Return whether the backing band changed.
    fn editor(&mut self, ui: &mut egui::Ui, online: bool) -> bool {
        let id = Id::NULL.with("sound lab");
        let parts = self.work.parts();
        if let Some(target) = self.work.target() {
            ui.strong(format!("Editing {target} in the kit"));
        }
        let made = &self.work.made;
        let panel = instrument_maker(
            ui,
            id,
            "Lab",
            made,
            parts,
            Some(self.work.chosen),
            &self.kit,
        );
        let original = self.work.family();
        let before = stroke(self.work.selected());
        if panel.made.is_some() || !matches!(panel.sound, None | Some(SoundEdit::Choose(_))) {
            self.work.touched = true;
            self.said = None;
        }
        if let Some(made) = panel.made {
            self.work.made = Arc::new(made);
        }
        if let Some(edit) = panel.sound {
            let sounds = &mut Arc::make_mut(&mut self.work.made).sounds;
            self.work.chosen = edit.apply(sounds, self.work.chosen, &self.kit);
        }
        let family = self.work.family();
        if family != original {
            self.comparison = Comparison::Own(family.unwrap_or(self.comparison.instrument()));
        } else if panel.sound.is_some() || stroke(self.work.selected()) != before {
            self.comparison = Comparison::Own(self.comparison.instrument());
        }
        ui.separator();
        self.finished(ui, id, online) || family != original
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
        let button = ui.button(format!("Save {instrument} to the kit"));
        let help = "Writes it into crates/document/assets/kit.json";
        button.on_hover_text(help).clicked().then(|| {
            self.work
                .save(&mut self.kit, &self.kit_path, &mut self.checks)
                .map(|()| format!("{instrument} is saved in the kit"))
        })
    }

    /// Draws what can be done with the instrument when it is good.
    fn finished(&mut self, ui: &mut egui::Ui, panel: Id, online: bool) -> bool {
        let mut reread_kit = false;
        ui.horizontal_wrapped(|ui| {
            self.listen = ui
                .add_enabled_ui(online, |ui| listen_button(ui, "Lab", true))
                .inner;
            let done = match self.work.target() {
                Some(instrument) => self.kit_footer(ui, instrument),
                None => self.list_footer(ui),
            };
            if let Some(done) = done {
                // Even a refused write can have read a newer kit from disk.
                reread_kit = self.work.target().is_some();
                self.said =
                    Some(done.map(|said| format!("{said}. Rebuild Syzygy to use these changes.")));
                // The button that was pressed is another one now.
                pass_to_chosen_sound(ui.ctx(), panel);
            }
            if ui
                .button("Copy code")
                .on_hover_text("For a sound that is no instrument")
                .clicked()
            {
                let sound = self.work.selected();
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
        for problem in self
            .unreadable
            .iter()
            .map(String::as_str)
            .chain(self.playback.problem())
        {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
        if !online {
            ui.colored_label(
                ui.visuals().error_fg_color,
                "Audio output lost. Reopen Sound Lab to reconnect.",
            );
        }
        reread_kit
    }

    /// Drafts in Open live only until the window closes.
    fn check_close(&mut self, ctx: &egui::Context, requested: bool) {
        if requested
            && self.closing != Closing::Discard
            && std::iter::once(&self.work)
                .chain(&self.drafts)
                .any(|work| work.touched && !self.is_saved(work))
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = Closing::Confirm;
        }
        if self.closing == Closing::Confirm {
            egui::Modal::new(Id::unique("discard lab drafts")).show(ctx, |ui| {
                ui.heading("Discard unsaved sounds?");
                ui.label("Closing Sound Lab loses all unsaved changes, including drafts in Open.");
                ui.horizontal(|ui| {
                    if ui.button("Keep editing").clicked()
                        || ui.input(|input| input.key_pressed(egui::Key::Escape))
                    {
                        self.closing = Closing::Editing;
                    }
                    if ui.button("Discard and close").clicked() {
                        self.closing = Closing::Discard;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, player: &mut impl Output, status: Option<Transport>) {
        let typing = ui.ctx().egui_wants_keyboard_input();
        let close = ui.input(|input| input.viewport().close_requested());
        // Include the last typed or dragged value before deciding whether to ask.
        if close {
            syzygy::focus::finish_edit(ui.ctx());
        }
        syzygy::focus::leave_field_on_press(ui.ctx());
        let space = self.closing == Closing::Editing && !typing && ui.input(space_was_pressed);
        let mut changed = false;
        let mut picked = None;
        let before = stroke(self.heard());
        let key = self.heard().key;
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().window_fill()))
            .show(ui, |ui| {
                (changed, picked) = self.listening(ui, space, player, status);
                ui.separator();
                let edit =
                    egui::ScrollArea::vertical().show(ui, |ui| self.editor(ui, status.is_some()));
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
        // A MIDI edit must update the track but is silent, just as in the app.
        let listen = is_other || before != stroke(self.heard());
        if changed || listen || self.heard().key != key {
            self.refresh(listen);
            ui.ctx().request_repaint();
        }
        if std::mem::take(&mut self.listen) {
            self.playback.listen();
        }
        self.playback.deliver(
            player,
            status,
            Instant::now(),
            ui.input(|input| input.pointer.any_down()),
        );
        // The device wakes the window on loss. No timer for an idle panel.
        if status.is_some() && self.playback.busy() {
            ui.ctx().request_repaint_after(RETRY_INTERVAL);
        }
        self.check_close(ui.ctx(), close);
    }
}

impl eframe::App for Lab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let status = (!self.player.has_failed()).then(|| self.player.transport());
        self.session.show(ui, &mut self.player, status);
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
        assert_eq!(work.family(), Some(Instrument::Tom));
        let mut stage = Audition::new()?;
        let source = work.made.sounds.get(0);
        let (mix, place) =
            stage.prepare(kit, Comparison::Own(Instrument::Tom), source, true, 8_000)?;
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
        assert_eq!(Work::of_kit(&Arc::new(kit), ride).made.sounds, sounds);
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
