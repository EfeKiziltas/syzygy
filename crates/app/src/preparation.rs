//! One batch of synthesis per window. Playback and Sound Lab both finish
//! the arrangement from the current edit, even if the worker saw an older one.

use crate::background::{self, Reply};
use eframe::egui;
use syzygy_document::arrangement::Tracks;
use syzygy_document::sound_library::{Prepared, SoundLibrary, Synthesis};

/// The model itself is the next request. Intermediate edits never queue up.
#[derive(Default)]
pub struct Preparation {
    running: Option<Reply<Prepared>>,
}

/// Run a batch and wake the window once, including on failure.
#[must_use]
pub fn start(ctx: &egui::Context, work: Synthesis) -> Reply<Prepared> {
    let (job, reply) = background::for_window(ctx, move || work.run());
    background::spawn(job);
    reply
}

impl Preparation {
    /// Can the window assemble these tracks now? A disconnected worker
    /// leaves the ordinary synchronous builder to handle the current edit
    /// once, rather than holding Play or repeatedly trying to start a thread.
    pub fn ready(
        &mut self,
        library: &mut SoundLibrary,
        tracks: &Tracks,
        rate: u32,
        launch: impl FnOnce(Synthesis) -> Reply<Prepared>,
    ) -> bool {
        if let Some(result) = background::collect(&mut self.running) {
            let Ok(batch) = result else { return true };
            library.accept(batch, tracks, rate);
        }
        if self.running.is_some() {
            // Undo can return to a cached sound while an obsolete edit runs.
            return library.cached(tracks, rate);
        }
        let Some(work) = library.synthesis(tracks, rate) else {
            return true;
        };
        self.running = Some(launch(work));
        // A fast worker or a test host can finish in this frame.
        let Some(result) = background::collect(&mut self.running) else {
            return false;
        };
        if let Ok(batch) = result {
            library.accept(batch, tracks, rate);
        }
        true
    }

    /// The window no longer needs a replacement. Keep the one-worker bound
    /// until any outstanding job has actually finished.
    /// Returns true once so the caller can release any temporary files.
    pub fn discard_finished(&mut self) -> bool {
        background::collect(&mut self.running).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use syzygy_document::arrangement::{Snapshot, arrange};
    use syzygy_document::fixtures::four_tracks;
    use syzygy_document::model::SoundChoice;

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn one_worker_finishes_the_current_edit_after_many_replacements() -> TestResult {
        let mut model = four_tracks();
        let initial = Snapshot::of(&model);
        let mut library = SoundLibrary::new();
        let mut prep = Preparation::default();
        let mut jobs = Vec::new();
        let ctx = egui::Context::default();
        let mut request = |wanted: &Snapshot, jobs: &mut Vec<background::Job>| {
            prep.ready(&mut library, wanted.playback().tracks, 8000, |work| {
                let (job, reply) = background::for_window(&ctx, move || work.run());
                jobs.push(job);
                reply
            })
        };
        assert!(!request(&initial, &mut jobs));
        for n in [1, 0, 1, 0, 1] {
            model.set_sound(0, SoundChoice::builtin(n));
            assert!(!request(&Snapshot::of(&model), &mut jobs));
        }
        let last = Snapshot::of(&model);
        assert_eq!(jobs.len(), 1);
        jobs.pop().ok_or("no first batch")?();
        assert!(!request(&last, &mut jobs));
        jobs.pop().ok_or("no final batch")?();
        assert!(request(&last, &mut jobs));
        assert!(request(&last, &mut jobs));
        assert_eq!(jobs.len(), 0);
        assert!(library.cached(last.playback().tracks, 8000));
        let (mix, _) = arrange(&last, &mut library, 8000);
        assert_eq!(
            mix.sound(0),
            Some(
                &syzygy_document::fixtures::row(&model, 0)?
                    .stand_in()
                    .sounds(8000)
            )
        );
        Ok(())
    }

    #[test]
    fn a_lost_worker_leaves_the_synchronous_path_available() -> TestResult {
        let model = four_tracks();
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        let mut library = SoundLibrary::new();
        let mut prep = Preparation::default();
        let ctx = egui::Context::default();
        let lost = |work: Synthesis| background::for_window(&ctx, move || work.run()).1;
        assert!(prep.ready(&mut library, tracks, 8000, lost));
        let mut waiting = None;
        assert!(!prep.ready(&mut library, tracks, 8000, |work| {
            let (job, reply) = background::for_window(&ctx, move || work.run());
            waiting = Some(job);
            reply
        }));
        drop(waiting);
        let mut launched = false;
        assert!(prep.ready(&mut library, tracks, 8000, |work| {
            launched = true;
            lost(work)
        }));
        assert!(!launched);
        let (mix, _) = arrange(&wanted, &mut library, 8000);
        assert_eq!(
            mix.sound(0),
            Some(
                &syzygy_document::fixtures::row(&model, 0)?
                    .stand_in()
                    .sounds(8000)
            )
        );
        Ok(())
    }

    #[test]
    fn a_background_batch_wakes_the_window_after_publishing_its_result() -> TestResult {
        let model = four_tracks();
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        let mut library = SoundLibrary::new();
        let work = library.synthesis(tracks, 8000).ok_or("no work")?;
        let ctx = egui::Context::default();
        let (sender, receiver) = std::sync::mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = sender.send(());
        });
        let mut reply = Some(start(&ctx, work));
        receiver.recv_timeout(std::time::Duration::from_secs(10))?;
        let result = background::collect(&mut reply).ok_or("no reply")??;
        library.accept(result, tracks, 8000);
        assert!(library.cached(tracks, 8000));
        Ok(())
    }
}
