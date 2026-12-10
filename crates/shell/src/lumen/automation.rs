//! Read-only answers the shell gives to the automation surfaces (driver API,
//! MCP, BiDi) plus the two commands that need shell state to execute.
//!
//! Every method here is polled or called from `crate::app::about_to_wait`,
//! which is where an `AutomationCommand` is dequeued; none of them is reachable
//! from ordinary user input. `check_wait_condition` in particular is polled
//! once per frame until it answers `true` or its deadline passes.
//!
//! SPLIT-SH6 (2026-08-27): moved verbatim out of `main.rs`, including the
//! eight-space indentation the region carried there. Behaviour and method
//! bodies are unchanged; only the module path and visibility differ.

use crate::*;

impl Lumen {
        /// BUG-1882: пара «layout_box + документ» для automation-обходов.
        /// Пока `layout_box` — стриминговый черновик, он построен из арены
        /// ВХОДЯЩЕГО документа, а `layout_source` ещё держит УХОДЯЩИЙ:
        /// `find_all_by_selector`/`collect_client_rects` по такой паре
        /// разыменовывают чужой NodeId — паника BUG-986 роняет окно
        /// (tbank.ru/login, 2/2 прогона). До коммита дерева из `layout_source`
        /// пары нет — запросы отвечают «ничего не найдено».
        fn automation_layout_doc(
            &self,
        ) -> Option<(&lumen_layout::LayoutBox, std::sync::MutexGuard<'_, lumen_dom::Document>)> {
            if self.layout_box_draft {
                return None;
            }
            let lb = self.layout_box.as_ref()?;
            let doc = self.layout_source.as_ref()?.document.lock().ok()?;
            Some((lb, doc))
        }

        /// Resolve an automation click target to `handle_click_at`'s expected
        /// OS-window CSS-pixel coordinates.
        ///
        /// `NodeId`/`Selector` rects come out of the layout tree in *page*
        /// (document) space; `handle_click_at` expects *OS window* space (what
        /// a real OS mouse event reports — see `page_point`, which converts the
        /// other way: `page = window - tab_bar/panel_offset + scroll`). This
        /// applies the inverse (`window = page - scroll + tab_bar/panel_offset`)
        /// so a click lands on the resolved element instead of wherever
        /// page-space coordinates happen to fall in window space (off by the
        /// tab-bar height and current scroll — silently "worked" only by
        /// coincidence when scroll was 0 and the target sat within the
        /// tab-bar-height band).
        ///
        /// `Target::Point` gets a *different* correction: BiDi/MCP callers
        /// (`input.performActions` pointer coordinates) supply pixels in the
        /// rendered *content-viewport* space — the same space `captureScreenshot`
        /// renders (no scroll subtraction needed, since it's relative to the
        /// already-scrolled visible viewport, not absolute document position) —
        /// so only the tab-bar/toolbar/panel offset is added, not scroll. Confirmed
        /// by hand: without this, `input.performActions` clicks landed above the
        /// target by exactly `toolbar::CHROME_H` (real pixel offset validated with
        /// a manual BiDi click→navigate scenario; DS-9 widened the offset from
        /// the tab-bar-only height to include the new toolbar row).
        ///
        /// CC-14: the offset itself is [`Self::page_offset`], not a hardcoded
        /// `(left_dock width, toolbar::CHROME_H)` pair — the content area's
        /// real origin is `chrome_page_host_rect`'s, which can differ from the
        /// legacy toolbar/sidebar geometry (e.g. the web/AI sidebar occupies
        /// chrome layout width but is not a `left_dock()` entry at all,
        /// see [`Self::dockable_sidebars`]). Using the wrong offset here would
        /// silently misfire every MCP/BiDi click/type once engine chrome is
        /// the default, since `page_offset()` is otherwise the single source
        /// of truth for this conversion (real mouse input already uses it).
        pub(crate) fn resolve_automation_target(&self, target: &lumen_driver::Target) -> Option<ResolvedTarget> {
            use lumen_driver::Target;
            let (offset_x, offset_y) = self.page_offset();
            let page_to_viewport = |px: f32, py: f32| {
                (px - self.scroll_x + offset_x, py - self.scroll_y + offset_y)
            };
            match target {
                Target::Point { x, y } => Some(ResolvedTarget {
                    x: x + offset_x,
                    y: y + offset_y,
                    node: None,
                }),
                Target::NodeId(id) => {
                    let (lb, doc) = self.automation_layout_doc()?;
                    let node = lumen_dom::NodeId::from_index(*id as usize);
                    // Inline elements own no LayoutBox — fall back to the
                    // per-fragment rects `collect_client_rects` already maps
                    // for them (same source `getClientRects` uses).
                    let rect = forms::find_box_rect(lb, node).or_else(|| {
                        let rs = lumen_layout::collect_client_rects(lb, &doc)
                            .get(&(node.index() as u32))?
                            .clone();
                        union_inline_rects(&rs)
                    })?;
                    let (x, y) = page_to_viewport(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
                    Some(ResolvedTarget { x, y, node: Some(node) })
                }
                Target::Selector(selector) => {
                    let (lb, doc) = self.automation_layout_doc()?;
                    if let Some(found) =
                        lumen_layout::selector_query::find_all_by_selector(lb, &doc, selector).first()
                    {
                        let rect = found.rect;
                        let (x, y) = page_to_viewport(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
                        return Some(ResolvedTarget { x, y, node: Some(found.node) });
                    }
                    // Same inline-element gap as `Target::NodeId`: the DOM
                    // walk finds `<a>`/`<span>`/…, `collect_client_rects`
                    // supplies the geometry the layout walk cannot.
                    let nid = *lumen_layout::selector_query::query_all(&doc, selector).first()?;
                    let rs = lumen_layout::collect_client_rects(lb, &doc)
                        .get(&(nid.index() as u32))?
                        .clone();
                    let rect = union_inline_rects(&rs)?;
                    let (x, y) = page_to_viewport(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
                    Some(ResolvedTarget { x, y, node: Some(nid) })
                }
            }
        }

        /// BUG-1044: does a synthetic click at the resolved point actually reach
        /// the element the caller named? `Some(message)` = it does not, and the
        /// automation channel must answer that message instead of `success`.
        ///
        /// Resolution puts the point at the centre of the target's *own* box, so
        /// a mismatch means something else is painted over that centre (or the
        /// target owns no box at that position at all) — a click delivered there
        /// would be dispatched at a foreign element, do nothing the caller asked
        /// for, and still report `Ack`. That "succeeds but does nothing"
        /// signature is what BUG-436 and BUG-1044 were both filed for, and it is
        /// unrecoverable for the caller: a script cannot distinguish it from a
        /// page that ignored the click.
        ///
        /// `Target::Point` has no element to belong to, so it is never checked —
        /// a raw coordinate means exactly "click here", whatever is there.
        ///
        /// The hit test is [`Self::pointer_target`] — the very one
        /// `handle_click_at` runs — so this answers what *that* click will see,
        /// not a second, independently-drifting notion of the same question.
        pub(crate) fn automation_hit_mismatch(
            &self,
            resolved: &ResolvedTarget,
        ) -> Option<String> {
            let node = resolved.node?;
            let hit = self.pointer_target(resolved.x, resolved.y).page;
            let intercepted = match hit {
                None => {
                    return Some(format!(
                        "Element click intercepted: point ({:.0}, {:.0}) hits no element at all, not the target (node {})",
                        resolved.x,
                        resolved.y,
                        node.index(),
                    ));
                }
                Some(hit) => {
                    // The document guard is scoped to this block on purpose:
                    // `automation_node_label` below takes the same (non-reentrant)
                    // lock, and a guard kept alive across the `format!` deadlocked
                    // the `lumen-browser` thread — the only one that drains
                    // automation commands — on every intercepted click.
                    let doc = self
                        .layout_source
                        .as_ref()
                        .and_then(|s| s.document.lock().ok());
                    if hit_belongs_to_target(&hit, node, doc.as_deref()) {
                        None
                    } else {
                        Some(hit.source_node)
                    }
                }
            };
            intercepted.map(|hit_node| {
                format!(
                    "Element click intercepted: point ({:.0}, {:.0}) hits {} instead of the target element (node {})",
                    resolved.x,
                    resolved.y,
                    self.automation_node_label(hit_node),
                    node.index(),
                )
            })
        }

        /// `<tag id>`-style label of a page node for automation diagnostics;
        /// falls back to the bare node index when the document is unavailable
        /// or the node is not an element (a text node reports its parent tag,
        /// which is what `source_node` usually is inside an inline run).
        fn automation_node_label(&self, node: lumen_dom::NodeId) -> String {
            let Some(source) = self.layout_source.as_ref() else { return format!("node {}", node.index()) };
            let Ok(doc) = source.document.lock() else { return format!("node {}", node.index()) };
            let named = match &doc.get(node).data {
                NodeData::Element { .. } => Some(node),
                _ => doc.get(node).parent,
            };
            match named.map(|n| (n, &doc.get(n).data)) {
                Some((n, NodeData::Element { name, attrs })) => {
                    let id = attrs
                        .iter()
                        .find(|a| a.name.local == "id")
                        .map(|a| format!("#{}", a.value))
                        .unwrap_or_default();
                    format!("<{}>{id} (node {})", name.local, n.index())
                }
                _ => format!("node {}", node.index()),
            }
        }

        /// Find DOM nodes by CSS selector for `AutomationCommand::Query` (SDC-2).
        ///
        /// Returns an empty vector if no page is loaded or nothing matches —
        /// mirrors `InProcessSession::query`'s behavior for the same case.
        pub(crate) fn query_automation_nodes(&self, selector: &str) -> Vec<lumen_driver::NodeRef> {
            let Some((lb, doc)) = self.automation_layout_doc() else { return Vec::new() };
            let mut seen = std::collections::HashSet::new();
            let mut out: Vec<lumen_driver::NodeRef> =
                lumen_layout::selector_query::find_all_by_selector(lb, &doc, selector)
                    .into_iter()
                    .map(|found| {
                        seen.insert(found.node.index() as u32);
                        self.node_ref_for(&doc, found.node, found.rect)
                    })
                    .collect();
            // Inline elements (`<a>`, `<span>`, …) merge into anonymous
            // `InlineRun` boxes, so the layout walk above never sees them.
            // `query_all` walks the DOM instead; `collect_client_rects`
            // already maps each inline element ancestor to its per-line frag
            // rects — union them into the reported bounding box.
            let dom_only: Vec<lumen_dom::NodeId> =
                lumen_layout::selector_query::query_all(&doc, selector)
                    .into_iter()
                    .filter(|n| !seen.contains(&(n.index() as u32)))
                    .collect();
            if !dom_only.is_empty() {
                let rects = lumen_layout::collect_client_rects(lb, &doc);
                for nid in dom_only {
                    let Some(rs) = rects.get(&(nid.index() as u32)) else { continue };
                    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    for r in rs {
                        x0 = x0.min(r[0]);
                        y0 = y0.min(r[1]);
                        x1 = x1.max(r[0] + r[2]);
                        y1 = y1.max(r[1] + r[3]);
                    }
                    if x0 > x1 {
                        continue;
                    }
                    out.push(self.node_ref_for(
                        &doc,
                        nid,
                        lumen_core::geom::Rect::new(x0, y0, x1 - x0, y1 - y0),
                    ));
                }
            }
            out
        }

        /// Shared `NodeRef` builder for [`Self::query_automation_nodes`] —
        /// tag/text from the DOM, rect supplied by the caller (layout box or
        /// unioned inline frag rects).
        fn node_ref_for(
            &self,
            doc: &lumen_dom::Document,
            node: lumen_dom::NodeId,
            rect: lumen_core::geom::Rect,
        ) -> lumen_driver::NodeRef {
            let tag_name = match &doc.get(node).data {
                NodeData::Element { name, .. } => name.local.to_string(),
                _ => String::new(),
            };
            let mut text_content = String::new();
            collect_automation_text(doc, node, &mut text_content);
            lumen_driver::NodeRef {
                node_id: node.index() as u32,
                tag_name,
                text_content,
                bounding_rect: rect,
            }
        }

        /// Build the accessibility tree for `AutomationCommand::A11yTree` (SDC-2).
        ///
        /// Returns `None` if no page is loaded.
        pub(crate) fn automation_a11y_tree(&self) -> Option<lumen_driver::A11yNode> {
            let source = self.layout_source.as_ref()?;
            let doc = source.document.lock().ok()?;
            let flat_tree = lumen_dom::build_flat_tree(&doc);
            let ax_tree = lumen_a11y::build_ax_tree(&doc, doc.root(), &flat_tree);
            // Chrome nodes carry synthetic ids — resolve them back through
            // `chrome_ax_nodes_mapped` and measure each against
            // `chrome_layout` so automation gets window-space bounds for
            // toolbar/sidebar controls (they are unreachable via `query`).
            let (chrome, bounds) = match self.chrome_ax_nodes_mapped() {
                Some((root, id_map)) => {
                    let mut bounds = std::collections::HashMap::new();
                    if let Some((layout, _)) = &self.chrome_layout {
                        for (syn, doc_nid) in &id_map {
                            // Плавающие панели (BUG-1059) вынуты из
                            // `chrome_layout` — их геометрия живёт в
                            // `chrome_floating_detached`, иначе у кнопок
                            // диалога и линзы автоматизации нечем целиться.
                            let found = lumen_layout::find_box_by_node(layout, *doc_nid).or_else(|| {
                                self.chrome_floating_detached
                                    .iter()
                                    .find_map(|d| lumen_layout::find_box_by_node(&d.removed, *doc_nid))
                            });
                            if let Some(b) = found {
                                bounds.insert(
                                    syn.raw(),
                                    lumen_driver::A11yBounds {
                                        x: b.rect.x as f64,
                                        y: b.rect.y as f64,
                                        width: b.rect.width as f64,
                                        height: b.rect.height as f64,
                                    },
                                );
                            }
                        }
                    }
                    (vec![root], bounds)
                }
                None => (self.chrome_ax_nodes(), std::collections::HashMap::new()),
            };
            let ax_tree = lumen_a11y::chrome::attach_chrome(ax_tree, chrome);
            Some(automation_ax_node(&ax_tree.root, &bounds))
        }

        /// Role and accessible name of the element a selector chain resolves to
        /// (`AutomationCommand::ComputedA11y`, BUG-1014). Each selector after
        /// the first is searched inside the previous match's shadow root.
        /// `None` = no page or no such element.
        pub(crate) fn automation_computed_a11y(&self, selectors: &[String]) -> Option<(String, String)> {
            let source = self.layout_source.as_ref()?;
            let doc = source.document.lock().ok()?;
            let mut scope = doc.root();
            let mut found = None;
            for (i, sel) in selectors.iter().enumerate() {
                let el = *lumen_layout::selector_query::query_all_within(&doc, scope, sel).first()?;
                found = Some(el);
                if i + 1 < selectors.len() {
                    scope = doc.shadow_root_of(el)?;
                }
            }
            let flat_tree = lumen_dom::build_flat_tree(&doc);
            Some(lumen_a11y::computed_role_and_name(&doc, found?, &flat_tree))
        }

        /// Box-model snapshot of the whole page for `AutomationCommand::LayoutSnapshot`
        /// (DEVX-14, wires `resource://layout` to the live window).
        ///
        /// Empty if no page is loaded — mirrors `InProcessSession::layout_snapshot`'s
        /// behavior on the equivalent state.
        pub(crate) fn automation_layout_snapshot(&self) -> Vec<BoxModel> {
            let Some((lb, doc)) = self.automation_layout_doc() else { return Vec::new() };
            let mut out = Vec::new();
            lumen_driver::scope::collect_boxes(lb, &doc, &mut out);
            out
        }

        /// Whole-page display-list text dump for `AutomationCommand::DisplayList`
        /// (MCP-TOTAL-S2b, wires `resource://x-display-list` to the live window).
        ///
        /// Serializes `self.display_list` — the list the renderer actually
        /// paints, frame content spliced in (BUG-480's bar for dumps) — not a
        /// fresh build from the layout tree the headless sessions make.
        pub(crate) fn automation_display_list(&self) -> String {
            lumen_paint::serialize_display_list(&self.display_list)
        }

        /// Мем-отчёт живого окна для `AutomationCommand::MemReport`
        /// (MCP-TOTAL-S5b, wires `resource://x-mem-report` to the live
        /// window) — те же числа, что печатает периодическая строка
        /// `MEM_REPORT …` под `LUMEN_MEM_REPORT=1`, плюс сводные строки
        /// кадров/relayout, когда те накоплены (`LUMEN_FRAME_LOG`).
        ///
        /// Один источник для журнала и ресурса: periodic-печать в
        /// `about_to_wait` вызывает этот же метод, поэтому расхождение
        /// чисел между журналом и ресурсом невозможно by construction.
        pub(crate) fn automation_mem_report(&self) -> String {
            let wf_bytes: usize = self.web_fonts.iter().map(|f| f.bytes.len()).sum();
            // BUG-272 срез 19: lazy GIFs hold encoded bytes + ~one decoded frame,
            // not all N frames — `resident_bytes` reflects the real footprint.
            let gif_bytes: usize = self
                .animated_gifs
                .values()
                .map(lumen_image::AnimatedImage::resident_bytes)
                .sum();
            let (img_n, img_b) = image_cache::IMAGE_CACHE.debug_stats();
            let (pf_n, pf_b) = prefetch::PREFETCH_CACHE.debug_stats();
            // ADR-016 M2.2c-2d (20): direct `js_ctx` read → `route_query_js`.
            // Flag-off (default) `js.map(...).unwrap_or((-1,-1))` = the old
            // `map_or((-1,-1), ...)`; under the flag it is a blocking `query`.
            let js_heap = self.drain_query_js(|j| j.debug_js_heap()).unwrap_or((-1, -1));
            let mut report = format!(
                "MEM_REPORT dl_cmds={} prev_styles={} dl_cache={:.1}MB img_cache={}/{:.1}MB prefetch={}/{:.1}MB web_fonts={}/{:.1}MB gifs={}/{:.1}MB js_malloc={:.1}MB js_used={:.1}MB {}",
                self.display_list.len(),
                self.prev_styles.len(),
                self.display_list_cache.used_bytes() as f64 / 1e6,
                img_n, img_b as f64 / 1e6,
                pf_n, pf_b as f64 / 1e6,
                self.web_fonts.len(), wf_bytes as f64 / 1e6,
                self.animated_gifs.len(), gif_bytes as f64 / 1e6,
                js_heap.0 as f64 / 1e6, js_heap.1 as f64 / 1e6,
                self.renderer.as_ref().map_or(String::new(), |r| r.debug_mem_report()),
            );
            if let Some(summary) = self.frame_stats.summary() {
                report.push('\n');
                report.push_str(&summary.to_string());
            }
            if let Some(summary) = self.engine_stats.summary() {
                report.push('\n');
                report.push_str(&summary.display_with("ENGINE_SUMMARY").to_string());
            }
            report
        }

        /// Кольцо последних кадров для `AutomationCommand::FrameStats`
        /// (MCP-TOTAL-S5c, wires `resource://x-frame-stats`) — те же числа,
        /// что печатает строка `[frame] total …` под `LUMEN_FRAME_LOG=1`:
        /// полное время handler'а redraw, время вызова рендерера и размер
        /// display list, покадрово за последние ~2 с. Кольцо кормится на
        /// каждом `RedrawRequested` без флага, поэтому дамп жив и без
        /// `LUMEN_FRAME_LOG`.
        pub(crate) fn automation_frame_stats(&self) -> String {
            self.frame_ring.dump()
        }

        /// Шрифтовая диагностика рендера для `AutomationCommand::FontStats`
        /// (MCP-TOTAL-S5e, wires `resource://x-font-stats`) — счётчики
        /// глиф-атласа wgpu-рендерера (заполнение, вставки, попадания,
        /// вытеснения, сбросы) и число загруженных face-ов. Читаются
        /// синхронным round-trip'ом на рендер-поток; пустая строка бэкенда
        /// (femtovg рисует текст своим атласом) — честное «нет данных».
        pub(crate) fn automation_font_stats(&self) -> String {
            let Some(renderer) = self.renderer.as_ref() else {
                return "font_stats: бэкенд не создан".to_string();
            };
            let stats = renderer.debug_font_stats();
            if stats.is_empty() {
                "font_stats: бэкенд не отчитывается — атлас глифов есть только у wgpu-рендера".to_string()
            } else {
                stats
            }
        }

        /// Отслеживаемые анимации страницы для `AutomationCommand::AnimationList`
        /// (MCP-TOTAL-S5d, wires `resource://x-animations`) — JSON-массив из
        /// трёх источников на момент запроса: CSS-анимации
        /// (`AnimationScheduler`, свойства — из `@keyframes` текущего листа),
        /// переходы кадра (`TransitionScheduler`) и скриптовые анимации
        /// (`element.animate`, JS-модель через `animations_dump`).
        pub(crate) fn automation_animation_list(&self) -> String {
            let mut entries: Vec<serde_json::Value> = Vec::new();

            // CSS-анимации: узел и имя от планировщика, свойства — объявления
            // найденного по имени `@keyframes` (тот же матч, что в тике).
            let sheet = self.layout_source.as_ref().map(|s| std::sync::Arc::clone(&s.stylesheet));
            for e in self.animation_scheduler.dump() {
                let properties = sheet
                    .as_ref()
                    .and_then(|sh| sh.keyframes.iter().find(|k| k.name == e.name))
                    .map(|kf| {
                        let mut props: Vec<String> = Vec::new();
                        for f in &kf.frames {
                            for d in &f.declarations {
                                if !props.contains(&d.property) {
                                    props.push(d.property.clone());
                                }
                            }
                        }
                        props.join(",")
                    })
                    .unwrap_or_default();
                entries.push(serde_json::json!({
                    "kind": "css-animation",
                    "node": self.automation_node_label(lumen_dom::NodeId::from_index(e.node as usize)),
                    "name": e.name,
                    "property": properties,
                    "state": e.state,
                }));
            }

            // Переходы кадра.
            for e in self.transition_scheduler.dump() {
                entries.push(serde_json::json!({
                    "kind": "css-transition",
                    "node": self.automation_node_label(lumen_dom::NodeId::from_index(e.node as usize)),
                    "property": e.property,
                    "state": e.state,
                }));
            }

            // Скриптовые анимации из JS-модели (`element.animate`). Блокирующий
            // query, а не отложенный drain: `drain_query_js` отвечает `None`,
            // пока движковый поток занят, — а страница с живой анимацией занята
            // непрерывным rAF-конвейером, то есть ровно в интересующем нас
            // состоянии ресурс молча терял бы скриптовую секцию. Ждёт
            // диспетч-поток соединения, не цикл UI (прецедент — `replay_pause`
            // из S3b), потолок — QUERY_TIMEOUT; JS в диалоге/завис — секция
            // честно пустая.
            let script_dump = crate::engine_bridge::route_query_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                |j| j.animations_dump(),
            )
            .unwrap_or_else(|| "[]".to_string());
            if let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&script_dump) {
                entries.extend(arr);
            }

            serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string())
        }

        /// Листы страницы для `AutomationCommand::StyleSheets`
        /// (MCP-TOTAL-S5f, wires `resource://x-stylesheets`) — JSON-массив по
        /// листам `document.styleSheets` на момент запроса, из того же
        /// JS-реестра, что читают скрипты страницы (disabled-вердикты
        /// BUG-1554, мутации `insertRule`/`deleteRule` в cssRules видны).
        ///
        /// Блокирующий query, а не отложенный drain — тот же аргумент, что у
        /// `automation_animation_list` выше: страница с живым rAF держит
        /// движковый поток занятым, и отложенный дамп молча терялся бы.
        /// Ждёт диспетч-поток соединения; JS в диалоге/завис — честный `[]`.
        pub(crate) fn automation_stylesheets(&self) -> String {
            crate::engine_bridge::route_query_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                |j| j.stylesheets_dump(),
            )
            .unwrap_or_else(|| "[]".to_string())
        }

        /// Display-list commands of `selector`'s subtree for
        /// `AutomationCommand::DisplayListScoped` (MCP-TOTAL-S2b) — rebuilt
        /// from the layout tree via DEVX-7 provenance, the same
        /// `lumen_driver::scope::display_list_scoped` path the headless
        /// sessions use (the live list doesn't carry provenance).
        ///
        /// `None` = no page, no layout tree, or no match.
        pub(crate) fn automation_display_list_scoped(&self, selector: &str) -> Option<String> {
            let (lb, doc) = self.automation_layout_doc()?;
            lumen_driver::scope::display_list_scoped(lb, &doc, selector)
        }

        /// Whether `selector`'s first match exists in the live document — the
        /// honest "not found" gate the mutating scoped commands share
        /// (MCP-TOTAL-S2e). `false` also covers no page / no layout source.
        pub(crate) fn automation_selector_matches(&self, selector: &str) -> bool {
            let Some(source) = self.layout_source.as_ref() else { return false };
            let Ok(doc) = source.document.lock() else { return false };
            lumen_layout::find_first_dom_node_by_selector(&doc, selector).is_some()
        }

        /// PNG of `selector`'s subtree for `AutomationCommand::ScreenshotScoped`
        /// (MCP-TOTAL-S2e, wires `x-scope-screenshot` to the live window) — the
        /// same find-rect → render → crop path the headless sessions use, with
        /// the live CPU render ([`Self::render_current_page_to_png`]) as the
        /// source image and the box rect translated into it by the scroll
        /// offset (the live render is viewport-sized, not whole-page).
        ///
        /// `Err` = no page, no match, render failure, or the element fully
        /// outside the rendered viewport (`crop_screenshot`'s zero-area rule).
        pub(crate) fn automation_screenshot_scoped(&self, selector: &str) -> Result<Vec<u8>, String> {
            let not_found = || format!("screenshot_scoped: селектор не найден: {selector}");
            let rect = {
                // BUG-1882: guard пары снимается до рендера — `render_current_page_to_png`
                // берёт тот же лок документа, держать его через рендер нельзя.
                let (lb, doc) = self.automation_layout_doc().ok_or_else(not_found)?;
                lumen_layout::find_box_by_selector(lb, &doc, selector)
                    .map(|b| b.rect)
                    .ok_or_else(not_found)?
            };
            let png = self.render_current_page_to_png()?;
            let in_viewport = lumen_core::geom::Rect::new(
                rect.x - self.scroll_x,
                rect.y - self.scroll_y,
                rect.width,
                rect.height,
            );
            lumen_driver::scope::crop_screenshot(&png, in_viewport).map_err(|e| e.to_string())
        }

        /// Box-model snapshot of `selector`'s subtree for
        /// `AutomationCommand::LayoutSnapshotScoped` (MCP-TOTAL-S2c, wires
        /// `x-scope-layout` to the live window) — the same
        /// `find_box_by_selector`+`collect_boxes` path the headless sessions
        /// use. Empty when the selector matches nothing (headless shape).
        pub(crate) fn automation_layout_snapshot_scoped(&self, selector: &str) -> Vec<BoxModel> {
            let Some((lb, doc)) = self.automation_layout_doc() else { return Vec::new() };
            let Some(target) = lumen_layout::find_box_by_selector(lb, &doc, selector) else { return Vec::new() };
            let mut out = Vec::new();
            lumen_driver::scope::collect_boxes(target, &doc, &mut out);
            out
        }

        /// DOM query restricted to `root_selector`'s subtree for
        /// `AutomationCommand::QueryScoped` (MCP-TOTAL-S2c, wires
        /// `x-scope-query` to the live window) — `query_all_within`, the same
        /// scoping the headless `query_scoped` uses. Rects take the shape
        /// [`Self::query_automation_nodes`] reports: the node's layout box,
        /// else the unioned inline frag rects (a plain `<a>` match has no box
        /// of its own), else zero.
        pub(crate) fn automation_query_scoped(&self, root_selector: &str, selector: &str) -> Vec<lumen_driver::NodeRef> {
            let Some((lb, doc)) = self.automation_layout_doc() else { return Vec::new() };
            let Some(root_id) = lumen_layout::find_first_dom_node_by_selector(&doc, root_selector) else { return Vec::new() };
            let inline_rects = lumen_layout::collect_client_rects(lb, &doc);
            lumen_layout::selector_query::query_all_within(&doc, root_id, selector)
                .into_iter()
                .map(|nid| {
                    let rect = lumen_layout::find_box_by_node(lb, nid)
                        .map(|b| b.rect)
                        .or_else(|| {
                            inline_rects.get(&(nid.index() as u32)).map(|rs| {
                                let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                                for r in rs {
                                    x0 = x0.min(r[0]);
                                    y0 = y0.min(r[1]);
                                    x1 = x1.max(r[0] + r[2]);
                                    y1 = y1.max(r[1] + r[3]);
                                }
                                if x0 > x1 {
                                    lumen_core::geom::Rect::ZERO
                                } else {
                                    lumen_core::geom::Rect::new(x0, y0, x1 - x0, y1 - y0)
                                }
                            })
                        })
                        .unwrap_or(lumen_core::geom::Rect::ZERO);
                    self.node_ref_for(&doc, nid, rect)
                })
                .collect()
        }

        /// Computed-style property map of `selector`'s first match for
        /// `AutomationCommand::ComputedStyle` (MCP-TOTAL-S2d, wires
        /// `x-computed-style` to the live window) — the same lookup, and the
        /// same shared `lumen_driver::scope::style_to_properties` conversion,
        /// the headless sessions use. `None` = no page, no layout tree, or no
        /// match with a layout box.
        pub(crate) fn automation_computed_style(&self, selector: &str) -> Option<lumen_driver::ComputedProperties> {
            let (lb, doc) = self.automation_layout_doc()?;
            let node = lumen_layout::find_first_dom_node_by_selector(&doc, selector)?;
            let style = &lumen_layout::find_box_by_node(lb, node)?.style;
            Some(lumen_driver::scope::style_to_properties(style))
        }

        /// DEVX-10 causal chain of `selector`'s first match for
        /// `AutomationCommand::ExplainElement` (MCP-TOTAL-S2d, wires
        /// `x-explain-element` to the live window) — `lumen_driver::explain`,
        /// the same session-agnostic path the headless sessions run. The
        /// chain's own all-default answer covers "no page"/"no match".
        pub(crate) fn automation_explain_element(&self, selector: &str) -> Option<lumen_driver::ExplainElement> {
            let (lb, doc) = self.automation_layout_doc()?;
            Some(lumen_driver::explain::explain_element(lb, &doc, selector))
        }

        /// DEVX-11 page-level aggregate for `AutomationCommand::ExplainPage`
        /// (MCP-TOTAL-S2d, wires `x-explain-page` to the live window) — same
        /// session-agnostic path as [`Self::automation_explain_element`].
        /// `None` = no page or no layout tree.
        pub(crate) fn automation_explain_page(&self) -> Option<lumen_driver::ExplainPage> {
            let lb = self.layout_box.as_ref()?;
            Some(lumen_driver::explain::explain_page(lb))
        }

        /// Network request log for `AutomationCommand::NetworkLog` (DEVX-14,
        /// wires `resource://network` to the live window) — reads the same
        /// shared `NetworkLog` the DevTools network panel renders from,
        /// regardless of whether that panel is currently open.
        ///
        /// `size_bytes` — body size on the wire (PRISM-13); `0` for blocked,
        /// failed and pending rows.
        pub(crate) fn automation_network_log(&self) -> Vec<DriverNetworkEntry> {
            // since = 0 отдаёт всё накопленное — то же, что entries_clone.
            self.automation_network_log_since(0).0
        }

        /// Network log with a through-numbered cursor for
        /// `AutomationCommand::NetworkLogSince` (MCP-STD-S4, wires
        /// `list_network_requests` to the live window) — same source and
        /// mapping as [`Self::automation_network_log`], restricted to
        /// entries with a sequence number `>= since`.
        pub(crate) fn automation_network_log_since(
            &self,
            since: u64,
        ) -> (Vec<DriverNetworkEntry>, u64) {
            let (entries, next_cursor) = self.network_panel.entries_since_clone(since);
            let mapped = entries
                .iter()
                .map(|e| DriverNetworkEntry {
                    url: e.url.clone(),
                    method: e.method.clone(),
                    status: e.status.unwrap_or(0),
                    size_bytes: e.bytes as usize,
                    blocked: e.blocked,
                    failed: e.failed,
                    reason: e.reason.clone(),
                    duration_ms: e.duration_ms,
                    request_id: e.request_id.clone(),
                })
                .collect();
            (mapped, next_cursor)
        }

        /// Тело ответа по request-id из кольца `lumen_network` для
        /// `AutomationCommand::ResponseBody` (MCP-TOTAL-S7g-1, MCP-инструмент
        /// `get_response_body`, BiDi `network.getResponseBody`). Кольцо —
        /// process-global: сюда доезжает каждый фетч через
        /// `fetch_with_redirect`; чтение повторяемое, вытеснение — только
        /// по cap'ам кольца. `Err` — «нет тела» (неизвестный id, вытеснено,
        /// кэш-hit/`file:`/`data:` шли мимо chokepoint'а).
        pub(crate) fn automation_response_body(&self, request_id: &str) -> Result<String, String> {
            lumen_network::lookup_response_body(request_id)
                .map(|body| lumen_core::hash::base64_encode(&body))
                .ok_or_else(|| format!("response_body: нет тела для запроса {request_id}"))
        }

        /// Non-expired cookies of the active profile's jar for
        /// `AutomationCommand::GetCookies` (DEVX-20, `storage.getCookies`).
        /// The jar is the one pages read through `document.cookie` and requests
        /// send from. BUG-1628: хранилище разбито по сайтам верхнего уровня,
        /// а BiDi-запрос раздела не несёт — отдаём объединение всех разделов,
        /// как браузерный менеджер cookie.
        pub(crate) fn automation_get_cookies(&self) -> Vec<lumen_driver::AutomationCookie> {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
            let Ok(cookies) = self.active_cookie_jar().list_all_partitions(now) else { return Vec::new() };
            cookies
                .into_iter()
                .map(|c| lumen_driver::AutomationCookie {
                    name: c.name,
                    value: c.value,
                    domain: c.domain,
                    path: c.path,
                    secure: c.secure,
                    http_only: c.http_only,
                    same_site: match c.same_site {
                        lumen_storage::SameSite::Strict => "strict",
                        lumen_storage::SameSite::Lax => "lax",
                        lumen_storage::SameSite::None => "none",
                        lumen_storage::SameSite::Unspecified => "default",
                    }
                    .to_owned(),
                    expiry: c.expires_at.and_then(|t| u64::try_from(t).ok()).unwrap_or(0),
                })
                .collect()
        }

        /// Store `cookie` in the active profile's jar for
        /// `AutomationCommand::SetCookie` (DEVX-20, `storage.setCookie`).
        /// A script-invisible (`HttpOnly`) cookie is allowed here: unlike
        /// `document.cookie`, the automation API is a "non-script" writer.
        pub(crate) fn automation_set_cookie(&self, cookie: lumen_driver::AutomationCookie) -> Result<(), String> {
            let same_site = match cookie.same_site.as_str() {
                "strict" => lumen_storage::SameSite::Strict,
                "lax" => lumen_storage::SameSite::Lax,
                "none" => lumen_storage::SameSite::None,
                _ => lumen_storage::SameSite::Unspecified,
            };
            let stored = lumen_storage::Cookie {
                domain: cookie.domain,
                path: cookie.path,
                name: cookie.name,
                value: cookie.value,
                expires_at: (cookie.expiry > 0).then(|| i64::try_from(cookie.expiry).unwrap_or(i64::MAX)),
                secure: cookie.secure,
                http_only: cookie.http_only,
                same_site,
            };
            // BUG-1628: запись идёт в раздел текущей верхней страницы —
            // тем же ключом, что читают её запросы и `document.cookie`.
            let partition = self
                .document_resource_base()
                .and_then(|b| b.url())
                .map(|u| crate::config::connection_site(&u));
            self.active_cookie_jar().set(stored, partition.as_deref()).map_err(|e| e.to_string())
        }

        /// Remove one cookie from the active profile's jar for
        /// `AutomationCommand::DeleteCookie` (DEVX-20, `storage.deleteCookies`).
        pub(crate) fn automation_delete_cookie(&self, domain: &str, path: &str, name: &str) -> Result<(), String> {
            // BUG-1628: удаление из раздела текущей верхней страницы — см.
            // `automation_set_cookie`.
            let partition = self
                .document_resource_base()
                .and_then(|b| b.url())
                .map(|u| crate::config::connection_site(&u));
            self.active_cookie_jar().delete(domain, path, name, partition.as_deref()).map_err(|e| e.to_string())
        }

        /// Poll an `AutomationCommand::Wait` condition against current shell
        /// state (SDC-1b). Never blocks — called once per frame from
        /// `about_to_wait` via `self.pending_waits` until it returns `true` or
        /// the wait's deadline passes.
        ///
        /// `NetworkIdle` and `Stable` are conservative approximations (no
        /// in-flight-request counter or cross-frame rect history exists yet in
        /// the shell — same simplification `InProcessSession::check_wait_condition`
        /// uses headless): `NetworkIdle` falls back to `DocumentReady`, and
        /// `Stable` only checks that the selector currently matches an element.
        ///
        /// `DocumentReady` reads the real `document.readyState` from the JS
        /// runtime (P2-wpt S1) rather than approximating via `self.layout_box`
        /// — the layout box exists as soon as the *previous* page's box tree
        /// is still around (it is not reset on ordinary navigation, only on
        /// `reset_to_blank_tab`), so it was `true` immediately on repeat
        /// navigations even before the new page finished loading.
        ///
        /// When a real JS context is available, also gated on
        /// `self.nav_start.is_none()`: on the non-blocking streaming
        /// navigation path (`reload`/`navigate_to` with a window already
        /// open), `self.js_ctx` still holds the *previous* page's context
        /// until `apply_loaded_page` installs the new one — reading
        /// `document.readyState` without this gate would see the old page's
        /// already-`"complete"` state and report ready immediately,
        /// reproducing the exact bug this fixes. `nav_start` is set at the
        /// start of every navigation and only cleared once
        /// `apply_loaded_page` (which also installs the fresh JS context and
        /// fires the real `load` event) has run — see `RenderDone` handling.
        /// (`nav_start` is only cleared under `#[cfg(feature = "v8")]`,
        /// so the gate is scoped to the branch that actually has a JS
        /// context — the `layout_box` fallback below stays independent of it
        /// for JS-less builds/tabs, matching the pre-S1 behavior there.)
        pub(crate) fn check_wait_condition(&self, cond: &WaitCondition) -> bool {
            match cond {
                WaitCondition::DocumentReady | WaitCondition::NetworkIdle => {
                    // A settled navigation error (network/HTTP failure) is "done
                    // loading" — resolve immediately instead of hanging until the
                    // wait's deadline (BUG-308). Without this, a nav that ends in
                    // `LoadError` with no JS context and no prior `layout_box`
                    // (e.g. `about:blank` → an anti-bot 403) never satisfies
                    // either readiness branch below, so `wait{document_ready}`
                    // blocks for minutes. Still gated on `nav_start.is_none()` so
                    // a stale flag from a superseded nav can't win a race.
                    if self.nav_start.is_none() && self.load_failed {
                        return true;
                    }
                    // ADR-016: eval через `route_query_js`, тот же паттерн, что
                    // `WaitCondition::JsIdle` ниже.
                    match route_query_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                        j.eval_js_value("document.readyState")
                    }) {
                        Some(Ok(json)) => self.nav_start.is_none() && json == "\"complete\"",
                        // No JS context at all (v8 disabled, or a
                        // JS-less blank tab) — fall back to the coarser
                        // layout signal so `Wait` doesn't hang forever on a
                        // readiness signal that will never arrive. Still gated
                        // on `nav_start.is_none()` (found while diagnosing
                        // P2-wpt S4): without this gate, a navigation issued
                        // from a JS-less blank tab (or racing the brief window
                        // before the new page's JS context is installed) could
                        // see `js_ctx` as the *old* tab's `None`, and report
                        // ready from the *previous* page's already-populated
                        // `layout_box` before the new page had even started
                        // loading — the same "stale state wins the race"
                        // pattern BUG-296 fixed for session restore.
                        _ => self.nav_start.is_none() && self.layout_box.is_some(),
                    }
                }
                WaitCondition::Visible(selector) => {
                    let Some((lb, doc)) = self.automation_layout_doc() else { return false };
                    lumen_layout::selector_query::find_all_by_selector(lb, &doc, selector)
                        .first()
                        .is_some_and(|b| b.rect.width > 0.0 && b.rect.height > 0.0)
                }
                WaitCondition::Stable(selector) => {
                    let Some((lb, doc)) = self.automation_layout_doc() else { return false };
                    !lumen_layout::selector_query::find_all_by_selector(lb, &doc, selector).is_empty()
                }
                // ADR-016 M2.2c-2d: последнее прямое `self.js_ctx`-чтение в wait-poll —
                // `has_raf_pending` через `route_query_js` (под флагом — блокирующий
                // `query`; внешний `None` = «без JS» → idle, как прежний `is_none_or`).
                WaitCondition::JsIdle => {
                    !route_query_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |c| {
                        c.has_raf_pending()
                    })
                    .unwrap_or(false)
                }
            }
        }

        /// Apply scroll delta with bounds clamping.
        pub(crate) fn scroll_by_delta(&mut self, dx: f32, dy: f32) {
            // ADR-032, срез 3: база — смещение, которое уже набрал рендер-поток.
            // Сам сдвиг уходит ему следующим кадром: смещение, заданное потоком
            // браузера, помечено `ACK_BROWSER_SET` и главнее его собственного.
            self.adopt_scroll_feedback();
            // Те же пределы, что у колеса (`max_scroll`/`max_scroll_x`): без
            // верхнего зажима automation-скролл уводил страницу за пределы
            // документа — вьюпорт и CPU-скриншот automation'а белели.
            self.scroll_x = clamp_scroll(self.scroll_x + dx, self.max_scroll_x());
            self.scroll_y = clamp_scroll(self.scroll_y + dy, self.max_scroll());
            self.issue_scroll_command();
            if let Some(w) = self.window.as_ref() {
                w.request_redraw();
            }
        }

        /// Render the currently loaded page's content area to PNG bytes
        /// (`AutomationCommand::Screenshot`, SDC-1b).
        ///
        /// Renders `self.display_list` — the page content only, not the browser
        /// chrome (tab strip/panels) — through the deterministic CPU rasterizer
        /// (same renderer as `--screenshot`/`--ipc-server`), at the current
        /// window's content viewport size and scroll offset.
        ///
        /// BUG-729: the image set comes from `self.image_cache`, whose keys are
        /// the very strings `register_image` gets — i.e. exactly what the
        /// display list's `DrawImage`/`LazyImageSlot`/background-image commands
        /// look up. Passing an empty slice here (the SDC-1b behaviour) made
        /// *every* picture on the page rasterize as the grey placeholder, so an
        /// automation screenshot of a perfectly rendering page read as "the
        /// browser draws no images at all". Canvas 2D bitmaps are still absent:
        /// they live in the JS runtime and reach paint only through the per-frame
        /// `flush_canvas_updates` drain into the GPU renderer, never through this
        /// CPU-side cache.
        pub(crate) fn render_current_page_to_png(&self) -> Result<Vec<u8>, String> {
            self.render_page_to_png(false)
        }

        /// `full` — вся страница высотой документа (с потолком), иначе видимый вьюпорт.
        /// PRISM-14: «📷» в линзе снимает страницу целиком, автоматизация — вьюпорт.
        pub(crate) fn render_page_to_png(&self, full: bool) -> Result<Vec<u8>, String> {
            use lumen_paint::Renderer;
            // Потолок полного снимка: 1920×8192 px RGBA — уже ~63 МБ, выше растёт риск OOM
            // при растеризации; страница длиннее обрезается.
            const FULL_PAGE_MAX_PX: u32 = 8192;
            let width = (self.viewport_width_css().max(1.0)) as u32;
            let height = if full {
                (self.content_height.ceil().max(1.0) as u32).min(FULL_PAGE_MAX_PX)
            } else {
                (self.viewport_height_css().max(1.0)) as u32
            };
            let (scroll_x, scroll_y) = if full { (0.0, 0.0) } else { (self.scroll_x, self.scroll_y) };
            let images = self.image_cache.snapshot();
            // BUG-1106: same canvas clear the live frame gets via `set_canvas_background`.
            let canvas_bg = self.layout_box.as_ref().and_then(lumen_layout::canvas_background_color);
            let image = Renderer::render_to_image_cpu_with_fonts(
                width,
                height,
                &self.display_list,
                &images,
                scroll_x,
                scroll_y,
                None,
                canvas_bg,
            )
            .map_err(|e| format!("render_to_image_cpu: {e}"))?;
            lumen_image::encode_png_rgba8(&image).map_err(|e| format!("PNG encoding: {e}"))
        }

        /// Open tabs in strip order for `list_tabs` (COMPAT-CORPUS-3-TABS).
        ///
        /// The address is the tab's page source (the requested URL; a server
        /// redirect is not reflected until the page itself navigates), the
        /// title is the page title once loaded, the strip title before that.
        pub(crate) fn automation_tab_list(&self) -> Vec<lumen_driver::TabInfo> {
            (0..self.tab_strip.len())
                .map(|idx| {
                    let entry = &self.tab_strip.tabs[idx];
                    let (url, title) = match self.closed_tab_record(idx) {
                        Some(rec) => (rec.url, rec.title),
                        None => ("about:blank".to_owned(), entry.title.clone()),
                    };
                    lumen_driver::TabInfo { id: entry.id, url, title, active: idx == self.tab_strip.active }
                })
                .collect()
        }

        /// Stable id of [`Self::automation_tab`] while a page-driven tab
        /// switch (`window.open()`, `target=_blank`) keeps it parked in
        /// `bg_tabs`; `None` when it is the active tab or no longer open
        /// (BUG-1199).
        pub(crate) fn automation_tab_in_background(&self) -> Option<usize> {
            self.automation_tab.filter(|&id| self.tab_strip.inactive_index_of(id).is_some())
        }

    /// Return a cloneable [`InputSender`] for injecting synthetic input events.
    ///
    /// Callers on any thread can use the sender to enqueue [`InputCommand`]s;
    /// they are drained and dispatched in `about_to_wait`.
    #[allow(dead_code)]
    pub fn input_sender(&self) -> input::InputSender {
        self.input_tx.clone()
    }

    /// Return a cloneable handle for driving this window's automation channel (SDC-2).
    ///
    /// Callers on any thread can use this to send [`AutomationCommand`]s and
    /// block for their reply; commands are drained and dispatched in `about_to_wait`.
    #[allow(dead_code)]
    pub fn automation_handle(&self) -> AutomationHandle {
        AutomationHandle::new(self.automation_cmd_tx.clone())
    }
}

/// An automation `Target` resolved against the live layout tree: the OS-window
/// CSS-pixel point a click should be delivered at, plus the page node that point
/// was derived from. `node` is `None` for `Target::Point` — a raw coordinate
/// names no element (BUG-1044).
pub(crate) struct ResolvedTarget {
    /// OS-window CSS x, in `handle_click_at`'s space.
    pub(crate) x: f32,
    /// OS-window CSS y, in `handle_click_at`'s space.
    pub(crate) y: f32,
    /// The element the caller named, when it named one.
    pub(crate) node: Option<lumen_dom::NodeId>,
}

/// Is `hit` the automation target `node` itself, or something inside it
/// (BUG-1044)?
///
/// `HitTestResult::path` is the hit's ancestor chain bottom-up (`path[0] ==
/// hit.node`, last entry = layout root), so `target ∈ path` answers both halves
/// at once: equal to the hit, or an ancestor of it — i.e. the hit is the target
/// or its descendant. `source_node` is checked separately because an `InlineRun`
/// reports the *element* owning the run as `node` and the text node that was
/// actually under the point as `source_node`; the latter is not on the path, so
/// a caller naming that text node by id would otherwise read as a miss.
pub(crate) fn hit_belongs_to_target(
    hit: &lumen_paint::HitTestResult,
    target: lumen_dom::NodeId,
    doc: Option<&lumen_dom::Document>,
) -> bool {
    // Псевдо-бокс scroll-контрола (`::scroll-button()`/`::scroll-marker`)
    // адресуется originating-элементу: клик по кнопке scroller'а — это клик
    // по самому scroller'у (CSS Overflow L5, WPT `scroll-buttons-scroll-distance`).
    if hit.pseudo.is_some_and(|p| p.origin == target) {
        return true;
    }
    if hit.source_node == target || hit.path.contains(&target) {
        return true;
    }
    // Inline elements own no LayoutBox: a click inside `<a>` reports the
    // frag's *text* node as `source_node`, and the run's `path` holds the
    // block container — neither equals the `<a>` itself. Walk the source
    // node's ancestors instead: the target belongs iff it contains the
    // hit text, which is exactly what a real click on the element means.
    // `doc == None` keeps the strict pre-inline behavior (tests).
    let Some(doc) = doc else { return false };
    let mut cur = doc.get(hit.source_node).parent;
    while let Some(id) = cur {
        if id == target {
            return true;
        }
        cur = doc.get(id).parent;
    }
    false
}

/// Collect the concatenated text content of `id`'s subtree (SDC-2 `Query` support).
pub(crate) fn collect_automation_text(doc: &lumen_dom::Document, id: lumen_dom::NodeId, out: &mut String) {
    let node = doc.get(id);
    if let NodeData::Text(s) = &node.data {
        out.push_str(s);
    }
    for &child in &node.children {
        collect_automation_text(doc, child, out);
    }
}

/// Convert a `lumen_a11y::AXNode` into the driver's public `A11yNode` reply
/// type (SDC-2 `A11yTree` support). Mirrors `lumen_driver`'s own private
/// conversion in `session.rs`/`winit_session.rs` — kept local here since the
/// shell has no dependency the other direction.
pub(crate) fn automation_ax_node(
    ax: &lumen_a11y::AXNode,
    bounds: &std::collections::HashMap<u32, lumen_driver::A11yBounds>,
) -> lumen_driver::A11yNode {
    let state = lumen_driver::A11yState {
        disabled: ax.state.disabled,
        checked: ax.state.checked,
        expanded: ax.state.expanded,
        hidden: ax.state.hidden,
        selected: ax.state.selected,
        pressed: ax.state.pressed,
        required: ax.state.required,
        readonly: ax.state.readonly,
        invalid: ax.state.invalid,
        level: ax.state.level,
    };
    lumen_driver::A11yNode {
        node_id: ax.node_id.raw(),
        role: ax.role.as_str().to_owned(),
        name: ax.name.clone(),
        description: ax.description.clone(),
        placeholder: ax.placeholder.clone(),
        state,
        bounds: bounds.get(&ax.node_id.raw()).copied(),
        children: ax
            .children
            .iter()
            .map(|c| automation_ax_node(c, bounds))
            .collect(),
    }
}

/// Union of `[x, y, w, h]` frag rects into one `Rect` — `None` on empty.
/// Shared by the inline-element fallbacks in `resolve_automation_target`.
fn union_inline_rects(rs: &[[f32; 4]]) -> Option<lumen_core::geom::Rect> {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for r in rs {
        x0 = x0.min(r[0]);
        y0 = y0.min(r[1]);
        x1 = x1.max(r[0] + r[2]);
        y1 = y1.max(r[1] + r[3]);
    }
    (x0 <= x1 && y0 <= y1).then(|| lumen_core::geom::Rect::new(x0, y0, x1 - x0, y1 - y0))
}
