use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, timeout_at};

#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub window: Duration,
    pub max_wait: Duration,
    pub gap: Duration,
}

#[derive(Clone)]
pub struct Scheduler {
    timing: Timing,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
struct Shared {
    batches_started: usize,
    open: Option<OpenBatch>,
}

struct OpenBatch {
    number: usize,
    joined: usize,
    events: UnboundedSender<Event>,
}

enum Event {
    Joined(Entry),
    Ready {
        id: usize,
        release: oneshot::Sender<()>,
    },
    Left {
        id: usize,
    },
}

struct Entry {
    id: usize,
    label: String,
    hold: bool,
    release: Option<oneshot::Sender<()>>,
}

pub struct Ticket {
    id: usize,
    batch: usize,
    label: String,
    events: UnboundedSender<Event>,
}

struct Batch {
    number: usize,
    timing: Timing,
    shared: Arc<Mutex<Shared>>,
    events: UnboundedReceiver<Event>,
    entries: Vec<Entry>,
}

impl Scheduler {
    pub fn new(timing: Timing) -> Self {
        Self {
            timing,
            shared: Arc::default(),
        }
    }

    pub fn join(&self, label: String, hold: bool) -> Ticket {
        let mut shared = lock(&self.shared);
        let Shared {
            batches_started,
            open,
        } = &mut *shared;
        let batch = open.get_or_insert_with(|| {
            *batches_started += 1;
            self.start_batch(*batches_started)
        });

        batch.joined += 1;
        let ticket = Ticket {
            id: batch.joined,
            batch: batch.number,
            label: label.clone(),
            events: batch.events.clone(),
        };
        tracing::info!("batch {}: arrived #{} {label}", ticket.batch, ticket.id);

        let entry = Entry {
            id: ticket.id,
            label,
            hold,
            release: None,
        };
        let _ = batch.events.send(Event::Joined(entry));
        ticket
    }

    fn start_batch(&self, number: usize) -> OpenBatch {
        let (sender, receiver) = mpsc::unbounded_channel();
        let batch = Batch {
            number,
            timing: self.timing,
            shared: Arc::clone(&self.shared),
            events: receiver,
            entries: Vec::new(),
        };
        tokio::spawn(batch.run());

        OpenBatch {
            number,
            joined: 0,
            events: sender,
        }
    }
}

impl Ticket {
    pub async fn wait_for_turn(self) {
        let (release, released) = oneshot::channel();
        let _ = self.events.send(Event::Ready {
            id: self.id,
            release,
        });

        if released.await.is_err() {
            tracing::info!(
                "batch {}: released late #{} {}",
                self.batch,
                self.id,
                self.label
            );
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Left { id: self.id });
    }
}

impl Batch {
    async fn run(mut self) {
        self.collect().await;
        self.wait_until_ready().await;
        self.release().await;
    }

    async fn collect(&mut self) {
        let force_close_at = Instant::now() + self.timing.max_wait;
        let mut idle_at = Instant::now() + self.timing.window;

        loop {
            let close_at = idle_at.min(force_close_at);
            if let Ok(Some(event)) = timeout_at(close_at, self.events.recv()).await {
                if matches!(event, Event::Joined(_)) {
                    idle_at = Instant::now() + self.timing.window;
                }
                self.apply(event);
            } else if self.close(force_close_at) {
                return;
            }
        }
    }

    fn close(&self, force_close_at: Instant) -> bool {
        let mut shared = lock(&self.shared);
        let can_close = self.events.is_empty() || Instant::now() >= force_close_at;
        if can_close {
            shared.open = None;
        }
        can_close
    }

    async fn wait_until_ready(&mut self) {
        let deadline = Instant::now() + self.timing.max_wait;

        while !self.events.is_empty() || self.entries.iter().any(|entry| entry.release.is_none()) {
            match timeout_at(deadline, self.events.recv()).await {
                Ok(Some(event)) => self.apply(event),
                _ => break,
            }
        }

        self.events.close();
        while let Ok(event) = self.events.try_recv() {
            self.apply(event);
        }
    }

    async fn release(self) {
        let mut released_any = false;

        for entry in release_order(self.entries) {
            let Some(release) = entry.release else {
                tracing::warn!(
                    "batch {}: no response after {} ms, continuing without #{} {}",
                    self.number,
                    self.timing.max_wait.as_millis(),
                    entry.id,
                    entry.label
                );
                continue;
            };

            if release.is_closed() {
                continue;
            }
            if released_any {
                sleep(self.timing.gap).await;
            }
            if release.send(()).is_ok() {
                released_any = true;
                let note = if entry.hold { " (held)" } else { "" };
                tracing::info!(
                    "batch {}: released #{} {}{note}",
                    self.number,
                    entry.id,
                    entry.label
                );
            }
        }
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Joined(entry) => self.entries.push(entry),
            Event::Ready { id, release } => {
                if let Some(entry) = self.entries.iter_mut().find(|entry| entry.id == id) {
                    entry.release = Some(release);
                }
            }
            Event::Left { id } => {
                if let Some(index) = self.entries.iter().position(|entry| entry.id == id) {
                    let entry = self.entries.remove(index);
                    tracing::info!("batch {}: removed #{id} {}", self.number, entry.label);
                }
            }
        }
    }
}

fn release_order(entries: Vec<Entry>) -> impl Iterator<Item = Entry> {
    let (held, free): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| entry.hold);
    free.into_iter().chain(held)
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared
        .lock()
        .expect("scheduler lock should not be poisoned")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMING: Timing = Timing {
        window: Duration::from_millis(400),
        max_wait: Duration::from_millis(5000),
        gap: Duration::from_millis(30),
    };

    struct Recorder {
        scheduler: Scheduler,
        started_at: Instant,
        releases: Arc<Mutex<Vec<(&'static str, u128)>>>,
    }

    impl Recorder {
        fn new() -> Self {
            Self {
                scheduler: Scheduler::new(TIMING),
                started_at: Instant::now(),
                releases: Arc::default(),
            }
        }

        fn request(
            &self,
            name: &'static str,
            hold: bool,
            ready_after: u64,
        ) -> tokio::task::JoinHandle<()> {
            let ticket = self.scheduler.join(name.to_string(), hold);
            let releases = Arc::clone(&self.releases);
            let started_at = self.started_at;
            tokio::spawn(async move {
                sleep(Duration::from_millis(ready_after)).await;
                ticket.wait_for_turn().await;
                let elapsed = started_at.elapsed().as_millis();
                releases.lock().unwrap().push((name, elapsed));
            })
        }

        async fn finish(self) -> Vec<(&'static str, u128)> {
            sleep(Duration::from_secs(60)).await;
            self.releases.lock().unwrap().clone()
        }
    }

    fn names(releases: &[(&'static str, u128)]) -> Vec<&'static str> {
        releases.iter().map(|(name, _)| *name).collect()
    }

    fn assert_released_at(releases: &[(&'static str, u128)], name: &str, expected: u128) {
        let (_, actual) = releases
            .iter()
            .find(|(released, _)| *released == name)
            .expect("response should be released");
        assert!(
            (expected..=expected + 5).contains(actual),
            "{name} was released at {actual} ms, expected {expected} ms"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn releases_in_arrival_order_without_holds() {
        let recorder = Recorder::new();
        recorder.request("first", false, 300);
        recorder.request("second", false, 200);
        recorder.request("third", false, 100);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["first", "second", "third"]);
    }

    #[tokio::test(start_paused = true)]
    async fn releases_held_responses_last_in_arrival_order() {
        let recorder = Recorder::new();
        recorder.request("held-a", true, 0);
        recorder.request("free-a", false, 0);
        recorder.request("held-b", true, 0);
        recorder.request("free-b", false, 0);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["free-a", "free-b", "held-a", "held-b"]);
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_window_and_gap() {
        let recorder = Recorder::new();
        recorder.request("first", false, 0);
        recorder.request("second", false, 0);
        recorder.request("third", false, 0);

        let releases = recorder.finish().await;
        assert_released_at(&releases, "first", 400);
        assert_released_at(&releases, "second", 430);
        assert_released_at(&releases, "third", 460);
    }

    #[tokio::test(start_paused = true)]
    async fn new_request_extends_the_window() {
        let recorder = Recorder::new();
        recorder.request("held", true, 0);
        sleep(Duration::from_millis(300)).await;
        recorder.request("free", false, 0);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["free", "held"]);
        assert_released_at(&releases, "free", 700);
    }

    #[tokio::test(start_paused = true)]
    async fn request_after_the_window_starts_a_new_batch() {
        let recorder = Recorder::new();
        recorder.request("held", true, 0);
        sleep(Duration::from_millis(500)).await;
        recorder.request("free", false, 0);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["held", "free"]);
    }

    #[tokio::test(start_paused = true)]
    async fn constant_traffic_cannot_keep_a_batch_open() {
        let recorder = Recorder::new();
        recorder.request("first", false, 0);
        for _ in 0..100 {
            sleep(Duration::from_millis(100)).await;
            recorder.request("poll", false, 0);
        }

        let releases = recorder.finish().await;
        assert_eq!(releases.len(), 101);
        assert_released_at(&releases, "first", 5000);
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_slow_response_before_releasing() {
        let recorder = Recorder::new();
        recorder.request("slow", false, 2000);
        recorder.request("fast", false, 0);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["slow", "fast"]);
        assert_released_at(&releases, "slow", 2000);
    }

    #[tokio::test(start_paused = true)]
    async fn max_wait_releases_ready_responses_and_forwards_late_one() {
        let recorder = Recorder::new();
        recorder.request("late", false, 9000);
        recorder.request("held", true, 0);
        recorder.request("free", false, 0);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["free", "held", "late"]);
        assert_released_at(&releases, "free", 5400);
        assert_released_at(&releases, "held", 5430);
        assert_released_at(&releases, "late", 9000);
    }

    #[tokio::test(start_paused = true)]
    async fn late_response_is_not_delayed_by_remaining_releases() {
        let recorder = Recorder::new();
        recorder.request("first", false, 0);
        recorder.request("second", false, 0);
        recorder.request("late", false, 5410);

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["first", "late", "second"]);
        assert_released_at(&releases, "late", 5410);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelled_request_does_not_block_the_batch() {
        let recorder = Recorder::new();
        let cancelled = recorder.request("cancelled", false, 50_000);
        recorder.request("kept", false, 0);
        sleep(Duration::from_millis(1000)).await;
        cancelled.abort();

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["kept"]);
        assert_released_at(&releases, "kept", 1000);
    }

    #[tokio::test(start_paused = true)]
    async fn request_cancelled_while_waiting_for_its_turn_is_skipped() {
        let recorder = Recorder::new();
        recorder.request("first", false, 0);
        let cancelled = recorder.request("cancelled", false, 0);
        recorder.request("last", false, 0);
        sleep(Duration::from_millis(410)).await;
        cancelled.abort();

        let releases = recorder.finish().await;
        assert_eq!(names(&releases), ["first", "last"]);
    }
}
