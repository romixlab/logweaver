//! The probe of the running process on Linux: its files under `/proc` and the GPU's under `/sys/class/drm`.

use std::io::Read;
use std::path::{Path, PathBuf};

use exact_units::{Bytes, Nanos, Percent};

use super::{Probe, Reading};

/// Bytes read of one file at most: a longer file is read in part, and what it holds past this is not known.
const FILE_BYTES_MAX: u64 = 64 * 1024;
/// DRM cards looked at for a GPU's load at most.
const CARDS_MAX: usize = 16;
/// The name of the loopback interface, left out of the network's counts.
const LOOPBACK: &str = "lo";

/// Reads the process's CPU time, resident memory, storage and network bytes, and the GPU's load, from files.
///
/// A quantity whose file is missing or not as expected reads as unknown. Other systems than Linux read all as unknown.
#[derive(Clone, Debug)]
pub struct SystemProbe {
    /// The process's folder: `/proc/self`.
    process: PathBuf,
    /// The GPU's `gpu_busy_percent`, if a card has one.
    gpu: Option<PathBuf>,
    /// Clock ticks a second, the unit of the CPU times in `stat`.
    ticks_per_second: Option<u64>,
    /// Bytes a page, the unit of the sizes in `statm`.
    page: Option<u64>,
}

impl SystemProbe {
    /// The probe of this process.
    pub fn new() -> Self {
        Self::at(Path::new("/proc/self"), Path::new("/sys/class/drm"))
    }

    /// The probe of the process folder `process`, with the GPU found among the cards in `drm`.
    pub fn at(process: &Path, drm: &Path) -> Self {
        let (ticks_per_second, page) = units();
        Self {
            process: process.to_owned(),
            gpu: gpu_busy(drm),
            ticks_per_second,
            page,
        }
    }

    fn file(&self, name: &str) -> Option<String> {
        read_bounded(&self.process.join(name))
    }
}

impl Default for SystemProbe {
    fn default() -> Self {
        Self::new()
    }
}

impl Probe for SystemProbe {
    fn read(&mut self) -> Reading {
        let io = self.file("io");
        let net = self.file("net/dev").and_then(|dev| network(&dev));
        Reading {
            cpu: self.file("stat").and_then(|stat| cpu(&stat, self.ticks_per_second?)),
            resident: self.file("statm").and_then(|statm| resident(&statm, self.page?)),
            disk_read: io.as_deref().and_then(|io| io_field(io, "read_bytes")),
            disk_written: io.as_deref().and_then(|io| io_field(io, "write_bytes")),
            gpu_busy: self
                .gpu
                .as_deref()
                .and_then(read_bounded)
                .and_then(|busy| percent(&busy)),
            net_received: net.map(|(received, _)| received),
            net_sent: net.map(|(_, sent)| sent),
        }
    }
}

/// Clock ticks a second and bytes a page, where the system says.
#[cfg(unix)]
fn units() -> (Option<u64>, Option<u64>) {
    let ticks = rustix::param::clock_ticks_per_second();
    let page = u64::try_from(rustix::param::page_size()).ok();
    (Some(ticks).filter(|t| *t > 0), page)
}

/// Clock ticks a second and bytes a page, where the system says.
#[cfg(not(unix))]
fn units() -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// The file `path`, its first [`FILE_BYTES_MAX`] bytes; `None` when it cannot be read or is not text.
fn read_bounded(path: &Path) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(FILE_BYTES_MAX)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// The first `card*/device/gpu_busy_percent` under `drm`, in name order.
fn gpu_busy(drm: &Path) -> Option<PathBuf> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir(drm)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("card"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        })
        .take(CARDS_MAX)
        .collect();
    cards.sort();
    cards
        .into_iter()
        .map(|card| card.join("device/gpu_busy_percent"))
        .find(|busy| busy.is_file())
}

/// User and system CPU time from `/proc/self/stat`, in clock ticks of `ticks_per_second`.
fn cpu(stat: &str, ticks_per_second: u64) -> Option<Nanos<u64>> {
    // The name in parentheses may hold spaces and parentheses: the fields go on after the last `)`.
    let (_, rest) = stat.rsplit_once(')')?;
    // `rest` starts at field 3, the state; utime and stime are fields 14 and 15.
    let mut fields = rest.split_ascii_whitespace().skip(11);
    let user: u64 = fields.next()?.parse().ok()?;
    let system: u64 = fields.next()?.parse().ok()?;
    let ticks = u128::from(user.checked_add(system)?);
    let nanos = ticks
        .checked_mul(1_000_000_000)?
        .checked_div(u128::from(ticks_per_second))?;
    Some(Nanos::new(u64::try_from(nanos).ok()?))
}

/// Resident memory from `/proc/self/statm`, in pages of `page` bytes.
fn resident(statm: &str, page: u64) -> Option<Bytes<u64>> {
    let pages: u64 = statm.split_ascii_whitespace().nth(1)?.parse().ok()?;
    Some(Bytes::new(pages.checked_mul(page)?))
}

/// The value of `name` in `/proc/self/io`.
fn io_field(io: &str, name: &str) -> Option<Bytes<u64>> {
    io.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .and_then(|value| value.trim().parse().ok())
        .map(Bytes::new)
}

/// Bytes received and sent by the interfaces in `/proc/self/net/dev`, loopback left out.
fn network(dev: &str) -> Option<(Bytes<u64>, Bytes<u64>)> {
    let (mut received, mut sent) = (0_u64, 0_u64);
    // Two lines of headers, then one interface a line: `name: rx_bytes 7 more fields tx_bytes ...`.
    for line in dev.lines().skip(2) {
        let (name, counts) = line.split_once(':')?;
        if name.trim() == LOOPBACK {
            continue;
        }
        let mut counts = counts.split_ascii_whitespace();
        let rx: u64 = counts.next()?.parse().ok()?;
        let tx: u64 = counts.nth(7)?.parse().ok()?;
        received = received.checked_add(rx)?;
        sent = sent.checked_add(tx)?;
    }
    Some((Bytes::new(received), Bytes::new(sent)))
}

/// A GPU's load from its `gpu_busy_percent`.
fn percent(busy: &str) -> Option<Percent<u8>> {
    busy.trim().parse().ok().filter(|p| *p <= 100).map(Percent::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_time_is_user_and_system_after_the_name() {
        let stat = "4242 (a (b) c) S 1 4242 4242 0 -1 4194304 100 0 0 0 250 50 0 0 20 0 4 0 1 1 1";
        assert_eq!(
            cpu(stat, 100),
            Some(Nanos::new(3_000_000_000)),
            "300 ticks at 100 a second"
        );
        assert_eq!(cpu("4242 (short) S 1", 100), None, "the line ends early");
    }

    #[test]
    fn resident_memory_is_the_second_field_in_pages() {
        assert_eq!(resident("1000 250 30 4 0 80 0\n", 4096), Some(Bytes::new(1_024_000)));
        assert_eq!(resident("1000", 4096), None, "no second field");
    }

    #[test]
    fn io_fields_are_found_by_name() {
        let io = "rchar: 9\nwchar: 8\nread_bytes: 4096\nwrite_bytes: 512\ncancelled_write_bytes: 0\n";
        assert_eq!(io_field(io, "read_bytes"), Some(Bytes::new(4096)));
        assert_eq!(
            io_field(io, "write_bytes"),
            Some(Bytes::new(512)),
            "not cancelled_write_bytes"
        );
        assert_eq!(io_field(io, "syscr"), None);
    }

    #[test]
    fn network_counts_leave_out_loopback() {
        let dev = "Inter-|   Receive  |  Transmit\n face |bytes packets|bytes packets\n    lo: 900 9 0 0 0 0 0 0 900 9 0 0 0 0 0 0\n  eth0: 100 1 0 0 0 0 0 0 20 2 0 0 0 0 0 0\n wlan0: 5 1 0 0 0 0 0 0 7 1 0 0 0 0 0 0\n";
        assert_eq!(network(dev), Some((Bytes::new(105), Bytes::new(27))));
        assert_eq!(network("h\nh\n eth0: 100 1\n"), None, "a cut line");
    }

    #[test]
    fn a_gpu_load_is_a_percent_up_to_100() {
        assert_eq!(percent("37\n"), Some(Percent::new(37)));
        assert_eq!(percent("101"), None);
    }

    #[test]
    fn files_of_a_process_folder_are_read() {
        let root = tempfile::tempdir().unwrap();
        let process = root.path().join("self");
        let card = root.path().join("drm/card1/device");
        std::fs::create_dir_all(process.join("net")).unwrap();
        std::fs::create_dir_all(&card).unwrap();
        std::fs::write(process.join("statm"), "10 2 0 0 0 0 0").unwrap();
        std::fs::write(process.join("io"), "read_bytes: 7\nwrite_bytes: 9\n").unwrap();
        std::fs::write(card.join("gpu_busy_percent"), "12").unwrap();
        let reading = SystemProbe::at(&process, &root.path().join("drm")).read();
        assert_eq!(reading.disk_read, Some(Bytes::new(7)));
        assert_eq!(reading.disk_written, Some(Bytes::new(9)));
        assert_eq!(reading.gpu_busy, Some(Percent::new(12)));
        assert!(reading.resident.is_some(), "statm read");
        assert_eq!(reading.cpu, None, "no stat");
        assert_eq!(reading.net_received, None, "no net/dev");
    }
}
