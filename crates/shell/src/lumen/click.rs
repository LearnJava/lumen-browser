//! What a left-button click at a viewport position does to the page.
//!
//! `handle_click_at` is the single entry point for both a real winit
//! `MouseInput::Pressed` and an injected `InputCommand::Click`, so the two
//! paths share identical hit-testing and dispatch. It converts to page
//! coordinates (`page_point`), hit-tests the layout tree, and from there
//! reaches link activation, form controls, the spell menu, focus changes and —
//! for a submit control — `run_form_submission`.
//!
//! SPLIT-SH6 (2026-08-27): moved verbatim out of `main.rs`. Behaviour and the
//! method body are unchanged; only the module path and the visibility of
//! `handle_click_at` differ.

use crate::*;

/// THREAD-9 срез 6: клик, диспетчеризованный в движок, но ещё не получивший
/// ответа «не отменён ли `preventDefault()`». Хранит всё, что нужно нативной
/// активации ([`Lumen::click_activate`]), чтобы UI-поток не ждал движок.
#[derive(Clone)]
pub(crate) struct PendingClick {
    x_css: f32,
    y_css: f32,
    page_x: f32,
    page_y: f32,
    scroll_y: f32,
    hit_result: Option<lumen_paint::HitTestResult>,
    click_log_hit: Option<(u32, String, String, String)>,
    /// Страница на момент клика: ответ про другую страницу отбрасывается.
    display_url: String,
    queued_at: std::time::Instant,
    /// Модификаторы в момент клика (`link_open::MOD_*`): активация может
    /// случиться позже, когда клавиши уже отпущены (UX-LINK-CLICKS).
    mods: u8,
}

impl Lumen {
    /// Set `select_dropdown_node` and mirror the `:open` sentinel
    /// (`data-lumen-select-open`) into the page DOM — CSS Selectors L4
    /// `:open` reads it during the same relayout the dropdown needs.
    pub(crate) fn set_select_dropdown_node(&mut self, node: Option<NodeId>) {
        let prev = std::mem::replace(&mut self.select_dropdown_node, node);
        if let Some(src) = self.layout_source.as_ref() {
            let mut doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = prev {
                forms::set_select_open_sentinel(&mut doc, p, false);
                self.note_sentinel_touch(p, "data-lumen-select-open");
            }
            if let Some(n) = node {
                forms::set_select_open_sentinel(&mut doc, n, true);
                self.note_sentinel_touch(n, "data-lumen-select-open");
            }
        }
        // `:open` is a style input: the sentinel attribute only reaches the
        // cascade on a relayout, and the dropdown itself paints from a redraw
        // snapshot — without this, `select:open` rules (and `:open`-keyed
        // invalidation) stay stale until the next unrelated relayout.
        if prev != node {
            self.relayout_form();
        }
    }

    /// Tell the page's DOM-touch tracker that the shell wrote `attr` on `nid`
    /// — sentinel attributes (`data-lumen-*-open`) are cascade inputs for
    /// `:open`, and without the touch the next relayout's incremental restyle
    /// keeps the node's stale style (BUG-935 channel, same as intrinsic
    /// `width`/`height` writes).
    fn note_sentinel_touch(&self, nid: NodeId, attr: &'static str) {
        let raw = nid.raw();
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.note_shell_attr_write(raw, attr);
        });
    }

    /// Mirror whichever page-level input picker is open (`color_picker_node` /
    /// `date_picker_node`) into the DOM as `data-lumen-input-open` — the
    /// sentinel `:open` reads for `<input>`. Picker open/close sites all over
    /// the click/hint/tabs paths mutate the node fields directly, so this sync
    /// runs after every click dispatch and whenever the fields change through
    /// [`Self::set_input_picker_node`].
    pub(crate) fn sync_input_picker_sentinel(&mut self) {
        let desired = self
            .color_picker_node
            .or(self.date_picker_node)
            .or(self.datalist_picker_node);
        if self.input_picker_sentinel == desired {
            return;
        }
        let prev = std::mem::replace(&mut self.input_picker_sentinel, desired);
        if let Some(src) = self.layout_source.as_ref() {
            let mut doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(p) = prev {
                forms::set_input_picker_sentinel(&mut doc, p, false);
                self.note_sentinel_touch(p, "data-lumen-input-open");
            }
            if let Some(n) = desired {
                forms::set_input_picker_sentinel(&mut doc, n, true);
                self.note_sentinel_touch(n, "data-lumen-input-open");
            }
        }
        self.relayout_form();
    }

    /// Single write path for `color_picker_node`/`date_picker_node` from the
    /// JS-facing picker request — keeps the `:open` sentinel in step.
    pub(crate) fn set_input_picker_node(&mut self, color: Option<NodeId>, date: Option<NodeId>) {
        self.color_picker_node = color;
        self.date_picker_node = date;
        self.sync_input_picker_sentinel();
    }

    /// Write path for `datalist_picker_node` (text-like `<input list=…>`
    /// popup state — no popup UI, `:open` tracking only).
    pub(crate) fn set_datalist_picker_node(&mut self, node: Option<NodeId>) {
        self.datalist_picker_node = node;
        self.sync_input_picker_sentinel();
    }

    /// Remove `data-lumen-*-open` sentinel attributes no tracked picker /
    /// dropdown node owns. `showPicker()` writes the attribute synchronously
    /// in JS (so `:open` matches in the same script turn) while the
    /// shell-side picker state only catches up when the queued request
    /// drains — a click processed in between used to leave the stale
    /// attribute behind, keeping `:open` matching after the picker was
    /// dismissed (WPT `input-element-pseudo-open*.optional.html`).
    fn sweep_stale_open_sentinels(&mut self) {
        let keep_input = self
            .color_picker_node
            .or(self.date_picker_node)
            .or(self.datalist_picker_node);
        let keep_select = self.select_dropdown_node;
        let Some(src) = self.layout_source.as_ref() else { return };
        let mut removals: Vec<(NodeId, &'static str)> = Vec::new();
        {
            let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
            for (sel, keep, attr) in [
                ("[data-lumen-input-open]", keep_input, "data-lumen-input-open"),
                ("[data-lumen-select-open]", keep_select, "data-lumen-select-open"),
            ] {
                for nid in lumen_layout::selector_query::query_all(&doc, sel) {
                    if Some(nid) != keep {
                        removals.push((nid, attr));
                    }
                }
            }
        }
        if removals.is_empty() {
            return;
        }
        {
            let mut doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
            for (nid, attr) in &removals {
                if *attr == "data-lumen-input-open" {
                    forms::set_input_picker_sentinel(&mut doc, *nid, false);
                } else {
                    forms::set_select_open_sentinel(&mut doc, *nid, false);
                }
            }
        }
        for (nid, attr) in removals {
            self.note_sentinel_touch(nid, attr);
        }
        self.relayout_form();
    }

    /// Open the UA picker `showPicker()` asked for (HTML LS §4.10.5.1.14 /
    /// §4.10.7): `<select>` → its dropdown, `<input type=color>` → the color
    /// picker, `type=date` → the date picker, `type=file` → the file dialog.
    /// Types without a picker UI are ignored — the shim already threw
    /// `NotSupportedError` for them before queueing the request.
    ///
    /// The request is only honoured while its sentinel attribute is still on
    /// the element: JS sets it synchronously for `:open`, and a click that
    /// landed before this drain already swept it — reopening then would
    /// resurrect a picker the user dismissed.
    pub(crate) fn show_picker_for(&mut self, id: NodeId) {
        let Some(src) = self.layout_source.as_ref() else { return };
        let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
        // The request may outlive its node (removed between showPicker() and
        // the drain) — `doc.get` on a stale id is not safe to call blindly.
        if !doc.contains_id(id) {
            return;
        }
        let NodeData::Element { name, .. } = &doc.get(id).data else { return };
        let local = name.local.as_str();
        if local == "select" {
            let fresh = doc.get(id).get_attr("data-lumen-select-open").is_some();
            drop(doc);
            if fresh {
                self.set_select_dropdown_node(Some(id));
            }
            return;
        }
        if local != "input" {
            return;
        }
        let ty = doc
            .get(id)
            .get_attr("type")
            .map(|t| t.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "text".into());
        let wants_open = doc.get(id).get_attr("data-lumen-input-open").is_some();
        match ty.as_str() {
            "color" if wants_open => {
                drop(doc);
                self.set_input_picker_node(Some(id), None);
                self.request_redraw();
            }
            "date" | "datetime-local" | "week" | "month" | "time" if wants_open => {
                let (y, m) = forms::parse_date_value(doc.control_value(id).as_ref())
                    .map(|(y, m, _)| (y, m))
                    .unwrap_or_else(forms::today_year_month);
                drop(doc);
                self.set_input_picker_node(None, Some(id));
                self.date_picker_year = y;
                self.date_picker_month = m;
                self.request_redraw();
            }
            "file" => {
                drop(doc);
                self.open_file_picker(id);
            }
            // `<input type=text list=…>`: the datalist popup has no UI yet —
            // track the open state only so `:open` reflects `showPicker()`.
            "text" | "search" | "tel" | "url" | "email" | "password"
                if wants_open
                    && doc.get(id).get_attr("list").is_some_and(|v| !v.is_empty()) =>
            {
                drop(doc);
                self.set_datalist_picker_node(Some(id));
            }
            _ => {}
        }
    }

    /// Клик по точке вьюпорта — и, если он сдвинул фокус ВНУТРИ фрейма,
    /// пересчёт под-документа (BUG-480 срез 23).
    ///
    /// Обёртка, а не строка в конце тела: у `handle_click_at_inner` два
    /// выхода — ранний `return` ветки фрейма и обычный конец страничной, — и
    /// проверка в одном из них молча не покрывала бы второй. Страница платит
    /// за смену `:focus` тем же самым (`relayout_chrome` в теле ниже).
    pub(crate) fn handle_click_at(&mut self, x_css: f32, y_css: f32) {
        self.handle_click_at_mode(x_css, y_css, false);
    }

    /// Automation/synthetic click (`AutomationCommand::Click`, injected
    /// `InputCommand::Click`): unlike the real release path — which already
    /// fired `pointerdown`/`mousedown` on press — this entry must replay the
    /// full press+release sequence itself, or page listeners for
    /// `mousedown`/`mouseup`/`pointerdown`/`pointerup` never run (WPT
    /// `focus-visible-007` relies on `mousedown` to flip input modality).
    ///
    /// Hit-тест здесь идёт по СВЕЖЕМУ flush-layout, а не по закоммиченному
    /// `layout_box`: automation-клики приходят сразу после
    /// `getBoundingClientRect`/`scrollIntoView`, которые синхронно флашат
    /// стиль+layout на движковом потоке, а `layout_box` UI-потока обновляется
    /// только следующим relayout-тиком. Расхождение отправляло клик мимо
    /// цели (WPT `focus-visible-018-2`). Реальный mouse-путь
    /// (`handle_click_at`) оверрайд не ставит и работает по-прежнему.
    /// CSS `:active` target for a pointer press landing on `nid`: a `<label>`
    /// press activates its labeled control (HTML LS §4.10.4 forwards the
    /// click), and browsers reflect that in `:active` — WPT
    /// `checkable-active-onblur-with-click` expects `input:active` while the
    /// label itself is held.
    pub(crate) fn pointer_active_target(&self, nid: NodeId) -> NodeId {
        let Some(src) = self.layout_source.as_ref() else {
            return nid;
        };
        let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
        // `nid` may be a text node (the hit's `source_node` for inline runs) —
        // `:active` lives on elements, so climb to the nearest element ancestor.
        let mut cur = nid;
        for _ in 0..64 {
            let Some(node) = doc.try_get(cur) else {
                return nid;
            };
            if node.element_name().is_some() {
                break;
            }
            let Some(p) = node.parent else {
                return nid;
            };
            cur = p;
        }
        let Some(node) = doc.try_get(cur) else {
            return nid;
        };
        if node.element_name().map(|q| q.local.as_str()) == Some("label")
            && let Some(control) = crate::forms::labeled_control(&doc, cur)
        {
            return control;
        }
        cur
    }

    /// `PseudoKind` обратно из u8 — зеркало `kind as u8` на стороне
    /// `_lumen_hit_test_at_point` (fieldless enum, дискриминанты стабильны
    /// внутри одного бинаря). `None`-дискриминант (0) в протоколе не
    /// встречается: не-псевдо шлёт -1.
    fn pseudo_kind_from_u8(v: u8) -> lumen_layout::PseudoKind {
        use lumen_layout::PseudoKind as P;
        match v {
            0 => P::None,
            1 => P::FirstLetter,
            2 => P::Before,
            3 => P::After,
            4 => P::FirstLine,
            5 => P::Marker,
            6 => P::ScrollMarker,
            7 => P::ScrollMarkerGroup,
            8 => P::ScrollButtonBlockStart,
            9 => P::ScrollButtonInlineStart,
            10 => P::ScrollButtonInlineEnd,
            11 => P::ScrollButtonBlockEnd,
            _ => P::None,
        }
    }

    /// Fresh-layout hit-test override shared by the automation click and
    /// release halves — `layout_box` may lag a same-turn flush behind what
    /// the page sees.
    fn set_automation_hit_override(&mut self, x_css: f32, y_css: f32) {
        let (page_x, page_y) = self.page_point(x_css, y_css);
        let script = format!("_lumen_hit_test_at_point({page_x}, {page_y})");
        let qr = route_query_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            move |j| j.eval_js_value(&script),
        );
        if std::env::var_os("LUMEN_SM_DEBUG").is_some() {
            eprintln!("[hit-ovr] css=({x_css},{y_css}) page=({page_x},{page_y}) ids={:?}", qr.as_ref().map(|q| q.clone().unwrap_or_default()));
        }
        if let Some(Ok(json)) = qr
        && let Ok(ids) = serde_json::from_str::<Vec<f64>>(&json)
        {
            self.automation_hit_override = Some(match ids.as_slice() {
                // Элементы 4–5 (псевдо-вид `PseudoKind` и `origin.node`) —
                // старый формат из 3 элементов читается как «без псевдо».
                [n, s, i, k, o] | [n, s, i, k, o, ..] => Some(lumen_paint::HitTestResult {
                    node: NodeId::from_raw(*n as u32),
                    source_node: NodeId::from_raw(*s as u32),
                    inline_source: (*i >= 0.0).then(|| NodeId::from_raw(*i as u32)),
                    local_point: Point::new(0.0, 0.0),
                    path: vec![NodeId::from_raw(*n as u32)],
                    cursor: lumen_layout::Cursor::Auto,
                    user_select: lumen_layout::UserSelect::Auto,
                    pseudo: (*k >= 0.0 && *o >= 0.0).then(|| lumen_paint::PseudoHit {
                        kind: Self::pseudo_kind_from_u8(*k as u8),
                        origin: NodeId::from_raw(*o as u32),
                    }),
                }),
                [n, s, i] => Some(lumen_paint::HitTestResult {
                    node: NodeId::from_raw(*n as u32),
                    source_node: NodeId::from_raw(*s as u32),
                    inline_source: (*i >= 0.0).then(|| NodeId::from_raw(*i as u32)),
                    local_point: Point::new(0.0, 0.0),
                    path: vec![NodeId::from_raw(*n as u32)],
                    cursor: lumen_layout::Cursor::Auto,
                    user_select: lumen_layout::UserSelect::Auto,
                    pseudo: None,
                }),
                _ => None,
            });
        }
    }

    pub(crate) fn handle_click_at_automation(&mut self, x_css: f32, y_css: f32) {
        self.set_automation_hit_override(x_css, y_css);
        self.handle_click_at_mode(x_css, y_css, true);
    }

    /// Release half of an automation `pointerDown`/`pointerUp` pair: the
    /// press events already went out on `PointerDown`, so the click pipeline
    /// runs with `press_events = false` — focus move, `click` dispatch and
    /// activation only.
    pub(crate) fn handle_release_at_automation(&mut self, x_css: f32, y_css: f32) {
        self.set_automation_hit_override(x_css, y_css);
        self.handle_click_at_mode(x_css, y_css, false);
    }

    fn handle_click_at_mode(&mut self, x_css: f32, y_css: f32, press_events: bool) {
        // BUG-1624: a click on the page takes focus away from the address bar
        // (as in every browser: the omnibox blurs and reverts). Left open it
        // kept swallowing keys first (`handle_key`) while the page field the
        // click focused painted its own caret — two carets, typing in the URL.
        self.address_bar.close();
        let before = self.focused_frame;
        self.handle_click_at_inner(x_css, y_css, press_events);
        // Click-outside branches close `color_picker_node`/`date_picker_node`
        // directly; keep the `:open` sentinel in step on every dispatch, then
        // sweep sentinel attributes a not-yet-drained `showPicker()` left on
        // nodes the shell does not track.
        self.sync_input_picker_sentinel();
        self.sweep_stale_open_sentinels();
        if self.focused_frame != before {
            self.notify_frame_focus(before, self.focused_frame);
            self.refresh_frames(None);
        }
    }

    /// `true`, если `navigate-to` документа запрещает переход по ссылке
    /// `href` — GAP-CSPENF срез 33.
    ///
    /// `href` резолвится относительно адреса документа ДО проверки (то же
    /// место, где каждая ветка перехода ниже его резолвит для самой
    /// навигации), поэтому политика сравнивается с настоящим адресом
    /// назначения, а не с сырым значением атрибута — та же ловушка, на
    /// которой срез 4 сначала «fail open»-ил для `<img src>`.
    ///
    /// Диспатчит `securitypolicyviolation` (тот же `route_task_js`/
    /// `fire_csp_violation`, что и `form-action` в `form_submit.rs`) перед
    /// возвратом, так что вызывающему остаётся только выйти из обработки
    /// клика.
    ///
    /// GAP-CSPENF срез 52: гейтит уже АПГРЕЙЖЕННЫЙ адрес
    /// (`upgrade_navigation_url`, UIR §4.1 шаг 5 — перед шагом 6, тем же
    /// порядком, что каждый fetch-гейт этой дорожки с среза 43), поэтому
    /// каждая ветка навигации ниже обязана резолвить `href` тем же способом
    /// (`Self::resolve_and_upgrade_href`), а не сырым `resolve_href` — иначе
    /// проверка и реальный переход смотрели бы на разные URL.
    pub(super) fn navigate_to_link_blocked(
        &mut self,
        csp_gate: Option<&(Vec<lumen_network::csp::CspPolicy>, String)>,
        href: &str,
    ) -> bool {
        let Some((policy, original_policy)) = csp_gate else {
            return false;
        };
        let resolved = self.resolve_and_upgrade_href(csp_gate, href);
        let self_origin = self.source.resource_base().and_then(|b| b.origin());
        if !crate::csp_enforce::navigate_to_blocked(policy, &resolved, self_origin.as_ref()) {
            return false;
        }
        let original_policy = original_policy.clone();
        let blocked = resolved.clone();
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
            j.fire_csp_violation("navigate-to", &blocked, &original_policy);
        });
        eprintln!("links: navigation to {resolved} blocked by CSP navigate-to");
        true
    }

    /// Resolve `href` against the document's base and, if the document's CSP
    /// carries `upgrade-insecure-requests`, rewrite an `http:` result to
    /// `https:` — GAP-CSPENF срез 52. Every navigation branch reached after
    /// [`Self::navigate_to_link_blocked`] must call this instead of
    /// `self.source.resolve_href` directly, or the gate check above and the
    /// address actually navigated to would disagree on which URL they mean.
    pub(super) fn resolve_and_upgrade_href(
        &self,
        csp_gate: Option<&(Vec<lumen_network::csp::CspPolicy>, String)>,
        href: &str,
    ) -> String {
        let resolved = self.source.resolve_href(href);
        crate::csp_enforce::upgrade_navigation_url(csp_gate, &resolved)
    }

    /// Сообщить JS-контекстам фреймов о смене фокуса внутри под-документа —
    /// `document.activeElement` ребёнка (BUG-480 срез 23).
    ///
    /// Страница делает то же самое `notify_focus_changed` по своему контексту;
    /// здесь адресат — контекст РЕБЁНКА, поэтому вызов уходит прямым `eval_js`
    /// по его хэндлу, а не через `route_task_js` (тот знает только контекст
    /// страницы — та же причина, что у `frame_mouse_event` и у клавиатурных
    /// событий среза 22).
    ///
    /// Уведомляются ОБА фрейма — покинутый и получивший фокус: без первого
    /// `document.activeElement` ушедшего остался бы указывать на свой узел, и
    /// два под-документа одновременно считали бы себя сфокусированными.
    #[allow(unused_variables)] // хэндл читается только под feature = "v8"
    pub(crate) fn notify_frame_focus(
        &mut self,
        before: Option<(usize, NodeId)>,
        after: Option<(usize, NodeId)>,
    ) {
        #[cfg(feature = "v8")]
        {
            let notify = |idx: usize, nid: Option<NodeId>| {
                if let Some(js) = self.frames.get(idx).and_then(|h| h.js.clone()) {
                    js.notify_focus_changed(nid.map(|n| n.index() as u32));
                }
            };
            if let Some((idx, _)) = before
                && before.map(|(i, _)| i) != after.map(|(i, _)| i)
            {
                notify(idx, None);
            }
            if let Some((idx, nid)) = after {
                notify(idx, Some(nid));
            }
        }
    }

    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn handle_click_at_inner(&mut self, x_css: f32, y_css: f32, press_events: bool) {
        // Снимаем оверрайд hit-теста в самом начале: ранние ветки (пикеры,
        // инспектор) возвращаются до точки его применения, а оставленный
        // `Some` достался бы следующему — возможно, настоящему — клику.
        let hit_override = self.automation_hit_override.take();
        // Dismiss validation tooltip on any non-scrollbar click.
        self.validation_tooltip = None;
        let scroll_y = self.scroll_y;
        // `x_css`/`y_css` are window-CSS coords (chrome origin included), but
        // every overlay hit-test below (`hit_color_swatch`, `hit_date_picker`,
        // `hit_select_option`) compares against page-viewport rects
        // (`anchor.y - scroll_y`). Strip the chrome origin once — without it
        // picker/dropdown clicks land `page_offset` (~chrome height) low and
        // either miss the control or hit the wrong cell (WPT
        // `input-element-pseudo-open*`: the close-click fell on the picker's
        // prev-month arrow instead of the button).
        let (off_x, off_y) = self.page_offset();
        let pv_x = x_css - off_x;
        let pv_y = y_css - off_y;

        // DevTools inspector: a click pins the box under the cursor and shows
        // its computed style, suppressing normal navigation / JS dispatch.
        if self.dom_inspector.visible {
            let win_w_css = self.viewport_width_css();
            // Click inside the right-docked panel → the engine chrome owns it.
            if self.dom_inspector.is_panel_click(x_css, win_w_css) {
                return;
            }
            // Click on the page → pin the box under cursor.
            let (page_x, page_y) = self.page_point(x_css, y_css);
            if let Some(hit) = self
                .layout_box
                .as_ref()
                .and_then(|lb| hit_test(Point::new(page_x, page_y), lb))
            {
                let node = hit.node;
                let label = self
                    .layout_source
                    .as_ref()
                    .map(|src| {
                        devtools::inspector::element_label(&src.document.lock().unwrap(), node)
                    })
                    .unwrap_or_else(|| format!("NodeId({})", node.index()));
                let props = self
                    .layout_box
                    .as_ref()
                    .and_then(|lb| devtools::inspector::find_box(lb, node))
                    .map(devtools::inspector::computed_style_map)
                    .unwrap_or_default();
                let computed_props = self
                    .layout_box
                    .as_ref()
                    .and_then(|lb| devtools::inspector::find_box(lb, node))
                    .map(|lb| {
                        let mut entries: Vec<(String, String)> =
                            computed_style_to_map(&lb.style).into_iter().collect();
                        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
                        entries
                    })
                    .unwrap_or_default();
                let styles_rules: Vec<(String, Vec<(String, String)>)> = self
                    .layout_source
                    .as_ref()
                    .map(|src| {
                        let doc = src.document.lock().unwrap();
                        lumen_layout::matched_rules_for_node(&doc, node, &src.stylesheet)
                            .into_iter()
                            .map(|r| (r.selector, r.declarations))
                            .collect()
                    })
                    .unwrap_or_default();
                self.dom_inspector.select(node, label, props, styles_rules, computed_props);
                self.relayout_chrome_host();
                self.request_redraw();
            }
            return;
        }

        // ── Color picker swatch hit ──────────────────────
        // Check if click lands on an open color picker swatch.
        // Compute swatch result inside a scoped borrow, then act.
        let picker_swatch_result: Option<(NodeId, [u8; 3])> = {
            let picker_node = self.color_picker_node;
            picker_node.and_then(|pn| {
                let anchor = forms::find_box_rect(
                    self.layout_box.as_ref()?,
                    pn,
                )?;
                let color = forms::hit_color_swatch(
                    anchor, scroll_y, pv_x, pv_y,
                )?;
                Some((pn, color))
            })
        };
        if let Some((pn, color)) = picker_swatch_result {
            self.color_picker_node = None;
            let css_color = forms::swatch_to_css_color(color);
            if let Some(src) = self.layout_source.as_mut() {
                forms::set_value(&mut src.document.lock().unwrap(), pn, &css_color);
            }
            // Shell-side control write: the DOM-touch tracker hears of it here, not
            // from the JS echo — see `Lumen::write_field_value`.
            self.note_shell_control_write(pn);
            self.form_state.entry(pn).or_default().value = css_color;
            // ADR-016 M2.2c-3: value already in the document; no post-read → off-thread.
            self.relayout_form();
            return;
        }
        // Any click outside the picker closes it.
        self.color_picker_node = None;

        // ── Frame color picker swatch hit (FRAME-6) ───────
        // Зеркало страничной проверки выше, но anchor ищется в layout
        // РЕБЁНКА и переводится в координаты страницы `frame_overlay_anchor`
        // (`frame_forms.rs`) — оверлей рисуется viewport-locked поверх всего,
        // как и страничный, так что `x_css`/`y_css` сравниваются напрямую.
        let frame_picker_swatch_result: Option<(usize, NodeId, [u8; 3])> = self
            .frame_color_picker
            .and_then(|(idx, pn)| {
                let anchor = self.frame_overlay_anchor(idx, pn)?;
                let color = forms::hit_color_swatch(anchor, scroll_y, pv_x, pv_y)?;
                Some((idx, pn, color))
            });
        if let Some((idx, pn, color)) = frame_picker_swatch_result {
            self.frame_color_picker = None;
            let css_color = forms::swatch_to_css_color(color);
            self.with_frame_doc(idx, |doc| forms::set_value(doc, pn, &css_color));
            self.refresh_frames(Some(idx));
            return;
        }
        // Any click outside the frame picker closes it.
        self.frame_color_picker = None;

        // ── Date picker hit ──────────────────────────────
        let date_hit: Option<(NodeId, forms::DatePickerHit)> = {
            let dp_node = self.date_picker_node;
            dp_node.and_then(|dn| {
                let anchor = forms::find_box_rect(self.layout_box.as_ref()?, dn)?;
                let vp_w2 = self.viewport_width_css();
                let hit = forms::hit_date_picker(anchor, scroll_y, vp_w2, self.date_picker_year, self.date_picker_month, pv_x, pv_y);
                Some((dn, hit))
            })
        };
        if let Some((dn, hit)) = date_hit {
            match hit {
                forms::DatePickerHit::Prev => {
                    let (ny, nm) = forms::advance_month(self.date_picker_year, self.date_picker_month, -1);
                    self.date_picker_year = ny;
                    self.date_picker_month = nm;
                    self.request_redraw();
                    return;
                }
                forms::DatePickerHit::Next => {
                    let (ny, nm) = forms::advance_month(self.date_picker_year, self.date_picker_month, 1);
                    self.date_picker_year = ny;
                    self.date_picker_month = nm;
                    self.request_redraw();
                    return;
                }
                forms::DatePickerHit::Day(day) => {
                    self.date_picker_node = None;
                    let date_str = forms::format_date_value(self.date_picker_year, self.date_picker_month, day);
                    if let Some(src) = self.layout_source.as_mut() {
                        forms::set_value(&mut src.document.lock().unwrap(), dn, &date_str);
                    }
                    self.note_shell_control_write(dn);
                    self.form_state.entry(dn).or_default().value = date_str;
                    // ADR-016 M2.2c-3: async-safe form mutation — see color picker.
                    self.relayout_form();
                    return;
                }
                forms::DatePickerHit::None => {}
            }
        }
        // Any click outside the date picker closes it.
        self.date_picker_node = None;
        // The datalist popup has no hit zone — any click that survived the
        // picker checks above is outside it, so it closes unconditionally
        // (a click on the input itself re-opens it via `classify_click`).
        self.datalist_picker_node = None;

        // ── Frame date picker hit (FRAME-6) ───────────────
        let frame_date_hit: Option<(usize, NodeId, forms::DatePickerHit)> =
            self.frame_date_picker.and_then(|(idx, dn)| {
                let anchor = self.frame_overlay_anchor(idx, dn)?;
                let vp_w2 = self.viewport_width_css();
                let hit = forms::hit_date_picker(
                    anchor, scroll_y, vp_w2,
                    self.frame_date_picker_year, self.frame_date_picker_month,
                    pv_x, pv_y,
                );
                Some((idx, dn, hit))
            });
        if let Some((idx, dn, hit)) = frame_date_hit {
            match hit {
                forms::DatePickerHit::Prev => {
                    let (ny, nm) = forms::advance_month(
                        self.frame_date_picker_year, self.frame_date_picker_month, -1,
                    );
                    self.frame_date_picker_year = ny;
                    self.frame_date_picker_month = nm;
                    self.request_redraw();
                    return;
                }
                forms::DatePickerHit::Next => {
                    let (ny, nm) = forms::advance_month(
                        self.frame_date_picker_year, self.frame_date_picker_month, 1,
                    );
                    self.frame_date_picker_year = ny;
                    self.frame_date_picker_month = nm;
                    self.request_redraw();
                    return;
                }
                forms::DatePickerHit::Day(day) => {
                    self.frame_date_picker = None;
                    let date_str = forms::format_date_value(
                        self.frame_date_picker_year, self.frame_date_picker_month, day,
                    );
                    self.with_frame_doc(idx, |doc| forms::set_value(doc, dn, &date_str));
                    self.refresh_frames(Some(idx));
                    return;
                }
                forms::DatePickerHit::None => {}
            }
        }
        // Any click outside the frame date picker closes it.
        self.frame_date_picker = None;

        // ── Select dropdown option hit ───────────────────
        // Check if click lands on an open <select> dropdown.
        let select_hit: Option<(NodeId, usize)> = {
            let sel_node = self.select_dropdown_node;
            sel_node.and_then(|sn| {
                let anchor = forms::find_box_rect(self.layout_box.as_ref()?, sn)?;
                let opts_count = self.layout_source.as_ref()
                    .map(|src| forms::collect_select_options(&src.document.lock().unwrap(), sn).len())
                    .unwrap_or(0);
                let vp_h = self.viewport_height_css();
                let vp_w2 = self.viewport_width_css();
                let idx = forms::hit_select_option(anchor, opts_count, scroll_y, vp_w2, vp_h, pv_x, pv_y)?;
                Some((sn, idx))
            })
        };
        if let Some((sn, idx)) = select_hit {
            self.set_select_dropdown_node(None);
            if let Some(src) = self.layout_source.as_mut() {
                let mut doc = src.document.lock().unwrap();
                let opts = forms::collect_select_options(&doc, sn);
                if !opts.get(idx).is_some_and(|o| o.disabled) {
                    forms::apply_select_choice(&mut doc, &opts, idx);
                    // Update form_state value so form submission includes the chosen value.
                    if let Some(chosen) = opts.get(idx) {
                        self.form_state.entry(sn).or_default().value = chosen.value.clone();
                    }
                    drop(doc);
                    // ADR-016 M2.2c-3: async-safe <select> choice — see color picker.
                    self.relayout_form();
                }
            }
            return;
        }
        // Any click outside the dropdown closes it.
        self.set_select_dropdown_node(None);

        // ── Frame select dropdown option hit (FRAME-6) ────
        let frame_select_hit: Option<(usize, NodeId, usize)> =
            self.frame_select_dropdown.and_then(|(idx, sn)| {
                let anchor = self.frame_overlay_anchor(idx, sn)?;
                let opts_count = self
                    .frames
                    .get(idx)
                    .and_then(|h| h.doc.lock().ok())
                    .map(|doc| forms::collect_select_options(&doc, sn).len())
                    .unwrap_or(0);
                let vp_h = self.viewport_height_css();
                let vp_w2 = self.viewport_width_css();
                let opt_idx =
                    forms::hit_select_option(anchor, opts_count, scroll_y, vp_w2, vp_h, pv_x, pv_y)?;
                Some((idx, sn, opt_idx))
            });
        if let Some((idx, sn, opt_idx)) = frame_select_hit {
            self.frame_select_dropdown = None;
            // Scoped so the `MutexGuard` (and the `self.frames` borrow behind
            // it) drop before `refresh_frames` needs `&mut self` again.
            let changed = self.frames.get(idx).is_some_and(|handle| {
                let Ok(mut doc) = handle.doc.lock() else { return false };
                let opts = forms::collect_select_options(&doc, sn);
                if opts.get(opt_idx).is_some_and(|o| o.disabled) {
                    return false;
                }
                forms::apply_select_choice(&mut doc, &opts, opt_idx);
                true
            });
            if changed {
                self.refresh_frames(Some(idx));
            }
            return;
        }
        // Any click outside the frame dropdown closes it.
        self.frame_select_dropdown = None;

        // ── Form control + link click ────────────────────
        // Single hit test shared by form dispatch and link navigation.
        //
        // BUG-437: the conversion is [`Self::page_point`], the same one the
        // render-time page transform (`page_offset()`) and the DevTools
        // inspector already use. It used to be open-coded here as
        // `left_dock() width` / `toolbar::CHROME_H`, which stopped matching
        // where the page is actually painted once engine chrome became the
        // default (CC-14): `#contentArea` starts at y=68, not at CHROME_H=72,
        // so every click hit-tested 4 px below the pixel the user aimed at and
        // controls within 4 px of an edge resolved to the wrong node.
        //
        // BUG-480 срез 16: тот же вызов отвечает и на вопрос «не внутри ли
        // фрейма эта точка» — hit-тест страницы по ней делается один раз.
        let (page_x, page_y) = self.page_point(x_css, y_css);
        let target = self.pointer_target(x_css, y_css);
        let frame_target = target.frame;
        // Оверрайд от `handle_click_at_automation`: hit по свежему flush-layout
        // движка. `Some(None)` — точка промаха и у свежего дерева тоже.
        let hit_result = match hit_override {
            Some(o) => o,
            None => target.page,
        };

        // Debug click log — активируется флагом --click-log или LUMEN_CLICK_LOG=1.
        // For click log: report both the hit box node (<p>) and the inline source_node
        // (<a> text node) so the log shows what find_link_href actually searches from.
        let click_log_hit: Option<(u32, String, String, String)> =
            if click_log::is_enabled() {
                hit_result.as_ref().and_then(|r| {
                    self.layout_source.as_ref().map(|src| {
                        let doc = src.document.lock().unwrap();
                        // Use source_node for tag/class info — it reveals the inline element.
                        let effective_id = r.source_node;
                        let node = doc.get(effective_id);
                        let (tag, id_attr, class_attr) =
                            if let NodeData::Element { name, attrs } = &node.data {
                                let id = attrs.iter()
                                    .find(|a| a.name.local == "id")
                                    .map(|a| a.value.as_str())
                                    .unwrap_or("");
                                let cls = attrs.iter()
                                    .find(|a| a.name.local == "class")
                                    .map(|a| a.value.as_str())
                                    .unwrap_or("");
                                (name.local.to_string(), id.to_owned(), cls.to_owned())
                            } else if let NodeData::Text(t) = &node.data {
                                // Show which text we clicked and note the parent element.
                                let parent_tag = node.parent
                                    .map(|pid| {
                                        let pn = doc.get(pid);
                                        if let NodeData::Element { name, .. } = &pn.data {
                                            format!("<{}>", name.local)
                                        } else {
                                            "?".to_owned()
                                        }
                                    })
                                    .unwrap_or_default();
                                let preview: String = t.chars().take(30).collect();
                                (format!("#text in {parent_tag}"), String::new(), format!("\"{preview}\""))
                            } else {
                                ("#other".to_owned(), String::new(), String::new())
                            };
                        (effective_id.index() as u32, tag, id_attr, class_attr)
                    })
                })
            } else {
                None
            };

        // Synthetic press (automation): replay `pointerdown` + `mousedown`
        // before the focus move below — UI Events §5.2 / Pointer Events §10
        // order (`pointerdown`, `mousedown`, then the press's default action
        // moves focus). The real path fired the same pair on `MouseInput`'s
        // press branch; `press_events` is set only for callers that never saw
        // a press. Frame clicks keep their own child-document events.
        let press_nid = if press_events && frame_target.is_none() {
            hit_result.as_ref().and_then(|r| {
                self.layout_source.as_ref().map(|src| {
                    let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
                    // Псевдо-бокс (`::scroll-button()`/`::scroll-marker`) не
                    // имеет DOM-узла: press адресуется originating-элементу.
                    let mut n = r.pseudo.map(|p| p.origin).unwrap_or(r.source_node);
                    while !matches!(doc.get(n).data, NodeData::Element { .. })
                        && let Some(p) = doc.get(n).parent
                    {
                        n = p;
                    }
                    n.index() as u32
                })
            })
        } else {
            None
        };
        #[cfg(feature = "v8")]
        if let Some(nid) = press_nid {
            self.js_pointer_event(nid, "pointerdown", x_css, y_css, 0, 1);
            self.js_click_event(nid, "mousedown", (x_css, y_css), (0, 1), self.click_streak.count());
        }

        // Track focused node for TypeText injection and CSS :focus matching.
        // Focus goes to the nearest *click-focusable* element at-or-above the
        // hit's inline source — the same element the click event below targets
        // (DOM LS: a click on inline text focuses the text's parent element,
        // and from there the nearest focusable ancestor, e.g. the <span
        // tabindex> inside the block box the hit test returned). Using the raw
        // hit box node focused the wrapping <div> instead — a non-focusable
        // element that swallows the `focus` event the page listens for on the
        // real target (WPT `focus-visible-003` et al.).
        // CSS Overflow L5 §3.3: клик по scroll-контролу (`::scroll-marker`,
        // `::scroll-button()`) не фокусирует лежащий под ним элемент — фокус
        // ставит активация в `click_activate` (scroll container становится
        // `document.activeElement`, `:focus*` — на псевдоэлементе).
        let pseudo_control_hit = hit_result
            .as_ref()
            .and_then(|r| r.pseudo)
            .is_some_and(|p| {
                matches!(
                    p.kind,
                    lumen_layout::PseudoKind::ScrollMarker
                        | lumen_layout::PseudoKind::ScrollButtonBlockStart
                        | lumen_layout::PseudoKind::ScrollButtonInlineStart
                        | lumen_layout::PseudoKind::ScrollButtonInlineEnd
                        | lumen_layout::PseudoKind::ScrollButtonBlockEnd
                )
            });
        let new_focused = if pseudo_control_hit {
            None
        } else {
            hit_result.as_ref().and_then(|r| {
                self.layout_source.as_ref().and_then(|src| {
                    let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
                    let mut n = r.source_node;
                    while !matches!(doc.get(n).data, NodeData::Element { .. })
                        && let Some(p) = doc.get(n).parent
                    {
                        n = p;
                    }
                    loop {
                        if focus_nav::click_focusable(&doc, n) {
                            return Some(n);
                        }
                        match doc.get(n).parent {
                            Some(p) => n = p,
                            None => return None,
                        }
                    }
                })
            })
        };
        let focus_changed = new_focused != self.focused_node;
        // Клик мимо scroll-контрола снимает pseudo-element focus (§3.3.2);
        // клик по самому контролу переустановит его в `click_activate`.
        self.clear_pseudo_focus();
        self.focused_node = new_focused;
        // CSS UI L4 §3.3: a pointer press resets keyboard modality only when
        // it lands on a click-focusable element — presses on non-focusable
        // content preserve it, so a script `focus()` right after still
        // matches `:focus-visible` (WPT `focus-visible-007`,
        // `focus-visible-script-focus-*`).
        if let Some(nid) = new_focused
            && self.layout_source.as_ref().is_some_and(|src| {
                let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
                focus_nav::click_focusable(&doc, nid)
            })
        {
            self.set_focus_modality(false);
        }
        // Trigger relayout if :focus state changed so :focus / :focus-within rules update.
        if focus_changed {
            // ADR-016 M2.2b-7: `focused_node` is set synchronously above, so
            // `:focus`/`:focus-within` re-evaluates on any later relayout. The
            // subsequent JS click dispatch reads the pre-`:focus` `hit_result`
            // (the geometry the user clicked on — correct), and any DOM mutation
            // from those handlers takes its own generation-guarded relayout, so
            // this pure restyle has no synchronous geometry read and goes off-thread.
            self.relayout_chrome();
            // Notify platform accessibility bridge so screen readers can track focus.
            self.platform_bridge.focused_node_changed(new_focused);
            // Keep JS _lumen_last_focused_nid in sync so showModal() can save/restore it.
            // ADR-016 M2.2c-2d (16): fire-and-forget void `notify_focus_changed` через
            // `route_task_js`. `focus_idx` (owned `Option<u32>`) вычисляется до
            // маршрутизации, замыкание `Send + 'static`. Под флагом
            // (`LUMEN_ENGINE_THREAD=1`) уходит off-UI-thread одним `task`; без флага
            // (по умолчанию) — синхронный вызов по UI-хэндлу, **байт-идентично**
            // прежнему `js.notify_focus_changed`.
            let focus_idx = new_focused.map(|n| n.index() as u32);
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |js| {
                js.notify_focus_changed(focus_idx);
            });
        }
        if frame_target.is_none() {
            self.try_open_autofill_menu(new_focused);
        }
        // BUG-480 срез 16: точка внутри содержимого фрейма адресует под-документ,
        // и на этом путь родителя кончается. Ранний возврат — не оптимизация:
        // событие внутри вложенного browsing context родительскому документу
        // ВООБЩЕ не принадлежит (DOM §2.9 строит путь в одном дереве), а до
        // среза родитель получал `click` на самом `<iframe>` — измерено пробой
        // `verify_frame_hit_test.py`. По той же причине пропускаются форма и
        // ссылка: единственный узел страницы под этой точкой — сам `<iframe>`.
        //
        // Фокус выше уже переведён на host-элемент: с точки зрения родителя
        // клик внутрь фрейма фокусирует именно контейнер.
        if let Some(target) = frame_target {
            if click_log::is_enabled() {
                let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                    node_id: *nid, tag, id_attr: id, class_attr: cls,
                });
                click_log::log_click(&click_log::ClickInfo {
                    win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                    hit: hit_ref,
                    outcome: click_log::ClickOutcome::IntoFrame {
                        frame: target.frame,
                        node: target.hit.as_ref().map(|h| h.node.index() as u32),
                        x: target.client.x,
                        y: target.client.y,
                    },
                });
            }
            if let Some(hit) = target.hit.as_ref() {
                // BUG-480 срез 22: помимо host-фокуса страницы (уже
                // переведён выше), typeable-поле ВНУТРИ фрейма запоминается
                // отдельно — `focused_node` не может его адресовать
                // (`NodeId` уникален только в своём документе, та же причина,
                // что у `hovered_frame`). Не typeable-узел → предыдущий
                // адресат клавиатуры фрейма забывается, как у страницы
                // (`focused_node` тоже переустанавливается на КАЖДЫЙ клик).
                //
                // Срез 23: сюда пишется ЛЮБОЙ узел под точкой, а не только
                // typeable-поле — `:focus` внутри фрейма обязан вести себя
                // как на странице, где `focused_node` тоже принимает любой
                // узел. Обе точки ввода текста перепроверяют typeable-ность
                // на месте использования, так что срез 22 от этого не страдает.
                self.focused_frame = Some((target.frame, hit.node));
                #[cfg(feature = "v8")]
                self.frame_mouse_event(
                    target.frame,
                    hit.node.index() as u32,
                    "click",
                    (target.client.x, target.client.y),
                    (0, 1),
                );
                // BUG-480 срез 16 доставлял только СОБЫТИЕ, а собственное
                // поведение элемента (флажок, `<summary>`, ползунок) для
                // ребёнка не исполнял никто. Порядок «сначала dispatch, потом
                // переключение» — тот же, что ниже у страницы: обработчик
                // обязан видеть состояние ДО активации.
                //
                // BUG-480 срез 19: ссылка разбирается ровно там же, где у
                // страницы, — после формы и только если форма клик не забрала
                // (её ветка `FormClickAction::Nothing`). Поиск `<a>` идёт от
                // `source_node`, а не от бокса: у страницы по той же причине —
                // клик попадает в текстовый узел внутри инлайн-элемента.
                if !self.frame_form_click(target.frame, hit.node, target.client) {
                    self.frame_link_click(target.frame, hit.source_node);
                }
            } else {
                // Точка во фрейме, но ни на один его бокс не попала (пустой
                // под-документ, зазор под содержимым) — адресата клавиатуры
                // нет, как у страницы при клике мимо любого узла.
                self.focused_frame = None;
            }
            return;
        }
        // Клик вне содержимого любого фрейма — прежний фокус фрейма, если
        // был, больше не адресат клавиатуры (страница ведёт себя так же:
        // `focused_node` выше переустановлен на КАЖДЫЙ клик).
        self.focused_frame = None;

        // Synthetic release pair for automation clicks: `pointerup` +
        // `mouseup` precede `click` (UI Events §5.2), the same triple the real
        // release path emits via `js_pointer_release` before `handle_click_at`.
        #[cfg(feature = "v8")]
        if press_events && frame_target.is_none()
            && let Some(nid) = press_nid
        {
            self.js_pointer_release(nid, x_css, y_css);
        }

        // Dispatch JS click event (bubbles from hit node to document).
        // Passes viewport coordinates and modifier key state so
        // handlers can read event.clientX/clientY/ctrlKey/etc.
        if let Some(result) = hit_result.as_ref() {
            let mod_flags: u8 = self.modifier_flags();
            // DOM LS: the target of a click on inline text is the text's parent
            // ELEMENT, not the block box owning the InlineRun — a <label> whose
            // text lives in the parent's inline run must still receive the
            // event (and trigger the forwarding below), like every other
            // inline element. Falls back to the hit node when the inline
            // source has no element ancestor.
            let target_node = match self.layout_source.as_ref() {
                Some(src) => {
                    let doc = src.document.lock().unwrap();
                    // Псевдо-бокс (`::scroll-button()`/`::scroll-marker`) не
                    // имеет DOM-узла: `event.target` — originating-элемент
                    // (`PseudoHit.origin`), путь события идёт от него.
                    let mut n = result.pseudo.map(|p| p.origin).unwrap_or(result.source_node);
                    while !matches!(doc.get(n).data, NodeData::Element { .. })
                        && let Some(p) = doc.get(n).parent
                    {
                        n = p;
                    }
                    n
                }
                None => result.node,
            };
            let script = format!(
                "_lumen_dispatch_mouse_event({}, 'click', {}, {}, 0, 1, {}, {})",
                target_node.index(),
                x_css as i32,
                y_css as i32,
                mod_flags,
                self.click_streak.count(),
            );
            // If the hit node is a <label> with a labeled control, also dispatch
            // a click event on the labeled control (HTML LS §4.10.4).
            if let Some(src) = self.layout_source.as_ref() {
                let doc = src.document.lock().unwrap();
                if doc.get(target_node).element_name().map(|q| q.local.as_str()) == Some("label")
                    && let Some(control) = forms::labeled_control(&doc, target_node)
                    && control != target_node
                {
                    drop(doc);
                    let script = format!(
                        "_lumen_dispatch_mouse_event({}, 'click', {}, {}, 0, 1, {}, {})",
                        control.index(),
                        x_css as i32,
                        y_css as i32,
                        mod_flags,
                        self.click_streak.count(),
                    );
                    // Use route_query_js to make the dispatch synchronous
                    // so WebDriver click action waits for it to complete.
                    let _ = route_query_js(
                        self.engine_thread.as_ref(),
                        self.js_ctx.as_ref(),
                        move |j| j.eval_js_value(&script),
                    );
                }
            }
            // ADR-016 M2.2c-2d (10): read-after-eval click dispatch — сам
            // `_lumen_dispatch_mouse_event('click', …)` уходит fire-and-forget через
            // `route_eval_js`, а последующий `take_navigate_request` (навигация, что
            // handler мог поставить) — через `route_query_js`. Под флагом
            // (`LUMEN_ENGINE_THREAD=1`) блокирующий `query` встаёт в очередь **после**
            // отправленного `task`, восстанавливая read-after-eval порядок; без флага
            // (по умолчанию) — прежние синхронные вызовы по UI-хэндлу, байт-идентично
            // (`js_ctx == None` → `None` → навигация не ставится, как прежняя
            // ветка `Some(ctx)` не сматчилась).
            // BUG-1224: результат диспетчеризации читается назад —
            // `_lumen_dispatch_rich` возвращает `!event.defaultPrevented`, JSON-ом
            // это `false` только при `preventDefault()`. Тогда нативная активация
            // (ссылка, submit, флажок, details) не выполняется: так SPA-роутер
            // берёт переход на себя. Запрос встаёт в очередь после диспетчеризации.
            let pending = PendingClick {
                x_css,
                y_css,
                page_x,
                page_y,
                scroll_y,
                hit_result: hit_result.clone(),
                click_log_hit: click_log_hit.clone(),
                display_url: self.current_display_url().to_owned(),
                queued_at: std::time::Instant::now(),
                mods: mod_flags,
            };
            if self.engine_thread.is_some() {
                // THREAD-9 срез 6: продолжение вместо блокирующего `query`.
                // Задача ставится после диспетчеризации (FIFO движка), ответ
                // приходит в `click_proceed_inbox`, нативную активацию
                // запускает `collect_click_proceed` из `about_to_wait`.
                let id = self.next_click_proceed_id;
                self.next_click_proceed_id += 1;
                let inbox = Arc::clone(&self.click_proceed_inbox);
                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                    let proceed = match j.eval_js_value(&script) {
                        Ok(json) => json.trim() != "false",
                        Err(_) => true,
                    };
                    if let Ok(mut q) = inbox.lock() {
                        q.push((id, proceed));
                    }
                });
                self.pending_clicks.push((id, pending));
                self.queue_js_navigate_read();
                self.request_redraw();
                return;
            }
            let proceed = match route_query_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                move |j| j.eval_js_value(&script),
            ) {
                Some(Ok(json)) => json.trim() != "false",
                Some(Err(_)) | None => true,
            };
            self.queue_js_navigate_read();
            if !proceed {
                return;
            }
            self.click_activate(pending);
        } else {
            self.click_activate(PendingClick {
                x_css,
                y_css,
                page_x,
                page_y,
                scroll_y,
                hit_result: None,
                click_log_hit,
                display_url: String::new(),
                queued_at: std::time::Instant::now(),
                mods: 0,
            });
        }
    }

    /// THREAD-9 срез 6: нативная активация клика (форма, ссылка, details…) после
    /// того, как обработчики страницы не отменили событие.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn click_activate(&mut self, pending: PendingClick) {
        let PendingClick { x_css, y_css, page_x, page_y, scroll_y, hit_result, click_log_hit, mods, .. } = pending;
        // CSS Overflow L5 §scroll-marker-activation: клик по `::scroll-marker`
        // скроллит его scroll container к target-элементу маркера (direction
        // position `start` — блочный старт). У псевдоэлемента нет DOM-узла,
        // поэтому активация идёт по `PseudoHit.origin`, а не по `node`;
        // остальные ветки (форма/ссылка/details) к маркеру неприменимы.
        if let Some(h) = hit_result.as_ref().and_then(|r| r.pseudo) {
            match h.kind {
                // CSS Overflow L5 §3.1.9: scroll markers scroll their target
                // into view; DOM-узла у псевдоэлемента нет — активация идёт
                // по `PseudoHit.origin` (target-элемент маркера).
                lumen_layout::PseudoKind::ScrollMarker => {
                    self.activate_scroll_marker(h.origin);
                    return;
                }
                // §3.2: `::scroll-button()` скроллит свой scroll container
                // (origin кнопки) на страницу в её направлении.
                lumen_layout::PseudoKind::ScrollButtonBlockStart
                | lumen_layout::PseudoKind::ScrollButtonInlineStart
                | lumen_layout::PseudoKind::ScrollButtonInlineEnd
                | lumen_layout::PseudoKind::ScrollButtonBlockEnd => {
                    self.activate_scroll_button(h.origin, h.kind);
                    return;
                }
                _ => {}
            }
        }
        let form_action: forms::FormClickAction =
            if let (Some(result), Some(src)) =
                (hit_result.as_ref(), self.layout_source.as_ref())
            {
                forms::classify_click(&src.document.lock().unwrap(), result.node)
            } else {
                forms::FormClickAction::Nothing
            };

        // Log form actions (non-link outcomes).
        if click_log::is_enabled() {
            let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                node_id: *nid, tag, id_attr: id, class_attr: cls,
            });
            match &form_action {
                forms::FormClickAction::Nothing => {} // logged in the Nothing branch below
                forms::FormClickAction::ToggleCheckbox(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("ToggleCheckbox"),
                    });
                }
                forms::FormClickAction::ToggleRadio { .. } => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("ToggleRadio"),
                    });
                }
                forms::FormClickAction::OpenColorPicker(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("OpenColorPicker"),
                    });
                }
                forms::FormClickAction::OpenDatePicker(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("OpenDatePicker"),
                    });
                }
                forms::FormClickAction::OpenSelectDropdown(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("OpenSelectDropdown"),
                    });
                }
                forms::FormClickAction::OpenDatalist(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("OpenDatalist"),
                    });
                }
                forms::FormClickAction::OpenFilePicker(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("OpenFilePicker"),
                    });
                }
                forms::FormClickAction::SubmitForm(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("SubmitForm"),
                    });
                }
                forms::FormClickAction::ToggleDetails(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("ToggleDetails"),
                    });
                }
                forms::FormClickAction::SlideRange(_) => {
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome: click_log::ClickOutcome::FormAction("SlideRange"),
                    });
                }
            }
        }

        match form_action {
            forms::FormClickAction::ToggleCheckbox(id) => {
                if let Some(src) = self.layout_source.as_mut() {
                    forms::toggle_checkbox(&mut src.document.lock().unwrap(), id);
                }
                self.note_shell_control_write(id);
                // ADR-016 M2.2c-3: the `checked` flip is already in the shared
                // document; no geometry is read after → route the reflow off-thread.
                self.relayout_form();
            }
            forms::FormClickAction::ToggleRadio {
                clicked,
                _group_name: _,
            } => {
                let mut changed = Vec::new();
                if let Some(src) = self.layout_source.as_mut() {
                    changed = forms::toggle_radio(&mut src.document.lock().unwrap(), clicked);
                }
                // The click's own `:active` root covers only `clicked`; the group
                // members it cleared reach the tracker through this note.
                for id in changed {
                    self.note_shell_control_write(id);
                }
                // ADR-016 M2.2c-3: async-safe form mutation — see ToggleCheckbox.
                self.relayout_form();
            }
            forms::FormClickAction::OpenColorPicker(id) => {
                self.set_input_picker_node(Some(id), None);
                self.request_redraw();
            }
            forms::FormClickAction::OpenDatePicker(id) => {
                let (y, m) = self.layout_source.as_ref()
                    .and_then(|src| {
                        let doc = src.document.lock().ok()?;
                        let val = doc.control_value(id).into_owned();
                        forms::parse_date_value(&val).map(|(y, m, _)| (y, m))
                    })
                    .unwrap_or_else(forms::today_year_month);
                self.set_input_picker_node(None, Some(id));
                self.date_picker_year = y;
                self.date_picker_month = m;
                self.request_redraw();
            }
            forms::FormClickAction::OpenSelectDropdown(id) => {
                self.set_select_dropdown_node(Some(id));
                if let Some(w) = self.window.as_ref() {
                    w.request_redraw();
                }
            }
            forms::FormClickAction::OpenDatalist(id) => {
                self.set_datalist_picker_node(Some(id));
            }
            forms::FormClickAction::OpenFilePicker(id) => {
                self.open_file_picker(id);
            }
            forms::FormClickAction::ToggleDetails(id) => {
                // BUG-851: the flip is the shell's alone. The JS click this
                // method already dispatched used to reach a `click` listener on
                // `document` that flipped `open` a second time, so a real mouse
                // click on a `<summary>` left `<details>` exactly as it found it
                // — and fired two `toggle` events about the change that did not
                // happen. That listener is gone; JS is only *told* what changed.
                let was_open = self.layout_source.as_ref().is_some_and(|src| {
                    src.document
                        .lock()
                        .is_ok_and(|doc| doc.get(id).get_attr("open").is_some())
                });
                if let Some(src) = self.layout_source.as_mut() {
                    forms::toggle_details_open(&mut src.document.lock().unwrap(), id);
                }
                // HTML LS §4.11.1 attribute change steps for `open` — the queued
                // `toggle` event and the exclusive-accordion pass. Routing them
                // through the shim instead of dispatching a bare `Event('toggle')`
                // here is what makes the native click and every scripted write to
                // `open` one mechanism.
                // ADR-016 M2.2c-2d: fire-and-forget через маршрутизатор — под
                // флагом off-UI-thread, без флага байт-идентично.
                #[cfg(feature = "v8")]
                route_eval_js(
                    self.engine_thread.as_ref(),
                    self.js_ctx.as_ref(),
                    format!(
                        "_lumen_details_native_toggled({}, {})",
                        id.index(),
                        was_open
                    ),
                );
                // ADR-016 M2.2c-3: <details> open flip already applied to the
                // document (the routed `toggle` event above only notifies JS); no
                // geometry is read after → route the reflow off-thread.
                self.relayout_form();
            }
            forms::FormClickAction::SlideRange(id) => {
                if let (Some(src), Some(lb)) =
                    (self.layout_source.as_mut(), self.layout_box.as_ref())
                    && let Some(rect) = forms::find_box_rect(lb, id)
                {
                    forms::apply_range_value(
                        &mut src.document.lock().unwrap(),
                        id,
                        rect,
                        page_x,
                    );
                }
                // ADR-016 M2.2c-3: range value applied to the document (the
                // pre-relayout `find_box_rect` read is against the old layout to map
                // the click x → value); no post-relayout read → off-thread.
                self.relayout_form();
            }
            forms::FormClickAction::SubmitForm(submit_node) => {
                // Phase 3: HTML5 form submission algorithm integration —
                // constraint validation, encoding and navigation all live in
                // `run_form_submission`, shared with script-initiated submits.
                let form_node = self.layout_source.as_ref().and_then(|src| {
                    let doc = src.document.lock().ok()?;
                    lumen_dom::find_ancestor_form(&doc, submit_node)
                });
                if let Some(form) = form_node {
                    self.run_form_submission(form, Some(submit_node), true);
                }
            }
            forms::FormClickAction::Nothing => {
                // ── Link click ───────────────────────────
                // No form control was activated — check if
                // the clicked node is inside an <a href>.
                // Use source_node (text node inside inline element) so find_link_href
                // can walk up and find the <a> parent: text → <a href="…"> → found.
                // Falls back to r.node for non-inline boxes.
                // The `target` attribute rides along with the href (BUG-480
                // slice 24): a page link can name an existing frame the same
                // way a frame link already does (frame_links.rs), and reading
                // it in this one lock keeps the two answers from a link that
                // mutates between two separate walks.
                //
                // GAP-CSPENF срез 33: the document's `navigate-to` policy is
                // read inside this SAME lock, for the same reason `target`/
                // `rel` are — the gate below must answer about the document
                // the click was hit-tested against, and a separate walk could
                // observe a document a script mutated in between.
                let link = hit_result.as_ref().and_then(|r| {
                    self.layout_source.as_ref().and_then(|src| {
                        let doc = src.document.lock().unwrap();
                        let root = doc.root();
                        links::find_link(&doc, r.source_node).map(|(anchor, href)| {
                            let target = doc.get(anchor).get_attr("target").unwrap_or_default().to_owned();
                            let rel = doc.get(anchor).get_attr("rel").unwrap_or_default().to_owned();
                            let csp_gate = crate::csp_enforce::document_csp_policy(&doc, root);
                            let rp = doc.get(anchor).get_attr("referrerpolicy").map(str::to_owned);
                            (href, target, rel, csp_gate, rp)
                        })
                    })
                });
                if let Some((href, target_attr, rel_attr, csp_gate, anchor_rp)) = link {
                    // GAP-NAVCTX срез 1 (BUG-884): `<a href="javascript:...">`
                    // runs the code in the clicking document, ignoring `target`
                    // — popup/named-frame targeting for a `javascript:` anchor
                    // is out of scope for this slice (matches the un-fixed
                    // `window.open` opener freeze, BUG-883: routing the result
                    // into another browsing context isn't load-bearing yet).
                    if let Some(code) = javascript_url_code(&href) {
                        self.queue_javascript_url(code);
                        return;
                    }
                    // GAP-CSPENF срез 33: `navigate-to` gates the destination
                    // ONCE, here, ahead of the whole `_blank`/named-frame/
                    // named-tab/same-document dispatch below — every one of
                    // those branches ends in a navigation to the very same
                    // resolved URL, so a per-branch check would be four copies
                    // of one answer. Placed after the `javascript:` early
                    // return above on purpose: a `javascript:` href evaluates
                    // in the clicking document and navigates nowhere, so there
                    // is no destination for this directive to compare against
                    // (script execution is `script-src`'s job, срез 1).
                    if self.navigate_to_link_blocked(csp_gate.as_ref(), &href) {
                        return;
                    }
                    // COMPAT-HANDOFF: a live 30-day rule for the target site sends
                    // the link to the other browser instead of any branch below.
                    if self.link_handed_off(&href) {
                        return;
                    }
                    // UX-LINK-CLICKS: Ctrl/Shift/Alt+click picks the destination
                    // itself (background/foreground tab, window, nothing) and
                    // overrides `target` — the same as in other browsers.
                    let how = super::link_open::LinkOpen::from_click(mods, false);
                    if how != super::link_open::LinkOpen::Here {
                        self.place_link(how, &href, csp_gate.as_ref());
                        return;
                    }
                    let t = target_attr.trim();
                    // GAP-NAVCTX срез 2 (BUG-883): `_blank` is reserved by the
                    // spec and never names a live frame (HTML LS §7.3.2) — check
                    // it before `find_frame_by_name`, same order `link_destination`
                    // already uses for frame-originated links. Opens a real new
                    // tab instead of silently replacing the calling document in
                    // place, which was strictly worse than the already-partially
                    // fixed `window.open()` path (no tab was created at all).
                    if t.eq_ignore_ascii_case("_blank") {
                        if links::is_navigable_href(&href) {
                            let resolved = self.resolve_and_upgrade_href(csp_gate.as_ref(), &href);
                            if click_log::is_enabled() {
                                let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                    node_id: *nid, tag, id_attr: id, class_attr: cls,
                                });
                                click_log::log_click(&click_log::ClickInfo {
                                    win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                    hit: hit_ref,
                                    outcome: click_log::ClickOutcome::LinkNavigate { href: &href, resolved: &resolved },
                                });
                            }
                            // GAP-NAVCTX срез 10 (BUG-797): a plain
                            // `<a target=_blank>` click used to leave the new
                            // tab's `window.opener` at the JS shim's `null`
                            // default — only `window.open()` (about_to_wait.rs)
                            // armed the pending-opener slot. Same mechanism,
                            // same ordering: read the opener's id BEFORE
                            // `open_new_tab()` moves `self.tab_strip.active`,
                            // arm it BEFORE `navigate_to` so the popup's own
                            // top-of-page script sees a live `opener`.
                            //
                            // `rel=noopener`/`rel=noreferrer` are excluded —
                            // HTML LS §7.3.2 requires them to force a new
                            // top-level traversable with no back-reference at
                            // all, not merely a same-tab-id-but-opener-absent
                            // popup. `win-anchor-target`'s probe page
                            // (`rel="noreferrer"`) exercises exactly this.
                            let has_noopener = rel_attr
                                .split_ascii_whitespace()
                                .any(|tok| tok.eq_ignore_ascii_case("noopener") || tok.eq_ignore_ascii_case("noreferrer"));
                            let opener_tab_id = self.tab_strip.tabs[self.tab_strip.active].id as u32;
                            self.open_new_tab();
                            let new_tab_id = self.tab_strip.tabs[self.tab_strip.active].id as u32;
                            if !has_noopener {
                                lumen_js::window_messaging::arm_pending_opener(new_tab_id, opener_tab_id);
                            }
                            let uir = crate::csp_enforce::navigation_wants_uir_header(csp_gate.as_ref());
                            self.navigate_to(PageSource::from_arg(Some(&resolved)).with_uir_header(uir).with_referrer(self.initiator_referrer(&resolved, anchor_rp.as_deref(), &rel_attr)));
                            // Fallback install for a popup document with no
                            // scripts at all (never reaches
                            // `run_scripts_with_dom`, so never consumes the
                            // armed pair above) — same fallback `window.open()`
                            // relies on.
                            if !has_noopener {
                                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                                    j.eval_js(&format!("_lumen_install_opener({new_tab_id}, {opener_tab_id});"));
                                    j.eval_js(&format!("_lumen_window_pump_messages({new_tab_id});"));
                                });
                            }
                        }
                        return;
                    }
                    let named_frame = (!t.is_empty() && !t.eq_ignore_ascii_case("_self"))
                        .then(|| self.find_frame_by_name(t))
                        .flatten();
                    if let Some(idx) = named_frame
                        && links::is_navigable_href(&href)
                    {
                        // The link lives in the PAGE, so its own base is the
                        // page's (`frame_env.page_base`), not the target
                        // frame's — same rule `_parent` already follows in
                        // `Lumen::link_destination`.
                        if click_log::is_enabled() {
                            let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                node_id: *nid, tag, id_attr: id, class_attr: cls,
                            });
                            click_log::log_click(&click_log::ClickInfo {
                                win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                hit: hit_ref,
                                outcome: click_log::ClickOutcome::LinkIntoNamedFrame { frame: idx, href: &href },
                            });
                        }
                        if let Some(nav_base) = self.frame_env.as_ref().map(|e| e.page_base.clone()) {
                            self.navigate_frame_to(idx, &href, &nav_base, None);
                        }
                    } else if !t.is_empty()
                        && !t.eq_ignore_ascii_case("_self")
                        && links::is_navigable_href(&href)
                    {
                        // GAP-NAVCTX срез 12 (BUG-883): `target` names neither
                        // `_blank` (handled above, early `return`) nor a live
                        // frame of this document (`named_frame` above is
                        // `None` here) — HTML LS §7.3.2 "the rules for
                        // choosing a navigable" next looks for an ALREADY
                        // OPEN top-level traversable (another tab) with that
                        // `window.name`, falling back to creating a new one
                        // exactly like `_blank` (same opener/`rel` rules)
                        // only if none matched. Before this slice a named
                        // target with no frame match fell all the way through
                        // to the plain `is_navigable_href` branch below and
                        // silently navigated the CURRENT document in place —
                        // the "уже существовавшее, более узкое ограничение"
                        // GAP-NAVCTX срез 2 (BUG-883) left untouched.
                        let resolved = self.resolve_and_upgrade_href(csp_gate.as_ref(), &href);
                        if click_log::is_enabled() {
                            let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                node_id: *nid, tag, id_attr: id, class_attr: cls,
                            });
                            click_log::log_click(&click_log::ClickInfo {
                                win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                hit: hit_ref,
                                outcome: click_log::ClickOutcome::LinkNavigate { href: &href, resolved: &resolved },
                            });
                        }
                        if let Some(tab_idx) = self.find_tab_by_window_name(t) {
                            // Navigating an EXISTING browsing context sets no
                            // `opener` — only *creating* one does. `window.name`
                            // itself still has to be re-armed: each navigation
                            // gets a brand-new JS runtime (no in-place global
                            // object to carry the old value on), so without
                            // this a SECOND reuse of the same target would
                            // find nothing (`find_tab_by_window_name` reads
                            // the live `window.name`, now reset to the shim's
                            // default by the navigation this branch is about
                            // to run).
                            lumen_js::window_messaging::arm_pending_window_name(t.to_owned());
                            self.switch_tab(tab_idx);
                            let uir = crate::csp_enforce::navigation_wants_uir_header(csp_gate.as_ref());
                            self.navigate_to(PageSource::from_arg(Some(&resolved)).with_uir_header(uir).with_referrer(self.initiator_referrer(&resolved, anchor_rp.as_deref(), &rel_attr)));
                        } else {
                            let has_noopener = rel_attr
                                .split_ascii_whitespace()
                                .any(|tok| tok.eq_ignore_ascii_case("noopener") || tok.eq_ignore_ascii_case("noreferrer"));
                            let opener_tab_id = self.tab_strip.tabs[self.tab_strip.active].id as u32;
                            self.open_new_tab();
                            let new_tab_id = self.tab_strip.tabs[self.tab_strip.active].id as u32;
                            if !has_noopener {
                                lumen_js::window_messaging::arm_pending_opener(new_tab_id, opener_tab_id);
                            }
                            // Carry the name forward (HTML LS §7.2.2 step 3)
                            // so a later link with the same `target` finds
                            // this tab via `find_tab_by_window_name` instead
                            // of piling up another new one. Armed BEFORE
                            // `navigate_to`, applied inside
                            // `run_scripts_with_dom` before the target
                            // document's own scripts run — a post-navigate
                            // follow-up `eval` (like the opener fallback
                            // below) would race that runtime's creation and
                            // lose, same reason opener installation moved
                            // off it in GAP-NAVCTX срез 5.
                            lumen_js::window_messaging::arm_pending_window_name(t.to_owned());
                            let uir = crate::csp_enforce::navigation_wants_uir_header(csp_gate.as_ref());
                            self.navigate_to(PageSource::from_arg(Some(&resolved)).with_uir_header(uir).with_referrer(self.initiator_referrer(&resolved, anchor_rp.as_deref(), &rel_attr)));
                            if !has_noopener {
                                route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                                    j.eval_js(&format!("_lumen_install_opener({new_tab_id}, {opener_tab_id});"));
                                    j.eval_js(&format!("_lumen_window_pump_messages({new_tab_id});"));
                                });
                            }
                            // Fallback for a target document with no scripts
                            // at all (never reaches `run_scripts_with_dom`'s
                            // runtime creation, so never consumes the armed
                            // name above) — same fallback shape as the
                            // opener install just above.
                            let name_js = serde_json::to_string(t).unwrap_or_default();
                            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |j| {
                                j.eval_js(&format!("window.name = {name_js};"));
                            });
                        }
                    } else if let Some(frag) = links::fragment_only(&href) {
                        if click_log::is_enabled() {
                            let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                node_id: *nid, tag, id_attr: id, class_attr: cls,
                            });
                            click_log::log_click(&click_log::ClickInfo {
                                win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                hit: hit_ref,
                                outcome: click_log::ClickOutcome::LinkFragment(frag),
                            });
                        }
                        // Same-page fragment navigation.
                        self.navigate_fragment(frag.to_owned());
                    } else if links::is_navigable_href(&href) {
                        let resolved = self.resolve_and_upgrade_href(csp_gate.as_ref(), &href);
                        // `about:newtab?...` special links (pin/unpin, "+",
                        // restore-closed, DS-11) are handled in-place, never
                        // as a real navigation.
                        if let Some(action) = newtab::parse_action(&resolved) {
                            self.apply_newtab_action(action);
                        } else if self.apply_net_error_link(&resolved) {
                            // `about:handoff?open=...` on the network error page.
                        } else if self.apply_handoff_link(&resolved) {
                            // `about:handoff?...` on the handoff page itself.
                        } else if self.apply_compat_link(&resolved) {
                            // `about:compat?...` on the compat-pack page itself.
                        } else if self.apply_report_link(&resolved) {
                            // `about:report-preview?do=...` on the report preview page.
                        } else if let Some(frag) =
                            links::same_document_fragment(self.current_display_url(), &resolved)
                        {
                            if click_log::is_enabled() {
                                let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                    node_id: *nid, tag, id_attr: id, class_attr: cls,
                                });
                                click_log::log_click(&click_log::ClickInfo {
                                    win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                    hit: hit_ref,
                                    outcome: click_log::ClickOutcome::LinkFragment(&frag),
                                });
                            }
                            self.navigate_fragment(frag);
                        } else {
                            if click_log::is_enabled() {
                                let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                    node_id: *nid, tag, id_attr: id, class_attr: cls,
                                });
                                click_log::log_click(&click_log::ClickInfo {
                                    win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                    hit: hit_ref,
                                    outcome: click_log::ClickOutcome::LinkNavigate {
                                        href: &href,
                                        resolved: &resolved,
                                    },
                                });
                            }
                            let uir = crate::csp_enforce::navigation_wants_uir_header(csp_gate.as_ref());
                            let target = PageSource::from_arg(Some(&resolved)).with_uir_header(uir).with_referrer(self.initiator_referrer(&resolved, anchor_rp.as_deref(), &rel_attr));
                            self.navigate_to(target);
                        }
                    } else {
                        if click_log::is_enabled() {
                            let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                                node_id: *nid, tag, id_attr: id, class_attr: cls,
                            });
                            click_log::log_click(&click_log::ClickInfo {
                                win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                                hit: hit_ref,
                                outcome: click_log::ClickOutcome::LinkBlocked(&href),
                            });
                        }
                    }
                } else if click_log::is_enabled() {
                    let hit_ref = click_log_hit.as_ref().map(|(nid, tag, id, cls)| click_log::HitInfo {
                        node_id: *nid, tag, id_attr: id, class_attr: cls,
                    });
                    let outcome = if hit_result.is_none() {
                        click_log::ClickOutcome::NoHit
                    } else {
                        click_log::ClickOutcome::NoLink
                    };
                    click_log::log_click(&click_log::ClickInfo {
                        win_x: x_css, win_y: y_css, page_x, page_y, scroll_y,
                        hit: hit_ref,
                        outcome,
                    });
                }
            }
        }
    }

    /// THREAD-9 срез 6: забирает ответы движка «не отменён ли click» и
    /// запускает отложенную нативную активацию. Клики, застрявшие дольше
    /// 6 с (движок не ответил) или оказавшиеся на другой странице, снимаются.
    pub(crate) fn collect_click_proceed(&mut self) {
        let replies: Vec<(u64, bool)> = self
            .click_proceed_inbox
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for (id, proceed) in replies {
            if let Some(pos) = self.pending_clicks.iter().position(|(i, _)| *i == id) {
                let (_, pending) = self.pending_clicks.remove(pos);
                if proceed && pending.display_url == self.current_display_url() {
                    self.click_activate(pending);
                }
            } else if let Some(pos) = self.pending_submits.iter().position(|s| s.0 == id) {
                let (_, form, sub, url, _) = self.pending_submits.remove(pos);
                if proceed && url == self.current_display_url() {
                    self.run_form_submission(form, sub, false);
                }
            }
        }
        const STALE: std::time::Duration = std::time::Duration::from_secs(6);
        let now = std::time::Instant::now();
        let mut stale = Vec::new();
        self.pending_clicks.retain(|(_, p)| {
            if now.duration_since(p.queued_at) > STALE {
                stale.push(p.clone());
                false
            } else {
                true
            }
        });
        for pending in stale {
            if pending.display_url == self.current_display_url() {
                self.click_activate(pending);
            }
        }
        let mut stale_submits = Vec::new();
        self.pending_submits.retain(|s| {
            if now.duration_since(s.4) > STALE {
                stale_submits.push((s.1, s.2, s.3.clone()));
                false
            } else {
                true
            }
        });
        for (form, sub, url) in stale_submits {
            if url == self.current_display_url() {
                self.run_form_submission(form, sub, false);
            }
        }
    }
}
