//! A window with sliders for making an instrument by ear.
//!
//! Pick a start, move the knobs while it plays, and copy the code into the
//! sound bank. `CONTRIBUTING.md` says where it goes.
//!
//! ```sh
//! cargo run -p syzygy --example sound_lab
//! ```

use std::error::Error;
use std::fmt::Write as _;
use std::ops::RangeInclusive;
use std::time::Duration;

use eframe::egui::{self, ComboBox, Key, Slider};
use syzygy_audio::{
    Arrangement, Bell, Cymbal, Design, Drum, EqSettings, Player, SoundSet, StripSettings,
    builtin_designs, builtin_names, builtin_sound,
};
use syzygy_engine::{Instrument, StepDuration, Tempo, Track};

/// What the instrument plays when it is alone: every strength is in it.
const ALONE: &str = "X.x.x.g.X.xgx.g.";
/// The starter groove, which it joins.
const GROOVE: [(Instrument, usize, &str, f32); 4] = [
    (Instrument::Ride, 0, "X.x.x..", 0.64),
    (Instrument::HiHat, 2, "X...", 1.0),
    (Instrument::Snare, 0, "....X...", 1.0),
    (Instrument::Kick, 0, "X..", 1.0),
];
const FRACTION: RangeInclusive<f64> = 0.0..=1.0;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Syzygy sound lab")
            .with_inner_size([560.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Syzygy sound lab",
        options,
        Box::new(|_| Ok(Box::new(Lab::new()?))),
    )
}

/// One number of a design, as a slider.
struct Knob<'a> {
    field: &'static str,
    help: &'static str,
    value: &'a mut f64,
    range: RangeInclusive<f64>,
}

fn knob<'a>(
    field: &'static str,
    help: &'static str,
    value: &'a mut f64,
    range: RangeInclusive<f64>,
) -> Knob<'a> {
    Knob {
        field,
        help,
        value,
        range,
    }
}

/// The name of the design's family, and its knobs.
fn knobs(design: &mut Design) -> (&'static str, Vec<Knob<'_>>) {
    match design {
        Design::Drum(drum) => ("Drum", drum_knobs(drum)),
        Design::Bell(bell) => ("Bell", bell_knobs(bell)),
        Design::Cymbal(cymbal) => ("Cymbal", cymbal_knobs(cymbal)),
    }
}

fn drum_knobs(drum: &mut Drum) -> Vec<Knob<'_>> {
    vec![
        knob(
            "pitch_hz",
            "Its lowest tone",
            &mut drum.pitch_hz,
            25.0..=600.0,
        ),
        knob(
            "seconds",
            "How long the head rings",
            &mut drum.seconds,
            0.05..=3.0,
        ),
        knob(
            "drop",
            "How far the pitch falls after the hit",
            &mut drum.drop,
            FRACTION,
        ),
        knob(
            "overtones",
            "0 is a pure boom, 1 an open drum",
            &mut drum.overtones,
            FRACTION,
        ),
        knob(
            "click",
            "The beater or the stick landing",
            &mut drum.click,
            FRACTION,
        ),
        knob(
            "wires",
            "The rattle of snare wires",
            &mut drum.wires,
            FRACTION,
        ),
        knob(
            "brightness",
            "How high all but the lowest tone sounds",
            &mut drum.brightness,
            FRACTION,
        ),
        knob("punch", "How full it is", &mut drum.punch, FRACTION),
        knob(
            "level",
            "How loud it is in the kit",
            &mut drum.level,
            FRACTION,
        ),
    ]
}

fn bell_knobs(bell: &mut Bell) -> Vec<Knob<'_>> {
    vec![
        knob(
            "pitch_hz",
            "Its lowest tone",
            &mut bell.pitch_hz,
            100.0..=3_000.0,
        ),
        knob(
            "seconds",
            "How long it rings",
            &mut bell.seconds,
            0.05..=4.0,
        ),
        knob(
            "clank",
            "0 is the cup of a ride, 1 a cowbell",
            &mut bell.clank,
            FRACTION,
        ),
        knob(
            "overtones",
            "The tones above the lowest one",
            &mut bell.overtones,
            FRACTION,
        ),
        knob("stick", "The stick landing", &mut bell.stick, FRACTION),
        knob(
            "brightness",
            "How high it sounds",
            &mut bell.brightness,
            FRACTION,
        ),
        knob(
            "level",
            "How loud it is in the kit",
            &mut bell.level,
            FRACTION,
        ),
    ]
}

fn cymbal_knobs(cymbal: &mut Cymbal) -> Vec<Knob<'_>> {
    vec![
        knob(
            "seconds",
            "How long it rings",
            &mut cymbal.seconds,
            0.05..=6.0,
        ),
        knob(
            "brightness",
            "0 is dark, 1 is crisp",
            &mut cymbal.brightness,
            FRACTION,
        ),
        knob(
            "stick",
            "The stick landing: a noisy tick",
            &mut cymbal.stick,
            FRACTION,
        ),
        knob(
            "ping",
            "The ting right after it",
            &mut cymbal.ping,
            FRACTION,
        ),
        knob("wash", "The hiss that stays", &mut cymbal.wash, FRACTION),
        knob(
            "ring",
            "Tones that keep ringing: much of it is metallic",
            &mut cymbal.ring,
            FRACTION,
        ),
        knob(
            "level",
            "How loud it is in the kit",
            &mut cymbal.level,
            FRACTION,
        ),
    ]
}

/// The entry for the sound bank that makes this design.
fn code(name: &str, mut design: Design) -> String {
    let (family, knobs) = knobs(&mut design);
    let mut code = format!("design(\n    {name:?},\n    Design::{family}({family} {{\n");
    for Knob { field, value, .. } in knobs {
        // Writing to a string cannot fail.
        let _ = writeln!(code, "        {field}: {value:?},");
    }
    code.push_str("    }),\n),\n");
    code
}

/// What there is to start from: one of each kind, and the bank's own designs.
fn starts() -> Vec<(String, Instrument, Design)> {
    let mut starts = vec![
        (
            "Kick".to_owned(),
            Instrument::Kick,
            Design::Drum(Drum::KICK),
        ),
        (
            "Snare".to_owned(),
            Instrument::Snare,
            Design::Drum(Drum::SNARE),
        ),
        ("Tom".to_owned(), Instrument::Kick, Design::Drum(Drum::TOM)),
        (
            "Hi-hat".to_owned(),
            Instrument::HiHat,
            Design::Cymbal(Cymbal::HI_HAT),
        ),
        (
            "Ride".to_owned(),
            Instrument::Ride,
            Design::Cymbal(Cymbal::RIDE),
        ),
        (
            "Ride bell".to_owned(),
            Instrument::RideBell,
            Design::Bell(Bell::RIDE_BELL),
        ),
        (
            "Cowbell".to_owned(),
            Instrument::Cowbell,
            Design::Bell(Bell::COWBELL),
        ),
    ];
    starts.extend(
        builtin_designs().map(|(instrument, name, design)| {
            (format!("{instrument}, {name}"), instrument, design)
        }),
    );
    starts
}

struct Lab {
    player: Player,
    starts: Vec<(String, Instrument, Design)>,
    name: String,
    design: Design,
    /// The instrument it stands in for in the groove.
    plays_as: Instrument,
    in_groove: bool,
    /// A built-in sound to hear in its place, to compare them.
    instead: Option<usize>,
    /// What went wrong last, if anything.
    problem: Option<String>,
}

impl Lab {
    fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let mut lab = Self {
            player: Player::new(Tempo::new(100)?)?,
            starts: starts(),
            name: "My sound".to_owned(),
            design: Design::Cymbal(Cymbal::RIDE),
            plays_as: Instrument::Ride,
            in_groove: false,
            instead: None,
            problem: None,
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
            Some(variant) => builtin_sound(self.plays_as, variant, rate),
            None => self.design.sounds(rate),
        };
        let mut lanes: Vec<(Instrument, &str, f32, SoundSet)> = Vec::new();
        if self.in_groove {
            for (instrument, variant, cell, gain) in GROOVE {
                let sound = if instrument == self.plays_as {
                    sound.clone()
                } else {
                    builtin_sound(instrument, variant, rate)
                };
                lanes.push((instrument, cell, gain, sound));
            }
        }
        if lanes.iter().all(|lane| lane.0 != self.plays_as) {
            lanes.push((self.plays_as, ALONE, 1.0, sound));
        }
        let mut tracks = Vec::new();
        let mut strips = Vec::new();
        for (instrument, cell, gain, sound) in lanes {
            let step = StepDuration::SIXTEENTH;
            let cell = cell.parse()?;
            tracks.push((
                Track {
                    instrument,
                    cell,
                    step,
                },
                sound,
            ));
            strips.push(StripSettings::new(gain, EqSettings::FLAT));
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

    /// Draws the choice of what to start from. Returns whether it changed.
    fn start_picker(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ComboBox::from_label("start from")
            .selected_text("Choose…")
            .show_ui(ui, |ui| {
                for (name, instrument, design) in &self.starts {
                    if ui.selectable_label(false, name).clicked() {
                        self.design = *design;
                        self.plays_as = *instrument;
                        self.instead = None;
                        changed = true;
                    }
                }
            });
        changed
    }

    /// Draws the choice between this sound and a built-in one. Returns
    /// whether it changed.
    fn comparison(&mut self, ui: &mut egui::Ui) -> bool {
        let before = self.instead;
        ui.horizontal(|ui| {
            ui.label("Hear");
            ui.selectable_value(&mut self.instead, None, "this one");
            ui.label("or the built-in");
            for (variant, name) in builtin_names(self.plays_as).enumerate() {
                ui.selectable_value(&mut self.instead, Some(variant), name);
            }
        });
        self.instead != before
    }

    /// Draws the sliders. Returns whether the sound has to be made again.
    fn sliders(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.spacing_mut().slider_width = 260.0;
        for knob in knobs(&mut self.design).1 {
            let label = knob.field.replace('_', " ");
            let slider = Slider::new(knob.value, knob.range)
                .max_decimals(2)
                .text(label);
            let slider = ui.add(slider).on_hover_text(knob.help);
            // A cymbal takes too long to make it on every move of the mouse.
            changed |= slider.drag_stopped() || (slider.changed() && !slider.dragged());
        }
        if changed {
            self.instead = None;
        }
        changed
    }
}

impl eframe::App for Lab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let mut changed = false;
            ui.horizontal(|ui| {
                let label = if self.player.is_playing() {
                    "Stop"
                } else {
                    "Play"
                };
                let typing = ui.ctx().text_edit_focused();
                let space = !typing && ui.input(|input| input.key_pressed(Key::Space));
                if ui.button(label).clicked() || space {
                    self.toggle();
                }
                changed |= ui
                    .selectable_value(&mut self.in_groove, false, "alone")
                    .changed();
                changed |= ui
                    .selectable_value(&mut self.in_groove, true, "in a groove")
                    .changed();
            });
            changed |= self.start_picker(ui);
            ui.separator();
            changed |= self.sliders(ui);
            ui.separator();
            changed |= self.comparison(ui);
            if changed {
                self.refresh();
            }
            ui.separator();
            ui.horizontal(|ui| {
                let label = ui.label("Name");
                ui.text_edit_singleline(&mut self.name)
                    .labelled_by(label.id);
                if ui.button("Copy code").clicked() {
                    ui.ctx().copy_text(code(&self.name, self.design));
                }
            });
            let label = ui.label("Code for the sound bank");
            let mut text = code(&self.name, self.design);
            ui.add(
                egui::TextEdit::multiline(&mut text)
                    .code_editor()
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            if let Some(problem) = &self.problem {
                ui.colored_label(ui.visuals().error_fg_color, problem);
            }
        });
        // The audio thread starts and stops a moment after it is asked to.
        ui.ctx().request_repaint_after(Duration::from_millis(100));
    }
}
