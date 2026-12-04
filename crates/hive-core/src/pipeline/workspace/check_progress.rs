//! The required check a run is executing right now, shared between the thread that runs the
//! checks and whoever shows them while they run.
use crate::command::{Cancellation, output_text};
use std::sync::{Arc, Mutex};

/// Which check of a run is executing and the end of what it has printed so far. Empty while
/// no check runs. The thread running the checks writes it; readers take a copy.
#[derive(Debug, Default)]
pub struct CheckProgress(Mutex<Option<Printed>>);

/// What a running check has printed, kept as the bounded tails the command runner retains.
struct Printed {
    lane: usize,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    /// Stops this check alone, when the user skips it.
    stop: Arc<Cancellation>,
}

impl std::fmt::Debug for Printed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Printed")
            .field("lane", &self.lane)
            .finish_non_exhaustive()
    }
}

/// A copy of the check executing now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningCheck {
    /// Index of the lane whose command runs.
    pub lane: usize,
    /// Standard output followed by standard error, as the finished check will show them.
    pub output: String,
}

impl CheckProgress {
    /// The check executing now, `None` between checks and once they are done.
    pub fn current(&self) -> Option<RunningCheck> {
        let printed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        printed.as_ref().map(|printed| RunningCheck {
            lane: printed.lane,
            output: output_text(&printed.stdout, &printed.stderr),
        })
    }

    /// Stops the check of `lane` if it is the one running, so the run goes on without its
    /// result. Whether it stopped: a click on a check that just ended stops nothing.
    pub fn skip(&self, lane: usize) -> bool {
        let printed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(printed) = printed.as_ref().filter(|printed| printed.lane == lane) else {
            return false;
        };
        printed.stop.cancel();
        true
    }

    /// The command of `lane` has started under `run` and printed nothing yet. It runs under
    /// the returned part of `run`, which a skip cancels.
    pub(super) fn start(&self, lane: usize, run: &Cancellation) -> Arc<Cancellation> {
        let stop = run.part();
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Printed {
            lane,
            stdout: Vec::new(),
            stderr: Vec::new(),
            stop: stop.clone(),
        });
        stop
    }

    /// The running command has printed: these are its retained tails.
    pub(super) fn printed(&self, stdout: &[u8], stderr: &[u8]) {
        let mut printed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(printed) = printed.as_mut() {
            printed.stdout.clear();
            printed.stdout.extend_from_slice(stdout);
            printed.stderr.clear();
            printed.stderr.extend_from_slice(stderr);
        }
    }

    /// Takes the output of a skipped check. A completed command already has its log,
    /// and cancelling the entire run takes precedence over skipping one check.
    pub(super) fn finish(&self, run: &Cancellation) -> Option<String> {
        let printed = self.0.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        (printed.stop.is_cancelled() && !run.is_cancelled())
            .then(|| output_text(&printed.stdout, &printed.stderr))
    }
}

#[cfg(test)]
mod tests {
    use super::{CheckProgress, RunningCheck};
    use crate::command::Cancellation;

    #[test]
    fn shows_the_running_check_with_what_it_printed_until_it_ends() {
        let progress = CheckProgress::default();
        assert_eq!(progress.current(), None);
        // Output reported before any check starts belongs to nothing.
        progress.printed(b"stray", b"");
        assert_eq!(progress.current(), None);
        let run = Cancellation::default();
        progress.start(2, &run);
        let running = |output: &str| RunningCheck {
            lane: 2,
            output: output.into(),
        };
        assert_eq!(progress.current(), Some(running("")));
        progress.printed(b"PASS a.test.js", b"");
        progress.printed(b"PASS a.test.js\nPASS b.test.js", b"Watch Usage");
        assert_eq!(
            progress.current(),
            Some(running("PASS a.test.js\nPASS b.test.js\nWatch Usage"))
        );
        assert_eq!(progress.finish(&run), None);
        assert_eq!(progress.current(), None);
    }

    #[test]
    fn skips_only_the_check_that_is_running() {
        let progress = CheckProgress::default();
        let run = Cancellation::default();
        assert!(!progress.skip(0));
        let check = progress.start(1, &run);
        assert!(!progress.skip(0));
        assert!(!check.is_cancelled());
        assert!(progress.skip(1));
        assert!(check.is_cancelled());
        assert!(!run.is_cancelled());
        progress.printed(b"output", b"error");
        assert_eq!(progress.finish(&run).as_deref(), Some("output\nerror"));
        assert!(!progress.skip(1));
    }

    #[test]
    fn stopping_the_run_while_a_check_is_skipped_does_not_save_a_skipped_result() {
        let progress = CheckProgress::default();
        let run = Cancellation::default();
        progress.start(0, &run);
        progress.printed(b"partial output", b"");
        assert!(progress.skip(0));
        run.cancel();
        assert_eq!(progress.finish(&run), None);
        assert_eq!(progress.current(), None);
    }
}
