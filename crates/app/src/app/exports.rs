//! Writing MIDI, WAV and overview files, on a thread of their own.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;
use syzygy_engine::Beats;
use syzygy_export::{
    ExportError, HEADER_HEIGHT, export_span, ring_out, write_midi, write_overview_svg, write_wav,
};

use super::DrumApp;
use super::closing::Window;
use crate::host::FileRequest;
use crate::ui::Exports;
use syzygy::notice::{Notice, Topic};
use syzygy::theme::{self, Paint};
use syzygy_document::arrangement::Which;
use syzygy_document::files::{display_name, write_atomically_with};
use syzygy_document::model::{OverviewState, mixed_number, overview_sheet, unit};
use syzygy_document::sound_library::Lost;

/// The sample rate of exported WAV files, in frames per second.
pub(super) const EXPORT_SAMPLE_RATE: u32 = 48_000;
/// The width of the page of an exported overview, in SVG units.
pub(super) const OVERVIEW_FILE_WIDTH: f32 = 1000.0;

/// The outcome of an export that ran on another thread: what to tell the user, or the problem.
pub(super) type ExportResult = Result<String, String>;

/// Wakes the window when it is dropped, which an export does when it ends,
/// whether it finished or the thread stopped on the way.
struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

impl DrumApp {
    /// Which export buttons can be pressed: none while a file is being written.
    pub(super) fn exports(&self) -> Exports {
        if self.export.is_some() {
            Exports::Busy
        } else {
            Exports::Ready {
                overview_shown: self.overview.state().overview().is_some(),
            }
        }
    }

    /// Asks where to export a MIDI file and starts writing it.
    pub(super) fn export_midi(&mut self, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let Some(path) = self.pick(ctx, FileRequest::ExportMidi) else {
            return;
        };
        // The whole pattern sets how long the file is, so the MIDI file is as
        // long as the WAV file; only the tracks that are heard have notes.
        let span = export_span(&self.model.pattern());
        let (pattern, tempo) = (self.model.audible_pattern(), self.model.bpm);
        if self.refuse_silent_export(&path) {
            return;
        }
        self.start_export(ctx, path, Some(beats(span)), move |out| {
            write_midi(out, &pattern, tempo, span)
        });
    }

    /// Asks where to export a WAV file and starts writing it.
    ///
    /// The sounds are the ones the tracks play, made at the export's own sample rate.
    /// A sound that cannot be loaded stops the export, so a file is never
    /// written with a sound the user did not choose. Tracks that are not heard
    /// need no sound file. A file replaced since it was read is read again, for
    /// the export and for playback, so that both sound the same. One that is gone
    /// stops the export, while playback goes on with the sound it has.
    pub(super) fn export_wav(&mut self, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let Some(path) = self.pick(ctx, FileRequest::ExportWav) else {
            return;
        };
        if self.refuse_silent_export(&path) {
            return;
        }
        let (master, tempo) = (self.model.master.to_settings(), self.model.bpm);
        // Only a file that sounds different now, or one that could not be
        // loaded and may be back, is news for playback: the same sound keeps
        // its buffer, and what is ringing rings on.
        if self.library.reread_changed(Lost::Keep) {
            self.audio.forget_arrangement();
        }
        let (arrangement, problems) =
            self.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::HeardTracks);
        if let Some(problem) = problems.first() {
            let text = format!("Could not export {}: {}", display_name(&path), problem.text);
            self.tell_about_export(Notice::error(text));
            return;
        }
        let span = export_span(&self.model.pattern());
        let tail = ring_out(&arrangement, EXPORT_SAMPLE_RATE).as_secs_f64();
        let length = format!("{}, plus {tail:.1} s to ring out,", beats(span));
        self.start_export(ctx, path, Some(length), move |out| {
            write_wav(out, &arrangement, tempo, span, EXPORT_SAMPLE_RATE, master)
        });
    }

    /// Refuses to write `path` when there are tracks but none is heard, and
    /// says so. Returns whether it did.
    fn refuse_silent_export(&mut self, path: &Path) -> bool {
        let tracks = self.model.rows.len();
        let silent = tracks > 0 && !(0..tracks).any(|index| self.model.is_audible(index));
        if silent {
            let text = format!(
                "Could not export {}: every track is muted or not soloed",
                display_name(path)
            );
            self.tell_about_export(Notice::error(text));
        }
        silent
    }

    /// Asks where to export the overview as an SVG file and starts writing it.
    ///
    /// The file has a page of a fixed width, the file's name as its title, and
    /// the tempo and the length of the cycle under it. When the overview is
    /// not shown, nothing is asked and a notice says why.
    pub(super) fn export_overview(&mut self, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let state = OverviewState::of(&self.model);
        let OverviewState::Shown(overview) = state else {
            let text = format!(
                "Could not export the overview: {}",
                state.reason().unwrap_or_default()
            );
            self.tell_about_export(Notice::error(text));
            return;
        };
        let Some(path) = self.pick(ctx, FileRequest::ExportOverview) else {
            return;
        };
        let lanes: Vec<Paint> = self
            .model
            .rows
            .iter()
            .map(|row| Paint::from(&row.instrument))
            .collect();
        let subtitle = format!(
            "{} bpm, realigns every {} {}",
            self.model.bpm.bpm(),
            mixed_number(overview.cycle()),
            unit(overview.cycle(), "beat"),
        );
        let audible: Vec<bool> = (0..lanes.len())
            .map(|lane| self.model.is_audible(lane))
            .collect();
        let style = theme::overview_file_style(&lanes, &audible, self.file_stem(), subtitle);
        // The page is laid out on the export's thread too, like the other files are rendered.
        self.start_export(ctx, path, None, move |out| {
            let sheet = overview_sheet(&overview, OVERVIEW_FILE_WIDTH, HEADER_HEIGHT);
            write_overview_svg(out, &sheet, &style)
        });
    }

    /// Tells the user about the export, beside what else there is to tell.
    pub(super) fn tell_about_export(&mut self, notice: impl Into<Notice>) {
        let now = self.host.now();
        self.notices.post(Topic::Export, notice.into(), now);
    }

    /// Runs an export on another thread, so the window stays alive while a
    /// long pattern is rendered, and shows that it is running. The result
    /// arrives in [`collect_export`](Self::collect_export).
    fn start_export(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        length: Option<String>,
        render: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError> + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        let wake = Wake(ctx.clone());
        self.host.spawn(Box::new(move || {
            // The window may be gone by now; nobody is left to tell then.
            let _ = sender.send(export_file(&path, length, render));
            drop(wake);
        }));
        self.export = Some(receiver);
        self.tell_about_export(Notice::info("Exporting…").until_replaced());
    }

    /// Shows the result of the export that was running, once it has finished.
    /// An export that failed keeps the window open, so the problem can be
    /// read. A close that waited for it is carried out at the end of the
    /// frame, by [`close_if_waiting`](Self::close_if_waiting).
    pub(super) fn collect_export(&mut self) {
        let Some(outcome) = self.export.as_ref().map(Receiver::try_recv) else {
            return;
        };
        let result = match outcome {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("The export stopped before it was finished".to_owned())
            }
        };
        let failed = result.is_err();
        self.export = None;
        self.tell_about_export(result);
        if failed && matches!(self.window, Window::ClosingAfterExport(_)) {
            // The window stays, so that the problem can be read.
            self.window = Window::Open;
        }
    }
}

/// A length of music in words, such as "15 beats".
fn beats(span: Beats) -> String {
    format!("{} {}", mixed_number(span), unit(span, "beat"))
}

/// Renders an export and writes it to `path`. This is the slow part, which
/// runs on another thread. `render` writes the file a little at a time, so a
/// long export needs no memory for the whole of it. The file is written whole
/// or not at all (see [`write_atomically_with`]), so an app that is ended
/// during an export cannot leave a broken file. The window waits for the export
/// before it closes, so the temporary file is only left behind when the system
/// ends the app. The result is what to tell the user or the problem:
/// "Exported 15 beats to name.mid", or just "Exported name.svg" when the file
/// has no `length`.
pub(super) fn export_file(
    path: &Path,
    length: Option<String>,
    render: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError>,
) -> ExportResult {
    let written = write_atomically_with(path, |out| render(out).map_err(std::io::Error::other))
        .map_err(|error| error.to_string());
    match written {
        Ok(()) => Ok(length.map_or_else(
            || format!("Exported {}", display_name(path)),
            |length| format!("Exported {length} to {}", display_name(path)),
        )),
        Err(error) => Err(format!("Could not export {}: {error}", display_name(path))),
    }
}
