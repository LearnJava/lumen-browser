//! Process-global subresource prefetch cache (BUG-171, этап 1).
//!
//! The page pipeline (`parse_and_layout`) fetches external scripts, stylesheets,
//! images and fonts. Until BUG-171 those network round-trips ran synchronously on
//! the UI thread inside the `LoadEvent::LoadDone` handler, freezing the window for
//! the whole load. This cache lets the **streaming** background thread warm
//! subresource bytes (via the preload scanner) *while the HTML is still arriving*,
//! so the UI-thread consumer in `parse_and_layout` reads them instantly instead of
//! waiting on the socket.
//!
//! Design invariants:
//!
//! * **Same bytes.** A cache *hit* must return exactly the bytes the consumer would
//!   have fetched itself. Both producer (streaming thread) and consumer
//!   (`parse_and_layout`) warm/read the slot via the identical
//!   `http_client_for_subresource(...).fetch_subresource_with_content_type(url, dest)`
//!   path, so script order and the CSS cascade are unaffected. A cache *miss*
//!   degrades to the old behaviour (the consumer fetches the resource itself) —
//!   never wrong bytes. The cached [`CachedResource`] carries the response's
//!   `Content-Type` alongside the body (BUG-509) — both producer and consumer
//!   must go through this same cache for the header to be reliably available,
//!   since whichever one loses the fetch race never runs its own closure at all.
//! * **In-flight dedup.** The first caller for a URL runs the fetch and fills the
//!   slot; concurrent callers block until it finishes and share one
//!   `Arc<CachedResource>`. This prevents the streaming warm-up and the final
//!   consumer from fetching the same URL twice.
//! * **Generation-scoped.** Each navigation bumps a generation; [`PrefetchCache::reset`]
//!   clears all slots and adopts the new generation. A stale producer thread (from a
//!   superseded navigation) bypasses the cache and never pollutes the current page.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};

/// One resource fetched through the cache: body bytes plus the response's
/// `Content-Type` header value (BUG-509: the CSS "determine the fallback
/// encoding" algorithm needs the transport-layer `charset=` parameter).
/// Carried for every resource kind, not just stylesheets — the producer
/// (streaming preload scanner) and the consumer (`parse_and_layout`) must
/// share exactly one fetch regardless of which one ends up needing the
/// header, or CSS charset detection would silently see no header whenever
/// the producer wins the race (which it does, by design — see module docs).
#[derive(Debug)]
pub(crate) struct CachedResource {
    pub(crate) body: Vec<u8>,
    pub(crate) content_type: Option<String>,
}

/// Per-slot stored outcome: shared resource bytes or an error message.
///
/// Cloneable so every waiter on an in-flight slot receives the same result.
type FetchResult = Result<Arc<CachedResource>, String>;

/// One cache entry. `state` is `None` while the fetch is in flight and `Some` once
/// the first caller finished; `cv` wakes blocked waiters.
struct Slot {
    state: Mutex<Option<FetchResult>>,
    cv: Condvar,
    /// PERF-15: set once a consumer other than the filler read this slot
    /// ([`PrefetchCache::fetch`] as a waiter, [`PrefetchCache::lookup_current`]).
    /// The site memory keeps a replayed resource only if the page really took it.
    used: AtomicBool,
}

impl Slot {
    fn new() -> Self {
        Self { state: Mutex::new(None), cv: Condvar::new(), used: AtomicBool::new(false) }
    }
}

/// PERF-15: a slot reserved by [`PrefetchCache::reserve`] that its owner
/// promises to fill later, possibly on another thread.
///
/// Consumers that look the URL up in the meantime wait on it, so a reservation
/// that is never filled would hang them: dropping an unfilled one publishes an
/// error instead, and the consumer then fetches the resource itself.
pub(crate) struct Reservation {
    slot: Option<Arc<Slot>>,
}

impl Reservation {
    /// Publish the fetch result and wake every waiter.
    pub(crate) fn fill(mut self, result: Result<CachedResource, String>) {
        if let Some(slot) = self.slot.take() {
            let _ = PrefetchCache::fill(&slot, result.map(Arc::new));
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            let _ = PrefetchCache::fill(&slot, Err("prefetch reservation abandoned".to_owned()));
        }
    }
}

/// Outcome of reserving a URL's slot ([`PrefetchCache::claim`]).
enum Claim {
    /// `generation` is not the cache's current one — bypass the cache.
    Stale,
    /// This caller created the slot and must fill it.
    Filler(Arc<Slot>),
    /// Someone else owns the fetch; wait for its result.
    Waiter(Arc<Slot>),
}

/// Mutable cache contents guarded by a single lock.
struct Inner {
    /// Navigation generation these slots belong to.
    generation: u64,
    /// Resolved-absolute-URL → slot. Key must match between producer and consumer.
    slots: HashMap<String, Arc<Slot>>,
}

/// Shared, generation-scoped byte cache for page subresources. See module docs.
pub struct PrefetchCache {
    inner: Mutex<Inner>,
}

impl PrefetchCache {
    fn new() -> Self {
        Self { inner: Mutex::new(Inner { generation: 0, slots: HashMap::new() }) }
    }

    /// TEMP BUG-272 diagnostics: (entries, cached body bytes) currently held.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub fn debug_stats(&self) -> (usize, usize) {
        let inner = self.inner.lock().unwrap();
        let mut bytes = 0usize;
        for slot in inner.slots.values() {
            if let Some(Ok(resource)) = slot.state.lock().unwrap().as_ref() {
                bytes += resource.body.len();
            }
        }
        (inner.slots.len(), bytes)
    }

    /// Drop all cached entries and adopt navigation `generation`.
    ///
    /// Called on the UI thread at navigation start (before the streaming thread is
    /// spawned), so producer warm-ups and the consumer all observe the same
    /// generation for one navigation.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub fn reset(&self, generation: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.generation = generation;
        inner.slots.clear();
    }

    /// The navigation generation the cache is currently scoped to.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub fn current_generation(&self) -> u64 {
        self.inner.lock().unwrap().generation
    }

    /// Fetch `url` through the cache for navigation `generation`.
    ///
    /// The first caller for a given `(generation, url)` runs `fetch` and fills the
    /// slot; concurrent callers block until it completes and share the same
    /// `Arc<CachedResource>`. When `generation` no longer matches the cache's current
    /// generation (a newer navigation already reset it), the call bypasses the cache
    /// entirely and runs `fetch` directly — a stale producer never pollutes the
    /// current page's entries.
    ///
    /// `fetch` returns the resource on success or an error string; the error is
    /// cached too so waiters share one outcome instead of stampeding the network.
    pub fn fetch(
        &self,
        generation: u64,
        url: &str,
        fetch: impl FnOnce() -> Result<CachedResource, String>,
    ) -> FetchResult {
        match self.claim(generation, url) {
            Claim::Stale => fetch().map(Arc::new),
            // Run the (potentially slow, network-bound) fetch WITHOUT holding any
            // lock, then publish the result and wake waiters.
            Claim::Filler(slot) => Self::fill(&slot, fetch().map(Arc::new)),
            Claim::Waiter(slot) => {
                slot.used.store(true, Ordering::Relaxed);
                Self::wait(&slot)
            }
        }
    }

    /// PERF-15: reserve `url`'s slot for `generation` without fetching yet.
    ///
    /// `None` when the URL already has a slot this navigation or `generation`
    /// is superseded — nothing to do then. The caller fills the returned
    /// [`Reservation`] whenever its fetch completes; until then every consumer
    /// of the URL waits on it instead of sending its own request.
    pub(crate) fn reserve(&self, generation: u64, url: &str) -> Option<Reservation> {
        match self.claim(generation, url) {
            Claim::Filler(slot) => Some(Reservation { slot: Some(slot) }),
            Claim::Stale | Claim::Waiter(_) => None,
        }
    }

    /// PERF-15: whether a consumer of navigation `generation` read `url`'s
    /// slot and got bytes from it. `false` for a superseded generation, a URL
    /// nobody reserved, a slot only its filler touched, or a failed fetch.
    #[allow(clippy::unwrap_used)]  // тот же приём, что у соседних методов
    pub(crate) fn was_used(&self, generation: u64, url: &str) -> bool {
        let inner = self.inner.lock().unwrap();
        if inner.generation != generation {
            return false;
        }
        inner.slots.get(url).is_some_and(|slot| {
            slot.used.load(Ordering::Relaxed) && matches!(*slot.state.lock().unwrap(), Some(Ok(_)))
        })
    }

    /// BUG-1116: start filling `url`'s slot in the background, reserving the
    /// slot *before* returning.
    ///
    /// [`Self::fetch`] reserves the slot only once it runs, so a caller that
    /// spawns a thread around it leaves a window in which a consumer probing
    /// with [`Self::lookup_current`] finds no slot and goes to the network
    /// itself — the duplicate request this bug is about. Reserving here, on
    /// the caller's thread, closes that window: anything that looks the URL
    /// up afterwards waits on this fetch. A URL that already has a slot, or a
    /// superseded `generation`, spawns nothing.
    pub(crate) fn warm(
        &self,
        generation: u64,
        url: &str,
        fetch: impl FnOnce() -> Result<CachedResource, String> + Send + 'static,
    ) {
        if let Some(reservation) = self.reserve(generation, url) {
            WARM_POOL.submit(move || reservation.fill(fetch()));
        }
    }

    /// LOAD-3C: как [`Self::warm`], но вызывающему нужен и исход загрузки —
    /// таблица стилей для промежуточного кадра, например. `on_done` получает
    /// результат слота в любом случае: когда загрузку выполнила эта задача,
    /// когда URL уже занят чужим заполнителем (ждём его) и когда `generation`
    /// устарел (грузим мимо кэша, как `fetch`).
    ///
    /// Слот резервируется сразу, на потоке вызывающего (окно из `warm`: потребитель
    /// между вызовом и стартом задачи не должен уйти в сеть сам), а загрузка идёт
    /// на [`WARM_POOL`], не на новом потоке.
    pub(crate) fn warm_with(
        &self,
        generation: u64,
        url: &str,
        fetch: impl FnOnce() -> Result<CachedResource, String> + Send + 'static,
        on_done: impl FnOnce(FetchResult) + Send + 'static,
    ) {
        match self.claim(generation, url) {
            Claim::Filler(slot) => WARM_POOL.submit(move || {
                on_done(Self::fill(&slot, fetch().map(Arc::new)));
            }),
            Claim::Waiter(slot) => WARM_POOL.submit(move || {
                slot.used.store(true, Ordering::Relaxed);
                on_done(Self::wait(&slot));
            }),
            Claim::Stale => WARM_POOL.submit(move || on_done(fetch().map(Arc::new))),
        }
    }

    /// BUG-1116: the bytes of `url` if something this navigation already put
    /// it into the cache (waiting for an in-flight fetch to finish), `None`
    /// when nothing did.
    ///
    /// For consumers that deliberately do NOT fill the cache themselves —
    /// `<img>`/`@font-face`/media bodies (`subresources.rs::
    /// fetch_subresource_bytes`) are held decoded elsewhere (`IMAGE_CACHE`,
    /// the font registry), so keeping their raw bytes here for the whole
    /// navigation would only double the memory. They still read a slot a
    /// `<link rel=preload as=image|font>` hint warmed, which is what stops the
    /// hint and the real consumer from each fetching the same URL.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn lookup_current(&self, url: &str) -> Option<FetchResult> {
        let slot = Arc::clone(self.inner.lock().unwrap().slots.get(url)?);
        slot.used.store(true, Ordering::Relaxed);
        Some(Self::wait(&slot))
    }

    /// LOAD-4: the bytes of `url` if this navigation's slot is already filled —
    /// without waiting for an in-flight fetch (`lookup_current` blocks on it).
    ///
    /// `None` covers both "nobody is fetching this URL" and "the fetch is still
    /// running": the live final pass calls this to build the cascade from the
    /// sheets that have arrived, instead of blocking on the slowest `<link>`
    /// until `FETCH_READ_TIMEOUT`, and subscribes to the rest via
    /// [`Self::warm_with`] (the caller turns that into `LoadEvent::LateStylesheet`).
    /// A filled slot counts as used: those bytes went into the page.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn try_fetch_current(&self, url: &str) -> Option<FetchResult> {
        let slot = Arc::clone(self.inner.lock().unwrap().slots.get(url)?);
        let result = slot.state.lock().unwrap().clone();
        if result.is_some() {
            slot.used.store(true, Ordering::Relaxed);
        }
        result
    }

    /// Reserve `url`'s slot for `generation`: the first caller becomes the
    /// filler, later ones wait on it, a superseded generation bypasses the
    /// cache entirely.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn claim(&self, generation: u64, url: &str) -> Claim {
        let mut inner = self.inner.lock().unwrap();
        if inner.generation != generation {
            return Claim::Stale;
        }
        if let Some(existing) = inner.slots.get(url) {
            return Claim::Waiter(Arc::clone(existing));
        }
        let slot = Arc::new(Slot::new());
        inner.slots.insert(url.to_owned(), Arc::clone(&slot));
        Claim::Filler(slot)
    }

    /// Publish the filler's result and wake every waiter.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn fill(slot: &Slot, result: FetchResult) -> FetchResult {
        let mut state = slot.state.lock().unwrap();
        *state = Some(result.clone());
        slot.cv.notify_all();
        result
    }

    /// Block until the slot's filler has published its result.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn wait(slot: &Slot) -> FetchResult {
        let mut state = slot.state.lock().unwrap();
        while state.is_none() {
            state = slot.cv.wait(state).unwrap();
        }
        state.clone().unwrap()
    }

    /// Convenience for the UI-thread consumer (`parse_and_layout`): fetch using the
    /// cache's current generation.
    ///
    /// The consumer runs synchronously on the UI thread for the navigation being
    /// rendered, so the current generation is stable for the duration of the call —
    /// no newer navigation can interleave between reading the generation and the
    /// fetch.
    pub fn fetch_current(
        &self,
        url: &str,
        fetch: impl FnOnce() -> Result<CachedResource, String>,
    ) -> FetchResult {
        let generation = self.current_generation();
        self.fetch(generation, url, fetch)
    }
}

/// LOAD-3C: потолок потоков фонового прогрева. Тот же, что у `parallel_fetch`
/// (`MAX_PARALLEL_FETCHES`): работа I/O-bound, а браузерный лимит соединений на
/// хост ~6, так что больше восьми потоков не ускоряют, а лишь плодят сокеты.
pub(crate) const MAX_WARM_THREADS: usize = 8;

type WarmJob = Box<dyn FnOnce() + Send + 'static>;

struct PoolState {
    queue: VecDeque<WarmJob>,
    workers: usize,
}

/// LOAD-3C: ограниченный пул фонового прогрева `PREFETCH_CACHE`.
///
/// Раньше каждая подсказка сканера (стиль, скрипт, `preload`) получала свой
/// `std::thread::spawn`: страница с 30 скриптами поднимала 30 потоков и 30
/// одновременных соединений. Здесь работает не больше `max` потоков; очередь
/// FIFO, поток живёт, пока в очереди есть работа, и сам уходит, когда она пуста
/// (нет простаивающих потоков между навигациями).
///
/// FIFO важен для взаимной блокировки: задача-«ждун» (слот уже занят другим
/// заполнителем) стоит в очереди после задачи-заполнителя, поэтому заполнитель
/// всегда уже выполняется или закончен, и ждуны не могут занять все потоки.
pub(crate) struct WarmPool {
    max: usize,
    state: Mutex<PoolState>,
}

impl WarmPool {
    pub(crate) const fn new(max: usize) -> Self {
        Self { max, state: Mutex::new(PoolState { queue: VecDeque::new(), workers: 0 }) }
    }

    /// Поставить `job` в очередь; при необходимости поднять ещё один поток.
    #[allow(clippy::unwrap_used)]  // отравленный мьютекс очереди — паника задачи вне нашей логики
    pub(crate) fn submit(&'static self, job: impl FnOnce() + Send + 'static) {
        let mut state = self.state.lock().unwrap();
        state.queue.push_back(Box::new(job));
        if state.workers >= self.max {
            return;
        }
        state.workers += 1;
        drop(state);
        if std::thread::Builder::new()
            .name("prefetch-warm".to_owned())
            .spawn(move || self.work())
            .is_err()
        {
            // Поток не поднялся: очередь всё равно разберут уже живые воркеры,
            // а если их нет — задача вернётся в `submit` следующей подсказки.
            self.state.lock().unwrap().workers -= 1;
        }
    }

    /// Разбирать очередь, пока она не опустеет; счётчик потоков уменьшается под
    /// тем же замком, под которым `submit` его читает, — гонки «задача есть,
    /// воркера нет» не бывает.
    #[allow(clippy::unwrap_used)]  // см. `submit`
    fn work(&self) {
        loop {
            let job = {
                let mut state = self.state.lock().unwrap();
                match state.queue.pop_front() {
                    Some(job) => job,
                    None => {
                        state.workers -= 1;
                        return;
                    }
                }
            };
            // Паника одной задачи не должна убить воркер вместе с очередью.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        }
    }
}

/// Пул прогрева, общий для всех навигаций процесса.
pub(crate) static WARM_POOL: WarmPool = WarmPool::new(MAX_WARM_THREADS);

/// LOAD-5: `LUMEN_NO_IMG_POOL=1` откатывает прогрев и пул картинок к
/// прежнему поведению (поток на каждую картинку, байтовый прогрев сканера
/// выключен) — A/B-рычаг в семействе `LUMEN_NO_*` (`docs/how-to-work/automation.md`).
pub(crate) fn img_pool_disabled() -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DISABLED.get_or_init(|| std::env::var_os("LUMEN_NO_IMG_POOL").is_some_and(|v| v != "0"))
}

/// Process-global prefetch cache shared between the streaming thread and the
/// UI-thread page pipeline. Reset per navigation via [`PrefetchCache::reset`].
pub static PREFETCH_CACHE: LazyLock<PrefetchCache> = LazyLock::new(PrefetchCache::new);

/// BUG-1116: the `lumen_core::ext::SubresourceCache` glue that hands
/// `lumen-network::HttpClient::fetch_preload_cached` access to
/// [`PREFETCH_CACHE`] without `lumen-network` depending on `lumen-shell`
/// directly. A zero-sized marker — the cache itself is the process-global
/// [`PREFETCH_CACHE`], so there is nothing to store per instance.
pub(crate) struct SharedPrefetchCache;

impl lumen_core::ext::SubresourceCache for SharedPrefetchCache {
    fn generation(&self) -> u64 {
        PREFETCH_CACHE.current_generation()
    }

    fn get_or_fetch<'a>(
        &self,
        generation: u64,
        url: &str,
        fetch: lumen_core::ext::SubresourceFetch<'a>,
    ) -> Result<(Vec<u8>, Option<String>), String> {
        PREFETCH_CACHE
            .fetch(generation, url, move || {
                fetch().map(|(body, content_type)| CachedResource { body, content_type })
            })
            .map(|resource| (resource.body.clone(), resource.content_type.clone()))
    }

    fn lookup(&self, url: &str) -> Option<lumen_core::ext::SubresourceOutcome> {
        let result = PREFETCH_CACHE.lookup_current(url)?;
        Some(result.map(|resource| (resource.body.clone(), resource.content_type.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;

    fn resource(body: &[u8]) -> CachedResource {
        CachedResource { body: body.to_vec(), content_type: None }
    }

    #[test]
    fn first_caller_fills_then_hit_reuses() {
        let cache = PrefetchCache::new();
        cache.reset(1);
        let calls = AtomicUsize::new(0);

        let first = cache.fetch(1, "http://x/a.js", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(resource(b"body"))
        });
        assert_eq!(&first.unwrap().body, b"body");

        // Second call for the same URL must NOT run the closure again.
        let second = cache.fetch(1, "http://x/a.js", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(resource(b"DIFFERENT"))
        });
        assert_eq!(&second.unwrap().body, b"body");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn reset_clears_and_changes_generation() {
        let cache = PrefetchCache::new();
        cache.reset(1);
        let _ = cache.fetch(1, "http://x/a.js", || Ok(resource(b"v1")));

        cache.reset(2);
        assert_eq!(cache.current_generation(), 2);
        // Same URL under the new generation re-runs the fetch (old slot cleared).
        let after = cache.fetch(2, "http://x/a.js", || Ok(resource(b"v2")));
        assert_eq!(&after.unwrap().body, b"v2");
    }

    #[test]
    fn stale_generation_bypasses_cache() {
        let cache = PrefetchCache::new();
        cache.reset(5);
        let calls = AtomicUsize::new(0);

        // Producer from generation 4 (superseded) — must run uncached and NOT
        // insert a slot for the current generation.
        let stale = cache.fetch(4, "http://x/a.js", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(resource(b"stale"))
        });
        assert_eq!(&stale.unwrap().body, b"stale");

        // Current generation 5 sees no entry → runs its own fetch.
        let fresh = cache.fetch(5, "http://x/a.js", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(resource(b"fresh"))
        });
        assert_eq!(&fresh.unwrap().body, b"fresh");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cached_error_is_shared() {
        let cache = PrefetchCache::new();
        cache.reset(1);
        let calls = AtomicUsize::new(0);

        let first = cache.fetch(1, "http://x/bad", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err("404".to_string())
        });
        assert_eq!(first.unwrap_err(), "404");

        let second = cache.fetch(1, "http://x/bad", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(resource(b"would-succeed"))
        });
        assert_eq!(second.unwrap_err(), "404");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cached_resource_carries_content_type() {
        // BUG-509: producer and consumer share one fetch, so the header must
        // ride along in the cache regardless of who filled the slot.
        let cache = PrefetchCache::new();
        cache.reset(1);
        let hit = cache.fetch(1, "http://x/a.css", || {
            Ok(CachedResource {
                body: b"body".to_vec(),
                content_type: Some("text/css; charset=windows-1251".to_owned()),
            })
        });
        assert_eq!(hit.unwrap().content_type.as_deref(), Some("text/css; charset=windows-1251"));

        // A second consumer reading the already-filled slot sees the same
        // header without running its own closure.
        let second = cache.fetch(1, "http://x/a.css", || Ok(resource(b"unused")));
        assert_eq!(
            second.unwrap().content_type.as_deref(),
            Some("text/css; charset=windows-1251")
        );
    }

    #[test]
    fn concurrent_callers_dedup_to_one_fetch() {
        let cache = Arc::new(PrefetchCache::new());
        cache.reset(1);
        let calls = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(8));

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let cache = Arc::clone(&cache);
                let calls = Arc::clone(&calls);
                let barrier = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    let bytes = cache.fetch(1, "http://x/shared.js", || {
                        // First filler does a "slow" fetch; others must block on it.
                        calls.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(30));
                        Ok(resource(b"once"))
                    });
                    assert_eq!(&bytes.unwrap().body, b"once");
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn lookup_misses_when_nothing_warmed() {
        // BUG-1116: a consumer that only reads the cache (image/font) must
        // not find anything — and must not create a slot — for a URL no hint
        // warmed, so it goes to the network itself.
        let cache = PrefetchCache::new();
        cache.reset(1);
        assert!(cache.lookup_current("http://x/a.png").is_none());
        let calls = AtomicUsize::new(0);
        let _ = cache.fetch(1, "http://x/a.png", || {
            calls.fetch_add(1, Ordering::SeqCst);
            Ok(resource(b"net"))
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1, "lookup must not reserve the slot");
    }

    #[test]
    fn lookup_waits_for_warm_reserved_before_its_thread_runs() {
        // BUG-1116: `warm` reserves the slot on the caller's thread, so a
        // lookup issued right after it — before the warm-up thread has even
        // started its fetch — waits for that fetch instead of missing and
        // sending a second request.
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        cache.warm(1, "http://x/font.woff2", move || {
            let _ = release_rx.recv();
            Ok(resource(b"font"))
        });
        let reader = std::thread::spawn(move || cache.lookup_current("http://x/font.woff2"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        release_tx.send(()).unwrap();
        let got = reader.join().unwrap().expect("slot reserved by warm").unwrap();
        assert_eq!(&got.body, b"font");
    }

    #[test]
    fn warm_is_noop_for_already_cached_or_stale() {
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(2);
        let _ = cache.fetch(2, "http://x/a.js", || Ok(resource(b"first")));
        let calls = Arc::new(AtomicUsize::new(0));
        for generation in [2, 1] {
            let calls = Arc::clone(&calls);
            cache.warm(generation, "http://x/a.js", move || {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(resource(b"second"))
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(&cache.lookup_current("http://x/a.js").unwrap().unwrap().body, b"first");
    }

    #[test]
    fn reservation_is_waited_on_and_marks_use() {
        // PERF-15: a reserved slot makes consumers wait for its later fill,
        // and only a consumer's read — not the fill — counts as a use.
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(3);
        let reservation = cache.reserve(3, "http://x/app.js").expect("fresh URL");
        assert!(cache.reserve(3, "http://x/app.js").is_none(), "second reserve of one URL");
        assert!(cache.reserve(2, "http://x/other.js").is_none(), "superseded generation");
        let reader = std::thread::spawn(move || cache.fetch(3, "http://x/app.js", || Ok(resource(b"net"))));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(!cache.was_used(3, "http://x/app.js"), "unfilled slot is not a use yet");
        reservation.fill(Ok(resource(b"replayed")));
        assert_eq!(&reader.join().unwrap().unwrap().body, b"replayed");
        assert!(cache.was_used(3, "http://x/app.js"));
        assert!(!cache.was_used(4, "http://x/app.js"), "other generation");
    }

    #[test]
    fn unused_or_failed_reservation_is_not_a_use() {
        let cache = PrefetchCache::new();
        cache.reset(1);
        cache.reserve(1, "http://x/unused.png").unwrap().fill(Ok(resource(b"png")));
        assert!(!cache.was_used(1, "http://x/unused.png"));
        // Dropped without a fill: waiters get an error instead of hanging,
        // and an error read is not a use either.
        drop(cache.reserve(1, "http://x/dropped.css").unwrap());
        assert!(cache.lookup_current("http://x/dropped.css").unwrap().is_err());
        assert!(!cache.was_used(1, "http://x/dropped.css"));
    }

    #[test]
    fn warm_pool_runs_at_most_max_threads_and_every_job() {
        // LOAD-3C: 30 jobs on a pool of 8 never run more than 8 at once.
        static POOL: WarmPool = WarmPool::new(MAX_WARM_THREADS);
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicUsize::new(0));
        for _ in 0..30 {
            let (running, peak, done) = (Arc::clone(&running), Arc::clone(&peak), Arc::clone(&done));
            POOL.submit(move || {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(15));
                running.fetch_sub(1, Ordering::SeqCst);
                done.fetch_add(1, Ordering::SeqCst);
            });
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while done.load(Ordering::SeqCst) < 30 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(done.load(Ordering::SeqCst), 30);
        assert!(peak.load(Ordering::SeqCst) <= MAX_WARM_THREADS, "peak {}", peak.load(Ordering::SeqCst));
        assert!(peak.load(Ordering::SeqCst) > 1, "pool must actually parallelise");
    }

    #[test]
    fn warm_pool_survives_a_panicking_job() {
        static POOL: WarmPool = WarmPool::new(1);
        let (tx, rx) = std::sync::mpsc::channel();
        POOL.submit(|| panic!("job failure"));
        POOL.submit(move || tx.send(()).unwrap());
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("next job still runs");
    }

    #[test]
    fn try_fetch_current_does_not_wait_for_an_in_flight_slot() {
        // LOAD-4: финальный проход читает только заполненные слоты —
        // незавершённая загрузка не блокирует его и не считается
        // использованием, а заполненный слот отдаёт байты сразу.
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(1);
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        cache.warm(1, "http://x/slow.css", move || {
            let _ = release_rx.recv();
            Ok(resource(b"slow"))
        });
        assert!(cache.try_fetch_current("http://x/none.css").is_none(), "слота нет");
        assert!(
            cache.try_fetch_current("http://x/slow.css").is_none(),
            "загрузка в полёте — финальный проход не ждёт её"
        );
        assert!(!cache.was_used(1, "http://x/slow.css"), "недочитанный слот — не использование");
        release_tx.send(()).unwrap();
        // `lookup_current` дожидается заполнителя (штатный потребитель позднего листа).
        assert_eq!(&cache.lookup_current("http://x/slow.css").unwrap().unwrap().body, b"slow");
        assert!(cache.try_fetch_current("http://x/slow.css").is_some(), "заполненный слот — сразу");
    }

    #[test]
    fn warm_with_30_scripts_fetches_each_once_on_at_most_8_threads() {
        // LOAD-3C: 30 distinct script hints, each announced twice (the streaming
        // scanner and a `preload` hint), every URL downloaded exactly once and
        // never more than 8 downloads in flight.
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(1);
        let fetches = Arc::new(AtomicUsize::new(0));
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        for round in 0..2 {
            for i in 0..30 {
                let (fetches, running, peak) = (Arc::clone(&fetches), Arc::clone(&running), Arc::clone(&peak));
                let tx = tx.clone();
                cache.warm_with(
                    1,
                    &format!("http://x/{i}.js"),
                    move || {
                        fetches.fetch_add(1, Ordering::SeqCst);
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        running.fetch_sub(1, Ordering::SeqCst);
                        Ok(resource(format!("js{i}").as_bytes()))
                    },
                    move |result| tx.send((round, i, result.map(|r| r.body.clone()))).unwrap(),
                );
            }
        }
        drop(tx);
        let mut seen = 0;
        while let Ok((_, i, body)) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
            assert_eq!(body.unwrap(), format!("js{i}").into_bytes());
            seen += 1;
        }
        assert_eq!(seen, 60, "every hint gets its outcome");
        assert_eq!(fetches.load(Ordering::SeqCst), 30, "each script downloaded once");
        assert!(peak.load(Ordering::SeqCst) <= MAX_WARM_THREADS);
        // The final-pass consumer reads the warmed bytes without fetching.
        let hit = cache.fetch(1, "http://x/7.js", || panic!("must be served from the cache"));
        assert_eq!(&hit.unwrap().body, b"js7");
    }

    #[test]
    fn warm_with_stale_generation_still_reports_an_outcome() {
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(2);
        let (tx, rx) = std::sync::mpsc::channel();
        cache.warm_with(1, "http://x/old.css", || Ok(resource(b"old")), move |r| tx.send(r.is_ok()).unwrap());
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap());
        assert!(cache.lookup_current("http://x/old.css").is_none(), "stale warm must not fill the slot");
    }

    #[test]
    fn warm_30_images_fetches_each_once_on_at_most_8_threads() {
        // LOAD-5: 30 не-lazy `<img>`-хинтов сканера, каждый URL объявлен
        // дважды (стриминговый скан и повторный скан финального прохода —
        // слот уже занят, второго запроса нет), плюс декодирующий
        // потребитель читает те же байты через `lookup_current`.
        let cache: &'static PrefetchCache = Box::leak(Box::new(PrefetchCache::new()));
        cache.reset(1);
        let fetches = Arc::new(AtomicUsize::new(0));
        let running = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        for round in 0..2 {
            for i in 0..30 {
                let (fetches, running, peak) = (Arc::clone(&fetches), Arc::clone(&running), Arc::clone(&peak));
                let tx = tx.clone();
                cache.warm_with(
                    1,
                    &format!("http://x/{i}.png"),
                    move || {
                        fetches.fetch_add(1, Ordering::SeqCst);
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        peak.fetch_max(now, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        running.fetch_sub(1, Ordering::SeqCst);
                        Ok(resource(format!("img{i}").as_bytes()))
                    },
                    move |result| tx.send((round, i, result.map(|r| r.body.clone()))).unwrap(),
                );
            }
        }
        drop(tx);
        let mut seen = 0;
        while let Ok((_, i, body)) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
            assert_eq!(body.unwrap(), format!("img{i}").into_bytes());
            seen += 1;
        }
        assert_eq!(seen, 60, "every hint gets its outcome");
        assert_eq!(fetches.load(Ordering::SeqCst), 30, "each image downloaded once");
        assert!(peak.load(Ordering::SeqCst) <= MAX_WARM_THREADS);
        // Потребитель (`fetch_image_bytes` → `lookup_current`) берёт те же
        // байты, не выходя в сеть.
        let hit = cache.lookup_current("http://x/7.png").unwrap().unwrap();
        assert_eq!(&hit.body, b"img7");
    }
}
