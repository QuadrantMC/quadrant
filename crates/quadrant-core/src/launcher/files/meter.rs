//! How far the downloads that run side by side are.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use super::{FileJob, OnTransfer};
use crate::models::Transfer;

/// Adds up what the downloads that run side by side have received.
pub(super) struct Meter<'a> {
    report: OnTransfer<'a>,
    files: u64,
    bytes: u64,
    files_done: AtomicU64,
    bytes_done: AtomicU64,
    reported: Mutex<Option<Instant>>,
}

impl<'a> Meter<'a> {
    pub fn new(jobs: &[FileJob], report: OnTransfer<'a>) -> Self {
        let meter = Self {
            report,
            files: jobs.len() as u64,
            bytes: jobs.iter().filter_map(|job| job.size).sum(),
            files_done: AtomicU64::new(0),
            bytes_done: AtomicU64::new(0),
            reported: Mutex::new(None),
        };
        meter.tell(true);
        meter
    }

    fn file_done(&self) {
        let done = self.files_done.fetch_add(1, Ordering::Relaxed) + 1;
        self.tell(done == self.files);
    }

    fn tell(&self, always: bool) {
        const PAUSE: Duration = Duration::from_millis(50);
        let mut reported = self
            .reported
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !always && reported.is_some_and(|reported| reported.elapsed() < PAUSE) {
            return;
        }
        *reported = Some(Instant::now());
        (self.report)(Transfer {
            files_done: self.files_done.load(Ordering::Relaxed),
            files: self.files,
            bytes_done: self.bytes_done.load(Ordering::Relaxed).min(self.bytes),
            bytes: self.bytes,
        });
    }
}

/// The bytes of one download in the meter. A download that starts over or
/// fails takes them out again.
pub(super) struct Counted<'a, 'b> {
    meter: &'a Meter<'b>,
    bytes: u64,
    kept: bool,
}

impl<'a, 'b> Counted<'a, 'b> {
    pub fn new(meter: &'a Meter<'b>) -> Self {
        Self {
            meter,
            bytes: 0,
            kept: false,
        }
    }

    /// The file is there.
    pub fn keep(mut self) {
        self.kept = true;
        self.meter.file_done();
    }

    pub fn set(&mut self, bytes: u64) {
        let done = &self.meter.bytes_done;
        if bytes >= self.bytes {
            done.fetch_add(bytes - self.bytes, Ordering::Relaxed);
        } else {
            done.fetch_sub(self.bytes - bytes, Ordering::Relaxed);
        }
        self.bytes = bytes;
        self.meter.tell(false);
    }
}

impl Drop for Counted<'_, '_> {
    fn drop(&mut self) {
        if !self.kept {
            self.meter
                .bytes_done
                .fetch_sub(self.bytes, Ordering::Relaxed);
        }
    }
}
