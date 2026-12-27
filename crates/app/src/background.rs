//! One result for a sleeping window, from a thread or a test host.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;

/// Work that may run after the current frame.
pub type Job = Box<dyn FnOnce() + Send>;

/// Run a window job on a new thread. If the thread cannot start, dropping
/// the job reports the same failure to the window as a lost worker.
pub fn spawn(job: Job) {
    let _ = std::thread::Builder::new().spawn(job);
}

struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

/// Give the job to a worker and check the receiver when the window wakes.
/// A lost worker wakes the window too, with a disconnected receiver.
pub fn for_window<T: Send + 'static>(
    ctx: &egui::Context,
    work: impl FnOnce() -> T + Send + 'static,
) -> (Job, Receiver<T>) {
    let (sender, receiver) = mpsc::channel();
    // Drop in this order even if the job is never run. Otherwise the window
    // can go back to sleep before it sees that the sender is gone.
    let reply = (sender, Wake(ctx.clone()));
    let job = move || {
        let _ = reply.0.send(work());
        drop(reply);
    };
    (Box::new(job), receiver)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc::TryRecvError};

    #[test]
    fn the_worker_runs_off_the_window_thread() -> Result<(), mpsc::RecvError> {
        let (job, reply) = for_window(&egui::Context::default(), || std::thread::current().id());
        spawn(job);
        assert_ne!(reply.recv()?, std::thread::current().id());
        Ok(())
    }

    #[test]
    fn on_the_first_wake_the_window_already_knows_the_outcome()
    -> Result<(), Box<dyn std::error::Error>> {
        for run in [false, true] {
            let mut window = egui_kittest::Harness::new_ui(|_| {});
            window.run();
            let (job, reply) = for_window(&window.ctx, || "ready");
            let reply = Mutex::new(reply);
            let (report, seen) = mpsc::channel();
            window.ctx.set_request_repaint_callback(move |_| {
                let receiver = reply
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let _ = report.send(receiver.try_recv());
            });
            if run {
                job();
                assert_eq!(seen.try_recv()?, Ok("ready"));
            } else {
                drop(job);
                assert_eq!(seen.try_recv()?, Err(TryRecvError::Disconnected));
            }
        }
        Ok(())
    }
}
