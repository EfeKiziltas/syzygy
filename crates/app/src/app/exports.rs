//! Writing MIDI, WAV and overview files, on a thread of their own.

use std::fmt::Display;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use eframe::egui;
use syzygy_engine::Beats;
use syzygy_export::ExportError;

use super::DrumApp;
use crate::host::FileRequest;
use crate::menu::Export;
use crate::ui::Exports;
use syzygy::notice::{Notice, Topic};
use syzygy_document::exports::{MidiFile, OverviewFile, Refusal, WavFile};
use syzygy_document::files::{display_name, write_atomically_with};
use syzygy_document::model::{mixed_number, unit};

/// The outcome of an export that ran on another thread: what to tell the user, or the problem.
type ExportResult = Result<String, String>;

/// Only a WAV has progress. A slow or hidden window needs just the last
/// percentage. The reply alone tells us whether the file was replaced.
pub(super) struct RunningExport {
    pub(super) reply: syzygy::background::Reply<ExportResult>,
    progress: Option<Arc<AtomicU8>>,
}

impl DrumApp {
    /// Which export buttons can be pressed: none while a file is being written.
    pub(super) fn exports(&self) -> Exports {
        Exports {
            revision: self.export_revision,
            busy: self.export.is_some(),
            overview_shown: self.overview.state().overview().is_some(),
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
                self.start_export(ctx, path, Some(length), None, move |out| file.write(out));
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
        // An export can start while playback is still waiting for a track edit.
        self.library
            .retain_playback(&self.model.rows, self.audio.accepted_tracks());
        // Only a file that sounds different now, or one that could not be
        // loaded and may be back, is news for playback: the same sound keeps
        // its buffer, and what is ringing rings on.
        if self.library.refresh_for_export(&self.model.rows) {
            self.audio.forget_arrangement();
        }
        // Playback may have finished synthesising while the file dialog was open.
        // Leave other rates for playback, and never wait for the worker here.
        let prepared = self.preparation.take_for_export();
        match WavFile::with_prepared(&self.model, &mut self.library, prepared) {
            Ok(file) => {
                let tail = file.ring_out().as_secs_f64();
                let length = format!("{}, plus {tail:.1} s to ring out,", beats(file.span()));
                let progress = Arc::new(AtomicU8::new(0));
                let pending = Arc::clone(&progress);
                let window = ctx.clone();
                self.start_export(ctx, path, Some(length), Some(progress), move |out| {
                    file.write_with_progress(out, |percent| {
                        // One wake covers all updates until the window reads them.
                        if pending.swap(percent, Ordering::Relaxed) == 0 {
                            window.request_repaint_after(Duration::from_millis(100));
                        }
                    })
                });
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
        self.start_export(ctx, path, None, None, move |out| file.write(out));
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
        progress: Option<Arc<AtomicU8>>,
        render: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError> + Send + 'static,
    ) {
        // A link may be redirected between the picker and the worker.
        let folder = self.host.data_folder();
        let (job, receiver) = syzygy::background::for_window(ctx, move || {
            if syzygy_document::storage::reserved(&path, folder.as_deref()) {
                return Err(format!(
                    "Could not export {}",
                    super::documents::reserved_notice(&path)
                ));
            }
            export_file(&path, length, render)
        });
        self.host.spawn(job);
        self.export = Some(RunningExport {
            reply: receiver,
            progress,
        });
        self.export_revision = self.export_revision.wrapping_add(1);
        self.tell_about_export(Notice::progress(self.export_revision, "Exporting…"));
    }

    /// Shows the result of the export that was running, once it has finished.
    /// An export that failed keeps the window open, so the problem can be
    /// read. A close that waited for it is carried out at the end of the
    /// frame, by [`close_if_waiting`](Self::close_if_waiting). Returns whether
    /// an error arrived on this pass.
    pub(super) fn collect_export(&mut self) -> bool {
        let Some(export) = &mut self.export else {
            return false;
        };
        let Some(outcome) = export.reply.try_take() else {
            // Respect a dismissed notice and the message about waiting to quit.
            if let Some(progress) = &export.progress
                && !self.window.quitting()
                && self.notices.about(Topic::Export).is_some()
            {
                let percent = progress.swap(0, Ordering::Relaxed);
                if percent > 0 {
                    self.tell_about_export(Notice::progress(
                        self.export_revision,
                        format!("Exporting WAV… {percent}%"),
                    ));
                }
            }
            return false;
        };
        self.export = None;
        let result =
            outcome.unwrap_or_else(|_| Err("The export stopped before it was finished".to_owned()));
        let failed = result.is_err();
        self.tell_about_export(result);
        failed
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::{answer, harness_for, quiet_with_host, status_text};
    use crate::fake;
    use egui_kittest::kittest::Queryable as _;
    use std::error::Error;

    #[test]
    fn dismissing_wav_progress_survives_the_next_percentage() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("beat.wav");
        std::fs::write(&path, b"old file")?;
        let (app, host) = quiet_with_host();
        let mut h = harness_for(app);
        h.run();
        answer(&host, path.clone());
        h.get_by_label("Export WAV…").click();
        h.run();
        let progress = h
            .state()
            .export
            .as_ref()
            .and_then(|job| job.progress.clone())
            .ok_or("no progress")?;
        progress.store(11, Ordering::Relaxed);
        h.step();
        h.get_by_label("Exporting WAV… 11%");
        h.get_by_label(Topic::Export.dismiss_name())
            .click_accesskit();
        progress.store(41, Ordering::Relaxed);
        progress.store(42, Ordering::Relaxed);
        h.step();
        assert_eq!(progress.load(Ordering::Relaxed), 0);
        assert!(h.state().notices.about(Topic::Export).is_none());
        progress.store(51, Ordering::Relaxed);
        h.step();
        assert!(h.state().notices.about(Topic::Export).is_none());
        assert!(h.state().exports().busy);
        assert_eq!(std::fs::read(&path)?, b"old file");
        let (wake, requests) = std::sync::mpsc::channel();
        h.ctx.set_repaint_observer(move |request| {
            let _ = wake.send(request.delay);
        });
        fake::run_jobs(&host);
        assert!(requests.try_iter().all(|delay| delay.is_zero()));
        assert_eq!(progress.load(Ordering::Relaxed), 99);
        h.step();
        assert!(status_text(h.state())?.starts_with("Exported 15 beats"));
        assert!(!h.state().exports().busy);
        assert!(std::fs::read(path)?.starts_with(b"RIFF"));
        Ok(())
    }

    #[test]
    fn a_failure_after_rendering_keeps_the_old_take_and_cancels_quit() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("take.wav");
        std::fs::write(&path, b"old take")?;
        let (mut app, host) = quiet_with_host();
        let file = WavFile::of(&app.model, &mut app.library)?;
        let progress = Arc::new(AtomicU8::new(0));
        let copy = Arc::clone(&progress);
        let mut h = harness_for(app);
        h.run();
        let ctx = h.ctx.clone();
        h.state_mut().start_export(
            &ctx,
            path.clone(),
            None,
            Some(Arc::clone(&progress)),
            move |out| {
                file.write_with_progress(out, |n| copy.store(n, Ordering::Relaxed))?;
                Err(ExportError::TooLong)
            },
        );
        h.state_mut().window.request_quit();
        h.run();
        progress.store(51, Ordering::Relaxed);
        h.step();
        h.get_by_label("Closing when the export has finished…");
        fake::run_jobs(&host);
        assert_eq!(progress.load(Ordering::Relaxed), 99);
        h.step();
        assert!(status_text(h.state())?.starts_with("Could not export take.wav"));
        assert!(!h.state().window.quitting());
        assert!(!h.state().exports().busy);
        assert_eq!(std::fs::read(&path)?, b"old take");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }
}
