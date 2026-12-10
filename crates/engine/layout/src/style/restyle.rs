//! BUG-341 — фан-аут рестайла: какие узлы придётся пересчитать после смены
//! интерактивного состояния `:hover`/`:focus`/`:active` (срезы S7/S14) и после
//! мутации DOM — атрибут, класс, структура (срез S17). Индексы
//! [`StateRestyleIndex`]/[`NodeRestyleIndex`] строятся один раз на проход и
//! переиспользуются всеми осями.
//!
//! Перенесено батчем SPLIT-ST10 из `crates/engine/layout/src/style.rs`
//! (анкер `fn ancestor_chain_inclusive`) без правок тел: изменена только
//! видимость `stylesheet_needs_state_fanout`, у которой вызыватели только в
//! тестах.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lumen_css_parser::{
    AttrSelector, Combinator, ComplexSelector, CompoundSelector, PseudoClass, PseudoElementKind, SimpleSelector, Stylesheet,
};
use lumen_dom::{Document, NodeData, NodeId};

use crate::style::has_cache;
use crate::style::matches_simple;
use crate::style::matching::attr_value_matches;

mod node_change;
pub use node_change::{
    restyle_root_set_for_node_change, restyle_roots_for_node_changes, restyle_roots_for_node_changes_with_basis,
    NodeChange, OwnedNodeChange, RestyleRoots,
};

/// `node`'s ancestor chain, root-first, `node` itself last. Empty if `node` is
/// `None`.
fn ancestor_chain_inclusive(doc: &Document, node: Option<NodeId>) -> Vec<NodeId> {
    let Some(node) = node else { return Vec::new() };
    let mut chain = Vec::new();
    let mut cur = Some(node);
    while let Some(n) = cur {
        chain.push(n);
        cur = doc.get(n).parent;
    }
    chain.reverse();
    chain
}

/// BUG-341 S7 — true if a compound selector's matching result can depend on
/// the dynamic interactive-state pseudo-classes (`:hover`/`:focus`/`:active`/
/// `:focus-within`/`:focus-visible`), directly or through a nested selector
/// list (`:not()`/`:is()`/`:where()`/`:host()`/the `of <selector-list>` clause
/// of `:nth-child()`/`:nth-last-child()`). Conservative in the nested-list
/// direction: any dynamic-state pseudo appearing anywhere in the inner list
/// counts, regardless of the inner list's own combinators — the question this
/// answers is only "can this compound's boolean flip", not "for which nodes".
fn compound_depends_on_dynamic_state(compound: &CompoundSelector) -> bool {
    compound.parts.iter().any(simple_selector_depends_on_dynamic_state)
}

fn simple_selector_depends_on_dynamic_state(part: &SimpleSelector) -> bool {
    match part {
        SimpleSelector::PseudoClass(pc) => pseudo_class_depends_on_dynamic_state(pc),
        _ => false,
    }
}

fn pseudo_class_depends_on_dynamic_state(pc: &PseudoClass) -> bool {
    match pc {
        PseudoClass::Hover
        | PseudoClass::Focus
        | PseudoClass::Active
        | PseudoClass::FocusWithin
        | PseudoClass::FocusVisible => true,
        PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
            list.iter().any(complex_selector_depends_on_dynamic_state)
        }
        PseudoClass::Host(Some(list)) => list.iter().any(complex_selector_depends_on_dynamic_state),
        PseudoClass::NthChild(_, Some(list)) | PseudoClass::NthLastChild(_, Some(list)) => {
            list.iter().any(complex_selector_depends_on_dynamic_state)
        }
        _ => false,
    }
}

fn complex_selector_depends_on_dynamic_state(c: &ComplexSelector) -> bool {
    compound_depends_on_dynamic_state(&c.head)
        || c.tail.iter().any(|(_, comp)| compound_depends_on_dynamic_state(comp))
}

/// BUG-341 S7 — true if `complex` contains a `:has()` anywhere whose relative
/// selector list depends on dynamic interactive state (`:has(:hover)` and
/// friends). `:has()` searches *outward* from its subject (descendants and/or
/// following siblings, depending on the relative selector's own leading
/// combinator) — a direction this v1 narrowing pass doesn't attempt to model.
/// Selectors matching this predicate always force the conservative
/// widen-to-parent fanout in [`selector_needs_state_fanout`], same as before
/// S7 (no behaviour change for stylesheets using this pattern).
fn complex_selector_has_dynamic_has(c: &ComplexSelector) -> bool {
    fn compound_has_dynamic_has(compound: &CompoundSelector) -> bool {
        compound.parts.iter().any(|p| match p {
            SimpleSelector::PseudoClass(PseudoClass::Has(list)) => {
                list.iter().any(|rs| complex_selector_depends_on_dynamic_state(&rs.selector))
            }
            SimpleSelector::PseudoClass(
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list),
            ) => list.iter().any(complex_selector_has_dynamic_has),
            _ => false,
        })
    }
    compound_has_dynamic_has(&c.head) || c.tail.iter().any(|(_, comp)| compound_has_dynamic_has(comp))
}

/// BUG-341 S7 — true if `complex` needs the v1 widen-to-parent behaviour: a
/// compound depending on dynamic interactive state is followed (anywhere on
/// the path to the subject) by a sibling combinator (`+`/`~`), so a state flip
/// on that compound's matched node could restyle a sibling or a descendant of
/// a sibling — outside the flipped node's own subtree. A dynamic-state
/// compound followed only by descendant/child combinators (or in subject
/// position, with nothing after it) stays within the flipped node's own
/// subtree and needs no widening. `:has()` selectors depending on dynamic
/// state always widen (see [`complex_selector_has_dynamic_has`]).
fn selector_needs_state_fanout(complex: &ComplexSelector) -> bool {
    if complex_selector_has_dynamic_has(complex) {
        return true;
    }
    let mut compounds: Vec<&CompoundSelector> = Vec::with_capacity(1 + complex.tail.len());
    let mut combinators: Vec<Combinator> = Vec::with_capacity(complex.tail.len());
    compounds.push(&complex.head);
    for (comb, comp) in &complex.tail {
        combinators.push(*comb);
        compounds.push(comp);
    }
    for (i, compound) in compounds.iter().enumerate() {
        if !compound_depends_on_dynamic_state(compound) {
            continue;
        }
        if combinators[i..].iter().any(|c| matches!(c, Combinator::NextSibling | Combinator::LaterSibling)) {
            return true;
        }
    }
    false
}

fn rules_need_state_fanout(rules: &[lumen_css_parser::Rule]) -> bool {
    rules.iter().any(|r| r.selectors.iter().any(selector_needs_state_fanout))
}

/// BUG-341 S14 — collect every compound of `complex` whose matching result can
/// flip with the interactive state of the *node bound to that compound*.
///
/// All the nested-list forms [`pseudo_class_depends_on_dynamic_state`] looks
/// through (`:not()`/`:is()`/`:where()`/`:host()`/`:nth-child(… of …)`) evaluate
/// their inner selector against the same subject node as the compound that
/// carries them, so "this compound depends on dynamic state" and "the node this
/// compound is matched against is the node whose state flips" are the same
/// statement. `:has()` is the one exception (it binds state to a *different*
/// node) and is excluded from the narrowing entirely — see
/// [`StateRestyleIndex::conservative`].
fn collect_state_compounds<'a>(complex: &'a ComplexSelector, out: &mut Vec<&'a CompoundSelector>) {
    if compound_depends_on_dynamic_state(&complex.head) {
        out.push(&complex.head);
    }
    for (_, compound) in &complex.tail {
        if compound_depends_on_dynamic_state(compound) {
            out.push(compound);
        }
    }
}

fn collect_rules_state_compounds<'a>(
    rules: &'a [lumen_css_parser::Rule],
    out: &mut Vec<&'a CompoundSelector>,
) {
    for rule in rules {
        for selector in &rule.selectors {
            collect_state_compounds(selector, out);
        }
    }
}

/// BUG-341 S14 — could `compound` match `node` *after* an interactive-state
/// flip on `node`, ignoring what that state currently is?
///
/// Every part must match structurally, except the two kinds whose value this
/// question deliberately leaves open: the dynamic-state pseudo-classes
/// themselves (their boolean is exactly what is being flipped) and pseudo-
/// elements (stripped by the real matcher — [`matches_complex_for_pseudo`] —
/// before the compound is matched against an element, so treating them as
/// matching keeps `.tab:hover::before` attributable to `.tab`).
///
/// Over-approximates in one direction only: a compound whose dynamic state
/// hides inside a nested list (`:is(.tab:hover, .x)`) has *all* its state-
/// carrying parts treated as "possible", so it matches any element. That costs
/// narrowing, never correctness.
fn compound_could_match_after_state_flip(
    compound: &CompoundSelector,
    doc: &Document,
    node: NodeId,
) -> bool {
    let NodeData::Element { name, attrs } = &doc.get(node).data else {
        return false;
    };
    compound.parts.iter().all(|part| match part {
        SimpleSelector::PseudoElement(_) => true,
        SimpleSelector::PseudoClass(pc) if pseudo_class_depends_on_dynamic_state(pc) => true,
        other => matches_simple(other, doc, node, &name.local, attrs),
    })
}

/// BUG-341 S7/S14 — everything [`restyle_root_set_for_state_change`] needs to
/// know about the stylesheet in play, computed once per layout pass and reused
/// across the three interactive-state axes (hover/focus/active) since the
/// stylesheet's shape does not change between them.
pub struct StateRestyleIndex<'a> {
    /// S7 — widen each flipped node's invalidation to its parent's subtree
    /// (some selector reaches a sibling from a dynamic-state compound).
    needs_fanout: bool,
    /// S14 — the per-node narrowing below is unsound for this document/sheet
    /// pair, so every flipped node stays in the root set (pre-S14 behaviour).
    /// Set by `:has()` depending on dynamic state (state on one node restyles
    /// an arbitrarily distant ancestor) or by the presence of any shadow root
    /// (shadow-tree sheets are not scanned here — same carve-out S7 made).
    conservative: bool,
    /// S14 — every compound in `sheet` whose match can flip with the state of
    /// the node it is matched against ([`collect_state_compounds`]).
    state_compounds: Vec<CompoundRef<'a>>,
}

impl StateRestyleIndex<'_> {
    /// S7 — whether a flipped node's invalidation widens to its parent.
    pub fn needs_fanout(&self) -> bool {
        self.needs_fanout
    }

    /// S14 — whether per-node narrowing is disabled for this document/sheet.
    pub fn is_conservative(&self) -> bool {
        self.conservative
    }

    /// S14 — number of state-dependent compounds the narrowing tests each
    /// flipped node against. Exposed for the count-based regression gates.
    pub fn state_compound_count(&self) -> usize {
        self.state_compounds.len()
    }

    /// S14 — can an interactive-state flip on `node` change *any* computed
    /// style in the document?
    ///
    /// It can only do so through a compound that (a) depends on dynamic state
    /// and (b) is matched against `node` itself; everything such a compound can
    /// reach — its own subject, and descendants via `N:hover X` — is inside
    /// `node`'s own subtree (sibling reach is what `needs_fanout` widens for,
    /// and `:has()` reach is what `conservative` disables narrowing for). So if
    /// no state-dependent compound can even structurally match `node`, the flip
    /// is unobservable and `node` contributes nothing to the restyle root set.
    pub fn state_flip_can_matter(&self, doc: &Document, node: NodeId) -> bool {
        if self.conservative {
            return true;
        }
        self.state_compounds
            .iter()
            .any(|c| compound_could_match_after_state_flip(c, doc, node))
    }
}

/// BUG-341 S7 — true if any selector anywhere in `sheet` (top-level rules plus
/// every `@layer`/`@media`/`@supports`/`@scope`/`@starting-style`/`@container`
/// block) needs [`selector_needs_state_fanout`]'s widen-to-parent behaviour.
/// Scans unconditionally on `@media`/`@supports`/`@container` activation (a
/// selector inside a currently-inactive block still counts) — safe (never
/// narrows incorrectly) and avoids threading viewport/dark-mode state into
/// this check.
/// Test-only: the sheet half of [`restyle_state_index`]'s `needs_fanout`
/// computation, kept as a named predicate because the S7 unit tests below
/// assert on it selector-shape by selector-shape. Production code takes the
/// single fused scan in `restyle_state_index` instead.
#[cfg(test)]
pub(in crate::style) fn stylesheet_needs_state_fanout(sheet: &Stylesheet) -> bool {
    stylesheet_rule_groups(sheet).any(rules_need_state_fanout)
}

/// Every rule list in `sheet`, top-level plus every conditional/grouping
/// at-rule block. Iterated unconditionally — see
/// [`stylesheet_needs_state_fanout`] for why an inactive `@media` block still
/// counts.
fn stylesheet_rule_groups(sheet: &Stylesheet) -> impl Iterator<Item = &[lumen_css_parser::Rule]> {
    std::iter::once(sheet.rules.as_slice())
        .chain(sheet.media_rules.iter().map(|m| m.rules.as_slice()))
        .chain(sheet.layers.iter().map(|l| l.rules.as_slice()))
        .chain(sheet.supports_rules.iter().map(|s| s.rules.as_slice()))
        .chain(sheet.scope_rules.iter().map(|s| s.rules.as_slice()))
        .chain(sheet.starting_style_rules.iter().map(|s| s.rules.as_slice()))
        .chain(sheet.container_rules.iter().map(|c| c.rules.as_slice()))
}

fn rules_have_dynamic_has(rules: &[lumen_css_parser::Rule]) -> bool {
    rules.iter().any(|r| r.selectors.iter().any(complex_selector_has_dynamic_has))
}

/// True if `doc` has any shadow root a page attached. Shadow-tree stylesheets
/// ([`SHADOW_SHEETS`]) are not scanned by [`stylesheet_needs_state_fanout`] —
/// modelling their per-host scoping would need the narrowing check to run
/// per-node instead of once per pass, deferred until a fixture demonstrates
/// the benefit is worth that complexity. A document with any such root
/// therefore always takes the conservative widen-to-parent path, matching
/// this engine's pre-S7 behaviour exactly (no regression, just no narrowing
/// win for shadow-DOM-heavy pages yet).
///
/// The UA shadow trees of `<select>`/`<details>`/`<video>`/`<audio>`
/// (GAP-UASHADOWSLOT) do not count: they carry no style sheet, and counting
/// them would switch the narrowing off on nearly every page, Lumen's own
/// chrome included.
fn document_has_shadow_roots(doc: &Document) -> bool {
    doc.has_author_shadow_roots()
}

/// BUG-341 S7/S14 — builds the [`StateRestyleIndex`] for one layout pass.
///
/// Computed once per interactive-state transition and reused across the
/// hover/focus/active axes — each calls [`restyle_root_set_for_state_change`]
/// separately, but the stylesheet/shadow-DOM shape doesn't change between them.
/// Costs one scan of the sheet's selectors (the same scan S7 already did for
/// `needs_fanout` alone), then one structural match per flipped node per
/// state-dependent compound.
pub fn restyle_state_index<'a>(doc: &Document, sheet: &'a Stylesheet) -> StateRestyleIndex<'a> {
    build_state_index(doc, sheet, CompoundRef::Borrowed)
}

/// PERF-16 срез 4 — [`restyle_state_index`] that owns its compounds instead of borrowing them
/// from `sheet`, so a caller can keep it from one pass to the next for as long as the sheet's
/// revision stays the same (`doc` matters only through whether it has an author shadow root).
pub fn restyle_state_index_owned(doc: &Document, sheet: &Stylesheet) -> StateRestyleIndex<'static> {
    build_state_index(doc, sheet, CompoundRef::owned)
}

fn build_state_index<'a, 's>(
    doc: &Document,
    sheet: &'s Stylesheet,
    wrap: impl Fn(&'s CompoundSelector) -> CompoundRef<'a>,
) -> StateRestyleIndex<'a> {
    let shadow = document_has_shadow_roots(doc);
    let mut needs_fanout = false;
    let mut conservative = shadow;
    let mut state_compounds = Vec::new();
    for rules in stylesheet_rule_groups(sheet) {
        needs_fanout |= rules_need_state_fanout(rules);
        conservative |= rules_have_dynamic_has(rules);
        collect_rules_state_compounds(rules, &mut state_compounds);
    }
    StateRestyleIndex {
        needs_fanout: needs_fanout || shadow,
        conservative,
        state_compounds: state_compounds.into_iter().map(wrap).collect(),
    }
}

/// BUG-341 S3/S7 — restyle root-set (brief §4) for an interactive-state
/// transition (`:hover` / `:focus` / `:active`, each read via
/// [`set_interactive_state`]).
///
/// `:hover`/`:active` match the affected element *and all its ancestors*
/// (CSS Selectors L4 §4.3/§4.5); `:focus-within` matches an ancestor of the
/// focused element the same way. Moving the state from `prev` to `new`
/// therefore flips the pseudo-class boolean on every node strictly below
/// their lowest common ancestor (the LCA's own boolean is unaffected — it was
/// already true, and stays true, for either "some descendant is `prev`" or
/// "some descendant is `new`").
///
/// `index` — from [`restyle_state_index`] — controls two independent
/// narrowings applied to every flipped node `N`:
///
/// * [`StateRestyleIndex::needs_fanout`] (S7) selects how wide `N`'s
///   invalidation is: `true` invalidates `N`'s *parent's* whole subtree (S3's
///   conservative over-approximation, covering `N:hover + X`, `N:hover ~ X`);
///   `false` invalidates only `N` itself — sound exactly when no selector
///   anywhere needs the wider fanout, since a descendant combinator after a
///   dynamic-state compound (`N:hover X`) already resolves within `N`'s own
///   subtree without any widening.
/// * [`StateRestyleIndex::state_flip_can_matter`] (S14) drops `N` from the set
///   entirely when no state-dependent compound in the sheet can even match it.
///   This is what keeps a "nothing was hovered → deep element is hovered"
///   transition from invalidating the whole document: `:hover` does flip on
///   every ancestor up to the root, but on a sheet whose only hover rules are
///   `button:hover` / `.tab-row:hover` none of those ancestors can observe it.
///
/// Returns an empty set for a no-op transition (`prev == new`), and — since
/// S14 — also for a transition no selector in the sheet can react to.
pub fn restyle_root_set_for_state_change(
    doc: &Document,
    prev: Option<NodeId>,
    new: Option<NodeId>,
    index: &StateRestyleIndex<'_>,
) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    if prev == new {
        return set;
    }
    let prev_chain = ancestor_chain_inclusive(doc, prev);
    let new_chain = ancestor_chain_inclusive(doc, new);
    let common = prev_chain
        .iter()
        .zip(new_chain.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let root_for = |n: NodeId| if index.needs_fanout { doc.get(n).parent.unwrap_or(n) } else { n };
    for &n in prev_chain[common..].iter().chain(new_chain[common..].iter()) {
        if index.state_flip_can_matter(doc, n) {
            set.insert(root_for(n));
        }
    }
    set
}

/// CSS UI L4 §3.3 — root set for a keyboard-modality flip (`:focus-visible`'s
/// only input beyond "is focused") where the focused node did *not* move, so
/// [`restyle_root_set_for_state_change`] would early-return on `prev == new`.
///
/// `:focus-visible` matches the focused element alone, but its compounds reach
/// descendants (`:focus-visible X` — covered by the focused node's own subtree
/// restyle) and, through a dynamic `:has()`, ancestors — the same reach the
/// interactive-state index already models. Walking the focused node's whole
/// ancestor chain and applying [`StateRestyleIndex::state_flip_can_matter`]
/// narrows it exactly like a focus transition does. Empty when nothing is
/// focused: `:focus-visible` cannot match then.
pub fn restyle_root_set_for_modality_change(
    doc: &Document,
    focus: Option<NodeId>,
    index: &StateRestyleIndex<'_>,
) -> HashSet<NodeId> {
    let mut set = HashSet::new();
    let root_for = |n: NodeId| if index.needs_fanout { doc.get(n).parent.unwrap_or(n) } else { n };
    for &n in ancestor_chain_inclusive(doc, focus).iter() {
        if index.state_flip_can_matter(doc, n) {
            set.insert(root_for(n));
        }
    }
    set
}

/// BUG-341 S17 — true if `complex` contains a `:has()` anywhere, regardless of
/// what it looks for.
///
/// `:has()` binds one node's match result to *other* nodes' state, in the one
/// direction [`restyle_root_set_for_node_change`]'s subtree-shaped root-set
/// cannot express (BUG-348/BUG-349) — the affected ancestor can sit
/// arbitrarily far above the mutated node, not just at its immediate parent.
/// [`restyle_node_index`] uses this to set
/// [`NodeRestyleIndex::has_has_dependency`], which makes
/// [`restyle_root_set_for_node_change`] widen to the whole document instead of
/// the parent while any selector in the sheet uses `:has()` (BUG-349's fix).
fn complex_selector_has_any_has(c: &ComplexSelector) -> bool {
    fn compound_has_any_has(compound: &CompoundSelector) -> bool {
        compound.parts.iter().any(|p| match p {
            SimpleSelector::PseudoClass(PseudoClass::Has(_)) => true,
            SimpleSelector::PseudoClass(
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list),
            ) => list.iter().any(complex_selector_has_any_has),
            SimpleSelector::PseudoClass(
                PseudoClass::NthChild(_, Some(list)) | PseudoClass::NthLastChild(_, Some(list)),
            ) => list.iter().any(complex_selector_has_any_has),
            _ => false,
        })
    }
    compound_has_any_has(&c.head) || c.tail.iter().any(|(_, comp)| compound_has_any_has(comp))
}

/// BUG-1211 — registers the subject compounds of every `S` in the `:nth-child(… of S)` /
/// `:nth-last-child(… of S)` of `complex` (looking through `:not()`/`:is()`/`:where()`), and
/// answers whether all of them are of the one shape the narrowing models: a single compound of
/// type/class/id/attribute selectors, which is decided by the sibling's own attributes.
///
/// A sibling matching `S` counts into the position of the siblings before it (`:nth-last-child`) and
/// after it (`:nth-child`), so a write that can flip `S` on a node reaches all of its siblings
/// ([`NodeRestyleIndex::attr_change_hits_nth_of`]). A longer `S`, one with a pseudo-class or a
/// `:has()` in it reads more than the sibling's own attributes, and that is left to the
/// whole-sheet fallback.
fn collect_nth_of_sources<'a>(complex: &'a ComplexSelector, out: &mut Vec<&'a CompoundSelector>) -> bool {
    let mut simple = true;
    for compound in std::iter::once(&complex.head).chain(complex.tail.iter().map(|(_, c)| c)) {
        for part in &compound.parts {
            let SimpleSelector::PseudoClass(pc) = part else { continue };
            match pc {
                PseudoClass::NthChild(_, Some(list)) | PseudoClass::NthLastChild(_, Some(list)) => {
                    for s in list {
                        let one_compound = s.tail.is_empty()
                            && s.head.parts.iter().all(|p| {
                                matches!(
                                    p,
                                    SimpleSelector::Type(_)
                                        | SimpleSelector::Class(_)
                                        | SimpleSelector::Id(_)
                                        | SimpleSelector::Universal
                                        | SimpleSelector::Attribute(_)
                                )
                            });
                        simple &= one_compound;
                        out.push(&s.head);
                    }
                }
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                    for c in list {
                        simple &= collect_nth_of_sources(c, out);
                    }
                }
                _ => {}
            }
        }
    }
    simple
}

/// BUG-341 S17 — true if `complex` uses `:nth-child(… of S)` /
/// `:nth-last-child(… of S)`.
///
/// That form makes one element's match depend on which of its *siblings* match
/// `S`, i.e. on a sibling's attributes, with no sibling combinator anywhere in
/// the selector to signal it. It is the one shape
/// [`collect_sibling_source_compounds`] cannot see, so its presence disables the
/// narrowing wholesale.
fn complex_selector_has_nth_of(c: &ComplexSelector) -> bool {
    fn compound_has_nth_of(compound: &CompoundSelector) -> bool {
        compound.parts.iter().any(|p| match p {
            SimpleSelector::PseudoClass(
                PseudoClass::NthChild(_, Some(_)) | PseudoClass::NthLastChild(_, Some(_)),
            ) => true,
            SimpleSelector::PseudoClass(
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list),
            ) => list.iter().any(complex_selector_has_nth_of),
            _ => false,
        })
    }
    compound_has_nth_of(&c.head) || c.tail.iter().any(|(_, comp)| compound_has_nth_of(comp))
}

/// BUG-935 срез 58 — a compound that carries a `:has()`, and whether a flip of
/// its result reaches outside the matched element's own subtree.
struct HasSubject<'a> {
    compound: CompoundRef<'a>,
    /// The rule's subject compound (the rightmost one of its selector): a flip of
    /// this `:has()` result restyles exactly the elements matching it through the
    /// rest of the selector — under the matched element for a descendant/child
    /// continuation, among its following siblings' subtrees for `fanout` (BUG-1800
    /// срез 6).
    subject: CompoundRef<'a>,
    /// A sibling combinator follows the compound in its selector (`E:has(x) + F`),
    /// or the `:has()` sits inside a nested selector list whose own combinators
    /// are not analysed: a flip then restyles the parent's subtree, not only `E`'s.
    fanout: bool,
    /// BUG-1651: one of this compound's own `:has()` arguments looks *forward* along siblings
    /// (`E:has(+ x)`, `E:has(~ x)`) — only then can a change after `E` flip it, so only then is a
    /// previous sibling of the changed node's ancestors a candidate.
    sibling_reach: bool,
    /// BUG-1651: the compound is the key (rightmost) one of its selector and nothing reaches past
    /// the matched element (`fanout` is off): a flip of the `:has()` changes that element's own
    /// style and nothing it matches elsewhere, so the element is a shallow root — its children
    /// follow only if its style moved — rather than a whole recascaded subtree.
    local: bool,
}

/// Visits the argument list of every `:has()` in `compound`: a direct part, or one
/// nested in `:not()`/`:is()`/`:where()`/`:nth-child(… of …)` or in another
/// `:has()`'s argument. `nested` is `false` only for the direct parts.
fn for_each_has_arg<'a>(
    compound: &'a CompoundSelector,
    nested: bool,
    f: &mut impl FnMut(&'a [lumen_css_parser::RelativeSelector], bool),
) {
    for part in &compound.parts {
        let SimpleSelector::PseudoClass(pc) = part else { continue };
        let lists: &[ComplexSelector] = match pc {
            PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l) => l,
            PseudoClass::NthChild(_, Some(l)) | PseudoClass::NthLastChild(_, Some(l)) => l,
            PseudoClass::Has(rels) => {
                f(rels, nested);
                for r in rels {
                    for_each_has_arg_in_complex(&r.selector, true, f);
                }
                continue;
            }
            _ => continue,
        };
        for c in lists {
            for_each_has_arg_in_complex(c, true, f);
        }
    }
}

fn for_each_has_arg_in_complex<'a>(
    c: &'a ComplexSelector,
    nested: bool,
    f: &mut impl FnMut(&'a [lumen_css_parser::RelativeSelector], bool),
) {
    for_each_has_arg(&c.head, nested, f);
    for (_, comp) in &c.tail {
        for_each_has_arg(comp, nested, f);
    }
}

fn is_sibling_combinator(c: Combinator) -> bool {
    matches!(c, Combinator::NextSibling | Combinator::LaterSibling)
}

/// Whether any `:has()` argument in `complex` looks *forward* along siblings — a
/// leading `+`/`~`, or a sibling combinator inside the argument. Such a `:has()`
/// on `E` can flip when something changes in a sibling *after* `E`, so the
/// elements whose result can flip include the previous siblings of the changed
/// node's ancestors, not only the ancestors.
fn complex_has_sibling_reach(complex: &ComplexSelector) -> bool {
    let mut reach = false;
    for_each_has_arg_in_complex(complex, false, &mut |rels, _| {
        reach |= rels.iter().any(|r| {
            r.combinator.is_some_and(is_sibling_combinator)
                || r.selector.tail.iter().any(|(c, _)| is_sibling_combinator(*c))
        });
    });
    reach
}

/// Registers every compound of `complex` that carries a `:has()` — see [`HasSubject`].
/// Also carries the rule's subject compound (the rightmost one): the elements a flip
/// of this `:has()` result can restyle are exactly the subject's matches reachable
/// through the rest of the selector (BUG-1800 срез 6 probe).
fn collect_has_subjects<'s>(
    complex: &'s ComplexSelector,
    out: &mut Vec<(&'s CompoundSelector, bool, bool, bool, &'s CompoundSelector)>,
) {
    let mut compounds: Vec<&CompoundSelector> = Vec::with_capacity(1 + complex.tail.len());
    compounds.push(&complex.head);
    let mut combinators: Vec<Combinator> = Vec::with_capacity(complex.tail.len());
    for (comb, comp) in &complex.tail {
        combinators.push(*comb);
        compounds.push(comp);
    }
    for (i, compound) in compounds.iter().enumerate() {
        let mut has_any = false;
        let mut nested_any = false;
        let mut sibling_any = false;
        for_each_has_arg(compound, false, &mut |rels, nested| {
            has_any = true;
            nested_any |= nested;
            sibling_any |= rels.iter().any(|r| {
                r.combinator.is_some_and(is_sibling_combinator)
                    || r.selector.tail.iter().any(|(c, _)| is_sibling_combinator(*c))
            });
        });
        if has_any {
            let fanout = nested_any || combinators[i..].iter().copied().any(is_sibling_combinator);
            let subject = complex.tail.last().map_or(&complex.head, |(_, c)| c);
            out.push((*compound, fanout, sibling_any, !fanout && i + 1 == compounds.len(), subject));
        }
    }
}

/// BUG-341 S17 — collect every compound of `complex` that is followed, anywhere
/// on the path to the subject, by a sibling combinator (`+`/`~`).
///
/// These are exactly the compounds through which a change on the node they
/// match can reach *outside* that node's own subtree: `X + Y`, `X ~ Y`, and
/// `X + Y Z` all restyle nodes that are not descendants of `X`'s match. A
/// compound followed only by descendant/child combinators (or in subject
/// position) resolves entirely within its own match's subtree, which the
/// root-set already covers by putting the node itself in.
fn collect_sibling_source_compounds<'a>(
    complex: &'a ComplexSelector,
    out: &mut Vec<&'a CompoundSelector>,
) {
    let mut compounds: Vec<&CompoundSelector> = Vec::with_capacity(1 + complex.tail.len());
    compounds.push(&complex.head);
    let mut combinators: Vec<Combinator> = Vec::with_capacity(complex.tail.len());
    for (comb, comp) in &complex.tail {
        combinators.push(*comb);
        compounds.push(comp);
    }
    for (i, compound) in compounds.iter().enumerate() {
        if combinators[i..]
            .iter()
            .any(|c| matches!(c, Combinator::NextSibling | Combinator::LaterSibling))
        {
            out.push(compound);
        }
    }
}

/// BUG-935 срез 60 — can `pc`'s result on an element depend on *where the element
/// sits among its siblings* (or on a sibling's/descendant's state)? Those are the
/// pseudo-classes a change of the parent's child list can flip on an element whose
/// own attributes and subtree did not move: the positional family, `:empty`, and
/// `:has()` (a forward-sibling argument reads the following siblings).
/// `:not()`/`:is()`/`:where()` are positional when anything inside them is.
fn pseudo_class_is_positional(pc: &PseudoClass) -> bool {
    match pc {
        PseudoClass::FirstChild
        | PseudoClass::LastChild
        | PseudoClass::OnlyChild
        | PseudoClass::Empty
        | PseudoClass::FirstOfType
        | PseudoClass::LastOfType
        | PseudoClass::OnlyOfType
        | PseudoClass::NthChild(..)
        | PseudoClass::NthLastChild(..)
        | PseudoClass::NthOfType(_)
        | PseudoClass::NthLastOfType(_)
        | PseudoClass::Has(_) => true,
        PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
            list.iter().any(complex_selector_is_structure_sensitive)
        }
        _ => false,
    }
}

/// BUG-935 срез 60 — a selector *inside* a nested list (`:not(a + b)`) is treated as
/// structure-sensitive when it has a sibling combinator or any positional compound.
fn complex_selector_is_structure_sensitive(c: &ComplexSelector) -> bool {
    std::iter::once(&c.head).chain(c.tail.iter().map(|(_, comp)| comp)).any(compound_is_positional)
        || c.tail.iter().any(|(comb, _)| is_sibling_combinator(*comb))
}

fn compound_is_positional(compound: &CompoundSelector) -> bool {
    compound.parts.iter().any(|p| matches!(p, SimpleSelector::PseudoClass(pc) if pseudo_class_is_positional(pc)))
}

/// BUG-935 срез 60 — every non-subject compound of `complex` whose match can change
/// when its element's *siblings* change: it is positional, or a sibling combinator
/// precedes it in the selector (`A + B`'s `B`).
///
/// A descendant of such an element can match through it (`li:first-child a`,
/// `h2 + div p`), so when a child list changes, an existing child that could match
/// one of these has to take its whole subtree with it. The subject compound is
/// left out: its element is a child of the changed container (recascaded anyway)
/// or untouched (its own siblings did not change).
///
/// BUG-935 срез 89: a compound whose only positional parts are `:first-child`/`:last-child`/
/// `:only-child` goes to `ends` instead — a child-list edit can flip those only on the first
/// and the last element ([`compound_is_ends_only`]), which is what lets the edit name them
/// ([`NodeChange::ChildListEnds`]).
///
/// BUG-935 срез 92: each compound is kept together with the selector's subject compound, which is
/// all that bounds what the compound can reach below the element it matches ([`StructureReader`]).
fn collect_structure_sensitive_compounds<'a>(
    complex: &'a ComplexSelector,
    out: &mut Vec<(&'a CompoundSelector, &'a CompoundSelector, bool)>,
    ends: &mut Vec<(&'a CompoundSelector, &'a CompoundSelector, bool)>,
) {
    let subject = complex.tail.len();
    let subject_compound = complex.tail.last().map_or(&complex.head, |(_, c)| c);
    for i in 0..subject {
        let compound = if i == 0 { &complex.head } else { &complex.tail[i - 1].1 };
        let after_sibling = i > 0 && is_sibling_combinator(complex.tail[i - 1].0);
        if after_sibling {
            // A sibling-combinator subject (`A + B`'s `B`) reads the edited node's
            // place from either end — never narrowed by the end-edit shortcut.
            out.push((compound, subject_compound, false));
        } else if compound_is_positional(compound) {
            if compound_is_ends_only(compound) {
                ends.push((compound, subject_compound, false));
            } else {
                out.push((compound, subject_compound, compound_forward_only(compound)));
            }
        }
    }
}

/// PERF-POSITIONAL-NARROW — a positional compound whose match on an existing child can flip
/// only when that child's index *from the first element sibling* moves: it carries a
/// forward-positional part (`:nth-child`, `:first-of-type`, `:nth-of-type`) and no
/// backward-positional (`:nth-last-child`, `:last-of-type`, `:nth-last-of-type`) and no
/// part that reacts to either end (`:only-child`, `:empty`, `:has()`, a nested list, or an
/// `… of S` argument). A single element edit at the very back of the list (an append after
/// the last element, or a removal of it) leaves every existing child's forward index unchanged,
/// so such a compound keeps its match on them — [`NodeRestyleIndex::add_structure_reach`] may
/// skip it for that edit. Over-approximates to `false` (always asked) for anything mixed.
fn compound_forward_only(compound: &CompoundSelector) -> bool {
    let mut forward = false;
    for part in &compound.parts {
        let SimpleSelector::PseudoClass(pc) = part else {
            continue;
        };
        match pc {
            PseudoClass::FirstChild
            | PseudoClass::FirstOfType
            | PseudoClass::NthChild(_, None)
            | PseudoClass::NthOfType(_) => forward = true,
            // Backward-positional, or reacts to both ends / a sibling set: not forward-only.
            PseudoClass::LastChild
            | PseudoClass::LastOfType
            | PseudoClass::OnlyChild
            | PseudoClass::OnlyOfType
            | PseudoClass::Empty
            | PseudoClass::NthLastChild(..)
            | PseudoClass::NthLastOfType(_)
            | PseudoClass::NthChild(_, Some(_))
            | PseudoClass::Has(_)
            | PseudoClass::Not(_)
            | PseudoClass::Is(_)
            | PseudoClass::Where(_) => return false,
            _ => {}
        }
    }
    forward
}

/// BUG-935 срез 92: `LUMEN_NO_STRUCTURE_REACH=1` makes a child that a structure-sensitive compound
/// matches a deep root again (the whole subtree) — A/B switch for a live measurement and the way
/// back if a page shows a stale style. Read once per process.
fn structure_reach_disabled() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_STRUCTURE_REACH").is_some_and(|v| v != "0"))
}

/// BUG-935 срез 92 — a non-subject compound that a child-list edit can flip
/// ([`collect_structure_sensitive_compounds`]), with the subject of its selector.
///
/// The flip reaches the descendants of the element the compound matches only through that
/// selector, and the selector styles only what its subject compound matches — so the elements
/// below a child to be recascaded are those that could match `subject`, not the whole subtree
/// (`div:first-child .x` on ria.ru recascaded the 1700-element page for a `.x` that exists in
/// a handful of places).
struct StructureReader<'a> {
    compound: CompoundRef<'a>,
    subject: CompoundRef<'a>,
    /// PERF-POSITIONAL-NARROW — [`compound_forward_only`]: a single back-of-list element edit
    /// leaves this compound's match on existing children unchanged, so it can be skipped for
    /// that edit ([`Self::add_structure_reach`]'s `skip_forward_only`).
    forward_only: bool,
}

/// BUG-935 срез 89 — every positional part of `compound` is `:first-child`, `:last-child` or
/// `:only-child` (a `:not()`/`:is()` wrapper, `:nth-*`, `-of-type`, `:empty`, `:has()` are not).
/// Whether such a compound matches an element changes only when that element becomes, or stops
/// being, the first or the last among its element siblings.
fn compound_is_ends_only(compound: &CompoundSelector) -> bool {
    compound.parts.iter().all(|p| match p {
        SimpleSelector::PseudoClass(pc) if pseudo_class_is_positional(pc) => {
            matches!(pc, PseudoClass::FirstChild | PseudoClass::LastChild | PseudoClass::OnlyChild)
        }
        _ => true,
    })
}

/// Whether `node` is an element whose local name is one of `tags` (ASCII case-insensitive).
fn tag_is(doc: &Document, node: NodeId, tags: &[&str]) -> bool {
    matches!(&doc.get(node).data, NodeData::Element { name, .. } if tags.iter().any(|t| name.local.eq_ignore_ascii_case(t)))
}

/// BUG-935 срез 73 — attributes of an element whose only effect is the element's own
/// box or a resource load: no pseudo-class passes them to a descendant, so an attribute
/// selector in an ancestor position (checked by the caller through `AncestorDeps::attrs`)
/// is the only way a write reaches below the element. Deliberately a short list by tag:
/// `<base href>`, `<table cellpadding>`, `<svg><use href>` and the like change what
/// *other* nodes resolve to and stay on the deep path.
fn resource_attr_is_inert(doc: &Document, node: NodeId, attr: &str) -> bool {
    match attr {
        "src" | "srcset" | "sizes" | "alt" | "loading" | "decoding" | "crossorigin" | "referrerpolicy" => {
            tag_is(doc, node, &["img", "source", "iframe", "video", "audio", "track", "embed"])
        }
        "rel" | "target" | "download" | "hreflang" | "ping" => tag_is(doc, node, &["a", "area"]),
        // BUG-1800 срез 3 — `tabindex` shifts focusability, and a focus *move*
        // is its own restyle trigger (the flush's focus diff, BUG-341 S3); no
        // pseudo-class reads the attribute itself, so the write reaches below
        // the element only through an `[tabindex]` selector in an ancestor
        // position, which the caller's `AncestorDeps::attrs` check covers.
        "tabindex" => true,
        // Size attributes feed only the element's own box (presentational
        // hints, applied at the element's own recompute) and `[width]`/
        // `[height]` selectors — the caller's check again. No pseudo-class
        // reads them (`style/matching/forms.rs`).
        "width" | "height" => {
            tag_is(doc, node, &["img", "input", "object", "iframe", "embed", "video", "canvas"])
        }
        "title" => true,
        _ => false,
    }
}

/// True when `part` is keyed on the attribute named `attr` — i.e. writing that
/// attribute is what could flip this simple selector's result.
fn simple_selector_keys_on_attr(part: &SimpleSelector, attr: &str) -> bool {
    match part {
        SimpleSelector::Class(_) => attr.eq_ignore_ascii_case("class"),
        SimpleSelector::Id(_) => attr.eq_ignore_ascii_case("id"),
        SimpleSelector::Attribute(a) => a.name.eq_ignore_ascii_case(attr),
        _ => false,
    }
}

/// BUG-341 S17 — could `compound` match `node` *after* a write to `node`'s
/// `attr` attribute, ignoring what that attribute now holds?
///
/// The S14 shape ([`compound_could_match_after_state_flip`]) with the dynamic-
/// state pseudo-classes swapped for "keyed on `attr`": every part must match
/// structurally, except the parts whose value the write is what's in question
/// (which are treated as possible), pseudo-elements (stripped by the real
/// matcher before an element is tested) and pseudo-classes in general — a
/// pseudo-class may read the mutated attribute itself (`:checked` reads
/// `checked`, `:placeholder-shown` reads `value`) or hide an attribute-keyed
/// selector inside a nested list, so all of them are treated as possible.
///
/// Over-approximates in one direction only — a compound reported as "could
/// match" costs narrowing, never correctness.
fn compound_could_match_after_attr_change(
    compound: &CompoundSelector,
    doc: &Document,
    node: NodeId,
    attr: &str,
) -> bool {
    let NodeData::Element { name, attrs } = &doc.get(node).data else {
        return false;
    };
    compound.parts.iter().all(|part| match part {
        SimpleSelector::PseudoElement(_) | SimpleSelector::PseudoClass(_) => true,
        p if simple_selector_keys_on_attr(p, attr) => true,
        other => matches_simple(other, doc, node, &name.local, attrs),
    })
}

/// BUG-1800 срез 3 — the attribute names a write can flip `pc`'s *own* result
/// through, i.e. what the matcher (`style/matching/forms.rs`) reads on the
/// element. Empty for the structural (`:first-child`, `:nth-child` without
/// `of`), interactive (`:hover`/`:focus`) and runtime-constant (`:visited`)
/// pseudo-classes: no attribute write changes them. The list carriers
/// (`:is()`, `:not()`, `:where()`, `:nth-child(… of S)`, `:host()`) are
/// recursed into by [`pseudo_class_reads_attr`] and return an empty list
/// here; `:state()`'s attribute is a runtime `data-lumen-state-<name>`
/// prefix no fixed list expresses, which [`AncestorDeps`] treats as
/// unmodelled.
pub(crate) fn pseudo_class_read_attr_names(pc: &PseudoClass) -> &'static [&'static str] {
    match pc {
        PseudoClass::PlaceholderShown => &["placeholder", "value"],
        PseudoClass::Required | PseudoClass::Optional => &["required", "type"],
        PseudoClass::ReadOnly | PseudoClass::ReadWrite => &["readonly", "disabled", "contenteditable", "type"],
        PseudoClass::Disabled | PseudoClass::Enabled => &["disabled"],
        PseudoClass::Checked => &["checked", "selected", "type"],
        PseudoClass::Indeterminate => &["type", "name", "checked", "value"],
        PseudoClass::Default => &["selected", "checked", "type"],
        PseudoClass::Lang(_) => &["lang", "xml:lang"],
        PseudoClass::Dir(_) | PseudoClass::DirOther(_) => &["dir"],
        PseudoClass::Link | PseudoClass::AnyLink => &["href"],
        PseudoClass::InRange | PseudoClass::OutOfRange | PseudoClass::Valid | PseudoClass::Invalid => {
            &["type", "disabled", "required", "value", "checked", "min", "max", "maxlength", "minlength"]
        }
        PseudoClass::Heading(_) => &["headingoffset", "headingreset"],
        PseudoClass::Target | PseudoClass::TargetWithin => &["id"],
        PseudoClass::Fullscreen => &["data-lumen-fullscreen"],
        PseudoClass::Modal => &["data-lumen-modal"],
        PseudoClass::PopoverOpen => &["data-lumen-popover-open"],
        PseudoClass::Open => &[
            "open",
            "data-lumen-popover-open",
            "data-lumen-select-open",
            "data-lumen-input-open",
        ],
        PseudoClass::InterestSource | PseudoClass::InterestTarget => {
            &["data-lumen-interest-source", "data-lumen-interest-target"]
        }
        _ => &[],
    }
}

/// BUG-1800 срез 3 — can a write of `attr` on the element `pc` is matched
/// against change whether `pc` matches? True for a named attribute the
/// pseudo's matcher reads ([`pseudo_class_read_attr_names`]) or — for the
/// list carriers — that any selector nested inside them is keyed on, and for
/// `:has()` always (its arguments match other elements, whose attributes no
/// compound of *this* node enumerates). Exhaustive over the named variants so
/// a future one must be classified here, not silently read as inert.
fn pseudo_class_reads_attr(pc: &PseudoClass, attr: &str) -> bool {
    let complex_flips = |list: &[ComplexSelector]| {
        list.iter().any(|c| {
            let compound = |comp: &CompoundSelector| {
                comp.parts.iter().any(|p| match p {
                    SimpleSelector::PseudoClass(inner) => pseudo_class_reads_attr(inner, attr),
                    p => simple_selector_keys_on_attr(p, attr),
                })
            };
            compound(&c.head) || c.tail.iter().any(|(_, comp)| compound(comp))
        })
    };
    match pc {
        PseudoClass::Not(list)
        | PseudoClass::Is(list)
        | PseudoClass::Where(list)
        | PseudoClass::NthChild(_, Some(list))
        | PseudoClass::NthLastChild(_, Some(list))
        | PseudoClass::Host(Some(list)) => complex_flips(list),
        // The argument matches descendants/following siblings: a write below
        // or after `pc`'s element can flip it, whatever its selectors name.
        PseudoClass::Has(_) => true,
        PseudoClass::State(_) => attr.starts_with("data-lumen-state-"),
        pc => pseudo_class_read_attr_names(pc).iter().any(|n| attr.eq_ignore_ascii_case(n)),
    }
}

/// BUG-1800 срез 3 — can a write of `attr` on `node` change whether
/// `compound` matches `node` at all? Only a part keyed on the attribute — an
/// `[attr]` selector, `class`/`id` for those names, or a pseudo-class that
/// reads it ([`pseudo_class_reads_attr`]) — can flip; every other part
/// decides *now* ([`matches_simple`], pseudo-classes counted as matching: a
/// fixed pseudo-class keeps whatever truth it has, and counting it as
/// matching only ever widens).
///
/// This is the flip-shaped twin of [`compound_could_match_after_attr_change`],
/// which takes every pseudo-class as possible. On a real sheet, where a
/// sibling-source compound like `img` or `.card` matches the changed node
/// regardless of the write, that widened every write of an attribute no
/// selector reads to the node's following siblings and the parent's whole
/// subtree — ebay's `tabindex`/`width`/`height` churn recascaded ~1500
/// byte-identical styles per flush (BUG-1800 срез 3). Over-approximates in
/// one direction only — a compound reported as flippable costs narrowing,
/// never correctness.
fn compound_flip_possible_on_attr_change(
    compound: &CompoundSelector,
    doc: &Document,
    node: NodeId,
    attr: &str,
) -> bool {
    let NodeData::Element { name, attrs } = &doc.get(node).data else {
        return false;
    };
    let mut flippable = false;
    for part in &compound.parts {
        if simple_selector_keys_on_attr(part, attr) {
            flippable = true;
        } else if let SimpleSelector::PseudoClass(pc) = part {
            flippable |= pseudo_class_reads_attr(pc, attr);
        } else if !matches_simple(part, doc, node, &name.local, attrs) {
            // A fixed structural part that does not match keeps the compound
            // false no matter what the write does to the other parts.
            return false;
        }
    }
    flippable
}

/// BUG-935 срез 73 — for every class token, `id` and attribute name that some selector reads
/// from an ancestor position ([`AncestorDeps`]), the subject compounds of those selectors.
/// One scan of the sheet answers every write of a flush; keys are ASCII-lowercased.
#[derive(Default)]
struct ReaderTable<'a> {
    classes: HashMap<String, Vec<Arc<CompoundRef<'a>>>>,
    ids: HashMap<String, Vec<Arc<CompoundRef<'a>>>>,
    attrs: HashMap<String, Vec<Arc<CompoundRef<'a>>>>,
    /// BUG-1211 — the `class`/`id` attribute selectors read from an ancestor position, each with
    /// the subject it styles. They are not in [`Self::attrs`]: a write reaches the subject only
    /// when it flips the selector ([`attr_selector_may_flip`]), not on every `class` write.
    attr_sels: Vec<(AttrSelector, Arc<CompoundRef<'a>>)>,
}

impl<'a> ReaderTable<'a> {
    fn scan<'s>(sheet: &'s Stylesheet, wrap: impl Fn(&'s CompoundSelector) -> CompoundRef<'a>) -> Self {
        let mut table = Self::default();
        let mut deps = AncestorDeps { keep_attr_sels: true, ..AncestorDeps::default() };
        for rules in stylesheet_rule_groups(sheet) {
            for rule in rules {
                for selector in &rule.selectors {
                    // A lone compound reads an ancestor only through a nested selector, and
                    // only a pseudo-class (or `::slotted()`) carries one: most of a real sheet ends here.
                    if selector.tail.is_empty()
                        && !selector.head.parts.iter().any(|p| matches!(p, SimpleSelector::PseudoClass(_) | SimpleSelector::PseudoElement(_)))
                    {
                        continue;
                    }
                    deps.classes.clear();
                    deps.ids.clear();
                    deps.attrs.clear();
                    deps.attr_sels.clear();
                    deps.collect_selector(selector);
                    let subject = Arc::new(wrap(selector.tail.last().map_or(&selector.head, |(_, c)| c)));
                    for sel in deps.attr_sels.drain(..) {
                        table.attr_sels.push((sel, Arc::clone(&subject)));
                    }
                    for (map, keys) in [
                        (&mut table.classes, &deps.classes),
                        (&mut table.ids, &deps.ids),
                        (&mut table.attrs, &deps.attrs),
                    ] {
                        for key in keys {
                            map.entry(key.clone()).or_default().push(Arc::clone(&subject));
                        }
                    }
                }
            }
        }
        table
    }
}

/// BUG-935 срез 73 — subject compounds, bucketed by the one simple selector that must
/// hold for an element to match (`#id`, else a class, else the tag), so that asking
/// "could this element match any of them" costs a few lookups, not one test per compound.
#[derive(Default)]
struct SubjectIndex<'a> {
    by_id: HashMap<&'a str, Vec<&'a CompoundSelector>>,
    by_class: HashMap<&'a str, Vec<&'a CompoundSelector>>,
    by_tag: HashMap<&'a str, Vec<&'a CompoundSelector>>,
    /// No id, class or type in the compound (`[data-x]`, `:not(.a)`, `*`): tried on every element.
    rest: Vec<&'a CompoundSelector>,
}

impl<'a> SubjectIndex<'a> {
    fn insert(&mut self, compound: &'a CompoundSelector) {
        let id = compound.parts.iter().find_map(|p| if let SimpleSelector::Id(i) = p { Some(i.as_str()) } else { None });
        let class =
            compound.parts.iter().find_map(|p| if let SimpleSelector::Class(c) = p { Some(c.as_str()) } else { None });
        let tag =
            compound.parts.iter().find_map(|p| if let SimpleSelector::Type(t) = p { Some(t.as_str()) } else { None });
        match (id, class, tag) {
            (Some(id), ..) => self.by_id.entry(id).or_default().push(compound),
            (None, Some(class), _) => self.by_class.entry(class).or_default().push(compound),
            (None, None, Some(tag)) => self.by_tag.entry(tag).or_default().push(compound),
            (None, None, None) => self.rest.push(compound),
        }
    }

    /// Whether some indexed compound could match the element, pseudo-classes and
    /// pseudo-elements counted as matching (the answer only ever widens).
    fn could_match(&self, doc: &Document, node: NodeId, tag: &str, attrs: &[lumen_dom::Attribute]) -> bool {
        let fits = |c: &&CompoundSelector| {
            c.parts.iter().all(|part| match part {
                SimpleSelector::PseudoElement(_) | SimpleSelector::PseudoClass(_) => true,
                other => matches_simple(other, doc, node, tag, attrs),
            })
        };
        let value = |wanted: &str| attrs.iter().find(|a| a.name.local == wanted).map(|a| a.value.as_str());
        value("id").and_then(|id| self.by_id.get(id)).is_some_and(|v| v.iter().any(fits))
            || value("class").is_some_and(|classes| {
                classes.split_whitespace().any(|c| self.by_class.get(c).is_some_and(|v| v.iter().any(fits)))
            })
            || self.by_tag.get(tag).is_some_and(|v| v.iter().any(fits))
            || self.rest.iter().any(fits)
    }
}

/// BUG-935 срез 68 — what the sheet's selectors read from an element's *ancestors*, by
/// class token, `id` and attribute name.
///
/// A write to `R`'s attribute reaches `R`'s descendants only through a selector that has
/// `R` in a non-subject position (`.open .item`, `[data-x] > a`, `:not(.a) b`) — the
/// subject compound is matched against the descendant itself. So when the tokens a write
/// changed appear in none of those compounds, no descendant's match can have flipped, and
/// the root needs `R` and its direct children rather than its whole subtree
/// ([`NodeRestyleIndex::attr_change_stays_local`]).
#[derive(Default)]
struct AncestorDeps {
    /// Class tokens (ASCII-lowercased: quirks mode compares them case-insensitively).
    classes: HashSet<String>,
    ids: HashSet<String>,
    /// Lowercased attribute names keyed by an attribute selector.
    attrs: HashSet<String>,
    /// BUG-1211 — `class`/`id` attribute selectors, kept apart from [`Self::attrs`] (only
    /// [`Self::keep_attr_sels`] does it): a write flips one only when the value it matches
    /// differs between the old and the new value, which [`Self::class_write_hits`] and
    /// [`Self::id_write_hits`] then ask.
    attr_sels: Vec<AttrSelector>,
    keep_attr_sels: bool,
    /// An ancestor-position compound carries a pseudo-class that reads a link's `href`
    /// (`a:link > span`): a write to `href` then reaches descendants.
    link_state: bool,
    /// The sheet holds something this scan does not model (`@scope`: its root/limit are
    /// stored as text and matched apart from the rules' selectors).
    unmodelled: bool,
}

impl AncestorDeps {
    /// `compound` is matched against an element; `subject` — that element is the one a
    /// rule styles, not an ancestor of it. Everything inside a non-subject compound
    /// counts; in a subject one only the nested selectors that walk up the tree do.
    fn collect_compound(&mut self, compound: &CompoundSelector, subject: bool) {
        for part in &compound.parts {
            match part {
                SimpleSelector::Class(c) if !subject => {
                    self.classes.insert(c.to_ascii_lowercase());
                }
                SimpleSelector::Id(i) if !subject => {
                    self.ids.insert(i.to_ascii_lowercase());
                }
                SimpleSelector::Attribute(a) if !subject => {
                    if self.keep_attr_sels && (a.name.eq_ignore_ascii_case("class") || a.name.eq_ignore_ascii_case("id")) {
                        self.attr_sels.push(a.clone());
                    } else {
                        self.attrs.insert(a.name.to_ascii_lowercase());
                    }
                }
                SimpleSelector::PseudoClass(pc) => self.collect_pseudo_class(pc, subject),
                SimpleSelector::PseudoElement(PseudoElementKind::Slotted(Some(list))) => {
                    for c in list {
                        self.collect_complex(c, false);
                    }
                }
                _ => {}
            }
        }
    }

    fn collect_pseudo_class(&mut self, pc: &PseudoClass, subject: bool) {
        match pc {
            PseudoClass::Not(list)
            | PseudoClass::Is(list)
            | PseudoClass::Where(list)
            | PseudoClass::NthChild(_, Some(list))
            | PseudoClass::NthLastChild(_, Some(list))
            | PseudoClass::Host(Some(list)) => {
                for c in list {
                    // A nested selector without combinators is still matched against the
                    // same element as the compound that carries it.
                    self.collect_complex(c, subject && c.tail.is_empty());
                }
            }
            // `:has()` reads the matched element's descendants and later siblings: an
            // ancestor of it is never inside its argument.
            PseudoClass::Has(rels) if !subject => {
                for r in rels {
                    self.collect_complex(&r.selector, false);
                }
            }
            // `id` against the URL fragment: the *value* of `id` is what flips the match,
            // and no `#id` part names it.
            PseudoClass::Target | PseudoClass::TargetWithin => {
                self.attrs.insert("id".to_string());
            }
            // Match on the element's own `href` (and, for `:current`/`:past`/`:future`, on
            // the document's links): only a compound that is *not* the subject can pass
            // that to a descendant. BUG-1800 срез 3 — `href` lands in `attrs` too, so
            // `change_can_flip_has` (which reads `attrs`, not `link_state`) sees it.
            PseudoClass::Link
            | PseudoClass::Visited
            | PseudoClass::AnyLink
            | PseudoClass::Current
            | PseudoClass::Past
            | PseudoClass::Future
                if !subject =>
            {
                self.link_state = true;
                self.attrs.insert("href".to_string());
            }
            // BUG-1800 срез 3 — the attributes a write can flip this pseudo-class
            // through ([`pseudo_class_read_attr_names`]). Together with the
            // `[attr]`-selector names above this is the whole set a write can
            // reach the compound through, which is what `change_can_flip_has`
            // asks of a `:has()` argument. `:state()`'s attribute is a runtime
            // prefix no name enumerates — stay unmodelled there.
            PseudoClass::State(_) if !subject => self.unmodelled = true,
            pc if !subject => {
                for name in pseudo_class_read_attr_names(pc) {
                    self.attrs.insert(name.to_ascii_lowercase());
                }
            }
            _ => {}
        }
    }

    fn collect_complex(&mut self, complex: &ComplexSelector, subject: bool) {
        self.collect_compound(&complex.head, subject);
        for (_, compound) in &complex.tail {
            self.collect_compound(compound, subject);
        }
    }

    /// Registers everything in `complex` — and in any selector nested in it — that has a
    /// sibling combinator: a write to an element's attribute reaches that element's siblings
    /// through the compounds on the left of such a combinator. Over-approximates by taking the
    /// whole selector, subject included.
    fn collect_sibling_reach(&mut self, complex: &ComplexSelector) {
        if complex.tail.iter().any(|(c, _)| is_sibling_combinator(*c)) {
            self.collect_complex(complex, false);
        }
        for compound in std::iter::once(&complex.head).chain(complex.tail.iter().map(|(_, c)| c)) {
            for part in &compound.parts {
                match part {
                    SimpleSelector::PseudoClass(
                        PseudoClass::Not(list)
                        | PseudoClass::Is(list)
                        | PseudoClass::Where(list)
                        | PseudoClass::NthChild(_, Some(list))
                        | PseudoClass::NthLastChild(_, Some(list))
                        | PseudoClass::Host(Some(list)),
                    ) => list.iter().for_each(|c| self.collect_sibling_reach(c)),
                    SimpleSelector::PseudoClass(PseudoClass::Has(rels)) => {
                        for r in rels {
                            if r.combinator.is_some_and(is_sibling_combinator) {
                                self.collect_complex(&r.selector, false);
                            }
                            self.collect_sibling_reach(&r.selector);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Whether a write that moved `old` to `new` on a `class` (or `id`) attribute touches
    /// anything this scan holds: a token on one side only that is listed, or an attribute
    /// selector keyed on the attribute itself (whose match reads the whole value).
    fn class_write_hits(&self, old: &str, new: &str) -> bool {
        if self.attrs.contains("class") || self.attr_sels_flip("class", old, new) {
            return true;
        }
        let in_set = |token: &str| self.classes.contains(&token.to_ascii_lowercase());
        old.split_ascii_whitespace().filter(|t| !new.split_ascii_whitespace().any(|n| n == *t)).any(in_set)
            || new.split_ascii_whitespace().filter(|t| !old.split_ascii_whitespace().any(|o| o == *t)).any(in_set)
    }

    /// Whether some kept attribute selector on `name` matches one of `old`/`new` and not the other.
    /// An empty `old`/`new` is an absent attribute or an empty one, which are not told apart: it
    /// counts as a flip when the selector matches an empty value at all (`[class]`, `[class=""]`).
    fn attr_sels_flip(&self, name: &str, old: &str, new: &str) -> bool {
        self.attr_sels.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).any(|s| attr_selector_may_flip(s, old, new))
    }

    fn id_write_hits(&self, old: &str, new: &str) -> bool {
        old != new
            && (self.attrs.contains("id")
                || self.attr_sels_flip("id", old, new)
                || self.ids.contains(&old.to_ascii_lowercase())
                || self.ids.contains(&new.to_ascii_lowercase()))
    }

    /// Registers `complex`: every compound but the last is an ancestor (or a sibling of
    /// one) of the element the rule styles.
    fn collect_selector(&mut self, complex: &ComplexSelector) {
        let subject = complex.tail.len();
        for i in 0..=subject {
            let compound = if i == 0 { &complex.head } else { &complex.tail[i - 1].1 };
            self.collect_compound(compound, i == subject);
        }
    }
}

/// BUG-341 S17 — what [`restyle_root_set_for_node_change`] needs to know about
/// the stylesheet in play, computed once per layout pass.
///
/// The DOM-mutation counterpart of [`StateRestyleIndex`], and built from the
/// same single scan over every rule list in the sheet.
pub struct NodeRestyleIndex<'a> {
    /// The sheet the index was built from — [`Self::affected_descendants`] scans its
    /// selectors once ([`ReaderTable`]), for the first write it is asked about.
    sheet: SheetRef<'a>,
    /// BUG-935 срез 73 — [`ReaderTable`] of `sheet`, built on the first write that asks.
    readers: std::cell::OnceCell<ReaderTable<'a>>,
    /// Every compound in `sheet` from which a sibling combinator is reachable
    /// ([`collect_sibling_source_compounds`]).
    sibling_sources: Vec<CompoundRef<'a>>,
    /// The per-node narrowing below is unsound for this document/sheet pair, so
    /// every changed node widens to its parent (pre-S17 behaviour). Set by
    /// `:nth-child(… of S)` (sibling reach with no combinator to see it) or by
    /// the presence of any shadow root (shadow-tree sheets are not scanned here
    /// — the same carve-out S7 made). `:has()` is handled separately by
    /// [`has_dependent`](Self::has_dependent) — widening to the parent is not
    /// enough for it (BUG-349).
    conservative: bool,
    /// BUG-1211 — the `S` of every `:nth-child(… of S)`/`:nth-last-child(… of S)`
    /// ([`collect_nth_of_sources`]): a write that can flip one on a node moves the position of every
    /// sibling, so [`Self::attr_change_hits_nth_of`] sends it to the parent.
    nth_of_sources: Vec<CompoundRef<'a>>,
    /// The class/id tokens and attribute names of [`Self::nth_of_sources`].
    nth_of_deps: AncestorDeps,
    /// BUG-349 — `sheet` contains a `:has()` selector anywhere. A `:has()`
    /// match can flip on an ancestor arbitrarily far above the mutated node —
    /// not just its parent — so [`restyle_root_set_for_node_change`] widens
    /// every reported change to the whole document while this is set, instead
    /// of the parent-only widening `conservative` triggers on its own. No
    /// `:has()`-dependency index exists yet to narrow this further (see
    /// BUG-349's suggested fix direction for that follow-up).
    has_dependent: bool,
    /// BUG-935 срез 58 — every compound in `sheet` that carries a `:has()`. A
    /// change on a node can flip the result only on an element that could match
    /// one of these ([`Self::has_reach_roots`]), which is what lets the root-set
    /// name those ancestors instead of the whole document.
    has_subjects: Vec<HasSubject<'a>>,
    /// Some `:has()` argument looks forward along siblings, so the previous
    /// siblings of the changed node's ancestors can flip too.
    has_sibling_reach: bool,
    /// BUG-1211 — the class/id tokens and attribute names read by the arguments of every
    /// `:has()` in the sheet. A write whose name/tokens appear in none of them cannot flip
    /// any `:has()` result ([`Self::change_can_flip_has`]).
    has_deps: AncestorDeps,
    /// The document has an author shadow root. Shadow-tree sheets are not scanned
    /// and `:has()` does not cross the boundary, so a change a shadow sheet can
    /// observe (a host, a slotted child, a node inside a shadow tree) restyles the
    /// whole document, as before — see `restyle::node_change::change_can_reach_shadow_sheets`.
    has_in_shadow_doc: bool,
    /// BUG-935 срез 60 — the non-subject compounds a child-list change can flip
    /// ([`collect_structure_sensitive_compounds`]).
    structure_sensitive: Vec<StructureReader<'a>>,
    /// BUG-935 срез 89 — the part of [`Self::structure_sensitive`] that only the first and the
    /// last element sibling can flip ([`compound_is_ends_only`]); the rest stays in the field above.
    structure_ends: Vec<StructureReader<'a>>,
    /// BUG-935 срез 68 — what the selectors read from ancestors ([`AncestorDeps`]).
    ancestor_deps: AncestorDeps,
    /// BUG-935 срез 68 — what the selectors with a sibling combinator read from an element
    /// that has siblings after it ([`AncestorDeps::collect_sibling_reach`]).
    sibling_deps: AncestorDeps,
    /// BUG-935 срез 68 — [`Self::attr_change_stays_local`] may answer `true`. Off only through
    /// [`Self::set_attr_narrowing`]: the A/B switch of a live measurement and the baseline
    /// of the differential tests.
    attr_narrowing: bool,
    /// PERF-INVALIDATION-S1 — the sheet's change-key → rules map, built on the first flush
    /// that asks for it (same sheet lifetime as this index).
    invalidation: std::cell::OnceCell<super::invalidation::InvalidationIndex>,
}

/// BUG-1800 срез 17 — контекст дифа `:has()` на одну root-set-сборку: мост
/// «клон → лист», мутационные эпохи `(basis, текущая)` и мемо вердиктов.
struct HasDiffCtx<'a> {
    args: &'a SheetHasArgs<'a>,
    basis_epoch: u64,
    stamp_epoch: u64,
    memo: &'a mut HashMap<(u32, usize), bool>,
}

/// BUG-1800 срез 17 — листовые `:has()`-аргументы: мост «клон → лист».
///
/// Индекс флаша (`restyle_node_index_shared`) держит КОПИИ компаундов
/// (`CompoundRef::owned`), а каскад пишет кэш дифа по адресам ЛИСТОВЫХ
/// `RelativeSelector`. Мост: раз на флаш собираются листовые аргументы
/// в корзины по хэшу Debug-представления; точный выбор — `PartialEq`
/// внутри корзины (хэш только фильтр, звук по сравнению содержимого).
pub(crate) struct SheetHasArgs<'s> {
    by_hash: HashMap<u64, Vec<&'s lumen_css_parser::RelativeSelector>>,
}

impl<'s> SheetHasArgs<'s> {
    fn build(sheet: &Stylesheet) -> SheetHasArgs<'_> {
        let mut by_hash: HashMap<u64, Vec<&lumen_css_parser::RelativeSelector>> = HashMap::new();
        for rules in stylesheet_rule_groups(sheet) {
            for rule in rules {
                for selector in &rule.selectors {
                    for_each_has_arg_in_complex(selector, true, &mut |rels, _| {
                        for r in rels {
                            by_hash.entry(has_arg_hash(r)).or_default().push(r);
                        }
                    });
                }
            }
        }
        SheetHasArgs { by_hash }
    }

    /// Листовой аргумент, равный `probe` по содержимому; `None` — мост не
    /// сошёлся (широкая дорога).
    fn sheet_rel(&self, probe: &lumen_css_parser::RelativeSelector) -> Option<&lumen_css_parser::RelativeSelector> {
        self.by_hash.get(&has_arg_hash(probe))?.iter().copied().find(|r| **r == *probe)
    }
}

fn has_arg_hash(r: &lumen_css_parser::RelativeSelector) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    format!("{r:?}").hash(&mut h);
    h.finish()
}

/// BUG-1211 — [`add_readers`] for the `name` attribute selectors that a write of `old` -> `new` can flip.
fn add_flipped_attr_readers<'t>(
    subjects: &mut SubjectIndex<'t>,
    readers: &mut usize,
    table: &'t ReaderTable<'_>,
    name: &str,
    old: &str,
    new: &str,
) {
    for (sel, subject) in &table.attr_sels {
        if sel.name.eq_ignore_ascii_case(name) && attr_selector_may_flip(sel, old, new) {
            subjects.insert(subject);
            *readers += 1;
        }
    }
}

/// BUG-1211 — whether a write that moved an attribute from `old` to `new` can change `sel`'s result.
/// An empty value is an absent attribute or an empty one, not told apart: it counts as a flip when
/// `sel` matches an empty value at all (`[class]`, `[class=""]`).
fn attr_selector_may_flip(sel: &AttrSelector, old: &str, new: &str) -> bool {
    if (old.is_empty() || new.is_empty()) && attr_value_matches(sel, "") {
        return true;
    }
    let matches = |v: &str| !v.is_empty() && attr_value_matches(sel, v);
    matches(old) != matches(new)
}

/// Indexes the subject compounds of `list` and counts them into `readers`.
fn add_readers<'t>(
    subjects: &mut SubjectIndex<'t>,
    readers: &mut usize,
    list: Option<&'t Vec<Arc<CompoundRef<'_>>>>,
) {
    for c in list.into_iter().flatten() {
        subjects.insert(c);
        *readers += 1;
    }
}

impl<'a> NodeRestyleIndex<'a> {
    /// Whether per-node narrowing is disabled for this document/sheet pair.
    pub fn is_conservative(&self) -> bool {
        self.conservative
    }

    /// BUG-349 — whether `sheet` contains a `:has()` selector, forcing
    /// [`restyle_root_set_for_node_change`] to widen every change to the whole
    /// document.
    pub fn has_has_dependency(&self) -> bool {
        self.has_dependent
    }

    /// BUG-1211 — whether `written` (`None`: not an attribute write) on `node` can flip
    /// the result of some `:has()`.
    ///
    /// A `:has()` argument reads descendants through selector matches only, so a write to
    /// an attribute no argument names cannot flip it: `data-*`/`aria-*` by name, `style`
    /// (the declarations are not matched by a selector), `class`/`id` by the tokens that
    /// changed — the same attributes [`Self::attr_change_stays_local`] narrows, for the
    /// same reason. Anything else (`lang`, `disabled`, … read through pseudo-classes)
    /// and a write whose old value is unknown for `class`/`id` stay on the wide path.
    /// BUG-1800 срез 3 — «reads through pseudo-classes» is now a computed set:
    /// [`AncestorDeps`] also records the attributes each pseudo-class's matcher
    /// actually reads (`style/matching/forms.rs`), so a write of an attribute no
    /// argument names and no argument pseudo-class reads (`tabindex`, `width`,
    /// `height`) is a `false`, not the old blanket `true`.
    fn change_can_flip_has(&self, doc: &Document, node: NodeId, written: Option<(&str, Option<&str>)>) -> bool {
        let deps = &self.has_deps;
        let Some((attr, old)) = written else { return true };
        if !self.attr_narrowing || deps.unmodelled {
            return true;
        }
        let name = attr.to_ascii_lowercase();
        if deps.attrs.contains(&name) {
            return true;
        }
        let NodeData::Element { attrs, .. } = &doc.get(node).data else {
            return true;
        };
        let current = |wanted: &str| {
            attrs.iter().find(|a| a.name.local.eq_ignore_ascii_case(wanted)).map_or("", |a| a.value.as_str())
        };
        match name.as_str() {
            "class" => old.is_none_or(|old| deps.class_write_hits(old, current("class"))),
            "id" => old.is_none_or(|old| deps.id_write_hits(old, current("id"))),
            _ => false,
        }
    }

    /// BUG-1800 срез 6 — `LUMEN_NO_HASREACH_NARROW=1` returns every non-local `:has()`
    /// candidate to a deep root (the pre-срез-6 behavior) — A/B switch for a live
    /// measurement and the way back if a page shows a stale style. Read once per process.
    fn has_reach_narrow_disabled() -> bool {
        static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *OFF.get_or_init(|| std::env::var_os("LUMEN_NO_HASREACH_NARROW").is_some_and(|v| v != "0"))
    }

    /// BUG-935 срез 58 — the elements whose `:has()` result a change on `node` can
    /// flip, as restyle roots, added to `out`.
    ///
    /// `E:has(rel)` reads `E`'s descendants (and, for `+`/`~`, its following
    /// siblings), so a change on `node` reaches `E` only when `E` is `node` or one
    /// of its ancestors — or, with a forward-sibling argument, a previous sibling of
    /// one of those. Of those, only an element that could match a compound carrying
    /// a `:has()` can have a result to flip, which is decided structurally: its other
    /// parts must match, while every pseudo-class is taken as possible.
    ///
    /// BUG-1800 срез 6 — a non-local candidate (a `:has()` compound a selector reads
    /// from an ancestor position) no longer deep-roots its subtree: a flip of the
    /// result can restyle only the rule's subject matches — under the candidate, or
    /// under its parent for `fanout` — and those are enumerated (`SubjectIndex`,
    /// point roots; see `HasSubject::subject`). Local subjects keep the shallow root;
    /// `conservative`/unmodelled sheets and a hit set as wide as the subtree (the cap)
    /// keep the deep roots.
    /// BUG-1800 срез 17 — ни один `:has()`-аргумент компаунда не перевернулся
    /// для `a` с прошлого прохода: каждый аргумент (прямой и вложенный в
    /// `:not()`/`:is()`/`:where()`/`:nth-child(… of …)`) сошёлся мостом с
    /// листовым и его кэш равен свежей оценке на текущем DOM. Промах кэша или
    /// моста — не стабильно (широкая дорога, как до среза). `:has()` внутри
    /// самих аргументов отдельно не диффится: его флип проявляется в значении
    /// внешнего аргумента, а лишняя проверка в худшем случае даёт лишний корень.
    /// BUG-1800 срез 17 — ни один `:has()`-аргумент компаунда не перевернулся
    /// для `a` с прошлого флаша: каждый аргумент (прямой и вложенный в
    /// `:not()`/`:is()`/`:where()`/`:nth-child(… of …)`) сошёлся мостом с
    /// листовым и его запись в кэше — с мутационной эпохи `basis_epoch`
    /// (= `basis.touch_epoch`, конец прошлого флаша). Промах кэша или моста —
    /// не стабильно (широкая дорога, как до среза). `:has()` внутри самих
    /// аргументов отдельно не диффится: его флип проявляется в значении
    /// внешнего аргумента. `ctx.memo` — вердикты этой же root-set-сборки:
    /// повторный вопрос о той же паре (узел, rel) от другого изменения дельты
    /// получает тот же ответ, а не широкую дорогу поверх собственной записи дифа.
    fn has_args_stable(
        &self,
        doc: &Document,
        a: NodeId,
        compound: &CompoundRef<'_>,
        ctx: &mut HasDiffCtx<'_>,
    ) -> bool {
        let rev = self.sheet.stylesheet_ref().revision();
        let mut stable = true;
        for_each_has_arg(compound, false, &mut |rels, _| {
            if !stable {
                return;
            }
            for r in rels {
                let Some(sheet_r) = ctx.args.sheet_rel(r) else { stable = false; return };
                let mkey = (a.raw(), std::ptr::from_ref(sheet_r) as usize);
                if let Some(&unchanged) = ctx.memo.get(&mkey) {
                    if !unchanged {
                        stable = false;
                        return;
                    }
                    continue;
                }
                let fresh = crate::style::matching::forms::matches_relative(sheet_r, doc, a);
                let unchanged = has_cache::cached_prior(a, sheet_r, rev, ctx.basis_epoch) == Some(fresh);
                // Свежая оценка под текущей эпохой — «до»-значение следующего
                // флаша (см. has_cache::record_fresh): кэш прогревается с
                // первого флаша даже там, где каскад аргумент не оценивает.
                has_cache::record_fresh(a, sheet_r, fresh, rev, ctx.stamp_epoch);
                ctx.memo.insert(mkey, unchanged);
                if !unchanged {
                    stable = false;
                    return;
                }
            }
        });
        stable
    }

    fn has_reach_roots(
        &self,
        doc: &Document,
        node: NodeId,
        roots: &mut RestyleRoots,
        shallow_ok: bool,
        diff: Option<&mut HasDiffCtx<'_>>,
    ) {
        // BUG-1800 срез 17 — диф: корень ставится, только если значение
        // какого-то `:has()`-аргумента компаунда перевернулось с прошлого
        // флаша; без флипа поддерево кандидата не рестайлится вовсе. Контекст
        // (аргументы моста + эпохи + мемо) приходит только от flush-пути
        // (`touched.epoch`); анализаторы без трекера мутаций (контрактные
        // тесты, UI-путь) — широкая дорога.
        let mut diff = diff;
        let narrow = shallow_ok && self.attr_narrowing && !self.has_deps.unmodelled && !Self::has_reach_narrow_disabled();
        // Candidates the flip-question narrowing took over: (candidate, rule subject,
        // fanout). Their deep roots are inserted only if the enumeration gives back no
        // narrowing (the cap below).
        let mut narrowed: Vec<(NodeId, &HasSubject<'_>)> = Vec::new();
        let mut consider = |a: NodeId, sibling: bool| {
            for subject in &self.has_subjects {
                if (!sibling || subject.sibling_reach) && compound_could_match_after_attr_change(&subject.compound, doc, a, "") {
                    if let Some(ctx) = diff.as_mut()
                        && self.has_args_stable(doc, a, &subject.compound, ctx)
                    {
                        continue;
                    }
                    if subject.local && shallow_ok && self.attr_narrowing {
                        roots.shallow.insert(a);
                    } else if narrow {
                        narrowed.push((a, subject));
                    } else {
                        let r = if subject.fanout { doc.get(a).parent.unwrap_or(a) } else { a };
                        roots.deep.insert(r);
                    }
                }
            }
        };
        let mut cur = Some(node);
        while let Some(a) = cur {
            consider(a, false);
            let parent = doc.get(a).parent;
            if self.has_sibling_reach
                && let Some(p) = parent
            {
                for &sib in doc.get(p).children.iter().take_while(|&&c| c != a) {
                    consider(sib, true);
                }
            }
            cur = parent;
        }
        if !narrowed.is_empty() {
            // The elements a flip can restyle are the rule subjects' matches reachable
            // through the rest of the selector: under the candidate for a
            // descendant/child continuation, under its parent for `fanout` (a sibling
            // combinator follows the compound — the affected elements sit among the
            // candidate's following siblings). Enumerating under an outermost root with
            // the union subject index covers every nested candidate's share: a hit for a
            // lower candidate's subject lies under that lower candidate, hence under the
            // outermost one, and a hit that no flip can actually reach is a harmless
            // extra point root (the recompute answers it exactly).
            let mut enum_roots: Vec<NodeId> = Vec::new();
            let mut seen_roots = std::collections::HashSet::new();
            for &(a, subject) in &narrowed {
                let r = if subject.fanout { doc.get(a).parent.unwrap_or(a) } else { a };
                if seen_roots.insert(r) {
                    enum_roots.push(r);
                }
            }
            // An outermost root's scan answers every root inside it, so only roots with
            // no other root above them are scanned.
            let mut outermost: Vec<NodeId> = Vec::new();
            'roots: for &r in &enum_roots {
                for &other in &enum_roots {
                    if other != r {
                        let mut above = doc.get(r).parent;
                        while let Some(a) = above {
                            if a == other {
                                continue 'roots;
                            }
                            above = doc.get(a).parent;
                        }
                    }
                }
                outermost.push(r);
            }
            let enum_roots = outermost;
            let mut index = SubjectIndex::default();
            for (_, subject) in &narrowed {
                index.insert(&subject.subject);
            }
            let mut hits: Vec<NodeId> = Vec::new();
            let mut capped = false;
            for root in &enum_roots {
                let (mut scanned, mut root_hits) = (0usize, Vec::new());
                let mut stack = vec![*root];
                while let Some(id) = stack.pop() {
                    if let NodeData::Element { name, attrs } = &doc.get(id).data {
                        scanned += 1;
                        if index.could_match(doc, id, &name.local, attrs) {
                            root_hits.push(id);
                        }
                    }
                    stack.extend(doc.get(id).children.iter().copied());
                }
                // A narrowing that names about as many elements as the deep root it
                // replaces is no narrowing: fall back to the deep roots wholesale.
                if root_hits.len() * 2 >= scanned && scanned > 0 {
                    capped = true;
                    break;
                }
                hits.extend(root_hits);
            }
            if capped {
                for &(a, subject) in &narrowed {
                    roots.deep.insert(if subject.fanout { doc.get(a).parent.unwrap_or(a) } else { a });
                }
            } else {
                roots.point.extend(hits);
            }
        }
    }

    /// BUG-935 срез 60 — a change of the parent's child list can alter the style of something
    /// *below* `child`, through `child`'s own position or siblings (`li:first-child a`,
    /// `h2 + div p`). Decided structurally, over-approximating: every pseudo-class is taken as
    /// possible ([`compound_could_match_after_attr_change`]).
    ///
    /// BUG-935 срез 92: what lands in `roots` is no longer the child's whole subtree but the
    /// descendants that could match the subject of a selector the child can feed
    /// ([`StructureReader`]), as `point` roots — the child itself is recascaded by its shallow
    /// parent either way, and the rest of its subtree keeps the rules it matched. `beyond_ends`:
    /// the edit reaches the compounds that follow the position of any child (`:nth-child`, a
    /// sibling combinator, [`Self::structure_sensitive`]); `at_end`: it reaches the ones only an
    /// end of the list can flip ([`Self::structure_ends`]).
    fn add_structure_reach(
        &self,
        doc: &Document,
        child: NodeId,
        beyond_ends: bool,
        at_end: bool,
        skip_forward_only: bool,
        roots: &mut RestyleRoots,
    ) {
        /// More subjects than this and testing the subtree against each is no cheaper than recascading it.
        const MAX_SUBJECTS: usize = 4096;
        let mut subjects: Vec<&CompoundSelector> = Vec::new();
        for (wanted, readers) in [(beyond_ends, &self.structure_sensitive), (at_end, &self.structure_ends)] {
            if wanted {
                subjects.extend(
                    readers
                        .iter()
                        // PERF-POSITIONAL-NARROW: a single element edit at the very back of the
                        // list moves no existing child's forward index, so a forward-only
                        // positional compound keeps its match on them — skip it for that edit.
                        .filter(|r| !(skip_forward_only && r.forward_only))
                        .filter(|r| compound_could_match_after_attr_change(&r.compound, doc, child, ""))
                        .map(|r| &*r.subject),
                );
            }
        }
        if subjects.is_empty() {
            return;
        }
        if !self.attr_narrowing || self.ancestor_deps.unmodelled || subjects.len() > MAX_SUBJECTS || structure_reach_disabled() {
            roots.deep.insert(child);
            return;
        }
        let mut index = SubjectIndex::default();
        for subject in subjects {
            index.insert(subject);
        }
        let mut stack: Vec<NodeId> = doc.get(child).children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let n = doc.get(id);
            if let NodeData::Element { name, attrs } = &n.data {
                if index.could_match(doc, id, &name.local, attrs) {
                    roots.point.insert(id);
                }
                stack.extend(n.children.iter().rev().copied());
            }
        }
    }

    /// BUG-1211 — can a write of `attr` on `node` (`old`: its value before, when known) flip an
    /// `S` of some `:nth-child(… of S)` on `node`, and so move the position of its siblings,
    /// before and after it alike? Such a write takes the parent's whole subtree.
    pub fn attr_change_hits_nth_of(&self, doc: &Document, node: NodeId, attr: &str, old: Option<&str>) -> bool {
        if self.nth_of_sources.is_empty() {
            return false;
        }
        if !self.nth_of_sources.iter().any(|c| compound_could_match_after_attr_change(c, doc, node, attr)) {
            return false;
        }
        let deps = &self.nth_of_deps;
        let name = attr.to_ascii_lowercase();
        if deps.attrs.contains(&name) {
            return true;
        }
        let NodeData::Element { attrs, .. } = &doc.get(node).data else {
            return true;
        };
        let current = |wanted: &str| {
            attrs.iter().find(|a| a.name.local.eq_ignore_ascii_case(wanted)).map_or("", |a| a.value.as_str())
        };
        match (name.as_str(), old) {
            ("class", Some(old)) => deps.class_write_hits(old, current("class")),
            ("id", Some(old)) => deps.id_write_hits(old, current("id")),
            // `S` is decided by the attributes it names (checked above) and by `class`/`id` tokens.
            ("class" | "id", None) => true,
            _ => false,
        }
    }

    /// BUG-935 срез 68 — [`Self::attr_write_needs_fanout`] for a write whose old value may be
    /// known. A `class`/`id` write that moved only tokens no sibling-combinator selector
    /// mentions cannot flip any such selector's match on `node`, so it reaches no sibling
    /// (`.side + .card` is silent about a `loaded` class); the structural question is asked
    /// only when it could.
    pub fn attr_change_needs_fanout_from(&self, doc: &Document, node: NodeId, attr: &str, old: Option<&str>) -> bool {
        if self.conservative {
            return true;
        }
        if !self.attr_narrowing {
            return self.attr_change_needs_fanout(doc, node, attr);
        }
        if let (Some(old), NodeData::Element { attrs, .. }) = (old, &doc.get(node).data) {
            let current = |wanted: &str| {
                attrs.iter().find(|a| a.name.local.eq_ignore_ascii_case(wanted)).map_or("", |a| a.value.as_str())
            };
            let silent = if attr.eq_ignore_ascii_case("class") {
                !self.sibling_deps.class_write_hits(old, current("class"))
            } else if attr.eq_ignore_ascii_case("id") {
                !self.sibling_deps.id_write_hits(old, current("id"))
            } else {
                false
            };
            if silent {
                return false;
            }
        }
        self.attr_write_needs_fanout(doc, node, attr)
    }

    /// BUG-935 срез 68 — can a write to `node`'s `attr` change the style of anything
    /// *below* `node`, i.e. does some selector read it from an ancestor position?
    ///
    /// `old` is the attribute's value before the write when the caller knows it
    /// (`None` = unknown, never narrowed for `class`/`id`, whose changed tokens it is
    /// the value that names). Sound only for the attributes whose effect on a
    /// descendant is *entirely* a selector match — `class`, `id`, `style` (own
    /// declarations; descendants see them through inheritance, which the cascade's own
    /// style comparison catches), `data-*` and `aria-*`. `lang`, `dir`, `disabled`,
    /// `hidden`… reach descendants through pseudo-classes (`:lang()`, `:dir()`,
    /// `:disabled`) and stay on the deep path. Sibling reach is a separate question
    /// ([`Self::attr_change_needs_fanout`]) that the caller asks first.
    pub fn attr_change_stays_local(&self, doc: &Document, node: NodeId, attr: &str, old: Option<&str>) -> bool {
        let deps = &self.ancestor_deps;
        if !self.attr_narrowing || self.conservative || deps.unmodelled {
            return false;
        }
        let name = attr.to_ascii_lowercase();
        if deps.attrs.contains(&name) {
            return false;
        }
        let NodeData::Element { attrs, .. } = &doc.get(node).data else {
            return false;
        };
        let current = |wanted: &str| {
            attrs.iter().find(|a| a.name.local.eq_ignore_ascii_case(wanted)).map_or("", |a| a.value.as_str())
        };
        match name.as_str() {
            "class" => old.is_some_and(|old| !deps.class_write_hits(old, current("class"))),
            "id" => old.is_some_and(|old| !deps.id_write_hits(old, current("id"))),
            "style" => true,
            "href" => !deps.link_state && tag_is(doc, node, &["a", "area"]),
            // BUG-1794: `popover`/`inert` are the two attributes a popover-driven UI
            // (github.com's Primer menus) rewrites on its containers. Both are read on
            // the element they sit on — the UA `[popover]` rules, Lumen's own
            // `data-lumen-popover-open` state cache, the top-layer/inert machinery — and
            // nothing passes them to a descendant: no pseudo-class in
            // `pseudo_class_read_attr_names` reads them, and an `[popover] .x` /
            // `[inert] .x` selector lands in `deps.attrs` above and keeps the deep path.
            "popover" | "inert" => true,
            n => n.starts_with("data-") || n.starts_with("aria-") || resource_attr_is_inert(doc, node, n),
        }
    }

    /// BUG-935 срез 73 — the descendants of `node` whose style a write of `attr` on `node`
    /// can change, for a write that [`Self::attr_change_stays_local`] refused because
    /// some selector does read it from an ancestor position (`html.js .menu`).
    ///
    /// Such a selector styles only elements its *subject* compound matches. So the
    /// descendants a write can reach are those that match the subject compound of one of
    /// the selectors that read the written token — with every pseudo-class and
    /// pseudo-element in it taken as matching, which only widens the set. Everything else
    /// under `node` keeps the set of rules it matched, hence its style, as long as the
    /// style it inherits does not move (the cascade's own comparison of `node`'s style
    /// follows that). `None` — the write is not one this analysis models (`class` and
    /// `id` need the old value; `data-*`/`aria-*` go by name; `@scope` in the sheet), or
    /// the selectors that read it are too many to be worth indexing: the caller takes the
    /// deep path.
    pub fn affected_descendants(
        &self,
        doc: &Document,
        node: NodeId,
        attr: &str,
        old: Option<&str>,
    ) -> Option<Vec<NodeId>> {
        /// More selectors than this reading one token and the subtree walk below is no
        /// longer cheaper than recascading it.
        const MAX_READERS: usize = 4096;
        if !self.attr_narrowing || self.conservative || self.ancestor_deps.unmodelled {
            return None;
        }
        let NodeData::Element { attrs, .. } = &doc.get(node).data else {
            return None;
        };
        let name = attr.to_ascii_lowercase();
        let current = |wanted: &str| {
            attrs.iter().find(|a| a.name.local.eq_ignore_ascii_case(wanted)).map_or("", |a| a.value.as_str())
        };
        let table = self.readers.get_or_init(|| match &self.sheet {
            SheetRef::Borrowed(sheet) => ReaderTable::scan(sheet, CompoundRef::Borrowed),
            SheetRef::Shared(sheet) => ReaderTable::scan(sheet, CompoundRef::owned),
        });
        let mut subjects = SubjectIndex::default();
        let mut readers = 0usize;
        match name.as_str() {
            "class" => {
                let (old, new) = (old?, current("class"));
                let split = |v: &str| v.split_ascii_whitespace().map(str::to_ascii_lowercase).collect::<HashSet<_>>();
                let (before, after) = (split(old), split(new));
                for token in before.symmetric_difference(&after) {
                    add_readers(&mut subjects, &mut readers, table.classes.get(token));
                }
                add_readers(&mut subjects, &mut readers, table.attrs.get("class"));
                add_flipped_attr_readers(&mut subjects, &mut readers, table, "class", old, new);
            }
            "id" => {
                let (old, new) = (old?, current("id"));
                if old != new {
                    add_readers(&mut subjects, &mut readers, table.ids.get(&old.to_ascii_lowercase()));
                    add_readers(&mut subjects, &mut readers, table.ids.get(&new.to_ascii_lowercase()));
                }
                add_readers(&mut subjects, &mut readers, table.attrs.get("id"));
                add_flipped_attr_readers(&mut subjects, &mut readers, table, "id", old, new);
            }
            n if n.starts_with("data-") || n.starts_with("aria-") => {
                add_readers(&mut subjects, &mut readers, table.attrs.get(n));
            }
            _ => return None,
        }
        if readers > MAX_READERS {
            return None;
        }
        let mut out = Vec::new();
        let mut stack: Vec<NodeId> = doc.get(node).children.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let n = doc.get(id);
            if let NodeData::Element { name, attrs } = &n.data {
                if subjects.could_match(doc, id, &name.local, attrs) {
                    out.push(id);
                }
                stack.extend(n.children.iter().rev().copied());
            }
        }
        Some(out)
    }

    /// BUG-935 срез 68 — turns the attribute narrowing ([`Self::attr_change_stays_local`])
    /// on or off for this index; on by default.
    pub fn set_attr_narrowing(&mut self, on: bool) {
        self.attr_narrowing = on;
    }

    /// Number of sibling-reachable compounds the narrowing tests each changed
    /// node against. Exposed for the count-based regression gates.
    pub fn sibling_source_count(&self) -> usize {
        self.sibling_sources.len()
    }

    /// Can a write to `node`'s `attr` attribute change the computed style of
    /// anything *outside* `node`'s own subtree?
    ///
    /// Only through a compound that (a) is followed by a sibling combinator and
    /// (b) can match `node` itself. If no such compound exists, every rule the
    /// write can affect resolves inside `node`'s subtree, and the root-set needs
    /// `node` alone rather than its parent.
    pub fn attr_change_needs_fanout(&self, doc: &Document, node: NodeId, attr: &str) -> bool {
        if self.conservative {
            return true;
        }
        self.sibling_sources.iter().any(|c| compound_could_match_after_attr_change(c, doc, node, attr))
            && !(self.attr_narrowing && has_no_following_element_sibling(doc, node))
    }

    /// BUG-1800 срез 3 — [`Self::attr_change_needs_fanout`] for a *named*
    /// attribute write, answered per attribute: the write can reach a sibling
    /// only through a sibling-source compound a part of which the write can
    /// flip ([`compound_flip_possible_on_attr_change`]) — an `[attr]`
    /// selector, `class`/`id`, or a pseudo-class reading the attribute. The
    /// S68 test above (every pseudo-class possible) additionally demanded that
    /// the compound match the node *now*, which on a real sheet compounds like
    /// `img` or `.card` do regardless of the write — every `tabindex`/`width`/
    /// `height` write then took the following siblings and the parent's whole
    /// subtree, and ebay's lazy-loader recascaded a carousel per image
    /// (BUG-1800 срез 3). With narrowing off this is the S68 answer, so the
    /// A/B baseline keeps its old shape.
    pub fn attr_write_needs_fanout(&self, doc: &Document, node: NodeId, attr: &str) -> bool {
        if self.conservative {
            return true;
        }
        if !self.attr_narrowing {
            return self.attr_change_needs_fanout(doc, node, attr);
        }
        self.sibling_sources.iter().any(|c| compound_flip_possible_on_attr_change(c, doc, node, attr))
            && !has_no_following_element_sibling(doc, node)
    }

    /// PERF-INVALIDATION-S1 — the rules this flush's `changes` can flip, or `None` when the
    /// restricted cascade path is not licensed for this document/sheet pair.
    ///
    /// Indexes are built from the sheet this index was created for and are therefore only
    /// valid for the same stylesheet revision: a caller that accepted a changed sheet
    /// ([`crate::style::restyle_roots_for_rule_changes`]) must take the wide road. Shadow-tree
    /// sheets are not scanned, so a document with an author shadow root stays wide, exactly
    /// like [`Self::is_conservative`].
    pub fn invalidated_rules(
        &self,
        doc: &Document,
        changes: &[(NodeId, NodeChange<'_>)],
        hover: bool,
        focus: bool,
    ) -> Option<super::invalidation::InvalidatedRules> {
        if self.has_in_shadow_doc {
            return None;
        }
        let (index, sheet) = match &self.sheet {
            SheetRef::Borrowed(sheet) => {
                (self.invalidation.get_or_init(|| super::invalidation::InvalidationIndex::build(sheet)), &**sheet)
            }
            SheetRef::Shared(sheet) => (
                self.invalidation.get_or_init(|| super::invalidation::InvalidationIndex::build(sheet.as_ref())),
                sheet.as_ref(),
            ),
        };
        index.invalidated(doc, sheet, changes, hover, focus)
    }
}

/// BUG-935 срез 83 — the element siblings after `node`: what a sibling combinator (`+`, `~`)
/// written on `node` can restyle ([`has_no_following_element_sibling`] is the empty case).
fn following_elements(doc: &Document, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
    let siblings = doc.get(node).parent.map_or(&[][..], |p| doc.get(p).children.as_slice());
    siblings
        .iter()
        .copied()
        .skip_while(move |&c| c != node)
        .skip(1)
        .filter(|&c| matches!(doc.get(c).data, NodeData::Element { .. }))
}

/// BUG-935 срез 82 — a sibling combinator (`+`, `~`) reaches *following elements* only, so a
/// node with none has nothing to fan out to: `<html>` beside its doctype and comments,
/// `<body>` after `<head>`, the last item of a list, a wrapper holding one child and some text.
/// What reads a later sibling from an earlier one (`:has(+ x)`) is
/// [`NodeRestyleIndex::has_reach_roots`]'s business, not the fanout's.
fn has_no_following_element_sibling(doc: &Document, node: NodeId) -> bool {
    let Some(parent) = doc.get(node).parent else { return true };
    !doc
        .get(parent)
        .children
        .iter()
        .skip_while(|&&c| c != node)
        .skip(1)
        .any(|&c| matches!(doc.get(c).data, NodeData::Element { .. }))
}

/// BUG-341 S17 — builds the [`NodeRestyleIndex`] for one layout pass.
///
/// Costs one scan of the sheet's selectors (the same shape as
/// [`restyle_state_index`]), then one structural match per changed node per
/// sibling-reachable compound.
pub fn restyle_node_index<'a>(doc: &Document, sheet: &'a Stylesheet) -> NodeRestyleIndex<'a> {
    build_node_index(doc, sheet, SheetRef::Borrowed(sheet), CompoundRef::Borrowed)
}

/// BUG-935 срез 74 — [`restyle_node_index`] over a shared sheet: the index holds the `Arc`
/// instead of a borrow, so a caller can keep it for as long as the sheet's revision stays
/// the same (`doc` matters only through whether it has an author shadow root).
pub fn restyle_node_index_shared(doc: &Document, sheet: &Arc<Stylesheet>) -> NodeRestyleIndex<'static> {
    build_node_index(doc, sheet, SheetRef::Shared(Arc::clone(sheet)), CompoundRef::owned)
}

/// Where [`NodeRestyleIndex`] reads its sheet from when it needs to scan it again.
enum SheetRef<'a> {
    Borrowed(&'a Stylesheet),
    Shared(Arc<Stylesheet>),
}

impl SheetRef<'_> {
    /// The sheet this reference holds (для моста и ключа кэша дифа `:has()`).
    fn stylesheet_ref(&self) -> &Stylesheet {
        match self {
            SheetRef::Borrowed(sheet) => sheet,
            SheetRef::Shared(sheet) => sheet,
        }
    }
}

/// A compound of the sheet an index was built for: borrowed from it, or — for an index that has
/// to outlive any borrow of the sheet — a copy.
enum CompoundRef<'a> {
    Borrowed(&'a CompoundSelector),
    Owned(Box<CompoundSelector>),
}

impl CompoundRef<'_> {
    fn owned(compound: &CompoundSelector) -> CompoundRef<'static> {
        CompoundRef::Owned(Box::new(compound.clone()))
    }
}

impl std::ops::Deref for CompoundRef<'_> {
    type Target = CompoundSelector;

    fn deref(&self) -> &CompoundSelector {
        match self {
            CompoundRef::Borrowed(c) => c,
            CompoundRef::Owned(c) => c,
        }
    }
}

fn build_node_index<'a, 's>(
    doc: &Document,
    sheet: &'s Stylesheet,
    sheet_ref: SheetRef<'a>,
    wrap: impl Fn(&'s CompoundSelector) -> CompoundRef<'a>,
) -> NodeRestyleIndex<'a> {
    let has_in_shadow_doc = document_has_shadow_roots(doc);
    let mut conservative = has_in_shadow_doc;
    let mut has_dependent = false;
    let mut has_sibling_reach = false;
    let mut sibling_sources: Vec<&CompoundSelector> = Vec::new();
    let mut has_subjects: Vec<(&CompoundSelector, bool, bool, bool, &CompoundSelector)> = Vec::new();
    let mut structure_sensitive: Vec<(&CompoundSelector, &CompoundSelector, bool)> = Vec::new();
    let mut structure_ends: Vec<(&CompoundSelector, &CompoundSelector, bool)> = Vec::new();
    let mut ancestor_deps =
        AncestorDeps { unmodelled: !sheet.scope_rules.is_empty(), keep_attr_sels: true, ..AncestorDeps::default() };
    let mut sibling_deps = AncestorDeps::default();
    let mut nth_of_sources: Vec<&CompoundSelector> = Vec::new();
    let mut nth_of_deps = AncestorDeps { keep_attr_sels: true, ..AncestorDeps::default() };
    let mut has_deps =
        AncestorDeps { unmodelled: !sheet.scope_rules.is_empty(), keep_attr_sels: true, ..AncestorDeps::default() };
    for rules in stylesheet_rule_groups(sheet) {
        for rule in rules {
            for selector in &rule.selectors {
                ancestor_deps.collect_selector(selector);
                sibling_deps.collect_sibling_reach(selector);
                if complex_selector_has_any_has(selector) {
                    has_dependent = true;
                    has_sibling_reach |= complex_has_sibling_reach(selector);
                    collect_has_subjects(selector, &mut has_subjects);
                    for_each_has_arg_in_complex(selector, false, &mut |rels, _| {
                        for r in rels {
                            has_deps.collect_complex(&r.selector, false);
                        }
                    });
                }
                if complex_selector_has_nth_of(selector) {
                    let before = nth_of_sources.len();
                    if collect_nth_of_sources(selector, &mut nth_of_sources) {
                        for compound in &nth_of_sources[before..] {
                            for part in &compound.parts {
                                match part {
                                    SimpleSelector::Class(c) => {
                                        nth_of_deps.classes.insert(c.to_ascii_lowercase());
                                    }
                                    SimpleSelector::Id(i) => {
                                        nth_of_deps.ids.insert(i.to_ascii_lowercase());
                                    }
                                    SimpleSelector::Attribute(a) => {
                                        if a.name.eq_ignore_ascii_case("class") || a.name.eq_ignore_ascii_case("id") {
                                            nth_of_deps.attr_sels.push(a.clone());
                                        } else {
                                            nth_of_deps.attrs.insert(a.name.to_ascii_lowercase());
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    } else {
                        conservative = true;
                    }
                }
                collect_sibling_source_compounds(selector, &mut sibling_sources);
                collect_structure_sensitive_compounds(selector, &mut structure_sensitive, &mut structure_ends);
            }
        }
    }
    NodeRestyleIndex {
        sheet: sheet_ref,
        readers: std::cell::OnceCell::new(),
        sibling_sources: sibling_sources.into_iter().map(&wrap).collect(),
        conservative,
        nth_of_sources: nth_of_sources.into_iter().map(&wrap).collect(),
        nth_of_deps,
        has_dependent,
        has_subjects: has_subjects
            .into_iter()
            .map(|(compound, fanout, sibling_reach, local, subject)| HasSubject {
                compound: wrap(compound),
                subject: wrap(subject),
                fanout,
                sibling_reach,
                local,
            })
            .collect(),
        has_sibling_reach,
        has_deps,
        has_in_shadow_doc,
        structure_sensitive: structure_sensitive
            .into_iter()
            .map(|(compound, subject, forward_only)| StructureReader { compound: wrap(compound), subject: wrap(subject), forward_only })
            .collect(),
        structure_ends: structure_ends
            .into_iter()
            .map(|(compound, subject, forward_only)| StructureReader { compound: wrap(compound), subject: wrap(subject), forward_only })
            .collect(),
        ancestor_deps,
        sibling_deps,
        attr_narrowing: true,
        invalidation: std::cell::OnceCell::new(),
    }
}
