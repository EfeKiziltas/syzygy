//! One result for a sleeping window, from a thread or a test host.

use std::sync::mpsc::{self, Receiver, RecvError, TryRecvError};

use eframe::egui;

/// Work that may run after the current frame.
pub type Job = Box<dyn FnOnce() + Send>;

/// Run a window job on a new thread. If the thread cannot start, dropping
/// the job reports the same failure to the window as a lost worker.
pub fn spawn(job: Job) {
    let _ = std::thread::Builder::new().spawn(job);
}

/// Process input against the controls the player saw, then show the
/// result with the controls enabled. If this frame has used all its
/// passes, the next frame must do it.
pub fn show_result(ctx: &egui::Context) {
    ctx.request_discard("Show the finished job and restore the controls");
    if !ctx.will_discard() {
        ctx.request_repaint();
    }
}

struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

/// A single outcome. A hidden window can notice it in `App::logic`
/// before the next UI pass is able to use it.
pub struct Reply<T> {
    inbox: Receiver<T>,
    held: Option<Result<T, RecvError>>,
}

impl<T> Reply<T> {
    fn read(&self) -> Option<Result<T, RecvError>> {
        match self.inbox.try_recv() {
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(RecvError)),
            Ok(value) => Some(Ok(value)),
        }
    }

    /// When Quit is waiting for this job, bring the window back once
    /// on completion. Leave a window hidden while the job is running.
    pub fn show_when_ready(&mut self, ctx: &egui::Context) {
        if self.held.is_none()
            && let Some(result) = self.read()
        {
            self.held = Some(result);
            crate::focus::restore_hidden(ctx);
        }
    }
}

/// Take a finished job out of its slot. Leave it there while it runs.
pub fn collect<T>(slot: &mut Option<Reply<T>>) -> Option<Result<T, RecvError>> {
    let reply = slot.as_mut()?;
    let outcome = reply.held.take().or_else(|| reply.read())?;
    *slot = None;
    Some(outcome)
}

/// Give the job to a worker and check the reply when the window wakes.
/// A lost worker wakes the window too, with a disconnected receiver.
pub fn for_window<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> (Job, Reply<T>) {
    let (sender, receiver) = mpsc::channel();
    // Drop in this order even if the job is never run. Otherwise the window
    // can go back to sleep before it sees that the sender is gone.
    let reply = (sender, Wake(ctx.clone()));
    let job = move || {
        let _ = reply.0.send(work());
        drop(reply);
    };
    (
        Box::new(job),
        Reply {
            inbox: receiver,
            held: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn the_worker_runs_off_the_window_thread() -> Result<(), mpsc::RecvError> {
        let (job, reply) = for_window(&egui::Context::default(), || std::thread::current().id());
        spawn(job);
        assert_ne!(reply.inbox.recv()?, std::thread::current().id());
        Ok(())
    }

    #[test]
    fn on_the_first_wake_the_window_already_knows_the_outcome()
    -> Result<(), Box<dyn std::error::Error>> {
        for run in [false, true] {
            let mut window = egui_kittest::Harness::new_ui(|_| {});
            window.run();
            let (job, reply) = for_window(&window.ctx, || "ready");
            let reply = Mutex::new(Some(reply));
            let (report, seen) = mpsc::channel();
            window.ctx.set_request_repaint_callback(move |_| {
                let mut receiver = reply
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = report.send(collect(&mut receiver));
            });
            if run {
                job();
                assert_eq!(seen.try_recv()?, Some(Ok("ready")));
            } else {
                drop(job);
                assert_eq!(seen.try_recv()?, Some(Err(RecvError)));
            }
        }
        Ok(())
    }

    #[test]
    fn a_hidden_window_returns_once_for_the_finished_job() {
        let ctx = egui::Context::default();
        let root = egui::ViewportId::ROOT;
        let mut input = egui::RawInput::default();
        input.viewports.entry(root).or_default().minimized = Some(true);
        let (job, reply) = for_window(&ctx, || 23);
        let mut slot = Some(reply);
        let restored = |slot: &mut Option<Reply<i32>>| {
            let output = ctx.run_logic(&input, |ctx| {
                if let Some(reply) = slot {
                    reply.show_when_ready(ctx);
                }
            });
            output
                .viewport_commands
                .get(&root)
                .is_some_and(|commands| commands.contains(&egui::ViewportCommand::Minimized(false)))
        };
        assert_eq!(collect(&mut slot), None);
        assert!(!restored(&mut slot));
        job();
        assert!(restored(&mut slot));
        assert!(!restored(&mut slot));
        assert_eq!(collect(&mut slot), Some(Ok(23)));
        assert!(!restored(&mut slot));
        assert_eq!(collect(&mut slot), None);
    }
}
