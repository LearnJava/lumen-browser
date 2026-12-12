//! Browser chrome action dispatch (CC-5, BUG-934): the chrome hit-test entry
//! `try_dispatch_chrome_click` and the `data-action` dispatcher
//! `dispatch_chrome_action` it routes to.
//!
//! Moved verbatim out of `chrome_ui.rs` (file-size gate, docs/how-to-work/lint-policy.md
//! §5.1). Method bodies are unchanged; only module path and visibility differ.

use crate::*;
use crate::chrome_ui::ChromeModalKind;
use lumen_storage::SHOPPING_ACCOUNT_ID;

/// Result of a chrome click dispatch — lets automation tell "the click was
/// consumed by chrome" apart from "the point was over chrome but nothing
/// actionable sits under it" (BUG-1044's silent-success signature).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ChromeClickOutcome {
    /// The point is over page content — the caller falls through to the page
    /// hit-test path, exactly like a real mouse click.
    NotChrome,
    /// The omnibox or a `data-action` element consumed the click.
    Actioned,
    /// Over chrome furniture, but the hit resolved to no actionable element —
    /// a real mouse click would also do nothing here, so automation reports it
    /// instead of `Ack`-ing a click that changed nothing.
    Dead,
}

impl Lumen {
    /// BUG-934: the CC-5 chrome hit-test + `data-action` dispatch (originally
    /// inline in `on_mouse_input`'s `Pressed` branch), shared with automation
    /// clicks (`Lumen::handle_automation_click`) so `AutomationCommand::Click`/
    /// `::Type` reach engine-drawn chrome (toolbar, tab strip, sidebar, …)
    /// exactly like a real mouse click does, instead of always falling through
    /// to page hit-testing.
    ///
    /// Safe to share as-is: this whole branch dispatches the chrome action
    /// synchronously on press — unlike page clicks, it has no matching
    /// `ElementState::Released` bookkeeping to miss (see BUG-934's "why not a
    /// quick point-fix" for why the *page* click path can't be shared this
    /// way).
    ///
    /// Returns `true` when `(x_css, y_css)` was over chrome (handled here,
    /// however the hit-test itself resolved) — `false` means the caller
    /// should fall through to page hit-testing.
    pub(crate) fn try_dispatch_chrome_click(
        &mut self,
        x_css: f32,
        y_css: f32,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) -> bool {
        !matches!(
            self.dispatch_chrome_click(x_css, y_css, event_loop),
            ChromeClickOutcome::NotChrome
        )
    }

    /// [`Self::try_dispatch_chrome_click`] with the outcome spelled out for
    /// automation callers that must not report success for a dead hit.
    pub(crate) fn dispatch_chrome_click(
        &mut self,
        x_css: f32,
        y_css: f32,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) -> ChromeClickOutcome {
        // CC-4: while the tab menu is open it captures the click — the same
        // capture `on_mouse_input` performs, missing here until PRISM-17: the
        // menu rows carry `data-tab-ctx`, not `data-action`, so the generic
        // dispatch below could only answer "Dead" and automation could not
        // pick a row at all.
        if self.tab_context_menu.is_open() {
            let action = self.chrome_hit_test(x_css, y_css).and_then(|hit| {
                hit.path.iter().find_map(|&nid| {
                    self.chrome_data_attr(nid, "data-tab-ctx")
                        .and_then(|v| tabs::context_menu::MenuAction::from_attr(&v))
                })
            });
            self.tab_context_menu.close();
            if let Some(action) = action {
                self.exec_tab_menu_action(action, event_loop);
            }
            self.relayout_chrome_host();
            self.request_redraw();
            return ChromeClickOutcome::Actioned;
        }
        if !self.point_over_chrome(x_css, y_css) {
            // BUG-1059: плавающие панели (`#dialogBox`, линза «Призмы», наша
            // карточка веса) висят НАД страницей и потому не «хром» для
            // `point_over_chrome`; настоящая мышь маршрутизирует их первой
            // (`mouse_input.rs`) — автоматизация обязана так же, иначе клик по
            // кнопке такой панели уходил бы в страницу под ней.
            if self.floating_panel_press(x_css, y_css, event_loop) {
                return ChromeClickOutcome::Actioned;
            }
            // PRISM-15: the active `#contentArea` view also lives inside the
            // page host — see `chrome_view_press`.
            if self.chrome_view_press(x_css, y_css, event_loop) {
                return ChromeClickOutcome::Actioned;
            }
            return ChromeClickOutcome::NotChrome;
        }
        let hit = self.chrome_hit_test(x_css, y_css);
        self.chrome_active_nid = hit.as_ref().map(|r| r.node);
        if std::env::var_os("LUMEN_CHROME_CLICK_DEBUG").is_some() {
            let desc = hit.as_ref().map(|h| {
                let acts: Vec<String> = h
                    .path
                    .iter()
                    .filter_map(|&nid| {
                        self.chrome_doc.as_ref().and_then(|(doc, _)| {
                            doc.get(nid).get_attr("data-action").map(str::to_owned)
                        })
                    })
                    .collect();
                format!("node={:?} path={} actions={acts:?}", h.node, h.path.len())
            });
            eprintln!("[chrome-click] ({x_css},{y_css}) -> {desc:?}");
        }
        self.relayout_chrome_host();
        let mut actioned = false;
        if let Some(hit) = hit {
            // CC-7: `.omnibox`/`#omniInput` carries no `data-action` (nothing
            // to translate an `onfocus` handler from — the frozen design
            // reference has none either, see CC-7 in
            // docs/tasks/p1-css-chrome.md) — special-cased here exactly like
            // the legacy `toolbar::ToolbarHit::Omnibox` branch it mirrors: a
            // no-op while already open so an in-progress edit/dropdown
            // selection isn't reset.
            // `#deckOmniInput` — та же роль для скина "deck" (классический
            // `#omniInput` там скрыт вместе с `.app-frame`).
            let omni_hit = [lumen_chrome::ids::OMNI_INPUT, lumen_chrome::ids::DECK_OMNI_INPUT]
                .into_iter()
                .filter_map(|id| {
                    self.chrome_doc.as_ref().and_then(|(doc, _)| doc.find_by_id(id))
                })
                .any(|id| hit.path.contains(&id));
            if omni_hit {
                actioned = true;
                if !self.address_bar.is_open() {
                    self.hint.close();
                    let current = self.current_display_url().to_owned();
                    self.address_bar.open(&current);
                    // CC-7: the relayout above ran before `open()` — redo it
                    // so the `:focus-within` ring/caret show on this same
                    // click, not one input later (see the matching comment
                    // in `Self::handle_address_bar_key`).
                    self.relayout_chrome_host();
                } else {
                    // UX-OMNI-EDIT: click in the already-focused field puts
                    // the caret on the glyph under the pointer. (The first
                    // click opens with the whole address selected; this
                    // dispatch runs on press, so a drag past SM_CXDRAG is
                    // not told apart from a click — no drag-select yet.)
                    self.omnibox_place_caret_at(x_css);
                    self.relayout_chrome_host();
                }
            } else if let Some((nid, action)) = self.chrome_action_at(&hit) {
                actioned = true;
                self.dispatch_chrome_action(nid, action, event_loop);
            }
        }
        self.request_redraw();
        if actioned {
            ChromeClickOutcome::Actioned
        } else {
            ChromeClickOutcome::Dead
        }
    }

    /// Applies a chrome skin id: normalises it, remembers the previous skin
    /// when entering `"zen"` (so [`ChromeAction::ToggleZen`] can restore it),
    /// persists to `settings.db` and relayouts. No-op on the current skin.
    fn apply_chrome_skin(&mut self, skin: &str) {
        let skin = lumen_chrome::skin_or_default(skin);
        if skin == self.chrome_skin {
            return;
        }
        if skin == "zen" {
            self.chrome_skin_before_zen = Some(self.chrome_skin.clone());
        } else {
            self.chrome_skin_before_zen = None;
        }
        self.chrome_skin = skin.to_owned();
        if skin != "deck" {
            self.deck_zen_open = false;
        }
        let _ = self.settings_store.set_skin(skin);
        self.relayout_chrome_host();
    }

    /// `deck-prev`/`deck-next`: circular step through `tab_strip` — used by
    /// the coverflow arrows of the "deck" chrome skin.
    fn deck_step(&mut self, delta: isize) {
        let n = self.tab_strip.tabs.len();
        if n == 0 {
            return;
        }
        let cur = self.tab_strip.active.min(n - 1);
        let next = (cur as isize + delta).rem_euclid(n as isize) as usize;
        self.switch_tab(next);
    }

    pub(crate) fn dispatch_chrome_action(
        &mut self,
        nid: NodeId,
        action: lumen_chrome::ChromeAction,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) {
        use lumen_chrome::ChromeAction;
        match action {
            ChromeAction::Reload if self.nav_start.is_some() => {
                // UX-LOADING: while a navigation is in flight the same
                // button is "Остановить".
                self.stop_loading();
            }
            ChromeAction::Reload => {
                // Mirrors `toolbar::ToolbarHit::Reload` — routed through the
                // UserInteraction task source rather than called directly
                // (HTML §8.1.4).
                let flag = Rc::clone(&self.pending_reload);
                self.runtime.handle().queue_task(
                    runtime::TaskSource::UserInteraction,
                    move || { flag.set(true); },
                );
            }
            ChromeAction::SecurityProceed => {
                self.proceed_cert_interstitial();
                self.request_redraw();
            }
            ChromeAction::SecurityBack => {
                self.cert_interstitial.close();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            ChromeAction::SecurityOtherBrowser => {
                // Экран остаётся открытым: передача одноразовая, а решение
                // «перейти» или «назад» пользователь принимает отдельно.
                if let Some(reason) = self.cert_interstitial.handoff_reason() {
                    let url = self.cert_interstitial.url.clone();
                    self.open_url_in_other_browser(&url, reason, false);
                }
            }
            ChromeAction::SecurityOtherBrowserAny => {
                // Цепочку без AIA другие браузеры достраивают сами: причина
                // «сайт не работает» ведёт в Edge/Chrome, а не в ГОСТ-браузер.
                if self.cert_interstitial.handoff_reason().is_some() {
                    let url = self.cert_interstitial.url.clone();
                    self.open_url_in_other_browser(&url, crate::external_browser::HandoffReason::Other, false);
                }
            }
            ChromeAction::SecurityTimeSettings => {
                // Экран остаётся открытым: после исправления часов пользователь
                // обновляет страницу сам.
                if self.cert_interstitial.cause.offers_time_settings() {
                    crate::cert_cause::open_time_settings();
                }
            }
            ChromeAction::OpenMediaInstall => {
                if let Some(uri) = self.media_bar.install_uri() {
                    crate::media_bar::open_install_uri(uri);
                } else if let Some(command) = self.media_bar.install_command() {
                    use lumen_core::ext::ClipboardProvider;
                    platform::clipboard::PlatformClipboard.write_text(command);
                }
            }
            ChromeAction::DismissMediaBar => self.media_bar.dismiss(),
            // PRISM-21: «Запустить вручную» plays the queued elements in the
            // page; «Скрыть» only closes the bar until the next navigation.
            ChromeAction::ResumeAutoplay => {
                self.autoplay_bar.resume();
                self.resume_blocked_autoplay();
                self.relayout_chrome_host();
            }
            ChromeAction::DismissAutoplayBar => {
                self.autoplay_bar.dismiss();
                self.relayout_chrome_host();
            }
            ChromeAction::HangWait => self.script_hang.wait(),
            ChromeAction::HangStop => {
                self.script_hang.stop();
            }
            ChromeAction::HangReload => {
                // Без остановки новая загрузка встала бы за зависшим скриптом.
                self.script_hang.stop();
                let flag = Rc::clone(&self.pending_reload);
                self.runtime.handle().queue_task(
                    runtime::TaskSource::UserInteraction,
                    move || { flag.set(true); },
                );
            }
            // HTTP-AUTH-LIVE-1: auth-диалог делит `#dialogBox` с page-диалогом —
            // ответ уходит тому, кто открыт (одновременно не бывают).
            ChromeAction::DialogOk => {
                if self.auth_dialog.is_some() {
                    self.answer_auth_dialog(true);
                } else if self.page_dialog.is_some() {
                    self.answer_page_dialog(true, event_loop);
                } else {
                    // MCP-STD-S7: consent — единственный оставшийся
                    // вариант `#dialogBox`; «Разрешить».
                    self.answer_consent_dialog(true);
                }
            }
            ChromeAction::DialogCancel => {
                if self.auth_dialog.is_some() {
                    self.answer_auth_dialog(false);
                } else if self.page_dialog.is_some() {
                    self.answer_page_dialog(false, event_loop);
                } else {
                    // MCP-STD-S7: «Отклонить».
                    self.answer_consent_dialog(false);
                }
            }
            ChromeAction::DialogFocusUser => self.focus_auth_field(crate::lumen::AuthField::Username),
            ChromeAction::DialogFocusPass => self.focus_auth_field(crate::lumen::AuthField::Password),
            ChromeAction::NewTab => self.open_new_tab_for_typing(),
            ChromeAction::ZoomReset => self.reset_page_zoom(),
            ChromeAction::SaveLogin
            | ChromeAction::NeverSaveLogin
            | ChromeAction::NextLogin
            | ChromeAction::UseGeneratedPassword
            | ChromeAction::DismissLogin => self.dispatch_login_action(action),
            ChromeAction::OpenCertViewer => {
                let cert = self.cert_info.clone();
                self.cert_panel.toggle(cert);
                // CC-10: see the matching comment on `ToggleShieldPopover`.
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleShieldPopover => {
                self.toggle_site_popover();
                // CC-9: `#permPopover`'s `.open` class is baked into
                // `chrome_layout` at `relayout_chrome_host` time, same gap
                // CC-7 found for `#omniInput` — without this the popover
                // wouldn't show until some other trigger relayouts chrome.
                self.relayout_chrome_host();
            }
            // UX-LAYOUT-FIX: «искать исходное» — отказ от переведённого запроса.
            ChromeAction::FindUseOriginal => {
                self.find.set_keep_original();
                self.request_redraw();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleFind => {
                if self.find.is_open() {
                    self.find.close();
                } else {
                    self.hint.close();
                    self.find.open();
                }
                self.relayout_chrome_host();
            }
            // CC-10b: `#rightSidebar` is a single tabbed panel in the design
            // (`.right-sidebar`/`.content-area` are flex siblings — opening
            // it really does push `#contentArea`, unlike the modal overlays
            // CC-9/CC-10 gated) — mutually exclusive with the AI tab so
            // `chrome_model_snapshot`'s `right_sidebar.tab` stays unambiguous.
            // `relayout_chrome()` keeps the legacy (flag-off) page-reflow
            // behavior; `relayout_chrome_host()` is the CC-7/9/10-class fix
            // this action was missing — `#rightSidebar`'s `.open` class is
            // baked into `chrome_layout` at relayout time, so without it the
            // panel wouldn't show until some other trigger relayouts chrome.
            ChromeAction::OpenWebSidebar => {
                self.ai_panel.visible = false;
                self.sidebar.toggle();
                self.relayout_chrome();
                self.relayout_chrome_host();
            }
            ChromeAction::OpenAiSidebar => {
                self.sidebar.visible = false;
                self.ai_panel.toggle();
                self.relayout_chrome();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleDownloads => {
                self.downloads.toggle_visible();
                self.relayout_chrome_host();
            }
            ChromeAction::DismissUpdate
            | ChromeAction::DownloadUpdate
            | ChromeAction::RestartToUpdate
            | ChromeAction::CheckForUpdates
            | ChromeAction::ToggleAutoUpdate => self.dispatch_update_action(action, event_loop),
            // BUG-408: shared by `#archiveToggleBtn`, `.nt-restore`, and
            // `#archivePanel`'s own close button (all three carry this same
            // action, mirroring how `toggle-downloads` closes its own panel).
            ChromeAction::ToggleArchive => {
                self.archive.toggle();
                self.relayout_chrome_host();
            }
            // BUG-408: `.arc-restore`/`.arc-dismiss` carry their own copy of
            // `data-archive-id` (mirrors `.tab-close`'s `data-tab-id`), so
            // `nid` is the button itself, not the row.
            ChromeAction::ArchiveRestore => {
                if let Some(id) = self.chrome_data_id(nid, "data-archive-id")
                    && let Some(entry) = self.archive.take(id as usize)
                {
                    if !entry.url.is_empty() {
                        self.navigate_to(PageSource::url(entry.url));
                    }
                    self.archive.close();
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::ArchiveDismiss => {
                if let Some(id) = self.chrome_data_id(nid, "data-archive-id") {
                    self.archive.take(id as usize);
                    self.relayout_chrome_host();
                }
            }
            // UX-TRANSLATE-4: toolbar button, same toggle as the palette entry.
            ChromeAction::TranslatePage => self.toggle_page_translation(),
            ChromeAction::OpenPrintDialog => {
                self.print_panel.toggle();
                // CC-10: see the matching comment on `ToggleShieldPopover`.
                self.relayout_chrome_host();
            }
            // BUG-420: `#printOrientationSelect` has exactly two `<option>`s
            // (Книжная/Альбомная) — a click anywhere on the closed select
            // just flips between them, mirroring `#printOverlay`'s lack of a
            // real dropdown-popover mechanism in the chrome host.
            ChromeAction::CyclePrintOrientation => {
                self.print_panel.orientation = match self.print_panel.orientation {
                    panels::print_panel::Orientation::Portrait => panels::print_panel::Orientation::Landscape,
                    panels::print_panel::Orientation::Landscape => panels::print_panel::Orientation::Portrait,
                };
                self.relayout_chrome_host();
            }
            ChromeAction::TogglePrintBackgrounds => {
                self.print_panel.print_backgrounds = !self.print_panel.print_backgrounds;
                self.relayout_chrome_host();
            }
            // BUG-420: the "Печать" footer button — was `close-modal` (did
            // nothing but dismiss the overlay). Runs the real PDF export
            // with `PrintPanel`'s current settings, mirroring
            // `handle_print_request`'s JS `window.print()` path.
            ChromeAction::PrintConfirm => {
                self.handle_print_confirm();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleDevtools => {
                self.devtools_console.toggle();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleNetwork => {
                self.network_panel.toggle();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleInspector => {
                self.dom_inspector.toggle();
                self.relayout_chrome_host();
            }
            ChromeAction::InspectorTabElements => {
                self.dom_inspector.switch_tab(devtools::inspector::InspectorTab::Elements);
                self.relayout_chrome_host();
            }
            ChromeAction::InspectorTabStyles => {
                self.dom_inspector.switch_tab(devtools::inspector::InspectorTab::Styles);
                self.relayout_chrome_host();
            }
            ChromeAction::InspectorTabComputed => {
                self.dom_inspector.switch_tab(devtools::inspector::InspectorTab::Computed);
                self.relayout_chrome_host();
            }
            ChromeAction::InspectorTabNetwork => {
                self.dom_inspector.switch_tab(devtools::inspector::InspectorTab::Network);
                self.relayout_chrome_host();
            }
            ChromeAction::ClearNetwork => {
                self.network_panel.clear_log();
                self.relayout_chrome_host();
            }
            ChromeAction::CloseNote => {
                self.note_viewer.close();
                self.relayout_chrome_host();
            }
            ChromeAction::TogglePrivacy => {
                self.privacy.toggle();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleReadLater => {
                self.read_later_panel.toggle();
                if self.read_later_panel.visible {
                    self.refresh_read_later();
                }
                self.relayout_chrome_host();
            }
            ChromeAction::ReadLaterOpen => {
                if let Some(id) = self.chrome_data_id(nid, "data-read-later-id")
                    && let Ok(Some(entry)) = self.read_later_store.get(id)
                {
                    // Offline HTML snapshot; opening marks the entry as read.
                    let html = String::from_utf8_lossy(&entry.html_snapshot).into_owned();
                    let base_url = entry.url.clone();
                    let _ = self.read_later_store.set_status(id, lumen_knowledge::ReadStatus::Read);
                    self.read_later_panel.visible = false;
                    self.navigate_to(PageSource::Snapshot { html, base_url });
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::ReadLaterDelete => {
                if let Some(id) = self.chrome_data_id(nid, "data-read-later-id") {
                    let _ = self.read_later_store.delete(id);
                    self.refresh_read_later();
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::ClearConsole => {
                self.devtools_console.clear();
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleProfileMenu => {
                self.profile_menu.toggle();
                if self.profile_menu.visible {
                    self.refresh_profile_menu_entries();
                }
                self.relayout_chrome_host();
            }
            // CC-10b: `data-view` picks the target. `#view-page`/`#view-history`/
            // `#view-bookmarks`/`#view-settings` are mutually exclusive
            // (`.view.active`, one at a time — `chrome_model_snapshot`'s
            // `content_view` derives from whichever legacy panel's `visible`
            // flag is set), so opening one closes the other two. Reuses the
            // exact legacy open/refresh calls the `Ctrl+H`/`Ctrl+Shift+O`/
            // `Ctrl+,` keyboard shortcuts already make, so behavior (data
            // load, draft flush on settings close) matches exactly.
            ChromeAction::ShowView => {
                let view = self
                    .chrome_doc
                    .as_ref()
                    .and_then(|(doc, _)| doc.get(nid).get_attr("data-view"))
                    .map(str::to_owned);
                if std::env::var_os("LUMEN_CHROME_CLICK_DEBUG").is_some() {
                    eprintln!("[chrome-action] ShowView nid={nid:?} view={view:?}");
                }
                match view.as_deref() {
                    Some("settings") => {
                        if self.settings_panel.visible {
                            self.close_settings_panel();
                        } else {
                            self.history_panel.visible = false;
                            self.bookmark_panel.visible = false;
                            self.knowledge_panel.visible = false;
                            self.open_settings_panel();
                        }
                    }
                    Some("history") => {
                        if !self.history_panel.visible {
                            if self.settings_panel.visible {
                                self.close_settings_panel();
                            }
                            self.bookmark_panel.visible = false;
                            self.knowledge_panel.visible = false;
                        }
                        self.history_panel.toggle();
                        if self.history_panel.visible {
                            self.refresh_history();
                        }
                    }
                    Some("bookmarks") => {
                        if !self.bookmark_panel.visible {
                            if self.settings_panel.visible {
                                self.close_settings_panel();
                            }
                            self.history_panel.visible = false;
                            self.knowledge_panel.visible = false;
                        }
                        self.bookmark_panel.toggle();
                        if self.bookmark_panel.visible {
                            self.refresh_bookmarks();
                        }
                    }
                    _ => {
                        // "page" or unrecognised: back to the active tab's page.
                        if self.settings_panel.visible {
                            self.close_settings_panel();
                        }
                        self.history_panel.visible = false;
                        self.bookmark_panel.visible = false;
                        self.knowledge_panel.visible = false;
                    }
                }
                self.relayout_chrome_host();
            }
            // BUG-422: `#view-history`/`#view-bookmarks` entry actions. Every
            // one of them resolves the clicked node through `data-hist-url`/
            // `data-bm-url`/`data-bm-folder` (stamped by `bind_history`/
            // `bind_bookmarks`, `crates/chrome/src/model.rs`) — the same
            // attribute-carries-the-context shape as `data-tab-id` above.
            //
            // Opening an entry also drops the view back to the page: the four
            // `#contentArea` views are mutually exclusive, so navigating while
            // `#view-history` is active would load the page behind a list that
            // stays on screen. Mirrors `ShowView`'s "page" arm.
            ChromeAction::OpenHistoryEntry => {
                if let Some(url) = self.chrome_data_attr(nid, "data-hist-url").filter(|u| !u.is_empty()) {
                    self.history_panel.visible = false;
                    self.navigate_to(PageSource::url(url));
                    self.relayout_chrome_host();
                }
            }
            // The design's per-row star. `Bookmarks::add` upserts on the URL,
            // so a repeat click is idempotent rather than a duplicate row.
            // Folder `""` = the tree root, matching what `BookmarkPanel`
            // treats as the unfiltered set.
            ChromeAction::BookmarkHistoryEntry => {
                if let Some(url) = self.chrome_data_attr(nid, "data-hist-url").filter(|u| !u.is_empty()) {
                    let title = self
                        .chrome_data_attr(nid, "data-hist-title")
                        .filter(|t| !t.is_empty())
                        .unwrap_or_else(|| url.clone());
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let _ = self.bookmarks.add(&url, &title, "", &[], "", now);
                    if self.bookmark_panel.visible {
                        self.refresh_bookmarks();
                    }
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::CopyHistoryEntry => {
                if let Some(url) = self.chrome_data_attr(nid, "data-hist-url").filter(|u| !u.is_empty()) {
                    use lumen_core::ext::ClipboardProvider;
                    platform::clipboard::PlatformClipboard.write_text(&url);
                }
            }
            ChromeAction::DeleteHistoryEntry => {
                if let Some(url) = self.chrome_data_attr(nid, "data-hist-url").filter(|u| !u.is_empty()) {
                    let _ = self.history_store.delete(&url);
                    self.refresh_history();
                    self.relayout_chrome_host();
                }
            }
            // `.hist-head`'s "Очистить" button. Wipes the store, not just the
            // panel's cached rows — `refresh_history` then re-reads it.
            ChromeAction::ClearHistory => {
                let _ = self.history_store.clear();
                let _ = self.history_fts.clear();
                // PERF-15: the site memory is keyed by visited page URLs —
                // history in all but name.
                crate::site_memory::forget_all();
                // COMPAT-SIG-01: журнал сигналов хранит те же сайты.
                self.forget_all_signals();
                self.refresh_history();
                self.relayout_chrome_host();
            }
            // PRISM-15: панель «Знания» — заметки, «читать позже», закладки и
            // история одним списком. Как и `ShowView`, открытие прячет
            // остальные виды (`#contentArea` показывает один).
            ChromeAction::ToggleKnowledge => {
                if self.knowledge_panel.visible {
                    self.knowledge_panel.visible = false;
                } else {
                    if self.settings_panel.visible {
                        self.close_settings_panel();
                    }
                    self.history_panel.visible = false;
                    self.bookmark_panel.visible = false;
                    self.knowledge_panel.visible = true;
                    self.refresh_knowledge();
                }
                self.relayout_chrome_host();
            }
            // Строка списка несёт адрес в `data-kn-url`; пустой адрес (заметка
            // на `file:`-странице) — открывать нечего.
            ChromeAction::OpenKnowledgeEntry => {
                if let Some(url) = self.chrome_data_attr(nid, "data-kn-url").filter(|u| !u.is_empty()) {
                    self.knowledge_panel.visible = false;
                    self.navigate_to(PageSource::url(url));
                    self.relayout_chrome_host();
                }
            }
            // «Экспорт заметок» — Markdown всех заметок в буфер обмена.
            ChromeAction::ExportNotes => {
                if self.notes_store.count().unwrap_or(0) > 0 {
                    use lumen_core::ext::ClipboardProvider;
                    platform::clipboard::PlatformClipboard.write_text(&self.notes_markdown());
                }
            }
            // «Заметка к фрагменту»: выделение берётся из страницы, адрес — из
            // адресной строки вкладки; пустое выделение — подсказка, а не пустая
            // заметка.
            ChromeAction::NoteFromSelection => {
                // `eval_js_completion` отдаёт строковую примитиву как есть;
                // `eval_js_value` завернул бы её в JSON ещё раз (`"\"…\""`) и
                // кавычки попали бы в текст заметки.
                let selection = route_query_js(self.engine_thread.as_ref(), self.js_ctx.as_ref(), |j| {
                    j.eval_js_completion("String(window.getSelection())")
                })
                .and_then(Result::ok)
                .flatten()
                .unwrap_or_default();
                let selection = selection.trim();
                if selection.is_empty() {
                    notification::show_os_notification("Заметки", "Сначала выделите текст на странице");
                } else {
                    let url = self.current_display_url().to_owned();
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    let _ = self.notes_store.add(&url, selection, "", "", now);
                    self.refresh_knowledge();
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::DeleteSavedLogin => {
                let origin = self.chrome_data_attr(nid, "data-login-origin").filter(|o| !o.is_empty());
                let user = self.chrome_data_attr(nid, "data-login-user");
                if let (Some(origin), Some(user), Some(store)) = (origin, user, password_store::global()) {
                    let _ = store.delete(&origin, &user);
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::DeleteAutofillEntry => {
                let origin = self.chrome_data_attr(nid, "data-af-origin").filter(|o| !o.is_empty());
                let field = self.chrome_data_attr(nid, "data-af-field").filter(|f| !f.is_empty());
                let value = self.chrome_data_attr(nid, "data-af-value");
                if let (Some(origin), Some(field), Some(value), Some(store)) =
                    (origin, field, value, autofill_store::global())
                {
                    let _ = store.delete(&origin, &field, &value);
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::RevokeSitePermission => {
                let origin = self.chrome_data_attr(nid, "data-perm-origin").filter(|o| !o.is_empty());
                let kind = self
                    .chrome_data_attr(nid, "data-perm-kind")
                    .and_then(|k| panels::permission_panel::PermissionKind::ALL.into_iter().find(|p| p.label() == k));
                if let (Some(origin), Some(kind)) = (origin, kind) {
                    self.permission.revoke(&origin, kind);
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::ToggleSpellcheck => {
                if let Some(dicts) = crate::assets::SPELL_DICTS.get() {
                    let enabled = dicts.prefs().enabled;
                    dicts.set_enabled(!enabled, &spellcheck::prefs_path());
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::ToggleSpellLanguage => {
                if let (Some(dicts), Some(lang)) =
                    (crate::assets::SPELL_DICTS.get(), self.chrome_data_attr(nid, "data-spell-lang"))
                {
                    let on = dicts.languages().into_iter().find(|(s, _)| *s == lang).is_some_and(|(_, on)| on);
                    dicts.set_language(&lang, !on, &spellcheck::prefs_path());
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::SetTranslateLanguage => {
                if let Some(lang) = self.chrome_data_attr(nid, "data-lang") {
                    let _ = self.settings_store.set_translate_language(&lang);
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::EditTranslateModel => {
                self.settings_panel.translate_model_draft = self.settings_store.translate_model();
                self.settings_panel.focused_input = Some(panels::settings_panel::SettingInput::TranslateModel);
                self.relayout_chrome_host();
            }
            ChromeAction::ClearSiteData => {
                let site = self
                    .chrome_data_attr(nid, "data-site")
                    .and_then(|s| lumen_storage::PartitionKey::parse(&s));
                if let Some(site) = site {
                    self.clear_site_data(&site);
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::DeleteSavedCard => {
                let last4 = self.chrome_data_attr(nid, "data-card-last4").filter(|l| !l.is_empty());
                if let (Some(last4), Some(store)) = (last4, password_store::global()) {
                    let _ = store.delete(card_store::ORIGIN, &last4);
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::ClearAutofill => {
                if let Some(store) = autofill_store::global() {
                    let _ = store.clear();
                }
                if let Some(store) = password_store::global() {
                    for card in card_store::saved_cards(store) {
                        let _ = store.delete(card_store::ORIGIN, &card.last4());
                    }
                }
                self.relayout_chrome_host();
            }
            ChromeAction::OpenBookmark => {
                if let Some(url) = self.chrome_data_attr(nid, "data-bm-url").filter(|u| !u.is_empty()) {
                    self.bookmark_panel.visible = false;
                    self.navigate_to(PageSource::url(url));
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::DeleteBookmark => {
                if let Some(url) = self.chrome_data_attr(nid, "data-bm-url").filter(|u| !u.is_empty()) {
                    let _ = self.bookmarks.delete(&url);
                    self.refresh_bookmarks();
                    self.relayout_chrome_host();
                }
            }
            // `data-bm-folder` is always present on a bound `.bm-folder` row —
            // `""` is the "Все закладки" row and means "no filter", so an
            // empty value is meaningful here (unlike the URL actions above).
            ChromeAction::SelectFolder => {
                if let Some(folder) = self.chrome_data_attr(nid, "data-bm-folder") {
                    self.bookmark_panel.selected_folder =
                        if folder.is_empty() { None } else { Some(folder) };
                    self.bookmark_panel.scroll_y = 0.0;
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::SelectTab => {
                if let Some(id) = self.chrome_data_id(nid, "data-tab-id")
                    && let Some(idx) = self.tab_strip.tabs.iter().position(|t| t.id == id as usize)
                {
                    self.switch_tab(idx);
                }
            }
            // Tree mode (`Ctrl+Shift+B`): the `.tab-arrow` of a parent row
            // folds/unfolds its subtree.
            ChromeAction::ToggleTabSubtree => {
                if let Some(id) = self.chrome_data_id(nid, "data-tab-id") {
                    let id = id as usize;
                    let expanding = self.tree_tabs.collapsed.contains(&id);
                    self.tree_tabs.toggle_collapsed(id);
                    if expanding {
                        // Purge stale collapse entries for tabs closed while
                        // their parent subtree was hidden.
                        let subtree = tabs::tree::subtree_ids(&self.tab_strip.tabs, id);
                        let valid: std::collections::HashSet<usize> =
                            self.tab_strip.tabs.iter().map(|t| t.id).collect();
                        self.tree_tabs.collapsed.retain(|c| valid.contains(c) || !subtree.contains(c));
                    }
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::CloseTab => {
                if let Some(id) = self.chrome_data_id(nid, "data-tab-id")
                    && let Some(idx) = self.tab_strip.tabs.iter().position(|t| t.id == id as usize)
                {
                    self.freeze_hbar_for_close(id as usize);
                    self.close_tab(idx, event_loop);
                }
            }
            // PRISM-17: заголовок группы в рейке — свернуть/развернуть её.
            ChromeAction::ToggleGroup => {
                if let Some(gid) = self.chrome_data_id(nid, "data-group-id") {
                    self.toggle_group_collapse(gid as usize);
                }
            }
            // PRISM-17: «закрепить» на строке вкладки.
            ChromeAction::TogglePin => {
                if let Some(id) = self.chrome_data_id(nid, "data-tab-id")
                    && let Some(idx) = self.tab_strip.tabs.iter().position(|t| t.id == id as usize)
                {
                    self.toggle_pin_at(idx);
                }
            }
            // PRISM-17: «меню» на строке вкладки — тот же список, что по
            // правому клику, якорем в точку нажатия.
            ChromeAction::OpenTabMenu => {
                if let Some(id) = self.chrome_data_id(nid, "data-tab-id")
                    && let Some(idx) = self.tab_strip.tabs.iter().position(|t| t.id == id as usize)
                {
                    let dpr = self
                        .renderer
                        .as_ref()
                        .map_or(1.0_f32, |r| r.scale_factor() as f32)
                        .max(1e-6);
                    let (x_css, y_css) = self
                        .cursor_position
                        .map(|p| ((p.x as f32) / dpr, (p.y as f32) / dpr))
                        .unwrap_or((0.0, 0.0));
                    let group = self.tab_strip.group_of(idx);
                    let pinned = self.tab_strip.is_pinned(idx);
                    let collapsed = group.is_some_and(|g| self.tab_strip.is_collapsed(g));
                    self.tab_preview_open = None;
                    self.tab_preview_pending = None;
                    self.tab_context_menu
                        .open_for(idx, pinned, group.is_some(), collapsed, x_css, y_css);
                    self.relayout_chrome_host();
                    self.request_redraw();
                }
            }
            ChromeAction::SelectWorkspace => {
                if let Some(id) = self.chrome_data_id(nid, "data-ws-id") {
                    // PRISM-9: a pending «Перенести в пространство…» takes
                    // this pick as the destination, not as a plain switch.
                    if let Some(tab_id) = self.tab_ws_move.take()
                        && let Some(idx) =
                            self.tab_strip.tabs.iter().position(|t| t.id == tab_id)
                    {
                        self.move_tab_to_workspace(idx, Some(id));
                    }
                    self.select_workspace(Some(id));
                }
            }
            ChromeAction::DeleteWorkspace => {
                // Never delete the last workspace — require at least one.
                if let Some(id) = self.chrome_data_id(nid, "data-ws-id")
                    && self.workspace_panel.workspaces.len() > 1
                {
                    // PRISM-4/9: a page loaded from a deleted space's own jar
                    // must not be served from cache once the jar is gone.
                    let isolated = self
                        .workspace_panel
                        .workspaces
                        .iter()
                        .any(|w| w.id == id && w.isolated);
                    let active_was_there = self
                        .tab_strip
                        .tabs
                        .get(self.tab_strip.active)
                        .is_some_and(|t| t.workspace == Some(id));
                    let _ = self.workspaces.delete(id);
                    // PRISM-9: its tabs survive as «без пространства» — a tab
                    // bound to a gone workspace would list nowhere.
                    for idx in 0..self.tab_strip.len() {
                        if self.tab_strip.tabs[idx].workspace == Some(id) {
                            self.tab_strip.set_tab_workspace(idx, None);
                        }
                    }
                    if isolated {
                        self.bfcache.clear();
                        self.parked_pages.clear();
                        if active_was_there
                            && !matches!(self.source, PageSource::Empty | PageSource::AboutBlank)
                        {
                            self.reload();
                        }
                        for snapshot in self.bg_tabs.values_mut() {
                            snapshot.bfcache.clear();
                            snapshot.parked_pages.clear();
                            snapshot.pending_reload.set(true);
                        }
                    }
                    self.refresh_workspaces();
                    // If the deleted workspace was active, switch to the first.
                    if self.workspace_panel.active_id == Some(id) {
                        let first_id = self.workspace_panel.workspaces.first().map(|w| w.id);
                        self.set_active_workspace(first_id);
                    }
                    // PRISM-5: показать группы нового активного пространства.
                    self.reload_workspace_groups();
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::AddWorkspace => self.add_workspace(),
            // PRISM-4: тумблер изоляции куков на чипе пространства.
            ChromeAction::ToggleWorkspaceIsolation => {
                if let Some(id) = self.chrome_data_id(nid, "data-ws-id") {
                    self.toggle_workspace_isolation(id);
                }
            }
            // PRISM-4: переименование через shell-диалог prompt.
            ChromeAction::RenameWorkspace => {
                if let Some(id) = self.chrome_data_id(nid, "data-ws-id") {
                    self.open_workspace_rename(id);
                }
            }
            ChromeAction::ToggleSidebar => {
                self.chrome_sidebar_collapsed = !self.chrome_sidebar_collapsed;
                self.relayout_chrome_host();
            }
            // PRISM-3: the account picker. `OpenTabAccounts` targets the tab
            // whose chip was clicked (the chip carries its own `data-tab-id`,
            // like `.tab-close`); every other action resolves the target back
            // from `acct_popover_tab`, so a picker stays pinned to its row.
            ChromeAction::OpenTabAccounts => {
                if let Some(id) = self.chrome_data_id(nid, "data-tab-id")
                    && let Ok(id) = usize::try_from(id)
                    && self.tab_strip.tabs.iter().any(|t| t.id == id)
                {
                    self.acct_popover_tab = Some(id);
                    self.acct_rename = None;
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::SelectAccount => {
                // No `data-acct-id` — the fixed «Обычная» row: the tab drops
                // the account (its partition data survives, PRISM-2). The id
                // is the account's record id, and the four built-in ids stand
                // for their own variants: «Personal» picked here is the very
                // `ContainerKind::Personal` a restored session gives — one
                // partition key, one jar — not a `Custom(1)` twin with a jar
                // of its own.
                let kind = tabs::containers::ContainerKind::from_record_id(
                    self.chrome_data_id(nid, "data-acct-id"),
                );
                let target = self.acct_popover_tab.and_then(|tab_id| {
                    self.tab_strip.tabs.iter().position(|t| t.id == tab_id)
                });
                if let Some(idx) = target {
                    // Reloads the active tab / flags background ones — the
                    // account change takes effect on the next load.
                    self.set_tab_container(idx, kind);
                }
                self.acct_popover_tab = None;
                self.acct_manage = false;
                self.acct_rename = None;
                self.relayout_chrome_host();
            }
            ChromeAction::AddAccount => {
                // Auto-named like `AddWorkspace` — the name is one rename
                // away (the picker's ✎ / palette command). Colours rotate
                // through the built-ins' accents.
                let customs = self
                    .accounts
                    .list()
                    .iter()
                    .filter(|r| r.id > SHOPPING_ACCOUNT_ID)
                    .count();
                let palette = ["#7B61FF", "#0066CC", "#1F9D55", "#C74634"];
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                match self.accounts.store().create(
                    &format!("Аккаунт {}", customs + 1),
                    palette[customs % palette.len()],
                    now,
                ) {
                    Ok(_) => self.accounts.reload(),
                    Err(e) => eprintln!("accounts: cannot create: {e}"),
                }
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleAcctManage => {
                self.acct_manage = !self.acct_manage;
                self.acct_rename = None;
                self.relayout_chrome_host();
            }
            ChromeAction::RenameAccount => {
                if let Some(id) = self.chrome_data_id(nid, "data-acct-id")
                    && let Some(name) = self.accounts.record(id).map(|r| r.name.clone())
                {
                    self.acct_rename = Some((id, name));
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::CommitAcctRename => {
                if let Some((id, name)) = self.acct_rename.take() {
                    let name = name.trim();
                    if !name.is_empty()
                        && let Err(e) = self.accounts.store().rename(id, name)
                    {
                        eprintln!("accounts: cannot rename {id}: {e}");
                    }
                    self.accounts.reload();
                }
                self.relayout_chrome_host();
            }
            ChromeAction::CancelAcctRename => {
                self.acct_rename = None;
                self.relayout_chrome_host();
            }
            ChromeAction::DeleteAccount => {
                // Built-ins carry reserved ids (PRISM-2) — their records can
                // be renamed but not deleted.
                if let Some(id) = self.chrome_data_id(nid, "data-acct-id")
                    && id > SHOPPING_ACCOUNT_ID
                {
                    if let Err(e) = self.accounts.store().delete(id) {
                        eprintln!("accounts: cannot delete {id}: {e}");
                    }
                    self.accounts.reload();
                    // The record is gone — strip the account from every tab
                    // that still carries it; `set_tab_container` reloads the
                    // active one and flags the background ones.
                    let carriers: Vec<usize> = self
                        .tab_strip
                        .tabs
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| {
                            t.container == tabs::containers::ContainerKind::Custom(id)
                        })
                        .map(|(i, _)| i)
                        .collect();
                    for idx in carriers {
                        self.set_tab_container(idx, tabs::containers::ContainerKind::None);
                    }
                    if matches!(self.acct_rename, Some((rid, _)) if rid == id) {
                        self.acct_rename = None;
                    }
                }
                self.relayout_chrome_host();
            }
            // CC-9: `#omniDropdown` rows carry `data-sugg-idx` (stamped by
            // `bind_dropdown`, mirroring `data-tab-id`) — resolve it back to
            // `AddressBarState::suggestions()[idx]` and commit exactly like
            // `AddressBarState::commit()`'s `selected_idx` branch would, just
            // without requiring keyboard navigation to have set that index
            // first.
            ChromeAction::OmniGo => {
                if let Some(idx) =
                    self.chrome_data_id(nid, "data-sugg-idx").and_then(|i| usize::try_from(i).ok())
                {
                    self.address_bar.commit_suggestion(idx);
                    if let Some(value) = self.address_bar.take_commit() {
                        self.handle_omnibox_commit(value);
                    }
                    self.relayout_chrome_host();
                }
            }
            // CC-9: resolves the clicked button's `.perm-row` ancestor back
            // to a `PermissionKind` by position (the asset's two static rows
            // are Camera then Microphone, `PermissionKind::ALL`'s first two —
            // see `Self::chrome_permission_kind_for_node`), then sets it
            // directly per `data-perm` ("allow"/"deny"). Unlike the legacy
            // panel's single cycle button, the design has two distinct
            // buttons with no "ask" control, so this sets state directly
            // rather than cycling.
            ChromeAction::SetPermission => {
                if let Some(kind) = self.chrome_permission_kind_for_node(nid)
                    && let Some(perm) = self
                        .chrome_doc
                        .as_ref()
                        .and_then(|(doc, _)| doc.get(nid).get_attr("data-perm"))
                {
                    let state = match perm {
                        "allow" => Some(panels::permission_panel::PermissionState::Allow),
                        "deny" => Some(panels::permission_panel::PermissionState::Deny),
                        _ => None,
                    };
                    if let Some(state) = state {
                        if kind == panels::permission_panel::PermissionKind::Popups
                            && state == panels::permission_panel::PermissionState::Allow
                        {
                            // The user answered the indicator: it has done its job.
                            let tab_id = self.tab_strip.tabs[self.tab_strip.active].id;
                            self.blocked_popups.remove(&tab_id);
                        }
                        let waited = self.permission.answer(kind, state);
                        if waited {
                            self.settle_page_permission(kind, state);
                        }
                        self.relayout_chrome_host();
                    }
                }
            }
            // CC-10: `#cpOverlay` itself carries this action (scrim click
            // closes the palette, mirroring the legacy modal's own
            // click-outside behavior) — `nid` doesn't need resolving further.
            ChromeAction::ClosePalette => {
                self.command_palette.close();
                self.relayout_chrome_host();
            }
            // CC-10: shared by `#certOverlay` and `#printOverlay` (root
            // scrim, `.modal-close`, and both footer buttons all carry this
            // same action) — which one to close is resolved by walking up
            // from `nid` to whichever modal ancestor it's inside.
            ChromeAction::CloseModal => match self.chrome_modal_ancestor(nid) {
                Some(ChromeModalKind::Cert) => {
                    self.cert_panel.close();
                    self.relayout_chrome_host();
                }
                Some(ChromeModalKind::Print) => {
                    self.print_panel.close();
                    self.relayout_chrome_host();
                }
                Some(ChromeModalKind::Shortcuts) => {
                    self.shortcuts_panel.close();
                    self.relayout_chrome_host();
                }
                Some(ChromeModalKind::Access) => self.close_a11y_panel(),
                None => {}
            },
            // CC-10b: `.set-nav .item`/`.set-section` both carry the same
            // slug on `data-section`/`data-set` — `bind_settings` matches
            // `ChromeSettingsModel::active_section` against either
            // attribute, so this only needs to store the clicked slug.
            // UX-CHROME-PANELS: click on a `.sc-row` starts a rebind of that row.
            ChromeAction::RebindShortcut => {
                let idx = self
                    .chrome_doc
                    .as_ref()
                    .and_then(|(doc, _)| doc.get(nid).get_attr("data-sc-index"))
                    .and_then(|v| v.parse::<usize>().ok());
                if let Some(idx) = idx.filter(|&i| i < self.shortcuts_panel.rows.len()) {
                    self.shortcuts_panel.rebinding = Some(idx);
                    self.relayout_chrome_host();
                }
            }
            // UX-CHROME-PANELS: `#accessOverlay` controls edit the draft;
            // it is persisted on close (`close_a11y_panel`).
            ChromeAction::AccessSetFont | ChromeAction::AccessSetCursor => {
                let value = self
                    .chrome_doc
                    .as_ref()
                    .and_then(|(doc, _)| doc.get(nid).get_attr("data-value").map(str::to_owned));
                match (action, value.as_deref()) {
                    (ChromeAction::AccessSetFont, Some(v)) => {
                        if let Ok(m) = v.parse::<f64>() {
                            self.a11y_panel.draft.font_size_multiplier = m;
                        }
                    }
                    (_, Some(v)) => {
                        use lumen_storage::CursorSize;
                        self.a11y_panel.draft.cursor_size = match v {
                            "large" => CursorSize::Large,
                            "extra" => CursorSize::ExtraLarge,
                            _ => CursorSize::Normal,
                        };
                    }
                    _ => {}
                }
                self.relayout_chrome_host();
            }
            ChromeAction::AccessToggleMotion => {
                self.a11y_panel.draft.reduced_motion = !self.a11y_panel.draft.reduced_motion;
                self.relayout_chrome_host();
            }
            ChromeAction::AccessToggleColors => {
                self.a11y_panel.draft.forced_colors = !self.a11y_panel.draft.forced_colors;
                self.relayout_chrome_host();
            }
            ChromeAction::SetSettingsSection => {
                if let Some(section) =
                    self.chrome_doc.as_ref().and_then(|(doc, _)| doc.get(nid).get_attr("data-section"))
                {
                    self.chrome_settings_section = section.to_owned();
                    self.relayout_chrome_host();
                }
            }
            // CC-10b: switches the active tab without closing the panel
            // (unlike `OpenAiSidebar`/`OpenWebSidebar`, which toggle
            // open/closed) — mirrors clicking a tab in an already-open
            // `#rightSidebar`.
            ChromeAction::SetSidebarTab => {
                if let Some(tab) =
                    self.chrome_doc.as_ref().and_then(|(doc, _)| doc.get(nid).get_attr("data-rs-tab"))
                {
                    match tab {
                        "ai" => {
                            self.ai_panel.visible = true;
                            self.sidebar.visible = false;
                        }
                        "web" => {
                            self.sidebar.visible = true;
                            self.ai_panel.visible = false;
                        }
                        _ => {}
                    }
                    self.relayout_chrome();
                    self.relayout_chrome_host();
                }
            }
            ChromeAction::CloseRightSidebar => {
                self.ai_panel.visible = false;
                self.sidebar.visible = false;
                self.relayout_chrome();
                self.relayout_chrome_host();
            }
            // BUG-421: of `#view-settings`'s six `.toggle`s, only these two
            // (Privacy → "Adblock & Fingerprinting") have a clean 1:1 backing
            // field on `SettingsPanel::draft` — they got their own
            // `data-action` in the design reference (`toggleShields`/
            // `toggleFingerprintMode`) instead of the shared `toggle-switch`,
            // so `nid` here is already the specific toggle and needs no
            // structural resolver. Persisted on close via
            // `close_settings_panel` → `settings_store.apply_snapshot`, same
            // as every other `draft` field.
            ChromeAction::ToggleShields => {
                self.settings_panel.toggle_shields();
                // BUG-411: the setting is the fallback every host without a
                // per-site exception uses, so a flip here has to reach the
                // live filter too — not just the draft that `close_settings_panel`
                // will persist.
                self.shields.set_default_enabled(self.settings_panel.draft.shields_enabled);
                self.sync_adblock_filter();
                self.relayout_chrome_host();
            }
            // BUG-411: the per-site switch restored into `#permPopover`. Unlike
            // `ToggleShields` above (the global setting) this keys off the
            // current host, and unlike the legacy panel's switch — which only
            // ever painted itself — it drives the real process-global filter.
            ChromeAction::ToggleSiteShields => {
                if !self.shields.toggle_current_site() {
                    self.note_site_protection_off();
                }
                self.sync_adblock_filter();
                self.relayout_chrome_host();
            }
            // COMPAT-PANEL-TAB-SHIELDS: разовый режим «без защит для этой
            // вкладки» — до следующей навигации вкладки (`start_streaming_load`
            // гасит его). Соседние вкладки остаются под фильтрацией.
            ChromeAction::TabShieldsOnce => {
                lumen_network::set_tab_shields_off(self.active_tab_id());
                self.relayout_chrome_host();
            }
            // COMPAT-NOPROXY: правило «этот сайт без прокси» — eTLD+1 текущей
            // страницы добавляется в персистентный список прямых соединений.
            ChromeAction::ToggleSiteNoProxy => {
                self.toggle_site_no_proxy();
                self.relayout_chrome_host();
            }
            // COMPAT-NOPROXY: пресеты «напрямую» (банки, Госуслуги,
            // маркетплейсы) — массовое добавление в тот же список.
            ChromeAction::NoProxyPresets => {
                self.add_no_proxy_presets();
                self.relayout_chrome_host();
            }
            // COMPAT-PACK-IND: кнопки строки «К сайту применено N исправлений».
            ChromeAction::CompatDetails => {
                self.shields.visible = false;
                self.permission.visible = false;
                self.show_compat_page();
            }
            // COMPAT-PANEL: ступени секции «Сайт работает не так?».
            ChromeAction::CompatNocache => self.fix_no_cache(),
            ChromeAction::CompatReset => self.fix_reset_ask(),
            ChromeAction::CompatResetConfirm => self.fix_reset_confirm(),
            ChromeAction::CompatResetCancel => self.fix_reset_cancel(),
            ChromeAction::CompatHandoff => self.fix_handoff(),
            ChromeAction::CompatReport => self.open_report_form(),
            ChromeAction::CompatChipOpen => self.help_chip_open(),
            ChromeAction::CompatChipDismiss => self.help_chip_dismiss(),
            ChromeAction::CompatWorkedYes => self.fix_answer(true),
            ChromeAction::CompatWorkedNo => self.fix_answer(false),
            ChromeAction::CompatDisableReload => {
                self.shields.visible = false;
                self.permission.visible = false;
                self.compat_disable_applied_and_reload();
            }
            ChromeAction::ToggleFingerprintMode => {
                self.settings_panel.toggle_fingerprint_mode();
                self.relayout_chrome_host();
            }
            // `#profileMenu`/`#profileMenuH`'s `.pm-item [data-profile]`
            // buttons: slug → id goes through `DEFAULT_PROFILES`' name, the
            // same lookup `ChromeModel::profile_slug` does in reverse just
            // above.
            ChromeAction::SetProfile => {
                if let Some(slug) = self
                    .chrome_doc
                    .as_ref()
                    .and_then(|(doc, _)| doc.get(nid).get_attr("data-profile"))
                    && let Some((name, ..)) =
                        panels::profile_menu::DEFAULT_PROFILES.iter().find(|(_, s, _)| *s == slug)
                    && let Some(id) =
                        self.profile_menu.entries.iter().find(|e| e.name == *name).map(|e| e.id)
                    && self.profiles.set_active(Some(id)).is_ok()
                {
                    self.profile_menu.set_active(Some(id));
                    self.profile_menu.visible = false;
                    // DS-16: Anonymous is ephemeral — mirrors the legacy
                    // overlay's own reset so switching via either site never
                    // carries a cookie over from a previous Anonymous run.
                    if self.active_profile_is_anonymous() {
                        self.reset_anonymous_cookie_jar();
                    }
                    self.sync_permission_store();
                    self.sync_profile_locale();
                    self.relayout_chrome_host();
                }
            }
            // Settings "Внешний вид" skin picker: `data-skin` carries the
            // target id; unknown ids are refused so a stale asset can't
            // persist a skin the CSS doesn't define. Switching is a pure
            // `body[data-skin]` attribute change + one chrome relayout.
            ChromeAction::SetSkin => {
                let skin = self
                    .chrome_doc
                    .as_ref()
                    .and_then(|(doc, _)| doc.get(nid).get_attr("data-skin"))
                    .map(str::to_owned);
                if let Some(skin) = skin {
                    self.apply_chrome_skin(&skin);
                }
            }
            // Zen-режим: кнопка в `.tb-right` тулбара. Вход запоминает текущий
            // скин (`apply_chrome_skin`), выход возвращает его; если zen был
            // включён через настройки (без памяти) — возвращается "default".
            ChromeAction::ToggleZen => {
                // Под скином "deck" луна — это deck-zen (прячем нижний dock),
                // а не переход на классический "zen"-скин: тот выглядел бы
                // как откат на старый дизайн. В остальных скинах — обычный
                // скин-своп с памятью предыдущего.
                if self.chrome_skin == "deck" {
                    self.deck_zen_open = !self.deck_zen_open;
                    self.relayout_chrome_host();
                } else {
                    let target = if self.chrome_skin == "zen" {
                        // Нет памяти о предыдущем скине (zen был включён через
                        // настройки и пережил рестарт) — возвращаемся к дефолту
                        // из settings, а не к «Стандарту».
                        self.chrome_skin_before_zen
                            .take()
                            .unwrap_or_else(|| lumen_storage::browser_settings::DEFAULT_SKIN.to_owned())
                    } else {
                        "zen".to_owned()
                    };
                    self.apply_chrome_skin(&target);
                }
            }
            // Deck skin: grid button in `.deck-top` toggles the coverflow
            // tab overview (`body[data-deck-cards]`); arrows step the
            // active tab circularly through `tab_strip`.
            ChromeAction::ToggleDeckCards => {
                self.deck_cards_open = !self.deck_cards_open;
                self.relayout_chrome_host();
            }
            ChromeAction::DeckPrev => self.deck_step(-1),
            ChromeAction::DeckNext => self.deck_step(1),
            // «Раскладка вкладок» в настройках: флип vertical/horizontal +
            // персист в settings.db.
            ChromeAction::ToggleLayout => {
                self.vertical_tabs.visible = !self.vertical_tabs.visible;
                let _ = self.settings_store.set_tab_layout(
                    if self.vertical_tabs.visible { "vertical" } else { "horizontal" },
                );
                self.relayout_chrome_host();
            }
            // CC-18: the "Фокус" button, the pill's exit button and
            // `KeyCommand::ToggleFocusMode` all flip `self.focus.active`;
            // the `.focus-timer` pill follows it via `bind_focus`.
            ChromeAction::ToggleFocusTimer => {
                self.focus.timer.toggle_pause();
                if self.focus.timer.running {
                    let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
                    self.focus.tick(now_ms);
                }
                self.relayout_chrome_host();
            }
            ChromeAction::ToggleFocus => {
                self.focus.toggle(panels::focus_panel::DEFAULT_POMODORO_MIN);
                if self.focus.active {
                    let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
                    self.focus.tick(now_ms);
                }
                self.relayout_chrome_host();
            }
            // PRISM-10: звезда в омнибоксе — то же, что Ctrl+D.
            ChromeAction::BookmarkCurrentPage => {
                self.bookmark_current_page();
                self.relayout_chrome_host();
            }
            // PRISM-10: «?» в строке статуса — панель горячих клавиш (Ctrl+Shift+/).
            ChromeAction::ToggleShortcuts => {
                self.shortcuts_panel.toggle();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            // PRISM-10: тумблер Vim в настройках — тот же путь, что Ctrl+Alt+V.
            ChromeAction::ToggleVim => self.set_vim_mode(self.vim_mode.is_none()),
            // PRISM-11: клик по «ЛУЧу» — инспектор этапов конвейера.
            ChromeAction::TogglePrismInspector => {
                self.prism_inspector_open = !self.prism_inspector_open;
                self.relayout_chrome_host();
            }
            // PRISM-13: «⚖» в линзе — карточка веса страницы.
            ChromeAction::TogglePageWeight => {
                self.prism_weight_open = !self.prism_weight_open;
                self.relayout_chrome_host();
            }
            // PRISM-18: «🌓» в линзе — ночной режим для origin открытой страницы,
            // запоминается в `settings.db` и применяется к открытой странице сразу.
            ChromeAction::ToggleNightMode => {
                self.toggle_night_mode();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            // PRISM-19: кнопки Peek-карточки ссылки — «Закрыть» и «Открыть».
            ChromeAction::CloseLinkPeek => self.close_link_peek(),
            ChromeAction::OpenLinkPeek => self.open_link_peek_target(),
            // PRISM-13: карточка веса — усыпить активную вкладку.
            // PRISM-17: то же действие на строке рейки несёт `data-tab-id` —
            // тогда оно усыпляет (или будит) именно эту вкладку.
            ChromeAction::SleepTab => {
                self.prism_weight_open = false;
                match self.chrome_data_id(nid, "data-tab-id").and_then(|id| {
                    self.tab_strip.tabs.iter().position(|t| t.id == id as usize)
                }) {
                    Some(idx) => self.sleep_or_wake_tab(idx),
                    None => {
                        self.sleep_active_tab();
                        self.relayout_chrome_host();
                        self.request_redraw();
                    }
                }
            }
            // PRISM-13: карточка веса — перезагрузка в обход кэша (Ctrl+F5).
            ChromeAction::ReloadNoCache => {
                self.prism_weight_open = false;
                let flag = Rc::clone(&self.pending_reload);
                self.runtime.handle().queue_task(
                    runtime::TaskSource::UserInteraction,
                    move || {
                        crate::config::request_hard_reload();
                        flag.set(true);
                    },
                );
                self.relayout_chrome_host();
            }
            // PRISM-14: «☰» в линзе — режим чтения (тот же путь, что F9).
            ChromeAction::ToggleReaderView => {
                self.toggle_reader_view();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            // PRISM-14: «♪» в линзе — чтение вслух с прерыванием повторным кликом.
            ChromeAction::ToggleReadAloud => self.toggle_read_aloud(),
            // PRISM-14: «📷» в линзе — снимок страницы: PNG на диск и просмотр в новой вкладке.
            ChromeAction::CapturePageShot => match self.render_page_to_png(true) {
                Ok(png) => {
                    let stamp_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_millis());
                    let dir = page_shot::screenshot_dir(&adblock::browser_data_dir());
                    match page_shot::save(&dir, &png, stamp_ms) {
                        Ok(path) => {
                            let html = page_shot::viewer_html(&png, &path);
                            // Base URL оригинала: вкладка-просмотр живёт с адресом страницы,
                            // как и режим чтения, — а картинка внутри data-URL.
                            let base_url = match self.current_display_url() {
                                "" => "about:blank".to_owned(),
                                url => url.to_owned(),
                            };
                            self.open_new_tab();
                            self.navigate_to(PageSource::Snapshot { html, base_url });
                        }
                        Err(e) => notification::show_os_notification(
                            "Снимок страницы",
                            &format!("не удалось сохранить: {e}"),
                        ),
                    }
                }
                Err(e) => notification::show_os_notification("Снимок страницы", &e),
            },
            // PRISM-8: строка cookie-баннеров — режим по кругу (отклонять → принимать → ничего).
            ChromeAction::CycleCookieBannerMode => {
                let mode = self.cookie_banner_mode.cycle();
                self.set_cookie_banner_mode(mode);
            }
            // BUG-426 reinvestigation (2026-08-01): these were filed
            // together as "sit in one empty branch" but each is a no-op for
            // its own, unrelated reason — none is a small wiring gap like
            // BUG-419/420/421 turned out to be.
            //
            // `ArchiveCard`: the two `.bm-card.readlater` demo cards
            // (`data-action="archive-card"`) live inside `#view-bookmarks`'s
            // `.bm-grid`, whose *entire* card list `bind_bookmarks`
            // (`crates/chrome/src/model.rs`) deletes and rebuilds from
            // `ChromeBookmarksModel::cards` on every relayout —
            // `remove_children_with_class(doc, grid, "bm-card")` matches by
            // class token, so it removes `.bm-card.readlater` too, and the
            // rebuilt cards never carry a `readlater`/`archive-card` variant
            // (no such concept in `ChromeBookmarkCardModel`). The action-
            // carrying markup is wiped before the first paint; this branch
            // is provably dead code, not merely low priority.
            //
            // `ToggleSwitch`: of `#view-settings`'s six `.toggle`s, the two
            // with a clean 1:1 backing field got their own `data-action` in
            // BUG-421 (`ToggleShields`/
            // `ToggleFingerprintMode`, handled above). The remaining four
            // ("Принудительный HTTPS", the two Extensions rows, and the QA
            // "Стабильные test-id" row) have no matching real-state field at
            // all — no force-HTTPS setting, no extensions/QA-flag store —
            // so a click still can't resolve to anything.
            ChromeAction::ArchiveCard | ChromeAction::ToggleSwitch => {}
        }
    }
}
