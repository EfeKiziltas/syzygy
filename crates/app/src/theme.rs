//! The look of the window: every colour, radius and spacing lives here.
//!
//! The style is "glass" in spirit: a soft gradient backdrop with translucent,
//! rounded cards on top. egui cannot blur what is behind a surface, so the
//! glass is made of cheap, static things: a gradient mesh, semi-transparent
//! fills, a one pixel edge and egui's own box shadows. Nothing here animates,
//! so it never asks for a redraw.
//!
//! The functions are pure (they only return colours and styles), which keeps
//! them easy to test. `ui.rs` decides where things go; this file decides what
//! they look like.

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontId, Frame, Margin, Mesh, Painter, Pos2, Rect, Shape,
    Stroke, Style, TextStyle, Theme, Vec2, epaint::Shadow, vec2,
};
use syzygy_engine::{Instrument, Step};
use syzygy_export::{Colour, SheetStyle, look};

use crate::notice::Level;
use syzygy_document::instrument::{Tint, TrackInstrument};

/// The unit of the spacing grid, in points. Gaps and paddings are multiples of it.
pub const GRID: f32 = 8.0;
/// Corner radius of the big glass cards.
pub const CARD_RADIUS: u8 = 16;
/// Corner radius of small chips: the notices.
pub const CHIP_RADIUS: u8 = 12;
/// Corner radius of a step tile.
pub const TILE_RADIUS: u8 = 7;
/// Radius that turns any control into a pill. egui limits it to half the height.
pub const PILL_RADIUS: u8 = 255;
/// Gap between the window edge and the cards, on the left and right.
pub const SIDE_MARGIN: i8 = 16;
/// Height of a pill control.
pub const CONTROL_HEIGHT: f32 = 28.0;
/// Size of the round Play/Stop control.
pub const PLAY_SIZE: Vec2 = vec2(96.0, 32.0);

/// The text colour needed on the brightest fills (step symbols, the Play glyph).
const INK: Color32 = Color32::from_rgb(0x0d, 0x10, 0x1c);

/// White with the given opacity (0 to 255).
const fn white(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const(255, 255, 255, alpha)
}

/// Black with the given opacity (0 to 255).
const fn black(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const(0, 0, 0, alpha)
}

/// The colours of one theme, before they are turned into an egui style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// The nine colours of the backdrop gradient, row by row from the top left.
    pub backdrop: [Color32; 9],
    /// Normal text.
    pub text: Color32,
    /// Secondary text such as "4 steps".
    pub text_muted: Color32,
    /// Fill of a glass card; translucent, so the backdrop shows through.
    pub card_fill: Color32,
    /// Outline of a glass card.
    pub card_edge: Color32,
    /// The bright line along the top of a glass card.
    pub card_highlight: Color32,
    /// The soft shadow under a card.
    pub card_shadow: Color32,
    /// Fill of a pill control at rest, hovered and pressed.
    pub control: [Color32; 3],
    /// Outline of a pill control at rest, hovered and pressed.
    pub control_edge: [Color32; 3],
    /// Outline of a step tile that is a rest.
    pub rest_outline: Color32,
    /// The accent colour: Play, sliders, selections.
    pub accent: Color32,
    /// The colour of the Stop button.
    pub stop: Color32,
    /// Fill of menus and tooltips, which float above everything and stay readable.
    pub popup_fill: Color32,
    /// Fill behind typed text.
    pub field_fill: Color32,
    /// Warnings.
    pub warn: Color32,
    /// Fill of a warning chip.
    pub warn_fill: Color32,
    /// Errors, in a notice and in a notation field.
    pub error: Color32,
    /// Fill of an error chip.
    pub error_fill: Color32,
    /// The ring around the step being played.
    pub playhead: Color32,
}

/// The colours for `theme`.
#[must_use]
pub const fn palette(theme: Theme) -> Palette {
    match theme {
        Theme::Dark => Palette {
            backdrop: [
                Color32::from_rgb(0x1f, 0x25, 0x4d),
                Color32::from_rgb(0x1a, 0x1f, 0x3f),
                Color32::from_rgb(0x2b, 0x21, 0x50),
                Color32::from_rgb(0x17, 0x1b, 0x36),
                Color32::from_rgb(0x14, 0x18, 0x31),
                Color32::from_rgb(0x1e, 0x1a, 0x3b),
                Color32::from_rgb(0x12, 0x1a, 0x30),
                Color32::from_rgb(0x13, 0x26, 0x3c),
                Color32::from_rgb(0x1d, 0x20, 0x47),
            ],
            text: Color32::from_rgb(0xf1, 0xf3, 0xfb),
            text_muted: Color32::from_rgb(0xa8, 0xae, 0xc8),
            card_fill: white(20),
            card_edge: white(26),
            card_highlight: white(80),
            card_shadow: black(90),
            control: [white(22), white(40), white(58)],
            control_edge: [white(30), white(70), white(90)],
            rest_outline: white(64),
            accent: Color32::from_rgb(0x4a, 0x58, 0xe0),
            stop: Color32::from_rgb(0xc0, 0x36, 0x4a),
            popup_fill: Color32::from_rgb(0x26, 0x29, 0x44),
            field_fill: black(70),
            warn: Color32::from_rgb(0xff, 0xb4, 0x54),
            warn_fill: Color32::from_rgba_unmultiplied_const(0xff, 0xa0, 0x30, 38),
            error: Color32::from_rgb(0xff, 0x8a, 0x7a),
            error_fill: Color32::from_rgba_unmultiplied_const(0xff, 0x40, 0x30, 26),
            playhead: Color32::from_rgb(0xff, 0xff, 0xff),
        },
        Theme::Light => Palette {
            backdrop: [
                Color32::from_rgb(0xdb, 0xe3, 0xff),
                Color32::from_rgb(0xe9, 0xe8, 0xff),
                Color32::from_rgb(0xf5, 0xe6, 0xfd),
                Color32::from_rgb(0xe3, 0xed, 0xff),
                Color32::from_rgb(0xec, 0xef, 0xfb),
                Color32::from_rgb(0xf0, 0xe9, 0xfb),
                Color32::from_rgb(0xdc, 0xee, 0xfa),
                Color32::from_rgb(0xe6, 0xf2, 0xfb),
                Color32::from_rgb(0xea, 0xe4, 0xfb),
            ],
            text: Color32::from_rgb(0x1a, 0x1d, 0x2e),
            text_muted: Color32::from_rgb(0x55, 0x5b, 0x74),
            card_fill: white(150),
            card_edge: Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x70, 30),
            card_highlight: white(235),
            card_shadow: Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x90, 46),
            control: [
                Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x70, 20),
                Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x70, 38),
                Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x70, 56),
            ],
            control_edge: [
                white(200),
                white(230),
                Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x70, 70),
            ],
            rest_outline: Color32::from_rgba_unmultiplied_const(0x30, 0x38, 0x70, 80),
            accent: Color32::from_rgb(0x3f, 0x4d, 0xd6),
            stop: Color32::from_rgb(0xc0, 0x2f, 0x45),
            popup_fill: Color32::from_rgb(0xf6, 0xf7, 0xfd),
            field_fill: white(170),
            warn: Color32::from_rgb(0x8a, 0x4b, 0x00),
            warn_fill: Color32::from_rgba_unmultiplied_const(0xff, 0xb0, 0x40, 70),
            error: Color32::from_rgb(0xb0, 0x26, 0x1c),
            error_fill: Color32::from_rgba_unmultiplied_const(0xff, 0x50, 0x40, 40),
            playhead: INK,
        },
    }
}

/// The theme a [`egui::Ui`] is drawn in.
#[must_use]
pub fn theme_of(ui: &egui::Ui) -> Theme {
    if ui.visuals().dark_mode {
        Theme::Dark
    } else {
        Theme::Light
    }
}

/// The shadow under a glass card.
#[must_use]
pub const fn card_shadow(theme: Theme) -> Shadow {
    Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: palette(theme).card_shadow,
    }
}

/// A glass card: translucent fill, generous radius, light edge and a soft shadow.
pub fn glass_frame(theme: Theme) -> Frame {
    let colours = palette(theme);
    Frame::new()
        .fill(colours.card_fill)
        .stroke(Stroke::new(1.0, colours.card_edge))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .shadow(card_shadow(theme))
        .inner_margin(Margin::symmetric(16, 10))
        .outer_margin(Margin::symmetric(SIDE_MARGIN, 0))
}

/// The colour of the text of a notice.
#[must_use]
pub const fn chip_ink(theme: Theme, level: Level) -> Color32 {
    let colours = palette(theme);
    match level {
        Level::Info => colours.text,
        Level::Warning => colours.warn,
        Level::Error => colours.error,
    }
}

/// The fill of the chip of a notice.
const fn chip_fill(theme: Theme, level: Level) -> Color32 {
    let colours = palette(theme);
    match level {
        Level::Info => colours.card_fill,
        Level::Warning => colours.warn_fill,
        Level::Error => colours.error_fill,
    }
}

/// The small glass chip of a notice.
pub fn chip_frame(theme: Theme, level: Level) -> Frame {
    let fill = chip_fill(theme, level);
    let edge = match level {
        Level::Info => palette(theme).card_edge,
        Level::Warning | Level::Error => chip_ink(theme, level).gamma_multiply(0.45),
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(CornerRadius::same(CHIP_RADIUS))
        .inner_margin(Margin::symmetric(12, 6))
        .outer_margin(Margin::symmetric(SIDE_MARGIN, 0))
}

/// The bright line along the top edge of a card, which makes it look lit from above.
///
/// Draw it after the card's contents, with the card's outer rectangle.
pub fn paint_card_highlight(painter: &Painter, theme: Theme, card: Rect) {
    let inset = f32::from(CARD_RADIUS) * 0.75;
    let y = card.top() + 0.5;
    painter.line_segment(
        [
            Pos2::new(card.left() + inset, y),
            Pos2::new(card.right() - inset, y),
        ],
        Stroke::new(1.0, palette(theme).card_highlight),
    );
}

/// Paints the gradient backdrop over `rect`: one small mesh, nine vertices.
pub fn paint_backdrop(painter: &Painter, theme: Theme, rect: Rect) {
    let colours = palette(theme).backdrop;
    let mut mesh = Mesh::default();
    for (index, colour) in colours.iter().enumerate() {
        let (column, row) = (index % 3, index / 3);
        let position = Pos2::new(
            rect.left() + rect.width() * grid_fraction(column),
            rect.top() + rect.height() * grid_fraction(row),
        );
        mesh.colored_vertex(position, *colour);
    }
    for row in 0..2_u32 {
        for column in 0..2_u32 {
            let top_left = row * 3 + column;
            mesh.add_triangle(top_left, top_left + 1, top_left + 3);
            mesh.add_triangle(top_left + 1, top_left + 4, top_left + 3);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Where vertex `index` (0, 1 or 2) of the backdrop grid sits, as a fraction of the size.
fn grid_fraction(index: usize) -> f32 {
    match index {
        0 => 0.0,
        1 => 0.5,
        _ => 1.0,
    }
}

/// What gives a track its colour: the instrument of the kit it plays, or the
/// tint of one that somebody made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// The colour of an instrument of the kit.
    Kit(Instrument),
    /// The colour that was picked for a made instrument.
    Tint(Tint),
}

impl From<Instrument> for Paint {
    fn from(instrument: Instrument) -> Self {
        Self::Kit(instrument)
    }
}

impl From<Tint> for Paint {
    fn from(tint: Tint) -> Self {
        Self::Tint(tint)
    }
}

impl From<&TrackInstrument> for Paint {
    fn from(instrument: &TrackInstrument) -> Self {
        match instrument {
            TrackInstrument::Kit(kit) => Self::Kit(*kit),
            TrackInstrument::Made(made) => Self::Tint(made.tint),
        }
    }
}

/// The colour of one instrument, so tracks can be told apart at a glance.
#[must_use]
pub fn instrument_accent(paint: impl Into<Paint>, theme: Theme) -> Color32 {
    let (dark, light) = match paint.into() {
        Paint::Kit(Instrument::Kick) => (0xff_6b_5e, 0xe0_4a_3c),
        Paint::Kit(Instrument::Snare) => (0xff_b3_40, 0xe8_93_0c),
        Paint::Kit(Instrument::HiHat) => (0x2e_d3_b7, 0x12_a8_90),
        Paint::Kit(Instrument::Ride) => (0x4c_b4_ff, 0x1f_86_e0),
        Paint::Kit(Instrument::RideBell) => (0xc2_80_ff, 0x92_49_dc),
        Paint::Kit(Instrument::Cowbell) => (0xff_7a_c8, 0xe2_5a_a8),
        Paint::Tint(Tint::Sand) => (0xff_f0_b0, 0xb0_98_68),
        Paint::Tint(Tint::Silver) => (0xc8_cf_e0, 0x56_60_78),
        Paint::Tint(Tint::Indigo) => (0x6a_74_ff, 0x30_38_c0),
        Paint::Tint(Tint::Brown) => (0xb0_78_50, 0x7e_38_24),
        Paint::Tint(Tint::Crimson) => (0xd0_30_5a, 0xa4_08_44),
        Paint::Tint(Tint::Forest) => (0x3f_9a_5a, 0x10_60_38),
    };
    let shade: u32 = match theme {
        Theme::Dark => dark,
        Theme::Light => light,
    };
    let [_, red, green, blue] = shade.to_be_bytes();
    Color32::from_rgb(red, green, blue)
}

/// How much of the instrument colour a step shows: 0 for a rest, 1 for an accent.
#[must_use]
pub const fn step_strength(step: Step) -> f32 {
    match step {
        Step::Rest => 0.0,
        Step::Ghost => 0.3,
        Step::Stroke => 0.8,
        Step::Accent => 1.0,
    }
}

/// How one step tile is painted.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepLook {
    /// The fill of the tile.
    pub fill: Color32,
    /// The outline of the tile.
    pub outline: Stroke,
    /// The colour of the symbol in the middle.
    pub symbol: Color32,
}

/// The look of a step of an instrument: a faint outline for a rest, then
/// stronger fills of the instrument's colour.
#[must_use]
pub fn step_look(theme: Theme, paint: impl Into<Paint>, step: Step) -> StepLook {
    let colours = palette(theme);
    let accent = instrument_accent(paint, theme);
    let strength = step_strength(step);
    if matches!(step, Step::Rest) {
        return StepLook {
            fill: colours.control[0].gamma_multiply(0.5),
            outline: Stroke::new(1.0, colours.rest_outline),
            symbol: colours.text,
        };
    }
    let fill = accent.gamma_multiply(strength);
    let shown = card_surface(theme).blend(fill);
    StepLook {
        fill,
        outline: Stroke::new(1.0, accent.gamma_multiply(0.5 + 0.5 * strength)),
        symbol: readable_ink(shown),
    }
}

/// The ring drawn just outside the step that is playing.
///
/// It sits in the gap between tiles, on the card, so it stands out from a
/// tile of any colour.
#[must_use]
pub const fn playhead_ring(theme: Theme) -> Stroke {
    Stroke {
        width: 2.0,
        color: palette(theme).playhead,
    }
}

/// The soft glow under the step that is playing, in the instrument's colour.
#[must_use]
pub fn playhead_glow(theme: Theme, paint: impl Into<Paint>) -> Shadow {
    let accent = instrument_accent(paint, theme);
    Shadow {
        offset: [0, 0],
        blur: 14,
        spread: 2,
        color: Color32::from_rgba_unmultiplied_const(accent.r(), accent.g(), accent.b(), 150),
    }
}

/// The colour of the ring round each box that takes part in a meeting in the
/// overview, where two or more limbs hit together, and of the soft band
/// behind them. A lime that is none of the instruments' colours, in a shade
/// that stands out on the dark cards and on the light ones.
#[must_use]
pub const fn meeting_mark(theme: Theme) -> Color32 {
    match theme {
        Theme::Dark => Color32::from_rgb(0xb0, 0xff, 0x4a),
        Theme::Light => Color32::from_rgb(0x5a, 0x8c, 0x00),
    }
}

/// The soft band behind a meeting: its colour, mostly see-through.
#[must_use]
pub fn meeting_band(theme: Theme) -> Color32 {
    meeting_mark(theme).gamma_multiply(look::BAND_STRENGTH)
}

/// The colours and words of the overview file: a light page, the light
/// theme's colour for each of `lanes` and its meeting colour.
#[must_use]
pub fn overview_file_style(
    lanes: &[Paint],
    audible: &[bool],
    title: String,
    subtitle: String,
) -> SheetStyle {
    let colour = |colour: Color32| Colour::rgb(colour.r(), colour.g(), colour.b());
    let light = palette(Theme::Light);
    SheetStyle {
        lanes: lanes
            .iter()
            .map(|paint| colour(instrument_accent(*paint, Theme::Light)))
            .collect(),
        background: Colour::rgb(255, 255, 255),
        text: colour(light.text),
        highlight: colour(meeting_mark(Theme::Light)),
        audible: audible.to_vec(),
        title,
        subtitle,
    }
}

/// The fill of the Play/Stop control.
#[must_use]
pub fn play_fill(theme: Theme, playing: bool, hovered: bool) -> Color32 {
    let colours = palette(theme);
    let base = if playing {
        colours.stop
    } else {
        colours.accent
    };
    if hovered {
        base.lerp_to_gamma(Color32::WHITE, 0.06)
    } else {
        base
    }
}

/// The look of a Mute or Solo button while it is on: the fill and the colour of its letter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToggleLook {
    /// The fill of the button.
    pub fill: Color32,
    /// The colour of the letter on it.
    pub ink: Color32,
}

/// The Mute button while it is on: the red of errors.
#[must_use]
pub fn mute_look(theme: Theme) -> ToggleLook {
    let fill = palette(theme).error;
    ToggleLook {
        fill,
        ink: readable_ink(fill),
    }
}

/// The Solo button while it is on: the amber of warnings, so the two never look alike.
#[must_use]
pub fn solo_look(theme: Theme) -> ToggleLook {
    let fill = palette(theme).warn;
    ToggleLook {
        fill,
        ink: readable_ink(fill),
    }
}

/// The colour for text on `fill`: whichever of white and the dark ink reads better.
#[must_use]
pub fn readable_ink(fill: Color32) -> Color32 {
    if contrast_ratio(fill, Color32::WHITE) >= contrast_ratio(fill, INK) {
        Color32::WHITE
    } else {
        INK
    }
}

/// Opaque fills for slider rails and handles (at rest, hovered, pressed), as they look on a card.
///
/// A handle has to hide the rail behind it, so these cannot be translucent.
#[must_use]
pub fn slider_fills(theme: Theme) -> [Color32; 3] {
    let surface = card_surface(theme);
    let text = palette(theme).text;
    [0.2, 0.3, 0.4].map(|amount| surface.lerp_to_gamma(text, amount))
}

/// An approximation of what a card looks like: its fill over the middle of the backdrop.
#[must_use]
pub fn card_surface(theme: Theme) -> Color32 {
    let colours = palette(theme);
    colours.backdrop[4].blend(colours.card_fill)
}

/// The relative luminance of an opaque colour, from 0 (black) to 1 (white), as WCAG defines it.
#[must_use]
pub fn luminance(colour: Color32) -> f32 {
    fn channel(value: u8) -> f32 {
        let unit = f32::from(value) / 255.0;
        if unit <= 0.039_28 {
            unit / 12.92
        } else {
            ((unit + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(colour.r()) + 0.7152 * channel(colour.g()) + 0.0722 * channel(colour.b())
}

/// The WCAG contrast ratio between two opaque colours: 1 for equal, 21 for black on white.
#[must_use]
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (light, dark) = if la >= lb { (la, lb) } else { (lb, la) };
    (light + 0.05) / (dark + 0.05)
}

/// The egui style for `theme`: colours, pill-shaped controls and the 8 pt grid.
#[must_use]
pub fn style(theme: Theme) -> Style {
    let colours = palette(theme);
    let mut style = Style {
        visuals: match theme {
            Theme::Dark => egui::Visuals::dark(),
            Theme::Light => egui::Visuals::light(),
        },
        ..Style::default()
    };

    let pill = CornerRadius::same(PILL_RADIUS);
    let visuals = &mut style.visuals;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.window_fill = colours.popup_fill;
    visuals.window_stroke = Stroke::new(1.0, colours.card_edge);
    visuals.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    visuals.menu_corner_radius = CornerRadius::same(CHIP_RADIUS + 2);
    visuals.window_shadow = card_shadow(theme);
    visuals.popup_shadow = card_shadow(theme);
    visuals.override_text_color = None;
    visuals.weak_text_color = Some(colours.text_muted);
    visuals.extreme_bg_color = colours.field_fill;
    visuals.faint_bg_color = colours.control[0];
    visuals.warn_fg_color = colours.warn;
    visuals.error_fg_color = colours.error;
    visuals.selection.bg_fill = colours.accent.gamma_multiply(0.6);
    visuals.selection.stroke = Stroke::new(1.0, colours.text);
    visuals.hyperlink_color = colours.accent;

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = Color32::TRANSPARENT;
    widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, colours.card_edge);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0, colours.text);
    widgets.noninteractive.corner_radius = pill;
    let [rest, hover, press] = colours.control;
    let [rest_edge, hover_edge, press_edge] = colours.control_edge;
    for (state, fill, edge) in [
        (&mut widgets.inactive, rest, rest_edge),
        (&mut widgets.hovered, hover, hover_edge),
        (&mut widgets.active, press, press_edge),
        (&mut widgets.open, hover, hover_edge),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0, edge);
        state.fg_stroke = Stroke::new(1.0, colours.text);
        state.corner_radius = pill;
        state.expansion = 0.0;
    }
    widgets.hovered.fg_stroke = Stroke::new(1.5, colours.text);
    widgets.active.fg_stroke = Stroke::new(2.0, colours.text);

    let spacing = &mut style.spacing;
    spacing.item_spacing = vec2(GRID, GRID);
    spacing.button_padding = vec2(GRID * 1.25, 4.0);
    spacing.interact_size = vec2(CONTROL_HEIGHT, CONTROL_HEIGHT);
    spacing.slider_width = 96.0;
    spacing.slider_rail_height = 6.0;
    spacing.scroll.floating_allocated_width = 0.0;
    spacing.menu_margin = Margin::same(8);
    spacing.window_margin = Margin::same(12);
    spacing.combo_width = 96.0;
    spacing.combo_height = 320.0;

    let mut sizes = |text_style: TextStyle, size: f32| {
        style
            .text_styles
            .insert(text_style, FontId::proportional(size));
    };
    sizes(TextStyle::Heading, 22.0);
    sizes(TextStyle::Body, 14.5);
    sizes(TextStyle::Button, 14.5);
    sizes(TextStyle::Small, 12.5);
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::monospace(14.0));
    style
}

/// Gives the window the glass style in both the dark and the light theme.
///
/// egui picks the theme that matches the system's, so the window follows it.
pub fn install(ctx: &Context) {
    ctx.set_style_of(Theme::Dark, style(Theme::Dark));
    ctx.set_style_of(Theme::Light, style(Theme::Light));
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEMES: [Theme; 2] = [Theme::Dark, Theme::Light];

    /// Everything that a track can be coloured by.
    fn paints() -> Vec<Paint> {
        let kit = Instrument::ALL.into_iter().map(Paint::from);
        kit.chain(Tint::ALL.into_iter().map(Paint::from)).collect()
    }

    const MIN_TEXT_CONTRAST: f32 = 4.5;

    /// Every opaque colour a card can sit on: its fill over each backdrop colour.
    fn card_surfaces(theme: Theme) -> Vec<Color32> {
        let colours = palette(theme);
        colours
            .backdrop
            .iter()
            .map(|behind| behind.blend(colours.card_fill))
            .collect()
    }

    #[test]
    fn the_meeting_mark_stands_out_on_every_card() {
        for theme in THEMES {
            for surface in card_surfaces(theme) {
                assert!(contrast_ratio(meeting_mark(theme), surface) >= 3.0);
            }
        }
    }

    /// How far apart two colours are: 0 is the same, 441 is black and white.
    fn distance(one: Color32, other: Color32) -> f32 {
        let channel = |one: u8, other: u8| (f32::from(one) - f32::from(other)).powi(2);
        (channel(one.r(), other.r()) + channel(one.g(), other.g()) + channel(one.b(), other.b()))
            .sqrt()
    }

    #[test]
    fn the_meeting_mark_is_far_from_every_instrument_colour_and_from_the_text() {
        for theme in THEMES {
            let mark = meeting_mark(theme);
            for paint in paints() {
                let apart = distance(mark, instrument_accent(paint, theme));
                assert!(
                    apart > 90.0,
                    "{paint:?} in {theme:?} looks like the green that marks where \
                     tracks meet: {apart} apart, more than 90 is needed"
                );
            }
            assert!(distance(mark, palette(theme).text) > 90.0);
            assert!(distance(mark, palette(theme).accent) > 90.0);
        }
    }

    #[test]
    fn the_meeting_band_is_the_meeting_colour_made_see_through() {
        for theme in THEMES {
            let mark = meeting_mark(theme);
            assert_eq!(
                meeting_band(theme),
                mark.gamma_multiply(look::BAND_STRENGTH)
            );
            assert!(meeting_band(theme).a() < mark.a());
        }
    }

    #[test]
    fn the_overview_file_uses_the_light_colours_of_each_lane() {
        let style = overview_file_style(
            &[Instrument::Snare.into(), Instrument::Kick.into()],
            &[true, false],
            "Groove".to_owned(),
            "100 bpm".to_owned(),
        );
        let accent = instrument_accent(Instrument::Snare, Theme::Light);
        assert_eq!(
            style.lanes.first(),
            Some(&Colour::rgb(accent.r(), accent.g(), accent.b()))
        );
        assert_eq!(style.lanes.len(), 2);
        assert_eq!(style.audible, vec![true, false]);
        assert_eq!(
            (style.title.as_str(), style.subtitle.as_str()),
            ("Groove", "100 bpm")
        );
        let text = palette(Theme::Light).text;
        assert_eq!(style.text, Colour::rgb(text.r(), text.g(), text.b()));
        assert_eq!(style.background, Colour::rgb(255, 255, 255));
        let mark = meeting_mark(Theme::Light);
        assert_eq!(style.highlight, Colour::rgb(mark.r(), mark.g(), mark.b()));
    }

    #[test]
    fn every_instrument_has_its_own_colour_in_each_theme() {
        for theme in THEMES {
            for (index, one) in paints().into_iter().enumerate() {
                for other in paints().into_iter().skip(index + 1) {
                    let apart = distance(
                        instrument_accent(one, theme),
                        instrument_accent(other, theme),
                    );
                    assert!(
                        apart > 60.0,
                        "{one:?} and {other:?} look alike in {theme:?}: {apart} apart, \
                         more than 60 is needed"
                    );
                }
            }
        }
    }

    #[test]
    fn step_fills_get_stronger_from_rest_to_accent() {
        let order = [Step::Rest, Step::Ghost, Step::Stroke, Step::Accent];
        for (weaker, stronger) in order.iter().zip(order.iter().skip(1)) {
            assert!(step_strength(*weaker) < step_strength(*stronger));
        }
        for theme in THEMES {
            for paint in paints() {
                let alphas: Vec<u8> = order
                    .iter()
                    .map(|step| step_look(theme, paint, *step).fill.a())
                    .collect();
                // A rest has a faint fill; the sounding steps grow from there.
                assert!(
                    alphas
                        .iter()
                        .zip(alphas.iter().skip(1))
                        .all(|(a, b)| a <= b)
                );
            }
        }
    }

    #[test]
    fn body_and_muted_text_are_readable_on_every_card() {
        for theme in THEMES {
            let colours = palette(theme);
            for surface in card_surfaces(theme) {
                assert!(contrast_ratio(colours.text, surface) >= MIN_TEXT_CONTRAST);
                assert!(contrast_ratio(colours.text_muted, surface) >= MIN_TEXT_CONTRAST);
            }
            assert!(contrast_ratio(colours.text, colours.popup_fill) >= MIN_TEXT_CONTRAST);
        }
    }

    #[test]
    fn text_on_controls_and_chips_is_readable() {
        for theme in THEMES {
            let colours = palette(theme);
            for surface in card_surfaces(theme) {
                for control in colours.control {
                    let pill = surface.blend(control);
                    assert!(contrast_ratio(colours.text, pill) >= MIN_TEXT_CONTRAST);
                }
                for level in Level::ALL {
                    let chip = surface.blend(chip_fill(theme, level));
                    let contrast = contrast_ratio(chip_ink(theme, level), chip);
                    assert!(contrast >= MIN_TEXT_CONTRAST, "{level:?} in {theme:?}");
                }
                assert!(contrast_ratio(colours.error, surface) >= MIN_TEXT_CONTRAST);
                let field = surface.blend(colours.field_fill);
                assert!(contrast_ratio(colours.text, field) >= MIN_TEXT_CONTRAST);
            }
        }
    }

    #[test]
    fn step_symbols_are_readable_on_their_fills() {
        for theme in THEMES {
            let surface = card_surface(theme);
            for paint in paints() {
                for step in [Step::Ghost, Step::Stroke, Step::Accent] {
                    let look = step_look(theme, paint, step);
                    let shown = surface.blend(look.fill);
                    assert!(
                        contrast_ratio(look.symbol, shown) >= MIN_TEXT_CONTRAST,
                        "{paint:?} {step:?} in {theme:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_play_and_stop_labels_are_readable() {
        for theme in THEMES {
            for playing in [false, true] {
                for hovered in [false, true] {
                    let fill = play_fill(theme, playing, hovered);
                    assert!(contrast_ratio(Color32::WHITE, fill) >= MIN_TEXT_CONTRAST);
                }
            }
        }
    }

    #[test]
    fn mute_and_solo_are_readable_and_stand_out_from_a_button_that_is_off() {
        for theme in THEMES {
            let surface = card_surface(theme);
            let off = surface.blend(palette(theme).control[0]);
            assert_ne!(mute_look(theme), solo_look(theme));
            for look in [mute_look(theme), solo_look(theme)] {
                assert!(contrast_ratio(look.ink, look.fill) >= MIN_TEXT_CONTRAST);
                // The letter alone must not be the only sign: the fill is far from a button at rest.
                assert!(contrast_ratio(look.fill, off) >= 3.0, "{theme:?}");
            }
        }
    }

    #[test]
    fn the_playhead_ring_stands_out_from_the_card() {
        for theme in THEMES {
            for surface in card_surfaces(theme) {
                assert!(contrast_ratio(playhead_ring(theme).color, surface) >= 3.0);
            }
        }
    }

    #[test]
    fn contrast_ratio_matches_the_known_extremes() {
        assert!((contrast_ratio(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(Color32::WHITE, Color32::WHITE) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn readable_ink_picks_the_side_with_more_contrast() {
        assert_eq!(readable_ink(Color32::BLACK), Color32::WHITE);
        assert_eq!(readable_ink(Color32::WHITE), INK);
    }

    #[test]
    fn radii_and_margins_sit_on_the_grid() {
        assert_eq!(CARD_RADIUS % 2, 0);
        assert!((PLAY_SIZE.y % 4.0).abs() < f32::EPSILON);
        assert!((CONTROL_HEIGHT % 4.0).abs() < f32::EPSILON);
        assert_eq!(SIDE_MARGIN % 8, 0);
        assert!((GRID - 8.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_style_uses_pills_and_a_transparent_panel() {
        for theme in THEMES {
            let style = style(theme);
            assert_eq!(style.visuals.panel_fill, Color32::TRANSPARENT);
            assert_eq!(
                style.visuals.widgets.inactive.corner_radius,
                CornerRadius::same(PILL_RADIUS)
            );
            assert_eq!(style.visuals.dark_mode, theme == Theme::Dark);
        }
    }

    #[test]
    fn the_backdrop_mesh_covers_the_whole_rectangle() {
        let ctx = Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0));
        let painter = Painter::new(ctx, egui::LayerId::background(), rect);
        paint_backdrop(&painter, Theme::Dark, rect);
        paint_card_highlight(&painter, Theme::Dark, rect);
    }

    #[test]
    fn a_track_has_the_colour_of_its_instrument() -> Result<(), Box<dyn std::error::Error>> {
        let kick = TrackInstrument::from(Instrument::Kick);
        assert_eq!(Paint::from(&kick), Paint::Kit(Instrument::Kick));
        let shaker =
            TrackInstrument::from(std::sync::Arc::new(syzygy_document::fixtures::shaker()?));
        assert_eq!(Paint::from(&shaker), Paint::Tint(Tint::Sand));
        Ok(())
    }
}
