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
mod saving;
#[cfg(test)]
mod window_tests;
mod work;

use audition::{Audition, Comparison};
use playback::{Output, Playback, Selection};
use saving::{Files, Report, Save};
use syzygy::focus::Press;
use syzygy_document::sound_library::{Prepared, Synthesis};
use work::{Work, kit_instrument};

use std::error::Error;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, ComboBox, Id};
use syzygy::background::{self, Job, Reply};
use syzygy::maker::DraftId;
use syzygy::maker::{
    SoundEdit, instrument_maker, kit_sound_list, new_instrument_list, pass_to_chosen_sound,
};
use syzygy::maker_footer::{listen_button, shelf_footer, write_button};
use syzygy::theme;
use syzygy::transport::RETRY_INTERVAL;
use syzygy::widgets::{action_button, drop_down, play_button, space_was_pressed};
use syzygy_audio::{Design, Transport};
use syzygy_document::instrument::kit::{KIT_FILE, Kit, Preset};
use syzygy_document::instrument::shelf::{SHIPPED_FILE, Shelf};
use syzygy_document::instrument::{MadeInstrument, MadeSound};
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
    #[cfg(target_os = "macos")]
    _menu: syzygy::apple_menu::MenuBar,
    player: Option<Player>,
    session: Session,
}

#[derive(PartialEq)]
enum Closing {
    Editing,
    Requested,
    Confirm(u64),
    Approved,
}

/// One editing session, independent of the output device.
struct Session {
    sample_rate: u32,
    audition: Audition,
    files: Files,
    saving: Option<Reply<Report>>,
    /// Delayed Open and Save presses must still refer to the same drafts and disk versions.
    work_revision: u64,
    /// Why one of those cannot be read, if it cannot.
    unreadable: Vec<String>,
    work: Work,
    /// Unsaved instruments available under Open for this session.
    drafts: Vec<Work>,
    closing: Closing,
    interrupted: Option<Id>,
    in_groove: bool,
    comparison: Comparison,
    playback: Playback,
    /// How the last change of the list went.
    said: Option<Result<String, String>>,
}

/// Requests from the draft that was on screen at the start of this frame.
struct EditorOutput {
    family_changed: bool,
    save: Option<Save>,
    listen: bool,
}

/// The technique can change how a hi-hat closes even when the knobs stay put.
fn stroke(sound: &MadeSound) -> (Design, Option<Articulation>) {
    (sound.design, sound.articulation)
}

impl Lab {
    fn new(ctx: egui::Context) -> Result<Self, Box<dyn Error + Send + Sync>> {
        #[cfg(target_os = "macos")]
        let menu = syzygy::apple_menu::MenuBar::for_lab(&ctx)?;
        let audition = Audition::new()?;
        let player =
            Player::with_notifier(audition.bpm(), Arc::new(move || ctx.request_repaint()))?;
        let session = Session::open(
            audition,
            player.sample_rate(),
            KIT_FILE.into(),
            SHIPPED_FILE.into(),
        );
        Ok(Self {
            player: Some(player),
            session,
            #[cfg(target_os = "macos")]
            _menu: menu,
        })
    }
}

impl Session {
    fn open(
        mut audition: Audition,
        sample_rate: u32,
        kit_path: PathBuf,
        shelf_path: PathBuf,
    ) -> Self {
        let (files, unreadable) = Files::open(kit_path, shelf_path);
        let rival = Instrument::Ride;
        let made = fresh(&files.kit, Preset::first(rival), &files.shelf);
        let comparison = Comparison::Own(rival);
        let plan = audition.plan(&files.kit, comparison, made.sounds.get(0), false, None);
        Self {
            sample_rate,
            audition,
            files,
            saving: None,
            work_revision: 0,
            unreadable,
            work: made.into(),
            drafts: Vec::new(),
            closing: Closing::Editing,
            interrupted: None,
            in_groove: false,
            comparison,
            playback: Playback::new(Selection::Preparing(plan)),
            said: None,
        }
    }

    fn heard(&self) -> &MadeSound {
        self.comparison.heard(&self.files.kit, self.work.selected())
    }

    fn refresh(&mut self, changed: bool) {
        let plan = self.audition.plan(
            &self.files.kit,
            self.comparison,
            self.work.selected(),
            self.in_groove,
            self.playback.accepted(),
        );
        self.playback.replace(Selection::Preparing(plan), changed);
    }

    /// Goes on with `work`. An instrument with changes that were not saved can be
    /// opened again, as there is no Undo here.
    fn change_to(&mut self, work: Work) {
        // One of the kit plays its own part of the groove.
        self.comparison = Comparison::Own(work.family().unwrap_or(self.comparison.instrument()));
        self.drafts.retain(|other| other != &work);
        let before = std::mem::replace(&mut self.work, work);
        if before.touched && !self.files.is_saved(&before) && !self.drafts.contains(&before) {
            self.drafts.push(before);
        }
        self.said = None;
    }

    /// The list of the instruments that can be changed again, and which one was picked.
    fn open_list(&self, ui: &mut egui::Ui) -> Option<Work> {
        let list = ComboBox::from_id_salt("open").selected_text("Open");
        drop_down(ui, list, "Open", |ui| {
            ui.push_id(self.work_revision, |ui| self.open_choices(ui))
                .inner
        })
        .inner
    }

    fn open_choices(&self, ui: &mut egui::Ui) -> Option<Work> {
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
            let active = self.work.target() == Some(instrument) && self.files.is_saved(&self.work);
            if ui
                .selectable_label(active, format!("{instrument} (the kit)"))
                .clicked()
            {
                selected = Some(Work::of_kit(&self.files.kit, instrument));
            }
        }
        for made in self.files.shelf.own() {
            let active = self.work.target().is_none() && *made == self.work.made;
            if ui.selectable_label(active, made.name.as_str()).clicked() {
                selected = Some(Work::from(Arc::new(made.independent_copy())));
            }
        }
        selected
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
            // A save can finish between pressing and releasing Stop.
            let transport = egui::UiBuilder::new().scope_id(Id::unique("lab transport"));
            let clicked = ui
                .scope_builder(transport, |ui| {
                    if status.is_none() {
                        ui.disable();
                    }
                    play_button(ui, theme::theme_of(ui), command)
                })
                .inner;
            let can_press =
                self.closing == Closing::Editing || command == syzygy::transport::Command::Stop;
            if clicked || (space && status.is_some() && can_press) {
                self.playback.press(player, command, Instant::now());
                ui.ctx().request_repaint();
            }
            if self.saving.is_some() {
                ui.label("Checking and saving…");
                syzygy::focus::disable_editor(ui);
            }
            ui.selectable_value(&mut self.in_groove, false, "Alone");
            ui.selectable_value(&mut self.in_groove, true, "In the groove");
            ui.separator();
            let new = new_instrument_list(ui, &self.files.kit).inner;
            let new = new.map(|start| fresh(&self.files.kit, start, &self.files.shelf));
            picked = self.open_list(ui).or(new.map(Work::from));
        });
        if self.saving.is_some() {
            ui.disable();
        }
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
                Comparison::Kit(preset) => (
                    preset.sound(&self.files.kit).kit_label(),
                    Some(preset.variant()),
                ),
            };
            let list = ComboBox::from_id_salt("comparison sound")
                .selected_text(name.as_ref())
                .width(168.0)
                .height(340.0)
                .truncate();
            let preset = drop_down(ui, list, "Comparison sound", |ui| {
                kit_sound_list(ui, &self.files.kit, self.comparison.instrument(), variant)
            });
            if let Some(preset) = preset.inner {
                self.comparison = Comparison::Kit(preset);
            }
        });
        let changed = (self.in_groove, self.comparison) != before;
        (changed, picked)
    }

    /// Edit the selected instrument, leaving the comparison on screen until
    /// the sound itself changes.
    fn editor(&mut self, ui: &mut egui::Ui, online: bool) -> EditorOutput {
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
            &self.files.kit,
        );
        let original = self.work.family();
        let before = stroke(self.work.selected());
        let list_changed = match panel.sound {
            None | Some(SoundEdit::Choose(_)) => false,
            Some(SoundEdit::Duplicate | SoundEdit::Remove(_) | SoundEdit::AddPreset(_)) => true,
        };
        if panel.made.is_some() || list_changed {
            self.work.touched = true;
            self.said = None;
        }
        if let Some(made) = panel.made {
            let finished = Arc::new(made);
            DraftId::finish_press(ui.ctx(), &finished);
            self.work.made = finished;
        }
        if let Some(edit) = panel.sound {
            self.work.chosen = edit.apply(&mut self.work.made, self.work.chosen, &self.files.kit);
        }
        let family = self.work.family();
        if family != original {
            self.comparison = Comparison::Own(family.unwrap_or(self.comparison.instrument()));
        } else if panel.sound.is_some() || stroke(self.work.selected()) != before {
            self.comparison = Comparison::Own(self.comparison.instrument());
        }
        ui.separator();
        let (save, listen) = self.finished(ui, id, panel.draft, online);
        let same_sound = !panel.loaded && !list_changed;
        EditorOutput {
            family_changed: family != original,
            save: save.filter(|_| same_sound),
            listen: same_sound && listen,
        }
    }

    fn save_controls(&self, ui: &mut egui::Ui, panel: Id, draft: DraftId) -> Option<Save> {
        let Some(instrument) = self.work.target() else {
            return shelf_footer(
                ui,
                "Lab",
                draft,
                &self.work.made,
                &self.files.shelf,
                &|_| false,
            )
            .map(Save::List);
        };
        if self.files.is_saved(&self.work) {
            ui.weak("As in the kit");
            return None;
        }
        ui.weak("Not as in the kit");
        let place = panel.with(("save kit", instrument));
        write_button(ui, place, &format!("Save {instrument} to the kit"), None)
            .on_hover_text("Writes it into crates/document/assets/kit.json")
            .clicked()
            .then_some(Save::Kit)
    }

    /// The editor is read-only while the snapshot is being checked and saved.
    fn finished(
        &self,
        ui: &mut egui::Ui,
        panel: Id,
        draft: DraftId,
        online: bool,
    ) -> (Option<Save>, bool) {
        let actions = ui
            .horizontal_wrapped(|ui| {
                // The kit editor and its saved comparison can share a slot.
                let selected = self.work.made.sounds.id(self.work.chosen);
                let sound = (draft, self.work_revision, self.comparison, selected);
                let listen = ui
                    .add_enabled_ui(online, |ui| listen_button(ui, "Lab", sound, true))
                    .inner;
                // Committing a knob can put Save where Copy code was.
                // Keep both buttons' identities stable across that edit.
                let target = ("saving", self.work_revision, draft);
                let save = ui
                    .push_id(target, |ui| self.save_controls(ui, panel, draft))
                    .inner;
                if save.is_some() {
                    pass_to_chosen_sound(ui.ctx(), panel);
                }
                // Copy always uses the editor, even while listening to a comparison.
                let copy = ("copy", self.work_revision, draft, selected);
                if ui
                    .push_id(copy, |ui| action_button(ui, "Copy code", true))
                    .inner
                    .on_hover_text("For a sound that is no instrument")
                    .clicked()
                {
                    ui.ctx().copy_text(code(self.work.selected().design));
                }
                (save, listen)
            })
            .inner;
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
        actions
    }

    /// A refused write can bring back newer sounds too.
    fn collect_save(&mut self) -> Option<Result<String, String>> {
        let result = match background::collect(&mut self.saving)? {
            Err(_) => {
                Err("Saving stopped before it finished. Check the file and try again.".to_owned())
            }
            Ok(report) => {
                self.files = report.files;
                self.work = report.work;
                report.result
            }
        };
        Some(result)
    }

    /// eframe decides whether to quit even on a tick with no UI. Hold
    /// the request until the editor can finish its last field and any save.
    fn receive_close(&mut self, ctx: &egui::Context) {
        if self.closing == Closing::Approved {
            return;
        }
        if syzygy::focus::hold_close(ctx) && self.closing == Closing::Editing {
            self.closing = Closing::Requested;
        }
        if self.closing == Closing::Requested
            && let Some(reply) = &mut self.saving
        {
            reply.show_when_ready(ctx);
        }
    }

    fn close(&mut self, ctx: &egui::Context) {
        self.closing = Closing::Approved;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Drafts in Open live only until the window closes.
    fn check_close(&mut self, ctx: &egui::Context, save_failed: bool) {
        if save_failed {
            syzygy::focus::keep_error_visible(ctx);
            self.closing = Closing::Editing;
        } else if self.closing == Closing::Requested && self.saving.is_none() {
            if std::iter::once(&self.work)
                .chain(&self.drafts)
                .any(|work| work.touched && !self.files.is_saved(work))
            {
                // Buttons keep focus through finish_edit so a successor can
                // take it. Capture the one that survived the final draw.
                self.interrupted = self
                    .interrupted
                    .or_else(|| ctx.memory(egui::Memory::focused));
                self.closing = Closing::Confirm(ctx.cumulative_pass_nr());
            } else {
                self.close(ctx);
            }
        }
        if let Closing::Confirm(opened) = self.closing {
            egui::Modal::new(Id::unique("discard lab drafts")).show(ctx, |ui| {
                ui.heading("Discard unsaved sounds?");
                ui.label("Closing Sound Lab loses all unsaved changes, including drafts in Open.");
                ui.push_id(opened, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Keep editing").clicked()
                            || ui.input(|input| input.key_pressed(egui::Key::Escape))
                        {
                            self.closing = Closing::Editing;
                        }
                        if ui.button("Discard and close").clicked() {
                            self.close(ctx);
                        }
                    })
                });
            });
        }
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        player: &mut impl Output,
        status: Option<Transport>,
        launch: impl FnOnce(Synthesis) -> Reply<Prepared>,
    ) -> Option<Job> {
        if self.closing == Closing::Approved {
            return None;
        }
        syzygy::focus::closing(ui.ctx(), self.closing != Closing::Editing);
        let typing = ui.ctx().egui_wants_keyboard_input();
        let closing = self.closing == Closing::Requested && self.saving.is_none();
        let press = Press::current(ui.ctx());
        let wait_for_field =
            closing && (ui.input(syzygy::focus::has_input_for_field) || press == Press::BeforePlay);
        if wait_for_field {
            ui.ctx().request_repaint();
        } else if closing {
            self.interrupted = syzygy::focus::finish_edit(ui.ctx());
        }
        syzygy::focus::leave_field_on_press(ui.ctx());
        let space = matches!(self.closing, Closing::Editing | Closing::Requested)
            && !typing
            && ui.input(space_was_pressed);
        let before = stroke(self.heard());
        let key = self.heard().key;
        let (changed, mut picked, edit) = egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).fill(ui.visuals().window_fill()))
            .show(ui, |ui| {
                if matches!(self.closing, Closing::Confirm(_)) {
                    syzygy::focus::disable_editor(ui);
                }
                let editable = ui.is_enabled() && self.saving.is_none();
                let (changed, picked) = ui
                    .push_id(("listening", editable), |ui| {
                        self.listening(ui, space, player, status)
                    })
                    .inner;
                if !editable {
                    ui.disable();
                }
                if picked.is_some() {
                    // Let the old editor commit even a knob the pointer still holds.
                    syzygy::focus::finish_edit(ui.ctx());
                }
                ui.separator();
                let edit =
                    egui::ScrollArea::vertical().show(ui, |ui| self.editor(ui, status.is_some()));
                if picked.is_some() {
                    egui::scroll_area::State::default().store(ui.ctx(), edit.id);
                }
                (changed, picked, edit.inner)
            })
            .inner;
        // A press that arrived while Replace was disabled cannot be
        // permission to retry against a version the player hasn't seen.
        let report = self.collect_save();
        let reread = report.is_some() && self.work.target().is_some();
        let save_failed = report.as_ref().is_some_and(Result::is_err);
        // Even a refused replacement may have read a newer copy. Only a
        // fresh press on that version may ask to replace it again.
        if report.is_some() || picked.is_some() {
            self.work_revision = self.work_revision.wrapping_add(1);
        }
        if report.is_some() {
            self.said = report;
            ui.ctx()
                .request_discard("Show the save result with the editor active again");
            if !ui.ctx().will_discard() {
                ui.ctx().request_repaint();
            }
        }
        // Do not open a different draft under a save from the same frame.
        let mut job = None;
        if let Some(save) = edit.save
            && self.saving.is_none()
        {
            let (write, result) = save.prepare(ui.ctx(), &self.files, &self.work);
            self.saving = Some(result);
            self.said = None;
            ui.ctx().request_repaint();
            job = Some(write);
            picked = None;
        }
        let is_other = picked.is_some();
        if let Some(work) = picked {
            self.change_to(work);
            ui.ctx().request_repaint();
        }
        // A MIDI edit must update the track but is silent, just as in the app.
        let preview = is_other || before != stroke(self.heard());
        if changed || edit.family_changed || reread || preview || self.heard().key != key {
            self.refresh(preview);
            ui.ctx().request_repaint();
        }
        if edit.listen && !is_other {
            self.playback.listen();
        }
        let press = press.after_controls(ui.ctx());
        self.deliver(ui.ctx(), player, status, press, launch);
        if !wait_for_field {
            self.check_close(ui.ctx(), save_failed);
        }
        if self.closing == Closing::Editing {
            syzygy::focus::give_keyboard_back(ui.ctx(), &mut self.interrupted);
        }
        job
    }

    fn deliver(
        &mut self,
        ctx: &egui::Context,
        player: &mut impl Output,
        status: Option<Transport>,
        press: Press,
        launch: impl FnOnce(Synthesis) -> Reply<Prepared>,
    ) {
        if self.closing != Closing::Editing {
            self.playback.cancel_start();
        }
        // A hidden window cannot tell whether a held press is on Stop.
        // Wait for the controls to decide, but keep retrying a refused Stop.
        if status.is_some()
            && press != Press::None
            && ctx.input(|i| i.viewport().visible() == Some(false))
            && !self.playback.stopping()
        {
            return;
        }
        if status.is_some() {
            self.playback
                .prepare(&mut self.audition, self.sample_rate, launch);
        }
        self.playback.deliver(player, status, Instant::now(), press);
        if status.is_some() && self.playback.busy() {
            ctx.request_repaint_after(RETRY_INTERVAL);
        }
    }
}

impl eframe::App for Lab {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.player.take_if(|player| player.has_failed());
        self.session.receive_close(ctx);
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            let status = self.player.as_ref().map(Player::transport);
            self.session
                .deliver(ctx, &mut self.player, status, Press::current(ctx), |work| {
                    syzygy::preparation::start(ctx, work)
                });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let status = self.player.as_ref().map(Player::transport);
        let ctx = ui.ctx().clone();
        if let Some(job) = self.session.show(ui, &mut self.player, status, |work| {
            syzygy::preparation::start(&ctx, work)
        }) {
            background::spawn(job);
        }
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
        *syzygy_document::fixtures::knob(&mut changed, "level")? *= 0.99;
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
