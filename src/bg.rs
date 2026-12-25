use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk4::glib;

fn panic_payload_to_string(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unexpected panic".to_string()
    }
}

/// Executes `work` inside `catch_unwind` so a panicking background task
/// becomes an `Err` rather than crashing the application.
pub fn run_isolated<T, W>(work: W) -> Result<T, String>
where
    W: FnOnce() -> Result<T, String>,
{
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(res) => res,
        Err(payload) => Err(format!("Task failed safely: {}", panic_payload_to_string(payload))),
    }
}

/// Spawns `work` on a separated OS thread with panic isolation and delivers
/// the result on the GTK main loop via `on_done`.
pub fn run_task<T, W, C>(work: W, on_done: C)
where
    T: Send + 'static,
    W: FnOnce() -> Result<T, String> + Send + 'static,
    C: FnOnce(Result<T, String>) + 'static,
{
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let res = run_isolated(work);
        let _ = tx.send(res);
    });

    let mut callback = Some(on_done);
    glib::timeout_add_local(Duration::from_millis(20), move || match rx.try_recv() {
        Ok(res) => {
            if let Some(cb) = callback.take() {
                cb(res);
            }
            glib::ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => {
            if let Some(cb) = callback.take() {
                cb(Err("Background worker stopped unexpectedly".to_string()));
            }
            glib::ControlFlow::Break
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_returns_ok_and_err() {
        let ok = run_isolated(|| Ok::<_, String>(42));
        assert_eq!(ok, Ok(42));

        let err = run_isolated(|| Err::<i32, _>("bad input".to_string()));
        assert_eq!(err, Err("bad input".to_string()));
    }

    #[test]
    fn isolated_catches_panic_safely() {
        let res = run_isolated(|| -> Result<(), String> {
            panic!("simulated crash");
        });
        let err = res.expect_err("panic should be caught");
        assert!(err.contains("simulated crash"), "got: {err}");
    }
}
