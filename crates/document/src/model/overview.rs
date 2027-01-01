//! What the overview of a pattern shows, and the page it is laid out on.

use std::borrow::Cow;

use syzygy_engine::{
    Articulation, Assignment, Conflict, ConflictKind, Hat, Limb, Overview, OverviewError, Pattern,
};
use syzygy_export::{LayoutOptions, Sheet, layout, look};

use super::{Model, Position, mixed_number, unit};
use crate::instrument::TrackInstrument;

/// What the Overview panel shows for a pattern, and if it shows nothing, why.
///
/// The overview needs every track to follow one beat, so it is only drawn
/// when no track has its own tempo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverviewState {
    /// The pattern, unrolled over one cycle.
    Shown(Overview),
    /// A track has its own tempo, so the tracks do not share one beat.
    OwnTempo,
    /// The cycle holds too many steps, or lasts too many beats, to draw in full.
    TooLong,
    /// There are no tracks.
    Empty,
}

impl OverviewState {
    /// What to show for `model`.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        Self::new(&model.pattern(), model.has_own_tempo(), &limbs(model))
    }

    fn new(pattern: &Pattern, has_own_tempo: bool, limbs: &[Option<Limb>]) -> Self {
        if has_own_tempo {
            return Self::OwnTempo;
        }
        match Overview::with_limbs(pattern, limbs) {
            Ok(overview) => Self::Shown(overview),
            Err(OverviewError::Empty) => Self::Empty,
            Err(OverviewError::TooLong) => Self::TooLong,
        }
    }

    /// The overview, if it is shown.
    #[must_use]
    pub const fn overview(&self) -> Option<&Overview> {
        match self {
            Self::Shown(overview) => Some(overview),
            Self::OwnTempo | Self::TooLong | Self::Empty => None,
        }
    }

    /// Why the overview is not shown, or `None` while it is.
    #[must_use]
    pub const fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Shown(_) => None,
            Self::OwnTempo => {
                Some("a track has its own tempo, so the tracks do not share one beat")
            }
            Self::TooLong => {
                Some("the pattern takes too many steps or beats to realign to draw in full")
            }
            Self::Empty => Some("there are no tracks"),
        }
    }

    /// One shared description for the transport and overview.
    fn limb_notice(&self) -> Option<String> {
        match self {
            Self::Shown(score) => match score.conflicts().len() {
                0 => None,
                1 => Some("1 limb conflict".to_owned()),
                n => Some(format!("{n} limb conflicts")),
            },
            Self::OwnTempo | Self::TooLong => Some("Limbs not checked".to_owned()),
            Self::Empty => None,
        }
    }

    /// One sentence for the panel: what the overview holds, or why it is not
    /// shown. It is also what a screen reader reads, since the picture is not.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Shown(overview) => {
                let tracks = overview.lanes().len();
                let meetings = overview.limb_meetings();
                let meet = match meetings {
                    0 => "limbs never meet".to_owned(),
                    1 => "limbs meet once".to_owned(),
                    many => format!("limbs meet {many} times"),
                };
                let conflicts = self
                    .limb_notice()
                    .map_or_else(String::new, |text| format!(" · {text}"));
                format!(
                    "Overview: {} {}, {tracks} {}, {meet}{conflicts}",
                    mixed_number(overview.cycle()),
                    unit(overview.cycle(), "beat"),
                    if tracks == 1 { "track" } else { "tracks" },
                )
            }
            Self::Empty => "Overview: add a track to see it".to_owned(),
            Self::OwnTempo | Self::TooLong => {
                format!(
                    "Overview hidden: {}. {}.",
                    self.reason().unwrap_or_default(),
                    self.limb_notice().unwrap_or_default()
                )
            }
        }
    }
}

/// The first beat of the score is beat one. The engine counts from zero.
#[must_use]
pub fn conflict_text(conflict: &Conflict) -> String {
    let tracks: Vec<_> = conflict
        .lanes
        .iter()
        .map(|n| n.saturating_add(1).to_string())
        .collect();
    let reason = match conflict.kind {
        ConflictKind::DoubleBooked(limb) => format!("need the same {}", limb.name().to_lowercase()),
        ConflictKind::TooManyHands => "need more than two hands".to_owned(),
    };
    let beat = super::wording::beat_number(conflict.time);
    format!("Beat {beat} · Tracks {} {reason}", tracks.join(", "))
}

fn limbs(model: &Model) -> Vec<Option<Limb>> {
    model.rows.iter().map(|row| row.limb).collect()
}

/// The least room for the track names at the left of every line of the overview.
const OVERVIEW_LABEL_WIDTH: f32 = 76.0;

/// Estimate the space in ems because SVG viewers choose their own font.
/// Capitals and wide glyphs need more than the average lower-case letter.
fn label_width(label: &str) -> f32 {
    let ems: f32 = label
        .chars()
        .map(|c| match c {
            ' ' | '·' | 'l' | 'i' | 'I' | '-' => 0.38,
            'm' | 'w' | 'W' | 'M' => 1.0,
            'A'..='Z' => 0.82,
            'a'..='z' | '0'..='9' => 0.65,
            // Some capitals outside ASCII (e.g. Ж) exceed one em.
            _ => 1.1,
        })
        .sum();
    5.0 + ems * look::LANE_LABEL_SIZE
}

/// The overview laid out on a page `width` units wide, with `header_height`
/// units free above it for a title. Each lane is named by its track number and
/// instrument.
#[must_use]
pub fn overview_sheet(overview: &Overview, width: f32, header_height: f32) -> Sheet {
    let labels = overview
        .lanes()
        .iter()
        .enumerate()
        .map(|(index, lane)| {
            let name = lane.part.label();
            let number = index + 1;
            match lane.assignment {
                Assignment::EitherHand => format!("{number} {name}"),
                Assignment::Fixed(limb) => format!("{number} {name} · {}", limb.code()),
            }
        })
        .collect::<Vec<_>>();
    let label_width = labels
        .iter()
        .map(|label| label_width(label))
        .fold(OVERVIEW_LABEL_WIDTH, f32::max);
    layout(
        overview,
        &LayoutOptions {
            width,
            label_width,
            header_height,
            labels,
        },
    )
}

/// What happened, which strokes collided and what the player can change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictAdvice {
    /// Beat, track numbers and the limb constraint they break.
    pub reason: String,
    /// One-based step numbers in each repeating cell, including the stroke.
    pub steps: String,
    /// A checked menu choice, or a request to move a hit.
    pub suggestion: String,
}

// Changing from a stick stroke to a pedal releases a pinned hand. Use the
// automatic foot and the actual menu label, including on made instruments.
fn pedals(instrument: &TrackInstrument) -> impl Iterator<Item = (Articulation, Cow<'_, str>)> {
    // Try each technique once. The chick and splash use the same foot.
    Articulation::ALL
        .into_iter()
        .filter(|stroke| !stroke.info().limb.is_hand())
        .filter_map(move |stroke| {
            let variant = instrument
                .sounds()
                .iter()
                .position(|sound| sound.articulation == Some(stroke))?;
            Some((stroke, instrument.sound_label(variant)))
        })
}

fn same_pedals(a: &TrackInstrument, b: &TrackInstrument) -> bool {
    std::ptr::eq(a.sounds(), b.sounds()) || pedals(a).eq(pedals(b))
}

// Both feet operate one pair of hats. A chick and a splash cannot close
// and release it together, even at a different meeting from the conflict.
fn pedal_fits(overview: &Overview, lane: usize, hat: Option<Hat>) -> bool {
    let Some(hat) = hat else {
        return true;
    };
    overview
        .meetings()
        .iter()
        .filter(|meeting| meeting.lanes.contains(&lane))
        .flat_map(|meeting| &meeting.lanes)
        .filter(|&&other| other != lane)
        .filter_map(|&other| overview.lanes().get(other)?.part.articulation())
        .map(Articulation::info)
        .filter(|stroke| !stroke.limb.is_hand())
        .filter_map(|stroke| stroke.hat)
        .all(|other| other == hat)
}

fn suggestion(
    overview: &Overview,
    index: usize,
    conflict: &Conflict,
    instruments: &[TrackInstrument],
) -> String {
    // Keep the sound if the limb menu offers a solution. A pad with no
    // set technique can move between hands and feet.
    let lanes = conflict
        .lanes
        .iter()
        .filter_map(|&i| overview.lanes().get(i).map(|lane| (i, lane)));
    for (lane, played) in lanes {
        let stroke = played.part.articulation();
        let track = lane + 1;
        if matches!(conflict.kind, ConflictKind::DoubleBooked(_))
            && Assignment::automatic(stroke) == Assignment::EitherHand
            && overview.resolves(index, lane, Assignment::EitherHand)
        {
            return format!("Choose Either hand on track {track}.");
        }
        for foot in Limb::ALL.into_iter().filter(|limb| !limb.is_hand()) {
            let choice = Assignment::Fixed(foot);
            if played.assignment != choice
                && super::row::can_use(stroke, foot)
                && overview.resolves(index, lane, choice)
                && pedal_fits(overview, lane, played.part.hat())
            {
                return format!("Choose {} on track {track}.", foot.name());
            }
        }
    }

    // A pedal sound can also release a pinned hand, even when both
    // hands are already busy. A change of pedal keeps a pinned foot.
    if !matches!(conflict.kind, ConflictKind::DoubleBooked(limb) if !limb.is_hand()) {
        for &lane in &conflict.lanes {
            if let Some(instrument) = instruments.get(lane)
                && let Some((_, name)) = pedals(instrument).find(|&(stroke, _)| {
                    let foot = Assignment::automatic(Some(stroke));
                    overview.resolves(index, lane, foot)
                        && pedal_fits(overview, lane, stroke.info().hat)
                })
            {
                return format!("Choose the sound {name} on track {}.", lane + 1);
            }
        }
    }
    "Move a hit to another step.".to_owned()
}

/// The overview for the window, built when the pattern changes and not on every frame.
///
/// It remembers the pattern it was built for, and the sheet it laid out for the
/// last width, so neither is worked out again until something they depend on changes.
#[derive(Debug, Clone)]
pub struct OverviewCache {
    pattern: Pattern,
    limbs: Vec<Option<Limb>>,
    instruments: Vec<TrackInstrument>,
    state: OverviewState,
    summary: String,
    notice: Option<String>,
    /// Only the conflict in view needs a description and step numbers.
    conflict: Option<(usize, ConflictAdvice)>,
    /// The width the sheet was laid out for, and the sheet.
    sheet: Option<(f32, Sheet)>,
}

impl OverviewCache {
    /// Builds the initial window overview for `model`.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        Self::new(model.pattern(), model)
    }

    fn new(pattern: Pattern, model: &Model) -> Self {
        let limbs = limbs(model);
        let state = OverviewState::new(&pattern, model.has_own_tempo(), &limbs);
        Self {
            pattern,
            limbs,
            instruments: model
                .rows
                .iter()
                .map(|row| row.instrument.clone())
                .collect(),
            summary: state.summary(),
            notice: state.limb_notice(),
            conflict: None,
            state,
            sheet: None,
        }
    }

    /// The assignments and available pedal strokes both affect the advice.
    #[must_use]
    pub fn same_limbs(&self, model: &Model) -> bool {
        self.same_assignments(model)
            && self
                .instruments
                .iter()
                .zip(&model.rows)
                .all(|(old, row)| same_pedals(old, &row.instrument))
    }

    fn same_assignments(&self, model: &Model) -> bool {
        self.limbs
            .iter()
            .copied()
            .eq(model.rows.iter().map(|row| row.limb))
    }

    /// Returns whether the score or advice changed. A new MIDI note
    /// updates the lane metadata without rebuilding the score or sheet.
    pub fn refresh(&mut self, pattern: &Pattern, model: &Model) -> bool {
        let own_tempo = matches!(self.state, OverviewState::OwnTempo);
        let edited = self.pattern != *pattern;
        if (edited && !self.pattern.same_score(pattern))
            || own_tempo != model.has_own_tempo()
            || !self.same_assignments(model)
        {
            *self = Self::new(pattern.clone(), model);
            return true;
        }
        if edited {
            for (lane, (old, new)) in self
                .pattern
                .tracks
                .iter_mut()
                .zip(&pattern.tracks)
                .enumerate()
            {
                let key = new.part.key();
                old.part.set_key(key);
                if let OverviewState::Shown(score) = &mut self.state {
                    score.set_key(lane, key);
                }
            }
        }
        // An unselected sound can be renamed or changed to a pedal without
        // changing the score. Only the advice needs to be renewed then.
        let mut changed = false;
        for (old, row) in self.instruments.iter_mut().zip(&model.rows) {
            if !std::ptr::eq(old.sounds(), row.instrument.sounds()) {
                changed |= !same_pedals(old, &row.instrument);
                old.clone_from(&row.instrument);
            }
        }
        if changed {
            self.conflict = None;
        }
        changed
    }

    /// One line can follow every row only while the clocks being heard
    /// agree with the sheet. The editor may already be a frame ahead.
    #[must_use]
    pub fn playhead(&self, at: &Position) -> Option<f64> {
        if at.shifted {
            return None;
        }
        let mut beat = at.beats;
        for (index, (track, timing)) in self.pattern.tracks.iter().zip(&at.timing).enumerate() {
            let Some(clock) = timing else {
                // Rows waiting for their first clock use straight steps.
                if track.step.period() > 1 {
                    return None;
                }
                continue;
            };
            if clock.cell_len != track.cell.len()
                || clock.step != track.step.resolved()
                || at.master.is_some_and(|tempo| clock.tempo != tempo)
            {
                return None;
            }
            // The audible sample may already carry the next stroke even
            // when the master beat is just short of it, or vice versa.
            // A whole-cycle offset must never move the other rows.
            let local = at.of_track(index);
            let distance = (local - at.beats).abs();
            if distance > 0.0
                && distance < clock.step.nominal_beats_f64()
                && clock.step.position_at(local)?.index != clock.step.position_at(beat)?.index
            {
                beat = local;
            }
        }
        Some(beat)
    }

    /// What the panel shows.
    #[must_use]
    pub const fn state(&self) -> &OverviewState {
        &self.state
    }

    /// The heading of the overview, including its availability.
    #[must_use]
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// The short limb warning, if the score has one.
    #[must_use]
    pub fn limb_notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// Take all the advice from one score, even in a frame that changes the tracks.
    pub fn conflict_at(&mut self, index: usize) -> Option<&ConflictAdvice> {
        if self.conflict.as_ref().is_none_or(|(i, _)| *i != index) {
            let overview = self.state.overview()?;
            let conflict = overview.conflicts().get(index)?;
            let steps: Vec<_> = conflict
                .lanes
                .iter()
                .filter_map(|&i| {
                    let lane = overview.lanes().get(i)?;
                    let track = self.pattern.tracks.get(i)?;
                    // Each lane can have looped a different number of times.
                    let at = lane
                        .steps
                        .partition_point(|step| step.start < conflict.time);
                    let place = at % track.cell.len() + 1;
                    Some(format!(
                        "Track {} step {place} ({})",
                        i + 1,
                        lane.part.label()
                    ))
                })
                .collect();
            self.conflict = Some((
                index,
                ConflictAdvice {
                    reason: conflict_text(conflict),
                    steps: steps.join("   /   "),
                    suggestion: suggestion(overview, index, conflict, &self.instruments),
                },
            ));
        }
        self.conflict.as_ref().map(|(_, advice)| advice)
    }

    /// The sheet for a panel `width` units wide, if the overview is shown.
    ///
    /// Laid out again only when `width` is a unit or more away from the width
    /// of the sheet kept.
    pub fn sheet(&mut self, width: f32) -> Option<&Sheet> {
        let overview = self.state.overview()?;
        let stale = self
            .sheet
            .as_ref()
            .is_none_or(|(kept, _)| (kept - width).abs() >= 1.0);
        if stale {
            self.sheet = Some((width, overview_sheet(overview, width, 0.0)));
        }
        self.sheet.as_ref().map(|(_, sheet)| sheet)
    }
}
