use std::{
    collections::HashMap,
    error::Error,
    fmt,
    future::Future,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard},
};

use tokio::sync::Notify;

const DEFAULT_CAPACITY: usize = 128;

type SharedResult<V> = Result<V, Arc<anyhow::Error>>;

/// Shares overlapping reads without retaining a cache or spawning detached work.
///
/// Each caller supplies its own unpolled future. If the executing caller is
/// cancelled or panics, a surviving waiter takes over with its own future.
pub(crate) struct InFlight<K, V> {
    flights: Mutex<HashMap<K, Entry<V>>>,
    capacity: usize,
}

impl<K, V> Default for InFlight<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> InFlight<K, V> {
    pub(crate) fn new() -> Self {
        Self {
            flights: Mutex::new(HashMap::new()),
            capacity: DEFAULT_CAPACITY,
        }
    }
}

impl<K: Eq + Hash + Clone, V: Clone> InFlight<K, V> {
    pub(crate) async fn run(
        &self,
        key: K,
        future: impl Future<Output = anyhow::Result<V>>,
    ) -> anyhow::Result<V> {
        let participant = {
            let mut flights = lock(&self.flights);
            let flight = if let Some(entry) = flights.get_mut(&key) {
                entry.participants += 1;
                Arc::clone(&entry.flight)
            } else {
                anyhow::ensure!(flights.len() < self.capacity, "库洛查询繁忙，请稍后重试");
                let flight = Arc::new(Flight {
                    state: Mutex::new(State::Idle),
                    changed: Notify::new(),
                });
                flights.insert(
                    key.clone(),
                    Entry {
                        flight: Arc::clone(&flight),
                        participants: 1,
                    },
                );
                flight
            };
            Participant {
                owner: Some(self),
                key,
                flight,
            }
        };
        let flight = participant.flight.as_ref();
        let mut future = Some(future);

        loop {
            // Register before inspecting state so neither completion nor a
            // cancelled leader can leave a waiter missing its notification.
            let changed = flight.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let turn = {
                let mut state = lock(&flight.state);
                match &*state {
                    State::Idle => {
                        *state = State::Running;
                        Turn::Lead
                    }
                    State::Running => Turn::Wait,
                    State::Complete(result) => Turn::Complete(result.clone()),
                }
            };

            match turn {
                Turn::Wait => changed.await,
                Turn::Complete(result) => return owned_result(result),
                Turn::Lead => {
                    let mut leader = Leader {
                        flight,
                        active: true,
                    };
                    let result = future
                        .take()
                        .expect("a caller executes its future at most once")
                        .await
                        .map_err(Arc::new);
                    *lock(&flight.state) = State::Complete(result.clone());
                    leader.active = false;
                    {
                        let mut flights = lock(&self.flights);
                        if flights
                            .get(&participant.key)
                            .is_some_and(|entry| Arc::ptr_eq(&entry.flight, &participant.flight))
                        {
                            flights.remove(&participant.key);
                        }
                    }
                    flight.changed.notify_waiters();
                    return owned_result(result);
                }
            }
        }
    }
}

struct Entry<V> {
    flight: Arc<Flight<V>>,
    // Acquired and released under the map lock, independently of Arc drops.
    participants: usize,
}

struct Flight<V> {
    state: Mutex<State<V>>,
    changed: Notify,
}

enum State<V> {
    Idle,
    Running,
    Complete(SharedResult<V>),
}

enum Turn<V> {
    Lead,
    Wait,
    Complete(SharedResult<V>),
}

struct Participant<'a, K: Eq + Hash, V> {
    owner: Option<&'a InFlight<K, V>>,
    key: K,
    flight: Arc<Flight<V>>,
}

impl<K: Eq + Hash, V> Participant<'_, K, V> {
    fn detach(&mut self) {
        let Some(owner) = self.owner.take() else {
            return;
        };
        let mut flights = lock(&owner.flights);
        let remove = match flights.get_mut(&self.key) {
            Some(entry) if Arc::ptr_eq(&entry.flight, &self.flight) => {
                entry.participants -= 1;
                entry.participants == 0
            }
            _ => false,
        };
        if remove {
            flights.remove(&self.key);
        }
    }
}

impl<K: Eq + Hash, V> Drop for Participant<'_, K, V> {
    fn drop(&mut self) {
        self.detach();
    }
}

struct Leader<'a, V> {
    flight: &'a Flight<V>,
    active: bool,
}

impl<V> Drop for Leader<'_, V> {
    fn drop(&mut self) {
        if self.active {
            *lock(&self.flight.state) = State::Idle;
            self.flight.changed.notify_waiters();
        }
    }
}

// anyhow::Error is not Clone. Keep a shared error for overlapping callers while
// preserving its message and source chain in their owned errors.
#[derive(Debug)]
struct SharedFailure(Arc<anyhow::Error>);

impl fmt::Display for SharedFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.0.as_ref(), f)
    }
}

impl Error for SharedFailure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}

fn owned_result<V>(result: SharedResult<V>) -> anyhow::Result<V> {
    result.map_err(|error| {
        // anyhow's direct downcast cannot see through an arbitrary shared
        // std::error wrapper. Restore the proven, payload-free local control
        // type for every reader; never infer access restrictions from text.
        if let Some(limited) = error.downcast_ref::<super::client::KuroAccessLimited>() {
            anyhow::Error::new(*limited)
        } else {
            anyhow::Error::new(SharedFailure(error))
        }
    })
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        pin::Pin,
        sync::atomic::{AtomicUsize, Ordering},
        task::{Context, Waker},
    };
    use tokio::sync::oneshot;

    fn assert_pending<F: Future>(future: Pin<&mut F>) {
        let mut context = Context::from_waker(Waker::noop());
        assert!(future.poll(&mut context).is_pending());
    }

    #[test]
    fn concurrent_cancellation_releases_capacity_before_participant_arcs_drop() {
        let reads = InFlight::<_, u8>::new();
        let flight = Arc::new(Flight {
            state: Mutex::new(State::Idle),
            changed: Notify::new(),
        });
        lock(&reads.flights).insert(
            "role",
            Entry {
                flight: Arc::clone(&flight),
                participants: 2,
            },
        );
        let mut first = Participant {
            owner: Some(&reads),
            key: "role",
            flight: Arc::clone(&flight),
        };
        let mut second = Participant {
            owner: Some(&reads),
            key: "role",
            flight,
        };

        // Reproduce the interleaving where both Drop bodies release the map
        // lock before either participant's Arc field is destroyed. Reference
        // counts remain three for both releases, so using strong_count here
        // would leak an idle map entry and permanently consume capacity.
        assert_eq!(Arc::strong_count(&first.flight), 3);
        first.detach();
        assert_eq!(lock(&reads.flights)["role"].participants, 1);
        assert_eq!(Arc::strong_count(&second.flight), 3);
        second.detach();
        assert!(lock(&reads.flights).is_empty());
        assert_eq!(Arc::strong_count(&second.flight), 2);
    }

    #[tokio::test]
    async fn overlapping_callers_share_one_result_without_caching_it() {
        let reads = InFlight::new();
        let calls = AtomicUsize::new(0);
        let (release, ready) = oneshot::channel();
        let mut first = Box::pin(reads.run("role", async {
            calls.fetch_add(1, Ordering::SeqCst);
            ready.await?;
            Ok(42)
        }));
        let mut second = Box::pin(reads.run("role", async {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(99)
        }));

        assert_pending(first.as_mut());
        assert_pending(second.as_mut());
        assert_eq!(lock(&reads.flights).len(), 1);
        release.send(()).unwrap();
        assert_eq!(first.await.unwrap(), 42);
        assert_eq!(second.await.unwrap(), 42);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(lock(&reads.flights).is_empty());
        assert_eq!(reads.run("role", async { Ok(99) }).await.unwrap(), 99);
    }

    #[tokio::test]
    async fn failures_are_shared_and_later_reads_can_retry() {
        let reads = InFlight::<_, usize>::new();
        let (release, ready) = oneshot::channel();
        let mut first = Box::pin(reads.run("role", async {
            ready.await?;
            Err(anyhow::anyhow!("upstream failed").context("Kuro request failed"))
        }));
        let mut second = Box::pin(reads.run("role", async { Ok(99) }));

        assert_pending(first.as_mut());
        assert_pending(second.as_mut());
        release.send(()).unwrap();
        assert_eq!(
            format!("{:#}", first.await.unwrap_err()),
            "Kuro request failed: upstream failed"
        );
        assert_eq!(
            format!("{:#}", second.await.unwrap_err()),
            "Kuro request failed: upstream failed"
        );
        assert!(lock(&reads.flights).is_empty());
        assert_eq!(reads.run("role", async { Ok(99) }).await.unwrap(), 99);
    }

    #[tokio::test]
    async fn different_keys_execute_independently() {
        let reads = InFlight::new();
        let calls = AtomicUsize::new(0);
        let (release_first, ready_first) = oneshot::channel();
        let (release_second, ready_second) = oneshot::channel();
        let mut first = Box::pin(reads.run("first", async {
            calls.fetch_add(1, Ordering::SeqCst);
            ready_first.await?;
            Ok(1)
        }));
        let mut second = Box::pin(reads.run("second", async {
            calls.fetch_add(1, Ordering::SeqCst);
            ready_second.await?;
            Ok(2)
        }));

        assert_pending(first.as_mut());
        assert_pending(second.as_mut());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        release_second.send(()).unwrap();
        assert_eq!(second.await.unwrap(), 2);
        assert_eq!(lock(&reads.flights).len(), 1);
        release_first.send(()).unwrap();
        assert_eq!(first.await.unwrap(), 1);
        assert!(lock(&reads.flights).is_empty());
    }

    #[tokio::test]
    async fn a_waiter_takes_over_when_the_leader_is_cancelled() {
        let reads = InFlight::new();
        let mut first = Box::pin(reads.run("role", std::future::pending()));
        let mut second = Box::pin(reads.run("role", async { Ok(2) }));
        let mut third = Box::pin(reads.run("role", async { Ok(3) }));

        assert_pending(first.as_mut());
        assert_pending(second.as_mut());
        assert_pending(third.as_mut());
        drop(first);
        assert_eq!(second.await.unwrap(), 2);
        assert_eq!(third.await.unwrap(), 2);
        assert!(lock(&reads.flights).is_empty());
    }

    #[tokio::test]
    async fn a_waiter_takes_over_when_the_leader_panics() {
        let reads = InFlight::new();
        let (release, ready) = oneshot::channel();
        let mut first = Box::pin(reads.run("role", async {
            ready.await.unwrap();
            panic!("failed upstream future");
            #[allow(unreachable_code)]
            Ok(1)
        }));
        let mut second = Box::pin(reads.run("role", async { Ok(2) }));

        assert_pending(first.as_mut());
        assert_pending(second.as_mut());
        release.send(()).unwrap();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut context = Context::from_waker(Waker::noop());
            let _ = first.as_mut().poll(&mut context);
        }));
        assert!(panic.is_err());
        drop(first);
        assert_eq!(second.await.unwrap(), 2);
        assert!(lock(&reads.flights).is_empty());
    }

    #[tokio::test]
    async fn capacity_is_bounded_and_released_after_cancellation_or_completion() {
        let reads = InFlight {
            capacity: 2,
            ..InFlight::new()
        };
        let mut first = Box::pin(reads.run("first", std::future::pending()));
        let mut second = Box::pin(reads.run("second", std::future::pending()));
        let mut duplicate = Box::pin(reads.run("first", async { Ok(1) }));

        assert_pending(first.as_mut());
        assert_pending(second.as_mut());
        // Joining an existing key still works when the key limit is reached.
        assert_pending(duplicate.as_mut());
        let error = reads.run("third", async { Ok(3) }).await.unwrap_err();
        assert!(error.to_string().contains("查询繁忙"));
        drop(first);
        assert_eq!(duplicate.await.unwrap(), 1);
        assert_eq!(reads.run("third", async { Ok(3) }).await.unwrap(), 3);
        assert_eq!(lock(&reads.flights).len(), 1);
        drop(second);
        assert!(lock(&reads.flights).is_empty());
    }

    #[tokio::test]
    async fn dropping_an_old_waiter_does_not_remove_a_new_flight_for_the_same_key() {
        let reads = InFlight::new();
        let (release, ready) = oneshot::channel();
        let mut first = Box::pin(reads.run("role", async {
            ready.await?;
            Ok(1)
        }));
        let mut old_waiter = Box::pin(reads.run("role", async { Ok(2) }));
        assert_pending(first.as_mut());
        assert_pending(old_waiter.as_mut());
        release.send(()).unwrap();
        assert_eq!(first.await.unwrap(), 1);

        let mut new_flight = Box::pin(reads.run("role", std::future::pending()));
        assert_pending(new_flight.as_mut());
        drop(old_waiter);
        assert_eq!(lock(&reads.flights).len(), 1);
        drop(new_flight);
        assert!(lock(&reads.flights).is_empty());
    }
}
