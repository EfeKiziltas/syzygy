//! The line under the panel of an instrument: hearing it, and keeping it on a
//! list for later.
//!
//! The window shows it for the user's own list and the sound lab for the list
//! that comes with the app. Both ask before one instrument takes the place of
//! another, since there is no Undo for a list.

use std::sync::Arc;

use eframe::egui::{self, RichText};

use crate::instrument::shelf::{Shelf, ShelfError};
use crate::instrument::{MadeInstrument, Name};

/// What a list is called where the user reads about it.
#[derive(Debug, Clone, Copy)]
pub struct List {
    /// The name within a sentence.
    name: &'static str,
    /// The name at the start of one.
    title: &'static str,
    /// Where an instrument is that is not on the list.
    elsewhere: &'static str,
    /// What saving to it does.
    save_help: &'static str,
    /// Why its buttons cannot be pressed.
    unusable: &'static str,
}

/// The list that the user keeps.
pub const MINE: List = List {
    name: "my instruments",
    title: "My instruments",
    elsewhere: "Only in this pattern so far",
    save_help: "Use it in other patterns too. This pattern has it either way",
    unusable: "The list of your instruments cannot be read or written, so nothing can be kept in it",
};

/// The list that comes with the app.
pub const APP: List = List {
    name: "the app",
    title: "The app",
    elsewhere: "Only in the lab so far",
    save_help: "Writes it into crates/app/assets/instruments.json",
    unusable: "The app's list of instruments cannot be read or written, so nothing can be kept in it",
};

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
    /// Does it with `made` to `list`, which `lists` holds. Returns the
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
        list: List,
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
            lists.keep(Arc::clone(&made))?;
            "is saved in"
        };
        let said = format!("{} {done} {}", made.name, list.name);
        Ok((made, said))
    }
}

/// Why something cannot be listened to.
const SILENT: &str = "This track is silent: it is muted, or another one plays solo";

/// The button that has it heard once; `audible` says whether it can be heard at
/// all. Returns whether it was clicked. `scope` names it for screen readers.
pub fn listen_button(ui: &mut egui::Ui, scope: &str, audible: bool) -> bool {
    ui.add_enabled(audible, egui::Button::new("Listen"))
        .on_disabled_hover_text(SILENT)
        .accessible_name(format!("{scope} listen"))
        .clicked()
}

/// Where the instrument stands with `list`, and the buttons that put it there or
/// take it off. `shelf` holds that list.
///
/// The list may have another one of the same name: an earlier state of this one,
/// or one that has nothing to do with it, as in a pattern that a friend made.
/// The buttons say what happens to that one. `taken` says which names belong to
/// another instrument beside this one, which a new name must not be.
pub fn shelf_footer(
    ui: &mut egui::Ui,
    scope: &str,
    made: &MadeInstrument,
    shelf: &Shelf,
    list: List,
    taken: &dyn Fn(&str) -> bool,
) -> Option<Choice> {
    let mut choice = None;
    // `said` is the name for screen readers, which has no line of status before it.
    let button = |ui: &mut egui::Ui, label: &str, said: &str, help: &str| {
        // Named for what it does: a click that began on one of these buttons must
        // not end on another that took its place.
        let button = ui.push_id(label, |ui| {
            ui.add_enabled(shelf.can_keep(), egui::Button::new(label))
        });
        button
            .inner
            .on_hover_text(help)
            .on_disabled_hover_text(list.unusable)
            .accessible_name(format!("{scope} {}", said.to_lowercase()))
            .clicked()
    };
    let status = |ui: &mut egui::Ui, text: String| ui.label(RichText::new(text).weak());
    match shelf.namesake(made) {
        None => {
            status(ui, list.elsewhere.to_owned());
            let label = format!("Save to {}", list.name);
            if button(ui, &label, &label, list.save_help) {
                choice = Some(Choice::Keep);
            }
        }
        Some(kept) if **kept == *made => {
            status(ui, format!("In {}", list.name));
            let label = format!("Remove from {}", list.name);
            if button(ui, &label, &label, "Patterns that use it keep it") {
                choice = Some(Choice::Forget);
            }
        }
        Some(_) => {
            let name = &made.name;
            status(ui, format!("{} has a different {name}", list.title));
            let help = format!(
                "{} has another {name}. This one takes its place, and Undo does not bring that one back",
                list.title
            );
            let said = format!("Replace {name} in {}", list.name);
            if button(ui, "Replace it", &said, &help) {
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
    use crate::fixtures::shaker;
    use crate::instrument::Tint;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A window with only the footer in it, which does what is chosen there.
    struct Bench {
        shelf: Shelf,
        made: Arc<MadeInstrument>,
        list: List,
        audible: bool,
        heard: usize,
        said: String,
    }

    fn bench(
        shelf: Shelf,
        list: List,
    ) -> Result<Harness<'static, Bench>, Box<dyn std::error::Error>> {
        let bench = Bench {
            shelf,
            made: Arc::new(shaker()?),
            list,
            audible: true,
            heard: 0,
            said: String::new(),
        };
        let builder = Harness::builder().with_size([900.0, 100.0]);
        Ok(builder.build_ui_state(
            |ui, bench: &mut Bench| {
                ui.horizontal_wrapped(|ui| {
                    bench.heard += usize::from(listen_button(ui, "Lab", bench.audible));
                    let taken = |name: &str| name == "Shaker 2";
                    let choice =
                        shelf_footer(ui, "Lab", &bench.made, &bench.shelf, bench.list, &taken);
                    if let Some(choice) = choice {
                        match choice.carry_out(&mut bench.shelf, &bench.made, bench.list) {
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
        for (list, name, elsewhere, title) in [
            (
                MINE,
                "my instruments",
                "Only in this pattern so far",
                "My instruments",
            ),
            (APP, "the app", "Only in the lab so far", "The app"),
        ] {
            let folder = tempfile::tempdir()?;
            let file = folder.path().join("instruments.json");
            let mut harness = bench(Shelf::open(Some(file.clone())).0, list)?;
            assert!(harness.query_by_label(elsewhere).is_some());
            click(&mut harness, &format!("Lab save to {name}"));
            assert_eq!(harness.state().said, format!("Shaker is saved in {name}"));
            assert!(harness.query_by_label(&format!("In {name}")).is_some());

            Arc::make_mut(&mut harness.state_mut().made).tint = Tint::Brown;
            harness.run();
            let different = format!("{title} has a different Shaker");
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
        let mut harness = bench(shelf, MINE)?;
        let made = Arc::clone(&harness.state().made);
        let new = Name::new("Egg")?;
        let state = harness.state_mut();
        let done = Choice::KeepAs(new).carry_out(&mut state.shelf, &state.made, MINE);
        assert!(done.is_err());
        assert_eq!(harness.state().made, made);
        click(&mut harness, "Lab save to my instruments");
        assert!(harness.state().said.contains("list of instruments"));
        Ok(())
    }

    #[test]
    fn the_buttons_of_a_list_that_cannot_be_used_say_why_they_are_grey() -> TestResult {
        for (list, button, why) in [
            (
                MINE,
                "Lab save to my instruments",
                "your instruments cannot be read",
            ),
            (
                APP,
                "Lab save to the app",
                "The app's list of instruments cannot be read",
            ),
        ] {
            let mut harness = bench(Shelf::open(None).0, list)?;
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
        let mut harness = bench(Shelf::open(None).0, MINE)?;
        click(&mut harness, "Lab listen");
        assert_eq!(harness.state().heard, 1);
        harness.state_mut().audible = false;
        harness.run();
        let listen = harness.get_by_label("Lab listen");
        assert!(listen.accesskit_node().is_disabled());
        listen.hover();
        harness.run_steps(8);
        harness.get_by_label_contains("This track is silent");
        Ok(())
    }
}
