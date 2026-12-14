//! The job queue (src/jobmanager.ts): download and generate jobs. A new job starts at once when nothing
//! runs; when a job is done it leaves the queue and the first one left starts.
//! Jobs live in memory: a restart empties the queue.

use crate::downloader::{Downloader, RunEnd};
use crate::generator::Generator;
use crate::io::Io;
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

/// One entry of `/job/list`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobsList {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
    #[serde(rename = "mapID")]
    pub map_id: String,
    pub running: bool,
}

/// What a job does.
#[derive(Clone)]
pub enum Work {
    Download(Arc<Downloader>),
    Generate(Arc<Generator>),
}

impl Work {
    fn kind(&self) -> &'static str {
        match self {
            Work::Download(_) => "download",
            Work::Generate(_) => "generate",
        }
    }

    fn map_id(&self) -> &str {
        match self {
            Work::Download(work) => work.map_id(),
            Work::Generate(work) => work.map_id(),
        }
    }

    async fn run(self, stop: CancellationToken, io: Arc<Io>, id: String) -> RunEnd {
        match self {
            Work::Download(work) => work.run(stop, io, id).await,
            Work::Generate(work) => work.run(stop, io, id).await,
        }
    }
}

impl From<Downloader> for Work {
    fn from(work: Downloader) -> Self {
        Work::Download(Arc::new(work))
    }
}

impl From<Generator> for Work {
    fn from(work: Generator) -> Self {
        Work::Generate(Arc::new(work))
    }
}

struct Job {
    id: String,
    work: Work,
    /// Cancels the current run; `None` while stopped.
    run: Option<CancellationToken>,
}

pub struct JobManager {
    jobs: Mutex<Vec<Job>>,
    io: Arc<Io>,
}

impl JobManager {
    pub fn new(io: Arc<Io>) -> Self {
        Self {
            jobs: Mutex::new(Vec::new()),
            io,
        }
    }

    /// Queues the job; starts it when no other runs. Answers its ID.
    pub fn add(self: &Arc<Self>, work: impl Into<Work>) -> String {
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            bytes = fastrand::u128(..).to_le_bytes();
        }
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let idle = {
            let mut jobs = self.lock();
            jobs.push(Job {
                id: id.clone(),
                work: work.into(),
                run: None,
            });
            jobs.iter().all(|job| job.run.is_none())
        };
        if idle {
            self.start(&id);
        }
        id
    }

    /// `false` when there is no such job. Starting a running job changes nothing.
    pub fn start(self: &Arc<Self>, id: &str) -> bool {
        let (work, stop) = {
            let mut jobs = self.lock();
            let Some(job) = jobs.iter_mut().find(|job| job.id == id) else {
                return false;
            };
            if job.run.is_some() {
                return true;
            }
            let stop = CancellationToken::new();
            job.run = Some(stop.clone());
            (job.work.clone(), stop)
        };
        let manager = self.clone();
        let id = id.to_owned();
        tokio::spawn(async move {
            manager.io.send_job_start(&id).await;
            let end = work.run(stop, manager.io.clone(), id.clone()).await;
            if end == RunEnd::Done {
                manager.finished(&id).await;
            }
        });
        true
    }

    /// `false` when there is no such job.
    pub fn stop(&self, id: &str) -> bool {
        let mut jobs = self.lock();
        let Some(job) = jobs.iter_mut().find(|job| job.id == id) else {
            return false;
        };
        if let Some(run) = job.run.take() {
            run.cancel();
        }
        true
    }

    /// Stops the job and removes it; `false` when there is no such job.
    pub fn delete(&self, id: &str) -> bool {
        let mut jobs = self.lock();
        let Some(index) = jobs.iter().position(|job| job.id == id) else {
            return false;
        };
        if let Some(run) = jobs.remove(index).run {
            run.cancel();
        }
        true
    }

    /// Moves the job one place up; `false` when it is first or missing.
    pub fn up(&self, id: &str) -> bool {
        let mut jobs = self.lock();
        match jobs.iter().position(|job| job.id == id) {
            Some(index) if index > 0 => {
                jobs.swap(index, index - 1);
                true
            }
            _ => false,
        }
    }

    /// Moves the job one place down; `false` when it is last or missing.
    pub fn down(&self, id: &str) -> bool {
        let mut jobs = self.lock();
        match jobs.iter().position(|job| job.id == id) {
            Some(index) if index + 1 < jobs.len() => {
                jobs.swap(index, index + 1);
                true
            }
            _ => false,
        }
    }

    pub fn list(&self) -> Vec<JobsList> {
        self.lock()
            .iter()
            .map(|job| JobsList {
                id: job.id.clone(),
                kind: job.work.kind(),
                map_id: job.work.map_id().to_owned(),
                running: job.run.is_some(),
            })
            .collect()
    }

    /// A job did all its tiles: it leaves the queue and the next one starts.
    async fn finished(self: &Arc<Self>, id: &str) {
        let next = {
            let mut jobs = self.lock();
            jobs.retain(|job| job.id != id);
            let idle = jobs.iter().all(|job| job.run.is_none());
            jobs.first().filter(|_| idle).map(|job| job.id.clone())
        };
        self.io.send_job_end(id).await;
        if let Some(next) = next {
            self.start(&next);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Job>> {
        self.jobs.lock().expect("jobs lock")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::downloader::tests::{no_views, order, test_map};
    use crate::downloader::{JobNetwork, Refresh};
    use crate::statistics::Statistics;
    use std::time::Duration;

    fn ids(manager: &JobManager) -> Vec<(String, bool)> {
        manager
            .list()
            .into_iter()
            .map(|job| (job.id, job.running))
            .collect()
    }

    async fn wait_until(what: impl Fn() -> bool) {
        for _ in 0..200 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out");
    }

    #[tokio::test]
    async fn jobs_run_one_after_another_and_leave_when_done() {
        let t = test_map().await;
        let stat = Arc::new(Statistics::default());
        let manager = Arc::new(JobManager::new(Arc::new(Io::default())));
        let mut slow = order(Refresh::Never);
        slow.network = Some(JobNetwork {
            delay: 60_000,
            ..JobNetwork::default()
        });
        let first =
            manager.add(Downloader::new(slow, t.map.clone(), 1, stat.clone(), no_views()).unwrap());
        let second = manager.add(
            Downloader::new(order(Refresh::Always), t.map.clone(), 1, stat, no_views()).unwrap(),
        );
        assert_eq!(
            ids(&manager),
            [(first.clone(), true), (second.clone(), false)]
        );

        assert!(manager.down(&first));
        assert!(!manager.down(&first));
        assert!(manager.up(&first));
        assert!(!manager.up(&first));

        // Removing the slow job leaves the other stopped, as the old server did;
        // it runs once started and leaves the queue when done.
        assert!(manager.delete(&first));
        assert!(!manager.delete(&first));
        assert_eq!(ids(&manager), [(second.clone(), false)]);
        assert!(manager.start(&second));
        wait_until(|| manager.list().is_empty()).await;
        assert!(!manager.start(&second));
    }

    #[tokio::test]
    async fn the_next_job_starts_when_one_is_done() {
        let t = test_map().await;
        let stat = Arc::new(Statistics::default());
        let manager = Arc::new(JobManager::new(Arc::new(Io::default())));
        let first = manager.add(
            Downloader::new(
                order(Refresh::Always),
                t.map.clone(),
                1,
                stat.clone(),
                no_views(),
            )
            .unwrap(),
        );
        assert!(manager.stop(&first));
        let second = manager.add(
            Downloader::new(order(Refresh::Always), t.map.clone(), 1, stat, no_views()).unwrap(),
        );
        // Nothing ran, so the new job started.
        assert_eq!(ids(&manager), [(first, false), (second, true)]);
        // When it is done, the stopped first job starts, and leaves when done too.
        wait_until(|| manager.list().is_empty()).await;
        // 4 downloads, then the first job fetches again the 2 tiles with an
        // image; the 2 the source lacks stay as they are.
        assert_eq!(t.requests.load(std::sync::atomic::Ordering::Relaxed), 6);
    }
}
