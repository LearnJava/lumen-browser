//! CSS Counters resolution — CSS Lists L3 §6.4 + CSS Content L3 §4 +
//! CSS Counter Styles L3 (custom `@counter-style` rules).
//!
//! Implements a pre-order DOM traversal that computes a per-element snapshot of
//! counter values (after the element's own counter-reset + counter-increment, before
//! children). These snapshots are used by `content_to_inline_segments` to resolve
//! `counter()` / `counters()` / `attr()` in `content:` for `::before` / `::after`.
//!
//! # Algorithm
//! For each element in pre-order:
//! 1. Apply `counter-reset` (push a new scope value onto the named stack).
//! 2. Apply `counter-increment` (add to the top of the named stack).
//! 3. Apply `counter-set` (set the top of the named stack to a value).
//! 4. Save a snapshot (`NodeId → stacks`) for `counter()` / `counters()` resolution.
//! 5. Recurse into children.
//! 6. Pop the scopes added in step 1.
//!
//! The reset → increment → set order is normative (CSS Lists L3 §4).
//!
//! This gives correct resolution for `::before` pseudo-elements (which read the state
//! after the element's own increment but before children).
//!
//! BUG-1368 — `::before` / `::after` carry their own `counter-reset` /
//! `counter-increment` / `counter-set` (CSS Lists L3 §4.5): `::before` applies them
//! right after its element's own, `::after` after the children. When a pseudo-element
//! applies counters, or its `content` reads them after the children had their say
//! (`::after`), the state is stored in `CounterMap::pseudo_counters` and
//! `CounterMap::counters_for` serves it; otherwise the element's snapshot is used.
//!
//! # Custom counter styles
//! `CounterStyleRegistry` maps counter style names to `CounterStyleDef` — parsed
//! descriptors from `@counter-style` at-rules. Use `build_counter_style_registry`
//! to build from a `Stylesheet`, then pass to `format_counter_with_registry`.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use lumen_dom::{Document, FlatTree, NodeData, NodeId};

use crate::style::{
    compute_pseudo_element_style, Content, ComputedStyle, ContentItem, ListStyleType, ShareCache,
    slot_assigned_directionality,
};
use crate::style::invalidation::{InvalidatedRules, MatchRestriction, MatchedRule};
use crate::custom_flow::CustomFlow;
use lumen_css_parser::Stylesheet;
use lumen_core::id_hash::{IdMap, IdSet};
use lumen_core::Size;

/// Per-element counter stacks snapshot.
///
/// Maps counter name → ordered stack of current values (outermost scope first,
/// innermost last). The stack holds all nested scopes so `counters()` can join them.
pub type CounterSnapshot = HashMap<String, Vec<i32>>;

/// Generated-content slot of an element that can carry `open-quote` /
/// `close-quote` content (CSS Generated Content L3 §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuoteSlot {
    /// `::before` pseudo-element content (processed before children).
    Before,
    /// `::after` pseudo-element content (processed after children).
    After,
    /// `::scroll-marker` content (CSS Overflow L5) — its own counter/quote
    /// snapshot so it never collides with the target's `::before` slot.
    ScrollMarker,
}

/// [`CascadeStyles`] entry parent marker: written without a parent, or by a hand-assembled
/// cascade that has none to record. Never equal to a real parent, so it reads as "moved".
const NO_PARENT: u32 = u32::MAX;

/// PERF-CQ-SCOPE: RAII scope marking `doc` as the cascade owner for the
/// duration of a `precompute_counters`/`incremental_precompute_counters`
/// call, so `note_cq_unit` (deep inside length parsing) can attribute a
/// parsed `cq*` unit to this document's own sticky flag.
struct CqDocGuard(usize);
impl Drop for CqDocGuard {
    fn drop(&mut self) {
        crate::style::cq_unscope_doc(self.0);
    }
}
fn cq_doc_guard(doc: &Document) -> CqDocGuard {
    CqDocGuard(crate::style::cq_scope_doc(doc))
}

/// BUG-341 S24 — the per-node cascade cache, carried from one pass to the next.
///
/// Before this slice every pass built its own map: a hover flip reused all 828
/// of the previous pass's `Arc<ComputedStyle>`s and then inserted all 828 into a
/// fresh `HashMap`, which the pipeline cloned wholesale so it could serve as the
/// next cycle's `prev_styles`. Three full-size passes over the document to end
/// up with the map it started from. The map is now moved into the pass
/// ([`RestyleDelta::prev_styles`]) and moved back out inside its [`CounterMap`],
/// with only the recomputed entries rewritten — the S19 answer applied to the
/// cascade cache instead of the box tree.
///
/// # Why entries carry a pass ordinal
///
/// The pre-S24 map had one property everything downstream relied on without
/// naming it: **an entry exists iff the immediately preceding pass visited that
/// node**. Absence is what forces a recompute for a node that was detached and
/// re-attached, or moved to a new parent, since the style it would otherwise
/// reuse was computed under a different inherited chain. A map that simply
/// accumulates entries forever loses exactly that property (`lumen_dom` never
/// frees a node or reuses a [`NodeId`], so a *stale* entry is not a wrong-node
/// hazard — it is a wrong-*pass* one).
///
/// So each entry is stamped with the ordinal of the pass that wrote or confirmed
/// it, and [`Self::finish_pass`] drops the ones this pass did not touch whenever
/// the counts disagree — a sweep that costs what the old rebuild always cost,
/// on the rare pass where something was actually removed, and nothing at all on
/// the steady state. The invariant it maintains is the one above, stated
/// exactly: after a pass, `entries` holds precisely the elements that pass
/// walked, all stamped with its ordinal.
/// One node's carried cascade entry: its style, the pass ordinal that last wrote or
/// confirmed it, the composed-tree parent it was cascaded under, and — PERF-INVALIDATION-S1 —
/// the rules the cascade applied for it.
type StyleEntry = (Arc<ComputedStyle>, u32, u32, Option<Arc<[MatchedRule]>>);

/// PERF-ANIM-CANDIDATES — `(NodeId::raw(), pseudo)` pairs whose computed
/// style names a CSS animation: `pseudo` is the `::`-prefixed
/// pseudo-element name, `None` for the element itself. See
/// [`CascadeStyles::animation_candidates`].
pub type AnimationCandidates = Vec<(u32, Option<String>)>;

#[derive(Debug, Default, Clone)]
pub struct CascadeStyles {
    /// `NodeId` → (style, ordinal of the pass that last wrote or confirmed it, raw id
    /// of the composed-tree parent the style was cascaded under — [`NO_PARENT`] when
    /// unknown).
    ///
    /// BUG-935 срез 91: keyed with [`IdMap`], not SipHash — every element of a skipped
    /// subtree is one lookup here ([`confirm_clean_subtree`]), and on ria.ru that was
    /// the largest part of a forced flush (median 8,5 → 4,8 мс with only the hasher
    /// changed). The keys are arena indices the engine itself hands out.
    ///
    /// BUG-935 срез 60: the parent is what tells a shallow restyle that a child was
    /// *moved* — a moved node keeps its entry (every pass visits it) but its
    /// descendants were matched against a different ancestor chain.
    entries: IdMap<NodeId, StyleEntry>,
    /// Ordinal of the pass currently writing into this map, or of the last one
    /// to have finished. Wraps; see [`Self::reuse`] for why that is harmless.
    pass: u32,
    /// Elements the current pass has visited so far — the reference
    /// [`Self::finish_pass`] compares `entries.len()` against.
    visited: usize,
    /// Whether the last [`Self::finish_pass`] had to sweep. Observable so a
    /// gate can assert the steady state never does: a sweep every pass would
    /// put the O(document) cost this slice removes straight back, while
    /// producing byte-identical output — the S8 failure mode exactly.
    swept: bool,
    /// BUG-341 S26 — whether the pass that filled this cache recorded any
    /// counter snapshot or quote depth ([`CounterMap::nodes`] /
    /// [`CounterMap::quotes`]).
    ///
    /// It rides here because this is the one thing an interaction cycle already
    /// carries from pass to pass, so the fact costs no plumbing through the
    /// shell and page pipelines. It is what licenses
    /// [`incremental_precompute_counters`]'s no-op path: those two collections
    /// are rebuilt by the walk rather than carried, so a pass that does not walk
    /// hands back empty ones. That is only equivalent when the previous pass had
    /// nothing in them — and a document that *does* use `counter-increment` or
    /// `open-quote` would otherwise silently lose its generated content, i.e.
    /// visible corruption rather than a slow frame.
    ///
    /// Deliberately not a predicate over the stylesheet (the S10/S23 shape):
    /// `counter-reset` and friends can be set from a `style` attribute, which no
    /// sheet-wide scan can see. Recording what the pass actually produced has no
    /// such hole.
    generated_content: bool,
    /// BUG-935 срез 90 — whether the pass that filled this cache recorded any
    /// quote depth. Quote depth is a running document-order counter that a
    /// skipped subtree cannot advance, so unlike counter snapshots it still
    /// switches the spine off for the whole pass.
    quotes_recorded: bool,
    /// BUG-935 срез 90 — every node that carries a counter snapshot in the pass
    /// that filled this cache, plus all of its composed-tree ancestors.
    ///
    /// A snapshot exists exactly where the counter stacks are non-empty, so a
    /// subtree outside this set held no `counter-reset`/`-increment`/`-set` and
    /// no counter in scope: re-walking it can neither record a snapshot nor move
    /// the stacks, which is what lets the spine skip it even though *another*
    /// part of the document uses counters. A single `counter-reset` anywhere
    /// (ria.ru: one `notifications` scope) used to switch the skip off for the
    /// whole document — every forced flush walked all 6000 nodes to re-cascade
    /// four.
    /// PERF-INVALIDATION-S1 — the stylesheet revision the cached matched-rule sets were
    /// recorded against. Rule refs index into the sheet's block lists, so a changed sheet
    /// makes them meaningless: a pass with a different revision must not restrict.
    sheet_revision: Option<lumen_css_parser::StylesheetRevision>,
    counter_scopes: IdSet<NodeId>,
    /// Post-`@container` styles of *boxed* descendants of query containers, written
    /// by `apply_container_styles` at the end of a pass and read as "what last
    /// pass's geometry was computed with" by the next pass's container pass.
    /// Only nodes a rule or `cq*` length touched are tracked; `begin_pass` keeps
    /// them — they are carried state, not per-pass cascade entries.
    cq_boxed: HashMap<NodeId, Arc<ComputedStyle>>,
    /// Last-pass `(content width, content height)` of every `container-type: size`
    /// box — the axes `cq*` units in its descendants resolve against at layout
    /// time. A changed signature forces re-layout even when every restyled
    /// `ComputedStyle` compares equal, because unit resolution is not stored in
    /// the style.
    cq_geom: HashMap<NodeId, (f32, f32)>,
    /// PERF-PSEUDO-CACHE — carried `compute_pseudo_element_style` results.
    /// See [`PseudoCache`]; invalidated per node by `walk` on every recompute.
    pseudo_cache: Arc<PseudoCache>,
}

/// PERF-PSEUDO-CACHE — per-(node, pseudo-name) cache of
/// `style::pseudo::compute_pseudo_element_style` results, carried across
/// passes inside [`CascadeStyles`] exactly like `cq_boxed`/`cq_geom`.
///
/// The pseudo cascade is the second-largest style cost on real pages
/// (`pseudo_style`/`ps_match` ≈ 1.6 s of a habr load): every rebuilt box asks
/// for `::before`/`::after` on its element, and each ask re-runs candidate
/// matching over the pseudo rule indices. The result is a pure function of
/// inputs the incremental cascade already tracks: the node's own and its
/// ancestors' DOM facts (selector matching), the sheet revision, viewport and
/// `dark_mode` (media evaluation), interactive state (state pseudo-classes in
/// the selector chain), and the element's own `ComputedStyle` (inheritance +
/// declaration application).
///
/// Correctness rests on one inclusion: **every input that can flip a pseudo
/// match also forces the element's own restyle**. The restyle machinery's
/// dependency indexes (`build_node_index`, `InvalidationIndex`, state-change
/// roots, sheet-delta roots) are built from *all* selectors of the sheet —
/// pseudo-element subjects contribute their non-pseudo parts to the same key
/// sets — so a DOM/attr/structure/state/sheet change that could alter
/// `a::before`'s match names `a` for recompute, and `walk` drops `a`'s cache
/// entries at that moment ([`CascadeStyles::pseudo_drop_node`]). A node whose
/// element style is merely *reused* therefore provably sees identical pseudo
/// inputs. Viewport/`dark_mode`/sheet-revision/document identity are pinned
/// per node entry, so a media or sheet change misses instead of going stale.
///
/// Entries for detached nodes are never queried again (NodeIds are monotonic)
/// — they cost only memory, bounded by the document's element count.
#[derive(Debug, Default)]
pub struct PseudoCache {
    inner: Mutex<PseudoCacheInner>,
}

#[derive(Debug, Default)]
struct PseudoCacheInner {
    /// Intern table: pseudo request string → dense index used in `by_node`.
    names: HashMap<String, u32>,
    /// `NodeId::raw()` (arena index + generation) → per-node entries — the
    /// same space JS `__nid__` lives in, so [`Self::animation_pseudo_candidates`]
    /// can emit ids the shim consumes directly. Integer keys — [`IdMap`], not
    /// SipHash: `store_matches_bulk` inserts tens of thousands of records per
    /// flush. Raw rather than `index()`: a reused arena slot gets a fresh
    /// generation, so index-keyed entries could serve a dead node's pseudo
    /// style to its successor before `drop_node` ran.
    by_node: IdMap<usize, PseudoNodeCache>,
}

/// Pass-global inputs a pseudo style was computed under — pinned per node
/// entry so a media/sheet/document change misses instead of going stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PseudoPassKey {
    pub rev: lumen_css_parser::StylesheetRevision,
    /// `(width.to_bits(), height.to_bits())`.
    pub vp: [u32; 2],
    pub dark: bool,
    /// `&Document` address — guards the (theoretical) case of a replaced
    /// document reusing node indices; upstream basis gates already force a
    /// full pass there, this is belt-and-braces.
    pub doc: usize,
}

/// The pass-global inputs pseudo styles/matches are computed under — shared
/// by [`PseudoCache::lookup`]/[`PseudoCache::lookup_match`] callers.
pub(crate) fn pseudo_pass_key(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    dark_mode: bool,
) -> PseudoPassKey {
    PseudoPassKey {
        rev: sheet.revision(),
        vp: [viewport.width.to_bits(), viewport.height.to_bits()],
        dark: dark_mode,
        doc: std::ptr::from_ref(doc) as usize,
    }
}

/// Owned, lock-free copy of the match records [`PseudoCache::match_snapshot`]
/// extracted — `names` maps pseudo request → intern index, `entries` is
/// `(node raw id, name intern)` → record.
pub(crate) struct PseudoMatchSnapshot {
    pub(crate) names: HashMap<String, u32>,
    pub(crate) entries: IdMap<(usize, u32), std::sync::Arc<[crate::style::pseudo::PseudoMatch]>>,
}

impl PseudoMatchSnapshot {
    /// This node's record for pseudo `name`, when the snapshot holds one.
    pub(crate) fn get(
        &self,
        node: NodeId,
        name: &str,
    ) -> Option<std::sync::Arc<[crate::style::pseudo::PseudoMatch]>> {
        let idx = *self.names.get(name)?;
        self.entries.get(&(node.raw() as usize, idx)).cloned()
    }
}

/// One node's pseudo styles plus the pass-global inputs they were computed
/// under. A meta mismatch resets the node's entries rather than the whole
/// cache — sheet/viewport changes are rare and coincide with full passes.
#[derive(Debug)]
struct PseudoNodeCache {
    key: PseudoPassKey,
    /// pseudo-name index → computed style (`None` = "no pseudo", also cached).
    styles: IdMap<u32, Option<Arc<ComputedStyle>>>,
    /// PERF-PSEUDO-PRE — pseudo-name index (bare name) → the cascade-sorted
    /// match record `pre_match` produced for this node. Consulted by
    /// `compute_pseudo_element_style_inner` when the pass table is already
    /// gone (box build runs after `pre_match`'s guard drops); invalidated by
    /// the same `pseudo_drop_node` as `styles` — a recomputed node's pseudo
    /// inputs may differ, an untouched node's provably cannot.
    matches: IdMap<u32, Arc<[crate::style::pseudo::PseudoMatch]>>,
}

thread_local! {
    /// PERF-PSEUDO-PRE — the pass's [`PseudoCache`] while box build runs.
    /// `pre_match`'s table is dropped when the cascade returns, but the pseudo
    /// probes it fed live in `build_box`/post-layout passes afterwards; this
    /// slot lets `compute_pseudo_element_style_inner` reach the bulk-loaded
    /// match records without threading `CounterMap` through every caller.
    /// Installed by the `box_tree::entry` functions around the build, cleared
    /// by the guard — a pass that never installs simply misses to sequential.
    static CURRENT_PSEUDO_CACHE: std::cell::RefCell<Option<Arc<PseudoCache>>> =
        const { std::cell::RefCell::new(None) };
}

/// RAII installer for [`CURRENT_PSEUDO_CACHE`]; restores the previous value
/// (usually `None`) on drop, including unwinds.
pub(crate) struct PseudoCacheScope {
    prev: Option<Arc<PseudoCache>>,
}

/// Installs `cache` as the current pseudo match/style store until the
/// returned guard drops.
pub(crate) fn install_pseudo_cache(cache: &Arc<PseudoCache>) -> PseudoCacheScope {
    let prev = CURRENT_PSEUDO_CACHE.with(|c| c.borrow_mut().replace(Arc::clone(cache)));
    PseudoCacheScope { prev }
}

impl Drop for PseudoCacheScope {
    fn drop(&mut self) {
        CURRENT_PSEUDO_CACHE.with(|c| *c.borrow_mut() = self.prev.take());
    }
}

impl PseudoCache {
    /// `Some(inner)` — cached verdict (`None` inside = "no pseudo style").
    /// `None` — nothing cached for this exact input tuple.
    pub fn lookup(
        &self,
        node: NodeId,
        pseudo: &str,
        key: PseudoPassKey,
    ) -> Option<Option<Arc<ComputedStyle>>> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let name = *inner.names.get(pseudo)?;
        let entry = inner.by_node.get(&(node.raw() as usize))?;
        if entry.key != key {
            return None;
        }
        entry.styles.get(&name).cloned()
    }

    /// Records `style` (`None` = "no pseudo") for `(node, pseudo)` under the
    /// given pass inputs, interning `pseudo` on first sight.
    pub fn store(
        &self,
        node: NodeId,
        pseudo: &str,
        key: PseudoPassKey,
        style: Option<ComputedStyle>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let next = inner.names.len() as u32;
        let name = *inner.names.entry(pseudo.to_owned()).or_insert(next);
        let entry = inner.by_node.entry(node.raw() as usize).or_insert_with(|| PseudoNodeCache {
            key,
            styles: IdMap::default(),
            matches: IdMap::default(),
        });
        if entry.key != key {
            entry.key = key;
            entry.styles.clear();
            entry.matches.clear();
        }
        entry.styles.insert(name, style.map(Arc::new));
    }

    /// PERF-PSEUDO-PRE — this node's pre-matched pseudo declarations for the
    /// bare pseudo `name`, under the same pass inputs as [`Self::lookup`].
    /// `None` falls back to the sequential candidate scan.
    pub(crate) fn lookup_match(
        &self,
        node: NodeId,
        name: &str,
        key: PseudoPassKey,
    ) -> Option<Arc<[crate::style::pseudo::PseudoMatch]>> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let name = *inner.names.get(name)?;
        let entry = inner.by_node.get(&(node.raw() as usize))?;
        if entry.key != key {
            return None;
        }
        entry.matches.get(&name).cloned()
    }

    /// Lock-free read view of every pseudo match record valid under `key` —
    /// one mutex acquisition clones the intern table and all matching
    /// `(node, name)` records, so parallel `pre_match` workers can probe
    /// without contending on [`Self::inner`] per lookup.
    pub(crate) fn match_snapshot(&self, key: PseudoPassKey) -> PseudoMatchSnapshot {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries = IdMap::with_capacity_and_hasher(inner.by_node.len(), Default::default());
        for (node_idx, entry) in &inner.by_node {
            if entry.key != key {
                continue;
            }
            for (name_idx, rec) in &entry.matches {
                entries.insert((*node_idx, *name_idx), Arc::clone(rec));
            }
        }
        PseudoMatchSnapshot { names: inner.names.clone(), entries }
    }

    /// Records one sequentially-collected match record — the fallback road's
    /// answer, kept so a repeated probe of the same (node, pseudo) does not
    /// rescan. Same key discipline as [`Self::store`].
    pub(crate) fn store_match(
        &self,
        node: NodeId,
        name: &str,
        key: PseudoPassKey,
        rec: std::sync::Arc<[crate::style::pseudo::PseudoMatch]>,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let next = inner.names.len() as u32;
        let idx = *inner.names.entry(name.to_owned()).or_insert(next);
        let entry = inner.by_node.entry(node.raw() as usize).or_insert_with(|| PseudoNodeCache {
            key,
            styles: IdMap::default(),
            matches: IdMap::default(),
        });
        if entry.key != key {
            entry.key = key;
            entry.styles.clear();
            entry.matches.clear();
        }
        entry.matches.insert(idx, rec);
    }

    /// Bulk-loads `pre_match`'s per-node pseudo records after the walk — the
    /// workers already paid the candidate scan, the sequential pseudo probes
    /// of box build then resolve records instead of re-matching.
    pub(crate) fn store_matches_bulk(
        &self,
        records: crate::style::pseudo::PseudoRecords,
        key: PseudoPassKey,
    ) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // Intern every name first — `names` and `by_node` are both fields of
        // `inner`, so interleaving the two borrows would not compile.
        type Interned = Vec<(usize, Vec<(u32, std::sync::Arc<[crate::style::pseudo::PseudoMatch]>)>)>;
        let interned: Interned = records
            .into_iter()
            .map(|(node, pseudos)| {
                // PERF-PSEUDO-STORE: probe by `&str` first — the sheet has a
                // handful of pseudo names, so nearly every record hits an
                // existing intern and the old `entry(name.to_string())`
                // allocated a `String` per record anyway (~15k allocs/flush).
                let names: Vec<(u32, _)> = pseudos
                    .into_iter()
                    .map(|(name, rec)| {
                        let idx = match inner.names.get(&*name) {
                            Some(&idx) => idx,
                            None => {
                                let next = inner.names.len() as u32;
                                inner.names.insert(name.to_string(), next);
                                next
                            }
                        };
                        (idx, rec)
                    })
                    .collect();
                (node.raw() as usize, names)
            })
            .collect();
        for (node_idx, pseudos) in interned {
            if pseudos.is_empty() {
                continue;
            }
            let entry = inner.by_node.entry(node_idx).or_insert_with(|| PseudoNodeCache {
                key,
                styles: IdMap::default(),
                matches: IdMap::default(),
            });
            if entry.key != key {
                entry.key = key;
                entry.styles.clear();
                entry.matches.clear();
            }
            entry.matches.extend(pseudos);
        }
    }

    /// The [`PseudoCache`] installed for the current box-build pass, if any —
    /// see [`install_current`].
    pub(crate) fn current() -> Option<Arc<PseudoCache>> {
        CURRENT_PSEUDO_CACHE.with(|c| c.borrow().clone())
    }

    /// PERF-ANIM-CANDIDATES — `(NodeId::raw(), "::pseudo")` for every cached
    /// pseudo style that names a CSS animation. Boxless pseudos are covered:
    /// box build computes the pseudo style before deciding whether a box is
    /// generated, so `content: ''` pseudos land here too. Entries under a
    /// stale [`PseudoPassKey`] are included deliberately — the JS side
    /// re-reads the live style, so over-inclusion costs one update while a
    /// miss would drop a running animation from `getAnimations()`.
    pub fn animation_pseudo_candidates(&self) -> Vec<(u32, String)> {
        /// Pseudo bases `document.getAnimations()` can name — the
        /// parameterized kinds (`::part()`, `::slotted()`, …) have no
        /// bare-name spelling and the shim's pseudo sweep never probes them.
        const WANTED: &[&str] = &["before", "after", "marker", "first-line", "first-letter"];
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.by_node.is_empty() {
            return Vec::new();
        }
        // Reverse the intern table once — `names` indices are dense.
        let mut rev: Vec<&str> = vec![""; inner.names.len()];
        for (name, &idx) in &inner.names {
            rev[idx as usize] = name.as_str();
        }
        let mut out = Vec::new();
        for (&node, entry) in &inner.by_node {
            for (&name_idx, style) in &entry.styles {
                let Some(style) = style else { continue };
                if style.animation_names.is_empty() {
                    continue;
                }
                let name = rev[name_idx as usize];
                if WANTED.contains(&name) {
                    out.push((node as u32, format!("::{name}")));
                }
            }
        }
        out
    }

    /// Drops every cached pseudo style of `node` — called by `walk` whenever
    /// the element's own cascade entry is recomputed (see [`PseudoCache`]).
    pub fn drop_node(&self, node: NodeId) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .by_node
            .remove(&(node.raw() as usize));
    }
}

impl CascadeStyles {
    /// An empty cache sized for a document of `elements` styled elements.
    fn with_capacity(elements: usize) -> Self {
        Self {
            entries: IdMap::with_capacity_and_hasher(elements, Default::default()),
            pass: 0,
            visited: 0,
            swept: false,
            generated_content: false,
            quotes_recorded: false,
            sheet_revision: None,
            counter_scopes: IdSet::default(),
            cq_boxed: HashMap::new(),
            cq_geom: HashMap::new(),
            pseudo_cache: Arc::new(PseudoCache::default()),
        }
    }

    /// Post-`@container` boxed-descendant styles from the previous pass.
    pub fn cq_boxed(&self) -> &HashMap<NodeId, Arc<ComputedStyle>> {
        &self.cq_boxed
    }

    /// Query-container geometry signatures from the previous pass.
    pub fn cq_geom(&self) -> &HashMap<NodeId, (f32, f32)> {
        &self.cq_geom
    }

    /// Stores this pass's `@container` carried state.
    pub(crate) fn set_cq_state(
        &mut self,
        boxed: HashMap<NodeId, Arc<ComputedStyle>>,
        geom: HashMap<NodeId, (f32, f32)>,
    ) {
        self.cq_boxed = boxed;
        self.cq_geom = geom;
    }

    /// PERF-PSEUDO-CACHE — the carried pseudo-element style cache.
    pub(crate) fn pseudo_cache(&self) -> &PseudoCache {
        &self.pseudo_cache
    }

    /// The same cache as an `Arc` — for [`install_pseudo_cache`], which needs
    /// shared ownership independent of the `CounterMap` borrow.
    pub(crate) fn pseudo_cache_arc(&self) -> &Arc<PseudoCache> {
        &self.pseudo_cache
    }

    /// Drops `id`'s cached pseudo styles — `walk` calls this for every node
    /// whose own cascade entry is recomputed: a pseudo match reads the same
    /// DOM facts the element match does, so anything that could flip it lands
    /// here first (see [`PseudoCache`]'s doc comment).
    pub(crate) fn pseudo_drop_node(&self, id: NodeId) {
        self.pseudo_cache.drop_node(id);
    }

    /// Start writing a new pass into this carried cache.
    fn begin_pass(&mut self) {
        self.pass = self.pass.wrapping_add(1);
        self.visited = 0;
    }

    /// Take `id`'s entry from the previous pass, restamping it as visited.
    ///
    /// `None` when there is nothing to reuse — no entry at all, or one the
    /// *immediately* preceding pass did not write. Both mean the same thing to
    /// the caller ("recompute"), which is why the ordinal can wrap without
    /// consequence: a mismatch only ever costs a recompute, and
    /// [`Self::finish_pass`] keeps the map exact so a mismatch cannot happen in
    /// the first place.
    ///
    /// BUG-341 S27 — restamp `id`'s entry without reading it, reporting whether
    /// there was one.
    ///
    /// What a pass does to the elements of a subtree it declined to walk. The
    /// walk's own reuse path is this plus an `Arc` clone the caller needs and a
    /// skipped subtree does not: nothing between here and the next pass reads
    /// those styles, so the only thing the pass still owes them is the ordinal.
    /// Keeping that debt paid is what lets the whole S24 invariant — and the
    /// [`Self::finish_pass`] sweep that maintains it — stay exactly as it was
    /// while the traversal above it gets cheaper.
    ///
    /// `false` means the licence to skip was violated: every element inside a
    /// skipped subtree was, by construction, cascaded by the previous pass. See
    /// [`skip_clean_subtree`].
    fn confirm(&mut self, id: NodeId) -> bool {
        let pass = self.pass;
        match self.entries.get_mut(&id) {
            Some(entry) => {
                entry.1 = pass;
                self.visited += 1;
                true
            }
            None => false,
        }
    }

    /// BUG-935 срез 98 — the style the immediately preceding pass cascaded for `id` under
    /// `parent`, without restamping it. `None` when there is none or the node moved since.
    fn peek_prev(&self, id: NodeId, parent: NodeId) -> Option<&Arc<ComputedStyle>> {
        let (style, stamp, prev_parent, _) = self.entries.get(&id)?;
        (stamp.wrapping_add(1) == self.pass && *prev_parent == parent.raw()).then_some(style)
    }

    /// PERF-INVALIDATION-S1 — the rules that matched `id` in the immediately preceding pass
    /// under `parent`; `None` when there is no entry, the node moved, or the pass did not
    /// record them (an entry from before the mechanism existed, or a hand-assembled map).
    fn prev_matched(&self, id: NodeId, parent: NodeId) -> Option<&Arc<[MatchedRule]>> {
        let (_, stamp, prev_parent, matched) = self.entries.get(&id)?;
        if stamp.wrapping_add(1) == self.pass && *prev_parent == parent.raw() {
            matched.as_ref()
        } else {
            None
        }
    }

    /// PERF-FORCE-REUSE — restamp `id`'s carried entry for this pass and hand
    /// back its style. The caller has already proven the reuse legitimate via
    /// [`Self::peek_prev`] (previous pass's stamp, same parent) plus the
    /// matched-rule and inherited-input comparisons `walk` performs — this is
    /// [`Self::reuse`] without re-asking the stamp question, for a node the
    /// delta *did* force into the recompute set.
    fn reuse_stamped(&mut self, id: NodeId) -> Option<Arc<ComputedStyle>> {
        let pass = self.pass;
        let entry = self.entries.get_mut(&id)?;
        entry.1 = pass;
        self.visited += 1;
        Some(Arc::clone(&entry.0))
    }

    /// One hash lookup, where the pre-S24 shape needed three (`contains_key`
    /// for the decision, an index for the value, an insert into the fresh map).
    fn reuse(&mut self, id: NodeId) -> Option<Arc<ComputedStyle>> {
        let pass = self.pass;
        let entry = self.entries.get_mut(&id)?;
        if entry.1.wrapping_add(1) != pass {
            return None;
        }
        entry.1 = pass;
        self.visited += 1;
        Some(Arc::clone(&entry.0))
    }

    /// Record a freshly computed style for `id`, returning the entry it
    /// displaced (the previous pass's style for that node), if any.
    ///
    /// The displaced value is what [`CounterMap::replaced_styles`] keeps for the
    /// graft — see that field.
    ///
    /// Alongside the style, the raw id of the parent it was cascaded under
    /// ([`NO_PARENT`] when there was none).
    /// PERF-INVALIDATION-S1 — `matched` is the rule set the cascade actually applied for this
    /// node (the next restricted pass's licence to skip re-matching the rest).
    fn write(
        &mut self,
        id: NodeId,
        style: Arc<ComputedStyle>,
        parent: NodeId,
        matched: Option<Arc<[MatchedRule]>>,
    ) -> Option<(Arc<ComputedStyle>, u32)> {
        self.visited += 1;
        self.entries
            .insert(id, (style, self.pass, parent.raw(), matched))
            .map(|(prev, _, prev_parent, _)| (prev, prev_parent))
    }

    /// Close the pass: drop every entry it did not visit.
    ///
    /// Skipped entirely when the counts already agree, which is every pass that
    /// removed no node — the whole point of carrying the map. When they do
    /// disagree the sweep is O(entries), i.e. exactly what rebuilding the map
    /// used to cost unconditionally.
    fn finish_pass(&mut self) {
        self.swept = self.entries.len() != self.visited;
        if !self.swept {
            return;
        }
        let pass = self.pass;
        self.entries.retain(|_, (_, stamp, _, _)| *stamp == pass);
    }

    /// How many passes have written into this cache — 0 for one that has only
    /// ever been filled by a full cascade.
    ///
    /// The counter that tells a carried map from a rebuilt one. A pipeline that
    /// goes back to handing each pass a fresh map produces byte-identical
    /// styles, just at the cost this slice removed (the S8 lesson), so the gate
    /// on the carry has to be this and not the cascade output.
    pub fn passes_lived(&self) -> u32 {
        self.pass
    }

    /// Whether the pass that just finished had to evict — see the `swept` field.
    pub fn swept_last_pass(&self) -> bool {
        self.swept
    }

    /// Whether the pass that filled this cache produced any counter snapshot or
    /// quote depth (BUG-341 S26) — see the `generated_content` field.
    pub fn generated_content(&self) -> bool {
        self.generated_content
    }

    /// Record what the pass that just filled `map` produced (BUG-341 S26).
    ///
    /// Called by both cascade entry points once their walk is done, so the fact
    /// travels with the cache to the pass that may skip walking.
    fn note_generated_content(&mut self, any: bool) {
        self.generated_content = any;
    }

    /// Whether the pass that filled this cache recorded a quote depth — see the
    /// `quotes_recorded` field.
    pub fn quotes_recorded(&self) -> bool {
        self.quotes_recorded
    }

    /// PERF-INVALIDATION-S1 — the stylesheet revision the matched-rule sets belong to.
    pub fn sheet_revision(&self) -> Option<lumen_css_parser::StylesheetRevision> {
        self.sheet_revision
    }

    fn note_sheet_revision(&mut self, revision: lumen_css_parser::StylesheetRevision) {
        self.sheet_revision = Some(revision);
    }

    /// The style this cache holds for `id`, if any.
    pub fn get(&self, id: &NodeId) -> Option<&Arc<ComputedStyle>> {
        self.entries.get(id).map(|(style, ..)| style)
    }

    /// Whether this cache holds an entry for `id`.
    pub fn contains_key(&self, id: &NodeId) -> bool {
        self.entries.contains_key(id)
    }

    /// Number of nodes this cache holds a style for.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether this cache is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterate the nodes this cache holds a style for, in arbitrary order.
    pub fn keys(&self) -> impl Iterator<Item = &NodeId> {
        self.entries.keys()
    }

    /// Iterate `(node, style)` pairs in arbitrary order.
    pub fn iter(&self) -> impl Iterator<Item = (&NodeId, &Arc<ComputedStyle>)> {
        self.entries.iter().map(|(id, (style, ..))| (id, style))
    }

    /// PERF-ANIM-CANDIDATES — `(NodeId::raw(), pseudo)` pairs whose computed
    /// style names a CSS animation (`animation-name` ≠ `none`), where `pseudo`
    /// is the `::`-prefixed pseudo-element name or `None` for the element
    /// itself — see [`AnimationCandidates`]. This is the candidate list
    /// `document.getAnimations()`' JS side walks instead of
    /// `querySelectorAll('*')` plus a computed-style read per element per
    /// pseudo-element; ids are `raw()` because that is the space JS `__nid__`
    /// lives in. Iterating every styled node is a field check per entry —
    /// orders cheaper than the DOM walk it replaces.
    pub fn animation_candidates(&self) -> AnimationCandidates {
        let mut out: AnimationCandidates = self
            .iter()
            .filter(|(_, style)| !style.animation_names.is_empty())
            .map(|(id, _)| (id.raw(), None))
            .collect();
        out.extend(
            self.pseudo_cache()
                .animation_pseudo_candidates()
                .into_iter()
                .map(|(nid, pseudo)| (nid, Some(pseudo))),
        );
        out
    }

    /// This cache's contents as a plain map, dropping the pass stamps.
    ///
    /// Only used where a *snapshot* rather than the carrier is wanted — the
    /// flag-off fallback in [`incremental_precompute_counters`]. Carrying the
    /// map is the whole point everywhere else.
    fn into_plain(self) -> HashMap<NodeId, Arc<ComputedStyle>> {
        self.entries.into_iter().map(|(id, (style, ..))| (id, style)).collect()
    }

    /// A cache holding exactly `styles`, as though one pass had just written it.
    ///
    /// For callers that assemble a cascade by hand rather than by walking a
    /// document — the graft's unit gates, which care about one or two nodes.
    pub fn from_plain(styles: HashMap<NodeId, Arc<ComputedStyle>>) -> Self {
        Self {
            entries: styles.into_iter().map(|(id, style)| (id, (style, 0, NO_PARENT, None))).collect(),
            pass: 0,
            visited: 0,
            swept: false,
            // Conservative: a hand-assembled cascade cannot vouch for what the
            // document's generated content looks like, so it never licenses the
            // no-op path.
            generated_content: true,
            quotes_recorded: true,
            sheet_revision: None,
            counter_scopes: IdSet::default(),
            cq_boxed: HashMap::new(),
            cq_geom: HashMap::new(),
            pseudo_cache: Arc::new(PseudoCache::default()),
        }
    }
}

impl std::ops::Index<&NodeId> for CascadeStyles {
    type Output = Arc<ComputedStyle>;

    #[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn index(&self, id: &NodeId) -> &Arc<ComputedStyle> {
        self.get(id).expect("no cascade entry for node")
    }
}

impl<'a> IntoIterator for &'a CascadeStyles {
    type Item = (&'a NodeId, &'a Arc<ComputedStyle>);
    type IntoIter = Box<dyn Iterator<Item = Self::Item> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

impl PartialEq for CascadeStyles {
    /// Compares the cascade *result*, not the bookkeeping: the pass ordinals are
    /// an artefact of how many passes a map has lived through, and the
    /// `incr == full` differential tests compare a carried map against a
    /// freshly built one by construction.
    fn eq(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .all(|(id, (style, ..))| other.get(id).is_some_and(|o| style == o))
    }
}

impl Eq for CascadeStyles {}

/// BUG-341 S24 — the cascade as it stood *before* the current pass, for
/// [`crate::incremental::graft_geometry_with_cascade`].
///
/// Since S24 the live map holds this pass's values, so "what did the box in
/// `prev` get built from" is answered by the displaced entries first and the
/// live map second: a node this pass recomputed is in `replaced`, and every node
/// it reused is unchanged in `current` by definition.
#[derive(Clone, Copy)]
pub struct PrevCascade<'a> {
    /// This pass's cache — correct for every node the pass did not recompute.
    current: &'a CascadeStyles,
    /// What the pass displaced — correct for every node it did recompute.
    /// `None` when `current` *is* the previous cascade, untouched.
    replaced: Option<&'a HashMap<NodeId, Arc<ComputedStyle>>>,
}

impl<'a> PrevCascade<'a> {
    /// The style the previous pass cascaded for `id`, if it had one.
    ///
    /// Takes `self` by value (the type is [`Copy`]) so the borrow it hands back
    /// is tied to the maps, not to a copy of the two pointers.
    pub fn get(self, id: &NodeId) -> Option<&'a Arc<ComputedStyle>> {
        self.replaced.and_then(|r| r.get(id)).or_else(|| self.current.get(id))
    }

    /// Whether the previous pass cascaded a style for `id` at all.
    ///
    /// The distinction matters to the graft's last-resort probe for anonymous
    /// boxes, which are keyed by a text node the cascade never visits.
    pub fn contains_key(&self, id: &NodeId) -> bool {
        self.replaced.is_some_and(|r| r.contains_key(id)) || self.current.contains_key(id)
    }

    /// A view over a cascade the current pass has not displaced anything from.
    ///
    /// For callers holding the previous pass's cache directly rather than the
    /// [`CounterMap`] that rewrote it.
    pub fn unchanged(current: &'a CascadeStyles) -> Self {
        Self { current, replaced: None }
    }
}

/// Document-order snapshot of CSS generated-content state.
///
/// Holds both the per-element counter snapshots (after own reset/increment,
/// before children — for `counter()` / `counters()`) and the quote-nesting
/// depth index for each `open-quote` / `close-quote` occurrence in document
/// order (for the `quotes` property).
#[derive(Default)]
pub struct CounterMap {
    /// `NodeId` → counter snapshot used by `counter()` / `counters()`.
    nodes: HashMap<NodeId, CounterSnapshot>,
    /// BUG-1368 — `(NodeId, slot)` → counter state as the `::before` / `::after`
    /// pseudo-element sees it: after the pseudo-element's own counter properties
    /// and, for `::after`, after the element's children. Absent when `nodes`
    /// already is that state (see [`Self::counters_for`]).
    pseudo_counters: HashMap<(NodeId, QuoteSlot), CounterSnapshot>,
    /// `(NodeId, slot)` → ordered list of quote-nesting depth indices, one per
    /// `open-quote` / `close-quote` item in that slot's `content` (in order).
    /// `no-open-quote` / `no-close-quote` adjust depth but emit no entry.
    quotes: HashMap<(NodeId, QuoteSlot), Vec<usize>>,
    /// BUG-284: `NodeId` → the `ComputedStyle` this traversal already computed
    /// for it. `build_box` walks the same document in the same order with the
    /// same `inherited` chain (pure function of doc/sheet/viewport/dark_mode),
    /// so its own `compute_style(id, ...)` call would recompute an identical
    /// result — reusing this cache skips a second full cascade pass per node.
    ///
    /// BUG-341 S9: behind an [`Arc`] because this map has three consumers that
    /// each used to deep-copy a whole `ComputedStyle` per node — the incremental
    /// cascade's reuse path (`walk` below), the per-cycle snapshot the pipeline
    /// keeps for the next delta, and this map's own insert. All three are now
    /// refcount bumps. Nothing mutates a cached style in place, so the sharing
    /// is unobservable.
    ///
    /// BUG-341 S24: and the map itself is now *carried* from pass to pass
    /// ([`CascadeStyles`]) rather than rebuilt — see that type's doc comment.
    styles: CascadeStyles,
    /// CQ-SCROLL-STATE: the cascaded style of every box-less element (inline,
    /// `display: none`/`contents`) inside an `@container` query container, with the
    /// matching `@container` rules applied. Filled by `apply_container_styles`
    /// after layout; read by `collect_computed_styles` / `collect_custom_properties_for`.
    /// Kept apart from [`Self::styles`], which is the reference the incremental
    /// cascade must reproduce bit for bit.
    cq_boxless: HashMap<NodeId, Arc<ComputedStyle>>,
    /// CSS Anchor Positioning L1 §4.3 — for each anchor-positioned box, the scroll containers it
    /// follows beyond its own box ancestors (see [`LayoutBox::anchor_scroll`]); filled by
    /// `apply_anchor_positions`, read by the embedder to shift `getBoundingClientRect`.
    anchor_scrollers: crate::AnchorScrollers,
    /// BUG-341 S24 — for every entry this pass overwrote, the value it replaced.
    ///
    /// Carrying `styles` across passes means a recomputed node's *previous*
    /// style is no longer sitting in a separate map for
    /// [`crate::incremental::graft_geometry_with_cascade`] to compare against:
    /// the entry now holds this pass's value, and the freshly built box holds
    /// the very same allocation, so the graft's pointer test would report
    /// "unchanged" for exactly the nodes whose style *did* change — a box kept
    /// at last pass's geometry under a new style, i.e. visible corruption.
    ///
    /// So the pass records what it displaced instead of preserving a whole copy
    /// of what it did not (the S22 shape): one entry per recomputed node — one
    /// on a keystroke cycle, none on a hover flip — read through
    /// [`CounterMap::prev_cascade`]. Dropped with this `CounterMap`; only
    /// `styles` travels on.
    replaced_styles: HashMap<NodeId, Arc<ComputedStyle>>,
    /// BUG-341 S4: `NodeId`s whose own `ComputedStyle` AND entire descendant
    /// subtree are byte-identical to the previous pass (`walk`'s
    /// `must_recompute` was `false` for every node in the subtree), and
    /// (BUG-341 S16) which contain no content-mutated node per
    /// [`RestyleDelta::content_dirty`]. Populated only when that record is
    /// complete ([`ContentDirty::tracked`]). `build_box_or_reuse` (in
    /// `box_tree.rs`) treats membership as a licence to clone the whole
    /// `LayoutBox` subtree from the previous pass instead of rebuilding it —
    /// see that function's doc comment for why content dirtiness (not style
    /// equality alone) is the correctness precondition.
    clean_subtrees: IdSet<NodeId>,
    /// BUG-935 срез 102 — `NodeId`s whose whole subtree differs from the previous pass in
    /// `custom_props` alone ([`crate::custom_flow`]) and whose content is untouched. Such a
    /// subtree moves no geometry — a custom property reaches layout only through the `var()` the
    /// cascade already expanded — so the box build carries it over exactly like a
    /// [`Self::clean_subtrees`] entry *and* the graft reuses its geometry. The one difference is
    /// that the carried boxes still hold the previous styles' `custom_props`, so
    /// `build_box_or_reuse` refreshes them from this pass's cascade. Kept out of
    /// `clean_subtrees` because `ScopedCollection` reads that set as "the published maps are still
    /// right", which is exactly what is *not* true for a custom-property change.
    custom_only_subtrees: IdSet<NodeId>,
    /// BUG-935 срез 78 — the ids the incremental box build took out of the previous tree's dirty
    /// area ([`crate::incremental::ReleasedIds`]); `None` for a pass that did not record them.
    released: Option<crate::incremental::ReleasedIds>,
    /// THREAD-4 срез 2 — intra-pass structural memo, reset every pass (`style::share_cache`).
    share_cache: ShareCache,
}

impl CounterMap {
    /// An empty map sized for a document of `elements` styled elements.
    ///
    /// BUG-341 S23: `styles` and `clean_subtrees` take one entry per element
    /// and are built from scratch every pass, so a default-capacity map rehashes
    /// its way up to ~830 entries — moving roughly as many entries again as it
    /// finally holds. The two counter-related maps are left at zero: a document
    /// without counters or quotes never inserts into them at all.
    fn with_capacity(elements: usize) -> Self {
        Self {
            styles: CascadeStyles::with_capacity(elements),
            clean_subtrees: IdSet::with_capacity_and_hasher(elements, Default::default()),
            ..Self::default()
        }
    }

    /// BUG-341 S26 — the map a walk over an unchanged document would have
    /// produced, without walking it. See [`incremental_precompute_counters`].
    ///
    /// `clean_subtrees` holds the document root's **element** children and
    /// nothing else, which is not a shortcut but the exact outcome: a walk would
    /// put every one of the document's elements in the set, and the set's only
    /// consumer, [`crate::incremental::extract_clean_subtrees`], stops at the
    /// topmost member it meets and moves that whole subtree. On any document
    /// that is `<html>`. Non-elements are excluded for the same reason the walk
    /// excludes them: it records a node as clean only on its element branch, so
    /// a doctype or comment child of the root is not in the set a walk would
    /// build, and admitting one here would hand the reuse index a box the
    /// mechanism has never had to handle.
    ///
    /// `nodes`, `quotes` and `replaced_styles` stay empty: the first two because
    /// the licence for this path is that the previous pass produced none, the
    /// third because nothing was recomputed, so nothing was displaced.
    fn carried_unchanged(doc: &Document, flat: &FlatTree, styles: CascadeStyles) -> Self {
        let roots = flat.children_of(doc, doc.root());
        let mut clean_subtrees = IdSet::with_capacity_and_hasher(roots.len(), Default::default());
        for &child in roots {
            if matches!(doc.get(child).data, NodeData::Element { .. }) {
                clean_subtrees.insert(child);
            }
        }
        Self { styles, clean_subtrees, ..Self::default() }
    }

    /// BUG-341 S24 — a map that continues the carried cascade cache `styles`
    /// instead of starting a new one.
    fn continuing(mut styles: CascadeStyles, elements: usize) -> Self {
        styles.begin_pass();
        Self {
            styles,
            clean_subtrees: IdSet::with_capacity_and_hasher(elements, Default::default()),
            ..Self::default()
        }
    }

    /// Returns the counter snapshot for `id`, if any.
    pub fn counters(&self, id: NodeId) -> Option<&CounterSnapshot> {
        self.nodes.get(&id)
    }

    /// BUG-1368 — the counter state `id`'s `::before` / `::after` (`slot`) reads
    /// in its `content`.
    pub fn counters_for(&self, id: NodeId, slot: QuoteSlot) -> Option<&CounterSnapshot> {
        self.pseudo_counters.get(&(id, slot)).or_else(|| self.nodes.get(&id))
    }

    /// Returns the ordered quote-depth indices for the given `(id, slot)`'s
    /// generated content. Empty slice when the slot has no quote items.
    pub fn quote_depths(&self, id: NodeId, slot: QuoteSlot) -> &[usize] {
        self.quotes.get(&(id, slot)).map_or(&[][..], |v| v.as_slice())
    }

    /// Returns the `ComputedStyle` this map's traversal computed for `id`, if
    /// any (BUG-284 cascade-reuse cache — see the `styles` field).
    pub fn style_for(&self, id: NodeId) -> Option<&ComputedStyle> {
        self.styles.get(&id).map(|s| &**s)
    }

    /// BUG-341 S24 — the cascade as the *previous* pass left it, for the graft.
    ///
    /// See [`Self::replaced_styles`] for why this is not simply [`Self::styles`]
    /// any more.
    pub fn prev_cascade(&self) -> PrevCascade<'_> {
        PrevCascade { current: &self.styles, replaced: Some(&self.replaced_styles) }
    }

    /// What this pass displaced from the carried cache (BUG-341 S24): for every
    /// node it recomputed, the style the previous pass had cascaded for it.
    ///
    /// The graft reads it through [`Self::prev_cascade`]; exposed on its own so
    /// a census can ask the question it is the exact answer to — "of the nodes
    /// that re-cascaded, how many really ended up with a different style".
    pub fn replaced_styles(&self) -> &HashMap<NodeId, Arc<ComputedStyle>> {
        &self.replaced_styles
    }

    /// BUG-341 S26 — stamp the carried cache with whether this pass produced any
    /// generated content, so a later pass knows whether it may skip its walk.
    ///
    /// Called by both cascade entry points, never by the no-op path itself: that
    /// path did not walk, so it has nothing new to say and must leave the fact
    /// exactly as the pass that did walk left it.
    fn record_generated_content(&mut self, doc: &Document, flat: &FlatTree) {
        let any = !self.nodes.is_empty() || !self.quotes.is_empty() || !self.pseudo_counters.is_empty();
        self.styles.note_generated_content(any);
        // BUG-935 срез 90: which parts of the document held counters, for the
        // spine's per-subtree licence. The climb stops at the first node already
        // in the set, so the chains share their tails.
        // BUG-1368: pseudo-element counter state is recorded by the same probe as quotes,
        // so it arms the same "walk everything" licence.
        self.styles.quotes_recorded = !self.quotes.is_empty() || !self.pseudo_counters.is_empty();
        let mut scopes = IdSet::with_capacity_and_hasher(self.nodes.len() * 4, Default::default());
        // PERF-SPINE-QUOTES: quote producers join the climb too — `quotes`
        // is rebuilt by the walk exactly like `nodes`, so a subtree holding
        // one must never be spine-skipped (`skip_clean_subtree` reads this
        // set). Without it `restyle_spine` had to deny the licence
        // document-wide whenever the sheet could produce quotes at all.
        for &id in self
            .nodes
            .keys()
            .chain(self.pseudo_counters.keys().map(|(id, _)| id))
            .chain(self.quotes.keys().map(|(id, _)| id))
        {
            let mut cur = Some(id);
            while let Some(n) = cur.filter(|n| scopes.insert(*n)) {
                cur = flat.parent_of(doc, n);
            }
        }
        self.styles.counter_scopes = scopes;
    }

    /// Hand the carried cascade cache on to the next pass (BUG-341 S24).
    ///
    /// The pipeline persists this as the next cycle's
    /// [`RestyleDelta::prev_styles`]; it used to clone the whole map to do so.
    pub fn into_styles(self) -> CascadeStyles {
        self.styles
    }

    /// Like [`Self::style_for`], but hands back the shared allocation itself.
    ///
    /// BUG-341 S12: `build_box` stores the cascade result straight into
    /// `LayoutBox::style` (now an `Arc<ComputedStyle>`), so the cache entry can
    /// be shared rather than deep-copied per node — a 3.2 KB struct with ~30
    /// heap fields, built once per node and previously copied once more into
    /// every box. The few build-time rewrites (image intrinsic hints, marker
    /// styles) take their copy via `Arc::make_mut`.
    pub fn style_arc(&self, id: NodeId) -> Option<Arc<ComputedStyle>> {
        self.styles.get(&id).cloned()
    }

    /// PERF-PSEUDO-CACHE — the carried pseudo-element style cache. Box-tree
    /// callers pass it to `style::pseudo::compute_pseudo_element_style_cached`;
    /// `walk` invalidates entries through [`CascadeStyles::pseudo_drop_node`].
    pub fn pseudo_cache(&self) -> &PseudoCache {
        self.styles.pseudo_cache()
    }

    /// The same cache as an `Arc` — see [`CascadeStyles::pseudo_cache_arc`].
    pub(crate) fn pseudo_cache_arc(&self) -> &Arc<PseudoCache> {
        self.styles.pseudo_cache_arc()
    }

    /// The style of a box-less element: the one `apply_container_styles` left after
    /// applying `@container` rules when the element sits inside a query container,
    /// the plain cascade result otherwise.
    pub fn boxless_style(&self, id: NodeId) -> Option<Arc<ComputedStyle>> {
        self.cq_boxless.get(&id).cloned().or_else(|| self.style_arc(id))
    }

    /// Box-less elements restyled by `@container` rules (see [`Self::boxless_style`]).
    pub fn cq_boxless(&self) -> &HashMap<NodeId, Arc<ComputedStyle>> {
        &self.cq_boxless
    }

    /// Stores this pass's `@container` carried state — post-rule styles of boxed
    /// descendants and query-container geometry signatures — into the carried
    /// cascade cache, so the next pass's container pass can diff against them.
    pub(crate) fn set_cq_state(
        &mut self,
        boxed: HashMap<NodeId, Arc<ComputedStyle>>,
        geom: HashMap<NodeId, (f32, f32)>,
    ) {
        self.styles.set_cq_state(boxed, geom);
    }

    /// Scroll containers each anchor-positioned box follows, keyed by `NodeId::index()` →
    /// `(NodeId::raw(), follows x, follows y)` of the containers (see [`crate::collect_anchor_scrollers`]).
    pub fn anchor_scrollers(&self) -> &crate::AnchorScrollers {
        &self.anchor_scrollers
    }

    /// Stores the anchor scroll containers of this layout pass.
    pub(crate) fn set_anchor_scrollers(&mut self, map: crate::AnchorScrollers) {
        self.anchor_scrollers = map;
    }

    /// Stores the `@container`-restyled box-less elements of this layout pass.
    pub(crate) fn set_cq_boxless(&mut self, styles: HashMap<NodeId, Arc<ComputedStyle>>) {
        self.cq_boxless = styles;
    }

    /// Returns the full per-node `ComputedStyle` cascade cache (BUG-341 S2).
    ///
    /// The map the full cascade produced, keyed by `NodeId`. It is the reference
    /// the incremental cascade (BUG-341 S3+) must reproduce bit-for-bit; the
    /// `incr == full` differential tests compare two such maps directly.
    pub fn styles(&self) -> &CascadeStyles {
        &self.styles
    }

    /// How many per-node counter snapshots this map actually stores
    /// (BUG-341 S23 census hook).
    ///
    /// Not derivable from [`Self::styles`]'s size any more: a node whose
    /// counter stacks are empty stores nothing, so on a document with no
    /// counters this is zero while `styles` holds one entry per element. A
    /// census that assumes the two match would keep reporting the cost this
    /// slice removed.
    pub fn counter_snapshot_count(&self) -> usize {
        self.nodes.len()
    }

    /// Returns the whole-subtree-unchanged node set (BUG-341 S4) — see the
    /// `clean_subtrees` field doc for the correctness precondition
    /// (`RestyleDelta::content_dirty`) that gates population.
    pub fn clean_subtrees(&self) -> &IdSet<NodeId> {
        &self.clean_subtrees
    }

    /// BUG-935 срез 102 — the subtrees that differ from the previous pass in `custom_props`
    /// alone; the box build may carry them over but must refresh their styles — see the
    /// `custom_only_subtrees` field doc.
    pub fn custom_only_subtrees(&self) -> &IdSet<NodeId> {
        &self.custom_only_subtrees
    }

    /// BUG-935 срез 78 — records the ids [`crate::incremental::ReleasedIds`] names for this pass.
    pub(crate) fn set_released(&mut self, released: crate::incremental::ReleasedIds) {
        self.released = Some(released);
    }

    /// BUG-935 срез 78 — takes the ids the pass released from the previous tree's dirty area, if it
    /// recorded them.
    pub fn take_released(&mut self) -> Option<crate::incremental::ReleasedIds> {
        self.released.take()
    }
}

/// Mutable state threaded through the pre-order DOM traversal.
#[derive(Default)]
struct CounterCtx {
    /// name → stack of scope values (innermost = last).
    stacks: HashMap<String, Vec<i32>>,
    /// Running quote-nesting depth in document order (CSS Content L3 §3.2).
    quote_depth: usize,
    /// BUG-341 S10 — whether the stylesheet can produce quote content at all
    /// (`style::sheet_has_quote_content`, decided once per pass). When false,
    /// `walk` skips its per-node `::before`/`::after` probe: that probe exists
    /// only to advance `quote_depth`, and without a quote anywhere in the sheet
    /// it can never record one. BUG-1368: the probe also applies the pseudo-
    /// elements' own counter properties, so a sheet that declares them on
    /// `::before`/`::after` (`style::sheet_has_pseudo_counters`) arms it too. Lives here rather than as a `walk` parameter
    /// because it is per-pass state like the counter stacks themselves.
    pseudo_probe: bool,
    /// Whether the sheet can style `::scroll-marker` at all
    /// (`style::sheet_targets_pseudo(.., "scroll-marker")`, per pass) — arms the
    /// per-node scroll-marker counter probe in `walk`. Approximates spec order:
    /// a marker's counter properties apply at its *target's* position in tree
    /// order, not at the marker group's (the group is a sibling of the scroll
    /// container, so exact placement needs layout info the counter walk lacks).
    sm_probe: bool,
    /// BUG-1395 — innermost `contain: style` boundary: per counter name, how many instances
    /// were on its stack when the boundary was entered (after the element's own
    /// `counter-reset`). `None` outside any boundary. An increment/set that finds no instance
    /// above this floor instantiates a new one instead of touching the outer counter
    /// (CSS Containment L2 §3.4 — style containment scopes `counter-increment`/`-set`).
    floor: Option<HashMap<String, usize>>,
    /// BUG-1395 — names of the instances [`Self::ensure_instance`] created, in creation order.
    /// A new instance is scoped to its element's parent subtree (the element, its descendants
    /// and following siblings), so `walk` pops what its children logged once they are done.
    fresh_log: Vec<String>,
}

impl CounterCtx {
    /// BUG-1395 — inside a `contain: style` boundary, make sure `name` has an instance that
    /// belongs to the boundary: one created here, not an outer counter.
    fn ensure_instance(&mut self, name: &str) {
        let Some(floor) = &self.floor else { return };
        let stack = self.stacks.entry(name.to_owned()).or_default();
        if stack.len() <= floor.get(name).copied().unwrap_or(0) {
            stack.push(0);
            self.fresh_log.push(name.to_owned());
        }
    }

    /// BUG-1395 — drop the instances created since `mark` (see [`Self::fresh_log`]).
    fn pop_fresh(&mut self, mark: usize) {
        while self.fresh_log.len() > mark {
            let Some(name) = self.fresh_log.pop() else { break };
            if let Some(stack) = self.stacks.get_mut(&name) {
                stack.pop();
                if stack.is_empty() {
                    self.stacks.remove(&name);
                }
            }
        }
    }

    /// BUG-1395 — enter a `contain: style` element: returns the state `leave_style_boundary`
    /// puts back.
    fn enter_style_boundary(&mut self) -> (Option<HashMap<String, usize>>, usize) {
        let floor = self.stacks.iter().map(|(n, s)| (n.clone(), s.len())).collect();
        (self.floor.replace(floor), self.quote_depth)
    }

    /// BUG-1395 — leave a `contain: style` element: quotes opened inside do not stay open.
    fn leave_style_boundary(&mut self, saved: (Option<HashMap<String, usize>>, usize)) {
        self.floor = saved.0;
        self.quote_depth = saved.1;
    }

    /// Push new scope(s) from `counter-reset`. Returns the list of names that were reset
    /// so the caller can pop them later.
    fn apply_reset(&mut self, resets: &[(String, i32)]) {
        for (name, val) in resets {
            self.stacks.entry(name.clone()).or_default().push(*val);
        }
    }

    /// Increment top-of-stack for each entry in `counter-increment`. Auto-creates a
    /// counter with value 0 if it has never been reset.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn apply_increment(&mut self, increments: &[(String, i32)]) {
        for (name, val) in increments {
            self.ensure_instance(name);
            let stack = self.stacks.entry(name.clone()).or_default();
            if stack.is_empty() {
                stack.push(0);
            }
            *stack.last_mut().unwrap() += val;
        }
    }

    /// Set top-of-stack to the given value for each entry in `counter-set`
    /// (CSS Lists L3 §4). Auto-creates the counter (with the set value as its
    /// only scope) if it has never been reset — `counter-set` on a non-existent
    /// counter acts as though it created the counter.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn apply_set(&mut self, sets: &[(String, i32)]) {
        for (name, val) in sets {
            self.ensure_instance(name);
            let stack = self.stacks.entry(name.clone()).or_default();
            if stack.is_empty() {
                stack.push(*val);
            } else {
                *stack.last_mut().unwrap() = *val;
            }
        }
    }

    /// BUG-1368 — apply a pseudo-element's own `counter-reset`, `counter-increment`
    /// and `counter-set`, in that order (CSS Lists L3 §4).
    fn apply_counter_props(&mut self, ps: &ComputedStyle) {
        self.apply_reset(&ps.counter_reset);
        self.apply_increment(&ps.counter_increment);
        self.apply_set(&ps.counter_set);
    }

    /// Snapshot the current stacks for this node.
    fn snapshot(&self) -> CounterSnapshot {
        self.stacks.clone()
    }

    /// Pop the scopes that were pushed by `apply_reset` for the given reset list.
    fn pop_reset(&mut self, resets: &[(String, i32)]) {
        for (name, _) in resets {
            if let Some(stack) = self.stacks.get_mut(name) {
                stack.pop();
                if stack.is_empty() {
                    self.stacks.remove(name);
                }
            }
        }
    }
}

/// BUG-1368 — whether `ps` declares any of `counter-reset`/`-increment`/`-set`.
fn has_counter_props(ps: &ComputedStyle) -> bool {
    !ps.counter_reset.is_empty() || !ps.counter_increment.is_empty() || !ps.counter_set.is_empty()
}

/// BUG-1368 — whether a `content` value contains `counter()` / `counters()`.
fn content_reads_counters(content: &Content) -> bool {
    matches!(content, Content::Items(items)
        if items.iter().any(|i| matches!(i, ContentItem::Counter { .. } | ContentItem::Counters { .. })))
}

/// Build a `CounterMap` by walking the DOM in pre-order.
///
/// Each element's snapshot captures counter state after its own `counter-reset`
/// and `counter-increment`, before any children are processed. This is the correct
/// state for resolving `counter()` in `::before` content.
/// Precomputes CSS counter values for the entire document tree.
/// `dark_mode` is forwarded to `@media (prefers-color-scheme: dark)` matching
/// during style computation so counter-related styles resolve correctly.
pub fn precompute_counters(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    flat: &FlatTree,
    dark_mode: bool,
) -> CounterMap {
    let _cq_scope = cq_doc_guard(doc);
    let root_style = ComputedStyle::root();
    let mut ctx = CounterCtx {
        pseudo_probe: crate::style::sheet_has_quote_content(sheet, viewport, dark_mode)
            || crate::style::sheet_has_pseudo_counters(sheet, viewport, dark_mode),
        sm_probe: crate::style::sheet_targets_pseudo(sheet, viewport, dark_mode, "scroll-marker"),
        ..CounterCtx::default()
    };
    let mut map = CounterMap::with_capacity(doc.node_count());
    let t = std::time::Instant::now();
    // LOAD-6: match the whole document in parallel first, so the sequential walk below
    // re-applies declarations instead of scanning candidate rules (see `style::pre_match`).
    // Counted in `walk_ns`: it is part of the cascade stage now.
    let _pre_matched = crate::style::pre_match::install(doc, sheet, viewport, dark_mode, flat);
    {
        // The same scope the incremental walk reports under (BUG-1837): before it, the walk
        // was the unlabelled rest of this stage.
        let _prof = lumen_core::profile::scope("cascade_walk");
        walk(doc, sheet, doc.root(), &root_style, viewport, flat, &mut ctx, &mut map, dark_mode, None, false, doc.root(), false, false, None);
    }
    // PERF-PSEUDO-PRE: hand the workers' pseudo match records to the pass's
    // PseudoCache before the table drops — box build probes them afterwards.
    let pseudo_records = _pre_matched.pseudo_records();
    drop(_pre_matched);
    if !pseudo_records.is_empty() {
        map.styles
            .pseudo_cache()
            .store_matches_bulk(pseudo_records, pseudo_pass_key(doc, sheet, viewport, dark_mode));
    }
    note_walk_ns(t.elapsed().as_nanos() as u64);
    map.styles.note_sheet_revision(sheet.revision());
    map.record_generated_content(doc, flat);
    map
}

/// BUG-341 S3 — incremental-cascade root-set + reuse cache (brief §3/§4).
///
/// Passed to [`incremental_precompute_counters`]. Every node in `dirty_roots`,
/// and every descendant reached from it via [`FlatTree::children_of`] (i.e.
/// its whole subtree), gets a fresh `compute_style` call; every other node
/// reuses its entry from `prev_styles` verbatim. A node absent from
/// `prev_styles` (freshly inserted since the snapshot was taken) always
/// recomputes even when not in `dirty_roots`, since there is nothing to reuse.
///
/// Callers derive `dirty_roots` conservatively via
/// [`crate::style::restyle_root_set_for_state_change`] (interactive-state
/// transitions) or [`crate::style::restyle_root_set_for_node_change`] (DOM
/// attribute/class/structural changes) — see brief §4 for the invalidation
/// model these implement.
pub struct RestyleDelta<'a> {
    /// The previous cascade's per-node style cache — [`CounterMap::styles`]
    /// from an earlier full or incremental pass over the same document.
    ///
    /// BUG-341 S24: **moved in**, not borrowed. The pass rewrites the entries it
    /// recomputes in place and hands the same map back inside its
    /// [`CounterMap`]; a caller that needs the previous cascade afterwards
    /// reads it through [`CounterMap::prev_cascade`], which also knows what this
    /// pass displaced.
    pub prev_styles: CascadeStyles,
    /// Root nodes whose entire subtree must be re-cascaded.
    pub dirty_roots: HashSet<NodeId>,
    /// BUG-935 срез 60 — nodes whose *child list* changed and nothing else did. Each is
    /// re-cascaded together with its direct children; the walk descends below a child
    /// only when that child's style came out different, when it was *moved* here from
    /// another parent (its descendants were matched against another ancestor chain), or
    /// when the child is itself in [`Self::dirty_roots`]. The caller lists in
    /// `dirty_roots` the children a selector reads through their own position
    /// ([`crate::style::restyle_roots_for_node_changes`] does).
    ///
    /// Only sound together with a complete content record — see [`restyle_spine`], which
    /// is where an unlisted container would otherwise be skipped.
    pub shallow_roots: HashSet<NodeId>,
    /// BUG-935 срез 73 — single elements re-cascaded on their own: the node alone, and
    /// below it only what a shallow root's child gets — its subtree when its style
    /// came out different, when it moved from another parent, or when it is listed
    /// elsewhere in the delta. The caller lists here the descendants of a shallow
    /// root that a changed `class`/`id`/attribute can reach through a selector
    /// ([`crate::style::NodeRestyleIndex::affected_descendants`]) — the rest of that
    /// subtree is proven untouched and is not entered.
    pub point_roots: HashSet<NodeId>,
    /// BUG-341 S16: which nodes had their *content* — the things `build_box`
    /// reads that the cascade cannot see (text-node data, child lists,
    /// attributes) — mutated since `prev_styles` was taken. See
    /// [`ContentDirty`] for the three states and their contracts.
    ///
    /// Replaces S4's document-wide `dom_content_stable: bool`. That flag was
    /// all-or-nothing: one changed omnibox text node disabled box reuse for
    /// every one of chrome's 318 boxes, including the ~300 the mutation came
    /// nowhere near.
    ///
    /// One known residual gap, unchanged from S4: a CSS rule that conditions
    /// `counter-reset`/`counter-increment`/`counter-set` on a dynamic pseudo-
    /// class (e.g. `li:hover { counter-increment: item 2; }`) could change a
    /// *later, otherwise-clean* sibling's rendered counter text without
    /// changing that sibling's own `ComputedStyle`. This is not exercised
    /// anywhere in this codebase's CSS and is accepted as an unhandled exotic
    /// edge case for v1 (see BUG-341 "S4" notes) rather than blocking the
    /// common case on a full counter-snapshot equality check.
    pub content_dirty: ContentDirty<'a>,
    /// PERF-INVALIDATION-S1 — the rules this flush's changes can flip, from
    /// [`crate::style::InvalidationIndex`]. `None` keeps the full candidate list for every
    /// recompute (the wide road): a structural/unattributed change, a `class`/`id` write
    /// with no recorded old value, a changed stylesheet, a document with author shadow
    /// roots. `Some` lets a node recompute from its previous pass's matched set plus these
    /// rules — the same style, without re-matching the rest of the candidate list.
    pub invalidation: Option<InvalidatedRules>,
    /// PERF-FORCE-REUSE — nodes whose own attributes were written this flush
    /// ([`crate::style::NodeChange::Attr`]/`AttrFrom`) or whose change the
    /// tracker could not name (`Unattributed`). The forced-reuse licence must
    /// not fire on such a node or below it: procedural UA/quirks passes read
    /// *ancestor* attributes that neither the matched-rule record nor the
    /// inherited-style comparison can see — `<td>`/`<th>` padding resolves
    /// the nearest ancestor `<table>`'s `cellpadding`, `<li>`'s implicit
    /// counter reads its parent `<ol>`'s `reversed`. A `class`/`id`/`style`
    /// write on a mid-level container would otherwise leave stale values
    /// below it.
    ///
    /// `ChildList`/`ChildListEnds` are deliberately absent: helpers read
    /// attributes and tags, not child lists — and where a child list does
    /// feed a style (`<ol reversed>` counting its `<li>`s for `counter-reset`)
    /// the change lands on the container's own `ComputedStyle`, which the
    /// inherited-equality check already observes.
    ///
    /// `None` — the caller cannot enumerate this flush's attribute writes
    /// (chrome-UI trackers, hand-built deltas): the forced-reuse licence
    /// stays off entirely rather than guess.
    pub attr_changed: Option<IdSet<NodeId>>,
}

impl RestyleDelta<'_> {
    /// BUG-341 S26 — whether this delta states that nothing at all changed.
    ///
    /// Not "nothing much": every one of the three inputs the cascade reads must
    /// positively say so. An empty root set means no node's selector match can
    /// have flipped; [`ContentDirty::nothing_changed`] means no node's text,
    /// children or attributes moved; and a non-empty carried cache means there
    /// is a previous cascade to keep at all (the first incremental pass after a
    /// full one gets its map from that full pass, so this is only false when
    /// there is genuinely nothing to reuse).
    ///
    /// When it holds, `walk` provably does nothing but restate its input: every
    /// element takes the reuse branch, every node reports itself clean, and the
    /// map it hands back has the same styles it was given. See
    /// [`incremental_precompute_counters`] for why that is *equivalent* to not
    /// walking rather than merely similar.
    fn is_noop(&self) -> bool {
        self.dirty_roots.is_empty()
            && self.shallow_roots.is_empty()
            && self.point_roots.is_empty()
            && self.content_dirty.nothing_changed()
            && !self.prev_styles.is_empty()
            && !self.prev_styles.generated_content()
    }
}

/// BUG-341 S16 — per-node DOM-content dirtiness for one incremental cycle.
///
/// The cascade decides whether a node's *style* is unchanged. It cannot decide
/// whether the node's *content* is unchanged: a text node's data, an element's
/// child list and its attributes are all invisible to `compute_style` reuse,
/// yet `build_box` reads all three. This enum is how a mutation source tells
/// [`incremental_precompute_counters`] what it knows about that second half,
/// and it is the sole licence for [`CounterMap::clean_subtrees`] — hence for
/// `build_box_or_reuse` cloning a whole `LayoutBox` subtree.
///
/// A missed mutation here is *visible corruption* (a stale box), not a slow
/// frame, so a source that cannot enumerate its own content mutations must say
/// [`ContentDirty::Untracked`] rather than guess.
#[derive(Debug, Clone, Copy)]
pub enum ContentDirty<'a> {
    /// No per-node content tracking for this cycle: any node's text, children
    /// or attributes may have changed. No subtree may be reused
    /// (`clean_subtrees` stays empty). This is S4's `dom_content_stable: false`
    /// and remains the correct answer for every mutation source that does not
    /// enumerate content mutations — today, page-side JS (`DomTouched` reports
    /// selector-relevant nodes only, plus an `unattributed` escape hatch).
    Untracked,
    /// Tracking is complete and nothing changed: a pure interactive-state
    /// (`:hover`/`:focus`/`:active`) transition, which by construction never
    /// touches the DOM. This is S4's `dom_content_stable: true`.
    Nothing,
    /// Tracking is complete and exactly these nodes were content-mutated. A
    /// subtree is reusable iff it contains none of them (and its styles were
    /// all reused). The set is *inclusive of the mutated node itself*: for a
    /// changed text node that is the text node's own id, for a container that
    /// gained or lost a child that is the container's id.
    ///
    /// Producing this variant obliges the caller to have instrumented **every**
    /// path by which it mutates the document — see
    /// `lumen_chrome::model`'s tracked-primitive wrappers and the
    /// `every_dom_mutation_in_model_rs_goes_through_a_tracked_primitive`
    /// source-level gate that enforces it.
    Nodes(&'a HashSet<NodeId>),
}

impl ContentDirty<'_> {
    /// Whether this cycle has a complete per-node content-mutation record, and
    /// therefore may populate [`CounterMap::clean_subtrees`] at all.
    pub fn tracked(&self) -> bool {
        !matches!(self, ContentDirty::Untracked)
    }

    /// Whether `id`'s own content may have changed this cycle. `true` for
    /// every node under [`ContentDirty::Untracked`] — "unknown" must read as
    /// "dirty" everywhere the answer is used.
    pub fn contains(&self, id: NodeId) -> bool {
        match self {
            ContentDirty::Untracked => true,
            ContentDirty::Nothing => false,
            ContentDirty::Nodes(set) => set.contains(&id),
        }
    }

    /// BUG-341 S26 — whether this record positively states that *no* node's
    /// content changed. [`ContentDirty::Untracked`] is never that: "unknown"
    /// reads as "dirty" here as everywhere else.
    pub fn nothing_changed(&self) -> bool {
        match self {
            ContentDirty::Untracked => false,
            ContentDirty::Nothing => true,
            ContentDirty::Nodes(set) => set.is_empty(),
        }
    }
}

/// BUG-341 S3 — incremental cascade: like [`precompute_counters`], but reuses
/// `delta.prev_styles` for every node outside `delta.dirty_roots` (and their
/// subtrees) instead of recomputing `compute_style`.
///
/// Must reproduce [`precompute_counters`]'s output bit-for-bit for the same
/// final document state (brief §4 "Correctness gate") — the
/// `incr_cascade_matches_full_*` differential tests in `incremental.rs` guard
/// this. Any divergence means `dirty_roots` under-approximated the change,
/// not an acceptable trade-off.
pub fn incremental_precompute_counters(
    doc: &Document,
    sheet: &Stylesheet,
    viewport: Size,
    flat: &FlatTree,
    dark_mode: bool,
    delta: RestyleDelta<'_>,
) -> CounterMap {
    let _cq_scope = cq_doc_guard(doc);
    if !incremental_restyle_enabled() {
        // Flag off (the default): behave exactly like a full cascade so a
        // caller can wire this entry point in ahead of the flag ever being
        // flipped on (S5) without changing behaviour. BUG-341 S24: the carried
        // cache still has to reach the graft as "what `prev` was built from" —
        // a full pass displaces the whole of it, which is exactly what
        // `replaced_styles` means.
        let mut map = precompute_counters(doc, sheet, viewport, flat, dark_mode);
        map.replaced_styles = delta.prev_styles.into_plain();
        return map;
    }
    // BUG-341 S26 — the delta says nothing changed, so the walk would restate
    // its own input.
    //
    // This is not a heuristic and adds no trust the pass did not already place
    // in the delta. Feed `walk` an empty `dirty_roots` and a content record that
    // names nobody and every branch is forced: `force` starts false and can only
    // be set by `must_recompute`, which can only be set by a miss in the carried
    // cache — impossible for a node the previous pass wrote — so every element
    // takes the reuse branch, every node reports itself clean, and the map handed
    // back holds the same styles it was given, restamped. The one output that is
    // *not* a restatement is `nodes`/`quotes`, which the walk rebuilds rather
    // than carries; hence the `generated_content` half of the licence.
    //
    // Not walking also leaves the pass ordinal where it was, which is exactly
    // right: `CascadeStyles`' invariant is "an entry exists iff the immediately
    // preceding pass *visited* that node", and this pass visited nobody. The
    // next pass to walk therefore still sees its entries as one pass old.
    if delta.is_noop() {
        let _prof = lumen_core::profile::scope("cascade_noop");
        let mut map = CounterMap::carried_unchanged(doc, flat, delta.prev_styles);
        map.styles.note_sheet_revision(sheet.revision());
        return map;
    }
    let root_style = ComputedStyle::root();
    // BUG-341 S26: the stage's three parts are scoped separately because only
    // the middle one is proportional to the delta — the prologue is sheet-wide
    // and the epilogue is proportional to the *document*. A stage total cannot
    // tell "the cascade is expensive" from "the bookkeeping around it is".
    let (mut ctx, mut map, incr, pre_match_needed) = {
        let _prof = lumen_core::profile::scope("cascade_prologue");
        let ctx = CounterCtx {
            pseudo_probe: crate::style::sheet_has_quote_content(sheet, viewport, dark_mode)
            || crate::style::sheet_has_pseudo_counters(sheet, viewport, dark_mode),
            sm_probe: crate::style::sheet_targets_pseudo(sheet, viewport, dark_mode, "scroll-marker"),
            ..CounterCtx::default()
        };
        // BUG-341 S23: the previous pass's cache is the best available estimate of
        // how many entries this one will hold — closer than `node_count`, which
        // counts text and comment nodes too. S24: and it *is* this pass's cache.
        let elements = delta.prev_styles.len();
        let RestyleDelta { mut prev_styles, dirty_roots, shallow_roots, point_roots, content_dirty, invalidation, attr_changed } = delta;
        // BUG-341 S27: read off the carried cache before it is moved into the
        // map — it is the previous walking pass's report, and the licence to
        // skip depends on it.
        let prev_sheet = prev_styles.sheet_revision();
        let prev_counter_scopes = std::mem::take(&mut prev_styles.counter_scopes);
        let spine = restyle_spine(
            doc,
            flat,
            dirty_roots.iter().chain(shallow_roots.iter()).chain(point_roots.iter()).copied(),
            &content_dirty,
        );
        // PERF-PRE-MATCH-INCR: the scoped walk recomputes only the spine plus the
        // subtrees under the delta's roots — pre-match exactly those elements in
        // parallel instead of letting every recompute scan candidates serially.
        // `None` (no spine licence) means the walk may visit anything: match all.
        // PERF-FONT-RELAYOUT: дельта без корней не пересчитывает ни одного
        // узла (walk только пересобирает счётчики/цитаты) — параллельный
        // pre-match всех элементов был бы чистой тратой ~1с на большом DOM.
        // Пустой набор → `install_subset` выходит рано, таблица не ставится.
        let pre_match_needed = if dirty_roots.is_empty()
            && shallow_roots.is_empty()
            && point_roots.is_empty()
        {
            Some(HashSet::new())
        } else {
            spine.as_ref().map(|spine| {
                let mut set = spine.clone();
                // `expanded` dedups the traversal itself — NOT `set.insert`:
                // a descendant that is also a spine member (ancestor of a
                // deeper root) must still expand its children, or the sideways
                // subtrees under it never reach `needed` and their forced
                // recomputes miss the pre_match table (measured on habr:
                // ~99 % `miss_norules` — the subset table was fine, the set
                // under-approximated).
                let mut expanded: HashSet<NodeId> = HashSet::new();
                let mut stack: Vec<NodeId> = dirty_roots
                    .iter()
                    .chain(shallow_roots.iter())
                    .chain(point_roots.iter())
                    .copied()
                    .collect();
                while let Some(id) = stack.pop() {
                    set.insert(id);
                    if expanded.insert(id) {
                        stack.extend(flat.children_of(doc, id).iter().copied());
                    }
                }
                set
            })
        };
        let map = CounterMap::continuing(prev_styles, elements);
        (ctx, map, IncrRestyle { dirty_roots, shallow_roots, point_roots, content_dirty, spine, prev_counter_scopes, invalidation, prev_sheet, attr_changed }, pre_match_needed)
    };
    // PERF-PRE-MATCH-SUBSET: the scoped walk recomputes exactly `needed` —
    // spine ancestors plus every descendant of the delta's roots (the forced
    // chain included) — so matching only those elements in parallel beats the
    // whole-document table once `needed` actually covers the recompute set.
    // The 1016888a0 full-table switch looked necessary only because the set
    // under-approximated: spine members swallowed the descendant expansion
    // (`set.insert` doubling as the visited check), so ~99 % of lookups missed
    // and the walk re-matched serially. With `expanded` tracking traversal
    // separately, measured hits on habr are 100 % and the subset saves
    // ~0.5–1 s of `pre_match`+`compute_style` per load. An under-approximation
    // still degrades to serial matching — never to a wrong style.
    let _pre_matched = match &pre_match_needed {
        Some(needed) => {
            // pre_match workers may reuse pseudo match records from the
            // carried cache — drop exactly the set this walk will recompute
            // first, the same invalidation `pseudo_drop_node` applies
            // mid-walk, so no stale record can be replayed.
            for &id in needed.iter() {
                map.styles.pseudo_drop_node(id);
            }
            crate::style::pre_match::install_subset(
                doc,
                sheet,
                viewport,
                dark_mode,
                flat,
                needed,
                Some(map.styles.pseudo_cache_arc()),
            )
        }
        _ => crate::style::pre_match::install(doc, sheet, viewport, dark_mode, flat),
    };
    {
        let _prof = lumen_core::profile::scope("cascade_walk");
        let t = std::time::Instant::now();
        walk(doc, sheet, doc.root(), &root_style, viewport, flat, &mut ctx, &mut map, dark_mode, Some(&incr), false, doc.root(), false, false, None);
        note_walk_ns(t.elapsed().as_nanos() as u64);
    }
    // PERF-PSEUDO-PRE: same hand-off as the full pass — the subset table's
    // records cover exactly the elements the scoped walk can recompute.
    let pseudo_records = {
        let _prof = lumen_core::profile::scope_detail("pseudo_records");
        _pre_matched.pseudo_records()
    };
    drop(_pre_matched);
    if !pseudo_records.is_empty() {
        if std::env::var_os("LUMEN_FRAME_LOG").is_some_and(|v| v != "0") {
            let n: usize = pseudo_records.iter().map(|(_, v)| v.len()).sum();
            eprintln!("[engine] pseudo_store nodes={} records={n}", pseudo_records.len());
        }
        let _prof = lumen_core::profile::scope_detail("pseudo_store");
        map.styles
            .pseudo_cache()
            .store_matches_bulk(pseudo_records, pseudo_pass_key(doc, sheet, viewport, dark_mode));
    }
    {
        let _prof = lumen_core::profile::scope("cascade_finish_pass");
        map.styles.finish_pass();
    }
    map.styles.note_sheet_revision(sheet.revision());
    {
        let _prof = lumen_core::profile::scope_detail("record_gen");
        map.record_generated_content(doc, flat);
    }
    map
}

/// BUG-341 S24 — what `walk` still needs from a [`RestyleDelta`] once its
/// `prev_styles` have been moved into the map being written.
///
/// Splitting the delta this way is what lets the reuse path be a single
/// `get_mut` on the map: the "is there anything to reuse" question and the reuse
/// itself are now one lookup into one collection, instead of two lookups into a
/// borrowed map plus an insert into a fresh one.
struct IncrRestyle<'a> {
    /// See [`RestyleDelta::dirty_roots`].
    dirty_roots: HashSet<NodeId>,
    /// See [`RestyleDelta::shallow_roots`].
    shallow_roots: HashSet<NodeId>,
    /// See [`RestyleDelta::point_roots`].
    point_roots: HashSet<NodeId>,
    /// See [`RestyleDelta::content_dirty`].
    content_dirty: ContentDirty<'a>,
    /// BUG-341 S27 — every ancestor of a dirty root or a content-mutated node,
    /// those nodes themselves included: the only part of the document this pass
    /// has any reason to enter.
    ///
    /// `None` when this pass may not skip anything, which keeps the pre-S27
    /// traversal verbatim — see [`restyle_spine`] for the three conditions.
    spine: Option<HashSet<NodeId>>,
    /// BUG-935 срез 90 — [`CascadeStyles::counter_scopes`] of the previous pass,
    /// moved out of the carried cache: the subtrees the spine may not skip
    /// because they held counters (or sat inside a counter scope).
    prev_counter_scopes: IdSet<NodeId>,
    /// PERF-INVALIDATION-S1 — see [`RestyleDelta::invalidation`].
    invalidation: Option<InvalidatedRules>,
    /// The stylesheet revision the carried matched-rule sets belong to.
    prev_sheet: Option<lumen_css_parser::StylesheetRevision>,
    /// PERF-FORCE-REUSE — see [`RestyleDelta::attr_changed`]. `None` disables
    /// the licence (caller cannot enumerate attribute writes).
    attr_changed: Option<IdSet<NodeId>>,
}

/// BUG-341 S27 — the part of the document a pass with this delta can possibly
/// have something to say about, or `None` when it may not skip at all.
///
/// # What the walk restates and what it does not
///
/// S26 removed the traversal for the cycle whose delta names nobody. The
/// general case is the same argument applied per subtree: `walk`'s output for a
/// node is a reused style, a "clean" verdict and a `clean_subtrees` entry, and
/// all three are already implied for any subtree that holds no dirty root and
/// no content-mutated node. The one thing the pass still owes such a subtree is
/// the S24 pass ordinal, which [`skip_clean_subtree`] pays without reading a
/// style, running a selector match or touching the counter state.
///
/// The set is the *ancestor closure* of the delta's two node sets rather than
/// the sets themselves, because a node's own dirtiness has to be visible to
/// everything above it: an ancestor of a content-mutated node must drop out of
/// `clean_subtrees` (else the box tree reuses a subtree containing the
/// mutation), and a dirty root has to be reached before its subtree can be
/// force-recomputed.
///
/// The closure follows [`FlatTree::parent_of`], not `Node::parent`: `walk`
/// descends the composed tree, and under a shadow host or a slot the two
/// differ. GAP-UASHADOWSLOT made that the common case — every `<select>`/
/// `<details>`, Lumen's own chrome included, owns a UA shadow tree — so the
/// pre-GAP-UASHADOWSLOT licence "no composed-tree override at all" would have
/// switched S27 off almost everywhere.
///
/// # The three conditions
///
/// * **A complete content record.** [`ContentDirty::Untracked`] means "any node
///   may have changed", which no spine can narrow.
/// * **No quote/counter producer outside the delta.** `quote_depth` and
///   counter snapshots are rebuilt by the walk rather than carried (the S26
///   licence), and a skipped subtree contributes nothing — which is only
///   equivalent when it would have contributed nothing anyway. That is now
///   decided per subtree: [`skip_clean_subtree`] declines any subtree the
///   previous pass recorded a counter snapshot, pseudo-counter or quote
///   depth in ([`CascadeStyles::counter_scopes`], which since PERF-SPINE-QUOTES
///   climbs from quote producers too), so a document with one `counter-reset`
///   or one `open-quote` keeps skipping everywhere else.
fn restyle_spine(
    doc: &Document,
    flat: &FlatTree,
    roots: impl Iterator<Item = NodeId>,
    content_dirty: &ContentDirty<'_>,
) -> Option<HashSet<NodeId>> {
    if !content_dirty.tracked() {
        return None;
    }
    let content: &[NodeId] = match content_dirty {
        ContentDirty::Nodes(set) => &set.iter().copied().collect::<Vec<_>>(),
        // `Nothing` names nobody; `Untracked` was rejected above.
        _ => &[],
    };
    let mut spine: HashSet<NodeId> = HashSet::with_capacity(roots.size_hint().0 + content.len() + 16);
    for seed in roots.chain(content.iter().copied()) {
        let mut cur = Some(seed);
        // Stops at the first node already on the spine: everything above it was
        // put there by an earlier seed, so the chains share their tails.
        while let Some(id) = cur.filter(|id| spine.insert(*id)) {
            cur = flat.parent_of(doc, id);
        }
    }
    Some(spine)
}

/// BUG-341 S27 — pay a clean subtree the one thing the pass still owes it, and
/// report what that cost.
///
/// Called instead of `walk` for a child the spine says nothing in the delta can
/// reach. Returns `(confirmed, misses)` — see [`CascadeStats::confirmed`] and
/// [`CascadeStats::confirm_misses`].
///
/// The traversal is still O(subtree), and deliberately so: the alternative —
/// leaving the ordinals stale and teaching `reuse`/`finish_pass` to tolerate
/// it — was measured at a further ~0.045 ms on the CC-12 keystroke cycle, i.e.
/// ~6% of the pass, below what the A/B protocol on this machine resolves
/// (~10-15%). The S24 rule is to decide that before writing the code, and an
/// error in the ordinal is a stale style rather than a slow frame.
fn confirm_clean_subtree(
    doc: &Document,
    flat: &FlatTree,
    map: &mut CounterMap,
    id: NodeId,
) -> (u32, u32) {
    let (mut confirmed, mut misses) = (0, 0);
    if matches!(doc.get(id).data, NodeData::Element { .. }) {
        if map.styles.confirm(id) {
            confirmed += 1;
        } else {
            misses += 1;
        }
    }
    for &child in flat.children_of(doc, id) {
        let (c, m) = confirm_clean_subtree(doc, flat, map, child);
        confirmed += c;
        misses += m;
    }
    (confirmed, misses)
}

/// BUG-341 S27 — skip `child`'s subtree if nothing in this pass's delta can
/// reach it, doing the bookkeeping the walk would have done.
///
/// Returns whether it skipped. Beyond the pass-wide licence in
/// [`restyle_spine`] there are three per-position conditions:
///
/// * `child_force` — an ancestor (or the parent itself) is re-cascading, so the
///   whole subtree must be recomputed, spine or no spine.
/// * `parent` is content-mutated — its child list may have *gained* `child`
///   from somewhere else in the document, in which case `child`'s carried style
///   was cascaded under a different inherited chain. Only the parent is named
///   by such a mutation, never the arriving node, so this is the condition that
///   keeps a re-parented node walking exactly as it did before S27.
/// * the counter stacks are non-empty — an earlier part of *this* pass put a
///   counter in scope, so a node in this subtree would record a snapshot the
///   skip would lose. Checked per position rather than per pass because
///   `counter-increment` without a matching reset leaks forward across
///   siblings.
///
/// Non-elements are never skipped: `walk`'s own branch for them is already a
/// single set lookup, and they carry no cascade entry to confirm.
#[allow(clippy::too_many_arguments)]
fn skip_clean_subtree(
    doc: &Document,
    flat: &FlatTree,
    map: &mut CounterMap,
    incr: Option<&IncrRestyle<'_>>,
    ctx: &CounterCtx,
    parent: NodeId,
    child: NodeId,
    child_force: bool,
) -> bool {
    if child_force {
        return false;
    }
    let Some(delta) = incr else { return false };
    let Some(spine) = delta.spine.as_ref() else { return false };
    if spine.contains(&child)
        || delta.shallow_roots.contains(&parent)
        || delta.content_dirty.contains(parent)
        // A slotted node's DOM parent is the host, a shadow tree's top-level
        // node's is the shadow root — neither is `parent` here, yet a content
        // mutation names exactly that DOM parent.
        || doc.get(child).parent.is_some_and(|p| p != parent && delta.content_dirty.contains(p))
        || !ctx.stacks.is_empty()
        // BUG-935 срез 90: the previous pass recorded a counter snapshot inside
        // this subtree (or put the subtree in a counter scope) — walking it again
        // is what refreshes them.
        || delta.prev_counter_scopes.contains(&child)
        || !matches!(doc.get(child).data, NodeData::Element { .. })
    {
        return false;
    }
    let (confirmed, misses) = confirm_clean_subtree(doc, flat, map, child);
    debug_assert_eq!(
        misses, 0,
        "an element inside a skipped subtree had no cascade entry — the spine \
         under-approximated this pass's delta",
    );
    // Exactly one insert, not one per element: the set's only consumer
    // (`crate::incremental::extract_clean_subtrees`) stops at the topmost
    // member it meets, and `child` is the top of everything skipped here. Same
    // argument as `CounterMap::carried_unchanged`.
    map.clean_subtrees.insert(child);
    note_clean_insert();
    note_skipped_subtree(confirmed, misses);
    true
}

thread_local! {
    /// BUG-341 S3 — master on/off switch for the incremental cascade
    /// (`incremental_precompute_counters`), mirroring
    /// `box_tree::INCREMENTAL_LAYOUT_MODE`'s pattern. Off by default: no
    /// current pipeline entry point (`layout_measured_hyp`,
    /// `layout_mutation_incremental`) consults it yet — that wiring is S5.
    /// Exists now so `RestyleDelta`-based callers (differential tests today,
    /// pipeline code in S5) have a single well-known kill switch.
    static INCREMENTAL_RESTYLE: Cell<bool> = const { Cell::new(false) };
}

/// Enables/disables the incremental cascade for subsequent
/// [`incremental_precompute_counters`] calls on the current thread.
pub fn set_incremental_restyle(enabled: bool) {
    INCREMENTAL_RESTYLE.with(|c| c.set(enabled));
}

/// Whether the incremental cascade is currently enabled on this thread.
pub fn incremental_restyle_enabled() -> bool {
    INCREMENTAL_RESTYLE.with(|c| c.get())
}

/// BUG-341 S3/S17 — per-pass tally of what the cascade stage recomputed versus
/// reused from `RestyleDelta::prev_styles`.
///
/// Same rationale as [`crate::box_tree::BoxBuildStats`]: an incremental cascade
/// that reuses nothing produces exactly the full cascade's output, just slowly
/// (the S8 lesson), so only a counter can tell a working reuse mechanism from a
/// broken one. Public since S17 so gates outside this crate — where the real
/// chrome document lives — can assert on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CascadeStats {
    /// Elements for which `walk` really called `compute_style`.
    pub recomputed: u32,
    /// Elements that took their `Arc<ComputedStyle>` from `prev_styles`.
    pub reused: u32,
    /// BUG-341 S26 — every node `walk` *entered*, elements and non-elements
    /// alike. `recomputed + reused` counts only elements, so a stage total that
    /// does not divide by them says nothing about the traversal itself: on the
    /// chrome document the walk enters roughly three times as many nodes as it
    /// cascades, and after S14/S17 it re-derives the style of one of them.
    pub visited: u32,
    /// BUG-341 S26 — inserts into [`CounterMap::clean_subtrees`]. One per clean
    /// element, i.e. nearly one per element in the steady state; the set is
    /// rebuilt from scratch every pass.
    pub clean_inserts: u32,
    /// BUG-341 S27 — nanoseconds spent inside the traversal itself, excluding
    /// the stage's prologue and its `finish_pass` epilogue.
    ///
    /// S26 established that the traversal, not `compute_style`, is what the
    /// stage costs on a small delta; a per-pass timer is what lets a gate say
    /// "this cycle did not pay for the document" without reading a profile
    /// tree by hand. Two `Instant`s per pass against a stage measured in
    /// hundreds of microseconds.
    pub walk_ns: u64,
    /// BUG-341 S27 — subtrees the traversal declined to enter because no dirty
    /// root and no content-mutated node lies inside them.
    ///
    /// The counter that tells a spine walk from a document walk. Both produce
    /// the same cascade (the S8 lesson), so only this can show the mechanism
    /// still works after someone edits the licence.
    pub skipped_subtrees: u32,
    /// BUG-341 S27 — elements whose entry a skipped subtree restamped without
    /// the walk entering them. `visited + confirmed` is what
    /// `CascadeStyles::finish_pass` still counts against the map's size, so a
    /// mechanism that skipped a subtree and forgot to confirm it would show up
    /// here as a shortfall — and as a sweep.
    pub confirmed: u32,
    /// BUG-341 S27 — elements a skipped subtree found *no* entry for. The
    /// licence to skip says there can be none (an inserted node makes its
    /// parent content-dirty, which puts the whole chain on the spine), so this
    /// is the counter a gate asserts zero on: a non-zero value means a node was
    /// left without a cascade entry, i.e. a rebuilt box rather than a reused
    /// one at best, and a wrong inherited chain at worst.
    pub confirm_misses: u32,
    /// BUG-935 срез 66 — elements recomputed only because an ancestor was
    /// (`force`), not because the delta named them.
    pub forced: u32,
    /// BUG-935 срез 66 — of [`Self::forced`], those whose fresh style and parent
    /// equal what the previous pass had: the work a dependency-checked reuse of
    /// a deep root's subtree could save. Diagnostic only.
    pub forced_same: u32,
    /// PERF-FORCE-REUSE — forced elements whose recompute was skipped because
    /// the previous pass's matched rules, the inherited input and the
    /// attribute-change set proved the style identical. Subset of what
    /// `forced_same` counts after the fact — counted *before* `compute_style`
    /// runs, which is where the saving is.
    pub forced_reused: u32,
    /// PERF-FORCE-REUSE diagnostics — forced-reuse candidates the proof
    /// rejected, per gate bit: 1 no prev_matched, 2 no pre_match row,
    /// 4 matched set differs, 8 no inherited source, 16 no prev source style,
    /// 32 inherited differs, 64 own attr written, 128 shadow-tree ancestor.
    pub fr_miss: [u32; 8],
    /// BUG-935 срез 98 — elements whose style was the previous one with a parent's changed
    /// custom properties, with no cascade ([`crate::custom_flow`]).
    pub inherited: u32,
    /// BUG-1800 срез 2 — candidate rules [`crate::rule_index::RuleIndex::candidates`]
    /// returned across the flush (all buckets, all call sites). The census that
    /// decides whether the matching cost is "too many candidates" or "each
    /// candidate too dear": `candidates / recomputed` is the per-element
    /// candidate load, `match_calls` how many got a full `matches_complex`.
    pub candidates: u32,
    /// BUG-1800 срез 2 — `matches_complex` entries (author matching only; the
    /// pseudo-element matcher has its own entry point and is not counted).
    pub match_calls: u32,
    /// BUG-1800 срез 2 — of [`Self::match_calls`], those that died on the
    /// subject compound. When this is ~all of them the cost is per-candidate
    /// compound testing (class re-splits), not ancestor walking.
    pub match_first_fail: u32,
    /// BUG-1800 срез 2 — of [`Self::match_calls`], those whose subject matched
    /// but the prefix chain (ancestor/sibling walk) failed. A large share here
    /// is the lever for an ancestor filter; see BUG-1800.
    pub match_prefix_fail: u32,
    /// BUG-1800 срез 5 — candidate-обходы [`Combinator::Descendant`], отменённые
    /// ancestor-bloom'ом (`style::ancestor_filter`): ни один предк пути не может
    /// матчить компаунд-префикс. С ростом числа при неизменных результатах —
    /// экономия пройденных предков.
    pub prefix_refuted: u32,
    /// BUG-1794 срез 8 — вклад корзин [`crate::rule_index`] в
    /// [`Self::candidates`] (до dedup): сколько кандидатов пришло из
    /// `universal`, type/id/class/attr-бакетов. Ответ переписи 2026-11-16:
    /// на github 83 % объёма — universal (`*` и голые псевдоклассы, ключей
    /// нет), class-бакеты — 1.3 %; печатается в строке `[engine] incr cascade`.
    pub cand_universal: u32,
    pub cand_type: u32,
    pub cand_id: u32,
    pub cand_class: u32,
    pub cand_attr: u32,
    /// BUG-1794 срез 8 — вызовы `matches_chain` не из `matches_complex`, т.е.
    /// рекурсия внутрь `:is`/`:where`/`:not`/`:has` (на github вдвое больше
    /// входных вызовов).
    pub match_nested: u32,
    /// PERF-PRE-MATCH-HIT — `style::pre_match::lookup` calls this pass and how
    /// many returned a record. `lookups - hits` is the sequential-match share
    /// the table failed to cover (nodes outside `needed`, stale revision,
    /// `rules=None` pseudo-only entries).
    pub pre_match_lookups: u32,
    pub pre_match_hits: u32,
    /// PERF-PRE-MATCH-HIT-2 — miss split: node absent from the table entirely
    /// vs present but `rules=None` (pseudo-only entry — outside `needed`).
    /// Both mean "not covered", but the second proves the element was seen
    /// by `collect_elements` and rejected by `in_scope`.
    pub pre_match_miss_absent: u32,
    pub pre_match_miss_norules: u32,
}

thread_local! {
    /// BUG-341 S3/S17 instrumentation, see [`CascadeStats`]. Always compiled —
    /// two `Cell` bumps against a stage that costs microseconds per node.
    ///
    /// `walk` is a plain recursion on the calling thread (unlike `build_box`,
    /// which fans out over rayon workers — S15's trap), so a thread-local tally
    /// here really does see the whole document.
    static CASCADE_STATS: Cell<CascadeStats> = const {
        Cell::new(CascadeStats {
            recomputed: 0,
            reused: 0,
            visited: 0,
            clean_inserts: 0,
            walk_ns: 0,
            skipped_subtrees: 0,
            confirmed: 0,
            confirm_misses: 0,
            forced: 0,
            forced_same: 0,
            forced_reused: 0,
            fr_miss: [0; 8],
            inherited: 0,
            candidates: 0,
            match_calls: 0,
            match_first_fail: 0,
            match_prefix_fail: 0,
            prefix_refuted: 0,
            cand_universal: 0,
            cand_type: 0,
            cand_id: 0,
            cand_class: 0,
            cand_attr: 0,
            match_nested: 0,
            pre_match_lookups: 0,
            pre_match_hits: 0,
            pre_match_miss_absent: 0,
            pre_match_miss_norules: 0,
        })
    };
}

/// Returns the accumulated [`CascadeStats`] and resets the tally.
pub fn take_cascade_stats() -> CascadeStats {
    CASCADE_STATS.with(|s| s.replace(CascadeStats::default()))
}

fn note_cascade(recomputed: bool) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        if recomputed {
            v.recomputed += 1;        } else {
            v.reused += 1;
        }
        s.set(v);
    });
}

/// BUG-935 срез 66 — one element recomputed under an ancestor's `force`, and
/// whether the result equals what the previous pass held for it.
fn note_forced(same: bool) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.forced += 1;
        v.forced_same += u32::from(same);
        s.set(v);
    });
}

/// PERF-FORCE-REUSE: `LUMEN_NO_FORCE_REUSE=1` — the way back if a page ever
/// shows a stale style: forced nodes take the full `compute_style` again.
/// Read once per process, like the other rollback switches of this track.
fn force_reuse_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_FORCE_REUSE").is_some_and(|v| v != "0"))
}

/// PERF-FORCE-REUSE — whether `compute_style` of `id` reads anything a
/// `ChildList` mutation above it can change that neither the matched-rule
/// set, the inherited style nor [`RestyleDelta::attr_changed`] describes.
///
/// The procedural UA/presentational passes walk ancestors and descendants for
/// a handful of tags (`style::ua`, `style::presentational`):
///
/// - `ol`/`ul`/`menu`/`dir` count ancestor list containers for
///   `list-style-type` and the nested-list margin collapse;
/// - `dl` reads the same ancestor scan for its vertical margins;
/// - `li` reads its parent's tag and `reversed` attribute;
/// - `td`/`th` find the nearest ancestor `table` for `cellpadding`;
/// - `rt` checks for an `rtc` parent (ruby font-size factor);
/// - `bdi`/`slot` and any `dir=auto` element resolve direction from the
///   first strong character *inside their own subtree* (and, for `slot`,
///   from assigned light-DOM children).
///
/// - `html`/`body`: `overflow` propagation to the viewport reads the
///   parent's computed `overflow`, which is not an inherited property.
///
/// A forced node of any other tag provably cannot see such an input change:
/// every remaining ancestor read in `compute_style` is either selector
/// matching (fresh via `pre_match`), the inherited chain (compared by value),
/// or the node's own attributes (in `attr_changed`).
fn force_reuse_structure_safe(doc: &Document, id: NodeId) -> bool {
    let NodeData::Element { name, .. } = &doc.get(id).data else {
        return true;
    };
    if matches!(
        name.local.as_str(),
        "ol" | "ul" | "menu" | "dir" | "dl" | "li" | "td" | "th" | "rt" | "bdi" | "slot" | "html" | "body"
    ) {
        return false;
    }
    !doc
        .get(id)
        .get_attr("dir")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("auto"))
}

/// PERF-FORCE-REUSE — one forced element whose recompute the pre-compute
/// proof skipped (matched rules + inherited input + attr-change set all
/// identical to the previous pass).
fn note_forced_reused() {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.forced_reused += 1;
        s.set(v);
    });
}

/// PERF-FORCE-REUSE diagnostics — one rejected candidate's gate bitmask.
fn note_forced_reuse_miss(miss: u8) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        for (i, bit) in [1u8, 2, 4, 8, 16, 32, 64, 128].iter().enumerate() {
            if miss & bit != 0 {
                v.fr_miss[i] += 1;
            }
        }
        s.set(v);
    });
}

/// BUG-935 срез 98 — one element that took its parent's changed custom properties without a cascade.
fn note_inherited() {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.inherited += 1;
        s.set(v);
    });
}

/// BUG-1800 срез 2 — one author `matches_complex` entry: died on the subject
/// compound (`first_fail`), or passed it and died in the prefix chain
/// (`prefix_fail`). Neither flag set = the selector matched.
pub fn note_match_outcome(first_fail: bool, prefix_fail: bool) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.match_calls += 1;
        v.match_first_fail += u32::from(first_fail);
        v.match_prefix_fail += u32::from(prefix_fail);
        s.set(v);
    });
}

/// BUG-1800 срез 5 — один отменённый ancestor-bloom'ом candidate-обход
/// [`Combinator::Descendant`] (см. [`CascadeStats::prefix_refuted`]).
pub(crate) fn note_prefix_refuted() {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.prefix_refuted += 1;
        s.set(v);
    });
}

/// BUG-1794 срез 8 — вклад одной корзины [`crate::rule_index`]
/// в выдачу `candidates` (до dedup).
pub(crate) fn note_candidate_bucket(kind: u8, n: usize) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        match kind {
            0 => v.cand_universal += n as u32,
            1 => v.cand_type += n as u32,
            2 => v.cand_id += n as u32,
            3 => v.cand_class += n as u32,
            _ => v.cand_attr += n as u32,
        }
        s.set(v);
    });
}

/// BUG-1794 срез 8 — вызов `matches_chain` из рекурсии
/// `:is`/`:where`/`:not`/`:has`.
pub(crate) fn note_match_nested() {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.match_nested += 1;
        s.set(v);
    });
}

/// BUG-1800 срез 2 — one [`crate::rule_index::RuleIndex::candidates`] result.
pub fn note_candidates(n: usize) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.candidates += n as u32;
        s.set(v);
    });
}

/// BUG-341 S26 — one node entered by `walk`, of any kind.
fn note_visit() {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.visited += 1;
        s.set(v);
    });
}

/// BUG-341 S27 — add `ns` to this pass's traversal time.
fn note_walk_ns(ns: u64) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.walk_ns += ns;
        s.set(v);
    });
}

/// BUG-341 S27 — one subtree the traversal declined to enter, and what
/// confirming its entries found.
fn note_skipped_subtree(confirmed: u32, misses: u32) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.skipped_subtrees += 1;
        v.confirmed += confirmed;
        v.confirm_misses += misses;
        s.set(v);
    });
}

/// BUG-341 S26 — one insert into `CounterMap::clean_subtrees`.
fn note_clean_insert() {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.clean_inserts += 1;
        s.set(v);
    });
}

/// PERF-PRE-MATCH-HIT — one `pre_match::lookup` call; `hit` when it returned
/// a record. Called from `style::pre_match`, counted into the same per-pass
/// tally the `[engine] incr cascade` line prints.
/// PERF-PRE-MATCH-HIT-2 — one `pre_match::lookup` against a live table.
/// `kind`: 0 = hit, 1 = node absent from the table, 2 = entry present but
/// `rules=None` (pseudo-only — outside `needed`).
pub(crate) fn note_pre_match_lookup_kind(kind: u8) {
    CASCADE_STATS.with(|s| {
        let mut v = s.get();
        v.pre_match_lookups += 1;
        match kind {
            0 => v.pre_match_hits += 1,
            1 => v.pre_match_miss_absent += 1,
            _ => v.pre_match_miss_norules += 1,
        }
        s.set(v);
    });
}

/// CSS Generated Content L3 §3.2 — record the quote-nesting depth for each
/// `open-quote` / `close-quote` item in `content`, advancing `depth` in document
/// order. `open-quote` uses the current depth then increments; `close-quote`
/// decrements (clamped) then uses the result; the `no-*` variants only adjust
/// depth. Returns the per-item depth indices (one per open/close-quote).
fn record_quote_depths(content: &Content, depth: &mut usize) -> Vec<usize> {
    let Content::Items(items) = content else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.iter() {
        match item {
            ContentItem::OpenQuote => {
                out.push(*depth);
                *depth += 1;
            }
            ContentItem::CloseQuote => {
                *depth = depth.saturating_sub(1);
                out.push(*depth);
            }
            ContentItem::NoOpenQuote => *depth += 1,
            ContentItem::NoCloseQuote => *depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    out
}

/// BUG-935 срез 92: `LUMEN_NO_LEVEL_DESCENT=1` — a shallow node whose style changed takes its whole
/// subtree again, as before the slice. A/B switch for a live measurement and the way back if a page
/// shows a stale style. Read once per process.
fn level_descent_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_LEVEL_DESCENT").is_some_and(|v| v != "0"))
}

/// The `::before` / `::after` probe of [`walk`], out of line so the pseudo-element's
/// `ComputedStyle` temporary stays out of the recursive frame (deep documents recurse
/// through `walk` once per level).
///
/// Records the pseudo-element's quote depths (CSS Generated Content L3 §3.2) and, BUG-1368,
/// applies its own counter properties and stores the counter state its `content` reads
/// (`CounterMap::pseudo_counters`). `::after` stores that state when it reads counters at
/// all: it sits after the children, so the element's own snapshot is stale for it.
///
/// Returns the pseudo-element's `counter-reset` list, which the caller pops once the
/// element ends.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn probe_pseudo(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    style: &ComputedStyle,
    viewport: Size,
    dark_mode: bool,
    ctx: &mut CounterCtx,
    map: &mut CounterMap,
    slot: QuoteSlot,
) -> Vec<(String, i32)> {
    let _prof = lumen_core::profile::scope_detail("quote_pseudos");
    let name = if slot == QuoteSlot::Before { "before" } else { "after" };
    let Some(ps) = compute_pseudo_element_style(doc, id, name, sheet, style, viewport, dark_mode) else {
        return Vec::new();
    };
    let depths = record_quote_depths(&ps.content, &mut ctx.quote_depth);
    if !depths.is_empty() {
        map.quotes.insert((id, slot), depths);
    }
    let own = has_counter_props(&ps);
    if own {
        ctx.apply_counter_props(&ps);
    }
    if own || (slot == QuoteSlot::After && content_reads_counters(&ps.content)) {
        map.pseudo_counters.insert((id, slot), ctx.snapshot());
    }
    ps.counter_reset
}

/// The `::scroll-marker` probe of [`walk`]: same shape as [`probe_pseudo`] but
/// for the scroll-marker pseudo-element (CSS Overflow L5). Records quote depths
/// and applies the marker's own counter properties; the post-increment snapshot
/// is stored under [`QuoteSlot::ScrollMarker`] whenever the marker touches
/// counters, so `counter()` in its `content` resolves against the state at its
/// target (WPT `scroll-marker-010`, `scroll-marker-counters`).
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn probe_scroll_marker(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    style: &ComputedStyle,
    viewport: Size,
    dark_mode: bool,
    ctx: &mut CounterCtx,
    map: &mut CounterMap,
) -> Vec<(String, i32)> {
    let Some(ps) = compute_pseudo_element_style(doc, id, "scroll-marker", sheet, style, viewport, dark_mode) else {
        return Vec::new();
    };
    let depths = record_quote_depths(&ps.content, &mut ctx.quote_depth);
    if !depths.is_empty() {
        map.quotes.insert((id, QuoteSlot::ScrollMarker), depths);
    }
    let own = has_counter_props(&ps);
    if own {
        ctx.apply_counter_props(&ps);
    }
    if own || content_reads_counters(&ps.content) {
        map.pseudo_counters.insert((id, QuoteSlot::ScrollMarker), ctx.snapshot());
    }
    ps.counter_reset
}

/// BUG-935 срез 102 — how far the cascade allows the box build to carry a subtree over from the
/// previous pass. Ordered worst-to-best so combining siblings is [`Ord::min`].
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reuse {
    /// A style in it changed beyond `custom_props`, its content moved, or an ancestor's change
    /// this pass is not one a carried box may stand in for.
    Dirty,
    /// Every style in it is the previous one with new `custom_props` — see
    /// [`CounterMap::custom_only_subtrees`].
    CustomOnly,
    /// Byte-identical to the previous pass (BUG-341 S4).
    Clean,
}

#[allow(clippy::too_many_arguments)]
fn walk(
    doc: &Document,
    sheet: &Stylesheet,
    id: NodeId,
    inherited: &ComputedStyle,
    viewport: Size,
    flat: &FlatTree,
    ctx: &mut CounterCtx,
    map: &mut CounterMap,
    dark_mode: bool,
    // BUG-341 S3: `None` = full cascade (every node recomputes, today's
    // behaviour, byte-for-byte unchanged). `Some` = incremental cascade —
    // nodes outside `force`/`dirty_roots` reuse `prev_styles` instead of
    // calling `compute_style`. See `RestyleDelta`.
    incr: Option<&IncrRestyle<'_>>,
    // Set once an ancestor (or this node itself, via `dirty_roots`) forced a
    // recompute — propagates down the rest of the subtree unconditionally
    // (brief §4: "root-set and their style-descendants").
    force: bool,
    // BUG-935 срез 60: the composed-tree parent `id` is walked under — recorded
    // with the style so a later shallow restyle can tell a moved node from a stayer.
    parent: NodeId,
    // BUG-935 срез 60: `id` is a direct child of a [`RestyleDelta::shallow_roots`]
    // node — its own style is recomputed, its subtree only if that changes things.
    shallow_child: bool,
    // BUG-935 срез 92: an ancestor's own style changed and this node's style was not recomputed
    // because of it — the node keeps its cascade entry, but its box must be rebuilt (an ancestor
    // with new geometry-affecting properties is not a licence to reuse the old box), so the
    // subtree never reports itself clean.
    unclean: bool,
    // BUG-935 срез 98: the parent's style changed in `custom_props` only — see [`CustomFlow`].
    flow: Option<&CustomFlow<'_>>,
    // BUG-341 S4: reports how far this node's subtree may be carried over from the previous
    // pass — [`Reuse::Clean`] ("identical", aggregated into `map.clean_subtrees`),
    // [`Reuse::CustomOnly`] (BUG-935 срез 102, aggregated into `map.custom_only_subtrees`) or
    // [`Reuse::Dirty`]. Vacuously `Clean` for non-element nodes, which carry no style of their
    // own.
) -> Reuse {
    note_visit();
    match &doc.get(id).data {
        // Text / comment / doctype / fragment — no counter properties, no children.
        // BUG-341 S4/S16: a text node carries no style, so the cascade has
        // nothing to compare; its *content* can still change under a stable
        // style. Before S16 that was covered document-wide by
        // `dom_content_stable`; now the delta names the individual mutated text
        // nodes, and a named one reports itself dirty so its parent element
        // (whose box embeds this text) drops out of `clean_subtrees`.
        NodeData::Text(_) | NodeData::Comment(_) | NodeData::ProcessingInstruction { .. } | NodeData::Doctype { .. }
        | NodeData::ShadowRoot { .. } | NodeData::DocumentFragment => {
            return if incr.is_some_and(|d| d.content_dirty.contains(id)) { Reuse::Dirty } else { Reuse::Clean };
        }

        // Document node: has no style of its own; just recurse into children.
        NodeData::Document => {
            // BUG-935 срез 58: the document node being a dirty root means "restyle
            // everything" (a shadow-root document with a `:has()` in the sheet asks
            // for that); it has no style of its own, so the force must be handed down
            // here — the element branch below never sees this node.
            let force = force || incr.is_some_and(|d| d.dirty_roots.contains(&id) || d.shallow_roots.contains(&id));
            let mut reuse = Reuse::Clean;
            for &child_id in flat.children_of(doc, id) {
                if skip_clean_subtree(doc, flat, map, incr, ctx, id, child_id, force) {
                    continue;
                }
                reuse = reuse.min(walk(doc, sheet, child_id, inherited, viewport, flat, ctx, map, dark_mode, incr, force, id, false, false, None));
            }
            return reuse;
        }

        NodeData::Element { .. } => {} // handled below
    }

    // BUG-1800 срез 5: ключи элемента — в ancestor-bloom на всю рекурсию в
    // поддерево (потомки матчят префиксы против него как предка); снятие —
    // по Drop в конце ветки. Звук консультаций — см. `style::ancestor_filter`.
    let _ancestor_frame = crate::style::ancestor_filter::push_frame(doc, id, parent);

    // BUG-341 S9: a refcount bump, not a `ComputedStyle` deep copy — this is
    // the reuse path, taken for every node outside the dirty root set.
    // BUG-341 S24: and it reads *and* restamps the carried cache in one lookup,
    // where S3-S23 asked the previous map twice and then inserted into a fresh
    // one. `None` here means "nothing to reuse" for either reason — no entry, or
    // one the immediately preceding pass did not write (see
    // `CascadeStyles::reuse`).
    //
    // BUG-935 срез 60: a *shallow* node — a direct child of a shallow root, or a shallow
    // root itself, neither forced nor a dirty root — is recomputed like a root but does
    // not take its subtree with it unless something about it changed.
    //
    // A shallow root whose composed children differ from its DOM children (a shadow host:
    // `<select>`, `<details>`) is walked deep — the root-set looked at DOM children, and a
    // slotted child sits one level further down the composed tree.
    let mut is_shallow_root = incr.is_some_and(|d| d.shallow_roots.contains(&id));
    let host_override = is_shallow_root && !std::ptr::eq(flat.children_of(doc, id), doc.get(id).children.as_slice());
    is_shallow_root &= !host_override;
    let deep = force || host_override || incr.is_some_and(|d| d.dirty_roots.contains(&id));
    let is_point_root = incr.is_some_and(|d| d.point_roots.contains(&id));
    let shallow = !deep && (shallow_child || is_shallow_root || is_point_root);
    let mut reused = match incr {
        None => None,
        Some(_) if deep || shallow => None,
        Some(_) => map.styles.reuse(id),
    };
    // PERF-FORCE-REUSE: a node carried into the recompute set only by an
    // ancestor's `force` — never named by the delta itself — keeps its style
    // when every input `compute_style` reads is provably the previous pass's:
    // the same matched rule set (fresh from `pre_match`, matched against the
    // *current* DOM), the same inherited style (the node `inherited` came
    // from produced a new style equal to its displaced one), and no attribute
    // write on the node or any DOM ancestor (procedural UA/quirks passes read
    // ancestor attributes no record covers — `RestyleDelta::attr_changed`).
    // On habr ~96 % of forced recomputes come out byte-identical
    // (`forced_same`); this moves that proof ahead of `compute_style` instead
    // of paying the cascade and comparing after.
    //
    // PERF-SHALLOW-REUSE: the same proof also licenses a *shallow child* — a direct
    // child of a child-list-mutated container, which the walk otherwise recomputes
    // unconditionally. A child-list edit only flips a child's own match through a
    // positional/sibling selector, and `pre_match::lookup` re-matches against the
    // *current* DOM, so a flipped `:nth-child`/`:last-child`/sibling match makes
    // `fresh != prev_matched` and the proof declines (the child recomputes). A child
    // whose matched set, inherited input and own attributes are all unchanged keeps
    // its style without paying `compute_style` — on a back-of-list append/removal the
    // vast majority of the container's children are exactly such stayers.
    if reused.is_none()
        && (force || shallow_child)
        && !force_reuse_disabled()
        && !is_point_root
        && !host_override
        && force_reuse_structure_safe(doc, id)
        && incr.is_some_and(|d| {
            d.attr_changed.is_some()
                && !d.dirty_roots.contains(&id)
                && !d.shallow_roots.contains(&id)
                && !d.point_roots.contains(&id)
        })
    {
        // Diagnostic: which proof gate rejected the candidate (bit per gate).
        let mut miss = 0u8;
        let proven = (|| {
            let d = incr?;
            let Some(prev_matched) = map.styles.prev_matched(id, parent) else {
                miss |= 1;
                return None;
            };
            let Some((fresh, _)) = crate::style::pre_match::lookup(id, sheet, viewport, dark_mode) else {
                miss |= 2;
                return None;
            };
            if fresh.as_ref() != prev_matched.as_ref() {
                miss |= 4;
                return None;
            }
            // `inherited` is the computed style of the node it was taken
            // from — the composed parent, except a `dir=auto` slot that
            // passes its own inherited style through. Identify the source by
            // pointer against the current entries, then require its new
            // style to equal what the previous pass recorded for it
            // (`replaced_styles` holds last pass's styles for every node).
            let Some(source) = [parent, flat.parent_of(doc, parent).unwrap_or(parent)]
                .into_iter()
                .find(|&s| map.styles.get(&s).is_some_and(|cur| std::ptr::eq(inherited, cur.as_ref())))
            else {
                miss |= 8;
                return None;
            };
            let Some(prev_source) = map.replaced_styles.get(&source) else {
                miss |= 16;
                return None;
            };
            if !std::ptr::eq(inherited, prev_source.as_ref()) && *inherited != **prev_source {
                miss |= 32;
                return None;
            }
            // The node's *own* attributes still gate: presentational hints,
            // the `style` attribute's inline declarations and the UA passes'
            // own-attr reads (`hidden`, `open`, `disabled`, `start`…) all feed
            // `compute_style` without touching the matched-rule set. Ancestor
            // attribute writes no longer do: every procedural ancestor read is
            // either tag-gated by [`force_reuse_structure_safe`] or lives in
            // the shadow tree (`exportparts` on a host, read only by nodes
            // inside it — `style::cascade::part_scopes_of`), where the licence
            // does not run at all.
            let attr_changed = d.attr_changed.as_ref()?;
            if attr_changed.contains(&id) {
                miss |= 64;
                return None;
            }
            let mut cur = doc.get(id).parent;
            while let Some(n) = cur {
                if matches!(doc.get(n).data, NodeData::ShadowRoot { .. }) || doc.is_shadow_host(n) {
                    miss |= 128;
                    return None;
                }
                cur = doc.get(n).parent;
            }
            Some(())
        })();
        if proven.is_none() {
            note_forced_reuse_miss(miss);
        } else if let Some(style) = map.styles.reuse_stamped(id) {
            note_forced_reused();
            reused = Some(style);
        }
    }
    let must_recompute = reused.is_none();
    note_cascade(must_recompute);
    // PERF-PSEUDO-CACHE: a recomputed element may see different pseudo-match
    // inputs (its own or an ancestor's attrs/structure/state, or the sheet) —
    // drop its cached pseudo styles. Reused elements keep theirs: the restyle
    // dependency indexes cover pseudo-subject selectors too, so "not
    // recomputed" proves the pseudo inputs are identical (see `PseudoCache`).
    if must_recompute {
        map.styles.pseudo_drop_node(id);
    }
    // Whether the subtree below has to be recascaded: for everything but a shallow node,
    // exactly "this node was recomputed".
    let mut subtree_changed = must_recompute;
    // BUG-935 срез 92: of `subtree_changed`, the part that says the descendants' *matching* may
    // differ — the node is new or was moved — rather than just the style they inherit.
    let mut subtree_rematched = false;
    // BUG-935 срез 98: a child of an element whose style changed in `custom_props` alone takes
    // the previous style with the parent's new values, unless a rule can reach it.
    let fast = match flow {
        Some(f) if shallow && shallow_child && !is_shallow_root && !is_point_root => map
            .styles
            .peek_prev(id, parent)
            .and_then(|prev| f.inherit(doc, id, prev).map(|new| (new, Arc::clone(prev), f))),
        _ => None,
    };
    let mut child_flow: Option<CustomFlow<'_>> = None;
    // BUG-935 срез 102: this node's style came out of the flow instead of the cascade — its only
    // difference from the previous pass is `custom_props`, which the box build can carry over.
    let fast_used = fast.is_some();
    let style: Arc<ComputedStyle> = match (reused, fast) {
        (Some(style), _) => style,
        (None, Some((new, prev, f))) => {
            let style = Arc::new(new);
            note_inherited();
            subtree_changed = *prev != *style;
            if subtree_changed {
                child_flow = Some(f.below(&prev, &style));
            }
            // A flow-written style differs only in `custom_props`, so the rule set the
            // previous pass matched is still exactly the set this one would match.
            let carried = map.styles.prev_matched(id, parent).map(Arc::clone);
            map.styles.write(id, Arc::clone(&style), parent, carried);
            map.replaced_styles.insert(id, prev);
            style
        }
        (None, None) => {
            // PERF-INVALIDATION-S1: a shallow recompute (the node's own keys or an ancestor's
            // style may have moved) may start from the previous pass's matched rule set plus
            // the flush's invalidated rules instead of the whole subject-candidate list. A
            // deep/forced node has no such licence: its match can change for reasons the
            // delta did not name rule-by-rule.
            let restriction = incr
                .and_then(|d| {
                    (d.prev_sheet == Some(sheet.revision()))
                        .then_some(d.invalidation.as_ref())
                        .flatten()
                })
                .filter(|_| shallow && !deep && !force)
                .and_then(|invalidated| {
                    map.styles
                        .prev_matched(id, parent)
                        .map(|prev| MatchRestriction { prev: prev.as_ref(), invalidated })
                });
            // BUG-284/THREAD-4 срез 2 (`style::share_cache`); result also feeds `build_box`.
            let (mut style, matched_rules) = match restriction {
                Some(restriction) => {
                    let (style, rules) =
                        crate::style::compute_style_restricted(doc, id, sheet, inherited, viewport, dark_mode, &restriction);
                    (Arc::new(style), rules)
                }
                None => map.share_cache.compute(doc, id, sheet, inherited, viewport, dark_mode),
            };
            // BUG-1651: a recompute that lands on the same custom properties still builds them
            // as a fresh `Arc` (a node declaring one `--x` copies the whole inherited map; a
            // child of such a node inherits that copy), so every comparison against the
            // displaced style — and every descendant's — walks ~1200 strings on youtube.
            // Taking the displaced style's allocation back makes them pointer-equal again.
            if incr.is_some()
                && let Some(prev) = map.styles.peek_prev(id, parent).map(|p| p.custom_props.clone())
                && !prev.ptr_eq(&style.custom_props)
                && prev == style.custom_props
            {
                Arc::make_mut(&mut style).custom_props = prev;
            }
            // BUG-341 S24: keep whatever this displaced — the graft still needs
            // to see the style `prev`'s box was built from (`replaced_styles`).
            let displaced = map.styles.write(id, Arc::clone(&style), parent, Some(matched_rules));
            if shallow {
                // Unchanged style under the same parent: the descendants' inherited
                // chain and ancestor matching are what they were. A new node, a moved
                // one or a changed style says nothing of the kind.
                subtree_rematched = displaced.as_ref().is_none_or(|(_, prev_parent)| *prev_parent != parent.raw());
                subtree_changed = subtree_rematched || displaced.as_ref().is_some_and(|(prev, _)| **prev != *style);
                // BUG-935 срез 98: a changed style that differs in `custom_props` alone may spare
                // the descendants a cascade; a node a running flow could reach resumes it on the
                // sheet analysis already made.
                if subtree_changed
                    && !subtree_rematched
                    && let Some((prev, _)) = displaced.as_ref()
                {
                    child_flow = match flow {
                        Some(f) => f.resume(prev, &style),
                        None => CustomFlow::start(doc, sheet, prev, &style),
                    };
                }
            }
            if force {
                note_forced(
                    displaced.as_ref().is_some_and(|(prev, prev_parent)| *prev_parent == parent.raw() && **prev == *style),
                );
            }
            if let Some((prev, _)) = displaced {
                map.replaced_styles.insert(id, prev);
            }
            style
        }
    };

    // CSS Lists L3 §4: counter-reset first, then counter-increment, then counter-set.
    ctx.apply_reset(&style.counter_reset);
    // BUG-1395: `contain: style` — the element's own reset is part of the boundary, its
    // increments/sets and everything below get instances of their own; quotes opened
    // inside are closed again on the way out.
    let style_boundary = (style.contain.0 & crate::style::ContainFlags::STYLE.0 != 0).then(|| ctx.enter_style_boundary());
    let own_mark = ctx.fresh_log.len();
    ctx.apply_increment(&style.counter_increment);
    // CSS Lists L3 §4.4: a `display: list-item` element increments `list-item` by itself unless
    // its `counter-increment`/`counter-set` names it (an `<li>` gets it from `apply_ua_list`).
    if style.display == crate::style::Display::ListItem
        && !style.counter_increment.iter().chain(&style.counter_set).any(|(n, _)| n == "list-item")
    {
        ctx.apply_increment(&[("list-item".to_owned(), 1)]);
    }
    ctx.apply_set(&style.counter_set);
    // Instances logged from here on belong to this element's children; the ones its own
    // properties made live on among its following siblings — unless the element is the
    // boundary, which keeps them from leaking out.
    let fresh_mark = if style_boundary.is_some() { own_mark } else { ctx.fresh_log.len() };

    // BUG-341 S23: an empty snapshot is indistinguishable from no snapshot at
    // all — both consumers reach it through `snap.and_then(|s| s.get(name))`
    // (`content_to_inline_segments`, `content_items_to_string`) — so a document
    // with no counters in scope need not carry one entry per element. That is
    // every document that never uses `counter-reset`/`-increment`/`-set`,
    // including Lumen's own chrome: 828 inserts of an empty `HashMap` per
    // cycle. Exact rather than a sheet-wide predicate: the check is on the live
    // counter stacks, so a document that uses counters in one subtree still
    // skips the entries outside it.
    if !ctx.stacks.is_empty() {
        map.nodes.insert(id, ctx.snapshot());
    }

    // CSS Generated Content L3 §3.2 — ::before quotes are in document order
    // before the element's children; advance and snapshot the quote depth.
    // Always run (even when `style` was reused) — `quote_depth` is a running
    // document-order counter that must stay continuous regardless of which
    // nodes recomputed their style.
    // BUG-341 S10: `pseudo_probe` is the sheet-wide "could any declaration
    // produce quote content" flag — when it is false this probe cannot record a
    // depth, and skipping it removes two pseudo-element cascades per node
    // (measured: 79% of `precompute_counters` on the CC12_KEY cycle, where only
    // a dozen nodes recompute their own style but all 828 were probed).
    let before_resets =
        if ctx.pseudo_probe || crate::style::ua_quote_content(doc, id, "before").is_some() { probe_pseudo(doc, sheet, id, &style, viewport, dark_mode, ctx, map, QuoteSlot::Before) } else { Vec::new() };

    // CSS Overflow L5 — `::scroll-marker` counter/quote probe. Runs at the
    // target's position (see `sm_probe`); resets pop with the element's own.
    let sm_resets = if ctx.sm_probe {
        probe_scroll_marker(doc, sheet, id, &style, viewport, dark_mode, ctx, map)
    } else {
        Vec::new()
    };

    // BUG-935 срез 92: a *shallow* node (its own match is all the delta put in question) whose
    // style came out different no longer takes its subtree with it. A child's style is a
    // function of its own matched rules — unchanged — and of this node's style, so each direct
    // child is recomputed and the walk goes below it only if that came out different (or it moved):
    // the shallow-child rule, applied level by level. Forcing the whole subtree recomputed ~1100
    // descendants to the identical style when ria.ru wrote `style` on a container (forced_same ≈ 100 %).
    let changed_shallow = shallow && subtree_changed && !subtree_rematched && !level_descent_disabled();
    let child_force = force || (subtree_changed && !changed_shallow);
    let child_shallow = is_shallow_root || changed_shallow;
    // BUG-935 срез 102: a change that is `custom_props` alone leaves every descendant's box
    // usable — its style is the old one with a new map, and no box field derived from
    // `custom_props` exists. Only a change beyond it inherits S92's "the child's box must be
    // rebuilt" claim. A flow a pseudo-element rule reads the change through does not qualify:
    // such a box is built from the element's style and would keep the previous value.
    let custom_change = match (fast_used, child_flow.as_ref()) {
        (true, _) => flow.is_some_and(|f| !f.pseudo_dependent()),
        (false, Some(cf)) => !cf.pseudo_dependent(),
        (false, None) => false,
    };
    let child_unclean = unclean || (changed_shallow && !custom_change);
    let mut reuse = Reuse::Clean;
    // For slots with dir=auto and no assigned strong directionality, children should inherit
    // from the slot's parent (the shadow tree parent), not the slot itself.
    // This matches the reference rendering where assigned content renders in the shadow tree context.
    let is_slot_auto_no_strong = {
        let node_data = doc.get(id);
        if let NodeData::Element { name, .. } = &node_data.data {
            name.local == "slot"
                && node_data.get_attr("dir").map(|v| v.trim().to_ascii_lowercase()).as_deref() == Some("auto")
                && slot_assigned_directionality(doc, id).is_none()
        } else {
            false
        }
    };
    let child_inherited: &ComputedStyle = if is_slot_auto_no_strong {
        inherited
    } else {
        &style
    };
    for &child_id in flat.children_of(doc, id) {
        // BUG-341 S27: nothing in the delta can reach this child's subtree, so
        // the walk's whole output for it is a restatement of its input.
        //
        // BUG-935 срез 102: a running custom-property flow reaches this child's
        // descendants through inheritance even when no root names them, so the
        // licence does not hold below a node the flow passes through.
        if child_flow.is_none() && !child_unclean && skip_clean_subtree(doc, flat, map, incr, ctx, id, child_id, child_force) {
            continue;
        }
        let child_reuse = walk(
            doc, sheet, child_id, child_inherited, viewport, flat, ctx, map, dark_mode, incr, child_force, id, child_shallow,
            child_unclean, child_flow.as_ref(),
        );
        reuse = reuse.min(child_reuse);
    }

    // ::after quotes come after all children in document order.
    let after_resets =
        if ctx.pseudo_probe || crate::style::ua_quote_content(doc, id, "after").is_some() { probe_pseudo(doc, sheet, id, &style, viewport, dark_mode, ctx, map, QuoteSlot::After) } else { Vec::new() };

    ctx.pop_reset(&after_resets);
    ctx.pop_reset(&before_resets);
    ctx.pop_reset(&sm_resets);
    ctx.pop_fresh(fresh_mark);
    if let Some(saved) = style_boundary {
        ctx.leave_style_boundary(saved);
    }
    ctx.pop_reset(&style.counter_reset);

    // BUG-341 S4/S16: this node's own style was reused (not recomputed), its
    // own content was not mutated, AND every descendant is itself clean. Only
    // recorded when the delta has a complete content record at all — see
    // `ContentDirty`.
    //
    // BUG-935 срез 102: a subtree whose styles all differ from the previous pass in `custom_props`
    // alone is reusable too, but as its own kind — the box build carries it over and refreshes the
    // carried styles, which `clean_subtrees`' consumer (`ScopedCollection`) must not hear about.
    let content_dirty = incr.is_some_and(|d| d.content_dirty.contains(id));
    let own = if unclean {
        Reuse::Dirty
    } else if fast_used {
        if subtree_changed { Reuse::CustomOnly } else { Reuse::Clean }
    } else if !must_recompute {
        Reuse::Clean
    } else if custom_change {
        Reuse::CustomOnly
    } else {
        Reuse::Dirty
    };
    let subtree = if content_dirty { Reuse::Dirty } else { own.min(reuse) };
    if incr.is_some_and(|d| d.content_dirty.tracked()) {
        match subtree {
            Reuse::Clean => {
                map.clean_subtrees.insert(id);
                note_clean_insert();
            }
            Reuse::CustomOnly => {
                map.custom_only_subtrees.insert(id);
            }
            Reuse::Dirty => {}
        }
    }
    subtree
}

// ─── Counter value formatting ────────────────────────────────────────────────

/// Format a counter integer value according to the given `list-style-type` keyword.
///
/// Supported styles: `decimal` (default), `lower-alpha` / `lower-latin`,
/// `upper-alpha` / `upper-latin`, `lower-roman`, `upper-roman`, `lower-greek`,
/// `disc`, `circle`, `square`, `none`. Unrecognised styles fall back to `decimal`.
pub fn format_counter(val: i32, style: &str) -> String {
    match style.trim() {
        "none" => String::new(),
        "lower-alpha" | "lower-latin" => alpha_counter(val, false),
        "upper-alpha" | "upper-latin" => alpha_counter(val, true),
        "lower-roman" => roman_counter(val, false),
        "upper-roman" => roman_counter(val, true),
        "lower-greek" => greek_counter(val),
        "disc" => "\u{2022}".to_string(),
        "circle" => "\u{25E6}".to_string(),
        "square" => "\u{25AA}".to_string(),
        // "decimal" and everything else:
        _ => val.to_string(),
    }
}

fn alpha_counter(n: i32, upper: bool) -> String {
    if n <= 0 {
        return n.to_string();
    }
    let mut n = n as u32;
    let mut result = Vec::new();
    loop {
        n -= 1;
        let ch = (b'a' + (n % 26) as u8) as char;
        result.push(if upper { ch.to_ascii_uppercase() } else { ch });
        n /= 26;
        if n == 0 {
            break;
        }
    }
    result.iter().rev().collect()
}

fn roman_counter(n: i32, upper: bool) -> String {
    if n <= 0 || n > 3999 {
        return n.to_string();
    }
    const VALS: &[(u32, &str)] = &[
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"),
        (100,  "c"), (90,  "xc"), (50,  "l"), (40,  "xl"),
        (10,   "x"), (9,   "ix"), (5,   "v"), (4,   "iv"),
        (1,    "i"),
    ];
    let mut n = n as u32;
    let mut out = String::new();
    for &(v, s) in VALS {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    if upper { out.to_uppercase() } else { out }
}

fn greek_counter(n: i32) -> String {
    // CSS Counter Styles L3 §6.2: `lower-greek` is alphabetic over 24 letters.
    const GREEK: &[char] = &['α','β','γ','δ','ε','ζ','η','θ','ι','κ','λ','μ',
                              'ν','ξ','ο','π','ρ','σ','τ','υ','φ','χ','ψ','ω'];
    if n <= 0 { return n.to_string(); }
    let mut n = n as usize;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(GREEK[n % GREEK.len()]);
        n /= GREEK.len();
    }
    out.iter().rev().collect()
}

// ─── Custom counter styles (CSS Counter Styles L3) ───────────────────────────

/// Numbering algorithm for a `@counter-style` rule — CSS Counter Styles L3 §4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CounterSystem {
    /// Cycles through symbols repeatedly (§4.2).
    Cyclic,
    /// Positional numeral system using symbols as digits (§4.3).
    Numeric,
    /// Bijective base-N (like spreadsheet columns: A…Z, AA…AZ, …) (§4.4).
    Alphabetic,
    /// Like cyclic but each symbol repeats more times per pass (§4.5).
    Symbolic,
    /// Weighted sum, like roman numerals (§4.6).
    Additive,
    /// Finite range starting at `first` value (§4.1).
    Fixed(i32),
    /// Inherits algorithm + symbols from another counter style (§4.7).
    Extends(String),
    /// Algorithmic predefined style (East Asian longhand, Ethiopic) — §6.4–§6.5.
    /// Only the predefined table in `counter_builtin` produces it.
    Builtin(crate::counter_builtin::BuiltinSystem),
}

/// Counter range bound: `None` means ±infinite (CSS Counter Styles L3 §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RangeBound {
    /// Inclusive lower bound, or `None` for −∞.
    pub min: Option<i32>,
    /// Inclusive upper bound, or `None` for +∞.
    pub max: Option<i32>,
}

/// Range descriptor value (CSS Counter Styles L3 §5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CounterRange {
    /// System-dependent default range.
    Auto,
    /// Explicit list of inclusive ranges.
    Explicit(Vec<RangeBound>),
}

/// Parsed `@counter-style` rule — CSS Counter Styles L3 §2.
#[derive(Debug, Clone, PartialEq)]
pub struct CounterStyleDef {
    /// Numbering algorithm.
    pub system: CounterSystem,
    /// Symbol list for cyclic/alphabetic/symbolic/numeric/fixed systems.
    pub symbols: Vec<String>,
    /// `(weight, symbol)` pairs for additive system, sorted descending by weight.
    pub additive_symbols: Vec<(i32, String)>,
    /// Prepended to every counter representation.
    pub prefix: String,
    /// Appended to every counter representation (default `". "`).
    pub suffix: String,
    /// Range descriptor controlling when fallback is used.
    pub range: CounterRange,
    /// `(min_length, pad_symbol)` — pad representation to min length.
    pub pad: Option<(i32, String)>,
    /// `(negative_prefix, negative_suffix)` applied when value < 0.
    pub negative: (String, String),
    /// Fallback counter style name (default `"decimal"`).
    pub fallback: String,
}

impl Default for CounterStyleDef {
    fn default() -> Self {
        Self {
            system: CounterSystem::Symbolic,
            symbols: Vec::new(),
            additive_symbols: Vec::new(),
            prefix: String::new(),
            suffix: ". ".to_string(),
            range: CounterRange::Auto,
            pad: None,
            negative: ("-".to_string(), String::new()),
            fallback: "decimal".to_string(),
        }
    }
}

/// Maps counter style names to their parsed `CounterStyleDef`.
pub type CounterStyleRegistry = HashMap<String, CounterStyleDef>;

/// Build a `CounterStyleRegistry` from all `@counter-style` rules in a stylesheet.
pub fn build_counter_style_registry(sheet: &Stylesheet) -> CounterStyleRegistry {
    sheet
        .counter_styles
        .iter()
        .map(|rule| (rule.name.clone(), parse_counter_style_descriptors(&rule.declarations)))
        .collect()
}

fn parse_counter_style_descriptors(
    declarations: &[lumen_css_parser::Declaration],
) -> CounterStyleDef {
    let mut def = CounterStyleDef::default();
    for decl in declarations {
        match decl.property.trim().to_ascii_lowercase().as_str() {
            "system" => def.system = parse_counter_system(&decl.value),
            "symbols" => def.symbols = parse_symbols_list(&decl.value),
            "additive-symbols" => def.additive_symbols = parse_additive_symbols(&decl.value),
            "prefix" => def.prefix = parse_single_symbol(&decl.value),
            "suffix" => def.suffix = parse_single_symbol(&decl.value),
            "range" => def.range = parse_counter_range(&decl.value),
            "pad" => def.pad = parse_pad_descriptor(&decl.value),
            "negative" => def.negative = parse_negative_descriptor(&decl.value),
            "fallback" => def.fallback = decl.value.trim().to_string(),
            _ => {}
        }
    }
    def
}

fn parse_counter_system(value: &str) -> CounterSystem {
    let s = value.trim().to_ascii_lowercase();
    if s == "cyclic" {
        CounterSystem::Cyclic
    } else if s == "numeric" {
        CounterSystem::Numeric
    } else if s == "alphabetic" {
        CounterSystem::Alphabetic
    } else if s == "symbolic" {
        CounterSystem::Symbolic
    } else if s == "additive" {
        CounterSystem::Additive
    } else if let Some(rest) = s.strip_prefix("fixed") {
        let start = rest.trim().parse::<i32>().unwrap_or(1);
        CounterSystem::Fixed(start)
    } else if let Some(rest) = s.strip_prefix("extends") {
        CounterSystem::Extends(rest.trim().to_string())
    } else {
        CounterSystem::Symbolic
    }
}

/// Parse a CSS symbol list (space-separated quoted strings or idents).
fn parse_symbols_list(value: &str) -> Vec<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut symbols = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        if chars[i] == '"' || chars[i] == '\'' {
            let quote = chars[i];
            i += 1;
            let (s, end) = parse_css_string_from(&chars, i, quote);
            i = end;
            symbols.push(s);
        } else {
            let start = i;
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            let tok: String = chars[start..i].iter().collect();
            if !tok.is_empty() {
                symbols.push(tok);
            }
        }
    }
    symbols
}

/// Parse a single CSS symbol (quoted string or ident).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn parse_single_symbol(value: &str) -> String {
    let s = value.trim();
    if (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')) {
        let inner: Vec<char> = s[1..s.len() - 1].chars().collect();
        let (result, _) = parse_css_string_from(&inner, 0, s.chars().next().unwrap());
        result
    } else {
        s.to_string()
    }
}

/// Parse `additive-symbols: <integer> <symbol> (, <integer> <symbol>)*`.
fn parse_additive_symbols(value: &str) -> Vec<(i32, String)> {
    let mut result = Vec::new();
    for part in value.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let chars: Vec<char> = part.chars().collect();
        let mut i = 0;
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        // Parse leading integer
        let neg = i < chars.len() && chars[i] == '-';
        if neg {
            i += 1;
        }
        let num_start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i == num_start {
            continue;
        }
        let num_str: String = chars[if neg { num_start - 1 } else { num_start }..i]
            .iter()
            .collect();
        let Ok(num) = num_str.parse::<i32>() else {
            continue;
        };
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let sym_str: String = chars[i..].iter().collect();
        let sym = parse_single_symbol(sym_str.trim());
        result.push((num, sym));
    }
    // Spec requires descending order for the additive algorithm.
    result.sort_unstable_by_key(|&(w, _): &(i32, _)| std::cmp::Reverse(w));
    result
}

/// Parse `range: auto | [ [ <integer> | infinite ]{2} ]#`.
fn parse_counter_range(value: &str) -> CounterRange {
    let v = value.trim().to_ascii_lowercase();
    if v == "auto" {
        return CounterRange::Auto;
    }
    let mut bounds = Vec::new();
    for pair in v.split(',') {
        let parts: Vec<&str> = pair.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        let min = if parts[0] == "infinite" {
            None
        } else {
            parts[0].parse::<i32>().ok()
        };
        let max = if parts[1] == "infinite" {
            None
        } else {
            parts[1].parse::<i32>().ok()
        };
        bounds.push(RangeBound { min, max });
    }
    if bounds.is_empty() {
        CounterRange::Auto
    } else {
        CounterRange::Explicit(bounds)
    }
}

/// Parse `pad: <integer> <symbol>`.
fn parse_pad_descriptor(value: &str) -> Option<(i32, String)> {
    let chars: Vec<char> = value.trim().chars().collect();
    let mut i = 0;
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    let num_start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == num_start {
        return None;
    }
    let num_str: String = chars[num_start..i].iter().collect();
    let Ok(len) = num_str.parse::<i32>() else {
        return None;
    };
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    let sym_str: String = chars[i..].iter().collect();
    let sym = parse_single_symbol(sym_str.trim());
    Some((len, sym))
}

/// Parse `negative: <symbol> <symbol>?` — prefix and optional suffix.
fn parse_negative_descriptor(value: &str) -> (String, String) {
    let v = value.trim();
    // May be one or two space-separated symbols (each can be a quoted string).
    let syms = parse_symbols_list(v);
    let prefix = syms.first().cloned().unwrap_or_else(|| "-".to_string());
    let suffix = syms.get(1).cloned().unwrap_or_default();
    (prefix, suffix)
}

/// Parse a quoted CSS string body (char array starting after the opening quote).
/// Returns (unescaped_string, index_after_closing_quote).
fn parse_css_string_from(chars: &[char], start: usize, quote: char) -> (String, usize) {
    let mut result = String::new();
    let mut i = start;
    while i < chars.len() {
        let c = chars[i];
        if c == quote {
            i += 1; // skip closing quote
            break;
        }
        if c == '\\' {
            i += 1;
            // Collect up to 6 hex digits
            let mut hex = String::new();
            while i < chars.len() && chars[i].is_ascii_hexdigit() && hex.len() < 6 {
                hex.push(chars[i]);
                i += 1;
            }
            if !hex.is_empty() {
                // Skip optional single whitespace after hex escape (CSS §4.1.3)
                if i < chars.len()
                    && (chars[i] == ' ' || chars[i] == '\t' || chars[i] == '\n'
                        || chars[i] == '\r' || chars[i] == '\x0C')
                {
                    i += 1;
                }
                if let Ok(code) = u32::from_str_radix(&hex, 16)
                    && let Some(ch) = char::from_u32(code)
                {
                    result.push(ch);
                }
            } else if i < chars.len() {
                // Non-hex escape: include character literally
                result.push(chars[i]);
                i += 1;
            }
        } else {
            result.push(c);
            i += 1;
        }
    }
    (result, i)
}

// ─── Counter formatting with registry ────────────────────────────────────────

impl CounterStyleDef {
    /// Check whether `val` is within the effective range for this style.
    fn in_range(&self, val: i32) -> bool {
        match &self.range {
            CounterRange::Auto => self.auto_in_range(val),
            CounterRange::Explicit(bounds) => bounds.iter().any(|b| {
                b.min.is_none_or(|m| val >= m) && b.max.is_none_or(|m| val <= m)
            }),
        }
    }

    fn auto_in_range(&self, val: i32) -> bool {
        match &self.system {
            CounterSystem::Cyclic | CounterSystem::Numeric => true,
            CounterSystem::Alphabetic | CounterSystem::Symbolic => val >= 1,
            CounterSystem::Additive => val >= 0,
            CounterSystem::Fixed(start) => {
                val >= *start
                    && (val as i64 - *start as i64) < self.symbols.len() as i64
            }
            CounterSystem::Extends(_) | CounterSystem::Builtin(_) => true,
        }
    }
}

/// The counter style named `name`: an author `@counter-style` first, then a
/// predefined style (CSS Counter Styles L3 §6).
fn lookup_style<'a>(
    name: &str,
    registry: &'a CounterStyleRegistry,
) -> Option<&'a CounterStyleDef> {
    registry.get(name).or_else(|| crate::counter_builtin::lookup(name))
}

/// Representation of `val` for `counter()` / `counters()`: the author
/// `@counter-style` or predefined style first, then the legacy keyword set.
/// Prefix and suffix are *not* part of it (CSS Counter Styles L3 §3.1) — use
/// [`format_marker_with_registry`] for `::marker` text.
pub fn format_counter_with_registry(
    val: i32,
    style_name: &str,
    registry: &CounterStyleRegistry,
) -> String {
    match lookup_style(style_name, registry) {
        Some(def) => representation(val, def, registry, 8),
        None => format_counter(val, style_name),
    }
}

/// `::marker` text of `val`: prefix + representation + suffix of the style
/// (CSS Counter Styles L3 §2.7). Unknown names fall back to bare decimal.
pub fn format_marker_with_registry(
    val: i32,
    style_name: &str,
    registry: &CounterStyleRegistry,
) -> String {
    match lookup_style(style_name, registry) {
        Some(def) => format_with_def(val, def, registry, 8),
        None => format_counter(val, style_name),
    }
}

/// Prefix + representation + suffix (depth-limited to avoid cycles).
fn format_with_def(
    val: i32,
    def: &CounterStyleDef,
    registry: &CounterStyleRegistry,
    depth: u32,
) -> String {
    if depth == 0 {
        return val.to_string();
    }
    let (prefix, suffix) = affixes(def, registry, depth - 1);
    format!("{prefix}{}{suffix}", representation(val, def, registry, depth))
}

/// Prefix and suffix of `def`; an `extends` style takes the base's unless it
/// has its own (a descriptor left at its default is indistinguishable from an
/// explicit one, so a derived style keeps the base's affixes only when the
/// base is a distinct, resolvable style).
fn affixes<'a>(
    def: &'a CounterStyleDef,
    registry: &'a CounterStyleRegistry,
    depth: u32,
) -> (&'a str, &'a str) {
    if let CounterSystem::Extends(base) = &def.system
        && depth > 0
        && let Some(base_def) = lookup_style(base, registry)
        && def.prefix.is_empty()
        && def.suffix == CounterStyleDef::default().suffix
    {
        return affixes(base_def, registry, depth - 1);
    }
    (&def.prefix, &def.suffix)
}

/// Representation of `val` in `def`: system algorithm, then `negative` and
/// `pad`, with the `fallback` style when the value is out of range or the
/// system cannot express it (CSS Counter Styles L3 §2.1–§2.4).
fn representation(
    val: i32,
    def: &CounterStyleDef,
    registry: &CounterStyleRegistry,
    depth: u32,
) -> String {
    if depth == 0 {
        return val.to_string();
    }

    // Check range; use fallback if out of range.
    if !def.in_range(val) {
        return fallback_representation(val, &def.fallback, registry, depth - 1);
    }

    // Step 1: Generate initial token using system algorithm.
    let abs = val.unsigned_abs() as i32;
    let token_opt = match &def.system {
        CounterSystem::Cyclic => {
            format_cyclic(val, &def.symbols)
        }
        CounterSystem::Numeric => {
            format_numeric(abs, &def.symbols)
        }
        CounterSystem::Alphabetic => {
            if val < 1 {
                None
            } else {
                format_alphabetic(val, &def.symbols)
            }
        }
        CounterSystem::Symbolic => {
            if val < 1 {
                None
            } else {
                format_symbolic(val, &def.symbols)
            }
        }
        CounterSystem::Additive => {
            format_additive(val, &def.additive_symbols)
        }
        CounterSystem::Fixed(first) => {
            let idx = val - first;
            if idx < 0 || (idx as usize) >= def.symbols.len() {
                None
            } else {
                Some(def.symbols[idx as usize].clone())
            }
        }
        CounterSystem::Builtin(algorithm) => algorithm.represent(i64::from(val).abs()),
        CounterSystem::Extends(name) => {
            // Delegate entirely to the named base style.
            return match lookup_style(name, registry) {
                Some(base) => representation(val, base, registry, depth - 1),
                None => format_counter(val, name),
            };
        }
    };

    let Some(mut token) = token_opt else {
        return fallback_representation(val, &def.fallback, registry, depth - 1);
    };

    // Step 2: Apply negative descriptor for negative values.
    if val < 0 {
        token = format!("{}{}{}", def.negative.0, token, def.negative.1);
    }

    // Step 3: Apply pad descriptor.
    if let Some((min_len, pad_sym)) = &def.pad {
        let cur_len = token.chars().count() as i32;
        if cur_len < *min_len {
            let needed = (*min_len - cur_len) as usize;
            let padding = pad_sym.repeat(needed);
            token = format!("{padding}{token}");
        }
    }

    token
}

/// The fallback style's *representation* — prefix and suffix stay those of the
/// style that fell back (CSS Counter Styles L3 §2.1).
fn fallback_representation(
    val: i32,
    fallback: &str,
    registry: &CounterStyleRegistry,
    depth: u32,
) -> String {
    match lookup_style(fallback, registry) {
        Some(def) => representation(val, def, registry, depth),
        None => format_counter(val, fallback),
    }
}

fn format_cyclic(val: i32, symbols: &[String]) -> Option<String> {
    if symbols.is_empty() {
        return None;
    }
    let len = symbols.len() as i32;
    // CSS spec: index = (val - 1) mod S, using mathematical (Euclidean) modulo.
    let idx = (val - 1).rem_euclid(len) as usize;
    Some(symbols[idx].clone())
}

fn format_numeric(abs: i32, symbols: &[String]) -> Option<String> {
    let len = symbols.len();
    if len < 2 {
        return None;
    }
    if abs == 0 {
        return Some(symbols[0].clone());
    }
    let mut digits: Vec<&str> = Vec::new();
    let mut n = abs as usize;
    while n > 0 {
        digits.push(&symbols[n % len]);
        n /= len;
    }
    digits.reverse();
    Some(digits.join(""))
}

fn format_alphabetic(val: i32, symbols: &[String]) -> Option<String> {
    if symbols.is_empty() || val < 1 {
        return None;
    }
    let len = symbols.len();
    let mut n = val as usize;
    let mut chars: Vec<&str> = Vec::new();
    loop {
        n -= 1;
        chars.push(&symbols[n % len]);
        n /= len;
        if n == 0 {
            break;
        }
    }
    chars.reverse();
    Some(chars.join(""))
}

fn format_symbolic(val: i32, symbols: &[String]) -> Option<String> {
    if symbols.is_empty() || val < 1 {
        return None;
    }
    let len = symbols.len();
    let idx = (val as usize - 1) % len;
    let repeat = (val as usize - 1) / len + 1;
    Some(symbols[idx].repeat(repeat))
}

/// CSS Counter Styles L3 §2 — format counter `n` using a resolved `CounterStyleDef`.
///
/// Public entry point for single-definition formatting. Used in list-marker
/// building and `content:` counter resolution when the definition is already
/// resolved from the registry.
pub fn resolve_counter_value(def: &CounterStyleDef, n: i32, registry: &CounterStyleRegistry) -> String {
    format_with_def(n, def, registry, 8)
}

/// CSS Lists L3 §2.1 — canonical wiring point for `list-style-type` + `@counter-style`.
///
/// Builds the full marker text string for a list item, consulting `registry` for
/// custom `@counter-style` definitions first. Built-in types use the standard
/// formatting with ". " suffix. Bullet types (Disc/Circle/Square) return `""` —
/// they are rendered as geometric shapes by the display-list emitter.
///
/// CSS: list-style-type (custom counter-style) — `ListStyleType::Custom(name)`
/// маршрутизируется через `format_counter_with_registry(ordinal, name, registry)`.
pub fn build_list_marker_text(
    lst: ListStyleType,
    ordinal: i32,
    registry: &CounterStyleRegistry,
) -> String {
    match lst {
        // Bullets rendered geometrically; no text needed.
        ListStyleType::None | ListStyleType::Disc | ListStyleType::Circle | ListStyleType::Square => String::new(),
        // Built-in counter styles: format ordinal then append ". ".
        ListStyleType::Decimal => format!("{}. ", format_counter_with_registry(ordinal, "decimal", registry)),
        ListStyleType::DecimalLeadingZero => format!("{}{:02}. ", if ordinal < 0 { "-" } else { "" }, ordinal.unsigned_abs()),
        ListStyleType::LowerRoman => format!("{}. ", format_counter_with_registry(ordinal, "lower-roman", registry)),
        ListStyleType::UpperRoman => format!("{}. ", format_counter_with_registry(ordinal, "upper-roman", registry)),
        ListStyleType::LowerAlpha => format!("{}. ", format_counter_with_registry(ordinal, "lower-alpha", registry)),
        ListStyleType::UpperAlpha => format!("{}. ", format_counter_with_registry(ordinal, "upper-alpha", registry)),
        ListStyleType::LowerGreek => format!("{}. ", format_counter_with_registry(ordinal, "lower-greek", registry)),
        ListStyleType::Custom(ref name) => format_marker_with_registry(ordinal, name, registry),
    }
}

fn format_additive(val: i32, tuples: &[(i32, String)]) -> Option<String> {
    if val < 0 {
        return None;
    }
    if val == 0 {
        return tuples
            .iter()
            .find(|(w, _)| *w == 0)
            .map(|(_, s)| s.clone());
    }
    let mut result = String::new();
    let mut remaining = val as u64;
    for (weight, symbol) in tuples {
        if *weight <= 0 {
            continue;
        }
        let w = *weight as u64;
        if remaining >= w {
            let count = (remaining / w) as usize;
            remaining -= w * count as u64;
            for _ in 0..count {
                result.push_str(symbol);
            }
        }
    }
    if remaining > 0 { None } else { Some(result) }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_decimal() {
        assert_eq!(format_counter(1, "decimal"), "1");
        assert_eq!(format_counter(42, "decimal"), "42");
        assert_eq!(format_counter(0, "decimal"), "0");
        assert_eq!(format_counter(-1, "decimal"), "-1");
    }

    #[test]
    fn format_lower_alpha() {
        assert_eq!(format_counter(1, "lower-alpha"), "a");
        assert_eq!(format_counter(26, "lower-alpha"), "z");
        assert_eq!(format_counter(27, "lower-alpha"), "aa");
        assert_eq!(format_counter(52, "lower-alpha"), "az");
        assert_eq!(format_counter(53, "lower-alpha"), "ba");
    }

    #[test]
    fn format_upper_alpha() {
        assert_eq!(format_counter(1, "upper-alpha"), "A");
        assert_eq!(format_counter(26, "upper-alpha"), "Z");
        assert_eq!(format_counter(27, "upper-alpha"), "AA");
    }

    #[test]
    fn format_lower_roman() {
        assert_eq!(format_counter(1, "lower-roman"), "i");
        assert_eq!(format_counter(4, "lower-roman"), "iv");
        assert_eq!(format_counter(9, "lower-roman"), "ix");
        assert_eq!(format_counter(14, "lower-roman"), "xiv");
        assert_eq!(format_counter(40, "lower-roman"), "xl");
        assert_eq!(format_counter(90, "lower-roman"), "xc");
        assert_eq!(format_counter(400, "lower-roman"), "cd");
        assert_eq!(format_counter(900, "lower-roman"), "cm");
        assert_eq!(format_counter(1994, "lower-roman"), "mcmxciv");
    }

    #[test]
    fn format_upper_roman() {
        assert_eq!(format_counter(1994, "upper-roman"), "MCMXCIV");
    }

    #[test]
    fn format_none() {
        assert_eq!(format_counter(5, "none"), "");
    }

    #[test]
    fn counter_ctx_reset_increment_pop() {
        let mut ctx = CounterCtx::default();
        ctx.apply_reset(&[("x".into(), 0)]);
        ctx.apply_increment(&[("x".into(), 1)]);
        assert_eq!(ctx.stacks["x"], vec![1]);

        // Nested scope
        ctx.apply_reset(&[("x".into(), 10)]);
        ctx.apply_increment(&[("x".into(), 1)]);
        assert_eq!(ctx.stacks["x"], vec![1, 11]);

        ctx.pop_reset(&[("x".into(), 10)]);
        assert_eq!(ctx.stacks["x"], vec![1]);

        ctx.pop_reset(&[("x".into(), 0)]);
        assert!(!ctx.stacks.contains_key("x"));
    }

    // ── quote nesting depth (CSS Generated Content L3 §3.2) ──────────────────

    #[test]
    fn quote_depths_nested_document_order() {
        // Document order for `<q><q></q></q>`: outer ::before open, inner
        // ::before open, inner ::after close, outer ::after close.
        let mut depth = 0;
        let ob = record_quote_depths(&Content::Items(std::sync::Arc::new(vec![ContentItem::OpenQuote])), &mut depth);
        let ib = record_quote_depths(&Content::Items(std::sync::Arc::new(vec![ContentItem::OpenQuote])), &mut depth);
        let ia = record_quote_depths(&Content::Items(std::sync::Arc::new(vec![ContentItem::CloseQuote])), &mut depth);
        let oa = record_quote_depths(&Content::Items(std::sync::Arc::new(vec![ContentItem::CloseQuote])), &mut depth);
        assert_eq!(ob, vec![0]);
        assert_eq!(ib, vec![1]);
        assert_eq!(ia, vec![1]);
        assert_eq!(oa, vec![0]);
        assert_eq!(depth, 0);
    }

    #[test]
    fn quote_depths_no_quote_adjusts_without_emit() {
        let mut depth = 0;
        let v = record_quote_depths(
            &Content::Items(std::sync::Arc::new(vec![
                ContentItem::OpenQuote,
                ContentItem::NoOpenQuote,
                ContentItem::CloseQuote,
                ContentItem::NoCloseQuote,
            ])),
            &mut depth,
        );
        // open→emit 0 (depth 1); no-open→depth 2; close→depth 1, emit 1; no-close→depth 0.
        assert_eq!(v, vec![0, 1]);
        assert_eq!(depth, 0);
    }

    #[test]
    fn quote_depths_close_underflow_clamped() {
        let mut depth = 0;
        let v = record_quote_depths(&Content::Items(std::sync::Arc::new(vec![ContentItem::CloseQuote])), &mut depth);
        // Unbalanced close at depth 0 stays at 0 (saturating).
        assert_eq!(v, vec![0]);
        assert_eq!(depth, 0);
    }

    #[test]
    fn quote_depths_non_items_content_empty() {
        let mut depth = 3;
        let v = record_quote_depths(&Content::Normal, &mut depth);
        assert!(v.is_empty());
        assert_eq!(depth, 3);
    }

    #[test]
    fn counter_ctx_auto_create_on_increment() {
        let mut ctx = CounterCtx::default();
        ctx.apply_increment(&[("y".into(), 1)]);
        assert_eq!(ctx.stacks["y"], vec![1]);
    }

    #[test]
    fn counter_ctx_set_overrides_increment() {
        // CSS Lists L3 §4: order is reset → increment → set, so set wins.
        let mut ctx = CounterCtx::default();
        ctx.apply_reset(&[("c".into(), 0)]);
        ctx.apply_increment(&[("c".into(), 1)]);
        ctx.apply_set(&[("c".into(), 5)]);
        assert_eq!(ctx.stacks["c"], vec![5]);
    }

    #[test]
    fn counter_ctx_set_auto_creates() {
        // counter-set on a counter that was never reset acts as if it created it.
        let mut ctx = CounterCtx::default();
        ctx.apply_set(&[("z".into(), 7)]);
        assert_eq!(ctx.stacks["z"], vec![7]);
    }

    #[test]
    fn counter_ctx_set_only_top_scope() {
        // counter-set targets the innermost scope, leaving outer scopes intact.
        let mut ctx = CounterCtx::default();
        ctx.apply_reset(&[("c".into(), 1)]);
        ctx.apply_reset(&[("c".into(), 10)]);
        ctx.apply_set(&[("c".into(), 99)]);
        assert_eq!(ctx.stacks["c"], vec![1, 99]);
    }

    #[test]
    fn counter_set_test97_sibling_rows() {
        // BUG-213 / TEST-97: regression for the full counter-set row sequence.
        // body { counter-reset: c 0 } scopes a single counter `c`; five sibling
        // rows mutate it in document order. Each row's snapshot (value after its
        // own reset → increment → set, before children) is what `::before
        // { content: counter(c) }` renders. Expected: 5, 6, 0, 1, 42 — matching
        // Edge pixel-for-pixel (CSS Lists L3 §4: set wins over a same-element
        // increment; counter-set on a never-reset-this-element counter sets the
        // existing scope).
        let mut ctx = CounterCtx::default();
        // body: counter-reset: c 0
        let body_reset = [("c".to_string(), 0)];
        ctx.apply_reset(&body_reset);

        let top = |ctx: &CounterCtx| *ctx.stacks["c"].last().unwrap();

        // .r1 { counter-set: c 5 } → 5
        ctx.apply_set(&[("c".into(), 5)]);
        assert_eq!(top(&ctx), 5, "r1: set 5 on reset-0 counter");

        // .r2 { counter-increment: c } → 6
        ctx.apply_increment(&[("c".into(), 1)]);
        assert_eq!(top(&ctx), 6, "r2: increment from 5");

        // .r3 { counter-increment: c; counter-set: c 0 } → 0 (set wins)
        ctx.apply_increment(&[("c".into(), 1)]);
        ctx.apply_set(&[("c".into(), 0)]);
        assert_eq!(top(&ctx), 0, "r3: increment to 7 then set 0, set wins");

        // .r4 { counter-increment: c } → 1
        ctx.apply_increment(&[("c".into(), 1)]);
        assert_eq!(top(&ctx), 1, "r4: increment from 0");

        // .r5 { counter-set: c 42 } → 42
        ctx.apply_set(&[("c".into(), 42)]);
        assert_eq!(top(&ctx), 42, "r5: set 42");
    }

    /// BUG-341 S23 gate — **by counter, on both arms**.
    ///
    /// `walk` used to store one snapshot per element unconditionally; in a
    /// document with no counters in scope every one of them was empty, and an
    /// empty snapshot is indistinguishable from an absent one at both consumers.
    /// The assertion is on the *number of stored snapshots*, which no rendering
    /// diff can see — an empty document renders identically either way.
    ///
    /// The second arm is what makes the first mean anything: storing nothing at
    /// all would pass arm 1 and silently render every `counter()` as `0`.
    #[test]
    fn bug341_s23_counter_snapshots_are_stored_only_where_a_counter_is_in_scope() {
        let vp = Size::new(800.0, 600.0);
        fn all_ids(doc: &Document, id: NodeId, out: &mut Vec<NodeId>) {
            out.push(id);
            for &c in &doc.get(id).children {
                all_ids(doc, c, out);
            }
        }
        let stored = |html: &str, css: &str| {
            let doc = lumen_html_parser::parse(html);
            let flat = lumen_dom::build_flat_tree(&doc);
            let map = precompute_counters(&doc, &lumen_css_parser::parse(css), vp, &flat, false);
            let mut ids = Vec::new();
            all_ids(&doc, doc.root(), &mut ids);
            ids.into_iter().filter(|&id| map.counters(id).is_some()).count()
        };

        // Arm 1 — no counter anywhere: not one snapshot for ~6 elements.
        assert_eq!(
            stored("<div><p>a</p><p>b</p></div>", "p { color: red; }"),
            0,
            "a document with no counters must store no counter snapshots"
        );

        // Arm 2 — a counter in scope: every element inside the scope keeps its
        // snapshot, and the values are the ones `counter()` would render.
        let doc = lumen_html_parser::parse("<ol><li>a</li><li>b</li></ol>");
        let flat = lumen_dom::build_flat_tree(&doc);
        let css = "ol { counter-reset: n 0; } li { counter-increment: n; }";
        let map = precompute_counters(&doc, &lumen_css_parser::parse(css), vp, &flat, false);
        let mut ids = Vec::new();
        all_ids(&doc, doc.root(), &mut ids);
        let lis: Vec<NodeId> = ids
            .into_iter()
            .filter(|&id| doc.get(id).element_name().is_some_and(|q| q.local.as_str() == "li"))
            .collect();
        assert_eq!(lis.len(), 2, "fixture must hold two <li>");
        let value = |id: NodeId| {
            map.counters(id)
                .and_then(|s| s.get("n"))
                .and_then(|v| v.last())
                .copied()
        };
        assert_eq!(value(lis[0]), Some(1), "first <li> must still see n=1");
        assert_eq!(value(lis[1]), Some(2), "second <li> must still see n=2");
    }

    /// BUG-341 S26 gate — **by counter, on both arms**, and the second arm is
    /// the one that guards against visible corruption.
    ///
    /// A cycle whose delta says nothing changed must not enter `walk` at all.
    /// That is unobservable in the output by construction — the walk's whole
    /// contribution on such a cycle is to restate its input — so only a counter
    /// can tell "did not walk" from "walked and reused everything", which is the
    /// S8 lesson applied to a stage instead of to a reuse mechanism.
    ///
    /// Arm two: the map's `nodes`/`quotes` collections are rebuilt by the walk,
    /// not carried, so a pass that skips the walk hands back empty ones. On a
    /// document that uses counters that would silently render every `counter()`
    /// as nothing — visible corruption, not a slow frame. The licence is the
    /// `generated_content` bit the previous pass stamped into the carried cache,
    /// and this arm is what proves the bit is actually consulted: without it,
    /// arm one passes and the counter text disappears.
    #[test]
    fn bug341_s26_an_unchanged_cycle_skips_the_walk_unless_it_generates_content() {
        let vp = Size::new(800.0, 600.0);

        // One cycle over `html`/`css` whose delta says nothing changed, run on
        // the cache a full pass produced. Returns (nodes walk entered, the map).
        let unchanged_cycle = |html: &str, css: &str| {
            let doc = lumen_html_parser::parse(html);
            let sheet = lumen_css_parser::parse(css);
            let flat = lumen_dom::build_flat_tree(&doc);
            let full = precompute_counters(&doc, &sheet, vp, &flat, false);
            let delta = RestyleDelta { invalidation: None, attr_changed: None,
                prev_styles: full.into_styles(),
                dirty_roots: HashSet::new(),
                content_dirty: ContentDirty::Nothing,
                shallow_roots: Default::default(), point_roots: Default::default(),
            };
            set_incremental_restyle(true);
            let _ = take_cascade_stats();
            let map = incremental_precompute_counters(&doc, &sheet, vp, &flat, false, delta);
            let stats = take_cascade_stats();
            set_incremental_restyle(false);
            (stats, map, doc)
        };

        // Arm 1 — no generated content: the walk is skipped outright.
        let (stats, map, doc) = unchanged_cycle("<div><p>a</p><p>b</p></div>", "p { color: red; }");
        assert_eq!(
            stats.visited, 0,
            "a cycle with an empty root set, no content mutation and a carried cache re-walked \
             {} node(s) to conclude what the delta already stated. Every element would take the \
             reuse branch and every node report itself clean, so the output is identical either \
             way — which is precisely why this has to be a counter.",
            stats.visited,
        );
        assert_eq!(stats.recomputed, 0, "and it must not have re-cascaded anything");
        // The set the skipped walk still has to produce: the document's element
        // children, which is what the reuse index stops at.
        let html_el = doc
            .get(doc.root())
            .children
            .iter()
            .copied()
            .find(|&c| matches!(doc.get(c).data, NodeData::Element { .. }))
            .expect("fixture must have a root element");
        assert!(
            map.clean_subtrees().contains(&html_el),
            "the skipped walk must still license reuse of the root element's subtree, or the box \
             stage rebuilds the whole tree it was about to move"
        );

        // Arm 2 — the same shape of cycle on a document that *does* generate
        // content must walk, and must still know its counter values.
        let (stats, map, doc) = unchanged_cycle(
            "<ol><li>a</li><li>b</li></ol>",
            "ol { counter-reset: n 0; } li { counter-increment: n; } li::before { content: counter(n); }",
        );
        assert!(
            stats.visited > 0,
            "a document whose previous pass recorded counter snapshots must keep walking — the \
             snapshots are rebuilt by the walk, not carried, so skipping it hands the box stage \
             an empty counter map and every `counter()` renders as nothing"
        );
        let mut ids = Vec::new();
        fn all_ids(doc: &Document, id: NodeId, out: &mut Vec<NodeId>) {
            out.push(id);
            for &c in &doc.get(id).children {
                all_ids(doc, c, out);
            }
        }
        all_ids(&doc, doc.root(), &mut ids);
        let lis: Vec<NodeId> = ids
            .into_iter()
            .filter(|&id| doc.get(id).element_name().is_some_and(|q| q.local.as_str() == "li"))
            .collect();
        assert_eq!(lis.len(), 2, "fixture must hold two <li>");
        let value = |id: NodeId| map.counters(id).and_then(|s| s.get("n")).and_then(|v| v.last()).copied();
        assert_eq!(value(lis[0]), Some(1), "first <li> must still see n=1 after the cycle");
        assert_eq!(value(lis[1]), Some(2), "second <li> must still see n=2 after the cycle");
    }

    /// BUG-341 S26 gate: and a cycle that *does* carry a change must still walk.
    ///
    /// Separate from the test above because it guards a different failure: the
    /// cheapest way to zero the visit counter is to stop cascading altogether,
    /// which arm one of the test above cannot see.
    #[test]
    fn bug341_s26_a_cycle_with_a_real_change_still_walks() {
        let vp = Size::new(800.0, 600.0);
        let doc = lumen_html_parser::parse("<div id=a><p>x</p></div>");
        let sheet = lumen_css_parser::parse("p { color: red; }");
        let flat = lumen_dom::build_flat_tree(&doc);
        let full = precompute_counters(&doc, &sheet, vp, &flat, false);
        let target = doc.find_by_id("a").expect("fixture must have #a");

        let mut dirty_roots = HashSet::new();
        dirty_roots.insert(target);
        let delta = RestyleDelta { invalidation: None, attr_changed: None,
            prev_styles: full.into_styles(),
            dirty_roots,
            content_dirty: ContentDirty::Nothing,
            shallow_roots: Default::default(), point_roots: Default::default(),
        };
        set_incremental_restyle(true);
        let _ = take_cascade_stats();
        let _ = incremental_precompute_counters(&doc, &sheet, vp, &flat, false, delta);
        let stats = take_cascade_stats();
        set_incremental_restyle(false);

        assert!(
            stats.visited > 0 && stats.recomputed > 0,
            "a delta naming a dirty root must still reach the cascade — visited={} recomputed={}",
            stats.visited,
            stats.recomputed,
        );
    }

    /// BUG-341 S27 test rig: one incremental cycle over `doc`/`sheet` with the
    /// given delta, run on the cache `prev` left behind.
    ///
    /// Returns `(stats, map)`. The caller supplies the two node sets, which is
    /// the whole point: every gate below is about which parts of the document
    /// those two sets can reach.
    fn s27_cycle(
        doc: &Document,
        sheet: &Stylesheet,
        prev: CascadeStyles,
        dirty_roots: HashSet<NodeId>,
        content: &HashSet<NodeId>,
    ) -> (CascadeStats, CounterMap) {
        let vp = Size::new(800.0, 600.0);
        let flat = lumen_dom::build_flat_tree(doc);
        let delta = RestyleDelta { invalidation: None, attr_changed: None,
            prev_styles: prev,
            dirty_roots,
            content_dirty: ContentDirty::Nodes(content),
            shallow_roots: Default::default(), point_roots: Default::default(),
        };
        set_incremental_restyle(true);
        let _ = take_cascade_stats();
        let map = incremental_precompute_counters(doc, sheet, vp, &flat, false, delta);
        let stats = take_cascade_stats();
        set_incremental_restyle(false);
        (stats, map)
    }

    /// Every node of `doc` in document order, for tests that need to pick one.
    fn s27_all_ids(doc: &Document) -> Vec<NodeId> {
        fn rec(doc: &Document, id: NodeId, out: &mut Vec<NodeId>) {
            out.push(id);
            for &c in &doc.get(id).children {
                rec(doc, c, out);
            }
        }
        let mut out = Vec::new();
        rec(doc, doc.root(), &mut out);
        out
    }

    fn s27_find(doc: &Document, local: &str) -> NodeId {
        s27_all_ids(doc)
            .into_iter()
            .find(|&id| doc.get(id).element_name().is_some_and(|q| q.local.as_str() == local))
            .unwrap_or_else(|| panic!("fixture must contain <{local}>"))
    }

    /// A full cascade over `doc`/`sheet`, handing back the cache it filled.
    fn s27_cold(doc: &Document, sheet: &Stylesheet) -> CascadeStyles {
        let vp = Size::new(800.0, 600.0);
        let flat = lumen_dom::build_flat_tree(doc);
        precompute_counters(doc, sheet, vp, &flat, false).into_styles()
    }

    /// BUG-341 S27 gate: a cycle whose delta names one node must enter that
    /// node's chain and nothing else.
    ///
    /// A counter gate, not a differential one, for the S8 reason: a traversal
    /// that walks the whole document produces exactly the same cascade — the
    /// nodes outside the delta all take the reuse branch and report themselves
    /// clean — so only a count can tell the two apart. S26 established this for
    /// the delta that names *nobody*; this is the general case, and it is where
    /// the cost actually is: on the CC-12 keystroke cycle the walk entered 1740
    /// nodes to re-cascade one of them.
    ///
    /// Three arms, and the last two are the load-bearing ones:
    ///
    /// * the walk must not enter the untouched siblings,
    /// * it must still re-cascade the node the delta names — the cheapest way
    ///   to drive the visit count to zero is to stop cascading, which produces
    ///   a stale document rather than a slow frame,
    /// * every element of a skipped subtree must still be found in the carried
    ///   cache (`confirm_misses`), because that is the claim the skip rests on:
    ///   an inserted node makes its parent content-dirty, which puts the whole
    ///   chain on the spine.
    #[test]
    fn bug341_s27_a_walk_only_enters_the_spine_of_its_delta() {
        let rows = (0..20).map(|i| format!("<p>{i}</p>")).collect::<String>();
        let doc = lumen_html_parser::parse(&format!(
            "<main><section id=a>{rows}</section><section id=b>{rows}</section></main>"
        ));
        let sheet = lumen_css_parser::parse("p { color: red; } section { display: block; }");
        let prev = s27_cold(&doc, &sheet);
        let full_visits = {
            let (stats, _) = s27_cycle(&doc, &sheet, prev.clone(), HashSet::new(), &HashSet::new());
            // Sanity: with an empty content set and no dirty root the delta is
            // a no-op and S26's path takes it — so measure the reference from
            // the cold pass instead.
            assert_eq!(stats.visited, 0, "an empty delta is S26's case, not S27's");
            s27_all_ids(&doc).len()
        };

        let target = s27_find(&doc, "p");
        let mut content = HashSet::new();
        content.insert(target);
        let mut dirty = HashSet::new();
        dirty.insert(target);
        let (stats, map) = s27_cycle(&doc, &sheet, prev, dirty, &content);

        assert!(
            (stats.visited as usize) * 3 < full_visits,
            "the walk entered {} of the document's {full_visits} nodes although the delta names \
             one <p>. Nothing outside that node's ancestor chain can be reached by an empty root \
             set and a one-node content record, so every other node was entered only to restate \
             the input.",
            stats.visited,
        );
        assert!(
            stats.skipped_subtrees > 0,
            "no subtree was skipped at all — the spine was built but never consulted",
        );
        assert_eq!(
            stats.recomputed, 1,
            "the node the delta names must still re-cascade (recomputed={}); zeroing the visit \
             counter by never cascading passes the first assertion and renders a stale document",
            stats.recomputed,
        );
        assert_eq!(
            stats.confirm_misses, 0,
            "{} element(s) inside a skipped subtree had no entry in the carried cache. The skip \
             claims the previous pass cascaded every one of them; a miss means a node was left \
             without a style, which is a rebuilt box at best and a wrong inherited chain at worst.",
            stats.confirm_misses,
        );
        assert_eq!(
            map.styles().len(),
            s27_all_ids(&doc)
                .into_iter()
                .filter(|&id| matches!(doc.get(id).data, NodeData::Element { .. }))
                .count(),
            "the cache must still hold one entry per element after a pass that skipped most of \
             the document",
        );
    }

    /// BUG-341 S27 gate: a skipped subtree still pays the S24 pass ordinal.
    ///
    /// This is what makes the skip an optimisation rather than a debt. The
    /// ordinal's contract is "an entry exists iff the immediately preceding
    /// pass visited that node", and `CascadeStyles::finish_pass` maintains it
    /// by dropping whatever the pass did not stamp. A skip that walked away
    /// without restamping would therefore (a) have its whole subtree evicted at
    /// the end of the pass and (b) re-cascade all of it on the next one —
    /// byte-identical output, one document-sized recompute per interaction.
    ///
    /// Two cycles whose deltas name nodes in *different* branches, so the
    /// second walks into exactly what the first skipped — a second cycle with
    /// the same delta would skip the same subtree again and never ask the
    /// question.
    #[test]
    fn bug341_s27_a_skipped_subtree_still_pays_the_pass_ordinal() {
        let doc = lumen_html_parser::parse(
            "<main><section id=a><p>1</p><p>2</p></section>\
             <section id=b><p>3</p><p>4</p><p>5</p><p>6</p></section></main>",
        );
        let sheet = lumen_css_parser::parse("p { color: red; }");
        let elements = s27_all_ids(&doc)
            .into_iter()
            .filter(|&id| matches!(doc.get(id).data, NodeData::Element { .. }))
            .count();
        let ps: Vec<NodeId> = s27_all_ids(&doc)
            .into_iter()
            .filter(|&id| doc.get(id).element_name().is_some_and(|q| q.local.as_str() == "p"))
            .collect();
        assert_eq!(ps.len(), 6, "fixture must hold six <p>");
        let one = |id: NodeId| HashSet::from([id]);

        // Cycle one names a <p> in #a, so the whole of #b is skipped.
        let prev = s27_cold(&doc, &sheet);
        let (first, map) = s27_cycle(&doc, &sheet, prev, one(ps[0]), &one(ps[0]));
        assert!(first.skipped_subtrees > 0, "the first cycle must skip something to gate anything");
        assert_eq!(
            map.styles().len(),
            elements,
            "the first cycle swept the entries of the subtrees it skipped: `finish_pass` counts \
             one visit per element, so a skip that does not confirm its subtree reads as \
             'these nodes are gone'",
        );

        // Cycle two names a <p> in #b — the branch cycle one walked away from.
        let (second, map) = s27_cycle(&doc, &sheet, map.into_styles(), one(ps[5]), &one(ps[5]));
        assert_eq!(
            second.recomputed, 1,
            "the second cycle re-cascaded {} elements. It walks into the branch the first cycle \
             skipped, and its delta names one node there, so every other element must still be \
             reusable — an entry the previous pass skipped without restamping is a pass too old, \
             and `CascadeStyles::reuse` rejects it. That is the skipped half of the document \
             re-cascading the moment anything happens inside it, with identical output.",
            second.recomputed,
        );
        assert_eq!(map.styles().len(), elements, "and the map must still be exact");
    }

    /// BUG-341 S27 gate: the children of a content-mutated node are never
    /// skipped.
    ///
    /// A mutation that moves a node names only the two parents — the arriving
    /// node itself is not in any set the delta carries. Skipping it would keep
    /// a style cascaded under its *old* inherited chain, and (through
    /// `clean_subtrees`) hand the box stage the subtree it had under the old
    /// parent. So the rule is positional: a parent that reports content
    /// dirtiness has all of its children walked, whatever the spine says about
    /// them.
    ///
    /// Gated by comparison rather than by a flat count, because "how many nodes
    /// does this fixture have" is not the interesting number: the same cycle
    /// with the parent *not* named must enter strictly fewer nodes.
    #[test]
    fn bug341_s27_children_of_a_content_mutated_node_are_never_skipped() {
        let doc = lumen_html_parser::parse(
            "<main><section id=a><p>1</p></section>\
             <section id=b><article>x</article><article>y</article><article>z</article></section></main>",
        );
        let sheet = lumen_css_parser::parse("p { color: red; }");
        let prev = s27_cold(&doc, &sheet);
        let host = s27_all_ids(&doc)
            .into_iter()
            .find(|&id| doc.get(id).get_attr("id") == Some("b"))
            .expect("fixture must contain #b");

        // The spine of this delta, by its own definition: #b and its ancestors.
        let mut spine = 0;
        let mut cur = Some(host);
        while let Some(id) = cur {
            spine += 1;
            cur = doc.get(id).parent;
        }
        let children = doc.get(host).children.len();
        assert_eq!(children, 3, "fixture must give #b three children");

        let mut named = HashSet::new();
        named.insert(host);
        let (stats, _) = s27_cycle(&doc, &sheet, prev, HashSet::new(), &named);

        assert!(
            stats.visited as usize >= spine + children,
            "the walk entered {} node(s) for a delta whose spine is {spine} node(s) long, so it \
             cannot have entered all {children} children of the content-mutated #b. One of them \
             may have arrived from elsewhere in the document this very cycle — nothing in the \
             delta names the arriving node, only the parent that received it, so skipping them \
             keeps a style cascaded under a different inherited chain.",
            stats.visited,
        );
    }

    /// BUG-341 S27 gate: the subtrees that hold counters are still walked, and
    /// keep their counter values.
    ///
    /// `nodes` and `quotes` are rebuilt by the walk rather than carried, and
    /// `quote_depth` is a running document-order counter, so a subtree that is
    /// never entered contributes nothing to either. That is only equivalent
    /// when it would have contributed nothing anyway — the same licence S26
    /// established, applied per subtree. (BUG-935 срез 90: per subtree, not per
    /// document — a counter-free sibling of the `<ol>` may be skipped, the `<ol>`
    /// and its `<li>` may not.)
    ///
    /// Both arms: the second is what a "skip everything" regression would fail.
    #[test]
    fn bug341_s27_a_document_with_counters_is_still_walked_in_full() {
        let doc = lumen_html_parser::parse("<ol><li>a</li><li>b</li><li>c</li></ol>");
        let sheet = lumen_css_parser::parse(
            "ol { counter-reset: n 0; } li { counter-increment: n; } li::before { content: counter(n); }",
        );
        let prev = s27_cold(&doc, &sheet);
        let target = s27_find(&doc, "ol");
        let mut content = HashSet::new();
        content.insert(target);
        let (_stats, map) = s27_cycle(&doc, &sheet, prev, HashSet::new(), &content);

        let lis: Vec<NodeId> = s27_all_ids(&doc)
            .into_iter()
            .filter(|&id| doc.get(id).element_name().is_some_and(|q| q.local.as_str() == "li"))
            .collect();
        assert_eq!(lis.len(), 3, "fixture must hold three <li>");
        let value = |id: NodeId| map.counters(id).and_then(|s| s.get("n")).and_then(|v| v.last()).copied();
        assert_eq!(
            (value(lis[0]), value(lis[1]), value(lis[2])),
            (Some(1), Some(2), Some(3)),
            "the counter chain must survive a cycle that only touched <ol>",
        );
    }

    /// BUG-935 срез 90 gate: one counter scope in a document must not switch the
    /// spine off for the rest of it — and must not cost the scope its values.
    ///
    /// Before this slice any snapshot recorded by the previous pass (`nodes`)
    /// made `restyle_spine` return `None` for the whole pass, so a page with a
    /// single `counter-reset` (ria.ru: `notifications`) walked all of its ~6000
    /// nodes on every forced flush to re-cascade four. The licence is now per
    /// subtree: a subtree the previous pass put no snapshot in (and no snapshot
    /// scope around) cannot produce one now either, provided the stacks are empty
    /// where it starts.
    ///
    /// Three arms: the counter-free sibling is skipped, the counter subtree is
    /// still walked and keeps its values, and the output equals a full cascade
    /// for every node (counter values included).
    #[test]
    fn bug935_s90_a_counter_scope_elsewhere_does_not_disable_the_spine() {
        let vp = Size::new(800.0, 600.0);
        let doc = lumen_html_parser::parse(
            "<div id=a><ol><li>a</li><li>b</li></ol></div><div id=b><p id=t>x</p></div>             <div id=c><p>y</p><p>z</p></div>",
        );
        let sheet = lumen_css_parser::parse(
            "ol { counter-reset: n 0; } li { counter-increment: n; } li::before { content: counter(n); }",
        );
        let prev = s27_cold(&doc, &sheet);
        let target = doc.find_by_id("t").expect("fixture must have #t");
        let mut dirty = HashSet::new();
        dirty.insert(target);
        let content = HashSet::new();
        let (stats, map) = s27_cycle(&doc, &sheet, prev, dirty, &content);

        assert!(
            stats.skipped_subtrees > 0,
            "the previous pass recorded counter snapshots in <ol> only; the counter-free <div id=c>              must still be skipped (skipped_subtrees={}, visited={})",
            stats.skipped_subtrees,
            stats.visited,
        );
        let lis: Vec<NodeId> = s27_all_ids(&doc)
            .into_iter()
            .filter(|&id| doc.get(id).element_name().is_some_and(|q| q.local.as_str() == "li"))
            .collect();
        let value = |id: NodeId| map.counters(id).and_then(|s| s.get("n")).and_then(|v| v.last()).copied();
        assert_eq!((value(lis[0]), value(lis[1])), (Some(1), Some(2)), "the counter scope must keep its values");

        let flat = lumen_dom::build_flat_tree(&doc);
        let full = precompute_counters(&doc, &sheet, vp, &flat, false);
        for id in s27_all_ids(&doc) {
            assert_eq!(map.counters(id), full.counters(id), "counter snapshot differs from the full cascade at {id:?}");
        }
    }

    /// BUG-935 срез 90 gate: a counter that leaks forward (`counter-increment`
    /// with no enclosing reset) puts every later node in scope, so the subtrees
    /// after it must be walked — the per-position stack check, not the previous
    /// pass's scope set, is what protects them when nothing in the delta moved.
    #[test]
    fn bug935_s90_a_leaking_counter_keeps_later_subtrees_walked() {
        let vp = Size::new(800.0, 600.0);
        let doc = lumen_html_parser::parse(
            "<div id=a><p id=t>x</p></div><div id=b class=k><p>y</p></div><div id=c><p>z</p></div>",
        );
        let sheet = lumen_css_parser::parse(".k { counter-increment: m; } p::before { content: counter(m); }");
        let prev = s27_cold(&doc, &sheet);
        let target = doc.find_by_id("t").expect("fixture must have #t");
        let mut dirty = HashSet::new();
        dirty.insert(target);
        let content = HashSet::new();
        let (_stats, map) = s27_cycle(&doc, &sheet, prev, dirty, &content);

        let flat = lumen_dom::build_flat_tree(&doc);
        let full = precompute_counters(&doc, &sheet, vp, &flat, false);
        for id in s27_all_ids(&doc) {
            assert_eq!(map.counters(id), full.counters(id), "counter snapshot differs from the full cascade at {id:?}");
        }
        let c = doc.find_by_id("c").expect("fixture must have #c");
        assert!(map.counters(c).is_some(), "#c sits after the leaking increment and must keep its snapshot");
    }

    // ── Custom counter style tests ────────────────────────────────────────────

    fn s(v: &str) -> String { v.to_string() }
    fn sym(v: &[&str]) -> Vec<String> { v.iter().map(|x| s(x)).collect() }

    #[test]
    fn cyclic_basic() {
        let syms = sym(&["a", "b", "c"]);
        assert_eq!(format_cyclic(1, &syms), Some(s("a")));
        assert_eq!(format_cyclic(2, &syms), Some(s("b")));
        assert_eq!(format_cyclic(3, &syms), Some(s("c")));
        assert_eq!(format_cyclic(4, &syms), Some(s("a")));
        assert_eq!(format_cyclic(0, &syms), Some(s("c")));
        assert_eq!(format_cyclic(-1, &syms), Some(s("b")));
    }

    #[test]
    fn cyclic_empty_symbols() {
        assert_eq!(format_cyclic(1, &[]), None);
    }

    #[test]
    fn numeric_decimal_like() {
        let syms = sym(&["0","1","2","3","4","5","6","7","8","9"]);
        assert_eq!(format_numeric(0, &syms), Some(s("0")));
        assert_eq!(format_numeric(5, &syms), Some(s("5")));
        assert_eq!(format_numeric(10, &syms), Some(s("10")));
        assert_eq!(format_numeric(42, &syms), Some(s("42")));
        assert_eq!(format_numeric(100, &syms), Some(s("100")));
    }

    #[test]
    fn numeric_binary() {
        let syms = sym(&["0", "1"]);
        assert_eq!(format_numeric(0, &syms), Some(s("0")));
        assert_eq!(format_numeric(1, &syms), Some(s("1")));
        assert_eq!(format_numeric(2, &syms), Some(s("10")));
        assert_eq!(format_numeric(5, &syms), Some(s("101")));
    }

    #[test]
    fn alphabetic_basic() {
        let syms = sym(&["a","b","c","d","e","f","g","h","i","j",
                         "k","l","m","n","o","p","q","r","s","t",
                         "u","v","w","x","y","z"]);
        assert_eq!(format_alphabetic(1, &syms), Some(s("a")));
        assert_eq!(format_alphabetic(26, &syms), Some(s("z")));
        assert_eq!(format_alphabetic(27, &syms), Some(s("aa")));
        assert_eq!(format_alphabetic(52, &syms), Some(s("az")));
        assert_eq!(format_alphabetic(53, &syms), Some(s("ba")));
    }

    #[test]
    fn symbolic_basic() {
        let syms = sym(&["*", "†", "‡"]);
        assert_eq!(format_symbolic(1, &syms), Some(s("*")));
        assert_eq!(format_symbolic(3, &syms), Some(s("‡")));
        assert_eq!(format_symbolic(4, &syms), Some(s("**")));
        // val=7: idx=(7-1)%3=0, repeat=(7-1)/3+1=3 → "***"
        assert_eq!(format_symbolic(7, &syms), Some(s("***")));
    }

    #[test]
    fn symbolic_repeat_count() {
        let syms = sym(&["*"]);
        assert_eq!(format_symbolic(1, &syms), Some(s("*")));
        assert_eq!(format_symbolic(2, &syms), Some(s("**")));
        assert_eq!(format_symbolic(3, &syms), Some(s("***")));
    }

    #[test]
    fn additive_roman_numerals() {
        let tuples: Vec<(i32, String)> = vec![
            (1000, s("M")), (900, s("CM")), (500, s("D")), (400, s("CD")),
            (100, s("C")),  (90, s("XC")),  (50, s("L")),  (40, s("XL")),
            (10, s("X")),   (9, s("IX")),   (5, s("V")),   (4, s("IV")),
            (1, s("I")),
        ];
        assert_eq!(format_additive(1, &tuples), Some(s("I")));
        assert_eq!(format_additive(4, &tuples), Some(s("IV")));
        assert_eq!(format_additive(9, &tuples), Some(s("IX")));
        assert_eq!(format_additive(14, &tuples), Some(s("XIV")));
        assert_eq!(format_additive(1994, &tuples), Some(s("MCMXCIV")));
    }

    #[test]
    fn additive_cannot_represent_returns_none() {
        // Only has weight 2 — can't represent odd numbers
        let tuples: Vec<(i32, String)> = vec![(2, s("□"))];
        assert_eq!(format_additive(1, &tuples), None);
        assert_eq!(format_additive(2, &tuples), Some(s("□")));
        assert_eq!(format_additive(4, &tuples), Some(s("□□")));
    }

    #[test]
    fn parse_symbols_list_quoted() {
        let syms = parse_symbols_list("\"A\" \"B\" \"C\"");
        assert_eq!(syms, vec!["A", "B", "C"]);
    }

    #[test]
    fn parse_symbols_list_unquoted() {
        let syms = parse_symbols_list("A B C D");
        assert_eq!(syms, vec!["A", "B", "C", "D"]);
    }

    #[test]
    fn parse_symbols_list_unicode_escape() {
        let syms = parse_symbols_list("\"\\1F44D\" \"\\1F44E\"");
        assert_eq!(syms, vec!["👍", "👎"]);
    }

    #[test]
    fn parse_additive_symbols_basic() {
        let tuples = parse_additive_symbols("1000 \"M\", 100 \"C\", 1 \"I\"");
        assert_eq!(tuples[0], (1000, s("M")));
        assert_eq!(tuples[1], (100, s("C")));
        assert_eq!(tuples[2], (1, s("I")));
    }

    #[test]
    fn parse_counter_system_variants() {
        assert_eq!(parse_counter_system("cyclic"), CounterSystem::Cyclic);
        assert_eq!(parse_counter_system("numeric"), CounterSystem::Numeric);
        assert_eq!(parse_counter_system("alphabetic"), CounterSystem::Alphabetic);
        assert_eq!(parse_counter_system("symbolic"), CounterSystem::Symbolic);
        assert_eq!(parse_counter_system("additive"), CounterSystem::Additive);
        assert_eq!(parse_counter_system("fixed"), CounterSystem::Fixed(1));
        assert_eq!(parse_counter_system("fixed 3"), CounterSystem::Fixed(3));
        assert_eq!(parse_counter_system("extends my-style"),
                   CounterSystem::Extends(s("my-style")));
    }

    #[test]
    fn format_with_registry_cyclic_thumbs() {
        let mut registry = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Cyclic,
            symbols: sym(&["👍", "👎"]),
            suffix: " ".to_string(),
            ..CounterStyleDef::default()
        };
        registry.insert(s("thumbs"), def);
        // `counter()` shows the bare representation, the marker adds the suffix.
        assert_eq!(format_counter_with_registry(1, "thumbs", &registry), "👍");
        assert_eq!(format_marker_with_registry(1, "thumbs", &registry), "👍 ");
        assert_eq!(format_marker_with_registry(2, "thumbs", &registry), "👎 ");
        assert_eq!(format_marker_with_registry(3, "thumbs", &registry), "👍 ");
    }

    #[test]
    fn format_with_registry_fallback_to_decimal() {
        let registry = CounterStyleRegistry::new();
        // Unknown style name falls back to built-in
        assert_eq!(format_counter_with_registry(5, "decimal", &registry), "5");
        assert_eq!(format_counter_with_registry(3, "lower-roman", &registry), "iii");
    }

    #[test]
    fn format_with_registry_negative_value() {
        let mut registry = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Numeric,
            symbols: sym(&["0","1","2","3","4","5","6","7","8","9"]),
            negative: (s("-"), s("")),
            suffix: String::new(),
            ..CounterStyleDef::default()
        };
        registry.insert(s("my-num"), def);
        assert_eq!(format_counter_with_registry(-5, "my-num", &registry), "-5");
    }

    #[test]
    fn format_with_registry_pad() {
        let mut registry = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Numeric,
            symbols: sym(&["0","1","2","3","4","5","6","7","8","9"]),
            pad: Some((3, s("0"))),
            suffix: String::new(),
            ..CounterStyleDef::default()
        };
        registry.insert(s("zero-padded"), def);
        assert_eq!(format_counter_with_registry(1, "zero-padded", &registry), "001");
        assert_eq!(format_counter_with_registry(12, "zero-padded", &registry), "012");
        assert_eq!(format_counter_with_registry(123, "zero-padded", &registry), "123");
        assert_eq!(format_counter_with_registry(1234, "zero-padded", &registry), "1234");
    }

    #[test]
    fn format_with_registry_fixed_range() {
        let mut registry = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Fixed(1),
            symbols: sym(&["①","②","③"]),
            suffix: String::new(),
            ..CounterStyleDef::default()
        };
        registry.insert(s("circled"), def);
        assert_eq!(format_counter_with_registry(1, "circled", &registry), "①");
        assert_eq!(format_counter_with_registry(3, "circled", &registry), "③");
        // Out of range → fallback to decimal
        assert_eq!(format_counter_with_registry(4, "circled", &registry), "4");
    }

    #[test]
    fn parse_counter_range_auto() {
        assert_eq!(parse_counter_range("auto"), CounterRange::Auto);
    }

    #[test]
    fn parse_counter_range_explicit() {
        let r = parse_counter_range("1 10, 20 infinite");
        match r {
            CounterRange::Explicit(bounds) => {
                assert_eq!(bounds.len(), 2);
                assert_eq!(bounds[0].min, Some(1));
                assert_eq!(bounds[0].max, Some(10));
                assert_eq!(bounds[1].min, Some(20));
                assert_eq!(bounds[1].max, None);
            }
            _ => panic!("expected Explicit"),
        }
    }

    // ── build_list_marker_text tests ─────────────────────────────────────────

    #[test]
    fn build_marker_decimal() {
        let reg = CounterStyleRegistry::new();
        assert_eq!(build_list_marker_text(ListStyleType::Decimal, 1, &reg), "1. ");
        assert_eq!(build_list_marker_text(ListStyleType::Decimal, 9, &reg), "9. ");
        assert_eq!(build_list_marker_text(ListStyleType::Decimal, 42, &reg), "42. ");
    }

    #[test]
    fn build_marker_lower_roman() {
        let reg = CounterStyleRegistry::new();
        assert_eq!(build_list_marker_text(ListStyleType::LowerRoman, 1, &reg), "i. ");
        assert_eq!(build_list_marker_text(ListStyleType::LowerRoman, 4, &reg), "iv. ");
        assert_eq!(build_list_marker_text(ListStyleType::LowerRoman, 9, &reg), "ix. ");
    }

    #[test]
    fn build_marker_upper_alpha() {
        let reg = CounterStyleRegistry::new();
        assert_eq!(build_list_marker_text(ListStyleType::UpperAlpha, 1, &reg), "A. ");
        assert_eq!(build_list_marker_text(ListStyleType::UpperAlpha, 26, &reg), "Z. ");
        assert_eq!(build_list_marker_text(ListStyleType::UpperAlpha, 27, &reg), "AA. ");
    }

    #[test]
    fn build_marker_none_empty() {
        let reg = CounterStyleRegistry::new();
        assert_eq!(build_list_marker_text(ListStyleType::None, 1, &reg), "");
    }

    #[test]
    fn build_marker_bullets_empty() {
        let reg = CounterStyleRegistry::new();
        assert_eq!(build_list_marker_text(ListStyleType::Disc, 1, &reg), "");
        assert_eq!(build_list_marker_text(ListStyleType::Circle, 2, &reg), "");
        assert_eq!(build_list_marker_text(ListStyleType::Square, 3, &reg), "");
    }

    #[test]
    fn build_marker_custom_registered() {
        let mut reg = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Cyclic,
            symbols: sym(&["★", "☆"]),
            suffix: " ".to_string(),
            ..CounterStyleDef::default()
        };
        reg.insert(s("stars"), def);
        assert_eq!(
            build_list_marker_text(ListStyleType::Custom("stars".into()), 1, &reg),
            "★ "
        );
        assert_eq!(
            build_list_marker_text(ListStyleType::Custom("stars".into()), 2, &reg),
            "☆ "
        );
    }

    #[test]
    fn build_marker_custom_unknown_falls_back_to_decimal() {
        let reg = CounterStyleRegistry::new();
        // Unknown custom name falls back to decimal representation.
        assert_eq!(
            build_list_marker_text(ListStyleType::Custom("unknown-style".into()), 5, &reg),
            "5"
        );
    }

    #[test]
    fn list_style_type_parse_custom() {
        assert_eq!(
            ListStyleType::parse("my-counter"),
            Some(ListStyleType::Custom("my-counter".into()))
        );
        assert_eq!(ListStyleType::parse("decimal"), Some(ListStyleType::Decimal));
        assert_eq!(ListStyleType::parse("none"), Some(ListStyleType::None));
    }

    // ── resolve_counter_value tests ──────────────────────────────────────────

    #[test]
    fn resolve_counter_value_cyclic() {
        let mut reg = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Cyclic,
            symbols: sym(&["★", "☆"]),
            suffix: s(" "),
            ..CounterStyleDef::default()
        };
        reg.insert(s("stars"), def.clone());
        assert_eq!(resolve_counter_value(&def, 1, &reg), "★ ");
        assert_eq!(resolve_counter_value(&def, 2, &reg), "☆ ");
        assert_eq!(resolve_counter_value(&def, 3, &reg), "★ ");
    }

    #[test]
    fn resolve_counter_value_numeric() {
        let reg = CounterStyleRegistry::new();
        let def = CounterStyleDef {
            system: CounterSystem::Numeric,
            symbols: sym(&["0","1","2","3","4","5","6","7","8","9"]),
            suffix: s("."),
            ..CounterStyleDef::default()
        };
        assert_eq!(resolve_counter_value(&def, 1, &reg), "1.");
        assert_eq!(resolve_counter_value(&def, 10, &reg), "10.");
        assert_eq!(resolve_counter_value(&def, 42, &reg), "42.");
    }

    #[test]
    fn resolve_counter_value_extends() {
        // "child" extends "parent" (cyclic with ✓/✗ symbols)
        let mut reg = CounterStyleRegistry::new();
        let parent = CounterStyleDef {
            system: CounterSystem::Cyclic,
            symbols: sym(&["✓", "✗"]),
            suffix: s(" "),
            ..CounterStyleDef::default()
        };
        reg.insert(s("checks"), parent);
        let child = CounterStyleDef {
            system: CounterSystem::Extends(s("checks")),
            ..CounterStyleDef::default()
        };
        assert_eq!(resolve_counter_value(&child, 1, &reg), "✓ ");
        assert_eq!(resolve_counter_value(&child, 2, &reg), "✗ ");
        assert_eq!(resolve_counter_value(&child, 3, &reg), "✓ ");
    }

    // ── ::before / ::after counter properties (BUG-1368, CSS Lists L3 §4.5) ──

    /// The innermost value of counter `name` as the `slot` pseudo-element of `#id` reads it.
    fn pseudo_counter(html: &str, css: &str, id: &str, slot: QuoteSlot, name: &str) -> Option<i32> {
        let doc = lumen_html_parser::parse(html);
        let sheet = lumen_css_parser::parse(css);
        let flat = lumen_dom::build_flat_tree(&doc);
        let map = precompute_counters(&doc, &sheet, Size::new(800.0, 600.0), &flat, false);
        fn find(doc: &Document, n: NodeId, id: &str) -> Option<NodeId> {
            if doc.get(n).get_attr("id") == Some(id) {
                return Some(n);
            }
            doc.get(n).children.iter().find_map(|&c| find(doc, c, id))
        }
        let node = find(&doc, doc.root(), id).expect("element with the id");
        map.counters_for(node, slot).and_then(|s| s.get(name)).and_then(|v| v.last()).copied()
    }

    #[test]
    fn pseudo_before_increment_applies() {
        let css = "#b::before{counter-increment:zb 3;content:counter(zb)}";
        assert_eq!(pseudo_counter(r#"<div id="b"></div>"#, css, "b", QuoteSlot::Before, "zb"), Some(3));
    }

    #[test]
    fn pseudo_before_reset_and_increment() {
        let css = "#d::before{counter-reset:zd 7;counter-increment:zd;content:counter(zd)}";
        assert_eq!(pseudo_counter(r#"<div id="d"></div>"#, css, "d", QuoteSlot::Before, "zd"), Some(8));
    }

    #[test]
    fn pseudo_after_sees_element_and_own_increment() {
        let css = "#g{counter-increment:zg}#g::after{counter-increment:zg 5;content:counter(zg)}";
        assert_eq!(pseudo_counter(r#"<div id="g"></div>"#, css, "g", QuoteSlot::After, "zg"), Some(6));
    }

    #[test]
    fn pseudo_after_reads_state_after_children() {
        let css = "p{counter-increment:c}#a::after{content:counter(c)}";
        let html = r#"<div id="a"><p></p><p></p></div>"#;
        assert_eq!(pseudo_counter(html, css, "a", QuoteSlot::After, "c"), Some(2));
    }

    #[test]
    fn pseudo_before_does_not_see_children() {
        let css = "p{counter-increment:c}#a::before{counter-increment:c 0;content:counter(c)}";
        let html = r#"<div id="a"><p></p></div>"#;
        assert_eq!(pseudo_counter(html, css, "a", QuoteSlot::Before, "c"), Some(0));
    }

    #[test]
    fn pseudo_before_reset_is_visible_to_children_not_siblings() {
        // The ::before scope reaches the element's children…
        let css = "#a::before{counter-reset:k 9;content:\"\"}p{counter-increment:k}#a::after{content:counter(k)}";
        let html = r#"<div id="a"><p></p></div>"#;
        assert_eq!(pseudo_counter(html, css, "a", QuoteSlot::After, "k"), Some(10));
        // …and is gone once the element ends.
        let css = "#a::before{counter-reset:k 9;content:\"\"}#z::before{content:counter(k)}";
        let html = r#"<div id="a"></div><div id="z"></div>"#;
        assert_eq!(pseudo_counter(html, css, "z", QuoteSlot::Before, "k"), None);
    }

    // BUG-1395 — `contain: style` scopes counters and quotes to the subtree.

    #[test]
    fn contain_style_increments_do_not_leave_subtree() {
        let css = "#o{counter-reset:n}#o i{counter-increment:n}#t::after{content:counter(n)}";
        let html = r#"<div id="o"><div style="contain:style"><i></i><i></i></div><b id="t"></b></div>"#;
        assert_eq!(pseudo_counter(html, css, "t", QuoteSlot::After, "n"), Some(0));
        let html = r#"<div id="o"><div><i></i><i></i></div><b id="t"></b></div>"#;
        assert_eq!(pseudo_counter(html, css, "t", QuoteSlot::After, "n"), Some(2));
    }

    #[test]
    fn contain_style_boundary_own_reset_is_kept_and_children_start_fresh() {
        // WPT contain-style-counters-003/004: the spans cannot touch the body's counter.
        let css = "body{counter-reset:c 13;contain:style}span{counter-increment:c 5}#d::after{content:counter(c)}";
        let html = r#"<p><span></span><span></span></p><div id="d"></div>"#;
        assert_eq!(pseudo_counter(html, css, "d", QuoteSlot::After, "c"), Some(13));
        // Siblings after the first span share the instance it made.
        let css = "body{counter-reset:c 17;contain:style}span{counter-increment:c 4}#d::after{content:counter(c)}";
        let html = r#"<span></span><span></span><span></span><div id="d"></div>"#;
        assert_eq!(pseudo_counter(html, css, "d", QuoteSlot::After, "c"), Some(12));
    }

    #[test]
    fn contain_style_restores_quote_depth() {
        let css = "div::before,span::before{content:open-quote}div::after{content:close-quote}span{contain:style}";
        let html = r#"<div id="d"><span id="s"></span></div>"#;
        let doc = lumen_html_parser::parse(html);
        let sheet = lumen_css_parser::parse(css);
        let flat = lumen_dom::build_flat_tree(&doc);
        let map = precompute_counters(&doc, &sheet, Size::new(800.0, 600.0), &flat, false);
        fn find(doc: &Document, n: NodeId, id: &str) -> Option<NodeId> {
            if doc.get(n).get_attr("id") == Some(id) {
                return Some(n);
            }
            doc.get(n).children.iter().find_map(|&c| find(doc, c, id))
        }
        let d = find(&doc, doc.root(), "d").expect("div");
        let s = find(&doc, doc.root(), "s").expect("span");
        assert_eq!(map.quote_depths(d, QuoteSlot::Before), &[0]);
        assert_eq!(map.quote_depths(s, QuoteSlot::Before), &[1]);
        // The close-quote ends level 0 ("Z" in WPT quote-scoping-001); without the restore the
        // span's open-quote would leave depth 2 and it would end level 1.
        assert_eq!(map.quote_depths(d, QuoteSlot::After), &[0]);
    }
}
