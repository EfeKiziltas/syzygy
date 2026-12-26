//! Writing MIDI, WAV and overview files, on a thread of their own.

use std::fmt::Display;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use eframe::egui;
use syzygy_engine::Beats;
use syzygy_export::ExportError;

use super::DrumApp;
use super::closing::Window;
use crate::host::FileRequest;
use crate::menu::Export;
use crate::ui::Exports;
use syzygy::notice::{Notice, Topic};
use syzygy_document::exports::{MidiFile, OverviewFile, Refusal, WavFile};
use syzygy_document::files::{display_name, write_atomically_with};
use syzygy_document::model::{mixed_number, unit};
use syzygy_document::sound_library::Lost;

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

    /// A menu command can arrive even while the buttons are disabled.
    pub(super) fn request_export(&mut self, format: Export, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let request = FileRequest::Export(format);
        match format {
            Export::Midi => self.export_midi(request, ctx),
            Export::Wav => self.export_wav(request, ctx),
            Export::Overview => self.export_overview(request, ctx),
        }
    }

    /// Asks where to export a MIDI file and starts writing it.
    fn export_midi(&mut self, request: FileRequest, ctx: &egui::Context) {
        let Some(path) = self.pick(ctx, request) else {
            return;
        };
        match MidiFile::of(&self.model) {
            Ok(file) => {
                let length = beats(file.span());
                self.start_export(ctx, path, Some(length), move |out| file.write(out));
            }
            Err(refusal) => self.refuse_export(display_name(&path), &refusal),
        }
    }

    /// Asks where to export a WAV file and starts writing it.
    ///
    /// A sound file replaced since it was read is read again, for the export and
    /// for playback, so that both sound the same. One that is gone stops the
    /// export, while playback goes on with the sound it has.
    fn export_wav(&mut self, request: FileRequest, ctx: &egui::Context) {
        let Some(path) = self.pick(ctx, request) else {
            return;
        };
        // Only the files that a track still uses.
        self.library.retain_used(&self.model.rows);
        // Only a file that sounds different now, or one that could not be
        // loaded and may be back, is news for playback: the same sound keeps
        // its buffer, and what is ringing rings on.
        if self.library.reread_changed(Lost::Keep) {
            self.audio.forget_arrangement();
        }
        match WavFile::of(&self.model, &mut self.library) {
            Ok(file) => {
                let tail = file.ring_out().as_secs_f64();
                let length = format!("{}, plus {tail:.1} s to ring out,", beats(file.span()));
                self.start_export(ctx, path, Some(length), move |out| file.write(out));
            }
            Err(refusal) => self.refuse_export(display_name(&path), &refusal),
        }
    }

    /// Says why `what` was not exported.
    fn refuse_export(&mut self, what: impl Display, refusal: &Refusal) {
        let text = format!("Could not export {what}: {refusal}");
        self.tell_about_export(Notice::error(text));
    }

    /// Asks where to export the overview as an SVG file and starts writing it.
    ///
    /// The name of the pattern is its title. When the overview is not shown,
    /// nothing is asked and a notice says why.
    fn export_overview(&mut self, request: FileRequest, ctx: &egui::Context) {
        let file = match OverviewFile::of(&self.model, self.file_stem()) {
            Ok(file) => file,
            Err(refusal) => return self.refuse_export("the overview", &refusal),
        };
        let Some(path) = self.pick(ctx, request) else {
            return;
        };
        // The page is laid out on the export's thread too, like the other files are rendered.
        self.start_export(ctx, path, None, move |out| file.write(out));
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
