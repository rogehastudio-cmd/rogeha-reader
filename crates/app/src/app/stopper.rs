//! Cancel for the helper processes (compression, text recognition): the thread that waits for
//! a helper keeps it here, so the window's Cancel button can end it.

use std::io;
use std::process::{Child, ChildStdout, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(super) struct Stopper(Arc<Inner>);

#[derive(Default)]
struct Inner {
    child: Mutex<Option<Child>>,
    cancelled: AtomicBool,
}

impl Stopper {
    /// Start the helper (its output must be piped) and hand back what it writes. A Cancel that
    /// came before the helper was running ends it at once.
    pub(super) fn start(&self, cmd: &mut Command) -> io::Result<ChildStdout> {
        let mut child = cmd.spawn()?;
        let out = child.stdout.take().ok_or_else(|| io::Error::other("the helper's output is not piped"))?;
        if self.cancelled() {
            let _ = child.kill();
        }
        *self.0.child.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
        Ok(out)
    }

    /// After its output has ended: wait for the helper to be gone.
    pub(super) fn finish(&self) {
        let child = self.0.child.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut child) = child {
            let _ = child.wait();
        }
    }

    /// End the helper now. Its output then ends, and the waiting thread reports a cancel.
    pub(super) fn cancel(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
        if let Some(child) = self.0.child.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = child.kill();
        }
    }

    pub(super) fn cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    /// A helper that does nothing for 30 seconds.
    fn sleeper() -> Command {
        if cfg!(windows) {
            let mut cmd = Command::new("powershell");
            cmd.args(["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]);
            cmd
        } else {
            let mut cmd = Command::new("sleep");
            cmd.arg("30");
            cmd
        }
    }

    #[test]
    fn cancel_ends_a_running_helper() {
        let stopper = Stopper::default();
        let mut cmd = sleeper();
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut out = stopper.start(&mut cmd).unwrap();
        let started = Instant::now();
        let s = stopper.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            s.cancel();
        });
        let mut rest = Vec::new();
        let _ = out.read_to_end(&mut rest);
        stopper.finish();
        assert!(stopper.cancelled());
        assert!(started.elapsed() < Duration::from_secs(10), "the helper was not ended");
    }

    #[test]
    fn a_cancel_before_the_start_ends_the_helper_at_once() {
        let stopper = Stopper::default();
        stopper.cancel();
        let mut cmd = sleeper();
        cmd.stdin(Stdio::null()).stdout(Stdio::piped());
        let started = Instant::now();
        let mut out = stopper.start(&mut cmd).unwrap();
        let _ = out.read_to_end(&mut Vec::new());
        stopper.finish();
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
