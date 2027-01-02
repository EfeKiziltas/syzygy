//! The line under the panel of an instrument: hearing it, and keeping it on a
//! list for later.
//!
//! The window shows it for the user's own list and the sound lab for the list
//! that comes with the app. There is no Undo for a list, so the buttons say when
//! one instrument takes the place of another.

use std::sync::Arc;

use eframe::egui::{self, RichText};

use crate::focus::keep_button_focus;
use crate::maker::DraftId;
use crate::widgets::action_button;
use syzygy_document::instrument::shelf::{List, Shelf, ShelfError};
use syzygy_document::instrument::{MadeInstrument, Name};

/// What the footer says about a list, besides its name.
struct Words {
    /// Where an instrument is that is not on the list.
    elsewhere: &'static str,
    /// What saving to it does.
    save_help: &'static str,
    /// Why its buttons cannot be pressed.
    unusable: &'static str,
}

const fn words(list: List) -> Words {
    match list {
        List::Mine => Words {
            elsewhere: "Part of this pattern",
            save_help: "Keep a personal copy for other patterns. This pattern keeps its own copy",
            unusable: "The list of your instruments cannot be read or written, so nothing can be kept in it",
        },
        List::App => Words {
            elsewhere: "Only in the lab so far",
            save_help: "Writes it into crates/document/assets/instruments.json",
            unusable: "The app's list of instruments cannot be read or written, so nothing can be kept in it",
        },
    }
}

/// What the user chose to do with an instrument and a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Put it on the list, in the place of one with the same name.
    Keep,
    /// Put it on the list under this new name, which it has from then on.
    KeepAs(Name),
    /// Take it off the list.
    Forget,
}

impl Choice {
    /// Does it with `made` to the list that `lists` changes. Returns the
    /// instrument as it is called now, and what to tell the user.
    ///
    /// # Errors
    ///
    /// Returns a [`ShelfError`] if the list cannot be changed. The instrument
    /// keeps its name then.
    pub fn carry_out(
        self,
        lists: &mut Shelf,
        made: &Arc<MadeInstrument>,
    ) -> Result<(Arc<MadeInstrument>, String), ShelfError> {
        let made = match &self {
            Self::KeepAs(name) => Arc::new(MadeInstrument {
                name: name.clone(),
                ..(**made).clone()
            }),
            Self::Keep | Self::Forget => Arc::clone(made),
        };
        let done = if self == Self::Forget {
            lists.forget(&made)?;
            "is no longer in"
        } else {
            lists.keep(&made)?;
            "is saved in"
        };
        let said = format!("{} {done} {}", made.name, lists.list().name());
        Ok((made, said))
    }
}

/// The button that has it heard once; `audible` says whether it can be heard at
/// all, and if not, the reason stands beside it. Returns whether it was clicked.
/// `scope` names it for screen readers. A delayed press belongs only to
/// this sound on this output.
pub fn listen_button(
    ui: &mut egui::Ui,
    scope: &str,
    sound: impl egui::AsIdSalt,
    audible: bool,
) -> bool {
    let output = crate::focus::output_controls(ui.ctx());
    let enabled = audible && !output.closing;
    let place = ui.scope_id().with("listen");
    let button = ui
        .push_id((output.revision, sound), |ui| {
            if enabled {
                keep_button_focus(ui, place);
            }
            action_button(ui, "Listen", enabled)
        })
        .inner
        .accessible_name(format!("{scope} listen"));
    if !audible {
        ui.label(RichText::new("Silent: muted, or another track plays solo.").weak());
    }
    crate::widgets::audio_clicked(&button)
}

/// A button that writes the kit or an instrument list. A reader can
/// activate it while the mouse still holds an uncommitted knob, even on a
/// different track that shares this instrument.
/// `place` identifies this action across revisions of the same draft.
pub fn write_button(
    ui: &mut egui::Ui,
    place: egui::Id,
    label: &str,
    unavailable: Option<&str>,
) -> egui::Response {
    let reason = unavailable.or_else(|| {
        ui.ctx()
            .dragged_id()
            .map(|_| "Finish dragging before saving changes.")
    });
    if reason.is_none() {
        keep_button_focus(ui, place);
    }
    let button = action_button(ui, label, reason.is_none());
    match reason {
        Some(why) => button.on_disabled_hover_text(why),
        None => button,
    }
}

/// Where the instrument stands with the list that `shelf` changes, and the
/// buttons that put it there or take it off.
///
/// The list may have another one of the same name: an earlier state of this one,
/// or one that has nothing to do with it, as in a pattern that a friend made.
/// The buttons say what happens to that one. `taken` says which names belong to
/// another instrument beside this one, which a new name must not be.
pub fn shelf_footer(
    ui: &mut egui::Ui,
    scope: &str,
    draft: DraftId,
    made: &MadeInstrument,
    shelf: &Shelf,
    taken: &dyn Fn(&str) -> bool,
) -> Option<Choice> {
    let mut choice = None;
    let list = shelf.list().name();
    let words = words(shelf.list());
    let namesake = shelf.namesake(made);
    // A refused Replace reloads the other window's version with fresh slot IDs.
    // A second click queued before the refusal cannot authorise replacing that version.
    let saved = namesake.map(|item| item.sounds.id(0));
    // `said` is the name for screen readers, which has no line of status before it.
    let button = |ui: &mut egui::Ui, label: &str, said: &str, help: &str| {
        let target = (draft, made.name.as_str(), saved, label);
        let place = ui.scope_id().with(label);
        let unavailable = (!shelf.can_keep()).then_some(words.unusable);
        ui.push_id(target, |ui| write_button(ui, place, label, unavailable))
            .inner
            .on_hover_text(help)
            .accessible_name(format!("{scope} {}", said.to_lowercase()))
            .clicked()
    };
    let status = |ui: &mut egui::Ui, text: String| ui.label(RichText::new(text).weak());
    match namesake {
        None => {
            status(ui, words.elsewhere.to_owned());
            let label = format!("Save to {list}");
            if button(ui, &label, &label, words.save_help) {
                choice = Some(Choice::Keep);
            }
        }
        Some(kept) if **kept == *made => {
            status(ui, format!("In {list}"));
            let label = format!("Remove from {list}");
            if button(ui, &label, &label, "Patterns that use it keep it") {
                choice = Some(Choice::Forget);
            }
        }
        Some(_) => {
            let name = &made.name;
            status(ui, format!("A different {name} is saved in {list}"));
            let help = "This one takes its place, and Undo does not bring that one back";
            let said = format!("Replace {name} in {list}");
            if button(ui, "Replace the saved one", &said, help) {
                choice = Some(Choice::Keep);
            }
            let free = Name::free(name.as_str(), |name| shelf.has(name) || taken(name));
            let help = format!("Keeps both. This one is called {free} from now on");
            let label = format!("Save as {free}");
            if button(ui, &label, &label, &help) {
                choice = Some(Choice::KeepAs(free));
            }
        }
    }
    choice
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use syzygy_document::fixtures::shaker;
    use syzygy_document::instrument::Tint;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn disabled_actions_do_not_inherit_the_keyboard_when_the_draft_changes() {
        fn check(label: &str, draw: impl Fn(&mut egui::Ui, bool)) {
            let mut harness = Harness::builder()
                .build_ui_state(|ui, disabled: &mut bool| draw(ui, *disabled), false);
            harness.run();
            harness.get_by_label(label).focus();
            harness.run();
            assert!(harness.get_by_label(label).accesskit_node().is_focused());
            *harness.state_mut() = true;
            harness.step();
            assert!(harness.get_by_label(label).accesskit_node().is_disabled());
            assert!(!harness.ctx.egui_wants_keyboard_input());
        }

        check("Lab listen", |ui, silent| {
            listen_button(ui, "Lab", silent, !silent);
        });
        check("Lab listen", |ui, disabled| {
            if disabled {
                ui.disable();
            }
            listen_button(ui, "Lab", disabled, true);
        });
        check("Save", |ui, blocked| {
            let place = ui.scope_id().with("save");
            ui.push_id(blocked, |ui| {
                write_button(ui, place, "Save", blocked.then_some("Wait"));
            });
        });
    }

    /// A window with only the footer in it, which does what is chosen there.
    struct Bench {
        shelf: Shelf,
        made: Arc<MadeInstrument>,
        audible: bool,
        heard: usize,
        said: String,
    }

    fn bench(shelf: Shelf) -> Result<Harness<'static, Bench>, Box<dyn std::error::Error>> {
        let bench = Bench {
            shelf,
            made: Arc::new(shaker()?),
            audible: true,
            heard: 0,
            said: String::new(),
        };
        let builder = Harness::builder().with_size([900.0, 100.0]);
        Ok(builder.build_ui_state(
            |ui, bench: &mut Bench| {
                ui.horizontal_wrapped(|ui| {
                    bench.heard += usize::from(listen_button(
                        ui,
                        "Lab",
                        bench.made.sounds.id(0),
                        bench.audible,
                    ));
                    let taken = |name: &str| name == "Shaker 2";
                    let draft = DraftId::of(ui.ctx(), &bench.made);
                    let choice = shelf_footer(ui, "Lab", draft, &bench.made, &bench.shelf, &taken);
                    if let Some(choice) = choice {
                        match choice.carry_out(&mut bench.shelf, &bench.made) {
                            Ok((made, said)) => (bench.made, bench.said) = (made, said),
                            Err(problem) => bench.said = problem.to_string(),
                        }
                    }
                });
            },
            bench,
        ))
    }

    fn click(harness: &mut Harness<'static, Bench>, label: &str) {
        harness.get_by_label(label).click();
        harness.run();
    }

    #[test]
    fn it_is_saved_replaced_saved_beside_and_removed_in_the_words_of_the_list() -> TestResult {
        let folder = tempfile::tempdir()?;
        let mine = folder.path().join("instruments.json");
        let app = folder.path().join("app.json");
        for (file, shelf, name, elsewhere) in [
            (
                mine.clone(),
                Shelf::open(Some(mine)).0,
                "my instruments",
                "Part of this pattern",
            ),
            (
                app.clone(),
                Shelf::open_app(app).0,
                "the app",
                "Only in the lab so far",
            ),
        ] {
            let mut harness = bench(shelf)?;
            assert!(harness.query_by_label(elsewhere).is_some());
            click(&mut harness, &format!("Lab save to {name}"));
            assert_eq!(harness.state().said, format!("Shaker is saved in {name}"));
            assert!(harness.query_by_label(&format!("In {name}")).is_some());

            Arc::make_mut(&mut harness.state_mut().made).tint = Tint::Brown;
            harness.run();
            let different = format!("A different Shaker is saved in {name}");
            assert!(harness.query_by_label(&different).is_some());
            click(&mut harness, &format!("Lab replace shaker in {name}"));
            assert_eq!(
                Shelf::open(Some(file.clone())).0.own(),
                [Arc::clone(&harness.state().made)]
            );

            Arc::make_mut(&mut harness.state_mut().made).tint = Tint::Forest;
            harness.run();
            // One beside it is called Shaker 2 already.
            click(&mut harness, "Lab save as shaker 3");
            assert_eq!(harness.state().made.name.as_str(), "Shaker 3");
            assert_eq!(harness.state().said, format!("Shaker 3 is saved in {name}"));
            assert_eq!(Shelf::open(Some(file.clone())).0.own().len(), 2);

            click(&mut harness, &format!("Lab remove from {name}"));
            assert_eq!(
                harness.state().said,
                format!("Shaker 3 is no longer in {name}")
            );
            assert_eq!(Shelf::open(Some(file)).0.own().len(), 1);
        }
        Ok(())
    }

    #[test]
    fn a_name_is_kept_when_the_list_cannot_be_written() -> TestResult {
        let folder = tempfile::tempdir()?;
        let blocked = folder.path().join("a file");
        let shelf = Shelf::open(Some(blocked.join("instruments.json"))).0;
        std::fs::write(&blocked, "in the way")?;
        let mut harness = bench(shelf)?;
        let made = Arc::clone(&harness.state().made);
        let new = Name::new("Egg")?;
        let state = harness.state_mut();
        let done = Choice::KeepAs(new).carry_out(&mut state.shelf, &state.made);
        assert!(done.is_err());
        assert_eq!(harness.state().made, made);
        click(&mut harness, "Lab save to my instruments");
        assert!(harness.state().said.contains("list of instruments"));
        Ok(())
    }

    #[test]
    fn the_buttons_of_a_list_that_cannot_be_used_say_why_they_are_grey() -> TestResult {
        let folder = tempfile::tempdir()?;
        // A folder cannot be read as a list.
        for (shelf, button, why) in [
            (
                Shelf::open(None).0,
                "Lab save to my instruments",
                "your instruments cannot be read",
            ),
            (
                Shelf::open_app(folder.path().to_owned()).0,
                "Lab save to the app",
                "The app's list of instruments cannot be read",
            ),
        ] {
            let mut harness = bench(shelf)?;
            let save = harness.get_by_label(button);
            assert!(save.accesskit_node().is_disabled());
            save.hover();
            // The help waits a moment before it shows.
            harness.run_steps(8);
            harness.get_by_label_contains(why);
        }
        Ok(())
    }

    #[test]
    fn what_cannot_be_heard_cannot_be_listened_to() -> TestResult {
        let mut harness = bench(Shelf::open(None).0)?;
        click(&mut harness, "Lab listen");
        assert_eq!(harness.state().heard, 1);
        harness.state_mut().audible = false;
        harness.run();
        let listen = harness.get_by_label("Lab listen");
        assert!(listen.accesskit_node().is_disabled());
        harness.get_by_label("Silent: muted, or another track plays solo.");
        Ok(())
    }
}
