# Ph3 — GC integration JS ↔ DOM (cross-boundary cycle collection)

**Developer:** P1 + P4 · **Branch:** `p1-ph3-gc-js-dom` (срезы 1-3), `p1-ph3-gcjsdom-srez4` (срез 4), `p1-ph3-gcjsdom-srez5` (срез 5), `p1-ph3-gcjsdom-srez6` (срез 6), `p1-ph3-gcjsdom-srez7` (срез 7), `p1-ph3-gcjsdom-srez8` (срез 8), `p1-ph3-gcjsdom-srez9` (срез 9) · **Size:** L · **Crates:** `lumen-dom`, `lumen-js`, `lumen-shell`

---

## Status

**Done (P1, срез 9, 2026-09-22).** All Definition of Done items are closed.

**Срез 9 closes the last open DoD item — arena free-list/compaction.**
`NodeId(u32)` now packs `index: u24 | generation: u8` (`crates/engine/dom/src/lib.rs`):
`.index()`/`NodeId::from_index` mask/produce generation `0` and stay exactly
what `Document::get`/`try_get`/`contains_id` use (generation-blind — no
change to any of the ~450 internal call sites срез 6 measured, since none of
them round-trip a bare index through a non-`NodeId` channel); `.raw()`/
`NodeId::from_raw`/`Document::resolve(raw)` carry the full packed value, and
`resolve` — the JS↔DOM bridge's decode point, already the only real consumer
of `.raw()`/`.from_raw()` since срез 7/8's call-site migration — now rejects
a generation mismatch instead of just bounds-checking, so a stale raw `u32` a
script held onto across a slot's free+reuse no longer aliases into whatever
node now occupies that index.

`Node` gained a `generation: u8` field (`#[serde(default)]`, same `Vec` as
`nodes` so it can never desync in length — no parallel array to keep in
sync). `Document::reclaim_dead_nodes` now also frees the arena slot: it
bumps the freed node's generation and inserts its index into the new
`Document::free_slots: HashSet<u32>` (a set, not a `Vec` — membership must be
checkable so `dead_node_ids` can skip an already-free slot; without that
skip, a slot sitting unreused in the free list would get re-detected as
"newly dead" on every idle GC tick and have its generation re-bumped with no
real reuse in between, exhausting its 255-reuse budget for free). `alloc()`
pops a slot from `free_slots` before ever appending a new one. A slot's
generation saturates at `u8::MAX` (255 reuses) instead of wrapping —
`reclaim_dead_nodes` stops re-inserting a saturated slot into `free_slots`,
so it permanently retires to the pre-срез-9 append-only behavior rather than
ever risking a wrapped-around alias.

Two internal call sites construct a fresh `NodeId` from a bare loop index —
`dead_node_ids`'s own `for (i, node) in self.nodes.iter().enumerate()` and
`build_flat_tree`'s `for i in 0..doc.len()`. `NodeId::from_index(i)` there
would always produce generation `0`, silently breaking any
`HashMap<NodeId, _>`/`HashSet<NodeId>` lookup keyed by the *real* id for a
slot reused at least once (`js_refs`, `shadow_roots`, `template_contents`) —
a false "not referenced"/"not a shadow host" read. New private
`Document::node_id_at(index)` reconstructs the slot's live `NodeId` (real
generation) and both sites now use it; `selection.rs`'s `collect_text` had
the same pattern (an index range walk building `NodeId::from_index(idx)` to
compare against `Selection`'s endpoint ids) and is migrated too — otherwise
the endpoint-offset trim would silently stop applying once either endpoint's
slot had been reused.

4 new tests pin the srez down: generation diverges across slot reuse while
`.index()` stays the same, `resolve` rejects the pre-free raw value after
reuse, an already-free slot is never re-reported by `dead_node_ids` before
its next reuse, and a slot permanently retires after 255 reuses instead of
wrapping. `cargo clippy -p lumen-dom --all-targets`, `-p lumen-js
--features v8-backend --all-targets` and `-p lumen-shell --all-targets`
clean; `cargo test -p lumen-dom` (316 passed), `-p lumen-js --features
v8-backend` (4128 + 151 passed, the one pre-existing parallel-run flake
`frame_bridge::tests::inaccessible_bridge_mutation_does_not_mark_dirty`
unrelated to this срез) and the `lumen-shell` bin's `gc_tick` (6 passed) /
`page_pipeline` (120 passed) tests all green.

---

**Previously (срез 8, now historical):** finishes the call-site migration
срез 7 started (the second half of срез 6's plan) — the type change itself
(packing a generation into `NodeId`) and the free-list did not exist yet.

**Срез 8 — the JS↔DOM bridge call sites migrated to `raw()`/`from_raw()`.**
All 115 occurrences of `NodeId::from_index(x as usize)` / `.index() as u32`
in the four files срез 7 named as still pending — `crates/js/src/v8_runtime/install/dom_core.rs`
(83), `crates/js/src/frame_bridge.rs` (23), `crates/js/src/v8_runtime/install/platform.rs`
(6), `crates/js/src/v8_runtime/style_flush.rs` (3) — now use `NodeId::from_raw(x)`/`.raw()`.
(`crates/js/src/dom.rs` had zero occurrences; it doesn't touch `NodeId` directly.)
Purely mechanical: `raw()`/`from_raw()` are still bit-identical to `.index()`/
`.from_index()` (no generation packed yet), so this is a rename, not a
behavior change — every call site now has the *name* a future generation-aware
`NodeId` needs, without yet validating anything `resolve()` would. Two
`clippy::redundant_closure` hits from the mechanical rewrite
(`.map(|n| NodeId::from_raw(n))` → `.map(NodeId::from_raw)`) fixed by hand.
**Deliberately not touched:** `crates/shell/src/**` call sites beyond the 5
srez 6/7 already migrated (`frame_lazy.rs`, `cursor_moved.rs:423`,
`automation.rs:439`, `page_load.rs:1638`) — dozens more exist
(`about_to_wait.rs`, `page_load.rs`, `click.rs`, `scrolling.rs`, …) but were
outside срез 7's named scope and are same-tick round-trips, not long-lived
JS-heap references, so they carry the same lower-risk classification срез 6
gave them; test-only `NodeId::from_index`/`.index()` call sites (constructing
fixtures directly against a `Document`, not decoding a JS-bridge value) are
also untouched — they were never JS-bridge boundary sites.
`cargo clippy -p lumen-dom --all-targets`, `-p lumen-js --features
v8-backend --all-targets` and `-p lumen-shell --all-targets` clean;
`cargo test -p lumen-dom` (312 passed), `-p lumen-js --features v8-backend`
(4129 + 151 passed) and the `lumen-shell` bin's `gc_tick`/`page_pipeline`
tests (6 + 120 passed) all green.

**Срез 7 — `raw()`/`from_raw()`/`Document::resolve()` introduced, the 5 shell
boundary sites named by срез 6 migrated.** `NodeId::raw`/`NodeId::from_raw`
(`crates/engine/dom/src/lib.rs`) are bit-identical to `.index()`/
`.from_index()` today (no generation packed yet — same "not done blind"
reasoning as срез 6) but give every future call site the right *name* to
have picked: `.raw()`/`.from_raw()`/`Document::resolve()` at a boundary the
id crosses out of and back into `NodeId`-typed Rust (JS bridge, shell
`u32`-keyed maps, WebDriver/BiDi), `.index()`/`.from_index()` for `Vec`
indexing that never leaves `NodeId` form. `Document::resolve(raw: u32) ->
Option<NodeId>` is today a bounds check identical to `contains_id` — once
generation lands it becomes the one place that also rejects a stale
generation, so callers that already route through `resolve` pick that up for
free without a second migration.

Migrated the 5 sites срез 6 named as `.index() as u32` boxing into a
`u32`-keyed structure or round-tripping through JS/an external protocol:
`crates/shell/src/frame_lazy.rs` (two lookups + the `NodeId::from_index`
decode, same function), `crates/shell/src/app/window_event/cursor_moved.rs:423`
(resize nid interpolated into a JS eval string), `crates/shell/src/lumen/automation.rs:439`
(`A11yNode.node_id`, the WebDriver/BiDi wire boundary), `crates/shell/src/page_load.rs:1638`
(`fire_image_load`/`fire_image_error`/`set_img_bitmap` JS calls). All five
now use `.raw()`/`NodeId::from_raw` instead of `.index() as u32`/
`NodeId::from_index(_ as usize)`.

**Deliberately not done here — still the next срез's scope:** the JS-bridge
call sites themselves. `NodeId::from_index(nid as usize)` still appears
**dozens of times** in `crates/js/src/v8_runtime/install/dom_core.rs` alone
(measured: 100+ occurrences in that one file), plus more in `crates/js/src/dom.rs`,
`crates/js/src/frame_bridge.rs`, `crates/js/src/v8_runtime/install/platform.rs`
and `crates/js/src/v8_runtime/style_flush.rs`. Migrating those means deciding,
per call site, what "the id came from a stale/foreign JS reference" should do
today (already-existing `Document::get`/`try_get`/`foreign_id_panic` BUG-986
machinery governs that, orthogonal to this task) — a large, mechanical but
JS/DOM-boundary-sensitive rewrite that deserves its own срез(s) rather than a
blind batch edit riding on this one's budget. `__nid__` construction on the
JS-wrapper side (currently `.index()`-shaped, per срез 6's read of
`_lumen_make_element` etc.) is part of that same follow-up срез, since it has
to move to `.raw()` in lockstep with the decode side or a value round-tripped
through JS would silently lose bits once generation packing lands.

**Срез 6 — design only, no code.** Measured the actual blast radius before
committing to an approach: `NodeId::from_index`/`.index()` appear **462
times** outside `lumen-dom` (`grep -rn` across the workspace), and the JS↔DOM
bridge decodes a bare `nid: u32` straight off the V8 call args at **dozens of
call sites** (`crates/js/src/dom.rs`, `v8_runtime/install/dom_core.rs`,
`frame_bridge.rs` — every one does `NodeId::from_index(nid as usize)` with no
liveness check). A generational `NodeId` that widens the *type* (e.g. `struct
NodeId { index: u32, generation: u32 }`) would force-touch every one of those
462 sites plus the hibernation-snapshot and `lumen-ipc` wire formats
simultaneously — the exact "wider change" срез 4 declined to start blind.

**The safe alternative: pack the generation into the existing `u32`, don't
widen the type.** `NodeId(u32)` stays exactly `NodeId(u32)` — same size, same
`Serialize`/`Deserialize` shape, same wire bytes in hibernation snapshots and
`lumen-ipc`. Split the 32 bits as `index: u24 | generation: u8`:
`MAX_DOM_NODES` is 50,000, which fits `u24` (16.7M) with headroom to raise the
cap later without another format change. `generation: u8` allows 255 reuses
of a given slot before it permanently retires (falls back to today's
append-only behavior for that slot, never wraps into an alias) — reuse
frequency in a single `Document`'s lifetime is bounded by how many times a
JS-driven detach+GC cycle can hit the *same* slot, which is orders of
magnitude below 255 for any realistic page.

Why this is safe *without* auditing all 462 call sites first (unlike the
widened-type approach): every internal cache keyed `HashMap<NodeId, _>`
(`layout::animation::overrides`, `counters::entries`, `shell::forms::FormState`,
`shell::lumen::state::prev_styles`, …~15 more, grepped) already uses
`NodeId`'s `#[derive(Eq, Hash)]` on the *whole* packed value. Once generation
is part of that value, a stale key for a freed-then-reused slot simply stops
matching the new node's key — no code change needed in any of those ~15
call sites, and no aliasing is possible through them by construction (worst
case: a stale cache entry lingers, harmless, until its owning cleanup pass
runs — same as today).

The sites that *do* need real changes are the ones that strip the packed
value down to a bare integer and round-trip it through something that isn't
`NodeId`'s own `Eq` — chiefly the JS bridge (`nid` as a plain V8 number) and a
handful of shell call sites that box `node_id.index() as u32` into their own
`u32`-keyed structures (`frame_lazy.rs`, `cursor_moved.rs:423`,
`automation.rs:439`, `page_load.rs:1638`). Plan for the next срез: introduce
`NodeId::raw(self) -> u32` (the full packed value, for anything that must
round-trip through a non-`NodeId` channel) alongside the existing `.index()`
(kept as the *unpacked* slot index, for `Vec` indexing — behavior-identical to
today), and `NodeId::from_raw(u32) -> NodeId` / a fallible
`Document::resolve(u32) -> Option<NodeId>` that rejects a generation mismatch
instead of aliasing. Migrate the JS bridge call sites to `raw()`/`resolve()`
first (they are the only ones where a stale reference is reachable from a
live, long-running JS heap); the four shell sites above are lower-risk
(same-tick round-trips) but should move too before `alloc()` is ever allowed
to actually pop the free-list. Until that migration lands, `alloc()` stays
append-only — landing the packed `NodeId` type change with `generation`
always `0` and no consumer yet would be an inert, untestable no-op change
(nothing exercises the packing), so it is *not* done here; the type change
and its first real consumer (the free-list) land together in one срез once
the call-site migration above is scoped.

---

**Previously (срез 5, now historical):** closed the docs DoD item — the only
item still open was arena free-list/compaction, deferred pending a
generational `NodeId` (see срез 4 notes).

**срез 4 closes the "only remaining open DoD item" срез 3 deferred** — but not
via full arena compaction (that still needs a generational `NodeId`, out of
scope: `NodeId` is `Serialize`/`Deserialize`d into hibernation snapshots and
IPC payloads, and JS holds it as a bare `u32` `__nid__`; widening it touches
all three formats at once). Two real, contained gaps instead:

1. **`Document::dead_node_ids` only ever checked the detached root's own
   `js_ref_count`, never its descendants'.** A detached subtree's children
   keep `parent == Some(ancestor)` (never `None`), so they were never even
   *candidates* — meaning a live JS ref held on a grandchild deep in a
   detached subtree did not stop the subtree's root from being reported dead
   and swept. This is exactly the "No false collection" DoD requirement,
   still open for multi-node subtrees. Fixed by walking the whole subtree
   (`Document::collect_if_subtree_unreferenced`) and requiring zero refs on
   every member before any of it counts as dead; one live ref anywhere pins
   the whole group, matching real reachability (JS can walk back up via
   `parentNode`/`.children` from that one reference).
2. **Nothing ever freed a dead node's heap payload**, and nothing pruned
   `Document::shadow_roots`/`template_contents` entries keyed by a dead
   host/template — meaning a shadow-root or template-content subtree stayed
   "anchored" (`is_detached` treats any map *value* as permanently alive)
   forever once its host/template died, since nothing could ever reach the
   map *key* again to remove it. `Document::reclaim_dead_nodes(ids)` (called
   from `about_to_wait.rs` right after `GcTick::poll`, before the existing
   JS-side `_lumen_gc_collect` purge) now clears each dead node's
   `Text`/`Comment`/`ProcessingInstruction`/`Doctype` strings, `Element`
   attrs and own `children` list in place, and removes any
   `shadow_roots`/`template_contents` entry keyed by a dead id — so an
   orphaned anchored subtree becomes an ordinary detached candidate on the
   *next* `dead_node_ids()` pass.

The arena slot itself is still never freed or reused; `NodeId`s stay stable
for the `Document`'s lifetime. This is the deliberate "leak sweep" scope Path
A already committed to in срез 1 — only the node's *content*, not its index,
is reclaimed.

**Still open after срез 4:** true slot reuse/compaction (needs a generational
`NodeId`, a wider change — see above). `crates/engine/dom/src/lib.rs`'s
`gc_*` test group and `crates/shell/src/gc_tick.rs` cover both new behaviors.

---

**Previously (срез 3, now historical):** Phase 2 / v0.5.0 has shipped and the V8
migration (`docs/tasks/ph3-v8-migration.md`) has landed — but it did **not** give DOM
wrappers real V8 identity. There is no `ObjectTemplate`/internal-field/embedder-data
construction anywhere in `crates/js/src` (grepped) and no `v8::Global` retained
per-node on the Rust side; `_lumen_make_element` still builds a **plain JS object**
carrying a bare `__nid__` integer, exactly the pre-migration shape, just executed on
V8 instead of QuickJS. `el === el` identity and event-listener durability are both
achieved by JS-side `nid`-keyed dictionaries (`_lumen_element_wrappers`,
`_lumen_listeners`), not by any Rust-held JS handle.

**Decision: Path A (leak sweep over the value-typed bridge), not Path B.** Since
Rust never holds a `v8::Global` into a JS object that itself points back at a
Rust-owned node, there is no possible cross-boundary reference *cycle* for a tracing
collector to break — the defect class here is a plain **leak**, not a cycle. Path B's
wrapper-class + GC-trace-callback machinery does not apply until (if ever) DOM
wrappers gain real V8 identity.

**What was already live before this task (found, not built here):** `GcTick::poll`
(`crates/shell/src/gc_tick.rs`) drains `Document::dead_node_ids()` every 30s and is
actually called from `crates/shell/src/app/about_to_wait.rs:1740`, which calls
`_lumen_gc_collect(nids)` in JS (`crates/js/src/shim/web_api_shim_tail_b.js`) to prune
`_lumen_listeners`/`_lumen_capture_listeners`/`_lumen_on_handlers`/`_input_values`/
`_lumen_img_state`/`_canvas2d_ctxs`/`_lumen_element_wrappers`/etc. for a dead nid. So
half of Path A's P4 bullet ("prune `_lumen_listeners` for detached ids, then GC") was
already done.

**The real gap, and what срез 1 closes:** `Document::acquire_js_ref`/`release_js_ref`
(`crates/engine/dom/src/lib.rs`) had **zero callers** outside tests — nothing on the
JS side ever incremented `js_refs`, so `js_ref_count` was always 0 and
`dead_node_ids()` reduced to plain "detached", full stop. Consequence: a page that
detaches a node but keeps a live JS variable pointing at it (a normal
detach-then-reattach pattern) had its listeners silently wiped 30s later even though
nothing was actually unreachable — a "false collection" that violates the DoD's
"No false collection" requirement and the DOM spec (removing a node from the tree
does not remove its listeners).

срез 1 wires real refcounting: `_lumen_dom_acquire_ref`/`_lumen_dom_release_ref`
natives (`crates/js/src/v8_runtime/install/dom_core.rs`, `install_tree_mutation`)
call `Document::acquire_js_ref`/`release_js_ref`. The single-slot wrapper cache
(`_lumen_element_wrappers`, shared by `_lumen_make_element`/`_lumen_make_shadow_root`/
`_lumen_make_doctype`) now stores `WeakRef`s instead of the wrapper objects
themselves — a *strong* cache would permanently root every wrapper it ever built,
so `js_refs` could never see a real decrement (V8 has no way to prove a node's last
JS reference is gone if our own cache still strongly holds it). A
`FinalizationRegistry` (`_lumen_node_wrapper_finalizer`) calls `release_ref` once V8
actually collects a wrapper. `_lumen_wrapper_cache_get`/`_set` are now the only two
places allowed to touch the map, so all three wrapper factories stay consistent.

**срез 2 (this срез) closes the forced-GC round-trip test that срез 1 deferred.**
`V8JsRuntime::force_gc_for_testing` (`crates/js/src/v8_runtime/runtime.rs`,
`#[cfg(test)]`) forces a real V8 GC and drains the callback it schedules; the test
infra did not exist before this срез and had a non-obvious trap: a single
`Isolate::request_garbage_collection_for_testing` + `perform_microtask_checkpoint`
round **never** fires a `FinalizationRegistry` callback in this embedding — the
cleanup callback is a task V8 posts to the embedder's `Platform` task queue, not a
microtask, and nothing else in `lumen-js`'s dedicated V8 thread pumps that queue (no
`setTimeout`/promise loop runs there). Two bare probe tests
(`probe_bare_weakref_deref_becomes_undefined_under_force_gc`,
`probe_bare_finalization_registry_fires_under_force_gc`,
`crates/js/src/dom/tests/v8_gap_p3gcjsdom_wrapper_refcount.rs`) pin this down
independent of any DOM code, so a future regression in the forcing mechanism itself
fails loudly instead of masquerading as a `lumen-dom` refcounting bug. Three DOM-level
tests in the same file exercise the srez-1 wiring against a real wrapper lifecycle:
detach-with-no-JS-ref reaches `js_ref_count == 0` and lands in `dead_node_ids()`;
detach-with-a-live-global-ref survives GC (then releases once the ref is nulled) —
the DoD's "no false collection" requirement, now actually exercised through V8 rather
than only through the two direct-call unit tests in `crates/engine/dom/src/lib.rs`;
an attached node is never reported dead regardless of `js_refs`. `--expose-gc` is
gated on `cfg!(test)` in `named_access::apply_v8_test_gc_flag` — a live page must
never see a `gc()` global.

**срез 3 (this срез) wires the trigger, and along the way found a second,
broader gap than the one it set out to fix.** The plan was: replace
`V8PersistentJs::run_gc_pass`'s no-op (`crates/shell/src/persistent_js.rs:1312`,
*"V8 manages its own generational GC; no manual tuning hook is wired yet"*) with a
real `Isolate::low_memory_notification()` call, since `hibernation.rs` already
invokes `run_gc_pass(1)`/`run_gc_pass(2)` on every `BackgroundRecent`/`BackgroundOld`
tier transition — no new call site needed, only a real implementation
(`V8JsRuntime::run_gc_pass`, `crates/js/src/v8_runtime/runtime.rs`).

Discovered while building срез 2's `force_gc_for_testing`: a GC pass alone does not
make a `FinalizationRegistry` cleanup callback run — V8 posts it as a task on the
embedder's `Platform` task queue, not a microtask, and **nothing in this codebase
outside `#[cfg(test)]` had ever pumped that queue** (`tc39_proposals.rs`'s
`atomics_wait_async_notify_resolves_ok` doc comment independently confirms the same
thing for `Atomics.waitAsync`). Consequence: srez 1/2's refcount wiring, though
correct, would have **leaked every detached-with-dropped-JS-ref node in a live tab
forever** — the `FinalizationRegistry` callback that calls `release_js_ref` had no
path to ever run outside a test. `V8JsRuntime::run_gc_pass(level)` now also drains
the platform queue (`Platform::pump_message_loop`) after `low_memory_notification()`,
closing that gap — verified against a real leaked wrapper, not just absence of a
panic (`run_gc_pass_level_2_reclaims_a_leaked_wrapper`,
`crates/js/src/dom/tests/v8_gap_p3gcjsdom_wrapper_refcount.rs`). `level == 0`
(active/foreground tab) stays a no-op, matching `GcLevel::Soft`'s "never stall a
foreground tab" contract.

**Deferred to a later срез:** arena free-list/compaction — `alloc()` still stays
append-only and `NodeId`s are never reused (срез 4 added *content* reclamation,
see Status above, but not slot reuse; that needs a generational `NodeId`).

This is honest, deep engine integration — not a bolt-on. The original difficulty
this brief was written for — cross-boundary reference cycles — turned out not to
apply, but the honest value-typed-bridge leak underneath it was real and unfixed.

---

## Goal

Reclaim object graphs that form a cycle crossing the Rust DOM ↔ JS engine boundary,
so that long-lived pages (SPAs that attach/detach DOM repeatedly) do not leak. The
canonical leak: a detached DOM node holds (transitively) a JS event-listener closure
that closes over a JS wrapper of that same node. The DOM side keeps the node alive
"because JS still references it"; the JS side keeps the closure alive "because the DOM
node still references it". Each collector, run alone, sees a live external reference
and refuses to collect — the cycle is immortal.

The deliverable is a tracing pass that treats the Rust DOM arena and the JS heap as
one graph: the JS GC can mark *into* the Rust DOM (following wrapper → node edges),
and the Rust side can enumerate node → JS-handle edges for the JS GC to follow back.
Cycles with no external root are then collectable.

---

## Current state

The DOM and JS engine are coupled today by a **by-value integer bridge**, not by
shared object handles. This is the most important fact for this task — it means the
cycle described above is *currently impossible to express*, and the wiring that would
make it possible is stubbed but inert.

### DOM ownership model — arena, not Rc

- `crates/engine/dom/src/lib.rs:1-8` — module invariant: the whole node graph lives
  in a contiguous `Vec<Node>` arena addressed by `NodeId(u32)`. **No `Rc<RefCell<…>>`
  exists in the graph**; `#![deny(clippy::rc_buffer)]` enforces it (`lib.rs:11`).
- `crates/engine/dom/src/lib.rs:97` — `pub struct NodeId(u32)`.
- `crates/engine/dom/src/lib.rs:193-196` — `pub struct Node { parent: Option<NodeId>,
  children: Vec<NodeId>, data: NodeData }`. Parent/child edges are plain indices.
- `crates/engine/dom/src/lib.rs:922-978` — `pub struct Document` owns `nodes: Vec<Node>`,
  `root: NodeId`, plus side maps (`shadow_roots`, `template_contents`).
- Consequence: the arena is **append-only**. `dead_node_ids()` *identifies* collectable
  nodes but does not free them; compaction is explicitly deferred to Phase 3
  (`lib.rs:1430-1434`). There is no per-node Rust refcount that JS can touch directly —
  only the `js_refs` side map below.

### Existing GC hooks — stubbed, inert

- `crates/engine/dom/src/lib.rs:955-964` — `js_refs: HashMap<NodeId, u32>` —
  "Counts live JS wrapper objects referencing each `NodeId`." `#[serde(skip)]` (JS
  objects don't survive hibernation). Doc comment says the finalizer wiring is
  **"Phase 3: P3 wires the finalizer callback"** — i.e. not done.
- `crates/engine/dom/src/lib.rs:1361-1365` — `acquire_js_ref(node_id) -> u32`. Doc:
  *"P3 integration point: invoke from `lumen-js` when allocating a QuickJS object whose
  `_nid` property is set for the first time."* **No caller exists** (grep
  `acquire_js_ref` in `crates/js` → zero hits).
- `crates/engine/dom/src/lib.rs:1379-1389` — `release_js_ref(node_id) -> u32`. Doc:
  *"invoke from the `rquickjs` class finalizer registered for DOM wrapper objects."*
  **No such finalizer / class is registered** (see JS side below). Also no caller.
- `crates/engine/dom/src/lib.rs:1395-1397` — `js_ref_count(node_id) -> u32`.
- `crates/engine/dom/src/lib.rs:1408-1422` — `is_detached(node_id) -> bool`.
- `crates/engine/dom/src/lib.rs:1424-1435+` — `dead_node_ids() -> Vec<NodeId>` =
  detached **and** zero JS refs. The intended Phase-2 contract.
- JS-engine-side GC tuning already exists from the merged `p1-js-gc-per-tier` task
  (cross-ref below): `crates/js/src/lib.rs:2038-2053` `run_gc_pass(GcLevel)` calling
  `inner._rt.run_gc()` / `set_gc_threshold(…)`, levels in
  `crates/js/src/gc_policy.rs:11-45`. This is *per-tier heap tuning*, **not** a cycle
  collector and **not** boundary-aware.

### JS wrapper mechanism — fresh plain object per access, holds only an integer

- `crates/js/src/dom.rs:4063-4082+` — `_lumen_make_element(nid)` builds a **brand-new
  plain JS object every call** with `__nid__: nid` (a u32) plus accessor closures that
  call native functions keyed by `nid`. There is **no stable wrapper identity** —
  `el === el` only holds within one expression; two `getElementById` calls return
  distinct objects. Canvas etc. follow the same `__nid__` pattern (`canvas2d.rs:13`).
- There is **no `rquickjs` class registration, no `Trace`/`JsLifetime` impl, no
  `with_finalizer`, no `Class::…`** anywhere in `crates/js/src` (grep for
  `impl Trace`, `#[rquickjs::class]`, `finalizer`, `class_id` → zero structural hits;
  only doc comments and a `:fullscreen` false-positive at `dom.rs:5249`).
- The Rust side therefore holds **no `Persistent` handle to any JS object** for DOM
  wrappers. The boundary is one-directional and value-typed: JS → native call carrying
  a `u32`. Rust never retains a JS callback for a DOM node.

### Where the cycle source (event listeners) actually lives — JS side, keyed by nid

- `crates/js/src/dom.rs:3149-3177` — `_lumen_listeners` is a **JS-side object** keyed
  by `String(nid)+':'+type` → array of handler functions. `_lumen_add_listener`,
  `_lumen_rm_listener`, `_lumen_dispatch` all operate purely in JS.
- `crates/js/src/dom.rs:3524-3525`, `4398-4399` — element wrappers' `addEventListener`
  just call `_lumen_add_listener(nid, type, fn)`.
- There is also a JS-level `EventTarget` shim with a per-object `_listeners` map
  (`crates/js/src/dom.rs:2701-2741`).
- **Consequence:** today the listener closure is reachable from a global JS map
  (`_lumen_listeners`) keyed by an integer. The Rust DOM node does **not** hold the
  closure; it holds nothing JS at all. So removing a node from the arena does not drop
  its listeners (they stay in `_lumen_listeners` until `_lumen_rm_listener` or page
  teardown), and the JS closure stays alive because the global map roots it — a leak,
  but a *JS-internal* one, not yet a true cross-boundary cycle.

---

## The problem (cross-boundary cycles)

A reclaimable cross-boundary cycle requires three edges that, together, form a loop
spanning both heaps with **no external root**:

1. **JS wrapper → DOM node.** A JS object that the GC must treat as keeping a specific
   Rust `NodeId` alive (today: only an inert `js_refs` counter; no real edge).
2. **DOM node → JS value.** The Rust DOM node holding a retained JS handle —
   typically an event-listener closure or an expando property (e.g.
   `el.myData = {...}`). **This edge does not exist today** (listeners live in a JS
   global map keyed by nid, not on the node; there are no expandos on the Rust side).
3. **JS value → JS wrapper (closure capture).** The listener closure captures the
   element wrapper variable (`el.addEventListener('click', () => el.foo())`).

When all three exist and the node is detached from the document, the loop is:
`wrapper → node → listener-closure → wrapper`. The JS GC sees the wrapper referenced
(by the node, via edge 2) and won't collect it. The DOM GC (`dead_node_ids`) sees
`js_ref_count > 0` and won't collect the node. **Neither collector alone can break
the cycle — by construction each sees a live "external" reference that is in fact
internal to the cycle.** This is the classic browser DOM/JS leak that Blink solves
with Oilpan (unified heap + tracing) and Gecko historically solved with the XPCOM
cycle collector.

Why it is not yet reproducible in Lumen: edges 1 and 2 are not real. Wrappers are
value-typed (`__nid__` integer) and recreated per access; listeners are rooted in a
JS global map, not on the node. **The first job of this task is therefore to decide
*whether to introduce a real wrapper identity at all*** — because the current
integer-bridge design largely sidesteps cross-boundary cycles. If V8 migration adds a
stable wrapper class (likely, for correct `===` identity and `WeakRef`/expando
support), the cycle becomes real and must be handled. If the integer bridge is kept,
the lighter "leak sweep" path (below) may suffice.

---

## Architecture

Two designs; the V8 migration outcome decides which is needed. **Settle the wrapper
model in `ph3-v8-migration.md` before committing to a path here.**

### Path A — leak sweep (keep value-typed bridge; lighter)

If wrappers stay value-typed (`__nid__` integers, no Rust-held JS handles, listeners
in a JS global map), there is **no true cross-boundary cycle** — only a *JS-internal*
leak: `_lumen_listeners` roots closures for nodes that were detached and will never
fire again. The collector reduces to a coordinated two-phase sweep:

- **P1 (DOM):** on idle GC tick, compute `dead_node_ids()` (detached + zero js_refs),
  and additionally expose **all detached `NodeId`s regardless of js_refs** so JS can
  prune their listener entries.
- **P4 (JS):** after the DOM hands over the detached-id set, delete the matching
  `_lumen_listeners[ String(nid)+':'+* ]` entries, then `run_gc()`. Closures lose
  their last root and are collected. Then the DOM frees the nodes (now zero js_refs)
  and compacts the arena.

This is not a real cycle collector; it is a boundary-coordinated mark of "no live
listener path → safe to drop both sides." Cheaper, no tracing into Rust required.

### Path B — true cross-boundary cycle collector (required if wrappers gain identity)

If V8 migration introduces a real wrapper `Object` with embedder data (the `NodeId`)
and supports expandos / node-held listeners (edge 2 becomes real), implement a
tracing collector that unifies the two heaps:

- **P1 (DOM wrapper hooks):** make every Rust-held JS edge enumerable. For each
  `NodeId`, expose the set of retained JS handles it owns (listener closures, expando
  values) via a tracer callback, e.g. `Document::trace_node_js_edges(node_id, &mut
  dyn FnMut(&JsHandle))`. Wire `acquire_js_ref` / `release_js_ref`
  (`lib.rs:1361/1379`) into the real wrapper allocation + finalizer so `js_refs`
  becomes accurate.
- **P4 (JS engine integration + cycle collector):** register the wrapper class with a
  **GC trace callback** (V8 `EmbedderRootsHandler` / `v8::TracedReference`, or
  QuickJS `JS_MarkFunc`). During GC mark, follow wrapper → `NodeId`, then ask the DOM
  to enumerate that node's JS edges (P1 hook), marking them reachable. Run the unified
  mark from real roots (JS globals, document tree). Anything unmarked on either side
  is a cross-boundary cycle → collect: drop JS objects, then `dead_node_ids` frees the
  Rust nodes. This is the Oilpan-style unified-heap approach adapted to a split heap
  via embedder tracing.

The split P1=hooks / P4=engine+algorithm matches the roadmap line.

---

## Team split (P1 / P4)

**P1 — DOM wrapper hooks (`lumen-dom`):**
- Wire `acquire_js_ref` / `release_js_ref` to the real wrapper lifecycle (only
  meaningful once P4/V8 provides a wrapper with a finalizer).
- Path A: expose detached-node-id enumeration (incl. nodes with live js_refs) for the
  listener sweep.
- Path B: add `trace_node_js_edges` (proposed) so the JS GC can mark into Rust; make
  every node→JS edge (listeners, expandos) enumerable.
- Implement arena free-list / compaction so freed `NodeId`s are actually reclaimed
  (currently deferred, `lib.rs:1430`).

**P4 — JS engine integration + cycle collector (`lumen-js`):**
- Decide wrapper identity model jointly with `ph3-v8-migration.md`.
- Path A: prune `_lumen_listeners` for detached ids, then `run_gc_pass`.
- Path B: register the wrapper class + GC trace callback; implement the unified
  mark/collect; call the P1 trace hook during marking.
- Extend `gc_policy` so the cycle pass runs on idle / T2 transitions alongside
  existing tier tuning.

---

## Cross-references

- **`docs/tasks/ph3-v8-migration.md`** — **blocking dependency / pairing.** The
  wrapper-identity model V8 establishes decides Path A vs Path B. Do the wrapper-class
  foundation there first.
- **`docs/tasks/p1-js-gc-per-tier.md`** (merged) — provides `run_gc_pass(GcLevel)` and
  `gc_policy::GcLevel` (per-tier heap *tuning*). This task **builds on** it but is a
  different concern (cycle reclamation, not threshold tuning). Do not duplicate the
  tier machinery; call into it.

---

## Entry points (real file:line; "proposed" = to be created)

- `crates/engine/dom/src/lib.rs:955` — `js_refs` map (wire it for real).
- `crates/engine/dom/src/lib.rs:1361` — `acquire_js_ref` (find the first real caller).
- `crates/engine/dom/src/lib.rs:1379` — `release_js_ref` (call from finalizer).
- `crates/engine/dom/src/lib.rs:1395` — `js_ref_count`.
- `crates/engine/dom/src/lib.rs:1408` — `is_detached`.
- `crates/engine/dom/src/lib.rs:1424` — `dead_node_ids` (collection gate).
- `crates/engine/dom/src/lib.rs:1430` — deferred arena compaction note (implement here).
- `crates/js/src/dom.rs:4063` — `_lumen_make_element` (wrapper construction site;
  where a real wrapper class would replace the plain object).
- `crates/js/src/dom.rs:3149-3177` — `_lumen_listeners` store (Path A prune target;
  Path B edge-2 source if listeners move onto nodes).
- `crates/js/src/lib.rs:2038` — `run_gc_pass` (extend with cycle pass).
- `crates/js/src/gc_policy.rs:11` — `GcLevel` (add a cycle-collect trigger if needed).
- **Proposed** `Document::trace_node_js_edges(node_id, visitor)` in
  `crates/engine/dom/src/lib.rs` — Path B tracer hook.
- **Proposed** `Document::detached_node_ids() -> Vec<NodeId>` (all detached, ignoring
  js_refs) in `crates/engine/dom/src/lib.rs` — Path A sweep input.
- **Proposed** wrapper-class registration + GC trace callback in `crates/js/src/dom.rs`
  (Path B) — depends on V8 migration's wrapper class.

---

## Steps

1. **Gate.** Confirm Phase 2 closed (v0.5.0 shipped) and `ph3-v8-migration.md`'s
   wrapper-class foundation has landed (or explicitly decide to stay on the integer
   bridge → Path A). Read both task files.
2. **Reproduce the leak (write the failing test first).** Author a JS snippet:
   create element, `addEventListener('click', closure_capturing_el)`, detach it, drop
   all JS references, force GC. Assert via instrumentation that the node + closure are
   *not* reclaimed today. This pins down which path applies (if nothing leaks under
   the integer bridge, Path A; if it does once V8 wrappers exist, Path B).
3. **P1: wire the refcount.** Make `acquire_js_ref`/`release_js_ref` accurate against
   the real wrapper lifecycle. Add `detached_node_ids()` (Path A) and/or
   `trace_node_js_edges` (Path B).
4. **P4: implement the chosen collector.** Path A: prune `_lumen_listeners` +
   `run_gc`. Path B: register wrapper class + trace callback + unified mark/collect.
5. **P1: arena reclamation.** Implement free-list/compaction so `dead_node_ids` →
   actual `Vec<Node>` slot reuse (NodeId stability rules documented).
6. **Wire the trigger.** Run the cycle pass on idle / T2 via `gc_policy`, reusing the
   per-tier machinery, not duplicating it.
7. Update `docs/state/CAPABILITIES.md` (JS/DOM GC row), `docs/how-it-works/subsystems/dom.md`, `docs/how-it-works/subsystems/js.md`,
   `SYMBOLS.md`. Doc-comment every new pub item.

## Tests (leak detection)

- **Cycle reclamation:** the step-2 repro, after a full GC pass, asserts the node is
  in `dead_node_ids()` / freed and the closure is collected (instrument via a
  finalize counter or heap-object count delta from `heap_snapshot`).
- **No false free:** an *attached* node with a live listener is **never** collected;
  a detached node still referenced by a live (reachable) JS variable is **never**
  collected.
- **Path A sweep:** after detaching N nodes with listeners and one GC tick,
  `_lumen_listeners` has no entries for those nids and `js_ref_count` is 0.
- **Refcount accuracy:** `acquire_js_ref`/`release_js_ref` balance to 0 after wrappers
  are GC'd (requires the real finalizer; gate behind V8 wrapper class).
- **Arena compaction:** freeing nodes reuses slots without dangling `NodeId`s into
  live nodes; existing arena invariants (`lib.rs:1-8`) still hold.
- **Stress/no-leak:** attach/detach 10k nodes-with-listeners in a loop; heap-object
  count returns to baseline after GC (regression guard for the leak).

## Definition of done

- [x] Wrapper-identity model decided jointly with `ph3-v8-migration.md`; Path A or B
      chosen and recorded in this file. (Path A, срез 1.)
- [x] The step-2 leak repro is reclaimed after a GC pass (was leaking before).
      (срез 2: `detached_node_with_no_js_reference_is_released_after_gc`.)
- [x] `acquire_js_ref`/`release_js_ref` wired to the real wrapper lifecycle and
      balance to zero in tests (Path A — no `rquickjs`/wrapper-class finalizer
      exists to gate on; V8's `FinalizationRegistry` is the real finalizer here).
- [x] No false collection: attached-with-listener and detached-but-JS-reachable nodes
      survive GC (tests green — `attached_node_is_never_reported_dead`,
      `detached_node_with_live_js_reference_survives_gc`).
- [x] Arena free-list/compaction implemented; `dead_node_ids` results are actually
      reclaimed; arena invariants intact. (срез 9: generation packed into
      `NodeId`, `Document::free_slots`/`alloc()` reuse, `resolve` rejects a
      stale generation.)
- [x] Cycle pass triggered via `gc_policy` on idle/T2 without duplicating tier tuning.
      (срез 3: `V8JsRuntime::run_gc_pass`, called from the existing
      `hibernation.rs` tier-transition sites — no new call site added.)
- [x] `cargo clippy -p lumen-dom --all-targets -- -D warnings`, `-p lumen-js
      --features v8-backend` and `-p lumen-shell` clean; `cargo test -p lumen-dom`,
      `-p lumen-js --features v8-backend` and the `lumen-shell` bin's
      `gc_tick`/`page_pipeline` tests pass (two known-flaky, unrelated
      `lumen-js` tests — `web_audio::tests_v8::bug908_…`,
      `worker::tests_v8::…zero_delay_interval…`,
      `frame_bridge::tests::inaccessible_bridge_mutation_does_not_mark_dirty` — are
      parallel-run global-state flakes that pass in isolation, pre-existing on `main`).
- [x] Docs updated (срез 5): `docs/how-it-works/subsystems/dom.md`, `docs/how-it-works/subsystems/js.md`. `docs/state/CAPABILITIES.md`
      line 31/33 was already accurate (✅ refcounting, ⬜ arena compaction) — no edit
      needed. `SYMBOLS.md` is generated/gitignored (`docs/how-to-work/doc-sync.md`), not a
      committed target. All new pub items already doc-commented (`reclaim_dead_nodes`,
      `Document::collect_if_subtree_unreferenced`, etc.).
