//! Gauges: values a drain reads at each pass, set by the code that owns them or pulled from a closure.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use crate::thread::lock;

/// A value the code sets and each drain reads: a queue's length, bytes in flight, open files.
///
/// Declared as a `static`; it registers itself at the first change.
///
/// ```
/// use logweaver_marks::Gauge;
///
/// static QUEUED: Gauge = Gauge::new("store.queued");
/// QUEUED.add(3);
/// QUEUED.sub(1);
/// assert_eq!(QUEUED.get(), 2);
/// ```
#[derive(Debug)]
pub struct Gauge {
    name: &'static str,
    value: AtomicI64,
    registered: AtomicBool,
}

// spirit-level: allow(static-interior-mutability) gauges are statics of the whole process that register on their first change; drains read the list
static GAUGES: Mutex<Vec<&'static Gauge>> = Mutex::new(Vec::new());

// spirit-level: allow(static-interior-mutability) pulled gauges of the whole process, added and taken away by their Pulled handles; drains read the list
static PULLED: Mutex<Vec<Arc<PulledGauge>>> = Mutex::new(Vec::new());

impl Gauge {
    /// A gauge named `name`, at 0.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            value: AtomicI64::new(0),
            registered: AtomicBool::new(false),
        }
    }

    /// Its name, dotted with the area first.
    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Its value now.
    pub fn get(&self) -> i64 {
        self.value.load(Ordering::Relaxed)
    }

    /// Sets it to `value`.
    #[inline]
    pub fn set(&'static self, value: i64) {
        self.value.store(value, Ordering::Relaxed);
        self.register();
    }

    /// Adds `delta`, wrapping past `i64::MAX`.
    #[inline]
    pub fn add(&'static self, delta: i64) {
        self.value.fetch_add(delta, Ordering::Relaxed);
        self.register();
    }

    /// Takes `delta` away, wrapping past `i64::MIN`.
    #[inline]
    pub fn sub(&'static self, delta: i64) {
        self.value.fetch_sub(delta, Ordering::Relaxed);
        self.register();
    }

    #[inline]
    fn register(&'static self) {
        if !self.registered.load(Ordering::Relaxed) {
            self.register_cold();
        }
    }

    #[cold]
    fn register_cold(&'static self) {
        let mut all = lock(&GAUGES);
        if !self.registered.swap(true, Ordering::Relaxed) {
            all.push(self);
        }
    }
}

/// A gauge read from a closure at each drain.
pub(crate) struct PulledGauge {
    pub(crate) name: &'static str,
    pub(crate) read: Box<dyn Fn() -> i64 + Send + Sync>,
}

impl std::fmt::Debug for PulledGauge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PulledGauge")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A pulled gauge's handle: each drain calls the closure until the handle drops.
#[derive(Debug)]
#[must_use = "the gauge is read only while its handle is held"]
pub struct Pulled {
    gauge: Arc<PulledGauge>,
}

/// Registers a gauge named `name` whose value each drain reads by calling `read`, until the handle drops.
///
/// The drain calls `read` on its own thread, with no lock of the marks held.
pub fn pull(name: &'static str, read: impl Fn() -> i64 + Send + Sync + 'static) -> Pulled {
    let gauge = Arc::new(PulledGauge {
        name,
        read: Box::new(read),
    });
    lock(&PULLED).push(Arc::clone(&gauge));
    Pulled { gauge }
}

impl Drop for Pulled {
    fn drop(&mut self) {
        lock(&PULLED).retain(|g| !Arc::ptr_eq(g, &self.gauge));
    }
}

/// Copies the registered gauges into `gauges` and `pulled`.
pub(crate) fn registered(gauges: &mut Vec<&'static Gauge>, pulled: &mut Vec<Arc<PulledGauge>>) {
    gauges.extend(lock(&GAUGES).iter().copied());
    pulled.extend(lock(&PULLED).iter().cloned());
}
