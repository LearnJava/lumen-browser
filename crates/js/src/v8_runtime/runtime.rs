//! Публичная ручка рантайма: [`V8JsRuntime`], её `impl`-блоки и `impl Drop`.
//!
//! Выделено из `v8_runtime.rs` батчем SPLIT-JS7 без изменений поведения.
//! Объявление структуры едет вместе со своими `impl` (прецедент
//! `enum PageSource`/`impl PageSource`, батчи SH-3a/SH-3b): поля приватны, а
//! приватное поле видно только в своём модуле и его потомках.

use super::*;
use super::install::{AdoptedStylesheets, ConstructedStylesheets};

// ── Public handle ─────────────────────────────────────────────────────────────

/// Per-node snapshot of resolved CSS custom properties: node id → the map of
/// `--name` → computed value that node declares or inherits.
///
/// The inner map is shared behind an `Arc` because custom properties inherit —
/// one `:root` declaration is one allocation for every node under it (BUG-732).
/// Produced by `lumen_layout::collect_custom_properties`, consumed by
/// [`V8JsRuntime::update_custom_properties`].
pub type CustomPropertySnapshot = HashMap<u32, Arc<HashMap<String, String>>>;

/// CSSOM-6 (BUG-490): computed CSS styles per `(node, pseudo-element name)` —
/// see [`V8JsRuntime::pseudo_computed_styles`].
pub type PseudoComputedStyles = lumen_layout::PseudoComputedStyles;

/// V8-backed JS runtime implementing [`JsRuntime`].
///
/// The isolate lives on a dedicated thread; methods block until the dispatched
/// job completes. Cheap to clone via `Arc` if shared access is needed (but
/// callers typically hold one runtime per tab).
pub struct V8JsRuntime {
    /// Channel to the JS thread.
    pub(super) cmd_tx: SyncSender<V8Command>,
    /// Join handle taken in `Drop` after sending `Shutdown`.
    pub(super) js_thread: Option<JoinHandle<()>>,
    /// COMPAT-HANG: учёт долгих задач этого рантайма (читает оболочка).
    pub(super) stall: lumen_core::script_stall::StallHandle,
    /// Число активных peer-ожиданий (`run_peer`) на JS-потоке этого рантайма.
    /// Пока >0, поток заблокирован в чужом вызове, но pump в `recv_peer`
    /// обслуживает его `RunPeer`-команды реентерабельно — `peer_busy()`
    /// поэтому отвечает `false`: отказ был бы ложным «пир занят».
    pub(super) serving: Arc<AtomicUsize>,
    /// Navigation request written by JS via `location.href=`, `location.assign()` etc.
    /// Captured inside `install_dom`; read by [`Self::take_navigate_request`].
    pub(super) nav_out: Arc<Mutex<Option<crate::dom::NavigateRequest>>>,
    /// Next timer wakeup deadline as Unix epoch ms (set by `_lumen_request_wakeup`).
    /// `take_timer_wakeup` atomically clears after reading.
    pub(super) timer_wakeup: Arc<Mutex<Option<f64>>>,
    /// Set to `true` by any DOM-mutating JS binding. Cleared by `take_dom_dirty`.
    pub(super) dom_dirty: Arc<AtomicBool>,
    /// BUG-935 S34: sibling of [`Self::dom_dirty`] set at every same call site,
    /// but consumed only by [`super::style_flush::FlushHandles::maybe_flush`]'s
    /// gate — cleared there at the end of a successful flush instead of by the
    /// scheduler's `take_dom_dirty`/`take_dom_dirty_lockfree`. Splitting the two
    /// stops a same-tick accessor flush (CSSOM-4) from silently eating the
    /// scheduler's "DOM mutated" signal, which used to make one shared
    /// `dom_dirty` re-run a full off-thread layout on every observed target of
    /// an `IntersectionObserver`/`ResizeObserver` sweep instead of once per
    /// script turn (see `BUG-935` S33's `deliver_layout_observers`
    /// finding).
    pub(super) flush_stale: Arc<AtomicBool>,
    /// BUG-341 S7: nodes touched by a tracked DOM-mutation primitive since the
    /// last [`Self::take_dom_touched`] call, plus the `unattributed` fallback
    /// flag. See [`DomTouched`].
    pub(super) dom_touched: Arc<Mutex<DomTouched>>,
    /// Set to `true` when JS calls `requestAnimationFrame(fn)`.
    pub(super) raf_pending: Arc<AtomicBool>,
    /// Layout bounding rects updated after each relayout by the shell.
    /// Maps `NodeId` index (u32) → `[x, y, width, height]` in viewport-relative CSS px.
    pub(super) layout_rects: Arc<Mutex<HashMap<u32, [f32; 4]>>>,
    /// Per-fragment client rects (BUG-1007) backing `getClientRects()`/
    /// `getBoxQuads()` — updated alongside [`Self::layout_rects`], same tree,
    /// same coordinate frame, same cadence, but one `Vec` entry per CSS
    /// fragment (visual line for a multi-line inline element) instead of
    /// [`Self::layout_rects`]'s single union rect.
    pub(super) client_rects: Arc<Mutex<HashMap<u32, Vec<[f32; 4]>>>>,
    /// BUG-1468: static geometry of `position: sticky` boxes inside scroll containers,
    /// backing the read-time stuck shift of `getBoundingClientRect`/`getClientRects`/
    /// `getBoxQuads`. Updated alongside [`Self::layout_rects`] (the scroll offsets are
    /// read live from [`Self::scroll_states`], so this map stays scroll-independent).
    pub(super) sticky_geoms: Arc<Mutex<HashMap<u32, lumen_layout::StickyGeom>>>,
    /// `LayoutBox` tree snapshot for `document.elementFromPoint`/`elementsFromPoint`
    /// (CSSOM View §3, BUG-464/BUG-477), updated after each relayout by the shell
    /// alongside [`Self::layout_rects`] — same tree, same coordinate frame, same
    /// cadence, so a hit test agrees with whatever `getBoundingClientRect` already
    /// reports for the same point. `Arc` avoids cloning the whole tree per lookup;
    /// `None` before the first layout.
    pub(super) hit_test_tree: Arc<Mutex<Option<Arc<lumen_layout::LayoutBox>>>>,
    /// BUG-1798: the same-tick flush handles `install_dom` built for the
    /// document it last installed, read back after its `self.run` install block
    /// (where the local lives) to hand
    /// [`crate::canvas2d::install_canvas2d_bindings_v8`] the handles
    /// `drawElementImage` needs — the same per-install lifetime the re-run of
    /// `install_dom` gives every other native's captured handles.
    /// `None` until the first `install_dom`.
    pub(super) page_flush_handles: Mutex<Option<style_flush::FlushHandles>>,
    /// Current viewport size `[width, height]` in CSS px.
    pub(super) viewport_size: Arc<Mutex<[f32; 2]>>,
    /// Current page zoom factor (Ctrl+=/Ctrl+-/Ctrl+0 in the shell). 1.0 = no
    /// zoom. GAP-VVPORT срез 3: no longer backs `visualViewport.scale` — full
    /// page zoom reflows the layout viewport the same way it reflows the
    /// visual viewport (real desktop "page zoom", not pinch-zoom), so the two
    /// stay equal under it and it carries no visual/layout ratio.
    pub(super) zoom_factor: Arc<Mutex<f32>>,
    /// `<meta name=viewport initial-scale>` of the current document (1.0 when
    /// absent), backing `window.visualViewport.scale`/`width`/`height`
    /// (GAP-VVPORT срез 3). Unlike `zoom_factor`, this does NOT feed the real
    /// box-layout viewport (`Lumen::relayout_viewport`) — it is the ratio
    /// between the layout viewport and the (currently un-panned, since the
    /// engine has no pinch-zoom/touch input) visual viewport.
    pub(super) meta_viewport_scale: Arc<Mutex<f32>>,
    /// Lazy image load requests queued by `_lumen_request_lazy_image_load` from JS.
    pub(super) lazy_img_requests: Arc<Mutex<Vec<(u32, String)>>>,
    /// Scroll state per scroll-container node, updated after each relayout.
    pub(super) scroll_states: Arc<Mutex<HashMap<u32, [f32; 4]>>>,
    /// CSS Overflow L5 §3.2: per-direction scrollability edges per
    /// scroll-container node (`NodeId::raw()` → [`lumen_layout::EdgeFlags`]),
    /// computed from the previous flush's finished tree — feeds
    /// `::scroll-button():enabled`/`:disabled` through `ScrollHints::edges`.
    pub(super) scroll_button_edges: Arc<Mutex<HashMap<u32, lumen_layout::EdgeFlags>>>,
    /// CSS Overflow L5 §3.1.7: `::scroll-marker` target → relation to the
    /// active marker of its group (`NodeId::raw()` → `MARKER_*`), computed
    /// from the previous flush's finished tree — feeds `:target-current`/
    /// `:target-before`/`:target-after` through `ScrollHints::markers`.
    /// The explicit current-target map ([`Self::shell_marker_targets`])
    /// is applied when the relations are resolved each flush.
    pub(super) scroll_marker_states: Arc<Mutex<HashMap<u32, u8>>>,
    /// CSS Overflow L5 §3.1.2: anchor scroll-marker relations
    /// (`scroll-target-group: auto` `<a>` → `:target-*`) of the previous
    /// flush's tree — feeds `ScrollHints::anchor_markers`; twin of
    /// [`Self::scroll_marker_states`].
    pub(super) scroll_anchor_marker_states: Arc<Mutex<HashMap<u32, u8>>>,
    /// CSS Overflow L5 §3.1.7/§2.1: the shell's explicit current scroll
    /// target map (`container NodeId::raw()` → `target NodeId::raw()`) —
    /// pushed via `notify_scroll_marker_targets` on every mutation and every
    /// relayout commit. Each flush resolves `::scroll-marker` `:target-*`
    /// relations itself over its fresh tree
    /// ([`lumen_layout::scroll_marker_relations`]), so same-tick
    /// `getComputedStyle` sees activations and scroll clears without a
    /// one-flush lag.
    pub(super) shell_marker_targets: Arc<Mutex<HashMap<u32, u32>>>,
    /// CSS Overflow L5 §3.1.8 «eventual scroll position»: конечная позиция
    /// каждого smooth-scroll, который шим сейчас анимирует
    /// (`container NodeId::raw()` → `(tx, ty)`). Шим присылает карту целиком
    /// при каждом изменении (`_lumen_smooth_targets`); пустая — анимаций нет.
    /// Шелл подмешивает её в `scroll_offsets` при подсчёте
    /// `scroll_marker_relations`, чтобы `:target-current` отражал позицию,
    /// к которой докрутится скролл, а не промежуточный кадр анимации.
    pub(super) smooth_scroll_targets: Arc<Mutex<HashMap<u32, (f32, f32)>>>,
    /// CSS Anchor Positioning L1 §4.3: the scroll containers each anchor-positioned box follows
    /// (`NodeId::index()` → `(NodeId::raw(), follows x, follows y)` list), refreshed by every flush. Their current offsets
    /// (from [`Self::scroll_states`]) shift the box's `getBoundingClientRect`.
    pub(super) anchor_scrollers: Arc<Mutex<lumen_layout::AnchorScrollers>>,
    /// Pending scroll requests queued by JS via `_lumen_request_scroll`.
    pub(super) pending_scrolls: Arc<Mutex<Vec<(u32, f32, f32)>>>,
    /// Pending page-level scroll requests from JS `window.scrollTo/scrollBy`.
    pub(super) pending_page_scrolls: Arc<Mutex<Vec<(f32, bool)>>>,
    /// Current page scroll Y exposed to JS `window.scrollY` / `window.pageYOffset`.
    pub(super) page_scroll_y: Arc<Mutex<f32>>,
    /// Horizontal twin of [`Self::page_scroll_y`] plus the not-yet-drained
    /// instant `window.scrollTo` x request (SMOOTH-SCROLL).
    pub(super) page_scroll_x: Arc<Mutex<super::install::PageScrollX>>,
    /// BUG-822: `true` when the page moved on a rendering update whose scroll
    /// sequence was still in flight, so a `scrollend` is still owed once it
    /// settles. Lives next to [`Self::page_scroll_y`] for the same reason it
    /// does — the debt belongs to the document, not to the shell.
    pub(super) page_scroll_end_pending: Arc<Mutex<bool>>,
    /// Computed CSS styles per node, updated after each relayout by the shell.
    pub(super) computed_styles: Arc<Mutex<HashMap<u32, lumen_layout::StyleMap>>>,
    /// CSSOM-6 (BUG-490): computed CSS styles per `(node, pseudo-element name)`
    /// (`"before"`/`"after"`/`"first-line"`/`"first-letter"`), updated alongside
    /// [`Self::computed_styles`] — backs `getComputedStyle(el, pseudoElt)`'s
    /// second argument, which used to be silently ignored. See
    /// `lumen_layout::collect_pseudo_computed_styles` for the used-`display`
    /// override this snapshot already carries.
    pub(super) pseudo_computed_styles: Arc<Mutex<PseudoComputedStyles>>,
    /// Resolved CSS custom properties per node (keys carry their `--` prefix),
    /// updated after each relayout by the shell alongside [`Self::computed_styles`].
    /// Kept in a separate map behind an `Arc` because custom properties inherit:
    /// every node under a `:root`-declared set shares one allocation instead of
    /// carrying its own copy of every variable (BUG-732).
    pub(super) custom_properties: Arc<Mutex<CustomPropertySnapshot>>,
    /// Per-`<style>`/`<link rel=stylesheet>` node registry (CSSOM-1 срез 3),
    /// updated alongside [`Self::computed_styles`] — see
    /// `docs/tasks/p1-cssom-1-stylesheets.md`. Backs `document.styleSheets`/
    /// `element.sheet`/`CSSStyleSheet.cssRules`.
    pub(super) stylesheet_nodes: Arc<Mutex<Vec<lumen_css_parser::StylesheetNodeEntry>>>,
    /// CSSOM-5 срез 1 (BUG-897): JS-constructed stylesheets (`new
    /// CSSStyleSheet()`), addressed by construction-order index — see
    /// `install::constructed_stylesheets` for why this is a registry of its
    /// own rather than a `stylesheet_nodes` entry (no owning DOM node).
    pub(super) constructed_stylesheets: ConstructedStylesheets,
    /// CSSOM-5 срез 1: `document.adoptedStyleSheets`/`shadowRoot.
    /// adoptedStyleSheets` — ordered lists of `constructed_stylesheets`
    /// indices, keyed by an opaque scope id the JS side chooses (a sentinel
    /// for the document, a shadow root's own node id for its own list — see
    /// `install::constructed_stylesheets`'s module doc comment).
    pub(super) adopted_stylesheets: AdoptedStylesheets,
    /// BUG-935 S43: `true` once the page has called any of
    /// `getComputedStyle(el, pseudoElt)`/`computedStyleMap()`'s pseudo-element
    /// path — set by the two `_lumen_get_computed_style_pseudo*` natives, read
    /// by the embedder before it bothers collecting
    /// [`Self::pseudo_computed_styles`] at all (`lumen_layout::
    /// collect_pseudo_computed_styles`, S37's measured second-largest
    /// `apply_relayout_result` cost). S42's consumer audit found no
    /// non-`maybe_flush`-gated reader of this cache (unlike `computed_styles`,
    /// whose `_lumen_request_scroll` reader made the same gate unsafe there),
    /// so skipping the collector while this stays `false` cannot serve a
    /// stale/empty answer to anything.
    pub(super) pseudo_styles_needed: Arc<AtomicBool>,
    /// BUG-935 S45: mirrors [`super::style_flush::FlushHandles::pseudo_styles_collected`].
    pub(super) pseudo_styles_collected: Arc<AtomicBool>,
    /// BUG-935 S43: sibling of [`Self::pseudo_styles_needed`] for
    /// [`Self::custom_properties`], set by `_lumen_get_custom_property` and
    /// `_lumen_get_computed_style_entries` (the `computedStyleMap()` iteration
    /// source, which merges custom properties into its answer).
    pub(super) custom_props_needed: Arc<AtomicBool>,
    /// BUG-935 S45: mirrors [`super::style_flush::FlushHandles::custom_props_collected`].
    pub(super) custom_props_collected: Arc<AtomicBool>,
    /// BUG-935 S44: sibling of [`Self::pseudo_styles_needed`] for
    /// [`Self::computed_styles`] itself. S42's consumer audit found one
    /// non-`getComputedStyle`-family reader — `_lumen_request_scroll`
    /// (overflow-clip check, BUG-975) — so that native also sets this flag
    /// alongside `_lumen_get_computed_style`/`_lumen_get_computed_style_entries`;
    /// with that reader covered, the same skip-while-unread gate S43 applied
    /// to the other two caches is safe here too.
    pub(super) computed_styles_needed: Arc<AtomicBool>,
    /// BUG-935 S44: mirrors [`super::style_flush::FlushHandles::computed_styles_collected`].
    pub(super) computed_styles_collected: Arc<AtomicBool>,
    /// BUG-935 срез 58: mirrors [`super::style_flush::FlushHandles::incremental_flushes`].
    pub(super) incremental_flushes: Arc<AtomicU64>,
    /// BUG-935 срез 59: mirrors [`super::style_flush::FlushHandles::style_entries_kept`].
    pub(super) style_entries_kept: Arc<AtomicU64>,
    /// BUG-935 срез 59: mirrors [`super::style_flush::FlushHandles::style_skip_off`].
    pub(super) style_skip_off: Arc<AtomicBool>,
    /// BUG-935 срез 60: mirrors [`super::style_flush::FlushHandles::shallow_roots_used`].
    pub(super) shallow_roots_used: Arc<AtomicU64>,
    /// BUG-935 срез 60: mirrors [`super::style_flush::FlushHandles::shallow_roots_off`].
    pub(super) shallow_roots_off: Arc<AtomicBool>,
    /// BUG-935 срез 64: mirrors [`super::style_flush::FlushHandles::sheet_delta_used`].
    pub(super) sheet_delta_used: Arc<AtomicU64>,
    /// BUG-935 срез 64: mirrors [`super::style_flush::FlushHandles::sheet_delta_off`].
    pub(super) sheet_delta_off: Arc<AtomicBool>,
    /// BUG-935 срез 70: mirrors [`super::style_flush::FlushHandles::scope_prune_off`].
    pub(super) scope_prune_off: Arc<AtomicBool>,
    /// BUG-935 срез 70: mirrors [`super::style_flush::FlushHandles::scope_pruned`].
    pub(super) scope_pruned: Arc<AtomicU64>,
    /// BUG-935 срез 78: mirrors [`super::style_flush::FlushHandles::released_evict_off`].
    pub(super) released_evict_off: Arc<AtomicBool>,
    /// BUG-935 срез 77: mirrors [`super::style_flush::FlushHandles::scroll_rollup_off`].
    pub(super) scroll_rollup_off: Arc<AtomicBool>,
    /// BUG-935 срез 77: mirrors [`super::style_flush::FlushHandles::scroll_rollup_served`].
    pub(super) scroll_rollup_served: Arc<AtomicU64>,
    /// BUG-935 срез 77: mirrors [`super::style_flush::FlushHandles::scroll_rollup_walked`].
    pub(super) scroll_rollup_walked: Arc<AtomicU64>,
    /// BUG-935 срез 74: mirrors [`super::style_flush::FlushHandles::node_index_builds`].
    pub(super) node_index_builds: Arc<AtomicU64>,
    /// GAP-HLHITTEST: per-text-node fragment geometry backing
    /// `CSS.highlights.highlightsFromPoint()` — see
    /// [`super::style_flush::FlushHandles::text_frag_rects`]. Filled only by
    /// the same-tick flush, never pushed by the embedder.
    pub(super) text_frag_rects: Arc<Mutex<HashMap<u32, Vec<lumen_layout::TextFragRect>>>>,
    /// GAP-HLHITTEST: mirrors [`super::style_flush::FlushHandles::text_frags_needed`].
    pub(super) text_frags_needed: Arc<AtomicBool>,
    /// GAP-HLHITTEST: mirrors [`super::style_flush::FlushHandles::text_frags_collected`];
    /// cleared by [`Self::update_client_rects`] so fresh embedder geometry
    /// forces the next reader through a real flush.
    pub(super) text_frags_collected: Arc<AtomicBool>,
    /// CSSOM-11: mirrors [`super::style_flush::FlushHandles::pseudo_rects`].
    pub(super) pseudo_rects: Arc<Mutex<HashMap<(u32, String), lumen_layout::PseudoGeometry>>>,
    /// CSSOM-11: mirrors [`super::style_flush::FlushHandles::pseudo_rects_needed`].
    pub(super) pseudo_rects_needed: Arc<AtomicBool>,
    /// CSSOM-11: mirrors [`super::style_flush::FlushHandles::pseudo_rects_collected`]; cleared by
    /// [`Self::update_client_rects`].
    pub(super) pseudo_rects_collected: Arc<AtomicBool>,
    /// BUG-1202: mirrors [`super::style_flush::FlushHandles::hit_tree_stale`].
    pub(super) hit_tree_stale: Arc<AtomicBool>,
    /// CSSOM-4/BUG-493: the page's current stylesheet, pushed by the embedder
    /// via [`Self::update_stylesheet`] so a same-tick `getComputedStyle`/
    /// geometry read can force a synchronous flush (see
    /// [`crate::v8_runtime::FlushHandles`]) instead of answering from a
    /// snapshot pushed only after the whole script/turn finishes. `None`
    /// until the first push — natives then behave exactly as before this
    /// field existed.
    pub(super) flush_stylesheet: Arc<Mutex<Option<Arc<lumen_css_parser::Stylesheet>>>>,
    /// BUG-1306: page's loaded `@font-face` web fonts, pushed by the shell so
    /// the same-tick flush measures with the real faces. Mirrors
    /// [`Self::flush_stylesheet`]'s shape; empty until the shell pushes a font.
    pub(super) web_fonts: Arc<Mutex<Vec<lumen_paint::WebFontFace>>>,
    /// CSSOM-4/BUG-493: `true` until the first synchronous flush succeeds.
    /// Lets the very first style/geometry read of a page force one even
    /// though [`Self::dom_dirty`] — set only by a JS mutation — is still
    /// `false` at that point (the "static markup + parse-time `<script>`"
    /// shape BUG-493 documents as its dominant symptom). After the first
    /// success, `dom_dirty` alone (peeked, never cleared by the flush) gates
    /// every later one.
    pub(super) style_never_flushed: Arc<AtomicBool>,
    /// CSSOM-8 вариант C: every CSSOM write against an owned sheet since the
    /// last successful same-tick flush, tagged with its owner node — see
    /// [`super::style_flush::CssomDeltaLog`]. Replayed onto a throwaway clone
    /// of [`Self::flush_stylesheet`] by
    /// [`super::style_flush::FlushHandles::cssom_patched_sheet`] rather than
    /// ever written back into the page's own CSS text.
    pub(super) cssom_deltas: super::style_flush::CssomDeltaLog,
    /// CSSOM-8 вариант C: `true` when [`Self::cssom_deltas`] grew since the
    /// last successful flush — see [`super::style_flush::FlushHandles::cssom_dirty`].
    pub(super) cssom_dirty: Arc<AtomicBool>,
    /// BUG-493: поколение журнала [`Self::cssom_deltas`] — см.
    /// [`super::sheet_sync::SheetSync::epoch`]. Шелл сверяет его на каждом
    /// релейауте ([`Self::cssom_epoch`]), чтобы донести правку `insertRule`
    /// до каскада, по которому рисует.
    pub(super) cssom_epoch: Arc<std::sync::atomic::AtomicU64>,
    /// BUG-493: `DomTouched::epoch` последней сверки реестра листов с DOM —
    /// см. [`super::sheet_sync::SheetSync::synced`].
    pub(super) sheet_synced: Arc<Mutex<Option<u64>>>,
    /// BUG-493: узлы реестра из теневых деревьев — см.
    /// [`super::sheet_sync::SheetSync::shadow_owned`].
    pub(super) shadow_sheet_owners: Arc<Mutex<HashSet<u32>>>,
    /// BUG-493: см. [`super::sheet_sync::SheetSync::pristine`].
    pub(super) patched_pristine: super::sheet_sync::PristineCascade,
    /// BUG-493: ручки сверки реестра, собранные в `install_dom` (им нужен
    /// документ). `None` до установки DOM — тогда [`Self::patch_cascade`]
    /// ничего не накладывает.
    pub(super) sheet_sync: Arc<Mutex<Option<super::sheet_sync::SheetSync>>>,
    /// Pending popup window requests queued by JS `window.open()`.
    pub(super) window_open_requests: Arc<Mutex<Vec<crate::dom::PopupRequest>>>,
    /// PRISM-21: origins whose `autoplay` start the site-permission gate
    /// blocked; the shell drains these to open `#autoplayBar`.
    pub(super) autoplay_blocks: Arc<Mutex<Vec<String>>>,
    /// Console messages queued by `console.log/warn/error` calls in JS.
    pub(super) console_messages: Arc<Mutex<Vec<(u8, String)>>>,
    /// `history.pushState` / `history.replaceState` URL-update notifications.
    pub(super) pending_history_url_updates: Arc<Mutex<Vec<crate::dom::HistoryUrlUpdate>>>,
    /// FONTLOAD-6 (BUG-467): bytes of a script-constructed `FontFace` that
    /// finished validating (`.load()`) while a member of some `FontFaceSet`.
    /// Pushed by `_lumen_register_scripted_font_face`; drained once per frame
    /// by the shell (`about_to_wait.rs`) into `page_font_registry`, the same
    /// registry a background CSS `@font-face` fetch feeds via
    /// `LoadEvent::FontLoaded`. Tuple, not a dedicated type, to match
    /// `PersistentJs`'s existing engine-agnostic convention (see
    /// `flush_canvas_updates`/`take_history_url_updates`).
    pub(super) pending_scripted_font_faces: Arc<Mutex<Vec<crate::dom::ScriptedFontFaceEntry>>>,
    /// `history.go(n)` / `back` / `forward` traversal deltas.
    pub(super) pending_history_traversals: Arc<Mutex<Vec<i32>>>,
    /// Shell-backed Navigation API state (serialised JSON of nav history + index).
    pub(super) nav_state: Arc<Mutex<String>>,
    /// Queued by `_lumen_navigation_request`; drained by the shell.
    pub(super) pending_navigation_updates: Arc<Mutex<Vec<crate::dom::NavUpdate>>>,
    /// Queued by `_lumen_navigation_report_intercept` during `NavigateEvent` dispatch.
    pub(super) pending_nav_intercepted: Arc<Mutex<Vec<(bool, bool)>>>,
    /// THREAD-9 срез 5: страница когда-либо вешала обработчик `navigate` на
    /// `window.navigation` (`addEventListener`/`onnavigate`). Липкий; без него
    /// shell не диспатчит `NavigateEvent` и не читает intercept-результат.
    pub(super) navigate_listeners: Arc<AtomicBool>,
    /// Fullscreen requests emitted by `element.requestFullscreen()` / `document.exitFullscreen()`.
    pub(super) fullscreen_requests: Arc<Mutex<Vec<crate::dom::FullscreenRequest>>>,
    /// CSSANIM-MODEL-2 S4: `cancel()`/`play()`/seek commands a script's
    /// `CSSAnimation` sends to the frame loop's scheduler.
    pub(super) css_motion_cmds: Arc<Mutex<Vec<crate::dom::CssMotionCmd>>>,
    /// CSS View Transitions L1 events emitted by `document.startViewTransition` (Ph3
    /// V8 migration S12b-G5). Mirrors [`crate::QuickJsRuntime`]'s field of the same
    /// name; drained by the shell in `about_to_wait` via `take_view_transition_events()`.
    pub(super) view_transition_events: Arc<Mutex<Vec<crate::view_transitions::ViewTransitionEvent>>>,
    /// Print requests emitted by `window.print()`.
    pub(super) print_requests: Arc<Mutex<Vec<crate::dom::PrintRequest>>>,
    /// Focus requests queued by JS via `_lumen_request_focus` / `_lumen_request_blur`.
    pub(super) pending_focus_requests: Arc<Mutex<Vec<Option<u32>>>>,
    /// UA-picker requests queued by JS via `_lumen_request_picker` —
    /// `HTMLSelectElement.showPicker()` and the picker-capable
    /// `HTMLInputElement` types. Drained by the shell in `about_to_wait`,
    /// which opens the matching native picker (`select_dropdown_node`,
    /// `color_picker_node`, `date_picker_node`, file picker).
    pub(super) pending_picker_requests: Arc<Mutex<Vec<u32>>>,
    /// BUG-560: the engine thread's own up-to-date view of "what node is
    /// currently focused", mirroring the shell's `focused_node` but updated
    /// synchronously (no queue, no pump) from both directions — written by
    /// `_lumen_request_focus`/`_lumen_request_blur` the instant a page calls
    /// `element.focus()`/`.blur()` (same tick as [`Self::pending_focus_requests`]'s
    /// push, which the shell only drains on its next pump) and by
    /// `V8JsRuntime::set_focused_nid` when the shell echoes a focus change it
    /// initiated itself (mouse click, Tab). Read by the same-tick style/layout
    /// flush ([`crate::v8_runtime::style_flush::FlushHandles::maybe_flush`]) and
    /// by `matches()`/`querySelectorAll()`'s selector matching so `:focus`/
    /// `:focus-within`/`:focus-visible` resolve correctly inside the very
    /// script turn that called `.focus()`, instead of only after the shell's
    /// next pump applies [`Self::pending_focus_requests`].
    pub(super) focused_nid: Arc<Mutex<Option<u32>>>,
    /// BUG-560: the focus target baked into the current same-tick style flush
    /// snapshot — see [`crate::v8_runtime::style_flush::FlushHandles::last_flushed_focus`].
    pub(super) last_flushed_focus: Arc<Mutex<Option<u32>>>,
    /// BUG-1458: the engine thread's view of "what node is under the pointer",
    /// the `:hover` twin of [`Self::focused_nid`]. Written by
    /// `V8JsRuntime::set_hovered_nid` when the shell's hit test changes its
    /// `hovered_nid`; read by selector matching (`matches(':hover')`) and by the
    /// same-tick style flush, so `getComputedStyle()` sees `:hover` rules.
    /// Without it the engine thread matched `:hover` never.
    pub(super) hovered_nid: Arc<Mutex<Option<u32>>>,
    /// CSS `:active`'s engine-thread mirror — the `:hover`/`:focus` twin of
    /// [`Self::focused_nid`]. Written by `V8JsRuntime::set_active_nid` when the
    /// shell's pressed-element state changes (mouse press/release or a held
    /// Space/Enter); read by `matches()`/`querySelectorAll()` selector matching
    /// so `:active` resolves without a layout pass. The `bool` is
    /// `active_from_keyboard`: Selectors L4 §9.2 propagates `:active` to
    /// ancestors only for the pointing-device clause.
    pub(super) active_nid: Arc<Mutex<Option<(u32, bool)>>>,
    /// CSS UI L4 §3.3: whether the current focus arrived via the keyboard —
    /// `:focus-visible`'s second input. The `:hover`/`:focus` twin of
    /// [`Self::focused_nid`]: written by `V8JsRuntime::set_keyboard_focus`
    /// when the shell's input modality changes (Tab/arrows vs pointer), read
    /// by the same-tick style flush so `getComputedStyle()` sees the same
    /// `:focus-visible` state the painted relayout does.
    pub(super) keyboard_focus: Arc<AtomicBool>,
    /// CSS Overflow L5 §3.3: focused scroll-control pseudo-element —
    /// `(originating element index, PseudoKind as u8, scroll container index)`,
    /// the `:focus`/`:focus-visible`/`:focus-within` input for
    /// `::scroll-marker`/`::scroll-button()`/`::scroll-marker-group` rules.
    /// Written by `V8JsRuntime::set_pseudo_focus` from the shell's
    /// `notify_pseudo_focus`; `None` = ordinary element focus only.
    pub(super) pseudo_focus: Arc<Mutex<Option<(u32, u8, u32)>>>,
    /// The modality baked into the current same-tick style flush snapshot —
    /// see [`crate::v8_runtime::style_flush::FlushHandles::last_flushed_keyboard_focus`].
    pub(super) last_flushed_keyboard_focus: Arc<AtomicBool>,
    /// BUG-1458: the hover target baked into the current same-tick style flush
    /// snapshot — see [`crate::v8_runtime::style_flush::FlushHandles::last_flushed_hover`].
    pub(super) last_flushed_hover: Arc<Mutex<Option<u32>>>,
    /// Node ID of the current pointer capture target (W3C Pointer Events L3 §4.1),
    /// set via `_lumen_set_capture_state`/`_lumen_release_capture_state`.
    /// Mirrors [`crate::QuickJsRuntime`]'s field of the same name.
    pub(super) pointer_capture_nid: Arc<Mutex<Option<u32>>>,
    /// Deterministic render mode (8F): when `true`, `Date.now()`/`Math.random` are frozen/seeded.
    pub(super) deterministic: AtomicBool,
    /// DEVX-16: `--rng-seed` override for deterministic mode's `Math.random`
    /// seed. `None` means derive the seed from the page URL hash (previous,
    /// still-default behaviour).
    pub(super) deterministic_rng_seed: Mutex<Option<u64>>,
    /// BUG-480 срез 8: ключ собственного документа в ящиках моста (указатель
    /// Arc, 0 = контекст без документа — до install_dom). Дублирует
    /// `frame_docs.self_key` для чтения без захвата реестра: по нему
    /// [`Self::frame_transport_pending`] отвечает на вопрос шелла «есть ли
    /// неразобранные конверты для МЕНЯ».
    pub(super) self_doc_key: AtomicUsize,
    /// DEVX-16: `--monotonic-clock` — when `true` (and `deterministic` is also
    /// `true`), `Date.now()`/`performance.now()` advance [`Self::deterministic_clock_ms`]
    /// by 1 ms per call instead of staying frozen at 0.
    pub(super) deterministic_monotonic: AtomicBool,
    /// Shared counter backing `deterministic_monotonic`'s clock advance, reset
    /// to 0 by [`Self::set_deterministic_mode`].
    pub(super) deterministic_clock_ms: Arc<AtomicU64>,
    /// GAP-USERACT (BUG-751): HTML LS §6.4 transient activation — clock
    /// reading (`install::platform::install_user_activation`'s own copy of the
    /// `_lumen_now_ms` clock) at the most recent activation-triggering input
    /// event. Meaningful only once `activation_ever` is `true`.
    pub(super) activation_last_ms: Arc<AtomicU64>,
    /// GAP-USERACT: `navigator.userActivation.hasBeenActive` — set once by the
    /// first activation-triggering input event this document ever saw, never
    /// cleared afterwards (HTML LS §6.4 "sticky activation").
    pub(super) activation_ever: Arc<AtomicBool>,
    /// GAP-USERACT: set by `_lumen_consume_user_activation` ("consume user
    /// activation", HTML LS §6.4) — forces `isActive` to `false` until the
    /// next activation-triggering input event re-arms it, without touching
    /// `activation_ever`.
    pub(super) activation_consumed: Arc<AtomicBool>,
    /// Live SW execution threads keyed by `(origin, scope)`.
    pub(super) sw_worker_store: Option<lumen_core::ext::SwWorkerStore>,
    /// SW-MSG-S3: this page's client id (SW §5.2 `Client.id`), handed out from
    /// a process-global counter at construction. The page shim reads it via
    /// `_lumen_sw_client_id` to stamp outgoing `ServiceWorker.postMessage`
    /// envelopes; SW-MSG-S4's return channel keys the client message queue on
    /// the same number.
    pub(super) sw_client_id: Arc<AtomicU64>,
    /// BUG-1118: shell-provided hook that starts an `<img src=…>` fetch the
    /// instant script sets the attribute, instead of waiting for the next
    /// relayout — see [`lumen_core::ext::ImageLoadHook`]'s doc comment for
    /// scope. `None` (tests, workers, iframes, bfcache thaw) falls back to
    /// the pre-existing relayout-driven sweep only.
    pub(super) image_load_hook: Option<Arc<dyn lumen_core::ext::ImageLoadHook>>,
    /// `sessionStorage` partition of the browsing context this runtime serves
    /// (BUG-836). Session storage is scoped to the *tab*, not the document, so
    /// the owner of the tab hands the same `Arc` to every document's runtime
    /// via [`Self::with_session_storage`]; `None` (tests, headless) means a
    /// fresh, document-local store — which is what every document used to get.
    pub(super) ss_store: Option<Arc<Mutex<lumen_core::WebStorage>>>,
    /// The tab's cookie store behind `document.cookie` (BUG-1119) — the same
    /// jar the network stack sends `Cookie`/stores `Set-Cookie` through, handed
    /// in via [`Self::with_cookie_jar`]. `None` (tests, headless, opaque-origin
    /// frames) leaves `document.cookie` reading `""` and ignoring writes.
    pub(super) cookie_jar: Option<Arc<dyn lumen_core::ext::CookieProvider>>,
    /// BUG-1156: the referrer of the request that fetched this document —
    /// backing store of `document.referrer`. `None` = no referrer (`''`).
    pub(super) document_referrer: Option<String>,
    /// COMPAT-PACK-IDENTITY: a compat-pack `identity` record switches this
    /// document's whole visible identity (`navigator.*`, `userAgentData`) to
    /// the record's profile, overriding the process-global one. Takes
    /// precedence over the BiDi `set_global_user_agent_override`; `None`
    /// (every document without a matching record) keeps the global.
    pub(super) identity_profile: Option<lumen_core::IdentityProfile>,
    /// `BroadcastChannel` instances created on this page (WHATWG HTML §9.5).
    /// Mirrors [`crate::QuickJsRuntime`]'s field of the same name.
    pub(super) broadcast_channels: crate::broadcast_channel::BroadcastRegistry,
    /// Pending OS notification requests queued by `new Notification(...)` in JS.
    /// Mirrors [`crate::QuickJsRuntime`]'s field of the same name.
    pub(super) pending_notifications: crate::notifications_bindings::NotificationQueue,
    /// Permission prompts the page asked for (`Notification.requestPermission()`
    /// in the interactive mode, UX-PERMISSIONS-2): the permission names the
    /// shell has to put in front of the user and settle afterwards.
    pub(super) pending_permission_requests: Arc<Mutex<Vec<String>>>,
    /// Live dedicated-`Worker` threads spawned by this page (Ph3 V8 migration
    /// S10). Mirrors [`crate::QuickJsRuntime`]'s `workers` field.
    pub(super) workers: crate::worker::WorkerRegistry,
    /// Outbound queue drained by [`Self::pump_workers`]. Mirrors
    /// [`crate::QuickJsRuntime`]'s `worker_messages` field.
    pub(super) worker_messages: crate::worker::WorkerMessageQueue,
    /// Outbound queue for messages posted by a `MessagePort` living inside a
    /// worker thread to its transferred partner on this page (BUG-868
    /// GAP-WORKERSCOPE срез 2), drained by [`Self::pump_workers`] alongside
    /// `worker_messages` — keyed by port id, not worker id.
    pub(super) worker_port_messages: crate::worker::WorkerPortMessageQueue,
    /// Outbound uncaught-exception report queue drained by [`Self::pump_workers`]
    /// (BUG-591 worker parent-side reporting) — parallel to `worker_messages`
    /// but for `Worker`'s `error` event rather than `message`.
    pub(super) worker_errors: crate::worker::WorkerErrorQueue,
    /// Next `Worker` id to assign. Mirrors [`crate::QuickJsRuntime`]'s
    /// `worker_next_id` field.
    pub(super) worker_next_id: Arc<Mutex<u32>>,
    /// Blob URL → script text, mirrored from `URL.createObjectURL` for
    /// `importScripts()`. Mirrors [`crate::QuickJsRuntime`]'s
    /// `worker_blob_store` field.
    pub(super) worker_blob_store: crate::worker::WorkerBlobStore,
    /// Outbound queue for this page's `SharedWorker` client ports, drained by
    /// [`Self::pump_shared_workers`]. Mirrors [`crate::QuickJsRuntime`]'s
    /// `shared_worker_outbox` field.
    pub(super) shared_worker_outbox: crate::shared_worker::SharedWorkerOutbox,
    /// Outbound uncaught-exception report queue for this page's `SharedWorker`
    /// instances, drained by [`Self::pump_shared_workers`] (BUG-591
    /// SharedWorker parent-side reporting) — parallel to
    /// `shared_worker_outbox` but for the `error` event rather than `message`.
    pub(super) shared_worker_errors: crate::worker::WorkerErrorQueue,
    /// `SharedWorker` client ports this page has ever connected (port id →
    /// identity key), used only by [`Drop`] below (BUG-1000): unlike
    /// `workers`, the shared-worker hub is process-global
    /// (`crate::shared_worker::HUB_V8`), so a page going away does not by
    /// itself disconnect anything there — this map is what lets `Drop` tell
    /// the hub which ports belonged to it.
    pub(super) shared_worker_client_ports: crate::shared_worker::SharedWorkerClientPorts,
    /// Cookie-banner policy (PRISM-8; 7C.3 shim, Ph3 V8 migration S12b-G6,
    /// BUG-548), stored as `CookieBannerMode as u8`. Defaults to `Reject`.
    /// Shell sets this from the user's `cookie_banner_mode` setting via
    /// [`Self::set_cookie_banner_mode`].
    pub(super) cookie_banner_mode: AtomicU8,
    /// Banners the cookie-banner shim has closed since the last
    /// [`Self::take_cookie_banner_closed`] drain. The shim's
    /// `_lumen_cookie_banner_closed` native bumps it (PRISM-8).
    pub(super) cookie_banner_closed: Arc<AtomicU64>,
    /// BUG-480 срез 2: реестр под-документов `<iframe>` («хост → Document»),
    /// общий с нативами [`crate::frame_bridge`]. Наполняется
    /// [`Self::register_frame_document`] после загрузки каждого фрейма.
    pub(super) frame_docs: crate::frame_bridge::FrameDocRegistry,
}

/// Interactive-state signature a shell layout snapshot was computed under:
/// `(hover, focus, active)` node indices plus the keyboard-modality flags for
/// focus and active. Shell relayout jobs capture this at submission time; a
/// `.focus()`/hover/modality change landing before the job's style-snapshot
/// push makes its `:focus`/`:focus-visible`/`:hover`/`:active` entries stale —
/// pushing them would overwrite a fresher same-tick flush's correct values,
/// and `maybe_flush`'s early-return would keep serving the stale map (WPT
/// `focus-visible-009`).
pub type InteractiveStyleSnapshot = (Option<u32>, Option<u32>, Option<u32>, bool, bool);

/// Разложить плоский `[name, value, name, value, …]` из JS в пары.
///
/// Формат «плоский массив» выбран потому, что мост натива понимает
/// `Vec<String>`, но не массив массивов; непарный хвост (нечётная длина —
/// шим такого не строит) отбрасывается, а не превращается в заголовок с
/// пустым значением.
pub(super) fn pairs_from_flat(flat: Vec<String>) -> Vec<(String, String)> {
    let mut it = flat.into_iter();
    let mut out = Vec::with_capacity(it.len() / 2);
    while let (Some(name), Some(value)) = (it.next(), it.next()) {
        out.push((name, value));
    }
    out
}

impl V8JsRuntime {
    /// Create a new V8 runtime on a dedicated thread.
    pub fn new() -> Result<Self, JsError> {
        let (cmd_tx, cmd_rx) = sync_channel::<V8Command>(V8_CMD_QUEUE_BOUND);
        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), JsError>>();
        let stall = lumen_core::script_stall::StallHandle::new();
        let thread_stall = stall.clone();
        let serving = Arc::new(AtomicUsize::new(0));
        let thread_serving = Arc::clone(&serving);
        let js_thread = std::thread::Builder::new()
            .name("lumen-v8".to_string())
            // BUG-1027: на этом потоке живут обходы, рекурсивные по глубине
            // DOM — `dom_helpers::import_node` (innerHTML/insertAdjacentHTML
            // импортируют разобранный фрагмент узел за узлом) и сериализаторы.
            // На штатных 2 МиБ поток умирал вместе со всем процессом, снаружи
            // это выглядело как обрыв BiDi-сокета посреди прогона WPT.
            .stack_size(lumen_core::DEEP_TREE_STACK_BYTES)
            .spawn(move || {
                v8_thread_main(cmd_rx, init_tx, thread_stall, thread_serving)
            })
            .map_err(|e| JsError::Runtime(format!("spawn V8 thread: {e}")))?;
        match init_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(JsError::Runtime("V8 thread died during init".into())),
        }
        Ok(Self {
            cmd_tx,
            js_thread: Some(js_thread),
            stall,
            serving,
            nav_out: Arc::new(Mutex::new(None)),
            timer_wakeup: Arc::new(Mutex::new(None)),
            dom_dirty: Arc::new(AtomicBool::new(false)),
            flush_stale: Arc::new(AtomicBool::new(false)),
            dom_touched: Arc::new(Mutex::new(DomTouched::default())),
            raf_pending: Arc::new(AtomicBool::new(false)),
            layout_rects: Arc::new(Mutex::new(HashMap::new())),
            client_rects: Arc::new(Mutex::new(HashMap::new())),
            sticky_geoms: Arc::new(Mutex::new(HashMap::new())),
            hit_test_tree: Arc::new(Mutex::new(None)),
            page_flush_handles: Mutex::new(None),
            viewport_size: Arc::new(Mutex::new([0.0, 0.0])),
            zoom_factor: Arc::new(Mutex::new(1.0)),
            meta_viewport_scale: Arc::new(Mutex::new(1.0)),
            lazy_img_requests: Arc::new(Mutex::new(Vec::new())),
            scroll_states: Arc::new(Mutex::new(HashMap::new())),
            scroll_button_edges: Arc::new(Mutex::new(HashMap::new())),
            scroll_marker_states: Arc::new(Mutex::new(HashMap::new())),
            scroll_anchor_marker_states: Arc::new(Mutex::new(HashMap::new())),
            shell_marker_targets: Arc::new(Mutex::new(HashMap::new())),
            smooth_scroll_targets: Arc::new(Mutex::new(HashMap::new())),
            anchor_scrollers: Arc::new(Mutex::new(HashMap::new())),
            pending_scrolls: Arc::new(Mutex::new(Vec::new())),
            pending_page_scrolls: Arc::new(Mutex::new(Vec::new())),
            page_scroll_y: Arc::new(Mutex::new(0.0)),
            page_scroll_x: Arc::new(Mutex::new(super::install::PageScrollX::default())),
            page_scroll_end_pending: Arc::new(Mutex::new(false)),
            computed_styles: Arc::new(Mutex::new(HashMap::new())),
            pseudo_computed_styles: Arc::new(Mutex::new(HashMap::new())),
            custom_properties: Arc::new(Mutex::new(HashMap::new())),
            stylesheet_nodes: Arc::new(Mutex::new(Vec::new())),
            constructed_stylesheets: Arc::new(Mutex::new(Vec::new())),
            adopted_stylesheets: Arc::new(Mutex::new(HashMap::new())),
            pseudo_styles_needed: Arc::new(AtomicBool::new(false)),
            pseudo_styles_collected: Arc::new(AtomicBool::new(false)),
            custom_props_needed: Arc::new(AtomicBool::new(false)),
            custom_props_collected: Arc::new(AtomicBool::new(false)),
            computed_styles_needed: Arc::new(AtomicBool::new(false)),
            computed_styles_collected: Arc::new(AtomicBool::new(false)),
            incremental_flushes: Arc::new(AtomicU64::new(0)),
            style_entries_kept: Arc::new(AtomicU64::new(0)),
            style_skip_off: Arc::new(AtomicBool::new(false)),
            shallow_roots_used: Arc::new(AtomicU64::new(0)),
            shallow_roots_off: Arc::new(AtomicBool::new(false)),
            sheet_delta_used: Arc::new(AtomicU64::new(0)),
            sheet_delta_off: Arc::new(AtomicBool::new(false)),
            scope_prune_off: Arc::new(AtomicBool::new(false)),
            scope_pruned: Arc::new(AtomicU64::new(0)),
            released_evict_off: Arc::new(AtomicBool::new(false)),
            scroll_rollup_off: Arc::new(AtomicBool::new(false)),
            scroll_rollup_served: Arc::new(AtomicU64::new(0)),
            scroll_rollup_walked: Arc::new(AtomicU64::new(0)),
            node_index_builds: Arc::new(AtomicU64::new(0)),
            text_frag_rects: Arc::new(Mutex::new(HashMap::new())),
            text_frags_needed: Arc::new(AtomicBool::new(false)),
            text_frags_collected: Arc::new(AtomicBool::new(false)),
            pseudo_rects: Arc::new(Mutex::new(HashMap::new())),
            pseudo_rects_needed: Arc::new(AtomicBool::new(false)),
            pseudo_rects_collected: Arc::new(AtomicBool::new(false)),
            hit_tree_stale: Arc::new(AtomicBool::new(false)),
            flush_stylesheet: Arc::new(Mutex::new(None)),
            web_fonts: Arc::new(Mutex::new(Vec::new())),
            style_never_flushed: Arc::new(AtomicBool::new(true)),
            cssom_deltas: Arc::new(Mutex::new(Vec::new())),
            cssom_dirty: Arc::new(AtomicBool::new(false)),
            cssom_epoch: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            sheet_synced: Arc::new(Mutex::new(None)),
            shadow_sheet_owners: Arc::new(Mutex::new(HashSet::new())),
            patched_pristine: Arc::new(Mutex::new(Vec::new())),
            sheet_sync: Arc::new(Mutex::new(None)),
            window_open_requests: Arc::new(Mutex::new(Vec::new())),
            autoplay_blocks: Arc::new(Mutex::new(Vec::new())),
            console_messages: Arc::new(Mutex::new(Vec::new())),
            cookie_banner_mode: AtomicU8::new(lumen_core::CookieBannerMode::default() as u8),
            cookie_banner_closed: Arc::new(AtomicU64::new(0)),
            pending_history_url_updates: Arc::new(Mutex::new(Vec::new())),
            pending_scripted_font_faces: Arc::new(Mutex::new(Vec::new())),
            pending_history_traversals: Arc::new(Mutex::new(Vec::new())),
            nav_state: Arc::new(Mutex::new(String::from(r#"{"entries":[],"index":0}"#))),
            pending_navigation_updates: Arc::new(Mutex::new(Vec::new())),
            pending_nav_intercepted: Arc::new(Mutex::new(Vec::new())),
            navigate_listeners: Arc::new(AtomicBool::new(false)),
            fullscreen_requests: Arc::new(Mutex::new(Vec::new())),
            css_motion_cmds: Arc::new(Mutex::new(Vec::new())),
            view_transition_events: Arc::new(Mutex::new(Vec::new())),
            print_requests: Arc::new(Mutex::new(Vec::new())),
            pending_focus_requests: Arc::new(Mutex::new(Vec::new())),
            pending_picker_requests: Arc::new(Mutex::new(Vec::new())),
            focused_nid: Arc::new(Mutex::new(None)),
            last_flushed_focus: Arc::new(Mutex::new(None)),
            hovered_nid: Arc::new(Mutex::new(None)),
            active_nid: Arc::new(Mutex::new(None::<(u32, bool)>)),
            last_flushed_hover: Arc::new(Mutex::new(None)),
            // CSS UI L4 §3.3: mirrors the shell's `focus_from_keyboard`
            // default — `true` until the first pointer press on a
            // click-focusable element (`Lumen::set_focus_modality`).
            keyboard_focus: Arc::new(AtomicBool::new(true)),
            pseudo_focus: Arc::new(Mutex::new(None)),
            last_flushed_keyboard_focus: Arc::new(AtomicBool::new(true)),
            pointer_capture_nid: Arc::new(Mutex::new(None)),
            deterministic: AtomicBool::new(false),
            deterministic_rng_seed: Mutex::new(None),
            self_doc_key: AtomicUsize::new(0),
            deterministic_monotonic: AtomicBool::new(false),
            deterministic_clock_ms: Arc::new(AtomicU64::new(0)),
            activation_last_ms: Arc::new(AtomicU64::new(0)),
            activation_ever: Arc::new(AtomicBool::new(false)),
            activation_consumed: Arc::new(AtomicBool::new(false)),
            sw_worker_store: None,
            sw_client_id: {
                static SW_CLIENT_SEQ: AtomicU64 = AtomicU64::new(1);
                Arc::new(AtomicU64::new(SW_CLIENT_SEQ.fetch_add(1, Ordering::Relaxed)))
            },
            image_load_hook: None,
            ss_store: None,
            cookie_jar: None,
            document_referrer: None,
            identity_profile: None,
            broadcast_channels: Arc::new(Mutex::new(Vec::new())),
            pending_notifications: Arc::new(Mutex::new(Vec::new())),
            pending_permission_requests: Arc::new(Mutex::new(Vec::new())),
            workers: Arc::new(Mutex::new(HashMap::new())),
            worker_messages: Arc::new(Mutex::new(Vec::new())),
            worker_port_messages: Arc::new(Mutex::new(Vec::new())),
            worker_errors: Arc::new(Mutex::new(Vec::new())),
            worker_next_id: Arc::new(Mutex::new(0)),
            worker_blob_store: Arc::new(Mutex::new(HashMap::new())),
            shared_worker_outbox: Arc::new(Mutex::new(Vec::new())),
            shared_worker_errors: Arc::new(Mutex::new(Vec::new())),
            shared_worker_client_ports: Arc::new(Mutex::new(HashMap::new())),
            frame_docs: Arc::new(Mutex::new(crate::frame_bridge::FrameDocSlots::default())),
        })
    }

    /// Set how the cookie-banner shim (7C.3, PRISM-8) acts on the next
    /// `install_dom`: reject, accept, or leave the banner alone.
    pub fn set_cookie_banner_mode(&self, mode: lumen_core::CookieBannerMode) {
        self.cookie_banner_mode.store(mode as u8, Ordering::Relaxed);
    }

    /// The cookie-banner policy this runtime was installed with.
    pub(crate) fn cookie_banner_mode(&self) -> lumen_core::CookieBannerMode {
        match self.cookie_banner_mode.load(Ordering::Relaxed) {
            0 => lumen_core::CookieBannerMode::Off,
            2 => lumen_core::CookieBannerMode::Accept,
            _ => lumen_core::CookieBannerMode::Reject,
        }
    }

    /// Banners the shim closed since the last call; resets the counter.
    pub fn take_cookie_banner_closed(&self) -> u64 {
        self.cookie_banner_closed.swap(0, Ordering::Relaxed)
    }

    /// This page's `SharedWorker` client-port map (BUG-1000) — `pub(crate)`
    /// purely so `shared_worker.rs`'s own unit tests can install its bindings
    /// against the runtime's *real* field instead of a throwaway one, and so
    /// `drop(rt)` in those tests exercises the same path production code does.
    #[cfg(test)]
    pub(crate) fn shared_worker_client_ports_for_test(&self) -> crate::shared_worker::SharedWorkerClientPorts {
        Arc::clone(&self.shared_worker_client_ports)
    }

    /// Shared handle to this runtime's `BroadcastChannel` registry, for the
    /// natives registered by [`crate::broadcast_channel::install_broadcast_channel_bindings_v8`].
    pub(crate) fn broadcast_registry(&self) -> crate::broadcast_channel::BroadcastRegistry {
        Arc::clone(&self.broadcast_channels)
    }

    /// Deliver messages posted to this page's `BroadcastChannel` instances.
    /// Mirrors [`crate::QuickJsRuntime::pump_broadcast_channels`].
    pub fn pump_broadcast_channels(&self) {
        let messages = crate::broadcast_channel::drain(&self.broadcast_channels);
        if messages.is_empty() {
            return;
        }
        let json = crate::build_worker_messages_json(&messages);
        let script = format!(
            "if(typeof _lumen_deliver_broadcast_messages==='function')\
             _lumen_deliver_broadcast_messages({json})"
        );
        let _ = self.eval(&script);
    }

    /// PERF-14: settle the page's in-flight `fetch()` requests for a runtime
    /// that has no event loop behind it — the headless one-shot modes
    /// (`--screenshot`, `--trace-nav`, `--dump-*`, `--print-to-pdf`, the IPC
    /// `Screenshot` command).
    ///
    /// `fetch()` runs on a worker thread and its promise settles only from
    /// `_lumen_fetch_pump`, which the live shell drives through
    /// `_lumen_tick_timers` every tick. A headless run has no tick, so without
    /// this a `fetch().then(render)` page would be captured before `render`
    /// ran. Each round pumps once — the settled requests' callbacks run as
    /// microtasks when that `eval` returns, and may start further requests —
    /// then re-reads the in-flight count, so a chain of dependent requests is
    /// followed to its end. Timers are deliberately *not* run: headless has
    /// never run them, and doing so here would change what every existing
    /// headless consumer (goldens, WPT-side dumps) observes.
    ///
    /// Stops when nothing is in flight or `budget` has elapsed — the bound a
    /// long-polling page (`function poll() { fetch(u).then(poll) }`) needs,
    /// which under the old synchronous default spun inside the microtask queue
    /// forever. Returns the number of requests still in flight.
    pub fn settle_pending_fetches(&self, budget: std::time::Duration) -> usize {
        let started = std::time::Instant::now();
        loop {
            let _ = self.eval("if (typeof _lumen_fetch_pump === 'function') _lumen_fetch_pump();");
            let in_flight = match self.eval(
                "(typeof _lumen_fetch_inflight === 'object') ? _lumen_fetch_inflight.length : 0",
            ) {
                Ok(JsValue::Number(n)) if n > 0.0 => n as usize,
                _ => return 0,
            };
            if started.elapsed() >= budget {
                return in_flight;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// Deliver messages posted by worker threads to their `Worker` JS
    /// instances (Ph3 V8 migration S10). Mirrors
    /// [`crate::QuickJsRuntime::pump_workers`].
    pub fn pump_workers(&self) {
        crate::worker::deliver_worker_queues(
            self,
            &self.worker_messages,
            &self.worker_errors,
            &self.worker_port_messages,
        );
        // SW-MSG-S4: deliver messages service workers posted to this page
        // (`Client.postMessage` in the SW isolate), keyed by this page's
        // client id.
        crate::sw_clients::deliver(
            self,
            self.sw_client_id.load(std::sync::atomic::Ordering::Relaxed),
        );
        // SW-MSG-S5: port-addressed traffic from `MessagePort`s living inside
        // SW isolates, routed by port id like the dedicated-worker queue above.
        crate::sw_clients::deliver_ports(
            self,
            self.sw_client_id.load(std::sync::atomic::Ordering::Relaxed),
        );
    }

    /// Deliver messages posted by `SharedWorker` threads to this page's
    /// ports (Ph3 V8 migration S10). Mirrors
    /// [`crate::QuickJsRuntime::pump_shared_workers`].
    pub fn pump_shared_workers(&self) {
        let messages = crate::shared_worker::drain_messages(&self.shared_worker_outbox);
        if !messages.is_empty() {
            let json = crate::build_worker_messages_json(&messages);
            let script = format!(
                "if(typeof _lumen_deliver_shared_worker_messages==='function')\
                 _lumen_deliver_shared_worker_messages({json})"
            );
            let _ = self.eval(&script);
        }

        // BUG-591 SharedWorker parent-side reporting: deliver uncaught-exception
        // reports broadcast from the shared-worker thread as `SharedWorker`'s
        // `error` event.
        let errors = crate::worker::drain_errors(&self.shared_worker_errors);
        if !errors.is_empty() {
            let json = crate::build_worker_messages_json(&errors);
            let script = format!(
                "if(typeof _lumen_deliver_shared_worker_errors==='function')\
                 _lumen_deliver_shared_worker_errors({json})"
            );
            let _ = self.eval(&script);
        }
    }

    /// Shared handle to this runtime's pending-notifications queue, for the
    /// natives registered by [`crate::notifications_bindings::install_notifications_bindings_v8`].
    pub(crate) fn notification_queue(&self) -> crate::notifications_bindings::NotificationQueue {
        Arc::clone(&self.pending_notifications)
    }

    /// Shared handle to the page's permission-prompt queue (see
    /// [`Self::take_permission_requests`]).
    pub(crate) fn permission_request_queue(&self) -> Arc<Mutex<Vec<String>>> {
        Arc::clone(&self.pending_permission_requests)
    }

    /// Drain the permission prompts the page raised since the last call
    /// (`"notifications"`). The shell asks the user, then settles the page's
    /// promises with [`crate::notifications_bindings::settle_script`].
    pub fn take_permission_requests(&self) -> Vec<String> {
        match self.pending_permission_requests.lock() {
            Ok(mut q) => std::mem::take(&mut *q),
            Err(_) => Vec::new(),
        }
    }

    /// Drain all OS notification requests queued by `new Notification(...)` in JS.
    /// Mirrors [`crate::QuickJsRuntime::take_notification_requests`].
    pub fn take_notification_requests(
        &self,
    ) -> Vec<crate::notifications_bindings::NotificationRequest> {
        crate::notifications_bindings::drain_notifications(&self.pending_notifications)
    }

    /// Consume any navigation request that JS placed via `location.href =` etc.
    /// Returns `None` if no navigation was requested during script execution.
    pub fn take_navigate_request(&self) -> Option<crate::dom::NavigateRequest> {
        self.nav_out
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Сдвинуть часы детерминированного режима вперёд до `ms` (не назад).
    ///
    /// Часы `--deterministic` без `--monotonic-clock` стоят на 0, поэтому `setTimeout`
    /// с ненулевой задержкой в них никогда не наступает. Headless-снимок страницы с
    /// `class=reftest-wait` (WPT-RUN-15) прыгает по виртуальному времени до ближайшего
    /// таймера, не ожидая его в реальности. `false` — режим не детерминированный
    /// (часы реальные, сдвигать нечего).
    pub fn advance_deterministic_clock(&self, ms: f64) -> bool {
        if !self.deterministic.load(Ordering::Relaxed) || !ms.is_finite() || ms < 0.0 {
            return self.deterministic.load(Ordering::Relaxed);
        }
        self.deterministic_clock_ms.fetch_max(ms as u64, Ordering::Relaxed);
        true
    }

    /// Take the next timer wakeup as Unix epoch ms, clearing the stored value.
    /// Returns `None` when no timers are pending.
    pub fn take_timer_wakeup(&self) -> Option<f64> {
        self.timer_wakeup
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Drain all print requests queued by `window.print()`.
    pub fn take_print_requests(&self) -> Vec<crate::dom::PrintRequest> {
        std::mem::take(
            &mut *self
                .print_requests
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        )
    }

    /// BUG-480 срез 8: есть ли в ящиках моста неразобранные конверты,
    /// адресованные ЭТОМУ контексту. Шелл опрашивает живые рантаймы на каждом
    /// `about_to_wait` и, пока хоть кто-то отвечает «да», держит короткий poll-
    /// дедлайн — иначе конверт после затихания страницы лежит до случайного
    /// пробуждения цикла. До install_dom (ключ 0) всегда `false`.
    pub fn frame_transport_pending(&self) -> bool {
        let key = self.self_doc_key.load(Ordering::Relaxed);
        crate::frame_bridge::frame_transport_has_for((key != 0).then_some(key))
    }

    /// BUG-480 срез 25: этот контекст — под-документ фрейма, чьё дерево
    /// изменил родитель ЧЕРЕЗ МОСТ (`contentDocument`/фасады, в СВОЁМ
    /// изоляте — обычный [`Self::take_dom_dirty`] этого контекста такую
    /// мутацию не видит, она прошла мимо его собственных нативов). Ключ —
    /// тот же `self_doc_key`, что у [`Self::frame_transport_pending`]; до
    /// `install_dom` (ключ 0) всегда `false`, как и у него.
    pub fn take_frame_dom_dirty(&self) -> bool {
        let key = self.self_doc_key.load(Ordering::Relaxed);
        key != 0 && crate::frame_bridge::take_frame_dom_dirty(key)
    }

    /// BUG-1796: слот собственного документа этого изолята для нативов, чья
    /// очередь ключуется nid (`__lumen_video_load`/`__lumen_video_container_load`):
    /// nid такой очереди — индекс арены СВОЕГО документа
    /// ([`crate::frame_bridge::FrameDocSlots::self_doc`]), и потребителю очереди
    /// нужен именно он, а не документ верхнего уровня. Реестр, а не сам документ:
    /// натив читает слот на каждый вызов и не запоминает `Arc` мимо живого
    /// состояния реестра. До `install_dom` слот пуст — натив ставит в очередь
    /// `doc: None`.
    pub(crate) fn own_doc_slots(&self) -> crate::frame_bridge::FrameDocRegistry {
        Arc::clone(&self.frame_docs)
    }

    /// Enable or disable deterministic render mode (8F) before calling `install_dom`.
    ///
    /// `rng_seed` (DEVX-16, `--rng-seed`): overrides the URL-hash-derived
    /// `Math.random` seed when `Some`; ignored when `on` is `false`.
    /// `monotonic_clock` (DEVX-16, `--monotonic-clock`): when `true`,
    /// `Date.now()`/`performance.now()` advance by 1 ms per call instead of
    /// staying frozen at 0; also ignored when `on` is `false`.
    pub fn set_deterministic_mode(&self, on: bool, rng_seed: Option<u64>, monotonic_clock: bool) {
        self.deterministic.store(on, Ordering::Relaxed);
        *self
            .deterministic_rng_seed
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = rng_seed;
        self.deterministic_monotonic
            .store(monotonic_clock, Ordering::Relaxed);
        self.deterministic_clock_ms.store(0, Ordering::Relaxed);
    }

    /// Attach a `SwWorkerStore` so that `_lumen_sw_activate_script` can spawn and
    /// register SW execution threads when pages activate a Service Worker.
    ///
    /// Must be called before `install_dom` to take effect (mirrors
    /// [`crate::QuickJsRuntime::with_sw_worker_store`]).
    pub fn with_sw_worker_store(mut self, store: lumen_core::ext::SwWorkerStore) -> Self {
        self.sw_worker_store = Some(store);
        self
    }

    /// Attach the browsing context's `sessionStorage` partition (BUG-836).
    ///
    /// HTML LS §12.2 binds session storage to the browsing context, so the tab —
    /// not the document — owns the store and hands the same `Arc` to every
    /// document it loads. Without this the runtime builds its own empty store in
    /// `install_dom`, and everything written by the previous document is lost on
    /// navigation. Must be called before `install_dom` to take effect (mirrors
    /// [`Self::with_sw_worker_store`]).
    pub fn with_session_storage(mut self, store: Arc<Mutex<lumen_core::WebStorage>>) -> Self {
        self.ss_store = Some(store);
        self
    }

    /// Attach the tab's cookie store to `document.cookie` (BUG-1119).
    ///
    /// Pass the provider the page's `HttpClient` got through `with_cookie_jar`,
    /// so a cookie set by script goes out in the next request's `Cookie` header
    /// and one set by `Set-Cookie` is readable by script (RFC 6265 §5.3/§5.4,
    /// HTML LS §3.1.3). Must be called before `install_dom` to take effect
    /// (mirrors [`Self::with_sw_worker_store`]).
    pub fn with_cookie_jar(mut self, jar: Arc<dyn lumen_core::ext::CookieProvider>) -> Self {
        self.cookie_jar = Some(jar);
        self
    }

    /// BUG-1156: seed `document.referrer` (HTML LS §3.1.2 "the document's
    /// referrer"). Must be called before `install_dom` to take effect.
    pub fn with_document_referrer(mut self, referrer: Option<String>) -> Self {
        self.document_referrer = referrer;
        self
    }

    /// COMPAT-PACK-IDENTITY: present the given identity profile to this
    /// document's JS (`navigator.*`, `userAgentData`), consistent with the
    /// `HttpClient::with_identity` the same document's requests carry. Takes
    /// precedence over the process-global BiDi UA override. Must be called
    /// before `install_dom` to take effect.
    pub fn with_identity_profile(mut self, profile: lumen_core::IdentityProfile) -> Self {
        self.identity_profile = Some(profile);
        self
    }

    /// Attach the BUG-1118 immediate-`<img src>` fetch hook (see
    /// [`lumen_core::ext::ImageLoadHook`]). Must be called before
    /// `install_dom` to take effect (mirrors [`Self::with_sw_worker_store`]).
    pub fn with_image_load_hook(mut self, hook: Arc<dyn lumen_core::ext::ImageLoadHook>) -> Self {
        self.image_load_hook = Some(hook);
        self
    }

    /// Returns `true` if JS mutated the DOM since the last call, clearing the flag.
    /// Mirrors [`crate::QuickJsRuntime::take_dom_dirty`].
    pub fn take_dom_dirty(&self) -> bool {
        self.dom_dirty.swap(false, Ordering::Relaxed)
    }

    /// BUG-341 S7: drain the set of nodes touched by tracked DOM-mutation
    /// primitives since the last call, clearing it (and the `unattributed`
    /// flag) for the next cycle. See [`DomTouched`].
    pub fn take_dom_touched(&self) -> DomTouched {
        Self::drain_dom_touched(&self.dom_touched)
    }

    /// BUG-935 срез 94: the shell wrote presentational attributes into the document behind
    /// the page's back (`apply_intrinsic_size` appends `width`/`height` to a decoded `<img>`).
    /// Such a write is a cascade input like any other, but no JS primitive recorded it, so a
    /// flush whose basis predates it kept the node's old style. Reported here as a plain
    /// attribute write of `attr` on each node.
    pub fn note_shell_attr_writes(&self, nodes: &[NodeId], attrs: &[&str]) {
        for &node in nodes {
            for &attr in attrs {
                super::dom_helpers::record_dom_touch_attr(&self.dom_touched, node, attr, None);
            }
        }
        // The same-tick flush skips a document nothing has marked stale.
        if !nodes.is_empty() && !attrs.is_empty() {
            self.flush_stale.store(true, Ordering::Relaxed);
        }
    }

    /// The shell changed a form control's state in the document itself — a typed or
    /// deleted character, a picker choice, a filled-in credential. No JS primitive
    /// recorded it, and the JS echo that follows finds the new value already in place
    /// and records nothing either, so an off-thread relayout whose basis predates the
    /// write asked the tracker which boxes to rebuild and was never told about this
    /// one. Unlike [`Self::note_shell_attr_writes`] this hands out a handle the caller
    /// keeps: the note has to land before the caller queues its relayout job, with no
    /// engine-thread round trip in between. The touch is structural — there is no
    /// attribute to narrow on.
    pub fn shell_touch_notifier(&self) -> impl Fn(NodeId) + Send + Sync + 'static {
        let touched = Arc::clone(&self.dom_touched);
        let stale = Arc::clone(&self.flush_stale);
        move |node| {
            super::dom_helpers::record_dom_touch(&touched, node);
            // The same-tick flush skips a document nothing has marked stale.
            stale.store(true, Ordering::Relaxed);
        }
    }

    /// BUG-935 S80: общий для [`Self::take_dom_touched`] и [`Self::dom_touched_drain`]
    /// сброс набора затронутых узлов.
    fn drain_dom_touched(touched: &Mutex<DomTouched>) -> DomTouched {
        let mut guard = touched.lock().unwrap_or_else(|e| e.into_inner());
        // `epoch` survives the drain — see the field's doc comment.
        let epoch = guard.epoch;
        let unattributed_gen = guard.unattributed_gen;
        std::mem::replace(&mut *guard, DomTouched { epoch, log_floor: epoch, unattributed_gen, ..DomTouched::default() })
    }

    /// BUG-935 S80: самостоятельный сброс набора затронутых узлов, который
    /// можно держать на UI-потоке и звать без запроса к движковому потоку —
    /// тот может быть занят JS страницы секундами, а блокирующий `query` ждал
    /// бы его очередь. Держит только `Arc` на тот же мьютекс.
    ///
    /// BUG-935 срез 81: не сбрасывает трекер, а читает изменения после собственной
    /// отметки (`changes_since`). Сброс стирал журнал значений и поколения, по которым
    /// флаш движкового потока считает свои корни: запись между базисом флаша и сбросом
    /// пропадала для флаша.
    pub fn dom_changes_reader(&self) -> impl Fn() -> DomChanges + Send + Sync + 'static {
        let touched = Arc::clone(&self.dom_touched);
        let mark = Arc::new(Mutex::new(None::<u64>));
        move || {
            let t = touched.lock().unwrap_or_else(|e| e.into_inner());
            let mut mark = mark.lock().unwrap_or_else(|e| e.into_inner());
            // Первое чтение не знает, что видел прошлый проход, — пусть каскад будет полным.
            let Some(basis) = mark.replace(t.epoch) else {
                return DomChanges { changes: Vec::new(), unattributed: true, epoch: t.epoch };
            };
            DomChanges {
                changes: t.changes_since(basis, super::style_flush::child_list_narrowing_enabled(), false),
                unattributed: t.unattributed_since(basis),
                epoch: t.epoch,
            }
        }
    }

    /// PERF-RELAYOUT-JOB: acked вариант [`Self::dom_changes_reader`] для
    /// off-thread потребителей. `read` отчитывается об изменениях с последней
    /// **подтверждённой** эпохи и НЕ двигает водяной знак; `ack(epoch)` сдвигает
    /// его только когда соответствующий layout реально применён. У обычного
    /// читателя отметка двигается самим чтением — для синхронного UI-пути это
    /// то же самое (прочитал → тут же закоммитил), а для задания, которое могут
    /// вытеснить до коммита, чтение без ack теряло бы его изменения навсегда:
    /// следующий читатель начал бы после уже «съеденной» отметки.
    pub fn dom_changes_reader_acked(&self) -> (
        impl Fn() -> DomChanges + Send + Sync + 'static,
        impl Fn(u64) + Send + Sync + 'static,
    ) {
        let touched = Arc::clone(&self.dom_touched);
        let mark = Arc::new(Mutex::new(None::<u64>));
        let read_mark = Arc::clone(&mark);
        let read = move || {
            let t = touched.lock().unwrap_or_else(|e| e.into_inner());
            let basis = *read_mark.lock().unwrap_or_else(|e| e.into_inner());
            // До первого ack покрытие неизвестно — полный каскад, как у
            // обычного читателя.
            let Some(basis) = basis else {
                return DomChanges { changes: Vec::new(), unattributed: true, epoch: t.epoch };
            };
            DomChanges {
                changes: t.changes_since(basis, super::style_flush::child_list_narrowing_enabled(), false),
                unattributed: t.unattributed_since(basis),
                epoch: t.epoch,
            }
        };
        let ack = move |epoch: u64| {
            let mut m = mark.lock().unwrap_or_else(|e| e.into_inner());
            // Монотонно: чужой более поздний коммит уже подтвердил эпоху новее.
            if m.is_none_or(|cur| epoch > cur) {
                *m = Some(epoch);
            }
        };
        (read, ack)
    }

    /// Returns `true` if `requestAnimationFrame` was called since the last call,
    /// clearing the flag. Mirrors [`crate::QuickJsRuntime::take_raf_pending`].
    pub fn take_raf_pending(&self) -> bool {
        self.raf_pending.swap(false, Ordering::Relaxed)
    }

    /// Non-consuming peek: `true` if rAF callbacks are queued.
    /// Mirrors [`crate::QuickJsRuntime::has_raf_pending`].
    pub fn has_raf_pending(&self) -> bool {
        self.raf_pending.load(Ordering::Relaxed)
    }

    /// COMPAT-HANG: ручка учёта долгих задач — оболочка по ней узнаёт о
    /// зависшем скрипте и останавливает его (`TerminateExecution`).
    #[must_use]
    pub fn stall_handle(&self) -> lumen_core::script_stall::StallHandle {
        self.stall.clone()
    }

    /// Пир-хэндл этого рантайма для `FramePeerBridge` без `Arc<Self>` —
    /// `frame_bridge::ensure_initial_frame_runtime` регистрирует его как
    /// peer читателя в слоте `parent` начального about:blank-кадра (тот
    /// `Arc`, что хранит shell в `PersistentJs`, до js-крейта не доходит).
    #[cfg(feature = "v8-backend")]
    pub(crate) fn frame_peer_handle(&self) -> Arc<dyn crate::frame_peer_bridge::FramePeerBridge> {
        Arc::new(super::eval::V8PeerHandle {
            cmd_tx: self.cmd_tx.clone(),
            serving: Arc::clone(&self.serving),
        })
    }

    /// ADR-016 M2.3: shared, lock-free handle to the rAF-pending flag.
    /// Mirrors [`crate::QuickJsRuntime::raf_pending_flag`].
    pub fn raf_pending_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.raf_pending)
    }

    /// ADR-016 M2.3: shared, lock-free handle to the DOM-dirty flag.
    /// Mirrors [`crate::QuickJsRuntime::dom_dirty_flag`].
    pub fn dom_dirty_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.dom_dirty)
    }

    /// THREAD-9 срез 5: lock-free ручка флага «есть слушатель `navigate`».
    pub fn navigate_listeners_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.navigate_listeners)
    }

    /// BUG-935 S43: shared, lock-free handle to [`Self::pseudo_styles_needed`].
    pub fn pseudo_styles_needed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.pseudo_styles_needed)
    }

    /// BUG-935 S43: shared, lock-free handle to [`Self::custom_props_needed`].
    pub fn custom_props_needed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.custom_props_needed)
    }

    /// BUG-935 срез 58: how many same-tick flushes took the incremental path
    /// (as opposed to a full relayout) since the runtime was created.
    pub fn incremental_flush_count(&self) -> u64 {
        self.incremental_flushes.load(Ordering::Relaxed)
    }

    /// BUG-935 срез 59: computed-style entries the same-tick flush left published
    /// instead of rebuilding (see `ScopedCollection::keeps_computed_style`).
    pub fn style_entries_kept_count(&self) -> u64 {
        self.style_entries_kept.load(Ordering::Relaxed)
    }

    /// BUG-935 срез 59: switch the computed-style reuse off for this runtime (what
    /// `LUMEN_NO_STYLE_SKIP=1` does process-wide) — the baseline of a differential test.
    #[doc(hidden)]
    pub fn set_style_skip_off(&self, off: bool) {
        self.style_skip_off.store(off, Ordering::Relaxed);
    }

    /// BUG-935 срез 60: shallow restyle roots the same-tick flush used — a child-list change
    /// that restyled the container and its children instead of the parent's subtree.
    pub fn shallow_roots_count(&self) -> u64 {
        self.shallow_roots_used.load(Ordering::Relaxed)
    }

    /// BUG-935 срез 60: switch the shallow roots off for this runtime (what
    /// `LUMEN_NO_SHALLOW_ROOTS=1` does process-wide) — the baseline of a differential test.
    #[doc(hidden)]
    pub fn set_shallow_roots_off(&self, off: bool) {
        self.shallow_roots_off.store(off, Ordering::Relaxed);
    }

    /// BUG-935 срез 64: restyle roots the same-tick flush took from a changed stylesheet — a
    /// `<style>` inserted (or a sheet swapped) that the incremental path absorbed instead of
    /// recascading the document.
    pub fn sheet_delta_roots_count(&self) -> u64 {
        self.sheet_delta_used.load(Ordering::Relaxed)
    }

    /// BUG-935 срез 64: switch the stylesheet delta off for this runtime (what
    /// `LUMEN_NO_SHEET_DELTA=1` does process-wide) — the baseline of a differential test.
    #[doc(hidden)]
    pub fn set_sheet_delta_off(&self, off: bool) {
        self.sheet_delta_off.store(off, Ordering::Relaxed);
    }

    /// BUG-935 срез 70: switch the pruning of unchanged subtrees inside a dirty root off for this
    /// runtime (what `LUMEN_NO_SCOPE_PRUNE=1` does process-wide) — the baseline of a differential
    /// test.
    #[doc(hidden)]
    pub fn set_scope_prune_off(&self, off: bool) {
        self.scope_prune_off.store(off, Ordering::Relaxed);
    }

    /// BUG-935 срез 78: entries in `layout_rects`, `client_rects`, `computed_styles`, `scroll_states`.
    #[doc(hidden)]
    pub fn published_cache_sizes(&self) -> [usize; 4] {
        fn len<K, V>(m: &Mutex<HashMap<K, V>>) -> usize {
            m.lock().unwrap_or_else(|e| e.into_inner()).len()
        }
        [len(&self.layout_rects), len(&self.client_rects), len(&self.computed_styles), len(&self.scroll_states)]
    }

    /// BUG-935 срез 78: evicts by the previous tree's dirty-area listing, as before the slice (differential tests).
    #[doc(hidden)]
    pub fn set_released_evict_off(&self, off: bool) {
        self.released_evict_off.store(off, Ordering::Relaxed);
    }

    /// BUG-935 срез 77: disables the scroll-extent rollup cache for this runtime (differential tests).
    #[doc(hidden)]
    pub fn set_scroll_rollup_off(&self, off: bool) {
        self.scroll_rollup_off.store(off, Ordering::Relaxed);
    }

    /// BUG-935 срез 77: `(served from the cache, walked)` skipped subtrees, summed over flushes.
    #[doc(hidden)]
    pub fn scroll_rollup_counts(&self) -> (u64, u64) {
        (self.scroll_rollup_served.load(Ordering::Relaxed), self.scroll_rollup_walked.load(Ordering::Relaxed))
    }

    /// BUG-935 срез 70: boxes the same-tick flush left alone inside a dirty root (summed over flushes).
    #[doc(hidden)]
    pub fn scope_pruned_count(&self) -> u64 {
        self.scope_pruned.load(Ordering::Relaxed)
    }

    /// BUG-935 срез 74: how many times the same-tick flush scanned the stylesheet to build its restyle index.
    #[doc(hidden)]
    pub fn node_index_build_count(&self) -> u64 {
        self.node_index_builds.load(Ordering::Relaxed)
    }

    /// BUG-935 S44: shared, lock-free handle to [`Self::computed_styles_needed`].
    pub fn computed_styles_needed_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.computed_styles_needed)
    }

    /// Replace the layout bounding-rect table with a fresh snapshot.
    /// Mirrors [`crate::QuickJsRuntime::update_layout_rects`].
    pub fn update_layout_rects(&self, rects: HashMap<u32, [f32; 4]>) {
        if std::env::var_os("LUMEN_BCR_DEBUG").is_some() {
            eprintln!("[bcr-push] update_layout_rects len={}", rects.len());
        }
        *self.layout_rects.lock().unwrap_or_else(|e| e.into_inner()) = rects;
    }

    /// Replace the scroll containers anchor-positioned boxes follow
    /// ([`lumen_layout::collect_anchor_scrollers`]); every flush refreshes them from the layout
    /// pass, a shell that publishes a tree of its own does so here.
    pub fn update_anchor_scrollers(&self, map: lumen_layout::AnchorScrollers) {
        *self.anchor_scrollers.lock().unwrap_or_else(|e| e.into_inner()) = map;
    }

    /// Replace the per-fragment client-rect table (BUG-1007) backing
    /// `getClientRects()`/`getBoxQuads()`. Called alongside
    /// [`Self::update_layout_rects`] wherever the shell pushes fresh geometry.
    pub fn update_client_rects(&self, rects: HashMap<u32, Vec<[f32; 4]>>) {
        *self.client_rects.lock().unwrap_or_else(|e| e.into_inner()) = rects;
        // GAP-HLHITTEST: the text-fragment table is derived from a flush
        // tree, not pushed here — mark it stale so the next
        // `highlightsFromPoint()` re-collects against the new layout.
        self.text_frags_collected.store(false, std::sync::atomic::Ordering::Relaxed);
        self.pseudo_rects_collected.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Replace the sticky-geometry table (BUG-1468) backing the read-time stuck
    /// shift of `getBoundingClientRect`/`getClientRects`/`getBoxQuads`. Called
    /// alongside [`Self::update_layout_rects`] wherever the shell pushes fresh geometry.
    pub fn update_sticky_geoms(&self, geoms: HashMap<u32, lumen_layout::StickyGeom>) {
        *self.sticky_geoms.lock().unwrap_or_else(|e| e.into_inner()) = geoms;
    }

    /// Replace the `LayoutBox` tree snapshot backing `elementFromPoint`/
    /// `elementsFromPoint` (BUG-464/BUG-477). Called alongside
    /// [`Self::update_layout_rects`] wherever the shell pushes fresh geometry.
    pub fn update_hit_test_tree(&self, tree: Arc<lumen_layout::LayoutBox>) {
        *self.hit_test_tree.lock().unwrap_or_else(|e| e.into_inner()) = Some(tree);
        self.hit_tree_stale.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Update the current viewport dimensions.
    /// Mirrors [`crate::QuickJsRuntime::update_viewport_size`].
    pub fn update_viewport_size(&self, width: f32, height: f32) {
        *self.viewport_size.lock().unwrap_or_else(|e| e.into_inner()) = [width, height];
    }

    /// Update the current page zoom factor (Ctrl+=/Ctrl+-/Ctrl+0). No longer
    /// backs `window.visualViewport.scale` as of GAP-VVPORT срез 3 — see
    /// [`Self::update_meta_viewport_scale`].
    pub fn update_zoom_factor(&self, zoom: f32) {
        let changed = {
            let mut g = self.zoom_factor.lock().unwrap_or_else(|e| e.into_inner());
            let changed = (*g - zoom).abs() > f32::EPSILON;
            *g = zoom;
            changed
        };
        // UX-ZOOM: a zoom step reflows the layout viewport, so the page sees
        // `resize` (the caller pushed the new viewport size just before this).
        if changed {
            let _ = self.eval(
                "if(typeof _lumen_fire_window_resize_event==='function')_lumen_fire_window_resize_event();",
            );
        }
    }

    /// Update `<meta name=viewport initial-scale>` of the current document,
    /// backing `window.visualViewport.scale`/`width`/`height` (GAP-VVPORT
    /// срез 3). `1.0` when the page has no viewport meta or omits
    /// `initial-scale`.
    pub fn update_meta_viewport_scale(&self, scale: f32) {
        *self.meta_viewport_scale.lock().unwrap_or_else(|e| e.into_inner()) = scale;
    }

    /// Push the page's current stylesheet for CSSOM-4/BUG-493's synchronous
    /// flush-on-read. Call once after CSS parsing — before running the
    /// page's own scripts on first navigation, so even a top-level
    /// `<script>` that runs at initial parse time has something to flush
    /// against — and again whenever the stylesheet is re-parsed, mirroring
    /// [`Self::update_viewport_size`]'s shape.
    pub fn update_stylesheet(&self, sheet: Arc<lumen_css_parser::Stylesheet>) {
        *self
            .flush_stylesheet
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(sheet);
    }

    /// BUG-1306: push the page's loaded `@font-face` web fonts so the same-tick
    /// flush measures with them. Called when a font finishes loading — the
    /// replacement is a cheap `Vec` write, and it marks the flush stale so the
    /// next geometry/computed-style read recomputes with the fresh faces.
    pub fn update_web_fonts(&self, fonts: Vec<lumen_paint::WebFontFace>) {
        *self.web_fonts.lock().unwrap_or_else(|e| e.into_inner()) = fonts;
        self.flush_stale.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Drain lazy image load requests queued by JS.
    /// Mirrors [`crate::QuickJsRuntime::take_lazy_image_requests`].
    pub fn take_lazy_image_requests(&self) -> Vec<(u32, String)> {
        std::mem::take(&mut *self.lazy_img_requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Replace the scroll-state table with a fresh snapshot from the layout tree.
    /// Mirrors [`crate::QuickJsRuntime::update_scroll_states`].
    pub fn update_scroll_states(&self, states: HashMap<u32, [f32; 4]>) {
        let mut cur = self.scroll_states.lock().unwrap_or_else(|e| e.into_inner());
        let moved = states
            .iter()
            .any(|(k, v)| cur.get(k).map_or(v[0] != 0.0 || v[1] != 0.0, |o| o[0] != v[0] || o[1] != v[1]));
        *cur = states;
        drop(cur);
        if moved {
            super::style_flush::note_scroll_moved(&self.flush_stylesheet, &self.dom_touched, &self.flush_stale);
        }
    }

    /// Drain JS-initiated scroll requests queued by `_lumen_request_scroll`.
    /// Mirrors [`crate::QuickJsRuntime::take_scroll_requests`].
    pub fn take_scroll_requests(&self) -> Vec<(u32, f32, f32)> {
        std::mem::take(&mut *self.pending_scrolls.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain JS page-level scroll requests from `window.scrollTo/scrollBy`.
    /// Mirrors [`crate::QuickJsRuntime::take_page_scroll_requests`].
    pub fn take_page_scroll_requests(&self) -> Vec<(f32, bool)> {
        std::mem::take(&mut *self.pending_page_scrolls.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Текущие «eventual scroll position» smooth-анимаций шима
    /// (`container NodeId::raw()` → `(tx, ty)`), как их прислал
    /// `_lumen_smooth_targets`. Клон, не дренаж: карта — зеркало состояния,
    /// а не очередь; пустая после завершения последней анимации.
    pub fn smooth_scroll_targets(&self) -> Vec<(u32, f32, f32)> {
        self.smooth_scroll_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(&k, &(x, y))| (k, x, y))
            .collect()
    }

    /// Update the page scroll Y exposed to JS `window.scrollY`/`pageYOffset`.
    ///
    /// Returns `true` when the position actually moved since the last call, so
    /// the caller can run CSSOM-View §14 «run the scroll steps» for the
    /// viewport (BUG-821). The previous value is kept here, per runtime, i.e.
    /// per document: a navigation builds a fresh runtime whose stored position
    /// is 0, so resetting the shell's `scroll_y` to the top cannot report a
    /// change against the *outgoing* document's position.
    pub fn set_page_scroll_y(&self, y: f32) -> bool {
        let mut cur = self.page_scroll_y.lock().unwrap_or_else(|e| e.into_inner());
        let moved = (*cur - y).abs() > f32::EPSILON;
        *cur = y;
        drop(cur);
        if moved {
            super::style_flush::note_scroll_moved(&self.flush_stylesheet, &self.dom_touched, &self.flush_stale);
        }
        moved
    }

    /// Drain the horizontal page scroll request queued by `window.scrollTo`
    /// (SMOOTH-SCROLL): the last instant `x` since the previous drain.
    pub fn take_page_scroll_x_request(&self) -> Option<f32> {
        self.page_scroll_x.lock().unwrap_or_else(|e| e.into_inner()).pending.take()
    }

    /// `x` twin of [`Self::set_page_scroll_y`]: pushes the applied horizontal
    /// page scroll and reports whether it moved (a `scroll` event is due).
    pub fn set_page_scroll_x(&self, x: f32) -> bool {
        let mut cur = self.page_scroll_x.lock().unwrap_or_else(|e| e.into_inner());
        let moved = (cur.committed - x).abs() > f32::EPSILON;
        cur.committed = x;
        drop(cur);
        if moved {
            super::style_flush::note_scroll_moved(&self.flush_stylesheet, &self.dom_touched, &self.flush_stale);
        }
        moved
    }

    /// Fire a non-bubbling `scroll` Event on the DOM element identified by `nid`.
    /// Mirrors [`crate::QuickJsRuntime::fire_element_scroll`].
    pub fn fire_element_scroll(&self, nid: u32) {
        let script = format!(
            "if(typeof _lumen_fire_scroll_on_element==='function')\
             _lumen_fire_scroll_on_element({nid});"
        );
        self.eval(&script).ok();
    }

    /// Fire a non-bubbling `scroll` Event on the `window` object (page scroll).
    /// Mirrors [`crate::QuickJsRuntime::fire_window_scroll`].
    pub fn fire_window_scroll(&self) {
        self.eval(
            "if(typeof _lumen_fire_window_scroll_event==='function')\
             _lumen_fire_window_scroll_event();"
        ).ok();
    }

    /// BUG-822: decide whether this rendering update owes a `scrollend` on the
    /// viewport, and clear the debt when it does.
    ///
    /// `moved` is [`Self::set_page_scroll_y`]'s answer for this update;
    /// `settled` says nothing is still driving the scroll (no smooth animation,
    /// no touch momentum, no scrollbar drag in progress). An instant scroll is
    /// therefore `moved && settled` and gets `scroll` + `scrollend` in the same
    /// frame, which CSSOM-View §14 allows; an animated one accumulates the debt
    /// while it runs and pays it on the update that stops moving the page —
    /// including the case where the last frame of touch momentum happens to
    /// clamp at the edge and moves nothing at all.
    pub fn page_scrollend_due(&self, moved: bool, settled: bool) -> bool {
        let mut pending = self.page_scroll_end_pending.lock().unwrap_or_else(|e| e.into_inner());
        if !settled {
            *pending |= moved;
            return false;
        }
        let due = moved || *pending;
        *pending = false;
        due
    }

    /// Fire a non-bubbling `scrollend` Event on the DOM element identified by `nid`.
    pub fn fire_element_scrollend(&self, nid: u32) {
        let script = format!(
            "if(typeof _lumen_fire_scrollend_on_element==='function')\
             _lumen_fire_scrollend_on_element({nid});"
        );
        self.eval(&script).ok();
    }

    /// Fire a non-bubbling `scrollend` Event on the `window` object (page scroll).
    pub fn fire_window_scrollend(&self) {
        self.eval(
            "if(typeof _lumen_fire_window_scrollend_event==='function')\
             _lumen_fire_window_scrollend_event();"
        ).ok();
    }

    /// Fire a CSS Scroll Snap L2 `snapchanging` event on a scroll container.
    /// Mirrors [`crate::QuickJsRuntime::fire_snap_changing`].
    pub fn fire_snap_changing(&self, nid: u32, block: Option<u32>, inline: Option<u32>) {
        self.fire_snap_event("_lumen_fire_snap_changing", nid, block, inline);
    }

    /// Fire a CSS Scroll Snap L2 `snapchanged` event on a scroll container.
    /// Mirrors [`crate::QuickJsRuntime::fire_snap_changed`].
    pub fn fire_snap_changed(&self, nid: u32, block: Option<u32>, inline: Option<u32>) {
        self.fire_snap_event("_lumen_fire_snap_changed", nid, block, inline);
    }

    /// Shared dispatch path for the snap events.
    /// Mirrors [`crate::QuickJsRuntime::fire_snap_event`].
    fn fire_snap_event(&self, func: &str, nid: u32, block: Option<u32>, inline: Option<u32>) {
        let blk = match block {
            Some(b) => format!("_lumen_make_element({b})"),
            None => "null".to_string(),
        };
        let inl = match inline {
            Some(i) => format!("_lumen_make_element({i})"),
            None => "null".to_string(),
        };
        let script = format!(
            "if(typeof {func}==='function'&&typeof _lumen_make_element==='function')\
             {func}({nid},{blk},{inl});"
        );
        self.eval(&script).ok();
    }

    /// Push a fresh snapshot of computed CSS styles into the JS runtime.
    /// Mirrors [`crate::QuickJsRuntime::update_computed_styles`].
    pub fn update_computed_styles(&self, styles: HashMap<u32, HashMap<String, String>>) {
        self.update_style_maps(styles.into_iter().map(|(node, props)| (node, props.into())).collect());
    }

    /// [`Self::update_computed_styles`] for the entries the layout collectors publish
    /// ([`lumen_layout::StyleMap`]: a shared base plus the box's own overrides).
    pub fn update_style_maps(&self, styles: HashMap<u32, lumen_layout::StyleMap>) {
        *self.computed_styles.lock().unwrap_or_else(|e| e.into_inner()) = styles;
    }

    /// Whether `snapshot` disagrees with the live interactive mirrors — i.e.
    /// the layout that produced a style-snapshot push ran before the latest
    /// focus/hover/active/modality change.
    pub fn interactive_snapshot_stale(&self, snapshot: InteractiveStyleSnapshot) -> bool {
        let (hover, focus, active, kb_focus, kb_active) = snapshot;
        // Зеркала хранят nid в том виде, в каком их pushed `_lumen_request_*`
        // (raw) и `notify_*` (index) — нормализуем через `NodeId`, чтобы
        // сравнение с index-снимком shell'а не давало ложных срабатываний
        // на переиспользованных слотах арены.
        let to_index = |v: u32| lumen_dom::NodeId::from_raw(v).index() as u32;
        let cur_focus = (*self.focused_nid.lock().unwrap_or_else(|e| e.into_inner()))
            .map(&to_index);
        let cur_hover = (*self.hovered_nid.lock().unwrap_or_else(|e| e.into_inner()))
            .map(&to_index);
        let cur_active = (*self.active_nid.lock().unwrap_or_else(|e| e.into_inner()))
            .map(|(n, k)| (to_index(n), k));
        let cur_kb_focus = self.keyboard_focus.load(Ordering::Relaxed);
        // Модальность фокуса влияет только на `:focus-visible` — при отсутствии
        // фокуса с обеих сторон её расхождение стилей не меняет.
        cur_focus != focus
            || cur_hover != hover
            || cur_active != active.map(|a| (a, kb_active))
            || (focus.is_some() && cur_kb_focus != kb_focus)
    }

    /// Re-arm the style caches after a stale interactive snapshot was dropped:
    /// the next `maybe_flush` must recompute against the live interactive
    /// state instead of serving the rejected push's entries.
    pub fn note_stale_interactive_snapshot(&self) {
        for flag in [
            &self.computed_styles_needed,
            &self.pseudo_styles_needed,
            &self.custom_props_needed,
        ] {
            flag.store(true, Ordering::Relaxed);
        }
        for flag in [
            &self.computed_styles_collected,
            &self.pseudo_styles_collected,
            &self.custom_props_collected,
        ] {
            flag.store(false, Ordering::Relaxed);
        }
    }

    /// Merge per-frame animated `opacity`/`transform` overrides into
    /// [`Self::computed_styles`] in place (GAP-CSSANIM срез 3), so
    /// `getComputedStyle()` reflects the live interpolated value during an
    /// active CSS transition/animation instead of only the last full-layout
    /// snapshot [`Self::update_computed_styles`] replaced wholesale. Called
    /// once per frame, right after the schedulers tick — a subsequent
    /// `update_computed_styles` (from the next real relayout) naturally
    /// overwrites these entries with the settled value, which is correct
    /// once the animation is no longer ticking.
    pub fn patch_animated_computed_styles(&self, patches: &HashMap<u32, HashMap<String, String>>) {
        let mut styles = self.computed_styles.lock().unwrap_or_else(|e| e.into_inner());
        for (node, props) in patches {
            let entry = styles.entry(*node).or_default();
            for (prop, value) in props {
                let marker = lumen_layout::animated_marker_key(prop);
                // CSSANIM-MODEL-2 S4: remember what the first frame of this animation
                // displaced, so `settle_animated_computed_styles` can put it back. A
                // republished snapshot drops the marker (and the saved value) with it.
                if entry.get(&marker).is_none() {
                    let settled = entry.get(prop).cloned().unwrap_or_default();
                    entry.insert(lumen_layout::settled_animated_key(prop), settled);
                }
                entry.insert(prop.clone(), value.clone());
                // BUG-1293: tell the JS read-time transition overlay this value is the
                // scheduler's, not a style change (see `animated_marker_key`).
                entry.insert(marker, "1".to_string());
            }
        }
    }

    /// Put the settled style back for `node` — `animation.cancel()` handed the element back
    /// to its own computed style, so the frame loop's animated `opacity`/`transform`/colours/
    /// `height` stop being what `getComputedStyle()` answers (CSSANIM-MODEL-2 S4). Called
    /// synchronously from the JS `cancel()` that queued the scheduler command: WPT reads the
    /// transform in the very same task.
    pub fn settle_animated_computed_styles(&self, node: u32) {
        let mut styles = self.computed_styles.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = styles.get_mut(&node) {
            lumen_layout::settle_animated_style(entry);
        }
    }

    /// Push a fresh snapshot of computed CSS pseudo-element styles into the JS
    /// runtime (CSSOM-6/BUG-490), keyed by `(node, pseudo name)`. Published
    /// from the same places as [`Self::update_computed_styles`].
    pub fn update_pseudo_computed_styles(
        &self,
        styles: PseudoComputedStyles,
    ) {
        *self
            .pseudo_computed_styles
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = styles;
    }

    /// Push a fresh snapshot of resolved CSS custom properties into the JS
    /// runtime, feeding `getComputedStyle(el).getPropertyValue('--x')`
    /// (BUG-732). Published from the same places as
    /// [`Self::update_computed_styles`] — a page whose custom properties are
    /// never pushed answers `""` for every variable.
    pub fn update_custom_properties(&self, props: CustomPropertySnapshot) {
        *self
            .custom_properties
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = props;
    }

    /// Push a fresh per-`<style>`/`<link rel=stylesheet>` node registry into
    /// the JS runtime (CSSOM-1 срез 3) — `document.styleSheets`/
    /// `element.sheet`/`CSSStyleSheet.cssRules` read this.
    ///
    /// BUG-493: запись, чей узел уже есть в реестре с тем же разобранным
    /// текстом, остаётся прежней — иначе правки `insertRule`, сделанные
    /// скриптом до этого пуша, пропали бы из `cssRules` (в журнал они
    /// записаны и в каскад попадают в любом случае). Пуш считается сверенным
    /// с текущим DOM: шелл строит реестр из того же документа, между сборкой
    /// и пушем скрипты не выполняются.
    pub fn update_stylesheet_nodes(&self, entries: Vec<lumen_css_parser::StylesheetNodeEntry>) {
        let mut nodes = self
            .stylesheet_nodes
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut old: HashMap<u32, lumen_css_parser::StylesheetNodeEntry> =
            nodes.drain(..).map(|e| (e.node, e)).collect();
        *nodes = entries
            .into_iter()
            .map(|e| match old.remove(&e.node) {
                Some(prev) if prev.sheet.source() == e.sheet.source() => {
                    // `SheetSync::sync` собирает `<style>`-записи голым
                    // `parse` — без `import_sheets` (сетевых фетчей у JS-стороны
                    // нет). Текст совпал ⇒ разрешение импортов то же, поэтому
                    // записи шелла (`CSSImportRule.styleSheet`) можно донести
                    // в прежний лист, не трогая его CSSOM-дерево/журнал.
                    if prev.sheet.import_sheets.is_empty() && !e.sheet.import_sheets.is_empty() {
                        let mut sheet = (*prev.sheet).clone();
                        sheet.import_sheets = e.sheet.import_sheets.clone();
                        lumen_css_parser::StylesheetNodeEntry {
                            node: prev.node,
                            sheet: std::sync::Arc::new(sheet),
                            disabled: prev.disabled,
                        }
                    } else {
                        prev
                    }
                }
                _ => e,
            })
            .collect();
        // JS-загрузчик `<link>` (`_lumen_link_prepare` → `_lumen_link_claim_load`)
        // регистрирует лист через `register_loaded_link` — шелл его байты не
        // видел, и пуши реестра шелла такой записи не содержат. Оставшиеся в
        // `old` узлы, которые всё ещё живой подключённый `<link>`, сохраняем:
        // иначе пуш по другому листу стирал бы `document.styleSheets`-запись
        // claimed-линка. `sheet_synced` при этом не помечаем сверенным —
        // следующий `SheetSync::sync` выстроит порядок по владельцам DOM.
        let mut preserved = false;
        if let Some(sync) = self
            .sheet_sync
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            && let Ok(doc) = sync.doc.try_lock()
        {
            for entry in old.into_values() {
                let id = lumen_dom::NodeId::from_raw(entry.node);
                if doc.contains_id(id)
                    && doc.is_connected(id)
                    && doc.get(id).element_name().is_some_and(|n| n.local == "link")
                {
                    nodes.push(entry);
                    preserved = true;
                }
            }
        }
        drop(nodes);
        let dom_epoch = self
            .dom_touched
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .epoch;
        *self.sheet_synced.lock().unwrap_or_else(|e| e.into_inner()) =
            if preserved { None } else { Some(dom_epoch) };
        self.shadow_sheet_owners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// BUG-493: поколение журнала CSSOM-правок — меняется при каждом
    /// `insertRule`/`deleteRule`/записи `.style` в лист `<style>`/`<link>` и
    /// когда правки выбрасываются (сменился текст `<style>`). Шелл сравнивает
    /// его со своим на релейауте и пересобирает каскад через
    /// [`Self::patch_cascade`].
    pub fn cssom_epoch(&self) -> u64 {
        self.cascade_source().cssom_epoch()
    }

    /// BUG-493: `sheet` (каскад шелла, собранный из текста `<style>`/`<link>`)
    /// плюс CSSOM-правки страницы и правила `<style>`, наполненных только
    /// через `insertRule`. `None` — накладывать нечего. См.
    /// [`super::sheet_sync::patched_cascade`].
    ///
    /// Запоминает пару «ревизия результата → исходный лист»: шелл потом
    /// отдаёт результат обратно как лист синхронного флаша
    /// ([`Self::update_stylesheet`]), и флаш по ревизии узнаёт, что правки в
    /// нём уже есть, и накладывает их на исходный лист, а не второй раз.
    pub fn patch_cascade(
        &self,
        sheet: &lumen_css_parser::Stylesheet,
    ) -> Option<lumen_css_parser::Stylesheet> {
        self.cascade_source().patch_cascade(sheet)
    }

    /// BUG-493: ручка каскада для шелла, работающая с любого потока — см.
    /// [`super::sheet_sync::CascadeSource`].
    pub fn cascade_source(&self) -> super::sheet_sync::CascadeSource {
        super::sheet_sync::CascadeSource {
            sync: Arc::clone(&self.sheet_sync),
            epoch: Arc::clone(&self.cssom_epoch),
            constructed: Arc::clone(&self.constructed_stylesheets),
            adopted: Arc::clone(&self.adopted_stylesheets),
        }
    }

    /// CSSOM-5 срез 2 (BUG-897): cheap change detector for
    /// `document.adoptedStyleSheets` — see
    /// `install::constructed_stylesheets::document_adopted_fingerprint`.
    pub fn document_adopted_fingerprint(&self) -> u64 {
        super::install::document_adopted_fingerprint(&self.constructed_stylesheets, &self.adopted_stylesheets)
    }

    /// CSSOM-5 срез 2: merged content of `document.adoptedStyleSheets`'s
    /// enabled sheets — see
    /// `install::constructed_stylesheets::document_adopted_stylesheet`.
    pub fn document_adopted_stylesheet(&self) -> Option<lumen_css_parser::Stylesheet> {
        super::install::document_adopted_stylesheet(&self.constructed_stylesheets, &self.adopted_stylesheets)
    }

    /// Update `document.hidden` / `document.visibilityState` and fire
    /// `visibilitychange` on both `document` and `window`.
    /// Mirrors [`crate::QuickJsRuntime::set_document_visibility`].
    pub fn set_document_visibility(&self, hidden: bool) {
        let script = if hidden {
            "_lumen_apply_visibility(true)"
        } else {
            "_lumen_apply_visibility(false)"
        };
        self.eval(script).ok();
    }

    /// Drain all popup window requests queued by JS `window.open(...)`.
    /// Mirrors [`crate::QuickJsRuntime::take_window_open_requests`].
    pub fn take_window_open_requests(&self) -> Vec<PopupRequest> {
        std::mem::take(&mut *self.window_open_requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// PRISM-21: drain the `location.origin` of every autoplay start the
    /// site-permission gate blocked since the last call.
    pub fn take_autoplay_blocks(&self) -> Vec<String> {
        std::mem::take(&mut *self.autoplay_blocks.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain all `console.log/warn/error` messages queued since the last call.
    /// Mirrors [`crate::QuickJsRuntime::take_console_messages`].
    pub fn take_console_messages(&self) -> Vec<(u8, String)> {
        std::mem::take(&mut *self.console_messages.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain `history.pushState`/`history.replaceState` URL-update notifications.
    /// Mirrors [`crate::QuickJsRuntime::take_history_url_updates`].
    pub fn take_history_url_updates(&self) -> Vec<HistoryUrlUpdate> {
        std::mem::take(&mut *self.pending_history_url_updates.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain script-constructed `FontFace`s that became render-eligible since
    /// the last call (FONTLOAD-6, BUG-467): `.load()` validated their bytes
    /// while they were already a member of some `FontFaceSet`. Called once
    /// per frame by the shell, which registers each into `page_font_registry`
    /// and triggers the FOUT→FOIT relayout swap.
    pub fn take_pending_scripted_font_faces(&self) -> Vec<crate::dom::ScriptedFontFaceEntry> {
        std::mem::take(&mut *self.pending_scripted_font_faces.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain all `history.go(n)`/back/forward traversal deltas queued by JS.
    /// Mirrors [`crate::QuickJsRuntime::take_history_traversals`].
    pub fn take_history_traversals(&self) -> Vec<i32> {
        std::mem::take(&mut *self.pending_history_traversals.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain all Navigation API update requests queued by `_lumen_navigation_request`.
    /// Mirrors [`crate::QuickJsRuntime::take_nav_updates`].
    pub fn take_nav_updates(&self) -> Vec<crate::dom::NavUpdate> {
        std::mem::take(&mut *self.pending_navigation_updates.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain `NavigateEvent` intercept results queued during event dispatch.
    /// Mirrors [`crate::QuickJsRuntime::take_nav_intercept_result`].
    pub fn take_nav_intercept_result(&self) -> Vec<(bool, bool)> {
        std::mem::take(&mut *self.pending_nav_intercepted.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain all fullscreen requests queued by `element.requestFullscreen()`/`exitFullscreen()`.
    /// Mirrors [`crate::QuickJsRuntime::take_fullscreen_requests`].
    pub fn take_fullscreen_requests(&self) -> Vec<FullscreenRequest> {
        std::mem::take(&mut *self.fullscreen_requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain the `CSSAnimation` clock commands (`cancel`/`play`/seek) queued by
    /// `_lumen_css_motion_cmd` since the last call, for the shell's per-frame
    /// `AnimationScheduler::apply_cmd`.
    pub fn take_css_motion_cmds(&self) -> Vec<crate::dom::CssMotionCmd> {
        std::mem::take(&mut *self.css_motion_cmds.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain CSS View Transition events queued by `document.startViewTransition()` natives.
    /// Mirrors [`crate::QuickJsRuntime::take_view_transition_events`].
    pub fn take_view_transition_events(&self) -> Vec<crate::view_transitions::ViewTransitionEvent> {
        std::mem::take(
            &mut *self.view_transition_events.lock().unwrap_or_else(|e| e.into_inner()),
        )
    }

    /// Drain JS dialog focus requests queued by `_lumen_request_focus`/`_lumen_request_blur`.
    /// Mirrors [`crate::QuickJsRuntime::take_focus_requests`].
    pub fn take_focus_requests(&self) -> Vec<Option<u32>> {
        std::mem::take(&mut *self.pending_focus_requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Drain UA-picker requests queued by `_lumen_request_picker`.
    pub fn take_picker_requests(&self) -> Vec<u32> {
        std::mem::take(&mut *self.pending_picker_requests.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// BUG-560: record the shell's current focus target on the engine thread's
    /// own mirror ([`Self::focused_nid`]), so a same-tick `:focus`/`:focus-within`
    /// read agrees with a focus change the shell just applied (click, Tab) even
    /// before/without any `_lumen_request_focus` round trip. Called from
    /// `notify_focus_changed`, which already runs this echo for every shell-side
    /// focus change.
    pub fn set_focused_nid(&self, nid: Option<u32>) {
        *self.focused_nid.lock().unwrap_or_else(|e| e.into_inner()) = nid;
    }

    /// BUG-1458: record the node under the pointer on the engine thread's own
    /// mirror ([`Self::hovered_nid`]) — the `:hover` counterpart of
    /// [`Self::set_focused_nid`]. Called from `notify_hover_changed` each time
    /// the shell's hit test changes the hovered node.
    pub fn set_hovered_nid(&self, nid: Option<u32>) {
        *self.hovered_nid.lock().unwrap_or_else(|e| e.into_inner()) = nid;
    }

    /// CSS `:active`: record the shell's pressed-element target on the engine
    /// thread's own mirror ([`Self::active_nid`]) — the `:active` counterpart
    /// of [`Self::set_focused_nid`]. `keyboard` mirrors the shell's
    /// `active_from_keyboard` (Selectors L4 §9.2 ancestor propagation applies
    /// only to the pointing-device clause). Called from
    /// `notify_active_changed` each time the shell's `active_nid` changes.
    pub fn set_active_nid(&self, nid: Option<u32>, keyboard: bool) {
        *self.active_nid.lock().unwrap_or_else(|e| e.into_inner()) =
            nid.map(|n| (n, keyboard));
    }

    /// CSS UI L4 §3.3: record whether the shell's current focus came from the
    /// keyboard on the engine thread's own mirror ([`Self::keyboard_focus`]) —
    /// the `:focus-visible` counterpart of [`Self::set_focused_nid`]. Called
    /// from `notify_keyboard_focus` each time the shell's input modality
    /// changes (Tab/arrows/typing vs pointer press).
    pub fn set_keyboard_focus(&self, keyboard: bool) {
        self.keyboard_focus.store(keyboard, Ordering::Relaxed);
    }

    /// CSS Overflow L5 §3.3: record the focused scroll-control
    /// pseudo-element on the engine thread's own mirror
    /// ([`Self::pseudo_focus`]) — `(origin index, PseudoKind as u8, container
    /// index)`, `None` for ordinary element focus. Called from
    /// `notify_pseudo_focus` alongside every shell-side focus change.
    pub fn set_pseudo_focus(&self, pf: Option<(u32, u8, u32)>) {
        *self.pseudo_focus.lock().unwrap_or_else(|e| e.into_inner()) = pf;
    }

    /// CSS Overflow L5 §2.1: record the shell's explicit `::scroll-marker`
    /// current-target map (`container.raw()` → `target.raw()`) — the flush
    /// resolves `:target-*` relations over its own fresh tree with it.
    pub fn set_shell_marker_targets(&self, targets: HashMap<u32, u32>) {
        *self
            .shell_marker_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = targets;
    }

    /// Returns the DOM node nid that currently holds pointer capture (pointer_id=1).
    ///
    /// Shell calls this before dispatching pointer events to redirect them to the
    /// capture target instead of the hit-tested element (W3C Pointer Events L3 §4.1).
    /// Returns `None` when no capture is active. Mirrors [`crate::QuickJsRuntime::pointer_capture_nid`].
    pub fn pointer_capture_nid(&self) -> Option<u32> {
        *self.pointer_capture_nid.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Release the active pointer capture, returning the former capture target nid.
    ///
    /// Called by the shell implicitly on `pointerup`/`pointercancel` per spec §4.1.
    /// Returns `None` if no capture was active. Mirrors [`crate::QuickJsRuntime::take_pointer_capture`].
    pub fn take_pointer_capture(&self) -> Option<u32> {
        self.pointer_capture_nid.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// Test-only: run `f` on the JS thread and return its result. Gives module
    /// test suites (e.g. `canvas2d::tests_v8`) a way to inspect `thread_local!`
    /// state that has no JS-visible getter native — the JS thread owns its own
    /// thread-local instance, distinct from the test's calling thread. Mirrors
    /// [`Self::flush_canvas_updates`], generalized.
    #[cfg(test)]
    pub(crate) fn run_for_test<R: Send>(&self, f: impl FnOnce() -> R + Send) -> R {
        self.run(move |_inner| f())
    }

    /// Drain dirty `<canvas>` 2D buffers for GPU re-upload. Mirrors
    /// [`crate::QuickJsRuntime::flush_canvas_updates`]. Must run on the JS
    /// thread since `canvas2d`'s `CANVASES`/`DIRTY` registries are `thread_local!`.
    pub fn flush_canvas_updates(&self) -> Vec<(u32, u32, u32, Vec<u8>)> {
        self.run(|_inner| crate::canvas2d::flush_dirty())
    }

    /// Hand the paint worklet the `background-image: paint()` layers of the laid-out
    /// page (replaces the previous set). The bitmaps are drawn lazily by
    /// [`Self::flush_paint_images`].
    pub fn set_paint_jobs(&self, jobs: &[lumen_core::PaintRequest]) {
        let json = crate::paint_worklet::jobs_to_json(jobs);
        // The JSON goes in as a JS string literal (JSON is a JS string once quoted again).
        let quoted = serde_json::Value::String(json).to_string();
        self.eval(&format!("__lumen_paint_set_requests({quoted});")).ok();
    }

    /// Run the paint worklet over the current [`Self::set_paint_jobs`] layers and drain
    /// the bitmaps it (re)drew: `(image key, width, height, rgba)`. A layer whose
    /// `inputProperties`, arguments and size did not change since the last call is not
    /// redrawn, so an idle page returns an empty vec.
    pub fn flush_paint_images(&self) -> Vec<lumen_core::PaintImage> {
        self.eval("__lumen_paint_flush();").ok();
        self.run(|_inner| crate::paint_worklet::take_published())
    }

    /// Register decoded `<img>` bitmaps for canvas `drawImage`, keyed by node id.
    ///
    /// Mirrors [`crate::QuickJsRuntime::register_img_bitmaps`]: the shell calls it
    /// after `fetch_and_decode_images` so `drawImage(imgElement, …)` can read the
    /// decoded pixels out of [`crate::img_bitmap_store`]. The store is
    /// `thread_local!`, so the writes must happen on the JS thread — hence `run`.
    /// The `Arc` is shared with the shell's decode cache (no pixel copy, BUG-272
    /// срез 20); previous contents are cleared first (navigation-scoped). The
    /// `bool` is GAP-CANVASORIGIN's cross-origin bit — `true` taints any
    /// canvas that later draws this bitmap.
    pub fn register_img_bitmaps(&self, bitmaps: Vec<(u32, Arc<lumen_image::Image>, bool)>) {
        self.run(move |_inner| {
            crate::img_bitmap_store::clear_img_bitmaps();
            for (nid, image, tainted) in bitmaps {
                crate::img_bitmap_store::set_img_bitmap(nid, image, tainted);
            }
        });
    }

    /// Register (or overwrite) a single decoded `<img>` bitmap without clearing
    /// the rest of the store — BUG-938: the shell calls this whenever an image
    /// decodes OUTSIDE the initial parse pass (streaming, script-inserted
    /// `<img>`, a script `src` re-point), which [`Self::register_img_bitmaps`]'s
    /// clear-then-fill shape cannot cover incrementally. The store is
    /// `thread_local!` (JS thread), hence `run`.
    pub fn set_img_bitmap(&self, nid: u32, image: Arc<lumen_image::Image>, tainted: bool) {
        self.run(move |_inner| {
            crate::img_bitmap_store::set_img_bitmap(nid, image, tainted);
        });
    }

    /// BUG-480 срез 3: зарегистрировать загруженный под-документ `<iframe>` для доступа из
    /// JS родителя через `contentWindow`/`contentDocument`
    /// ([`crate::frame_bridge`]).
    ///
    /// Вызывается shell-ом после загрузки ребёнка и **до** диспатча trusted
    /// `load` на хосте — обработчики родителя вправе прочитать фасады прямо из
    /// обработчика. `accessible=false` (cross-origin / opaque sandbox)
    /// регистрирует биндинг без доступа к содержимому: `contentWindow`
    /// существует, `contentDocument` и все нативы чтения пусты.
    ///
    /// BUG-480 срез 19: повторный вызов для ТОГО ЖЕ хоста (навигация фрейма)
    /// ЗАМЕЩАЕТ биндинг на месте, а не добавляет второй. Иначе поиск по
    /// `host_nid` — а он берёт первое совпадение (`_lumen_frame_binding`) —
    /// вечно отдавал бы выброшенный документ, `window.length` рос бы на
    /// каждую навигацию, и `window[i]` разъехался бы с порядком документа.
    /// Сохранение ИНДЕКСА здесь и есть содержательная часть: вложенный
    /// browsing context при навигации остаётся тем же, меняется его документ.
    ///
    /// BUG-1198: `opaque` — у документа непрозрачное происхождение (`sandbox`
    /// без `allow-same-origin`): его сообщения приходят с `origin === "null"`
    /// и одной на документ идентичностью для `Origin.from(event)`. Повторная
    /// регистрация того же `doc` эту идентичность сохраняет.
    #[allow(clippy::too_many_arguments)]
    pub fn register_frame_document(
        &self,
        host_nid: u32,
        doc: Arc<Mutex<lumen_dom::Document>>,
        url: String,
        name: Option<String>,
        accessible: bool,
        opaque: bool,
        peer: Option<Arc<dyn crate::frame_peer_bridge::FramePeerBridge>>,
    ) {
        let registry = Arc::clone(&self.frame_docs);
        // FRAME-остаток: мутация реестра — НЕ на JS-потоке страницы. Рендер
        // страницы может СИНХРОННО ждать готовности кадра (живой Cloudflare
        // Turnstile: render() крутит цикл опроса contentWindow/contentDocument),
        // и постановка регистрации в очередь к занятому JS-потоку навсегда
        // задержала бы и её, и сам ожидаемый ответ — взаимное ожидание.
        // Реестр — общий `Arc<Mutex>` (`frame_bridge`), upsert
        // потокобезопасен с любого потока; на JS-поток едет только установка
        // индексных/именованных доступников окна, и то не вместо ожидания.
        let idx = {
            let mut reg = registry.lock().unwrap_or_else(|e| e.into_inner());
            let binding = crate::frame_bridge::FrameDocBinding {
                host_nid,
                doc,
                url,
                name,
                accessible,
                opaque_id: opaque.then(crate::frame_bridge::next_opaque_origin_id),
                peer: peer.as_ref().map(Arc::downgrade),
            };
            crate::frame_bridge::upsert_binding(&mut reg, binding)
        };
        // Срез 3: индексный (`window[idx]`) + именованный (`window[имя]`)
        // доступники окна фрейма. Порядок регистрации = порядок документа,
        // поэтому idx совпадает со спечным tree order. Ошибки не фатальны:
        // контекст без window (минимальный тестовый изолят) просто пропустит
        // установку внутри шима. FRAME-остаток: поток страницы занят своей
        // задачей — доступники поставит следующая регистрация или
        // `ensureInitialFrame`; блокировать поток загрузки в очереди к
        // занятому JS-потоку нельзя по той же причине, что выше.
        if self.stall.is_busy() {
            return;
        }
        if let Err(e) =
            self.eval(&format!("typeof _lumen_frame_install_index === 'function' && _lumen_frame_install_index({idx})"))
        {
            eprintln!("v8: _lumen_frame_install_index({idx}) failed: {e}");
        }
    }

    /// FRAME-остаток: shell забирает начальный about:blank-кадр хоста —
    /// документ и рантайм, заведённый первым `contentWindow.eval`
    /// (`frame_bridge::ensure_initial_frame_runtime`). Вызывается
    /// `spawn_frame` для iframe без `src`/`srcdoc`: такой кадр не
    /// навигируется никогда (HTML LS §7.3.1 — единственный начальный
    /// about:blank), и shell обязан ПОДХВАТИТЬ документ, а не заменять
    /// свежим пустым — иначе состояние из `eval` и мутаций через
    /// `contentDocument` потеряно. `None` — рантайма у кадра ещё нет
    /// (`eval` не читали: подхватывать нечего, обычная загрузка строит
    /// свежий документ+рантайм и замещает биндинг, как раньше).
    pub fn take_initial_frame(
        &self,
        host_nid: u32,
    ) -> Option<(Arc<Mutex<lumen_dom::Document>>, Arc<V8JsRuntime>)> {
        let registry = Arc::clone(&self.frame_docs);
        // FRAME-остаток: мутация реестра напрямую, как в
        // [`Self::register_frame_document`] — поток страницы может быть занят
        // синхронным ожиданием готовности кадра, постановка в его очередь
        // сделала бы подхват взаимным ожиданием.
        let mut slots = registry.lock().unwrap_or_else(|e| e.into_inner());
        let rt = slots.initial_frames.get(&host_nid).cloned().flatten()?;
        slots.initial_frames.remove(&host_nid);
        let idx = slots.frames.iter().position(|b| b.host_nid == host_nid)?;
        Some((Arc::clone(&slots.frames[idx].doc), rt))
    }

    /// BUG-480 срез 3: зарегистрировать документ **родителя** в JS-контексте
    /// фрейма — после этого `window.parent`/`window.top`/`window.frameElement`
    /// внутри фрейма видят фасады предков ([`crate::frame_bridge`]).
    ///
    /// `host_nid` — nid хоста в дереве родителя (для `frameElement`);
    /// `accessible=false` (cross-origin / opaque sandbox) оставляет окно
    /// предка доступным, но скрывает `.document` и содержимое. `name` —
    /// значение атрибута `name` хоста НА МОМЕНТ создания этого контекста
    /// (BUG-921): HTML LS §7.2.3 использует атрибут только при именовании
    /// вложенного navigable, дальше это свойство самого контекста, а не
    /// живое зеркало атрибута — сюда передаётся тот же снимок, что и
    /// `register_frame_document` кладёт в биндинг для `window[name]`
    /// родителя, только для СВОЕГО имени, читаемого через `window.name`
    /// ребёнка (`frame_bridge.rs::installHierarchyAccessors`).
    pub fn register_parent_document(
        &self,
        host_nid: u32,
        doc: Arc<Mutex<lumen_dom::Document>>,
        url: String,
        name: Option<String>,
        accessible: bool,
        peer: Option<Arc<dyn crate::frame_peer_bridge::FramePeerBridge>>,
    ) {
        let registry = Arc::clone(&self.frame_docs);
        self.run(move |_inner| {
            registry.lock().unwrap_or_else(|e| e.into_inner()).parent =
                Some(crate::frame_bridge::FrameDocBinding {
                    host_nid,
                    doc,
                    url,
                    name,
                    accessible,
                    opaque_id: None,
                    peer: peer.as_ref().map(Arc::downgrade),
                });
        });
        // Срез 3: включить геттеры window.parent/top/frameElement/name. Ошибки
        // не фатальны (контекст без window просто пропустит установку).
        if let Err(e) = self.eval(
            "typeof _lumen_frame_install_hierarchy === 'function' && _lumen_frame_install_hierarchy()",
        ) {
            eprintln!("v8: _lumen_frame_install_hierarchy failed: {e}");
        }
    }

    /// BUG-480 срез 3: зарегистрировать документ **верха** в JS-контексте
    /// фрейма глубины ≥ 2 — `window.top` должен вести в корень, а не в
    /// непосредственного родителя. У фрейма первого уровня не вызывается:
    /// там top разрешается через слот родителя.
    pub fn register_top_document(
        &self,
        doc: Arc<Mutex<lumen_dom::Document>>,
        url: String,
        accessible: bool,
        peer: Option<Arc<dyn crate::frame_peer_bridge::FramePeerBridge>>,
    ) {
        let registry = Arc::clone(&self.frame_docs);
        self.run(move |_inner| {
            registry.lock().unwrap_or_else(|e| e.into_inner()).top =
                Some(crate::frame_bridge::FrameDocBinding {
                    host_nid: 0,
                    doc,
                    url,
                    name: None,
                    accessible,
                    opaque_id: None,
                    peer: peer.as_ref().map(Arc::downgrade),
                });
        });
        // Слот top ставится только у фреймов глубины ≥ 2, у которых parent
        // уже включил иерархию; повторный вызов идемпотентен.
        if let Err(e) = self.eval(
            "typeof _lumen_frame_install_hierarchy === 'function' && _lumen_frame_install_hierarchy()",
        ) {
            eprintln!("v8: _lumen_frame_install_hierarchy failed: {e}");
        }
    }

    /// V8 isolate heap statistics: `(total_heap_size, used_heap_size)` in bytes.
    ///
    /// BUG-306 diagnostics: `V8JsRuntime` replaced `QuickJsRuntime` as the only
    /// JS engine (S12b), but `debug_js_heap` (`PersistentJs` trait, consumed by
    /// `LUMEN_MEM_REPORT`) was never wired to the V8 isolate — it silently fell
    /// back to the trait default `(-1, -1)`. `get_heap_statistics` requires
    /// running on the JS thread (mutable isolate access), hence `self.run`.
    pub fn debug_heap_stats(&self) -> (i64, i64) {
        self.run(|inner| {
            let stats = inner.isolate.get_heap_statistics();
            (stats.total_heap_size() as i64, stats.used_heap_size() as i64)
        })
    }

    /// Per-tier GC tuning trigger (10L, `gc_policy::GcLevel`), wired for real
    /// by GAP-P3GCJSDOM срез 3 — before this, [`crate::PersistentJs::
    /// run_gc_pass`]'s V8 implementation was a documented no-op even though
    /// the shell already calls it on every `BackgroundRecent`/`BackgroundOld`
    /// tier transition (`crates/shell/src/lumen/hibernation.rs`).
    ///
    /// `level` mirrors [`crate::gc_policy::GcLevel`] as a raw `u8` (the
    /// `PersistentJs` trait predates the V8 migration and is shared with
    /// other call sites that pass a literal): `0` = active tab, no forced
    /// GC — matches `GcLevel::Soft`'s "never stall a foreground tab"
    /// contract, so this is a no-op. `1`/`2` = background tab, aging;
    /// `Isolate::low_memory_notification()` asks V8 to reclaim as much as it
    /// can right now, `2` asks twice (V8's own recommendation for a more
    /// thorough compaction than a single call gives).
    ///
    /// Either level also drains V8's `Platform` task queue exactly like
    /// [`Self::force_gc_for_testing`] does, for the same reason: without it,
    /// a `FinalizationRegistry` cleanup callback made runnable by the GC
    /// above would sit queued forever, and `Document::release_js_ref`
    /// (`_lumen_node_wrapper_finalizer`, `web_api_shim_mid.js`) would never
    /// fire in a live tab — the wrapper-refcount wiring from срез 1/2 would
    /// only ever have been exercised by tests. This was the first place in
    /// the whole crate that pumps the platform queue outside `#[cfg(test)]`
    /// (`tc39_proposals.rs`'s `atomics_wait_async_notify_resolves_ok` doc
    /// comment notes the same queue sits unpumped everywhere else — the
    /// gap that let срез 1/2's leak persist in a real tab is not specific to
    /// DOM wrappers).
    pub fn run_gc_pass(&self, level: u8) {
        if level == 0 {
            return;
        }
        let platform = v8::V8::get_current_platform();
        self.run(|inner| {
            inner.isolate.low_memory_notification();
            if level >= 2 {
                inner.isolate.low_memory_notification();
            }
            while v8::Platform::pump_message_loop(&platform, &inner.isolate, false) {}
        });
    }

    /// Force a full, synchronous V8 GC cycle for test assertions
    /// (GAP-P3GCJSDOM срез 2, docs/tasks/ph3-gc-js-dom.md). Requires
    /// `--expose-gc`, which `named_access::apply_v8_test_gc_flag` sets only
    /// under `cfg!(test)` — calling this against a non-test isolate is a
    /// silent no-op in release V8 builds, so it stays `#[cfg(test)]` itself.
    ///
    /// A GC pass alone is not enough to observe a `FinalizationRegistry`
    /// callback: freeing the target only marks the registry's cleanup work
    /// dirty. Running the actual JS cleanup callback is a task V8 posts to
    /// the embedder's `Platform` task queue — a plain `perform_microtask_
    /// checkpoint()` does **not** drain it, because it isn't a microtask;
    /// nothing in this runtime otherwise pumps that queue (no `setTimeout`/
    /// promise loop runs here), so without an explicit `Platform::
    /// pump_message_loop` the callback would queue forever and every
    /// `js_ref_count` in a test would look permanently leaked. Looping
    /// several GC + pump rounds (rather than the theoretical minimum of one
    /// of each) absorbs V8's conservative stack scanner occasionally keeping
    /// an object alive for one extra pass because of a stale pointer in an
    /// unrelated native stack frame.
    #[cfg(test)]
    pub(crate) fn force_gc_for_testing(&self) {
        let platform = v8::V8::get_current_platform();
        for _ in 0..5 {
            let _ = self.eval("gc();");
            self.run(|inner| {
                inner.isolate.perform_microtask_checkpoint();
                while v8::Platform::pump_message_loop(&platform, &inner.isolate, false) {}
            });
        }
    }

    /// Install the import map (HTML LS §8.1.6.2) used to resolve bare module
    /// specifiers such as `"react"`.
    ///
    /// Call before evaluating module scripts. Mirrors
    /// [`crate::QuickJsRuntime::set_import_map`]; the map is stored on the JS
    /// thread because V8's resolve callback can only reach thread-local state.
    pub fn set_import_map(&self, map: crate::esm::ImportMap) {
        self.run(move |_inner| crate::v8_esm::set_import_map(map));
    }

    /// Point this runtime's ESM loader at `base_url` and give it `provider` as
    /// its network bridge.
    ///
    /// `install_dom` does the same two writes for a page runtime; a **worker**
    /// runtime never goes through `install_dom` at all, so a module worker
    /// (BUG-777) has to set them itself or its `import` would resolve against
    /// an empty base and find no fetcher. Both live in `v8_esm`'s thread-local
    /// state — V8's resolve callback is capture-less and can reach nothing
    /// else — hence `self.run`, which lands on the runtime's own JS thread.
    pub(crate) fn set_module_context(
        &self,
        base_url: &str,
        provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    ) {
        let base_url = base_url.to_owned();
        self.run(move |_inner| {
            crate::v8_esm::set_page_url(&base_url);
            crate::v8_esm::set_fetch_provider(provider);
        });
    }

    /// SW-MODULE s5: то же, но fetch модулей идёт в обход SW-перехватчика —
    /// статический `import` внутри сервис-воркера не может уходить в его
    /// собственный fetch-обработчик (изолят ждёт сам себя).
    pub(crate) fn set_module_context_bypassing_sw(
        &self,
        base_url: &str,
        provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    ) {
        let base_url = base_url.to_owned();
        self.run(move |_inner| {
            crate::v8_esm::set_page_url(&base_url);
            crate::v8_esm::set_fetch_provider(provider);
            crate::v8_esm::set_fetch_bypasses_sw(true);
        });
    }

    /// Forbid dynamic `import()` in this runtime (SW-MODULE: a module service
    /// worker must reject it per SW §Run Service Worker). Static imports and
    /// the module graph keep working; thread-local, like the loader context.
    pub(crate) fn set_dynamic_import_denied(&self, denied: bool) {
        self.run(move |_inner| crate::v8_esm::set_dynamic_import_denied(denied));
    }

    /// Dispatch `f` to the JS thread, blocking until it completes.
    ///
    /// # Safety
    /// `f` may borrow from the caller's stack; we block on `rx.recv()` until the
    /// JS thread executes the job, so every borrow stays live. Erasing `'_` to
    /// `'static` is sound for the same reason as in `QuickJsRuntime::run`.
    #[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(super) fn run<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut V8Inner) -> R + Send,
        R: Send,
    {
        let (tx, rx) = std::sync::mpsc::channel::<R>();
        let job: Box<dyn FnOnce(&mut V8Inner) + Send + '_> = Box::new(move |inner| {
            let _ = tx.send(f(inner));
        });
        // SAFETY: we block on rx.recv() below until the JS thread has completed
        // the job. Any borrows captured by `f` (e.g. `&str` args) outlive the
        // execution. The two Box types have identical fat-pointer layout; the
        // transmute only adjusts the lifetime annotation.
        let job: Box<dyn FnOnce(&mut V8Inner) + Send + 'static> = unsafe {
            std::mem::transmute::<
                Box<dyn FnOnce(&mut V8Inner) + Send + '_>,
                Box<dyn FnOnce(&mut V8Inner) + Send + 'static>,
            >(job)
        };
        // Исключение из `clippy::panic` (docs/how-to-work/lint-policy.md §10): `run` возвращает
        // `R`, а не `Result<R>`, и все его вызывающие — тоже. Смерть JS-потока
        // означает, что ответа не будет никогда; следующая строка всё равно
        // паникует на `rx.recv()`. Убрать панику можно только сменой сигнатуры
        // `run` на `Result` — это работа владельца крейта, не правка линта.
        #[allow(clippy::panic)]
        if self.cmd_tx.send(V8Command::Run(job)).is_err() {
            panic!("lumen-v8 thread terminated unexpectedly");
        }
        rx.recv().expect("lumen-v8 thread dropped without replying")
    }

    /// [`Self::run`] для синхронных кросс-изолятных peer-вызовов
    /// (`FramePeerBridge::peer_global_*`): задача идёт как `RunPeer`, а
    /// ожидание — через [`super::thread::recv_peer`], который на JS-потоке
    /// вызывает реентерабельный помп (`RunPeer`-команды ЭТОГО рантайма
    /// исполняются вложенно, пока чужой вызов ждёт ответа). Это и есть
    /// недостающее звено синхронного `document.write` в под-документ фрейма:
    /// `top.log` записанного скрипта доезжает до родителя внутри его
    /// заблокированного `doc.write()` (WPT execution-timing 070-075).
    ///
    /// Тот же контракт заимствований, что у [`Self::run`]: вызывающий
    /// блокируется до исполнения, поэтому `f` может держать ссылки на его
    /// стек.
    #[allow(clippy::expect_used)] // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(super) fn run_peer<R, F>(&self, f: F) -> R
    where
        F: FnOnce(&mut V8Inner) -> R + Send,
        R: Send,
    {
        let (tx, rx) = std::sync::mpsc::channel::<R>();
        let job: Box<dyn FnOnce(&mut V8Inner) + Send + '_> = Box::new(move |inner| {
            let _ = tx.send(f(inner));
        });
        // SAFETY: идентично `run` — блокирующее ожидание держит заимствования
        // `f` живыми до конца задачи на потоке пира.
        let job: Box<dyn FnOnce(&mut V8Inner) + Send + 'static> = unsafe {
            std::mem::transmute::<
                Box<dyn FnOnce(&mut V8Inner) + Send + '_>,
                Box<dyn FnOnce(&mut V8Inner) + Send + 'static>,
            >(job)
        };
        #[allow(clippy::panic)]
        if self.cmd_tx.send(V8Command::RunPeer(job)).is_err() {
            panic!("lumen-v8 thread terminated unexpectedly");
        }
        super::thread::recv_peer(&rx).expect("lumen-v8 thread dropped without replying")
    }

    /// Register one already-wrapped native (built via [`crate::v8_compat::into_v8_fn0`]..`fn7`)
    /// as a global JS function `name`.
    ///
    /// Standalone module ports (S5-S7 batch 2+, one file per Web API) that need
    /// `Function::new`-style natives call this instead of duplicating the
    /// scope/store setup that `install_dom`'s mega-closure does inline for the
    /// natives it owns directly.
    pub(crate) fn register_native(
        &self,
        name: &'static str,
        native: Box<dyn crate::v8_compat::V8NativeFn + Send>,
    ) -> JsResult<()> {
        self.run(move |inner| {
            let isolate = &mut inner.isolate;
            let context_global = &inner.context;
            let store = &mut inner.native_fn_store;
            v8::scope!(let scope, isolate);
            let ctx = v8::Local::new(scope, context_global);
            let scope = &mut v8::ContextScope::new(scope, ctx);
            register_v8_native(scope, ctx, store, name, native)
        })
    }

    /// Register one already-wrapped scoped native (built via a
    /// [`crate::v8_compat::V8NativeFnScoped`] closure) as a global JS function
    /// `name`. Twin of [`Self::register_native`] for natives that need raw
    /// scope/argument access — currently only the WASM host-import bridge
    /// (Ph3 V8 migration S9).
    pub(crate) fn register_native_scoped(
        &self,
        name: &'static str,
        native: Box<dyn crate::v8_compat::V8NativeFnScoped + Send>,
    ) -> JsResult<()> {
        self.run(move |inner| {
            let isolate = &mut inner.isolate;
            let context_global = &inner.context;
            let store = &mut inner.native_fn_store_scoped;
            v8::scope!(let scope, isolate);
            let ctx = v8::Local::new(scope, context_global);
            let scope = &mut v8::ContextScope::new(scope, ctx);
            crate::v8_compat::register_v8_native_scoped(scope, ctx, store, name, native)
        })
    }
}

impl Drop for V8JsRuntime {
    fn drop(&mut self) {
        // BUG-1000: a dedicated `Worker` disconnects for free here — its
        // `WorkerRegistry` is a plain field of `self` and drops with it,
        // breaking each worker thread's channel. `SharedWorker`'s hub is
        // process-global, so it needs an explicit nudge: tell it about every
        // port this page ever opened, so a worker left with no other client
        // notices and terminates itself instead of outliving the page.
        crate::shared_worker::close_all_client_ports_v8(&self.shared_worker_client_ports);
        // SW-MSG-S6: this page leaves the process-global SW client registry —
        // its `Client` must vanish from live SWs' `clients.matchAll()`.
        crate::sw_clients::unregister_client(
            self.sw_client_id.load(std::sync::atomic::Ordering::Relaxed),
        );
        // COMPAT-HANG: закрытие вкладки или навигация роняют последний `Arc`
        // рантайма, а `join` ниже ждал бы зависший скрипт вечно, замораживая
        // тот поток, где случился drop. Рантайму всё равно конец — прерываем.
        self.stall.terminate();
        let _ = self.cmd_tx.send(V8Command::Shutdown);
        if let Some(handle) = self.js_thread.take() {
            let _ = handle.join();
        }
    }
}
