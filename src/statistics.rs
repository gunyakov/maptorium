//! Download counters shown in the UI status bar (src/statistics.ts).

use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct Statistics {
    pub download: AtomicU64,
    pub error: AtomicU64,
    pub empty: AtomicU64,
    pub size: AtomicU64,
    pub skip: AtomicU64,
    pub queue: AtomicU64,
}

/// The counters at one moment, as the UI reads them.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stat {
    pub download: u64,
    pub error: u64,
    pub empty: u64,
    pub size: u64,
    pub skip: u64,
    pub queue: u64,
}

impl Statistics {
    pub fn add(counter: &AtomicU64, value: u64) {
        counter.fetch_add(value, Ordering::Relaxed);
    }

    pub fn sub(counter: &AtomicU64, value: u64) {
        counter.fetch_sub(value, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Stat {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        Stat {
            download: read(&self.download),
            error: read(&self.error),
            empty: read(&self.empty),
            size: read(&self.size),
            skip: read(&self.skip),
            queue: read(&self.queue),
        }
    }

    /// Counts a tile request in the queue until the guard is dropped.
    pub fn queued(&self) -> QueueGuard<'_> {
        self.queue.fetch_add(1, Ordering::Relaxed);
        QueueGuard(&self.queue)
    }
}

pub struct QueueGuard<'a>(&'a AtomicU64);

impl Drop for QueueGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_counts_only_while_the_request_runs() {
        let stat = Statistics::default();
        {
            let _guard = stat.queued();
            assert_eq!(stat.snapshot().queue, 1);
        }
        assert_eq!(stat.snapshot().queue, 0);
    }
}
