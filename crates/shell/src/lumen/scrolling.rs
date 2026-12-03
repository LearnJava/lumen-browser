//! Moving the page: scroll bounds, the overflow containers a wheel notch may
//! be aimed at, CSS scroll snapping, the smooth-scroll animation and touchpad
//! momentum.
//!
//! The maths of an individual animation lives in `crate::scroll_anim` and
//! `crate::momentum_anim`, the per-notch step sizes in `crate::scroll::metrics`;
//! what is here is the part that needs the live page - which container is under
//! the cursor, how far the display list says the document reaches, and which of
//! the two panes of a split view the delta belongs to.

use crate::*;

impl Lumen {
    /// Максимальный валидный scroll_y: ничего не скроллим, если контент
    /// помещается в viewport. Иначе — `content_height − viewport_height`.
    pub(crate) fn max_scroll(&self) -> f32 {
        (self.content_height - self.viewport_height_css()).max(0.0)
    }

    /// Максимальный валидный scroll_x: 0 если контент помещается по ширине.
    ///
    /// Использует `page_content_width_css()` — полная ширина минус панель вкладок.
    pub(crate) fn max_scroll_x(&self) -> f32 {
        (self.content_width - self.page_content_width_css()).max(0.0)
    }

    /// Rebuild `snap_containers` from the current `layout_box`.
    ///
    /// Called whenever `layout_box` changes (relayout, page load, tab switch).
    /// Cheap when the page has no `scroll-snap-type` declarations (returns empty).
    pub(crate) fn update_snap_containers(&mut self) {
        match &self.layout_box {
            Some(lb) => self.snap_containers = collect_snap_containers(lb),
            None => self.snap_containers.clear(),
        }
    }

    /// Rebuild `scroll_containers` from the current `layout_box`.
    ///
    /// Called whenever `layout_box` changes (relayout, page load, tab switch).
    /// Used by the wheel handler to route scroll events to overflow containers.
    pub(crate) fn update_scroll_containers(&mut self) {
        match &self.layout_box {
            Some(lb) => self.scroll_containers = lumen_layout::collect_page_scroll_containers(lb),
            None => self.scroll_containers.clear(),
        }
    }

    /// Try to scroll an overflow container under the cursor by `(dx, dy)` CSS px.
    ///
    /// Returns `true` if a container was found and scrolled, `false` if no
    /// overflow container is under the cursor (caller should scroll the page).
    ///
    /// The cursor position is converted from physical pixels to document-space
    /// CSS px (adds page scroll offsets so hit-testing works on scrolled pages).
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn try_scroll_overflow_container(&mut self, dx: f32, dy: f32) -> bool {
        let Some(cursor) = self.cursor_position else { return false };
        if self.layout_box.is_none() { return false; }

        let dpr = self.renderer.as_ref().map_or(1.0_f32, |r| r.scale_factor() as f32);
        let x_css = (cursor.x as f32) / dpr + self.scroll_x;
        let y_css = (cursor.y as f32) / dpr + self.scroll_y;

        // CSS Overscroll Behavior L1 §3 — ход по цепочке скролла от самого
        // глубокого контейнера наружу: на границе с `auto` дельта уходит к
        // охватывающему контейнеру, `contain`/`none` глушат жест на месте,
        // а если цепочка исчерпана — вызывающий крутит фрейм/страницу.
        let Some(chain) = lumen_layout::resolve_scroll_chain_target(
            &self.scroll_containers, x_css, y_css, dx, dy,
        ) else {
            return false;
        };
        if !chain.moved {
            // Граница достигнута, но распространение запрещено (contain/none) —
            // гасим жест без relayout/redraw.
            return true;
        }
        self.apply_container_scroll(chain.node, chain.new_x, chain.new_y)
    }

    /// MCP-TOTAL-S1e (хвост BUG-338): automation-скролл с target — дельта
    /// уходит контейнеру цели, а не странице. Узловая цель (селектор/node_id)
    /// — ближайший скролл-контейнер цели (`find_scroll_container_for_node`,
    /// как в headless); `{point}` — тот же проход по цепочке, что у
    /// настоящего колеса (`resolve_scroll_chain_target`). Обе ветки пишут
    /// смещение общим хвостом колеса — `apply_container_scroll`. `false` —
    /// цели нет, она вне раскладки или у неё нет контейнера (в т.ч. `body`) —
    /// вызывающий крутит страницу (`scroll_by_delta`).
    pub(crate) fn scroll_target_by_delta(
        &mut self,
        target: &lumen_driver::Target,
        dx: f32,
        dy: f32,
    ) -> bool {
        use lumen_driver::Target;
        let routed = match target {
            // `Target::Point` — контент-вьюпортные CSS px (тот же смысл, что
            // у клика): для hit-теста цепочки переводим в документные, как
            // колесо переводит курсор (+ смещение страницы).
            Target::Point { x, y } => lumen_layout::resolve_scroll_chain_target(
                &self.scroll_containers,
                x + self.scroll_x,
                y + self.scroll_y,
                dx,
                dy,
            ),
            Target::Selector(_) | Target::NodeId(_) => {
                let Some(rt) = self.resolve_automation_target(target) else {
                    return false;
                };
                let Some(node) = rt.node else { return false };
                let Some(doc) =
                    self.layout_source.as_ref().and_then(|s| s.document.lock().ok())
                else {
                    return false;
                };
                let Some(scroll_node) =
                    lumen_layout::find_scroll_container_for_node(&self.scroll_containers, &doc, node)
                else {
                    return false;
                };
                let Some(c) = self.scroll_containers.iter().find(|c| c.node == scroll_node)
                else {
                    return false;
                };
                let new_x = (c.scroll_x + dx).clamp(0.0, (c.scroll_width - c.clip_rect.width).max(0.0));
                let new_y = (c.scroll_y + dy).clamp(0.0, (c.scroll_height - c.clip_rect.height).max(0.0));
                Some(lumen_layout::ScrollChainTarget {
                    node: scroll_node,
                    new_x,
                    new_y,
                    moved: true,
                })
            }
        };
        match routed {
            Some(t) if t.moved => self.apply_container_scroll(t.node, t.new_x, t.new_y),
            // Контейнер на границе с contain/none глушит жест без
            // распространения на страницу — как у колеса.
            Some(_) => true,
            None => false,
        }
    }

    /// CQ-SCROLL-STATE-2: после движения контейнера запросы `@container scroll-state(…)`
    /// отвечают заново — стили потомков строятся один раз за проход раскладки, поэтому
    /// таблица с такими запросами проходит раскладку целиком (с текущими смещениями).
    /// CSS Overflow L5 §3.2: `::scroll-button():enabled`/`:disabled` отвечает на те
    /// же края прокрутки — таблица с таким селектором тоже проходит раскладку.
    pub(crate) fn restyle_scroll_state_queries(&mut self) {
        let asked = self.layout_source.as_ref().is_some_and(|src| {
            lumen_layout::sheet_has_scroll_state_queries(&src.stylesheet)
                || lumen_layout::sheet_has_scroll_button_state(&src.stylesheet)
                || lumen_layout::sheet_has_scroll_marker_target_state(&src.stylesheet)
        });
        if asked {
            self.relayout();
        }
    }

    /// Страница прокручена с прошлого кадра — запросы `scroll-state(…)` корневого элемента
    /// отвечают по новому смещению.
    pub(crate) fn restyle_scroll_state_on_page_scroll(&mut self) {
        let now = (self.scroll_x, self.scroll_y);
        if now != self.scroll_state_page_seen {
            self.scroll_state_page_seen = now;
            // Корневые `::scroll-button():enabled`/`:disabled` и группы
            // `scroll-target-group`/`::scroll-marker` на viewport-скроллере
            // зависят от прокрутки страницы так же, как `scroll-state()` корня.
            let root_scroll_sensitive = self.layout_box.as_ref().is_some_and(|lb| {
                lumen_layout::root_is_scroll_state_container(lb)
                    || self.layout_source.as_ref().is_some_and(|src| {
                        lumen_layout::sheet_has_scroll_button_state(&src.stylesheet)
                            || lumen_layout::sheet_has_scroll_marker_target_state(&src.stylesheet)
                    })
            });
            if root_scroll_sensitive {
                self.restyle_scroll_state_queries();
            }
        }
    }

    /// Ставит контейнеру `target` смещение `(new_x, new_y)`: правит раскладку и
    /// готовый display list на месте и сообщает странице (`scroll`/`scrollend`).
    /// Общий хвост колеса потока браузера и усыновления смещения, которое вело
    /// колесо на рендер-потоке (ADR-032, срез 4). `false` — смещение не
    /// изменилось или контейнера в раскладке нет.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn apply_container_scroll(
        &mut self,
        target: lumen_dom::NodeId,
        new_x: f32,
        new_y: f32,
    ) -> bool {
        let target_nid = target.index() as u32;
        // CSS Overflow L5 §2.1: прокрутка без цели сбрасывает current scroll
        // target контейнера — активный маркер дальше выбирается по позиции.
        // Активация маркера сама проходит через этот хвост, но ставит цель
        // ПОСЛЕ него (`activate_scroll_marker`), так что порядок сохраняется.
        self.scroll_marker_targets.remove(&target.raw());
        self.push_scroll_marker_targets();
        // Borrow layout_box mutably after releasing the immutable scroll_containers borrow.
        let scrolled = if let Some(lb) = self.layout_box.as_mut() {
            set_scroll_position(lb, target, new_x, new_y)
        } else {
            false
        };
        if scrolled {
            self.scroll_marker_focus_follow(target);
            self.restyle_scroll_state_queries();
            // Быстрый путь: точечный патч скролл-слоя в готовом display list —
            // layout детей при скролле не меняется, поэтому полная пересборка
            // paint_ordered на каждый тик колеса не нужна (см.
            // lumen_paint::patch_scroll_layer; эквивалентность пересборке
            // закреплена тестами patch_scroll_layer_* в display_list.rs).
            // Список правится НА МЕСТЕ — версию бампаем заранее: замыкание ниже
            // захватывает только поле `display_list` (`layout_box` занят
            // соседним заимствованием), поэтому `&mut self` внутри него нет.
            self.bump_display_list_epoch();
            let patched = lumen_layout::find_box_by_node(
                self.layout_box.as_ref().unwrap(),
                target,
            )
            .is_some_and(|cb| lumen_paint::patch_scroll_layer(&mut self.display_list, cb));
            if patched {
                // Точечная правка: грязные только тайлы под контейнером.
                if let Some(c) = self.scroll_containers.iter().find(|c| c.node == target) {
                    self.tile_grid.mark_rect_dirty(c.clip_rect);
                }
            } else {
                // Fallback: полная пересборка при любой нестандартной структуре DL.
                let new_dl = match self.relayout_viewport() {
                    Some(vp) => crate::display_list_metrics::paint_ordered_in(self.layout_box.as_ref().unwrap(), vp),
                    None => paint_ordered(self.layout_box.as_ref().unwrap()),
                };
                self.tile_grid.update_from_diff(&self.display_list, &new_dl);
                self.set_display_list(new_dl);
            }
            self.update_scroll_containers();
            // `update_scroll_states` fully REPLACES the JS-visible cache (not a
            // merge) — feeding it `self.scroll_containers` (wheel-routable
            // Scroll|Auto only) would silently drop any hidden/clip container's
            // state a prior relayout had pushed via
            // `collect_scroll_containers_for_js_state`. Rebuild the JS-visible
            // superset here too (BUG-504 part 8).
            let states: std::collections::HashMap<_, _> = self.layout_box.as_ref()
                .map(lumen_layout::collect_scroll_containers_for_js_state)
                .unwrap_or_default()
                .iter()
                .map(|c| (c.node.index() as u32, [c.scroll_x, c.scroll_y, c.scroll_width, c.scroll_height]))
                .collect();
            // ADR-016 M2.2c-2d (16): overflow-container scroll fire-and-forget void
            // (`update_scroll_states` push → `fire_element_scroll`) через `route_task_js`.
            // `states` (owned `HashMap`) и `target_nid` (`u32`, Copy) переезжают в
            // `move`-замыкание `Send + 'static`; порядок push→dispatch сохранён внутри
            // одного `task`. Под флагом (`LUMEN_ENGINE_THREAD=1`) уходит off-UI-thread;
            // без флага (по умолчанию) — синхронные вызовы, **байт-идентично**.
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), move |js| {
                js.update_scroll_states(states);
                js.fire_element_scroll(target_nid);
                // BUG-822: one wheel notch over a container is applied
                // instantly, so it is a complete scroll sequence of its own —
                // unlike the page, which routes the wheel through
                // `scroll_by_smooth` and therefore ends once per animation.
                js.fire_element_scrollend(target_nid);
            });
            self.request_redraw();
            true
        } else {
            false
        }
    }

    /// Прокрутить overflow-контейнер (`overflow: scroll|auto`) ВНУТРИ
    /// под-документа фрейма под курсором на `(dx, dy)` CSS px (FRAME-3 срез 3,
    /// остаток дорожки — зеркало [`Self::try_scroll_overflow_container`] на
    /// уровне под-документа, тем же движком `lumen_layout`).
    ///
    /// Цель ищется через [`frames::pointer_target`], не через собственный
    /// hit-тест: точка внутри фрейма приходит уже в системе координат
    /// ВЬЮПОРТА ребёнка (`FramePointerHit::client`), а `ScrollContainer::clip_rect`
    /// — в document-space РЕБЁНКА, поэтому к `client` нужно прибавить его же
    /// `scroll_x`/`scroll_y` — тот же перевод, что `pointer_target` сам делает
    /// при спуске во ВЛОЖЕННЫЙ фрейм (`frames.rs`, комментарий среза 17).
    ///
    /// Вызывается ДО [`Self::try_scroll_frame`]: overflow-контейнер внутри
    /// под-документа — самый глубокий скроллер под курсором и должен победить
    /// прокрутку фрейма целиком, точно так же, как контейнеры страницы
    /// побеждают прокрутку самой страницы.
    #[allow(clippy::unwrap_used)]  // тот же приём, что try_scroll_overflow_container
    pub(crate) fn try_scroll_frame_overflow_container(&mut self, dx: f32, dy: f32) -> bool {
        if self.frames.is_empty() {
            return false;
        }
        let Some(cursor) = self.cursor_position else { return false };
        let dpr = self.renderer.as_ref().map_or(1.0_f32, |r| r.scale_factor() as f32);
        let target = self.pointer_target((cursor.x as f32) / dpr, (cursor.y as f32) / dpr);
        let Some(hit) = target.frame else { return false };
        let idx = hit.frame;
        let x_css = hit.client.x + self.frames[idx].scroll_x;
        let y_css = hit.client.y + self.frames[idx].scroll_y;

        // CSS Overscroll Behavior L1 §3 — та же chain-семантика, что у
        // страничных контейнеров (`resolve_scroll_chain_target`): на границе с
        // `auto` жест уходит к внешнему контейнеру фрейма, а когда цепочка
        // исчерпана — к прокрутке всего фрейма; `contain`/`none` глушат его.
        let Some(chain) = lumen_layout::resolve_scroll_chain_target(
            &self.frames[idx].scroll_containers, x_css, y_css, dx, dy,
        ) else {
            return false;
        };
        let (target_node, new_x, new_y) = (chain.node, chain.new_x, chain.new_y);
        if !chain.moved {
            return true;
        }

        let scrolled = if let Some(lb) = self.frames[idx].layout.as_mut() {
            set_scroll_position(lb, target_node, new_x, new_y)
        } else {
            false
        };
        if !scrolled {
            return false;
        }

        self.frames[idx].scroll_containers =
            lumen_layout::collect_page_scroll_containers(self.frames[idx].layout.as_ref().unwrap());
        // Точечного патча (как `patch_scroll_layer` у страницы) для фрейма
        // нет — тот же грубый грануляр, что уже принят у [`Self::apply_frame_scroll`]:
        // пересобрать content_dl фрейма (и его предков — функция сама
        // пропагирует «потомок перерисовался» по цепочке хостов) и список
        // страницы целиком.
        let mut relaid = vec![false; self.frames.len()];
        relaid[idx] = true;
        frames::rebuild_frame_display_lists(&mut self.frames, &relaid);
        let rebuilt = self.layout_box.as_ref().map(paint_ordered);
        if let Some(new_dl) = rebuilt {
            self.tile_grid.update_from_diff(&self.display_list, &new_dl);
            self.set_display_list(new_dl);
        }

        // CSSOM-View §14 для элемента ВНУТРИ ребёнка: `frames[idx].js` — его
        // собственный рантайм (как уже зовёт его напрямую, без роутинга на
        // engine-поток, `apply_frame_scroll` — фреймы не engine-threaded,
        // FRAME-1), а не `route_task_js`, который адресует ТОЛЬКО контекст
        // страницы.
        if let Some(js) = self.frames[idx].js.clone() {
            // Same full-replace hazard as `try_scroll_overflow_container`
            // (BUG-504 part 8): rebuild the JS-visible superset instead of
            // reusing the wheel-routable `scroll_containers` list.
            let states: std::collections::HashMap<_, _> = self.frames[idx].layout.as_ref()
                .map(lumen_layout::collect_scroll_containers_for_js_state)
                .unwrap_or_default()
                .iter()
                .map(|c| (c.node.index() as u32, [c.scroll_x, c.scroll_y, c.scroll_width, c.scroll_height]))
                .collect();
            let target_nid = target_node.index() as u32;
            js.update_scroll_states(states);
            js.fire_element_scroll(target_nid);
            // BUG-822: один notch колеса над контейнером — законченная
            // последовательность прокрутки сама по себе, симметрично тому, что
            // страничный `try_scroll_overflow_container` уже делает.
            js.fire_element_scrollend(target_nid);
        }

        self.request_redraw();
        true
    }

    /// Прокрутить под-документ фрейма под курсором на `(dx, dy)` CSS px
    /// (BUG-480 срез 17; горизонталь — FRAME-3 срез 1).
    ///
    /// `true` — колесо ПОГЛОЩЕНО фреймом хотя бы по одной оси; страница тогда
    /// не двигается вовсе, как и при попадании в overflow-контейнер (та же
    /// грубая гранулярность: остаток по оси, упёршейся в край, для этого
    /// notch-а просто теряется, а не докатывается странице — см.
    /// `try_scroll_overflow_container`). `false` — точка не во фрейме ЛИБО
    /// фрейм уже на своём краю по обеим осям: тогда весь жест уходит дальше
    /// по цепочке (CSS Overscroll Behavior L1 §3, значение по умолчанию
    /// `auto`), то есть достигнув края под-документа колесо продолжает
    /// крутить страницу — ровно то, чего ждёт человек.
    pub(crate) fn try_scroll_frame(&mut self, dx: f32, dy: f32) -> bool {
        if (dx == 0.0 && dy == 0.0) || self.frames.is_empty() {
            return false;
        }
        let Some(cursor) = self.cursor_position else { return false };
        let dpr = self.renderer.as_ref().map_or(1.0_f32, |r| r.scale_factor() as f32);
        let target = self.pointer_target((cursor.x as f32) / dpr, (cursor.y as f32) / dpr);
        // Спуск идёт до САМОГО ГЛУБОКОГО фрейма под точкой: колесо адресует
        // ближайший к курсору скроллер, как и у вложенных overflow-контейнеров.
        let Some(hit) = target.frame else { return false };
        let want_y = self.frames[hit.frame].scroll_y + dy;
        let want_x = self.frames[hit.frame].scroll_x + dx;
        // Обе оси независимы: `apply_frame_scroll{,_x}` — no-op (`false`) без
        // редро/ребилда, если ось уже на пределе, так что порядок вызовов не
        // маскирует движение другой оси.
        let moved_y = self.apply_frame_scroll(hit.frame, want_y);
        let moved_x = self.apply_frame_scroll_x(hit.frame, want_x);
        moved_y || moved_x
    }

    /// Поставить под-документ фрейма `idx` в абсолютную позицию `y`
    /// (BUG-480 срез 17) — общее тело колеса и программного
    /// `window.scrollTo`/`scrollBy` из скрипта самого ребёнка.
    ///
    /// `false` — позиция не изменилась (зажата пределом): ни перерисовки, ни
    /// событий, ни поглощения жеста.
    pub(crate) fn apply_frame_scroll(&mut self, idx: usize, y: f32) -> bool {
        let Some(new_y) = frames::scroll_frame_to(&mut self.frames, idx, y) else {
            return false;
        };
        // Список страницы пересобирается целиком: вклейка содержимого фрейма
        // живёт в `set_display_list`, а её смещение только что изменилось.
        // Точечного патча (как `patch_scroll_layer` у overflow-контейнеров)
        // для фрейма нет — его содержимое приезжает отдельным списком.
        let rebuilt = self
            .layout_box
            .as_ref()
            .map(paint_ordered);
        if let Some(new_dl) = rebuilt {
            self.tile_grid.update_from_diff(&self.display_list, &new_dl);
            self.set_display_list(new_dl);
        }
        // CSSOM-View §14 «run the scroll steps» для ВЬЮПОРТА ребёнка: у него
        // свой документ и свой `window`, поэтому события шлём в его рантайм
        // напрямую (хэндлы фреймов живут только на UI-стороне, ADR-014).
        // Прокрутка фрейма мгновенна на обоих путях — своей анимации у неё
        // нет, — поэтому последовательность закончилась в том же кадре и
        // `scrollend` идёт следом за `scroll` (BUG-822, как у контейнеров).
        #[cfg(feature = "v8")]
        if let Some(js) = self.frames[idx].js.clone() {
            if js.set_page_scroll_y(new_y) {
                js.fire_window_scroll();
            }
            if js.page_scrollend_due(true, true) {
                js.fire_window_scrollend();
            }
        }
        // FRAME-5 срез 2: a scrolled-into-view lazy `<img>` is the main
        // real-world case loading="lazy" exists for — geometry is unchanged
        // (that is what makes this scroll, not a relayout), only scroll
        // position moved, which `set_page_scroll_y` above already pushed.
        let pending =
            frames::harvest_frame_lazy_requests(self.frames[idx].js.as_ref(), &self.frames[idx].lazy_requests);
        self.frames[idx].pending_lazy.extend(pending);
        self.register_frame_lazy_images();
        self.request_redraw();
        true
    }

    /// Поставить под-документ фрейма `idx` в абсолютную ГОРИЗОНТАЛЬНУЮ
    /// позицию `x` (FRAME-3 срез 1) — колёсный аналог [`Self::apply_frame_scroll`]
    /// и (SMOOTH-SCROLL-2) применитель `window.scrollTo`/`scrollBy` самого
    /// ребёнка. Событий не шлёт — симметрично тому, что `scroll_x_by`
    /// странице их тоже не шлёт, — но применённую позицию пушит в рантайм
    /// ребёнка: `window.scrollX` дочернего окна теперь настоящий, и без пуша
    /// шим читал бы ноль после каждого шага своей анимации.
    pub(crate) fn apply_frame_scroll_x(&mut self, idx: usize, x: f32) -> bool {
        let Some(new_x) = frames::scroll_frame_to_x(&mut self.frames, idx, x) else {
            return false;
        };
        #[cfg(feature = "v8")]
        if let Some(js) = self.frames[idx].js.clone() {
            js.set_page_scroll_x(new_x);
        }
        let rebuilt = self
            .layout_box
            .as_ref()
            .map(paint_ordered);
        if let Some(new_dl) = rebuilt {
            self.tile_grid.update_from_diff(&self.display_list, &new_dl);
            self.set_display_list(new_dl);
        }
        self.request_redraw();
        true
    }

    /// Перевести (x_css, y_css) — оконные CSS px курсора — в
    /// СОБСТВЕННЫЕ viewport-локальные координаты фрейма `idx` (FRAME-3
    /// remainder: собственный scrollbar фрейма). Та же "raw overlay"
    /// конвенция, что уже использует page-level scrollbar-хиттест
    /// (`scrollbar::classify_track_click` в `mouse_input.rs`) и
    /// [`frames::frame_scrollbar_overlay`] для рисования — курсор минус
    /// сдвиг страницы под тулбаром (`page_offset`, BUG-1683) минус page-scroll
    /// минус origin бокса фрейма на странице.
    ///
    /// `None` — фрейм не виден (нет `host_rect`/`content_dl`, вырожденный
    /// бокс) либо геометрия какого-то предка ещё не посчитана.
    fn frame_local_point(&self, idx: usize, x_css: f32, y_css: f32) -> Option<(f32, f32)> {
        let h = self.frames.get(idx)?;
        let rect = h.host_rect?;
        if h.content_dl.is_empty() || rect.width <= 0.0 || rect.height <= 0.0 {
            return None;
        }
        let (ox, oy) = frames::frame_window_origin(
            &self.frames,
            idx,
            self.scroll_x,
            self.scroll_y,
            self.page_offset(),
        )?;
        Some((x_css - ox, y_css - oy))
    }

    /// Классифицировать клик по СОБСТВЕННОМУ scrollbar-у фрейма (FRAME-3
    /// remainder) — зеркало page-level `scrollbar::classify_track_click` в
    /// `mouse_input.rs`, но перебирает все видимые фреймы и берёт САМЫЙ
    /// ГЛУБОКИЙ (topmost) совпавший, тем же принципом, что и курсор-хиттест
    /// [`Self::pointer_target`] спускается до самого вложенного фрейма под
    /// точкой.
    ///
    /// Возвращает индекс фрейма, исход классификации и Y курсора в
    /// viewport-локальных CSS px ЭТОГО фрейма (нужен `ScrollDrag::new`).
    pub(crate) fn classify_frame_scrollbar_click(
        &self,
        x_css: f32,
        y_css: f32,
    ) -> Option<(usize, scrollbar::TrackClick, f32)> {
        let mut best: Option<(usize, scrollbar::TrackClick, f32, usize)> = None;
        for (idx, h) in self.frames.iter().enumerate() {
            let Some((local_x, local_y)) = self.frame_local_point(idx, x_css, y_css) else {
                continue;
            };
            let click = scrollbar::classify_track_click(
                local_x,
                local_y,
                h.scroll_y,
                frames::frame_content_height(h),
                h.viewport.width,
                h.viewport.height,
            );
            if click == scrollbar::TrackClick::None {
                continue;
            }
            if best.as_ref().is_none_or(|b| h.depth >= b.3) {
                best = Some((idx, click, local_y, h.depth));
            }
        }
        best.map(|(idx, click, local_y, _depth)| (idx, click, local_y))
    }

    /// Прокрутить под-документ фрейма `idx` в АБСОЛЮТНУЮ позицию по текущей
    /// позиции курсора ходе drag-а СОБСТВЕННОГО scrollbar-thumb-а (FRAME-3
    /// remainder) — вызывается из `CursorMoved` пока `frame_scroll_drag`
    /// держит `(idx, ScrollDrag)`. `apply_frame_scroll` сам клампит и делает
    /// весь остальной штатный путь (relayout сплайса, JS `scroll`/`scrollend`
    /// ребёнка, redraw) — здесь только пересчёт целевой позиции по
    /// геометрии, актуальной ПРЯМО СЕЙЧАС (бокс фрейма мог сдвинуться, если
    /// двигалась страница-предок).
    pub(crate) fn drag_frame_scrollbar_to(&mut self, idx: usize, drag: scrollbar::ScrollDrag, cursor_y_css: f32) {
        let Some((_, local_y)) = self.frame_local_point(idx, 0.0, cursor_y_css) else { return };
        let Some(h) = self.frames.get(idx) else { return };
        let target = drag.scroll_for(local_y, frames::frame_content_height(h), h.viewport.height);
        self.apply_frame_scroll(idx, target);
    }

    /// Прокрутить под-документ ФОКУСНОГО фрейма клавиатурой на `(dx, dy)`
    /// CSS px (FRAME-3 срез 2) — клавиатурный аналог [`Self::try_scroll_frame`].
    /// У клавиши нет курсора, поэтому целевой фрейм — `self.focused_frame`
    /// (то же поле, что уже маршрутизирует движение каретки — срез с кареткой
    /// внутри фрейма, `keyboard.rs`), а не `pointer_target`.
    ///
    /// `true` — фрейм поглотил жест хотя бы по одной оси; `false` — фокуса
    /// во фрейме нет, либо фрейм уже на своём краю по обеим запрошенным
    /// осям (CSS Overscroll Behavior L1 §3, default `auto`): тогда клавиша
    /// должна продолжить листать страницу как раньше.
    pub(crate) fn try_scroll_focused_frame(&mut self, dx: f32, dy: f32) -> bool {
        if (dx == 0.0 && dy == 0.0) || self.frames.is_empty() {
            return false;
        }
        let Some((idx, _)) = self.focused_frame else { return false };
        let want_y = self.frames[idx].scroll_y + dy;
        let want_x = self.frames[idx].scroll_x + dx;
        // Обе оси независимы — тот же порядок вызовов, что у `try_scroll_frame`.
        let moved_y = self.apply_frame_scroll(idx, want_y);
        let moved_x = self.apply_frame_scroll_x(idx, want_x);
        moved_y || moved_x
    }

    /// Поставить под-документ ФОКУСНОГО фрейма в АБСОЛЮТНУЮ вертикальную
    /// позицию (FRAME-3 срез 2) — клавиатурный аналог для `Home`/`End`,
    /// зеркало [`Self::try_scroll_focused_frame`] по абсолютной, а не
    /// относительной позиции. `f32::INFINITY` = «в самый низ», как у
    /// [`Self::scroll_active_pane_to`].
    ///
    /// `true`/`false` — та же CSS Overscroll Behavior L1 §3 семантика: `false`
    /// либо без фокуса во фрейме, либо позиция не изменилась (уже на краю).
    pub(crate) fn try_scroll_focused_frame_to(&mut self, y: f32) -> bool {
        if self.frames.is_empty() {
            return false;
        }
        let Some((idx, _)) = self.focused_frame else { return false };
        let target = if y.is_infinite() {
            frames::frame_max_scroll(&self.frames[idx])
        } else {
            y
        };
        self.apply_frame_scroll(idx, target)
    }

    /// BUG-338: bring `target_rect` (a target element's absolute border-box
    /// rect) into view within every scrolling overflow ancestor of `node` —
    /// the ancestor-walk part of `Element.scrollIntoView()` that fragment
    /// navigation is supposed to invoke but never did (only the page-level
    /// scroll below ran). Walks the DOM parent chain from `node`, scrolls each
    /// `ScrollContainer` match whose current viewport doesn't already contain
    /// `target_rect` just enough to bring it in (align the nearer edge), and
    /// leaves already-visible containers untouched. Both axes (SMOOTH-SCROLL-2
    /// added the horizontal one; before it the walk scrolled y only and the
    /// `#frag` target could stay off-screen to the left/right forever).
    /// Content boxes carry absolute (unscrolled) coordinates — see
    /// `PushScrollLayer`'s paint-time `translate(-scroll_x, -scroll_y)` — so
    /// each container's adjustment is independent of its ancestors' own scroll
    /// offset.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn scroll_nested_ancestors_into_view(&mut self, node: NodeId, target_rect: lumen_core::geom::Rect) {
        let Some(src) = self.layout_source.as_ref() else { return };
        let mut ancestor = src.document.lock().unwrap().get(node).parent;
        let mut moved: Vec<u32> = Vec::new();
        while let Some(n) = ancestor {
            let Some(c) = self.scroll_containers.iter().find(|c| c.node == n) else {
                ancestor = src.document.lock().unwrap().get(n).parent;
                continue;
            };
            let visible_top = target_rect.y - c.scroll_y;
            let visible_bottom = visible_top + target_rect.height;
            let new_scroll_y = if visible_top < c.clip_rect.y {
                c.scroll_y - (c.clip_rect.y - visible_top)
            } else if visible_bottom > c.clip_rect.y + c.clip_rect.height {
                c.scroll_y + (visible_bottom - (c.clip_rect.y + c.clip_rect.height))
            } else {
                c.scroll_y
            };
            let visible_left = target_rect.x - c.scroll_x;
            let visible_right = visible_left + target_rect.width;
            let new_scroll_x = if visible_left < c.clip_rect.x {
                c.scroll_x - (c.clip_rect.x - visible_left)
            } else if visible_right > c.clip_rect.x + c.clip_rect.width {
                c.scroll_x + (visible_right - (c.clip_rect.x + c.clip_rect.width))
            } else {
                c.scroll_x
            };
            if ((new_scroll_y - c.scroll_y).abs() > f32::EPSILON
                || (new_scroll_x - c.scroll_x).abs() > f32::EPSILON)
                && let Some(lb) = self.layout_box.as_mut()
            {
                set_scroll_position(lb, n, new_scroll_x, new_scroll_y);
                moved.push(n.index() as u32);
            }
            ancestor = src.document.lock().unwrap().get(n).parent;
        }
        self.update_scroll_containers();
        if !moved.is_empty() {
            self.issue_container_scroll_command(&moved);
        }
    }

    /// CSS Overflow L5 §scroll-marker-activation: активация `::scroll-marker`
    /// скроллит *ассоциированный* скролл-контейнер цели так, чтобы цель встала
    /// по `scroll-snap-align` цели (default direction position — `start`), и
    /// не трогает внешние контейнеры. Цель — `PseudoHit.origin`, DOM-узла у
    /// самого маркера нет.
    ///
    /// Ассоциированный контейнер — ближайший предок цели из `scroll_containers`.
    /// Если такого нет (маркеры `:root`-группы, цель в обычном потоке), скроллит
    /// страница: целевая позиция — `target.y` с клампом `scroll_to`.
    ///
    /// Оси: block — `scroll-snap-align.block` (`None` → `Start`); inline —
    /// `scroll-snap-align.inline` (`None` → `Nearest`: скроллим только если цель
    /// реально за краем clip, минимальной дельтой — как `scrollIntoView`'s
    /// default inline).
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn activate_scroll_marker(&mut self, target_nid: NodeId) {
        use lumen_layout::style::ScrollSnapAlignKeyword as A;

        let Some(src) = self.layout_source.as_ref() else { return };
        let Some(lb_root) = self.layout_box.as_ref() else { return };
        let (Some(target_rect), Some(target_box)) = (
            crate::forms::find_box_rect(lb_root, target_nid),
            crate::forms::find_layout_box(lb_root, target_nid),
        ) else {
            return;
        };
        let align = target_box.style.scroll_snap_align;

        // Ближайший scroll-контейнер-предок цели.
        let mut ancestor = src.document.lock().unwrap().get(target_nid).parent;
        let mut found: Option<lumen_layout::ScrollContainer> = None;
        while let Some(n) = ancestor {
            if let Some(c) = self.scroll_containers.iter().find(|c| c.node == n) {
                found = Some(c.clone());
                break;
            }
            ancestor = src.document.lock().unwrap().get(n).parent;
        }

        // Root-элемент понадобится ветке без scroll-контейнера; читаем до
        // `&mut self`-вызовов ниже, чтобы заимствование `src` закрылось.
        let root_nid = src
            .document
            .lock()
            .unwrap()
            .document_element()
            .unwrap_or(target_nid);
        let container = match found {
            Some(c) => {
                let clip = c.clip_rect;
                let new_scroll_y = match align.block {
                    A::End => target_rect.y + target_rect.height - (clip.y + clip.height),
                    A::Center => {
                        target_rect.y + target_rect.height * 0.5
                            - (clip.y + clip.height * 0.5)
                    }
                    // `None` и `Start` — default direction position `start`.
                    _ => target_rect.y - clip.y,
                };
                let visible_left = target_rect.x - c.scroll_x;
                let visible_right = visible_left + target_rect.width;
                let new_scroll_x = match align.inline {
                    A::End => target_rect.x + target_rect.width - (clip.x + clip.width),
                    A::Center => {
                        target_rect.x + target_rect.width * 0.5
                            - (clip.x + clip.width * 0.5)
                    }
                    A::Start => target_rect.x - clip.x,
                    A::None => {
                        if visible_left < clip.x {
                            target_rect.x - clip.x
                        } else if visible_right > clip.x + clip.width {
                            target_rect.x + target_rect.width - (clip.x + clip.width)
                        } else {
                            c.scroll_x
                        }
                    }
                };

                if (new_scroll_y - c.scroll_y).abs() > f32::EPSILON
                    || (new_scroll_x - c.scroll_x).abs() > f32::EPSILON
                {
                    // `apply_container_scroll` — общий хвост колеса:
                    // кламп, патч display list, `scroll_states` для JS
                    // (`scrollLeft`/`scrollTop`) и `scroll`/`scrollend`.
                    self.apply_container_scroll(c.node, new_scroll_x, new_scroll_y);
                    self.issue_container_scroll_command(&[c.node.index() as u32]);
                }
                c.node
            }
            None => {
                // Root-маркеры: скролл-контейнер — viewport страницы; его
                // «container» для фокуса — корневой элемент (документ).
                self.scroll_marker_page_axis(target_rect, align.block, align.inline);
                root_nid
            }
        };

        // CSS Overflow L5 §2.1: current scroll target фиксируется ДО
        // `apply_pseudo_focus` — его синхронный relayout (pseudo-focus всегда
        // идёт полным каскадом) уже видит явную цель и считает
        // `:target-current` по ней, а не только позиционно.
        self.scroll_marker_targets.insert(container.raw(), target_nid.raw());
        self.push_scroll_marker_targets();
        // CSS Overflow L5 §3.1.9/§3.3: активация фокусирует маркер — scroll
        // container становится `document.activeElement`, а `:focus*`
        // псевдоклассы резолвятся на самом псевдоэлементе. Следующий Tab
        // продолжает от scroll target (§3.1.10) — `pseudo_nav_pending`.
        self.pseudo_nav_pending = true;
        self.apply_pseudo_focus(
            target_nid,
            lumen_layout::PseudoKind::ScrollMarker as u8,
            container,
            false,
        );
    }

    /// CSS Overflow L5 §3.1.9 — стрелки на сфокусированном `::scroll-marker`:
    /// переход к соседнему маркеру его группы в направлении стрелки
    /// (с заворотом по краям) и активация нового маркера. Направление —
    /// по `writing-mode`/`direction` scroll-контейнера. `true`, когда
    /// событие поглощено (маркер в фокусе — стрелки принадлежат ему, а не
    /// прокрутке страницы). `edge` — физическая сторона, куда указывает
    /// стрелка ([`scroll_marker_arrow_edge`]).
    pub(crate) fn scroll_marker_arrow_key(
        &mut self,
        edge: lumen_layout::style::Edge,
    ) -> bool {
        let Some((origin, kind, container)) = self.focused_pseudo else {
            return false;
        };
        if kind != lumen_layout::PseudoKind::ScrollMarker as u8 {
            return false;
        }
        let next = {
            let Some(lb) = self.layout_box.as_ref() else { return true };
            let Some(cbox) = crate::forms::find_layout_box(lb, container) else {
                return true;
            };
            let step = lumen_layout::scroll_marker_arrow_step(
                cbox.style.writing_mode,
                cbox.style.direction,
                edge,
            );
            let order = lumen_layout::scroll_marker_group_order(lb, container);
            match order.iter().position(|&n| n == origin) {
                Some(pos) if order.len() > 1 => Some(
                    order[(pos as i64 + i64::from(step)).rem_euclid(order.len() as i64) as usize],
                ),
                _ => None,
            }
        };
        if let Some(target) = next {
            self.activate_scroll_marker(target);
        }
        true
    }

    /// CSS Overflow L5 §3.1.8/§3.3: скролл контейнера `target` смещает
    /// активный маркер его группы; фокус на маркере этого контейнера
    /// переходит на новую активную цель (без фокуса на маркере — ничего не
    /// меняется). Явная current-target к этому моменту уже снята — выбор
    /// позиционный по новому смещению в `layout_box`. Зовётся из обоих
    /// путей скролла: колеса (`apply_container_scroll`) и JS
    /// `scrollTop`/`scrollLeft` (`drain_element_scroll_requests`).
    /// Смещения для `scroll_marker_relations`/`scroll_marker_active_target`:
    /// фактические `scroll_offsets` дерева с подмешанными «eventual scroll
    /// position» активных smooth-анимаций (§3.1.8 — активный маркер следует
    /// за докруткой, а не за промежуточным кадром).
    pub(crate) fn marker_scroll_offsets(
        &self,
        lb: &lumen_layout::LayoutBox,
    ) -> std::collections::HashMap<u32, [f32; 4]> {
        let mut offsets = lumen_layout::scroll_offsets(lb);
        for (&raw, &(x, y)) in &self.eventual_scroll_offsets {
            let e = offsets.entry(raw).or_insert([0.0, 0.0, 0.0, 0.0]);
            e[0] = x;
            e[1] = y;
        }
        offsets
    }

    pub(crate) fn scroll_marker_focus_follow(&mut self, target: lumen_dom::NodeId) {
        let Some((origin, kind, container)) = self.focused_pseudo else {
            return;
        };
        if kind != lumen_layout::PseudoKind::ScrollMarker as u8 || container != target {
            return;
        }
        let Some(lb) = self.layout_box.as_ref() else { return };
        let offsets = self.marker_scroll_offsets(lb);
        let vp = self.relayout_viewport().map(|v| lumen_layout::MarkerViewport {
            size: (v.width, v.height),
            offset: (self.scroll_x, self.scroll_y),
        });
        let active = {
            let Some(src) = self.layout_source.as_ref() else { return };
            let Ok(doc) = src.document.lock() else { return };
            lumen_layout::scroll_marker_active_target(
                lb,
                &doc,
                container,
                &self.scroll_marker_targets,
                &offsets,
                vp,
            )
        };
        let Some(active) = active else { return };
        if active == origin {
            return;
        }
        self.focused_pseudo = Some((active, kind, container));
        self.notify_pseudo_focus_change();
    }

    /// Имя клавиши-стрелки (`"ArrowLeft"`/`"ArrowUp"`/`"ArrowRight"`/
    /// `"ArrowDown"` — и `KeyCode`, и WebDriver-строка) → физическая
    /// сторона, куда она указывает. `None` для остальных клавиш.
    pub(crate) fn scroll_marker_arrow_edge(
        key: &str,
    ) -> Option<lumen_layout::style::Edge> {
        use lumen_layout::style::Edge as E;
        Some(match key {
            "ArrowUp" => E::Top,
            "ArrowRight" => E::Right,
            "ArrowDown" => E::Bottom,
            "ArrowLeft" => E::Left,
            _ => return None,
        })
    }

    /// CSS Overflow L5 §3.2/§3.3: активация `::scroll-button()` — скролл
    /// originating-элемента (оно и есть scroll container) на «страницу»
    /// (~85% scrollport) в направлении кнопки, затем фокус кнопки.
    /// `PseudoHit.origin` кнопки — её scroll container.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn activate_scroll_button(
        &mut self,
        container_nid: NodeId,
        kind: lumen_layout::PseudoKind,
    ) {
        use lumen_layout::PseudoKind as P;
        // CSS Overflow L5 §3.2: `:disabled` `::scroll-button()` не активируется
        // — ни скролла, ни фокуса (кнопка в этом состоянии не кликабельна).
        if let (Some(vp), Some(lb)) = (self.relayout_viewport(), self.layout_box.as_ref()) {
            let edges = lumen_layout::scroll_state_edges(lb, vp);
            let enabled = crate::forms::find_layout_box(lb, container_nid)
                .map(|cb| {
                    lumen_layout::scroll_button_dir_enabled(&edges, container_nid, kind, &cb.style)
                })
                .unwrap_or(true);
            if !enabled {
                return;
            }
        }
        // Ближайший scroll-контейнер — сам originating-элемент; если его нет
        // в `scroll_containers` (root/viewport-скроллер), скроллит страница.
        if let Some(c) = self.scroll_containers.iter().find(|c| c.node == container_nid).cloned() {
            let (axis_y, sign) = match kind {
                P::ScrollButtonBlockStart => (true, -1.0f32),
                P::ScrollButtonBlockEnd => (true, 1.0),
                P::ScrollButtonInlineStart => (false, -1.0),
                P::ScrollButtonInlineEnd => (false, 1.0),
                _ => return,
            };
            // «Одна страница» ≈ 85% scrollport в направлении кнопки.
            let delta = if axis_y {
                sign * c.clip_rect.height * 0.85
            } else {
                sign * c.clip_rect.width * 0.85
            };
            let (new_x, new_y) = if axis_y {
                (c.scroll_x, c.scroll_y + delta)
            } else {
                (c.scroll_x + delta, c.scroll_y)
            };
            // `apply_container_scroll` — общий хвост колеса: кламп, патч
            // display list, `scroll_states` для JS и `scroll`/`scrollend`.
            // `apply_container_scroll` — общий хвост колеса: кламп, патч
            // display list, `scroll_states` для JS и `scroll`/`scrollend`.
            self.apply_container_scroll(c.node, new_x, new_y);
            self.issue_container_scroll_command(&[c.node.index() as u32]);
        } else {
            // Root scroll-button: страничный скролл viewport-а.
            let vh = self.viewport_height_css();
            let vw = self.page_content_width_css();
            let (dx, dy) = match kind {
                P::ScrollButtonBlockStart => (0.0, -vh * 0.85),
                P::ScrollButtonBlockEnd => (0.0, vh * 0.85),
                P::ScrollButtonInlineStart => (-vw * 0.85, 0.0),
                P::ScrollButtonInlineEnd => (vw * 0.85, 0.0),
                _ => return,
            };
            if dy != 0.0 {
                self.scroll_to(self.scroll_y + dy);
            }
            if dx != 0.0 {
                self.scroll_x_to(self.scroll_x + dx);
            }
        }
        // Кнопка тоже фокусируемый контрол: activeElement — её scroll
        // container, `:focus*` — на псевдоэлементе (§3.3.1/§3.3.2). В отличие
        // от маркера §3.1.10 на кнопки не распространяется — Tab идёт по
        // обычному merged-порядку.
        self.pseudo_nav_pending = false;
        self.apply_pseudo_focus(container_nid, kind as u8, container_nid, false);
    }

    /// Общий хвост активации scroll-контрола: фокус pseudo-элемента +
    /// restyle/notification. `keyboard` — модальность `:focus-visible`
    /// (клавиатурная активация вроде Enter/Space на кнопке).
    fn apply_pseudo_focus(
        &mut self,
        origin: NodeId,
        kind: u8,
        container: NodeId,
        keyboard: bool,
    ) {
        self.set_pseudo_focus_state(origin, kind, container);
        self.set_focus_modality(keyboard);
        self.status_bubble_sync(false);
        self.relayout_chrome();
        self.platform_bridge.focused_node_changed(self.focused_node);
        self.request_redraw();
    }

    /// Page-level ветка [`Self::activate_scroll_marker`] для root-маркеров:
    /// выравнивает цель по block-краю viewport-а (inline — только если цель за
    /// краем по горизонтали). `scroll_to`/`scroll_x_to` сами клампят и шлют
    /// scroll-команду рендер-потоку.
    fn scroll_marker_page_axis(
        &mut self,
        target_rect: lumen_core::geom::Rect,
        align_block: lumen_layout::style::ScrollSnapAlignKeyword,
        align_inline: lumen_layout::style::ScrollSnapAlignKeyword,
    ) {
        use lumen_layout::style::ScrollSnapAlignKeyword as A;
        let vh = self.viewport_height_css();
        let vw = self.page_content_width_css();
        let new_y = match align_block {
            A::End => target_rect.y + target_rect.height - vh,
            A::Center => target_rect.y + target_rect.height * 0.5 - vh * 0.5,
            _ => target_rect.y,
        };
        let new_x = match align_inline {
            A::End => target_rect.x + target_rect.width - vw,
            A::Center => target_rect.x + target_rect.width * 0.5 - vw * 0.5,
            A::Start => target_rect.x,
            A::None => {
                let left = target_rect.x - self.scroll_x;
                let right = left + target_rect.width;
                if left < 0.0 {
                    target_rect.x
                } else if right > vw {
                    target_rect.x + target_rect.width - vw
                } else {
                    self.scroll_x
                }
            }
        };
        if (new_y - self.scroll_y).abs() > f32::EPSILON {
            self.scroll_to(new_y);
        }
        if (new_x - self.scroll_x).abs() > f32::EPSILON {
            self.scroll_x_to(new_x);
        }
    }

    /// Apply CSS Scroll Snap L1 to a proposed page-level Y scroll offset.
    ///
    /// Finds the snap container whose node matches the root layout box (html
    /// element), overrides its rect with the viewport dimensions (the snap port
    /// for page scroll is the viewport, not the full document), then calls
    /// `find_snap_target`. Returns `target_y` unchanged if no snap applies.
    /// `pub(crate)` since SMOOTH-SCROLL-2: the JS page-scroll drain lands the
    /// shim's final animation step on the snapped position.
    pub(crate) fn apply_page_y_snap(&self, target_y: f32) -> f32 {
        let root_node = match &self.layout_box {
            Some(lb) => lb.node,
            None => return target_y,
        };
        let vw = self.viewport_width_css();
        let vh = self.viewport_height_css();
        for sc in &self.snap_containers {
            if sc.node == root_node {
                // Proximity threshold uses viewport size, not full document size.
                let mut sc_viewport = sc.clone();
                sc_viewport.rect = lumen_core::geom::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: vw,
                    height: vh,
                };
                if let Some((_, sy)) = find_snap_target(
                    &sc_viewport,
                    (self.scroll_x, self.scroll_y),
                    (self.scroll_x, target_y),
                ) {
                    return clamp_scroll(sy, self.max_scroll());
                }
            }
        }
        target_y
    }

    /// Apply CSS Scroll Snap L1 to a proposed page-level X scroll offset.
    ///
    /// Mirror of `apply_page_y_snap` for horizontal scroll.
    fn apply_page_x_snap(&self, target_x: f32) -> f32 {
        let root_node = match &self.layout_box {
            Some(lb) => lb.node,
            None => return target_x,
        };
        let vw = self.viewport_width_css();
        let vh = self.viewport_height_css();
        for sc in &self.snap_containers {
            if sc.node == root_node {
                let mut sc_viewport = sc.clone();
                sc_viewport.rect = lumen_core::geom::Rect {
                    x: 0.0,
                    y: 0.0,
                    width: vw,
                    height: vh,
                };
                if let Some((sx, _)) = find_snap_target(
                    &sc_viewport,
                    (self.scroll_x, self.scroll_y),
                    (target_x, self.scroll_y),
                ) {
                    return clamp_scroll(sx, self.max_scroll_x());
                }
            }
        }
        target_x
    }

    /// Горизонтальный скролл на delta CSS px (инстантный).
    pub(crate) fn scroll_x_by(&mut self, delta: f32) {
        let clamped = clamp_scroll(self.scroll_x + delta, self.max_scroll_x());
        let snapped = self.apply_page_x_snap(clamped);
        if (snapped - self.scroll_x).abs() > f32::EPSILON {
            self.scroll_x = snapped;
            self.request_redraw();
        }
        self.issue_scroll_command();
    }

    /// Установить scroll_x в абсолютное значение (после clamping-а) —
    /// SMOOTH-SCROLL-2: якорный переход `#frag` двигает страницу и по x.
    /// Зеркало [`Self::scroll_to`] по горизонтали: инстантный путь, без snap —
    /// якорь адресует конкретный элемент, а не точку прилипания.
    /// CSS Overflow L5 §2.1 — страничная прокрутка без цели сбрасывает current
    /// scroll target корневого контейнера (его маркеры — `:root`-группы).
    /// Скролл контейнеров идёт через `apply_container_scroll` и чистит свой
    /// ключ сам.
    fn clear_root_marker_target(&mut self) {
        let root = self
            .layout_source
            .as_ref()
            .and_then(|s| s.document.lock().ok())
            .and_then(|d| d.document_element());
        if let Some(r) = root {
            self.scroll_marker_targets.remove(&r.raw());
            self.push_scroll_marker_targets();
        }
    }

    /// CSS Overflow L5 §2.1/§3.1: fragment-навигация делает `target`
    /// current scroll target всех его scroll-контейнеров — тот же эффект,
    /// что у [`Self::activate_scroll_marker`], только источник — URL/якорь.
    /// Зовётся из `navigate_fragment_inner` ПОСЛЕ всех scroll-вызовов:
    /// `scroll_to`/`scroll_x_to`/`apply_container_scroll` снимают
    /// explicit-цель, и `:target-current` обязан пережить их.
    pub(crate) fn set_fragment_scroll_target(&mut self, target: NodeId) {
        let containers = {
            let Some(src) = self.layout_source.as_ref() else { return };
            let doc = src.document.lock().unwrap_or_else(|e| e.into_inner());
            // Viewport — всегда scroll-контейнер (viewscroll): цель вне
            // явных скроллеров принадлежит корневому элементу — то же
            // правило, что `scrollers.insert(document_element)` в
            // `scroll_anchor_marker_relations`.
            let mut containers: Vec<NodeId> = Vec::new();
            if let Some(de) = doc.document_element() {
                containers.push(de);
            }
            // Плюс каждый scroll-контейнер-предок цели — зеркало обхода
            // `scroll_nested_ancestors_into_view`: вложенный скроллер,
            // который fragment-навигация прокрутила к цели, тоже получает
            // её как current target своей группы.
            let mut ancestor = doc.get(target).parent;
            while let Some(n) = ancestor {
                if self.scroll_containers.iter().any(|c| c.node == n) {
                    containers.push(n);
                }
                ancestor = doc.get(n).parent;
            }
            containers
        };
        if containers.is_empty() {
            return;
        }
        for c in containers {
            self.scroll_marker_targets.insert(c.raw(), target.raw());
        }
        self.push_scroll_marker_targets();
    }

    /// CSS Overflow L5 §2.1: зеркалит explicit current-target карту
    /// `::scroll-marker` в JS-миррор (`shell_marker_targets`) — флаш
    /// пересчитывает `:target-*` по своему свежему дереву, поэтому
    /// активация и скролл-сброс видны `getComputedStyle` в тот же тик без
    /// ожидания relayout-пуша.
    pub(crate) fn push_scroll_marker_targets(&self) {
        let targets = self.scroll_marker_targets.clone();
        crate::engine_bridge::route_task_js(
            self.engine_thread.as_ref(),
            self.js_ctx.as_ref(),
            move |j| j.notify_scroll_marker_targets(targets),
        );
    }

    pub(crate) fn scroll_x_to(&mut self, target: f32) {
        self.clear_root_marker_target();
        let clamped = clamp_scroll(target, self.max_scroll_x());
        if (clamped - self.scroll_x).abs() > f32::EPSILON {
            self.scroll_x = clamped;
            self.request_redraw();
        }
        self.issue_scroll_command();
    }

    /// Установить scroll_y в абсолютное значение (после clamping-а). `f32::INFINITY`
    /// = «к самому низу», `0.0` = «вверх». Запрашивает redraw только если значение
    /// действительно изменилось — иначе wheel-spam в самом низу не дёргал бы GPU.
    ///
    /// Используется для инстант-путей: drag thumb scrollbar-а. Для
    /// пользовательских scroll-команд (wheel / keys / page-jump / find) —
    /// `start_smooth_scroll` / `scroll_by_smooth`.
    pub(crate) fn scroll_to(&mut self, target: f32) {
        if std::env::var_os("LUMEN_SM_DEBUG").is_some() {
            eprintln!("[scroll_to] target={target} cur={} max={}", self.scroll_y, self.max_scroll());
        }
        self.clear_root_marker_target();
        // Инстант-путь cancel-ит активную анимацию — мы только что
        // *приказали* быть в конкретной точке.
        self.scroll_anim = None;
        self.forward_momentum_stop();
        let clamped = clamp_scroll(target, self.max_scroll());
        if (clamped - self.scroll_y).abs() > f32::EPSILON {
            self.scroll_y = clamped;
            self.request_redraw();
        }
        // Даже при том же значении: устаревшую обратную связь рендер-потока
        // команда отсекает (ADR-032, правило 7).
        self.issue_scroll_command();
    }

    /// Запустить smooth-scroll к target Y. Cancel-ит активную анимацию.
    /// Target клампится. Если target == текущему scroll_y — анимация не
    /// стартует (и текущая сбрасывается). Применяет CSS Scroll Snap L1 если
    /// страница объявляет `scroll-snap-type` на корневом элементе.
    pub(crate) fn start_smooth_scroll(&mut self, target: f32) {
        self.clear_root_marker_target();
        let max = self.max_scroll();
        let target_clamped = clamp_scroll(target, max);
        // Apply page-level CSS Scroll Snap L1: snap to the nearest declared
        // snap point before starting the animation.
        let target_clamped = self.apply_page_y_snap(target_clamped);
        self.issue_scroll_command();
        if (target_clamped - self.scroll_y).abs() <= f32::EPSILON {
            self.scroll_anim = None;
            self.forward_momentum_stop();
            return;
        }
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        // THREAD-6: пока UI занят, `scroll_y` устарел, а идущая кривая уже
        // продвинулась (её ведёт рендер-поток) — новая стартует из её текущей
        // точки, иначе серия щелчков откатывала бы страницу назад.
        let start_y = self.scroll_anim.as_ref().map_or(self.scroll_y, |a| a.sample(now_ms).0);
        self.scroll_anim = Some(scroll_anim::ScrollAnim {
            start_y,
            target_y: target_clamped,
            start_time_ms: now_ms,
        });
        // THREAD-6: кривую ведёт и рендер-поток — кадры не пропадут, пока UI занят.
        if let Some(r) = self.renderer.as_mut() {
            r.start_render_scroll_anim(start_y, target_clamped);
        }
        self.request_redraw();
    }

    /// Smooth-вариант `scroll_by`. Если уже идёт анимация — delta
    /// добавляется к её target-у, а не к текущему scroll_y. Это правильная
    /// семантика для repeat-input (key-repeat, wheel-spam): каждое
    /// нажатие дописывает delta к точке назначения, а не дёргает анимацию
    /// в обратную сторону.
    pub(crate) fn scroll_by_smooth(&mut self, delta: f32) {
        let base = self.scroll_anim.as_ref().map_or(self.scroll_y, |a| a.target());
        self.start_smooth_scroll(base + delta);
    }

    /// Scroll the currently focused pane by `delta` CSS px.
    ///
    /// In split mode, routes to the right pane when it has focus; otherwise
    /// falls through to `scroll_by_smooth` for the left (active) pane.
    pub(crate) fn scroll_active_pane(&mut self, delta: f32) {
        // Pre-compute viewport height before mutably borrowing split_view.
        let vh = self.viewport_height_css();
        let right_focused = self
            .split_view
            .as_ref()
            .is_some_and(|sv| sv.focused == panels::split_view::SplitFocus::Right);
        if right_focused {
            if let Some(ref mut sv) = self.split_view {
                let max = (sv.right.content_height - vh).max(0.0);
                sv.right.scroll_y = (sv.right.scroll_y + delta).clamp(0.0, max);
            }
            self.request_redraw();
            return;
        }
        self.scroll_by_smooth(delta);
    }

    /// Scroll the currently focused pane to an absolute position.
    ///
    /// `target = f32::INFINITY` scrolls to the bottom of the pane's content.
    pub(crate) fn scroll_active_pane_to(&mut self, target: f32) {
        let vh = self.viewport_height_css();
        let right_focused = self
            .split_view
            .as_ref()
            .is_some_and(|sv| sv.focused == panels::split_view::SplitFocus::Right);
        if right_focused {
            if let Some(ref mut sv) = self.split_view {
                let max = (sv.right.content_height - vh).max(0.0);
                sv.right.scroll_y = target.clamp(0.0, max);
            }
            self.request_redraw();
            return;
        }
        self.start_smooth_scroll(target);
    }

    /// Тик анимации перед `Renderer::render`. Если анимация активна —
    /// обновляет `scroll_y` по out-cubic easing и возвращает `true`,
    /// сигнализируя caller-у запросить ещё один redraw. Сбрасывает
    /// `scroll_anim` по завершении.
    pub(crate) fn advance_scroll_anim(&mut self) -> bool {
        let Some(anim) = self.scroll_anim else {
            return false;
        };
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        let (y, done) = anim.sample(now_ms);
        self.scroll_y = clamp_scroll(y, self.max_scroll());
        if done {
            self.scroll_anim = None;
            false
        } else {
            true
        }
    }

    /// ADR-016 M1.3: передать активную инерцию рендер-потоку, чтобы презентация
    /// продолжалась на vsync, даже если UI-поток застопорится (долгий JS-тик).
    /// No-op на однопоточном бэкенде (метод трейта по умолчанию пустой), поэтому
    /// при выключенном `LUMEN_RENDER_THREAD` поведение не меняется.
    pub(crate) fn forward_momentum_start(&mut self, vel_y: f32, vel_x: f32) {
        let max_y = self.max_scroll();
        let max_x = self.max_scroll_x();
        if let Some(r) = self.renderer.as_mut() {
            r.start_render_momentum(vel_y, vel_x, max_y, max_x);
        }
    }

    /// ADR-016 M1.3: отменить render-side инерцию (новый жест, навигация, конец
    /// анимации). No-op на однопоточном бэкенде.
    pub(crate) fn forward_momentum_stop(&mut self) {
        if let Some(r) = self.renderer.as_mut() {
            r.stop_render_momentum();
        }
    }

    /// Тик momentum-анимации. Обновляет `scroll_y` / `scroll_x` напрямую
    /// (без smooth-scroll анимации). Возвращает `true` пока анимация жива.
    pub(crate) fn advance_momentum(&mut self, now_ms: f64) -> bool {
        let Some(ref mut anim) = self.momentum_anim else {
            return false;
        };
        let (dy, dx, done) = anim.advance(now_ms);
        if dy != 0.0 {
            let new_y = clamp_scroll(self.scroll_y + dy, self.max_scroll());
            if (new_y - self.scroll_y).abs() > f32::EPSILON {
                self.scroll_y = new_y;
            }
        }
        if dx != 0.0 {
            let new_x = clamp_scroll(self.scroll_x + dx, self.max_scroll_x());
            if (new_x - self.scroll_x).abs() > f32::EPSILON {
                self.scroll_x = new_x;
            }
        }
        if done {
            self.momentum_anim = None;
            // Инерция иссякла — снять владение с рендер-потока (он также
            // самозавершается по тому же порогу, но явная отмена детерминирует).
            self.forward_momentum_stop();
            false
        } else {
            true
        }
    }
}
