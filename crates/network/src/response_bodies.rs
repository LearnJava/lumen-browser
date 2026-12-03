//! Process-global request-id mint and response-body ring (MCP-TOTAL-S7g-1,
//! the «full id space» design agreed 2026-11-29).
//!
//! `fetch_with_redirect` — the one chokepoint every network fetch funnels
//! through — mints a `req-N` id per call ([`next_request_id`]) and carries it
//! through every `RequestStarted`/`RequestCompleted`/`RequestBlocked`/
//! `RequestFailed` event (→ DevTools panel → wire `resource://network`), the
//! intercept registry (pauses announce the real id instead of minting their
//! own `intercept-N`), and finally into this ring: the final hop's decoded
//! body is recorded here, and automation reads it back by id
//! ([`lookup_response_body`] → MCP `get_response_body`, BiDi
//! `network.getResponseBody`).
//!
//! Documented gaps — requests whose body is NOT recorded:
//! - cache hits (`cache_lookup` in `lib.rs`) and `file:`/`data:` short-circuit
//!   before the chokepoint's network path — no events, no body;
//! - redirect hops' bodies are discarded by the redirect logic (only the
//!   final hop is recorded);
//! - 304's entity lives in the caller's cache (wire body is empty) — a 304
//!   hop is not recorded;
//! - the CORS preflight of a cross-origin request shares the fetch's id but
//!   its own response is not recorded (only the actual response is);
//! - a body larger than [`MAX_TOTAL_BYTES`] is not retained at all (the
//!   eviction loop drops it immediately).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Cap on retained bodies (oldest evicted first).
const MAX_ENTRIES: usize = 128;
/// Cap on total retained bytes.
const MAX_TOTAL_BYTES: usize = 32 * 1024 * 1024;

static NEXT_REQUEST_ID: AtomicU64 = AtomicU64::new(1);

/// Mint the next chokepoint request id (`req-N`). One id per
/// `fetch_with_redirect` call; redirect hops share it (the recursion passes
/// the minted id down instead of minting again).
pub(crate) fn next_request_id() -> String {
    format!("req-{}", NEXT_REQUEST_ID.fetch_add(1, Ordering::Relaxed))
}

struct BodyRing {
    entries: VecDeque<(String, Vec<u8>)>,
    total_bytes: usize,
}

static RING: OnceLock<Mutex<BodyRing>> = OnceLock::new();

fn ring() -> &'static Mutex<BodyRing> {
    RING.get_or_init(|| Mutex::new(BodyRing { entries: VecDeque::new(), total_bytes: 0 }))
}

/// Push one body and evict oldest entries until both caps hold.
fn push(ring: &mut BodyRing, request_id: String, body: Vec<u8>) {
    ring.total_bytes += body.len();
    ring.entries.push_back((request_id, body));
    while ring.entries.len() > MAX_ENTRIES || ring.total_bytes > MAX_TOTAL_BYTES {
        let Some((_, evicted)) = ring.entries.pop_front() else { break };
        ring.total_bytes -= evicted.len();
    }
}

fn find(ring: &BodyRing, request_id: &str) -> Option<Vec<u8>> {
    ring.entries.iter().rev().find(|(id, _)| id == request_id).map(|(_, b)| b.clone())
}

/// Record the final hop's decoded response body under `request_id`. Reading
/// is repeatable — the caps are the only deletion mechanism.
pub(crate) fn record_response_body(request_id: &str, body: &[u8]) {
    let Ok(mut ring) = ring().lock() else { return };
    push(&mut ring, request_id.to_owned(), body.to_vec());
}

/// The recorded body for `request_id`, if still in the ring.
pub fn lookup_response_body(request_id: &str) -> Option<Vec<u8>> {
    ring().lock().ok().and_then(|ring| find(&ring, request_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    // A local ring: the process-global one is written by every fetch the
    // crate's other (parallel) tests run, so assertions there could flake.
    fn ring() -> BodyRing {
        BodyRing { entries: VecDeque::new(), total_bytes: 0 }
    }

    #[test]
    fn find_reads_repeatably_and_push_evicts_oldest_by_count() {
        let mut ring = ring();
        push(&mut ring, "req-1".into(), b"first".to_vec());
        push(&mut ring, "req-2".into(), b"second".to_vec());
        assert_eq!(find(&ring, "req-1"), Some(b"first".to_vec()));
        assert_eq!(find(&ring, "req-1"), Some(b"first".to_vec()), "read must be repeatable");
        assert_eq!(find(&ring, "req-2"), Some(b"second".to_vec()));

        // Eviction by entry count: MAX_ENTRIES + 1 records leave a full ring
        // with the oldest gone.
        for i in 0..=MAX_ENTRIES {
            push(&mut ring, format!("req-fill-{i}"), vec![i as u8]);
        }
        assert_eq!(find(&ring, "req-1"), None, "oldest must be evicted");
        assert_eq!(find(&ring, "req-fill-0"), None, "pre-fill records must be evicted too");
        assert_eq!(ring.entries.len(), MAX_ENTRIES);
        assert_eq!(find(&ring, &format!("req-fill-{MAX_ENTRIES}")), Some(vec![MAX_ENTRIES as u8]));
    }

    #[test]
    fn push_evicts_oldest_by_bytes_and_drops_oversized() {
        let mut ring = ring();
        // A body over the byte cap is not retained at all: the eviction loop
        // drops it on its own push.
        push(&mut ring, "req-big".into(), vec![0u8; MAX_TOTAL_BYTES + 1]);
        assert_eq!(find(&ring, "req-big"), None);
        assert!(ring.entries.is_empty());

        push(&mut ring, "req-a".into(), b"kept".to_vec());
        // Byte cap: 130 × 512 KiB > 32 MiB, so the cap triggers on entry
        // count ~65 — long before the 128-entry cap — and evicts req-a.
        for i in 0..130 {
            push(&mut ring, format!("req-b-{i}"), vec![0u8; 512 * 1024]);
        }
        assert_eq!(find(&ring, "req-a"), None, "oldest must give way to the byte cap");
        assert!(ring.total_bytes <= MAX_TOTAL_BYTES);
    }
}

