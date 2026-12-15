//! An output for an echo's tests: it keeps what it is given, can hold each write until the test opens it, or refuse.

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use exact_units::{Count, units};

/// What the output and its gate share.
#[derive(Debug, Default)]
struct State {
    written: Vec<u8>,
    open: bool,
    refuse: bool,
    /// Writes begun, held or not.
    begun: u64,
}

#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(state).unwrap_or_else(PoisonError::into_inner)
    }
}

/// The output an echo writes into: a [`io::Write`] that keeps what it is given.
#[derive(Debug)]
pub struct Out(Arc<Shared>);

/// The test's side of an [`Out`]: it opens a held output and reads what was written.
#[derive(Clone, Debug)]
pub struct Gate(Arc<Shared>);

impl Out {
    /// An output that takes each write at once.
    pub fn open() -> (Self, Gate) {
        Self::with(State {
            open: true,
            ..State::default()
        })
    }

    /// An output that holds each write until [`Gate::open`]: a slow stdout.
    pub fn held() -> (Self, Gate) {
        Self::with(State::default())
    }

    /// An output that refuses each write: a stdout that was closed.
    pub fn refusing() -> (Self, Gate) {
        Self::with(State {
            open: true,
            refuse: true,
            ..State::default()
        })
    }

    fn with(state: State) -> (Self, Gate) {
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            changed: Condvar::new(),
        });
        (Self(Arc::clone(&shared)), Gate(shared))
    }
}

impl io::Write for Out {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.0.state();
        state.begun = state.begun.saturating_add(1);
        self.0.changed.notify_all();
        while !state.open {
            state = self.0.wait(state);
        }
        if state.refuse {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the output is closed"));
        }
        state.written.extend_from_slice(buf);
        drop(state);
        self.0.changed.notify_all();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Gate {
    /// Lets the held writes and those after them through.
    pub fn open(&self) {
        self.0.state().open = true;
        self.0.changed.notify_all();
    }

    /// Waits until `writes` writes have begun, held or not.
    pub fn wait_begun(&self, writes: u64) {
        let mut state = self.0.state();
        while state.begun < writes {
            state = self.0.wait(state);
        }
    }

    /// Waits until the output was given at least `lines` whole lines.
    pub fn wait_lines(&self, lines: Count<units::Line, u64>) {
        let mut state = self.0.state();
        while whole_lines(&state.written) < lines.get() {
            state = self.0.wait(state);
        }
    }

    /// What the output was given, as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.state().written).into_owned()
    }
}

/// The whole lines of `written`, each ended by a newline.
fn whole_lines(written: &[u8]) -> u64 {
    let lines = written
        .split_inclusive(|&b| b == b'\n')
        .filter(|line| line.ends_with(b"\n"));
    u64::try_from(lines.count()).unwrap_or(u64::MAX)
}
