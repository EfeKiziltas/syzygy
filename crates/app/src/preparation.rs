//! One batch of synthesis per window. Playback and Sound Lab both finish
//! the arrangement from the current edit, even if the worker saw an older one.

use crate::background::{self, Reply};
use eframe::egui;
use syzygy_audio::Design;
use syzygy_document::arrangement::Tracks;
use syzygy_document::exports::EXPORT_SAMPLE_RATE;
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
        comparison: Option<Design>,
        launch: impl FnOnce(Synthesis) -> Reply<Prepared>,
    ) -> bool {
        if let Some(result) = self.take_finished() {
            let Ok(batch) = result else { return true };
            library.accept(batch, Some(tracks), rate, comparison);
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
        let Some(result) = self.take_finished() else {
            return false;
        };
        if let Ok(batch) = result {
            library.accept(batch, Some(tracks), rate, comparison);
        }
        true
    }

    /// WAV export can use a finished batch. A failed job still belongs
    /// to playback, which must fall back once even for tracks muted in the WAV.
    pub fn take_for_export(&mut self) -> Option<Prepared> {
        let batch = self.running.as_mut()?.poll()?.as_ref().ok()?;
        if batch.sample_rate() != EXPORT_SAMPLE_RATE {
            return None;
        }
        self.take_finished()?.ok()
    }

    /// Collect late work after returning to a cached selection. Sound Lab
    /// can still use the other side of a comparison without playing it.
    pub fn take_finished(&mut self) -> Option<Result<Prepared, std::sync::mpsc::RecvError>> {
        background::collect(&mut self.running)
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

    fn queued(ctx: &egui::Context, work: Synthesis) -> (background::Job, Reply<Prepared>) {
        background::for_window(ctx, move || work.run())
    }

    #[test]
    fn one_worker_finishes_the_current_edit_after_many_replacements() -> TestResult {
        let mut model = four_tracks();
        let initial = Snapshot::of(&model);
        let mut library = SoundLibrary::new();
        let mut prep = Preparation::default();
        let mut jobs = Vec::new();
        let ctx = egui::Context::default();
        let mut request = |wanted: &Snapshot, jobs: &mut Vec<background::Job>| {
            prep.ready(&mut library, wanted.playback().tracks, 8000, None, |work| {
                let (job, reply) = queued(&ctx, work);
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
    fn export_leaves_pending_and_failed_work_for_playback() -> TestResult {
        let model = four_tracks();
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        let mut library = SoundLibrary::new();
        let mut prep = Preparation::default();
        let ctx = egui::Context::default();
        let mut job = None;
        assert!(!prep.ready(&mut library, tracks, 8000, None, |work| {
            let (start, reply) = queued(&ctx, work);
            job = Some(start);
            reply
        }));
        assert!(prep.take_for_export().is_none());
        drop(job.take().ok_or("no worker")?);
        assert!(prep.take_for_export().is_none());
        assert!(matches!(prep.take_finished(), Some(Err(_))));
        Ok(())
    }

    #[test]
    fn two_exports_leave_a_finished_batch_at_another_rate_for_playback() -> TestResult {
        let wanted = Snapshot::of(&four_tracks());
        let work = SoundLibrary::new()
            .synthesis(wanted.playback().tracks, 8000)
            .ok_or("no synthesis")?;
        let (job, reply) = queued(&egui::Context::default(), work);
        let mut prep = Preparation {
            running: Some(reply),
        };
        job();
        assert!(prep.take_for_export().is_none());
        assert!(prep.take_for_export().is_none());
        let batch = prep.take_finished().ok_or("lost playback batch")??;
        assert_eq!(batch.sample_rate(), 8000);
        assert!(prep.take_finished().is_none());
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
        let mut launches = 0;
        let mut lost = |work| {
            launches += 1;
            queued(&ctx, work).1
        };
        assert!(prep.ready(&mut library, tracks, 8000, None, &mut lost));
        let mut waiting = None;
        assert!(!prep.ready(&mut library, tracks, 8000, None, |work| {
            let (job, reply) = queued(&ctx, work);
            waiting = Some(job);
            reply
        }));
        drop(waiting);
        assert!(prep.ready(&mut library, tracks, 8000, None, lost));
        assert_eq!(launches, 1);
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
        library.accept(result, Some(tracks), 8000, None);
        assert!(library.cached(tracks, 8000));
        Ok(())
    }

    #[test]
    fn retaining_two_unsettled_designs_between_batches_keeps_both_results() -> TestResult {
        let mut model = four_tracks();
        let mut library = SoundLibrary::new();
        let mut first = None;
        for i in [0, 1] {
            model.make_instrument(i, &|_| false);
            let before = model.made_of(i).ok_or("no instrument")?;
            let mut made = (*before).clone();
            let design = &mut made.sounds.get_mut(0).design;
            *syzygy_document::fixtures::knob(design, "brightness")? = f64::NAN;
            model.edit_instrument(i, &before, &made);
            if i == 0 {
                first = library.synthesis(Snapshot::of(&model).playback().tracks, 8000);
            }
        }
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        library.accept(first.ok_or("first batch")?.run(), Some(tracks), 8000, None);
        let second = library.synthesis(tracks, 8000).ok_or("second batch")?;
        library.retain_playback(&model.rows, None);
        library.accept(second.run(), Some(tracks), 8000, None);
        library.retain_playback(&model.rows, None);
        assert!(library.cached(tracks, 8000));
        Ok(())
    }

    #[test]
    fn a_nonfinite_knob_from_a_rust_caller_cannot_keep_a_worker_busy_forever() -> TestResult {
        let mut model = four_tracks();
        model.make_instrument(0, &|_| false);
        let before = model.made_of(0).ok_or("no Ride")?;
        let mut made = (*before).clone();
        let design = &mut made.sounds.get_mut(0).design;
        *syzygy_document::fixtures::knob(design, "brightness")? = f64::NAN;
        let expected = design.sounds(8000);
        model.edit_instrument(0, &before, &made);
        let wanted = Snapshot::of(&model);
        let tracks = wanted.playback().tracks;
        let mut prep = Preparation::default();
        let mut lib = SoundLibrary::new();
        let mut pending = None;
        let mut ask = |job: &mut Option<background::Job>| {
            prep.ready(&mut lib, tracks, 8000, None, |work| {
                let (run, reply) = queued(&egui::Context::default(), work);
                *job = Some(run);
                reply
            })
        };
        assert!(!ask(&mut pending));
        pending.take().ok_or("no work")?();
        assert!(ask(&mut pending));
        assert!(pending.is_none());
        let (mix, _) = arrange(&wanted, &mut lib, 8000);
        assert_eq!(mix.sound(0), Some(&expected));
        // A comparison can only name the original, unsettled design.
        let raw = syzygy_document::fixtures::row(&model, 0)?.stand_in();
        let mut comparison = SoundLibrary::new();
        let prepared = comparison
            .synthesis(tracks, 8000)
            .ok_or("no comparison")?
            .run();
        comparison.accept(prepared, None, 8000, Some(raw));
        comparison.retain_used_with(&[], Some(raw), None);
        let saved = comparison.sound_for(&syzygy_document::instrument::Voice::Own(raw), 8000)?;
        assert_eq!(saved, expected);
        assert_eq!(comparison.synchronous_builds(), 0);
        let folder = tempfile::tempdir()?;
        model.set_sound(0, SoundChoice::file(folder.path().join("missing.wav")));
        let file = Snapshot::of(&model);
        let (fallback, problems) = arrange(&file, &mut lib, 8000);
        assert_eq!(problems.len(), 1);
        assert!(
            fallback
                .sound(0)
                .ok_or("no stand-in")?
                .is_same(mix.sound(0).ok_or("no Ride")?)
        );
        Ok(())
    }
}
