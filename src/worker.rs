//! Small thread pool. Network and OCR never run on the UI thread; results come back
//! to the GTK main loop through an async channel. A panicking job cannot take the app down.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

type Job = Box<dyn FnOnce() + Send + 'static>;

fn pool() -> &'static Sender<Job> {
    static POOL: OnceLock<Sender<Job>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(3, 6);
        for i in 0..n {
            let rx = rx.clone();
            let _ = std::thread::Builder::new().name(format!("sr-worker-{i}")).spawn(move || loop {
                let job = {
                    let guard = rx.lock().unwrap_or_else(|e| e.into_inner());
                    guard.recv()
                };
                match job {
                    Ok(job) => {
                        if catch_unwind(AssertUnwindSafe(job)).is_err() {
                            eprintln!("dinoreads: a background job panicked (recovered)");
                        }
                    }
                    Err(_) => break,
                }
            });
        }
        tx
    })
}

/// Fire-and-forget background job.
pub fn spawn(job: impl FnOnce() + Send + 'static) {
    let _ = pool().send(Box::new(job));
}

/// Run `work` on a worker thread, then `done` with its result on the GTK main thread.
pub fn run<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let (tx, rx) = async_channel::bounded::<T>(1);
    spawn(move || {
        let _ = tx.send_blocking(work());
    });
    gtk::glib::spawn_future_local(async move {
        if let Ok(v) = rx.recv().await {
            done(v);
        }
    });
}
