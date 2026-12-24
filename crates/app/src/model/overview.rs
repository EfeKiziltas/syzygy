//! What the overview of a pattern shows, and the page it is laid out on.

use syzygy_engine::{Overview, OverviewError, Pattern};
use syzygy_export::{LayoutOptions, Sheet, layout};

use super::{Model, mixed_number, unit};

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
        Self::new(&model.pattern(), model.has_own_tempo())
    }

    /// What to show for `pattern`, whose tracks have an own tempo or not.
    #[must_use]
    pub fn new(pattern: &Pattern, has_own_tempo: bool) -> Self {
        if has_own_tempo {
            return Self::OwnTempo;
        }
        match Overview::new(pattern) {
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

    /// One sentence for the panel: what the overview holds, or why it is not
    /// shown. It is also what a screen reader reads, since the picture is not.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Shown(overview) => {
                let tracks = overview.lanes().len();
                let meetings = overview.meetings().len();
                let meet = match meetings {
                    0 => "limbs never meet".to_owned(),
                    1 => "limbs meet once".to_owned(),
                    many => format!("limbs meet {many} times"),
                };
                format!(
                    "Overview: {} {}, {tracks} {}, {meet}",
                    mixed_number(overview.cycle()),
                    unit(overview.cycle(), "beat"),
                    if tracks == 1 { "track" } else { "tracks" },
                )
            }
            Self::Empty => "Overview: add a track to see it".to_owned(),
            Self::OwnTempo | Self::TooLong => {
                format!("Overview hidden: {}", self.reason().unwrap_or_default())
            }
        }
    }
}

/// The least room for the track names at the left of every line of the overview.
const OVERVIEW_LABEL_WIDTH: f32 = 76.0;
/// The room for one character of a track name: enough for all but the widest.
const OVERVIEW_CHARACTER_WIDTH: f32 = 6.3;

/// The overview laid out on a page `width` units wide, with `header_height`
/// units free above it for a title. Each lane is named by its track number and
/// instrument.
#[must_use]
pub fn overview_sheet(overview: &Overview, width: f32, header_height: f32) -> Sheet {
    let labels = overview
        .lanes()
        .iter()
        .enumerate()
        .map(|(index, lane)| format!("{} {}", index + 1, lane.part.name()))
        .collect::<Vec<_>>();
    let longest = labels.iter().map(|label| label.chars().count()).max();
    let needed: f32 = (0..longest.unwrap_or(0))
        .map(|_| OVERVIEW_CHARACTER_WIDTH)
        .sum();
    layout(
        overview,
        &LayoutOptions {
            width,
            label_width: OVERVIEW_LABEL_WIDTH.max(needed),
            header_height,
            labels,
        },
    )
}

/// The overview for the window, built when the pattern changes and not on every frame.
///
/// It remembers the pattern it was built for, and the sheet it laid out for the
/// last width, so neither is worked out again until something they depend on changes.
#[derive(Debug, Clone)]
pub struct OverviewCache {
    pattern: Pattern,
    own_tempo: bool,
    state: OverviewState,
    /// The width the sheet was laid out for, and the sheet.
    sheet: Option<(f32, Sheet)>,
}

impl OverviewCache {
    /// Builds the initial window overview for `model`.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        Self::new(&model.pattern(), model.has_own_tempo())
    }

    /// Builds the overview of `pattern`; see [`OverviewState::new`].
    #[must_use]
    pub fn new(pattern: &Pattern, has_own_tempo: bool) -> Self {
        Self {
            pattern: pattern.clone(),
            own_tempo: has_own_tempo,
            state: OverviewState::new(pattern, has_own_tempo),
            sheet: None,
        }
    }

    /// Builds the overview again if `pattern` or `has_own_tempo` is not what
    /// it was built for. Returns whether it did.
    pub fn refresh(&mut self, pattern: &Pattern, has_own_tempo: bool) -> bool {
        let changed = self.pattern != *pattern || self.own_tempo != has_own_tempo;
        if changed {
            *self = Self::new(pattern, has_own_tempo);
        }
        changed
    }

    /// What the panel shows.
    #[must_use]
    pub const fn state(&self) -> &OverviewState {
        &self.state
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
