//! The required check a run is executing right now, shared between the thread that runs the
//! checks and whoever shows them while they run.
use crate::command::output_text;
use std::sync::Mutex;

/// Which check of a run is executing and the end of what it has printed so far. Empty while
/// no check runs. The thread running the checks writes it; readers take a copy.
#[derive(Debug, Default)]
pub struct CheckProgress(Mutex<Option<Printed>>);

/// What a running check has printed, kept as the bounded tails the command runner retains.
#[derive(Debug)]
struct Printed {
    lane: usize,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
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

    /// The command of `lane` has started and printed nothing yet.
    pub(super) fn start(&self, lane: usize) {
        self.set(Some(Printed {
            lane,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }));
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

    /// The running command has ended; its result now speaks for it.
    pub(super) fn finish(&self) {
        self.set(None);
    }

    fn set(&self, printed: Option<Printed>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = printed;
    }
}

#[cfg(test)]
mod tests {
    use super::{CheckProgress, RunningCheck};

    #[test]
    fn shows_the_running_check_with_what_it_printed_until_it_ends() {
        let progress = CheckProgress::default();
        assert_eq!(progress.current(), None);
        // Output reported before any check starts belongs to nothing.
        progress.printed(b"stray", b"");
        assert_eq!(progress.current(), None);
        progress.start(2);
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
        progress.finish();
        assert_eq!(progress.current(), None);
    }
}
