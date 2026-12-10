//! Tab-strip commands driven by the UI: opening, closing, switching,
//! duplicating and moving tabs, the split-view toggle and the tab context
//! menu's actions.
//!
//! The tab *widgets* and their state live in `crate::tabs`; what is here is
//! the shell side of a command - swapping the live page for the target tab's
//! saved snapshot, dropping the resources of tabs that just went away and
//! asking for the redraw that shows the result.
//!
//! SPLIT-SH6 (2026-08-27): moved verbatim out of `main.rs`. Behaviour, order
//! of operations and method bodies are unchanged; only the module path and
//! visibility (`fn` -> `pub(crate) fn`, required for callers in other
//! modules) differ.

use crate::*;

impl Lumen {
    /// Reset all per-page fields to blank-tab defaults.
    ///
    /// Called after `save_page_snapshot()` to prepare `self` for a fresh tab
    /// before loading a URL or showing an empty page.
    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    fn reset_to_blank_tab(&mut self) {
        self.set_display_list(Vec::new());
        self.title = None;
        self.pending_images = Vec::new();
        self.source = PageSource::Empty;
        self.runtime = runtime::EventLoop::new();
        self.animation_scheduler = animation_scheduler::AnimationScheduler::new();
        self.transition_scheduler = TransitionScheduler::new();
        self.starting_style_tracker = StartingStyleTracker::new();
        self.prev_styles = crate::layout_walk::StyleMap::default();
        self.page_prev_cascade_styles = None;
        self.page_prev_interactive = (None, None, None);
        self.anim_frame = None;
        self.layout_box = None;
        self.layout_box_draft = false;
        self.find = find::FindState::default();
        self.target_text_highlight = None;
        self.target_text_highlight_color = None;
        self.address_bar = address_bar::AddressBarState::default();
        self.hint = hints::HintState::default();
        self.scroll_y = 0.0;
        self.scroll_x = 0.0;
        self.issue_scroll_command();
        // ADR-016 M3.2: the retained scroll band belongs to the old page — drop
        // it so the next frame repaints instead of blitting stale pixels.
        self.scroll_cache.invalidate();
        self.content_height = 0.0;
        self.content_width = 0.0;
        self.layout_source = None;
        self.pending_reload = Rc::new(Cell::new(false));
        self.pending_js_navigate = None;
        if let Ok(mut inbox) = self.js_nav_inbox.lock() {
            *inbox = None;
        }
        self.stream_builder = None;
        self.stream_last_paint = std::time::Instant::now();
        self.stream_sheet = lumen_css_parser::Stylesheet::default();
        self.stream_layout_seeded = false;
        self.preload_dispatched = std::collections::HashSet::new();
        self.stream_images_requested = Arc::default();
        self.stream_image_sizes = HashMap::new();
        self.stream_image_sizes_dirty = false;
        self.stream_image_errors = std::collections::HashSet::new();
        self.stream_image_events_fired = std::collections::HashSet::new();
        self.pending_window_load = None;
        self.ime_composing = None;
        self.bfcache = BfCache::new(16);
        self.frozen_styles = HashMap::new();
        self.parked_pages = Vec::new();
        self.nav_back = Vec::new();
        self.nav_fwd = Vec::new();
        self.form_state = HashMap::new();
        self.frame_text_cursor = HashMap::new();
        self.field_history = HashMap::new();
        self.frame_text_selection_anchor = HashMap::new();
        self.text_drag = None;
        self.doc_select = None;
        self.validation_tooltip = None;
        self.color_picker_node = None;
        self.date_picker_node = None;
        self.datalist_picker_node = None;
        self.date_picker_year = 0;
        self.date_picker_month = 0;
        self.set_select_dropdown_node(None);
        self.input_picker_sentinel = None;
        // FRAME-6: same reset, frame-scoped overlays — see `frame_text_cursor` above.
        self.frame_color_picker = None;
        self.frame_date_picker = None;
        self.frame_date_picker_year = 0;
        self.frame_date_picker_month = 0;
        self.frame_select_dropdown = None;
        self.ls_storage = HashMap::new();
        // BUG-836: a new tab is a new browsing context, so it starts with empty
        // session storage — this reset is the *only* place it may be cleared.
        self.ss_storage = HashMap::new();
        // idb_dir is session-level — intentionally not reset here.
        self.sw_backend = Arc::new(std::sync::Mutex::new(
            lumen_storage::store::InMemoryStorage::new(),
        ));
        self.set_js_ctx(None);
        self.first_paint_delivered = false;
        self.first_contentful_paint_delivered = false;
        self.load_failed = false;
        self.load_error_message = None;
        self.nav_start = None;
        self.animated_gifs = HashMap::new();
        self.gif_last_frame = HashMap::new();
        self.video_gif_store.playback.lock().unwrap().clear();
        self.video_gif_store.pending_loads.lock().unwrap().clear();
        self.video_gif_last_frame = HashMap::new();
        self.video_gif_frames = HashMap::new();
        self.video_gif_store.pending_container_loads.lock().unwrap().clear();
        self.clear_mse_sessions();
        self.video_gif_store.audio_levels.lock().unwrap().clear();
        self.video_gif_store.playback_rates.lock().unwrap().clear();
        self.video_sessions = HashMap::new();
        self.video_last_ms = HashMap::new();
        self.pending_video_opens.clear();
        self.image_cache = lumen_image::ImageDecodeCache::new();
        self.zoom_factor = zoom::ZOOM_DEFAULT;
        self.display_url = None;
        self.current_history_state_json = String::from("null");
        self.reader_original_source = None;
        self.cert_info = None;
        // Cancel in-flight scroll animations.
        self.scroll_anim = None;
        self.momentum_anim = None;
        self.forward_momentum_stop();
        self.scroll_drag = None;
        self.hscroll_drag = None;
        self.frame_scroll_drag = None;
        // BUG-1719: удержание UA-панели медиа переживать смену вкладки не должно.
        self.media_panel_drag = None;
        // ADR-016 M2.2c-2b: очищаем хэндл + DOM в движковом потоке для чистой вкладки.
        self.sync_engine_js_state();
    }

    /// Open a new blank tab.
    pub(crate) fn open_new_tab(&mut self) {
        // In tree-style tab mode, new tabs become children of the active tab,
        // building the parent-child tree automatically.
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        let new_idx = if self.tree_tabs.visible {
            let opener_id = self.tab_strip.tabs[self.tab_strip.active].id;
            self.tab_strip.push_with_opener(opener_id, now_ms)
        } else {
            self.tab_strip.push_blank(now_ms)
        };
        let new_id = self.tab_strip.tabs[new_idx].id;
        // PRISM-9: a new tab belongs to the workspace it was opened in.
        self.tab_strip.set_tab_workspace(new_idx, self.workspace_panel.active_id);
        // Save current page into bg_tabs under the old active tab's id.
        let old_active = self.tab_strip.active;
        let old_id = self.tab_strip.tabs[old_active].id;
        // Mark old tab as recently backgrounded so it gets a badge if it ages to T2.
        self.tab_strip.set_tab_state(old_active, TabState::BackgroundRecent);
        // BUG-883: the opener goes to background exactly like a user-driven tab
        // switch (`switch_tab`) — fire visibilitychange(hidden=true) BEFORE
        // parking its JS handle, or `document.visibilityState`/`visibilitychange`
        // never update on the caller of `window.open()`/`target="_blank"`. This
        // does not resume the opener's timers once parked (the engine pumps
        // exactly one live `js_ctx` per shell process, `page_snapshot.rs` — a
        // separate, larger architectural gap tracked outside this slice), but
        // it removes the silent "never notified" half of the symptom.
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
            j.pause_event_loop();
        });
        let snap = self.save_page_snapshot();
        self.bg_tabs.insert(old_id, snap);
        self.tab_strip.active = new_idx;
        self.reset_to_blank_tab();
        // Register the new tab with the lifecycle manager.
        self.lifecycle_mgr.open_tab(new_id as u64);
        // CC-6: re-sync the CSS chrome's tab list (no-op off the flag).
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Ctrl+T, the «+» button and the new-tab gesture: a blank tab with the
    /// address bar already open and empty, so the next keystrokes land in it
    /// (UX-FOCUS-ARBITER). Page- and automation-driven tabs call
    /// [`Self::open_new_tab`] directly — they navigate at once.
    pub(crate) fn open_new_tab_for_typing(&mut self) {
        self.open_new_tab();
        self.hint.close();
        self.address_bar.open("");
        // CC-7: the engine-rendered `#omniInput` mirrors the open state.
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Opens `url` in a new tab placed right of the active one (after tabs
    /// already opened from it) — middle click / Ctrl+click on a link
    /// (UX-LINK-CLICKS). `foreground = false` keeps the current tab active and
    /// leaves the new one *lazy*: nothing is fetched until it is first selected
    /// (see [`Self::load_lazy_tab`]). `foreground = true` (Ctrl+Shift/Shift+middle)
    /// switches to it at once, which starts the load.
    pub(crate) fn open_link_in_tab(&mut self, url: &str, foreground: bool) {
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        let opener_id = self.tab_strip.tabs[self.tab_strip.active].id;
        let idx = self.tab_strip.push_link_child(opener_id, now_ms);
        let id = self.tab_strip.tabs[idx].id;
        self.tab_strip.tabs[idx].title =
            crate::zoom::host_of(url).unwrap_or_else(|| url.to_owned());
        self.lifecycle_mgr.open_tab(id as u64);
        self.lazy_tabs.insert(id, url.to_owned());
        if foreground {
            self.switch_tab(idx);
        } else {
            self.tab_strip.set_tab_state(idx, TabState::BackgroundRecent);
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// Starts the deferred load of a lazy tab that has just become active.
    /// The tab's slot is already reset to blank; this is a normal navigation.
    pub(crate) fn load_lazy_tab(&mut self, id: usize) {
        if let Some(url) = self.lazy_tabs.remove(&id) {
            self.navigate_to(PageSource::from_arg(Some(&url)));
        }
    }

    /// Shift+click on a link: the page in a new OS window. Phase 0 starts a
    /// fresh Lumen process for the URL, as «move tab to new window» does.
    pub(crate) fn open_link_in_window(&self, url: &str) {
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg(url).spawn();
        }
    }

    /// Open or toggle split view (Ctrl+\).
    ///
    /// Picks the next tab after the active one for the right pane. If no other
    /// tab exists, does nothing (split requires at least two tabs).
    pub(crate) fn toggle_split_view(&mut self) {
        let tab_count = self.tab_strip.len();
        if tab_count < 2 {
            return;
        }
        let next_idx = (self.tab_strip.active + 1) % tab_count;
        let next_id = self.tab_strip.tabs[next_idx].id;

        let (dl, scroll_y, scroll_x, content_height, content_width) =
            if let Some(snap) = self.bg_tabs.get(&next_id) {
                (
                    snap.display_list.clone(),
                    snap.scroll_y,
                    snap.scroll_x,
                    snap.content_height,
                    snap.content_width,
                )
            } else if let Some(meta) = self.hibernated_tabs.get(&next_id) {
                // Hibernated tab: show a minimal placeholder with its title/url.
                let placeholder_dl = build_split_placeholder(&meta.url);
                (placeholder_dl, 0.0, 0.0, 0.0, 0.0)
            } else {
                // Blank/new tab — show empty pane.
                (vec![], 0.0, 0.0, 0.0, 0.0)
            };

        self.split_view = Some(panels::split_view::SplitView::new(
            next_id,
            dl,
            scroll_y,
            scroll_x,
            content_height,
            content_width,
        ));
    }

    /// Close the tab at `idx`. If it was the last tab, exits the app instead.
    pub(crate) fn close_tab(&mut self, idx: usize, event_loop: &crate::browser_thread::MainHandle<'_>) {
        // UX-DIALOGS: closing the live tab is a «prompt to unload» too.
        if idx == self.tab_strip.active
            && self.beforeunload_gate(super::dialogs::PendingLeave::CloseTab(idx)).is_none()
        {
            return;
        }
        if self.tab_strip.len() == 1 {
            // Last tab — exit, writing the session like CloseRequested does
            // (BUG-1612): otherwise the next start restores a stale tab set.
            // UX-CLOSE-WARNINGS: the exit asks about the unrecoverable first.
            if self.close_warning_gate() {
                self.exit_saving_session(event_loop);
            }
            return;
        }
        let closing_id = self.tab_strip.tabs[idx].id;
        if let Some(closed) = self.closed_tab_record(idx) {
            self.closed_tabs.push(closed);
        }
        // Remove from lifecycle manager.
        self.lifecycle_mgr.close_tab(closing_id as u64);
        // GAP-NAVCTX срез 4 (BUG-797): drop this tab's window.open()/opener
        // token mapping and any still-queued messages — otherwise a session
        // with many popups leaks one hub entry per `window.open()` call for
        // as long as the process runs.
        lumen_js::window_messaging::forget_tab(closing_id as u32);
        if idx == self.tab_strip.active {
            // Closing the active tab: save nothing (it will be dropped),
            // restore the tab that will become active after removal.
            // UX-LINK-CLICKS: преемник — ребёнок → сестра → родитель → правый
            // → левый сосед, а не просто сосед по индексу.
            // PRISM-9: преемник ищется только среди вкладок этого пространства
            // (плюс «без пространства», они видны везде): чужая вкладка не
            // должна всплывать под рейкой своего пространства. Если в
            // пространстве вкладок не осталось, открывается пустая — само
            // пространство остаётся и запоминается.
            let ws = self.workspace_panel.active_id;
            let in_space_ids: Vec<usize> = self
                .tab_strip
                .tabs
                .iter()
                .filter(|t| t.workspace.is_none() || t.workspace == ws)
                .map(|t| t.id)
                .collect();
            let order = self.tab_strip.visible_indices(ws);
            let (mut left, mut right) = (None, None);
            for &i in &order {
                if i == idx {
                    continue;
                }
                if i > idx {
                    right = Some(i);
                    break;
                }
                left = Some(i);
            }
            let successor = self
                .tab_strip
                .successor_id(idx)
                .filter(|id| in_space_ids.contains(id))
                .or_else(|| right.or(left).map(|i| self.tab_strip.tabs[i].id));
            let mut new_active = self.tab_strip.remove(idx);
            let mut blank_in_space = false;
            if let Some(pos) = successor
                .and_then(|id| self.tab_strip.tabs.iter().position(|t| t.id == id))
            {
                self.tab_strip.active = pos;
                new_active = pos;
            } else if !in_space_ids.contains(&self.tab_strip.tabs[new_active].id) {
                blank_in_space = true;
            }
            self.tab_strip.link_chain = None;
            let new_id = self.tab_strip.tabs[new_active].id;
            // Mark the newly-activated tab as Active so its badge clears.
            if !blank_in_space {
                self.tab_strip.set_tab_state(new_active, TabState::Active);
            }
            // Drop the current active page.
            self.reset_to_blank_tab();
            if blank_in_space {
                // No page to park (the slot is already blank) — push a fresh
                // tab into the space and make it active; the foreign neighbour
                // keeps its own state untouched.
                let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
                let fresh = self.tab_strip.push_blank(now_ms);
                let fresh_id = self.tab_strip.tabs[fresh].id;
                self.tab_strip.set_tab_workspace(fresh, ws);
                self.tab_strip.active = fresh;
                self.lifecycle_mgr.open_tab(fresh_id as u64);
            } else if let Some(snap) = self.bg_tabs.remove(&new_id) {
                self.restore_page_snapshot(snap);
            } else if self.lazy_tabs.contains_key(&new_id) {
                self.load_lazy_tab(new_id);
            } else if self.hibernated_tabs.contains_key(&new_id) {
                // Target tab is hibernated — restore from SQLite.
                self.restore_hibernated_tab(new_id);
            }
        } else {
            // Closing a background tab: drop snapshot and any hibernated/sleeping data.
            self.bg_tabs.remove(&closing_id);
            self.lazy_tabs.remove(&closing_id);
            self.hibernated_tabs.remove(&closing_id);
            let _ = self.tab_snapshots.delete(closing_id as i64);
            let _ = self.t2_store.delete(closing_id as i64);
            self.tab_strip.remove(idx);
        }
        // CC-6: re-sync the CSS chrome's tab list (no-op off the flag).
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Describe the tab at `idx` for the closed-tabs stack. `None` for a tab
    /// without a real URL (blank / never loaded).
    pub(crate) fn closed_tab_record(&self, idx: usize) -> Option<tabs::closed::ClosedTab> {
        let entry = self.tab_strip.tabs.get(idx)?;
        let (url, title, scroll_x, scroll_y) = if idx == self.tab_strip.active {
            (
                crate::session_persist::source_url_string(&self.source)?,
                self.title.clone().unwrap_or_default(),
                self.scroll_x,
                self.scroll_y,
            )
        } else if let Some(snap) = self.bg_tabs.get(&entry.id) {
            (
                crate::session_persist::source_url_string(&snap.source)?,
                snap.title.clone().unwrap_or_default(),
                snap.scroll_x,
                snap.scroll_y,
            )
        } else if let Some(url) = self.lazy_tabs.get(&entry.id) {
            (url.clone(), String::new(), 0.0, 0.0)
        } else {
            let meta = self.hibernated_tabs.get(&entry.id)?;
            (meta.url.clone(), meta.title.clone(), 0.0, 0.0)
        };
        if url.is_empty() {
            return None;
        }
        let title = if title.is_empty() { entry.title.clone() } else { title };
        Some(tabs::closed::ClosedTab {
            url,
            title,
            scroll_x,
            scroll_y,
            pinned: entry.pinned,
            container: entry.container,
            workspace: entry.workspace,
            group_id: entry.group_id,
        })
    }

    /// Ctrl+Shift+T: reopen the most recently closed tab in a new tab, with
    /// its pin / container / group and scroll offset.
    pub(crate) fn reopen_closed_tab(&mut self) {
        let Some(closed) = self.closed_tabs.pop() else {
            return;
        };
        self.open_new_tab();
        let idx = self.tab_strip.active;
        if closed.pinned {
            self.tab_strip.toggle_pin(idx);
        }
        self.tab_strip.set_tab_container(idx, closed.container);
        // PRISM-9: back into its own workspace — and there, so it is visible.
        self.move_tab_to_workspace(idx, closed.workspace);
        if let Some(gid) = closed.group_id
            && self.tab_strip.group(gid).is_some()
        {
            self.tab_strip.assign_to_group(idx, gid);
        }
        self.navigate_to(PageSource::from_arg(Some(&closed.url)));
        if closed.scroll_x != 0.0 || closed.scroll_y != 0.0 {
            self.pending_restore_scroll = Some((closed.scroll_x, closed.scroll_y));
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// UX-TAB-CLOSE-FREEZE: middle click on a tab in the engine-drawn strip
    /// closes it (resolved through the chrome hit-test + `data-tab-id`, like
    /// the right-click menu), freezing the horizontal strip's tab width.
    pub(crate) fn close_tab_under_middle_click(&mut self, event_loop: &crate::browser_thread::MainHandle<'_>) {
        if self.page_dialog.is_some() || self.auth_dialog.is_some() || self.tab_context_menu.is_open() || self.page_context_menu.is_open() {
            return;
        }
        let Some(cursor) = self.cursor_position else { return };
        let dpr = self.renderer.as_ref().map_or(1.0_f32, |r| r.scale_factor() as f32).max(1e-6);
        let (x_css, y_css) = ((cursor.x as f32) / dpr, (cursor.y as f32) / dpr);
        let tab_id = self
            .chrome_hit_test(x_css, y_css)
            .and_then(|hit| hit.path.iter().find_map(|&nid| self.chrome_data_id(nid, "data-tab-id")));
        let Some(id) = tab_id else { return };
        if let Some(idx) = self.tab_strip.tabs.iter().position(|t| t.id == id as usize) {
            self.freeze_hbar_for_close(id as usize);
            self.close_tab(idx, event_loop);
        }
    }

    /// PRISM-5: перезагрузить группы полосы из SQLite для активного
    /// пространства (`0` — без пространства). Группы чужих пространств в
    /// полосе не видны; состав (какие вкладки в группе) — состояние сессии,
    /// он переживает смену пространства (PRISM-9) и хранится в сессии.
    /// Вызывается на старте и при выборе/удалении пространства.
    pub(crate) fn reload_workspace_groups(&mut self) {
        let ws = self.workspace_panel.active_id.unwrap_or(0);
        let Ok(rows) = self.tab_groups.list_in_workspace(ws) else { return };
        apply_group_rows(&mut self.tab_strip, rows);
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// PRISM-17: свернуть/развернуть группу кликом по её заголовку в рейке.
    /// Свёрнутость пишется в SQLite — полоса перечитывает группы из хранилища
    /// при каждом выборе пространства (`reload_workspace_groups`), поэтому
    /// состояние переживает смену пространства в сессии (и перезапуск).
    pub(crate) fn toggle_group_collapse(&mut self, gid: usize) {
        let collapsed = self.tab_strip.toggle_collapse(gid);
        let _ = self.tab_groups.set_collapsed(gid as i64, collapsed);
        // Свёрнутая группа прячет активную вкладку — фокус уходит на чип.
        if collapsed
            && !self
                .tab_strip
                .visible_indices(self.workspace_panel.active_id)
                .contains(&self.tab_strip.active)
            && let Some(&chip) = self.tab_strip.group_members(gid).first()
        {
            self.switch_tab(chip);
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// PRISM-17: закрепить/открепить вкладку из строки рейки. Закреплённая
    /// вкладка встаёт после уже закреплённых — единственное видимое следствие
    /// флага в рейке (отдельной метки закрепления у строки нет).
    pub(crate) fn toggle_pin_at(&mut self, idx: usize) {
        if !self.tab_strip.toggle_pin(idx) {
            self.relayout_chrome_host();
            self.request_redraw();
            return;
        }
        let dst = self.tab_strip.tabs.iter().filter(|t| t.pinned).count() - 1;
        if dst != idx {
            self.tab_strip.move_tab(idx, dst);
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Execute a tab context-menu action (CC-4) on `tab_context_menu.target_idx`.
    pub(crate) fn exec_tab_menu_action(
        &mut self,
        action: tabs::context_menu::MenuAction,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) {
        use tabs::context_menu::MenuAction;
        let idx = self.tab_context_menu.target_idx;
        if idx >= self.tab_strip.len() {
            return;
        }
        match action {
            MenuAction::TogglePin => {
                self.toggle_pin_at(idx);
            }
            MenuAction::Duplicate => self.duplicate_tab(idx),
            MenuAction::Close => {
                self.freeze_hbar_for_close(self.tab_strip.tabs[idx].id);
                self.close_tab(idx, event_loop);
            }
            MenuAction::ReopenClosed => self.reopen_closed_tab(),
            MenuAction::OpenInOtherBrowser(reason) => {
                // The handoff reads the active page's URL: bring the target
                // tab forward first (same as Duplicate).
                if idx != self.tab_strip.active {
                    self.switch_tab(idx);
                }
                self.open_in_other_browser(reason, false);
            }
            MenuAction::MoveToNewWindow => self.move_tab_to_new_window(idx, event_loop),
            MenuAction::MoveToWorkspace => {
                // PRISM-9: the pick happens in the workspace bar — the next
                // workspace chosen there takes this tab. Opening the bar makes
                // the destination list visible from the same gesture.
                self.tab_ws_move = Some(self.tab_strip.tabs[idx].id);
                if !self.workspace_panel.visible {
                    self.workspace_panel.toggle();
                    self.relayout_chrome_host();
                }
                self.request_redraw();
            }
            MenuAction::AddToNewGroup => {
                // CC-6: bundle the target tab into a fresh group, cycling the
                // colour by group count so successive groups differ. PRISM-5:
                // the group's strip id is the SQLite row id, so rename/delete
                // reach the store without a mapping; the group is bound to the
                // active workspace (0 — none) and is visible only there.
                use tabs::groups::GroupColor;
                let color = GroupColor::from_index((self.tab_strip.groups.len() % 8) as u8);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                let ws = self.workspace_panel.active_id.unwrap_or(0);
                let gid = match self.tab_groups.create("Группа", color.index(), ws, now) {
                    Ok(row) => {
                        let gid = row as usize;
                        self.tab_strip.next_group_id = self.tab_strip.next_group_id.max(gid + 1);
                        self.tab_strip.groups.push(tabs::groups::TabGroup::new(gid, "Группа", color));
                        gid
                    }
                    Err(_) => self.tab_strip.create_group("Группа", color),
                };
                self.tab_strip.assign_to_group(idx, gid);
                // PRISM-17: строка группы получает заголовок в рейке.
                self.relayout_chrome_host();
                self.request_redraw();
            }
            MenuAction::ToggleGroupCollapse => {
                if let Some(gid) = self.tab_strip.group_of(idx) {
                    self.toggle_group_collapse(gid);
                }
            }
            MenuAction::RemoveFromGroup => {
                if let Some(gid) = self.tab_strip.group_of(idx) {
                    self.tab_strip.ungroup(idx);
                    // Drop the group entirely once its last member leaves.
                    if self.tab_strip.group_members(gid).is_empty() {
                        self.tab_strip.remove_group(gid);
                        // PRISM-5: strip id == SQLite row id — удаляем и запись.
                        let _ = self.tab_groups.delete(gid as i64);
                    }
                    // PRISM-17: заголовок группы исчезает вместе с её строкой.
                    self.relayout_chrome_host();
                    self.request_redraw();
                }
            }
            MenuAction::RenameGroup => {
                if let Some(gid) = self.tab_strip.group_of(idx) {
                    self.open_group_rename(gid);
                }
            }
            MenuAction::CloseOthers => {
                // Keep the target visible: switch to it first so a surviving
                // page is shown, then drop everything else (non-pinned).
                if idx != self.tab_strip.active {
                    self.switch_tab(idx);
                }
                let keep = self.tab_strip.active;
                let records = self.closed_tab_records();
                let removed = self.tab_strip.close_others(keep);
                self.remember_closed(records, &removed);
                self.discard_tab_resources(&removed);
                self.request_redraw();
            }
            MenuAction::CloseRight => {
                // If the active tab would be removed, switch to the target
                // (which always survives) so the displayed page stays valid.
                let active = self.tab_strip.active;
                if active > idx && !self.tab_strip.is_pinned(active) {
                    self.switch_tab(idx);
                }
                let records = self.closed_tab_records();
                let removed = self.tab_strip.close_right(idx);
                self.remember_closed(records, &removed);
                self.discard_tab_resources(&removed);
                self.request_redraw();
            }
}
        }

    /// `(tab id, record)` for every open tab that has one, in strip order.
    fn closed_tab_records(&self) -> Vec<(usize, tabs::closed::ClosedTab)> {
        (0..self.tab_strip.len())
            .filter_map(|i| Some((self.tab_strip.tabs[i].id, self.closed_tab_record(i)?)))
            .collect()
    }

    /// Push the `records` of the tabs listed in `removed` onto the closed stack.
    fn remember_closed(&mut self, records: Vec<(usize, tabs::closed::ClosedTab)>, removed: &[usize]) {
        for (id, rec) in records {
            if removed.contains(&id) {
                self.closed_tabs.push(rec);
            }
        }
    }

    /// Drop the cached page resources of background tabs removed in bulk
    /// (CC-4 "Close others" / "Close to the right"). Mirrors the background
    /// branch of [`close_tab`].
    fn discard_tab_resources(&mut self, ids: &[usize]) {
        for &id in ids {
            self.lifecycle_mgr.close_tab(id as u64);
            self.bg_tabs.remove(&id);
            self.lazy_tabs.remove(&id);
            self.hibernated_tabs.remove(&id);
            let _ = self.tab_snapshots.delete(id as i64);
            let _ = self.t2_store.delete(id as i64);
        }
    }

    /// Duplicate the tab at `idx` (CC-4): insert a copy right after it and
    /// load the same page into it. Phase 0 re-fetches the source URL rather
    /// than deep-cloning live page/JS state.
    fn duplicate_tab(&mut self, idx: usize) {
        // Bring the source tab to the foreground so `self.source` is its page.
        if idx != self.tab_strip.active {
            self.switch_tab(idx);
        }
        let src_idx = self.tab_strip.active;
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        let Some(new_idx) = self.tab_strip.duplicate(src_idx, now_ms) else {
            return;
        };
        let src_source = self.source.clone();
        // Park the source page in bg_tabs under its own id.
        let old_id = self.tab_strip.tabs[src_idx].id;
        self.tab_strip.set_tab_state(src_idx, TabState::BackgroundRecent);
        let snap = self.save_page_snapshot();
        self.bg_tabs.insert(old_id, snap);
        // Activate the duplicate and load a fresh copy of the page.
        let new_id = self.tab_strip.tabs[new_idx].id;
        self.lifecycle_mgr.open_tab(new_id as u64);
        self.tab_strip.active = new_idx;
        self.tab_strip.set_tab_state(new_idx, TabState::Active);
        self.tab_strip.update_last_activated(new_idx, now_ms);
        self.reset_to_blank_tab();
        self.source = src_source;
        self.reload();
        self.request_redraw();
    }

    /// Move the tab at `idx` into a new OS window (CC-4). Phase 0 launches a
    /// fresh Lumen process for the tab's URL and removes the tab from this
    /// window. The last remaining tab is duplicated rather than moved (closing
    /// it would quit the app).
    fn move_tab_to_new_window(
        &mut self,
        idx: usize,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) {
        if idx != self.tab_strip.active {
            self.switch_tab(idx);
        }
        let url = self.source.url_str().map(str::to_owned);
        if let Some(url) = url
            && let Ok(exe) = std::env::current_exe()
        {
            let _ = std::process::Command::new(exe).arg(&url).spawn();
        }
        // Remove the tab here unless it is the only one (closing it would exit).
        if self.tab_strip.len() > 1 {
            self.close_tab(self.tab_strip.active, event_loop);
        }
        self.request_redraw();
    }

    /// Assign `kind` to tab at `idx` (7D.2, PRISM-1): the tab moves to another
    /// partition — another cookie jar, another localStorage / IndexedDB /
    /// Service Worker state — and nothing is carried over from the previous one.
    ///
    /// A page reads its partition from load time on, so a tab that already shows
    /// a document is loaded again into the new one: the active tab right here, a
    /// background one the next time it is selected. The tab's frozen pages
    /// (bfcache, parked) were loaded under the previous partition and are dropped
    /// either way. UI border-top strip refreshes on the next redraw via `build_tab_bar`.
    pub(crate) fn set_tab_container(&mut self, idx: usize, kind: tabs::containers::ContainerKind) {
        if idx >= self.tab_strip.len() || self.tab_strip.tabs[idx].container == kind {
            return;
        }
        self.tab_strip.set_tab_container(idx, kind);
        let tab_id = self.tab_strip.tabs[idx].id;
        if idx == self.tab_strip.active {
            self.bfcache.clear();
            self.parked_pages.clear();
            if !matches!(self.source, PageSource::Empty | PageSource::AboutBlank) {
                self.reload();
            }
        } else if let Some(snapshot) = self.bg_tabs.get_mut(&tab_id) {
            snapshot.bfcache.clear();
            snapshot.parked_pages.clear();
            snapshot.pending_reload.set(true);
        }
        self.request_redraw();
    }

    /// PRISM-9: перенести вкладку `idx` в пространство `workspace` (`None` —
    /// «без пространства»). Полоса показывает вкладку только в новом
    /// пространстве, поэтому при переносе активной активное пространство
    /// переключается следом (иначе страница осталась бы без строки).
    ///
    /// Партиция вкладки следует за её пространством (PRISM-4): если она
    /// сменилась, страница грузится заново в новую — активная сразу, фоновая
    /// при следующем выборе, как [`Self::set_tab_container`].
    pub(crate) fn move_tab_to_workspace(&mut self, idx: usize, workspace: Option<i64>) {
        if idx >= self.tab_strip.len() || self.tab_strip.tabs[idx].workspace == workspace {
            return;
        }
        let tab = &self.tab_strip.tabs[idx];
        let before = self.partition_of(tab.container, tab.workspace);
        let after = self.partition_of(tab.container, workspace);
        let tab_id = tab.id;
        self.tab_strip.set_tab_workspace(idx, workspace);
        if idx == self.tab_strip.active {
            if workspace.is_some() {
                self.set_active_workspace(workspace);
                self.reload_workspace_groups();
            }
            if before != after {
                self.bfcache.clear();
                self.parked_pages.clear();
                if !matches!(self.source, PageSource::Empty | PageSource::AboutBlank) {
                    self.reload();
                }
            }
        } else if before != after
            && let Some(snapshot) = self.bg_tabs.get_mut(&tab_id)
        {
            snapshot.bfcache.clear();
            snapshot.parked_pages.clear();
            snapshot.pending_reload.set(true);
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Switch to tab at `idx`. No-op if already active.
    ///
    /// Handles all three cases:
    /// - T1/T2 tab: restore full `PageSnapshot` from `bg_tabs` (in-memory, fast).
    /// - T3 Hibernated tab: restore from SQLite via `Document::from_bytes()`.
    /// - Blank new tab: reset to empty state.
    pub(crate) fn switch_tab(&mut self, idx: usize) {
        if idx == self.tab_strip.active || idx >= self.tab_strip.len() {
            return;
        }
        // Save current active tab, marking it BackgroundRecent in the strip.
        let old_active = self.tab_strip.active;
        let old_id = self.tab_strip.tabs[old_active].id;
        self.tab_strip.set_tab_state(old_active, TabState::BackgroundRecent);
        // T0 → T1: fire visibilitychange(hidden=true) before parking.
        // ADR-016 M2.2d (18): снимаем прямое `self.js_ctx`-обращение park-сайта —
        // fire-and-forget void через `route_task_js` (disjoint borrow полей
        // `engine_thread`/`js_ctx`). Под флагом (`LUMEN_ENGINE_THREAD=1`) уходит
        // `task`-ом на движковый поток, где `state.js` ещё зеркалит уходящую в фон
        // вкладку (ре-зеркалирование `sync_engine_js_state` встанет в очередь позже,
        // при загрузке/восстановлении новой) — pause исполняется на верном хэндле.
        // Без флага (по умолчанию) — синхронный вызов по UI-хэндлу, байт-идентично
        // прежнему `js.pause_event_loop()`.
        route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
            j.pause_event_loop();
        });
        let snap = self.save_page_snapshot();
        self.bg_tabs.insert(old_id, snap);
        // GC tuning (10L): run one moderate collection on the tab that just
        // went to background so it releases unreachable objects quickly.
        if let Some(js) = self.bg_tabs.get(&old_id).and_then(|s| s.js_ctx.as_ref()) {
            js.run_gc_pass(1);
        }

        // Sync lifecycle manager: deactivate old, activate new.
        let new_id = self.tab_strip.tabs[idx].id;
        self.lifecycle_mgr.activate_tab(new_id as u64);
        // UX-LINK-CLICKS: switching tabs ends the «opened from one page» chain.
        self.tab_strip.link_chain = None;

        // Restore new active tab, marking it Active so any badge clears.
        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
        self.tab_strip.active = idx;
        self.tab_strip.set_tab_state(idx, TabState::Active);
        self.tab_strip.update_last_activated(idx, now_ms);
        // BUG-411: re-point the process-global ad-block toggle at the shields
        // state of the host now in front. This used to read `TabEntry::adblock`
        // — a field the legacy in-tab checkbox wrote and CC-15 removed, leaving
        // it permanently `false`, so every tab switch silently disabled
        // filtering for the rest of the session. The restored navigation
        // handler below re-syncs on the host once the restored page loads.
        self.sync_adblock_filter();

        self.reset_to_blank_tab();

        if let Some(snap) = self.bg_tabs.remove(&new_id) {
            // T1/T2: fast in-memory restore.
            self.restore_page_snapshot(snap);
            // T1 → T0: fire visibilitychange(hidden=false) after restore.
            // ADR-016 M2.2d (18): снимаем прямое `self.js_ctx`-обращение unpark-сайта —
            // fire-and-forget void через `route_task_js`. `restore_page_snapshot` выше
            // уже вызвал `sync_engine_js_state()` (зеркалит восстановленный хэндл
            // `task`-ом), а этот `task` встаёт в очередь **после** него — под флагом
            // unpause+GC исполняются на верном (восстановленном) хэндле. Без флага —
            // синхронно по UI-хэндлу, байт-идентично прежним `js.<method>()`.
            route_task_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                j.unpause_event_loop();
                // GC tuning (10L): reset threshold to active level so the heap
                // can grow freely now that this tab is in the foreground.
                j.run_gc_pass(0);
            });
            // GAP-NAVCTX срез 15 (BUG-883): this tab's timers/sockets/workers
            // kept running while it sat in `self.bg_tabs` (see the pump loop
            // in `about_to_wait.rs`), so its DOM may have mutated since the
            // `layout_box`/`display_list` above were captured at park time.
            // `restore_page_snapshot` never relaid out on its own — nothing
            // could mutate a parked tab before this slice — so pick up the
            // dirty flag the same way a rAF turn's mutation does and force
            // one relayout before the stale layout gets painted.
            // THREAD-9: под движковым потоком флаг читается lock-free через
            // кэшированный атомик (его перекэшировал `restore_page_snapshot`
            // выше), а не блокирующим `query` за очередью движка; тот же
            // `swap(false)`, что у `take_dom_dirty`.
            let dom_dirty = if self.engine_thread.is_some() {
                self.take_dom_dirty_lockfree()
            } else {
                route_query_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                    j.take_dom_dirty()
                })
                .unwrap_or(false)
            };
            if dom_dirty {
                self.poll_dynamic_frames();
                self.relayout_raf_dirty();
            }
            // BUG-1214: a streaming `LoadEvent` for THIS tab arrived while it
            // sat backgrounded — its in-flight bytes were discarded rather
            // than corrupting whatever tab was active at the time (see
            // `Lumen::mark_bg_tab_needs_reload`). `pending_reload` just came
            // back with the rest of the snapshot above; `take()` clears it so
            // this fires once. Queued rather than called directly: `reload`
            // wants a settled `self` (source/document already restored, not
            // mid-restore), same reasoning as the queue_task/UserInteraction
            // reload path this flag was originally built for.
            if self.pending_reload.take() {
                self.reload();
            }
        } else if self.lazy_tabs.contains_key(&new_id) {
            // UX-LINK-CLICKS: a link-opened background tab loads on first focus.
            self.load_lazy_tab(new_id);
        } else if self.t2_store.exists(new_id as i64).unwrap_or(false) {
            // T2 crash-recovery: bg_tabs was lost (process restart) but SQLite
            // checkpoint exists — restore scroll + form state from it.
            self.restore_t2_tab(new_id);
        } else if self.hibernated_tabs.contains_key(&new_id) {
            // T3: restore from SQLite — Document::from_bytes() + relayout.
            self.restore_hibernated_tab(new_id);
        }
        // Otherwise the tab is blank (never loaded) — leave reset state.

        // DS-17: the synthetic TabList's `selected` state is rebuilt fresh
        // from `self.tab_strip.active` every time — without this, switching
        // to an already-loaded tab (no navigation, so nothing else rebuilds
        // the AX tree) left the OS bridge reporting the *previous* tab as
        // selected until the next full page load.
        self.update_platform_ax_tree();
        // CC-6: re-sync the CSS chrome's active-tab highlight (no-op off the flag).
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Persist the current tab-strip layout (horizontal/vertical) into
    /// `browser_settings`.
    ///
    /// CC-15-3: the legacy tab-bar layout-toggle button was the only caller of
    /// `set_tab_layout` outside the settings panel's snapshot apply — removing
    /// its paint/hit-test would have silently dropped persistence from the two
    /// remaining toggle entry points (`KeyCommand::ToggleVerticalTabs`,
    /// `PaletteAction::ToggleVerticalTabs`), which never persisted on their
    /// own. Both now route through here so the choice survives a restart the
    /// same way the removed button made it.
    pub(crate) fn persist_tab_layout(&self) {
        let layout = if self.vertical_tabs.visible {
            tabs::strip::TabLayout::Vertical
        } else {
            tabs::strip::TabLayout::Horizontal
        };
        let _ = self.settings_store.set_tab_layout(layout.as_str());
    }
}

/// PRISM-5: применить строки SQLite к полосе — группы чужих пространств
/// уходят, `next_group_id` не пересекается с восстановленными id. Состав
/// (group_id вкладок) при смене пространства не сбрасывается (PRISM-9):
/// группа живёт в своём пространстве, и вкладка остаётся в ней. Свободная
/// функция — чтобы приёмка «после перезапуска группы на месте» покрывалась
/// тестом без целого `Lumen`.
pub(crate) fn apply_group_rows(strip: &mut tabs::strip::TabStrip, rows: Vec<lumen_storage::PersistedGroup>) {
    strip.groups = rows
        .into_iter()
        .map(|g| {
            let mut group =
                tabs::groups::TabGroup::new(g.id as usize, g.label, tabs::groups::GroupColor::from_index(g.color));
            group.collapsed = g.collapsed;
            group
        })
        .collect();
    strip.next_group_id = strip.groups.iter().map(|g| g.id).max().map_or(0, |m| m + 1);
}

#[cfg(test)]
mod tests {
    use super::apply_group_rows;
    use crate::tabs::strip::TabStrip;

    /// Приёмка PRISM-5: после «перезапуска» (применение строк БД к чистой
    /// полосе) группы на месте — id, имена, цвета, свёрнутость — и создание
    /// новой группы не пересекается с восстановленными id.
    #[test]
    fn restored_groups_are_in_place_and_new_ids_do_not_collide() {
        let rows = vec![
            lumen_storage::PersistedGroup {
                id: 4,
                label: "Работа".into(),
                color: 6, // Purple
                collapsed: true,
                position: 0,
                created_at: 0,
                workspace_id: 1,
            },
            lumen_storage::PersistedGroup {
                id: 9,
                label: "Исследование".into(),
                color: 1, // Blue
                collapsed: false,
                position: 1,
                created_at: 0,
                workspace_id: 1,
            },
        ];
        let mut strip = TabStrip::new();
        apply_group_rows(&mut strip, rows);
        assert_eq!(strip.groups.len(), 2);
        let work = strip.group(4).expect("group id == SQLite row id");
        assert_eq!(work.label, "Работа");
        assert_eq!(work.color, crate::tabs::groups::GroupColor::Purple);
        assert!(work.collapsed);
        assert_eq!(strip.group(9).expect("second group").color, crate::tabs::groups::GroupColor::Blue);
        let fresh = strip.create_group("Новая", crate::tabs::groups::GroupColor::Grey);
        assert_eq!(fresh, 10, "next_group_id clears restored ids");
    }

    /// PRISM-17: свёрнутость группы пишется в SQLite, поэтому смена
    /// пространства (полоса перечитывает группы из хранилища) её не теряет.
    #[test]
    fn group_collapse_survives_a_store_reload() {
        let store = lumen_storage::TabGroups::open_in_memory().expect("in-memory store");
        let gid = store.create("Работа", 6, 1, 0).expect("create group");
        let mut strip = TabStrip::new();
        apply_group_rows(&mut strip, store.list_in_workspace(1).expect("rows"));

        // Клик по заголовку: свёрнутость меняется и уходит в хранилище.
        let collapsed = strip.toggle_collapse(gid as usize);
        store.set_collapsed(gid, collapsed).expect("persist collapse");
        assert!(collapsed);

        // «Смена пространства»: та же полоса получает строки заново.
        apply_group_rows(&mut strip, store.list_in_workspace(1).expect("rows"));
        assert!(
            strip.group(gid as usize).expect("group is back").collapsed,
            "свёрнутость переживает перечитывание групп из хранилища"
        );
    }
}
