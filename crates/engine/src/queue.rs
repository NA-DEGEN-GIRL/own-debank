use odb_core::Address;
use std::time::{Duration, Instant};

/// Account and index of the source.
pub type Key = (Address, usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Job {
    /// Tell the UI, off the caller's thread.
    Notify,
    Prices { attempt: usize },
    Fetch { key: Key, attempt: usize },
}

pub enum Pick {
    Run(Job),
    /// Only delayed jobs are left.
    Wait(Duration),
    /// Nothing, or only jobs that a busy worker will take over.
    Idle,
}

struct Item {
    job: Job,
    /// Lower first.
    rank: (u8, u64),
    ready: Instant,
}
#[derive(Default)]
pub struct Queue {
    items: Vec<Item>,
    /// Source index of each running fetch.
    running: Vec<usize>,
}
impl Queue {
    pub fn push(&mut self, job: Job, rank: (u8, u64), delay: Duration) {
        self.items.push(Item { job, rank, ready: Instant::now() + delay });
    }
    /// `most`: how many fetches of a source may run at once. One throttled host must not occupy every worker.
    pub fn pick(&mut self, most: impl Fn(usize) -> usize) -> Pick {
        let now = Instant::now();
        let free = |j: &Job| match j {
            Job::Fetch { key, .. } => self.running.iter().filter(|s| **s == key.1).count() < most(key.1),
            _ => true,
        };
        let best = self.items.iter().enumerate().filter(|(_, i)| i.ready <= now && free(&i.job)).min_by_key(|(n, i)| (i.rank, *n));
        if let Some((n, _)) = best {
            let job = self.items.remove(n).job;
            if let Job::Fetch { key, .. } = job {
                self.running.push(key.1);
            }
            return Pick::Run(job);
        }
        self.items.iter().filter(|i| i.ready > now).map(|i| i.ready - now).min().map_or(Pick::Idle, Pick::Wait)
    }
    /// A fetch of this source is over.
    pub fn release(&mut self, source: usize) {
        if let Some(i) = self.running.iter().position(|s| *s == source) {
            self.running.swap_remove(i);
        }
    }
    /// Drops waiting fetches.
    pub fn drop_fetches(&mut self, unwanted: impl Fn(Key) -> bool) {
        self.items.retain(|i| !matches!(i.job, Job::Fetch { key, .. } if unwanted(key)));
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn clear(&mut self) {
        self.items.clear();
    }
}
