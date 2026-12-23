//! The line that says a slow question is still worked on.

use std::io::{self, Write};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread;
use std::time::Duration;

use exact_units::Secs;
use vc_ui::{Paint, visible_width};

/// How long a question takes before the line comes, and how often the line then counts on.
const STEP: Secs<u64> = Secs::new(1);

/// Does `work`. With `told`, a line on stderr counts the seconds from the first on and is gone when `work` is done.
///
/// The line is an extra: when it cannot be written, `work` is done without it.
pub(crate) fn during<T>(told: bool, work: impl FnOnce() -> T) -> T {
    if !told {
        return work();
    }
    thread::scope(|scope| {
        let (working, done) = sync_channel::<()>(1);
        let step = Duration::from_secs(STEP.get());
        let line = thread::Builder::new().spawn_scoped(scope, move || {
            // Nothing is ever sent: the wait ends early when `working` is dropped, also by a panic
            let goes_on = || done.recv_timeout(step) == Err(RecvTimeoutError::Timeout);
            count(&mut io::stderr(), Paint::stderr(), goes_on)
        });
        let result = work();
        drop(working);
        if let Ok(line) = line {
            // The answer goes to stdout only after the line is gone
            drop(line.join());
        }
        result
    })
}

/// Writes the line anew after each [`STEP`] and removes it in the end. `goes_on` waits one step and says whether the
/// work still goes on.
fn count(out: &mut dyn Write, paint: Paint, mut goes_on: impl FnMut() -> bool) -> io::Result<()> {
    let mut waited = Secs::<u64>::new(0);
    let mut width = 0;
    while goes_on() {
        waited = waited.saturating_add(STEP);
        let text = format!("Reading the logs, {waited}");
        width = visible_width(&text);
        write!(out, "\r{}", paint.dim(&text))?;
        out.flush()?;
    }
    if width == 0 {
        return Ok(());
    }
    write!(out, "\r{:width$}\r", "")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is written when the work ends within the step after `steps`.
    fn written(steps: usize) -> String {
        let mut out = Vec::new();
        let mut left = std::iter::repeat_n(true, steps);
        count(&mut out, Paint::OFF, || left.next().unwrap_or(false)).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_fast_answer_comes_without_the_line() {
        assert_eq!(written(0), "");
    }

    #[test]
    fn the_line_counts_the_seconds_and_is_wiped() {
        assert_eq!(
            written(2),
            "\rReading the logs, 1 s\rReading the logs, 2 s\r                     \r"
        );
    }

    #[test]
    fn a_longer_line_is_wiped_whole() {
        let text = written(10);
        let shown = text.split('\r').rev().nth(2).unwrap();
        assert_eq!(shown, "Reading the logs, 10 s");
        assert!(text.ends_with(&format!("\r{}\r", " ".repeat(shown.len()))), "{text:?}");
    }

    #[test]
    fn a_line_that_cannot_be_written_ends_the_counting() {
        let mut full: &mut [u8] = &mut [];
        assert!(count(&mut full, Paint::OFF, || true).is_err(), "it would count forever");
    }

    #[test]
    fn the_result_of_the_work_is_handed_on() {
        for told in [false, true] {
            assert_eq!(during(told, || 42), 42);
        }
    }
}
