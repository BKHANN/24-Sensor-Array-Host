//! 串口采集、协议解析和持久化。
//!
//! Only the worker touches the serial connection. CSV writes and synchronisation
//! run on a second thread. A Sample means received, a Saved means persisted.
//! Stop and Close are asynchronous. Use shutdown to finish outstanding writes
//! and join both threads before exiting.

pub mod clock;
mod csv;
pub mod exchange;
mod mailbox;
mod protocol;
mod recorder;
pub mod session;
pub mod sim;
mod transport;
mod worker;

pub use protocol::format_values;
pub use transport::{Connection, Serial, Transport};
pub use worker::Worker;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// First future grid point, skipping complete periods missed during I/O or
/// suspension. Both clocks use periods of at most 300 seconds.
fn next_after(anchor: Instant, now: Instant, period: Duration) -> Instant {
    let phase = now.saturating_duration_since(anchor).as_nanos() % period.as_nanos();
    now.max(anchor) + (period - Duration::from_nanos(phase as u64))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Refresh,
    Open {
        port: String,
        baud: u32,
    },
    /// `directory` is the output directory, including the output_data component.
    Start {
        directory: PathBuf,
        name: String,
    },
    /// Applies to both the current and future sessions. The default is 60 s.
    SetSaveInterval(Duration),
    Stop,
    Close,
    Shutdown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Ports(Vec<String>),
    Opened {
        port: String,
        baud: u32,
    },
    Started(PathBuf),
    /// After the first good frame a bad frame supplies zeroes and a warning.
    Sample {
        values: Vec<f64>,
        warning: Option<String>,
    },
    /// Historical samples omitted only from the display backlog. Include
    /// these in the current session's count. CSV submission is independent.
    DisplayGap {
        rows: u64,
    },
    Warning(String),
    /// Cumulative data rows in this file, excluding the header.
    Saved {
        path: PathBuf,
        rows: u64,
    },
    /// End of the session, including any save attempts. Only Saved confirms I/O.
    Stopped,
    Closed,
    Error(String),
}

#[cfg(test)]
fn test_directory() -> tempfile::TempDir {
    // Keep test files inside Cargo's build tree on both supported hosts.
    let binary = std::env::current_exe().unwrap();
    tempfile::tempdir_in(binary.parent().unwrap()).unwrap()
}
