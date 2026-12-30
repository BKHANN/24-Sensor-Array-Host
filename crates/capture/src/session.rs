//! The coordinator owns this state. A port receives only a cancellation
//! token and absolute deadlines; no clock, protocol or file I/O runs here.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Stop {
    Requested,
    Completed,
    SleepInterrupted,
    StorageFailure,
    DeviceFailure,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum PowerEvent {
    DisplayOff,
    DisplayOn,
    /// The platform has established an actual system sleep, not just UI inactivity.
    ResumedFromSleep,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Completion {
    Devices,
    Archive,
}

/// G is the platform's RAII sleep inhibitor or a test stand-in. Acquisition
/// failure is recorded as a warning and never prompts or delays start.
pub struct Session<G> {
    origin: Duration,
    cancel: Cancellation,
    inhibitor: Option<G>,
    warning: Option<String>,
    stop: Option<Stop>,
    devices_done: bool,
    archive_done: bool,
}

impl<G> Session<G> {
    pub fn start(origin: Duration, linked: bool, inhibitor: Result<G, String>) -> Self {
        let (inhibitor, warning) = match inhibitor {
            Ok(guard) => (Some(guard), None),
            Err(warning) => (None, Some(warning)),
        };
        Self {
            origin,
            cancel: Cancellation(Arc::new(AtomicBool::new(false))),
            inhibitor,
            warning,
            stop: None,
            devices_done: !linked,
            archive_done: false,
        }
    }
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }
    pub fn token(&self) -> Cancellation {
        self.cancel.clone()
    }
    pub fn stop_reason(&self) -> Option<Stop> {
        self.stop
    }

    /// The first attempt of either query and all retries share this same interval.
    pub fn period(&self, second: u64) -> Option<std::ops::Range<Duration>> {
        if self.stop.is_some() {
            return None;
        }
        let start = self.origin.checked_add(Duration::from_secs(second))?;
        Some(start..start.checked_add(Duration::from_secs(1))?)
    }

    /// True once, when the session first changes to interrupted. The caller can
    /// use this edge to notify even when the display isn't consuming snapshots.
    pub fn power(&mut self, source: &Cancellation, event: PowerEvent) -> bool {
        Arc::ptr_eq(&source.0, &self.cancel.0)
            && event == PowerEvent::ResumedFromSleep
            && self.stop(Stop::SleepInterrupted)
    }

    pub fn stop(&mut self, reason: Stop) -> bool {
        if self.stop.is_some() {
            return false;
        }
        self.stop = Some(reason);
        self.cancel.0.store(true, Ordering::Release);
        true
    }

    /// Report a final outcome (including failure), not a periodic flush.
    /// Both tasks can finish in either order. Release the guard exactly once.
    pub fn finished(&mut self, task: Completion) {
        if self.stop.is_none() {
            return;
        }
        match task {
            Completion::Devices => self.devices_done = true,
            Completion::Archive => self.archive_done = true,
        }
        if self.devices_done && self.archive_done {
            // Drop the guard immediately, even if a result window stays open.
            self.inhibitor = None;
        }
    }
}

impl<G> Drop for Session<G> {
    fn drop(&mut self) {
        self.cancel.0.store(true, Ordering::Release);
    }
}
