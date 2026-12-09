//! The command palette: assembling the item list from what the browser can do
//! right now, filtering it as the user types, and executing the chosen entry.
//!
//! The widget and its layout are `crate::panels::command_palette`; the reason
//! the list is built here is that almost every item is a `Lumen` method call,
//! so both halves - what to offer and what to run - need the same state.

use crate::*;

impl Lumen {
    /// Rebuild the command-palette item list: curated commands, every bookmark,
    /// and — when the query is non-empty — matching history pages (FTS).
    ///
    /// History depends on the query (the FTS index has no "list all"), so this
    /// is called both on open and on every query edit. Commands and bookmarks
    /// are query-independent; the palette's own fuzzy filter ranks the union.
    pub(crate) fn refresh_palette_items(&mut self) {
        use panels::command_palette::{PaletteAction, PaletteItem};

        let mut items: Vec<PaletteItem> =
            PaletteAction::all().iter().copied().map(PaletteItem::command).collect();

        // Bookmarks (query-independent — fuzzy-filtered in the palette).
        for b in self.bookmarks.list_all().unwrap_or_default() {
            items.push(PaletteItem::bookmark(b.title, b.url));
        }

        // History: FTS needs a query, so only add hits once the user types.
        let query = self.command_palette.query.trim().to_owned();
        if !query.is_empty()
            && let Ok(hits) = self.history_fts.search(&query, 12)
        {
            for hit in hits {
                items.push(PaletteItem::history(hit.title, hit.url));
            }
        }

        self.command_palette.set_items(items);
    }

    /// Handle a key while the command palette modal is open.
    ///
    /// Always returns `true` (the modal swallows every key). `Esc` closes,
    /// `Enter` activates the selected item, `↑/↓` move the selection,
    /// `Backspace` edits the query, and printable characters extend it. Editing
    /// the query refreshes history results.
    pub(crate) fn handle_palette_key(
        &mut self,
        code: KeyCode,
        key_event: &KeyEvent,
        event_loop: &MainHandle<'_>,
    ) -> bool {
        match code {
            KeyCode::Escape if !key_event.repeat => {
                self.command_palette.close();
                self.request_redraw();
            }
            KeyCode::ArrowDown if !key_event.repeat => {
                self.command_palette.select_next();
                self.request_redraw();
            }
            KeyCode::ArrowUp if !key_event.repeat => {
                self.command_palette.select_prev();
                self.request_redraw();
            }
            KeyCode::Enter if !key_event.repeat => {
                if let Some(item) = self.command_palette.selected_item().cloned() {
                    self.command_palette.close();
                    self.activate_palette(&item, event_loop);
                }
                self.request_redraw();
            }
            KeyCode::Backspace => {
                self.command_palette.backspace();
                self.refresh_palette_items();
                self.request_redraw();
            }
            _ => {
                // Ignore modified keys other than the toggle (handled globally).
                if self.modifiers.control_key() || self.modifiers.super_key() {
                    return false;
                }
                if let Some(text) = key_event.text.as_ref()
                    && !text.is_empty()
                    && !text.chars().any(char::is_control)
                {
                    self.command_palette.append(text);
                    self.refresh_palette_items();
                    self.request_redraw();
                }
            }
        }
        true
    }

    /// Execute the action behind a selected palette item: run the command, or
    /// navigate to the bookmark / history URL.
    pub(crate) fn activate_palette(
        &mut self,
        item: &panels::command_palette::PaletteItem,
        event_loop: &MainHandle<'_>,
    ) {
        use panels::command_palette::{PaletteAction, PaletteKind};
        match &item.kind {
            PaletteKind::Bookmark | PaletteKind::History => {
                if !item.url.is_empty() {
                    self.navigate_to(PageSource::from_arg(Some(&item.url)));
                }
            }
            PaletteKind::Command(action) => match action {
                PaletteAction::NewTab => self.open_new_tab(),
                PaletteAction::CloseTab => {
                    let idx = self.tab_strip.active;
                    self.close_tab(idx, event_loop);
                }
                PaletteAction::Reload => {
                    self.note_user_reload();
                    self.reload();
                }
                PaletteAction::HardReload => {
                    crate::config::request_hard_reload();
                    self.note_user_reload();
                    self.reload();
                }
                PaletteAction::NavigateBack => self.navigate_back(),
                PaletteAction::NavigateForward => self.navigate_forward(),
                PaletteAction::FindOnPage => {
                    self.hint.close();
                    self.find.open();
                }
                PaletteAction::OpenAddressBar => {
                    self.hint.close();
                    let current = self.current_display_url().to_owned();
                    self.address_bar.open(&current);
                    // CC-7: see the comment on the matching call in
                    // `Self::handle_address_bar_key`.
                    self.relayout_chrome_host();
                }
                PaletteAction::ToggleBookmarks => {
                    self.bookmark_panel.toggle();
                    if self.bookmark_panel.visible {
                        self.refresh_bookmarks();
                    }
                }
                PaletteAction::BookmarkCurrentPage => self.bookmark_current_page(),
                PaletteAction::ImportBrowserData => self.import_browser_data(),
                PaletteAction::TranslatePage => self.toggle_page_translation(),
                PaletteAction::ToggleVerticalTabs => {
                    self.vertical_tabs.toggle();
                    self.persist_tab_layout();
                    // ADR-016 M2.2b: async-safe chrome-inset relayout, plus the
                    // chrome-host rebuild for `body[data-layout]` (page-only
                    // pass leaves the sidebar stale; same shape as the
                    // keyboard toggle and `ToggleWorkspaces`).
                    self.relayout_chrome();
                    self.relayout_chrome_host();
                }
                PaletteAction::ToggleDevConsole => {
                    self.devtools_console.toggle();
                    self.relayout_chrome_host();
                }
                PaletteAction::ToggleShields => self.toggle_site_popover(),
                PaletteAction::OpenInOtherBrowser(reason) => self.open_in_other_browser(*reason, false),
                PaletteAction::RememberOtherBrowser(reason) => self.open_in_other_browser(*reason, true),
                PaletteAction::ShowHandoffSites => self.show_handoff_sites(),
                PaletteAction::ReportSiteProblem => self.open_report_form(),
                // PRISM-3: the picker opens on the active tab's row.
                PaletteAction::SelectTabAccount => {
                    if let Some(t) = self.tab_strip.tabs.get(self.tab_strip.active) {
                        self.acct_popover_tab = Some(t.id);
                        self.acct_rename = None;
                    }
                    self.relayout_chrome_host();
                }
                PaletteAction::ToggleVimMode => {
                    let on = self.vim_mode.is_none();
                    self.set_vim_mode(on);
                }
                // PRISM-7: полоса пространств — тот же путь, что у Ctrl+Shift+W.
                PaletteAction::ToggleWorkspaces => {
                    self.toggle_workspace_bar();
                    self.relayout_chrome();
                    self.relayout_chrome_host();
                }
                PaletteAction::NewWorkspace => self.add_workspace(),
                // PRISM-7: у активной вкладки есть группа — открываем её
                // переименование (тот же shell-диалог, что у чипа группы).
                PaletteAction::RenameTabGroup => {
                    if let Some(gid) = self.tab_strip.tabs.get(self.tab_strip.active).and_then(|t| t.group_id) {
                        self.open_group_rename(gid);
                    }
                }
                // PRISM-7: макетный фокус «0 UI» — существующий focus mode
                // (Ctrl+Shift+F): хром скрыт, страница на всё окно, Esc — выход.
                PaletteAction::ToggleFocusMode => {
                    self.focus.toggle(panels::focus_panel::DEFAULT_POMODORO_MIN);
                    if self.focus.active {
                        let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
                        self.focus.tick(now_ms);
                    }
                    self.relayout_chrome_host();
                }
                // PRISM-11: «Спектр: полный ряд» — шесть ячеек этапов в «ЛУЧе»,
                // выбор переживает перезапуск.
                PaletteAction::ToggleSpectrumFull => {
                    self.prism_spectrum_full = !self.prism_spectrum_full;
                    if let Err(e) =
                        self.settings_store.set_prism_spectrum_full(self.prism_spectrum_full)
                    {
                        eprintln!("PRISM-11: prism_spectrum_full не сохранён: {e}");
                    }
                    self.relayout_chrome_host();
                }
            },
        }
        self.request_redraw();
    }
}
