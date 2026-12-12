//! A week of logs cut into one piece per day and kept for three days, on a clock the program sets.
//!
//! The example writes the project `logs/app` under a folder you name, and prints the pieces left in it:
//! `cargo run -p logweaver --example logs_per_day -- /tmp/logweaver-example`
//!
//! A real application leaves out `now` and its own clock: the pieces are cut at the machine's midnight, and the
//! keep time counts from the real time.

use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use exact_units::Secs;
use logweaver::files::{Keep, Now, NowSource, Piece, Tick, TimeZone, Timestamp};
use logweaver_marks::{Filter, Level, info};

/// The days the example simulates.
const DAYS: u32 = 7;

/// Seconds in a day.
const DAY_S: i64 = 86_400;

/// Noon UTC on 2030-03-01, in seconds since the Unix epoch.
const FIRST_NOON_S: i64 = 1_898_596_800;

/// A clock the program moves: each simulated day is noon of a date, a day of host time after the one before.
#[derive(Clone, Debug)]
pub struct DayClock(Arc<Mutex<Now>>);

impl DayClock {
    /// A clock at noon UTC on 2030-03-01.
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(Self::noon(1))))
    }

    /// The time at noon of March `day` 2030, `day` days after the machine's boot.
    fn noon(day: u32) -> Now {
        let days = i64::from(day);
        let wall_s = FIRST_NOON_S.saturating_add(days.saturating_sub(1).saturating_mul(DAY_S));
        Now {
            wall: Timestamp::from_second(wall_s).unwrap_or(Timestamp::UNIX_EPOCH),
            host: Tick(days.saturating_mul(DAY_S).saturating_mul(1_000_000_000)),
            zone: TimeZone::UTC,
        }
    }

    /// Moves the clock to noon of March `day`.
    pub fn set_day(&self, day: u32) {
        if let Ok(mut now) = self.0.lock() {
            *now = Self::noon(day);
        }
    }
}

impl Default for DayClock {
    fn default() -> Self {
        Self::new()
    }
}

impl NowSource for DayClock {
    fn now(&self) -> Now {
        // A poisoned lock holds the last time set, which is still a time.
        self.0
            .lock()
            .map_or_else(|poisoned| poisoned.into_inner().clone(), |now| now.clone())
    }
}

/// A keep rule of the application's own: only the newest `pieces` pieces stay, whatever their size or age.
#[derive(Clone, Copy, Debug)]
pub struct NewestPieces(pub usize);

impl logweaver::files::KeepRule for NewestPieces {
    fn expired(&self, pieces: &[Piece], _now: &Now) -> usize {
        pieces.len().saturating_sub(self.0)
    }
}

/// What a simulated run leaves behind.
#[derive(Debug)]
pub struct Outcome {
    /// How many pieces each day's own trim deleted: the writer already trimmed after the cut, so mostly none.
    pub trimmed: Vec<usize>,
    /// The file names of the pieces left, oldest first.
    pub left: Vec<String>,
}

/// Logs one mark a simulated day for [`DAYS`] days into `root/logs/app`, with the pieces kept by `keep`, and returns
/// what the trims deleted and the pieces left.
pub fn simulate(root: &Path, keep: impl logweaver::files::KeepRule + 'static) -> Result<Outcome, Box<dyn Error>> {
    let clock = DayClock::new();
    // The project's folder is made at the start; its parent must exist.
    let logs = root.join("logs");
    std::fs::create_dir_all(&logs)?;
    let project = logs.join("app");
    let logging = logweaver::setup!(&project)
        .default_filter(Filter::up_to(Level::Info))
        .keep_rule(keep)
        .now(clock.clone())
        .start()?;
    let mut trimmed = Vec::new();
    for day in 1..=DAYS {
        clock.set_day(day);
        info!("a day of logs", day: u64 = u64::from(day));
        // A trim waits for the next drain, and a drain answers the trim before it cuts. The first trim makes sure the
        // day's drain has run, so the day's cut has happened by the second, which also trims after it.
        logging.trim()?;
        trimmed.push(logging.trim()?);
    }
    logging.finish()?;

    let mut names: Vec<String> = std::fs::read_dir(&project)?
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("wwt"))
        })
        .collect();
    names.sort();
    Ok(Outcome { trimmed, left: names })
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(std::env::args_os().nth(1).ok_or("a folder to write logs/app into")?);
    // Three days: a piece goes once its last record is older than that.
    let outcome = simulate(
        &root,
        Keep {
            age_max: Some(Secs::new(3 * 86_400)),
            ..Keep::default()
        },
    )?;
    let mut out = std::io::stdout();
    writeln!(out, "pieces trimmed on each day: {:?}", outcome.trimmed)?;
    writeln!(out, "pieces left: {:?}", outcome.left)?;
    Ok(())
}
