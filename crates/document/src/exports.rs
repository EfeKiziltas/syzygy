//! The files that a pattern is exported to: what goes into each, and why there may be none.
//!
//! Each is made ready first, which takes all that is needed of the model, and is
//! written afterwards. Writing is the slow part, and can be done on another thread.
//! It is done in many small pieces, so it wants a buffered writer. The one of
//! [`write_atomically_with`](crate::files::write_atomically_with) also leaves the
//! file that was there as it is when something goes wrong.

use std::io::{Seek, Write};
use std::time::Duration;

use syzygy_audio::{Arrangement, StripSettings};
use syzygy_engine::{Beats, Overview, Pattern, Tempo};
use syzygy_export::{
    Colour, ExportError, HEADER_HEIGHT, SheetStyle, export_span, ring_out, write_midi,
    write_overview_svg, write_wav_with_progress,
};
use thiserror::Error;

use crate::arrangement::{Playback, Problem, Snapshot, for_wav};
use crate::colours::{MEETING, Paint, TEXT};
use crate::model::{Model, OverviewState, mixed_number, overview_sheet, unit};
use crate::sound_library::{Prepared, SoundLibrary};

/// The sample rate of exported WAV files, in frames per second.
pub const EXPORT_SAMPLE_RATE: u32 = 48_000;
/// The width of the page of an exported overview, in SVG units.
pub const OVERVIEW_FILE_WIDTH: f32 = 1000.0;

/// Why there is no file of a pattern, as part of a sentence.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Refusal {
    /// There are no tracks.
    #[error("{}", ExportError::EmptyPattern)]
    NoTracks,
    /// There are tracks, but the file would be silent.
    #[error("every track is muted or not soloed")]
    NothingHeard,
    /// A track would not sound as it should.
    #[error("{}", .0.text)]
    Sound(Problem),
    /// The pattern has no overview that could be drawn.
    #[error("{0}")]
    NoOverview(&'static str),
}

/// Refuses a pattern of which nothing is heard.
fn needs_a_heard_track(model: &Model) -> Result<(), Refusal> {
    if model.rows.is_empty() {
        Err(Refusal::NoTracks)
    } else if model.audibility().any(|heard| heard) {
        Ok(())
    } else {
        Err(Refusal::NothingHeard)
    }
}

/// The notes of a pattern, for a MIDI file.
///
/// The whole pattern sets how long the file is, so that it is as long as the WAV
/// file; only the tracks that are heard have notes.
#[derive(Debug, Clone)]
pub struct MidiFile {
    pattern: Pattern,
    tempo: Tempo,
    span: Beats,
}

impl MidiFile {
    /// The MIDI file of `model`.
    ///
    /// # Errors
    ///
    /// [`Refusal::NoTracks`] or [`Refusal::NothingHeard`] when there would be no notes.
    pub fn of(model: &Model) -> Result<Self, Refusal> {
        needs_a_heard_track(model)?;
        Ok(Self {
            pattern: model.audible_pattern(),
            tempo: model.bpm,
            span: export_span(&model.pattern()),
        })
    }

    /// How much of the pattern the file holds.
    #[must_use]
    pub const fn span(&self) -> Beats {
        self.span
    }

    /// Writes the file.
    ///
    /// # Errors
    ///
    /// Those of [`write_midi`].
    pub fn write(&self, out: impl Write) -> Result<(), ExportError> {
        write_midi(out, &self.pattern, self.tempo, self.span)
    }
}

/// The sound of a pattern, for a WAV file at [`EXPORT_SAMPLE_RATE`].
#[derive(Debug, Clone)]
pub struct WavFile {
    arrangement: Arrangement,
    tempo: Tempo,
    span: Beats,
    master: StripSettings,
}

impl WavFile {
    /// The WAV file of `model`, with sounds from `library`.
    ///
    /// The sounds are the ones the tracks play, made at the export's own sample rate.
    /// A sound that cannot be loaded stops the export, so a file is never
    /// written with a sound the user did not choose. Tracks that are not heard
    /// need no sound file.
    ///
    /// A library that is kept for more than one export does not look by itself
    /// whether a file it has read is still the same
    /// ([`SoundLibrary::reread_changed`]), nor let go of the sounds of another
    /// pattern ([`SoundLibrary::retain_used`]).
    ///
    /// # Errors
    ///
    /// [`Refusal::NoTracks`] or [`Refusal::NothingHeard`] when the file would be
    /// silent, and [`Refusal::Sound`] when a track that is heard would not sound as
    /// it should.
    pub fn of(model: &Model, library: &mut SoundLibrary) -> Result<Self, Refusal> {
        Self::with_prepared(model, library, None)
    }

    /// Like [`Self::of`], reusing any finished playback sounds for the same
    /// tracks and sample rate. Even a refused export leaves them for Play.
    ///
    /// # Errors
    ///
    /// The same as [`Self::of`].
    pub fn with_prepared(
        model: &Model,
        library: &mut SoundLibrary,
        prepared: Option<Prepared>,
    ) -> Result<Self, Refusal> {
        let wanted = Snapshot::of(model);
        if let Some(batch) = prepared {
            library.accept(
                batch,
                Some(wanted.playback().tracks),
                EXPORT_SAMPLE_RATE,
                None,
            );
        }
        needs_a_heard_track(model)?;
        let arrangement = for_wav(&wanted, library, EXPORT_SAMPLE_RATE).map_err(Refusal::Sound)?;
        // By its name, so that a new part of it cannot be missing from the file. The
        // sounds of the tracks and their strips are in the arrangement.
        let Playback {
            tracks,
            bpm,
            master,
            strips: _,
        } = wanted.playback();
        Ok(Self {
            arrangement,
            tempo: bpm,
            span: export_span(tracks.layout().pattern()),
            master: master.to_settings(),
        })
    }

    /// How much of the pattern the file holds.
    #[must_use]
    pub const fn span(&self) -> Beats {
        self.span
    }

    /// How long the last sounds ring on after that.
    #[must_use]
    pub fn ring_out(&self) -> Duration {
        ring_out(&self.arrangement, EXPORT_SAMPLE_RATE)
    }

    /// Writes the file.
    ///
    /// # Errors
    ///
    /// Those of [`syzygy_export::write_wav`].
    pub fn write(&self, out: impl Write + Seek) -> Result<(), ExportError> {
        self.write_with_progress(out, |_| {})
    }

    /// Write the file and report whole percentages below 100 as frames are written.
    ///
    /// # Errors
    ///
    /// Those of [`write_wav_with_progress`].
    pub fn write_with_progress(
        &self,
        out: impl Write + Seek,
        progress: impl FnMut(u8),
    ) -> Result<(), ExportError> {
        write_wav_with_progress(
            out,
            &self.arrangement,
            self.tempo,
            self.span,
            EXPORT_SAMPLE_RATE,
            self.master,
            progress,
        )
    }
}

/// The overview of a pattern, for an SVG file: a light page
/// [`OVERVIEW_FILE_WIDTH`] wide.
#[derive(Debug, Clone)]
pub struct OverviewFile {
    overview: Overview,
    style: SheetStyle,
}

impl OverviewFile {
    /// The overview file of `model`, with a `title` and under it the tempo and the
    /// length of the cycle. A track that is not heard is drawn fainter.
    ///
    /// # Errors
    ///
    /// [`Refusal::NoOverview`] when the overview cannot be drawn.
    pub fn of(model: &Model, title: String) -> Result<Self, Refusal> {
        let state = OverviewState::of(model);
        let OverviewState::Shown(overview) = state else {
            return Err(Refusal::NoOverview(state.reason().unwrap_or_default()));
        };
        let mut subtitle = format!(
            "{} bpm, realigns every {} {}",
            model.bpm.bpm(),
            mixed_number(overview.cycle()),
            unit(overview.cycle(), "beat"),
        );
        if !overview.conflicts().is_empty() {
            subtitle.push_str(" · Diamonds mark limb conflicts");
        }
        let rows = &model.rows;
        let style = SheetStyle {
            lanes: rows
                .iter()
                .map(|row| Paint::from(&row.instrument).shades().light)
                .collect(),
            background: Colour::rgb(255, 255, 255),
            text: TEXT.light,
            highlight: MEETING.light,
            audible: model.audibility().collect(),
            title,
            subtitle,
        };
        Ok(Self { overview, style })
    }

    /// Writes the file.
    ///
    /// # Errors
    ///
    /// Those of [`write_overview_svg`].
    pub fn write(&self, out: impl Write) -> Result<(), ExportError> {
        self.write_page(out, OVERVIEW_FILE_WIDTH)
    }

    /// Writes the overview on a page `width` units wide.
    fn write_page(&self, mut out: impl Write, width: f32) -> Result<(), ExportError> {
        let sheet = overview_sheet(&self.overview, width, HEADER_HEIGHT);
        write_overview_svg(&mut out, &sheet, &self.style)
    }
}

#[cfg(test)]
mod tests;
