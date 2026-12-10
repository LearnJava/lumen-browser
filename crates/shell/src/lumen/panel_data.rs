//! Filling the browser's own data panels from storage: workspaces, the
//! profile menu, read-later, bookmarks and history, plus the write side of
//! bookmarking whatever page is open.
//!
//! Every method here is the same shape - query `lumen-storage` for the active
//! profile, turn rows into the panel widget's item type, ask for a redraw. The
//! active profile is what makes it shell state rather than storage: an
//! anonymous profile reads and writes a different cookie jar and a different
//! set of rows, and only `Lumen` knows which one is current.

use crate::*;

impl Lumen {
    /// Reload workspace list from SQLite storage into the panel cache.
    ///
    /// Call this after every `Workspaces::create`, `rename`, or `delete` so
    /// the panel renders up-to-date chips on the next redraw.
    pub(crate) fn refresh_workspaces(&mut self) {
        let entries = self
            .workspaces
            .list_all()
            .unwrap_or_default()
            .into_iter()
            .map(|w| {
                let accent = panels::workspace_panel::parse_ws_color(&w.color);
                panels::workspace_panel::WsEntry {
                    id: w.id,
                    name: w.name,
                    accent,
                    isolated: w.cookie_partition.is_some(),
                }
            })
            .collect();
        self.workspace_panel.set_workspaces(entries);
        // PRISM-9: a restored session may name a workspace that was deleted
        // in the meantime — fall back to «без пространства».
        if let Some(id) = self.workspace_panel.active_id
            && !self.workspace_panel.workspaces.iter().any(|w| w.id == id)
        {
            self.set_active_workspace(None);
        }
    }

    /// Новое пространство с автоименем (PRISM-7): общий путь кнопки «+» в
    /// полосе и команды палитры. Активная — сразу новая, групп у неё нет.
    pub(crate) fn add_workspace(&mut self) {
        let idx = self.workspace_panel.workspaces.len();
        let name = format!("Workspace {}", idx + 1);
        let color = panels::workspace_panel::default_color_for_index(idx);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        if let Ok(id) = self.workspaces.create(&name, color, "", None, now) {
            self.refresh_workspaces();
            self.set_active_workspace(Some(id));
            // PRISM-5: новое пространство — своих групп у него нет.
            self.reload_workspace_groups();
            self.relayout_chrome_host();
        }
    }

    /// Показать/скрыть полосу пространств. PRISM-9: скрытие снимает
    /// отложенный выбор «Перенести в пространство…» — иначе вкладка уехала бы
    /// при каком-то следующем, уже не связанном с переносом переключении.
    pub(crate) fn toggle_workspace_bar(&mut self) {
        self.workspace_panel.toggle();
        if !self.workspace_panel.visible {
            self.tab_ws_move = None;
        }
    }

    /// PRISM-9: выбор пространства переживает перезапуск, даже если вкладок в
    /// нём нет — пустое пространство тоже состояние окна. Ошибка записи не
    /// мешает работе: теряется только запоминание.
    pub(crate) fn set_active_workspace(&mut self, id: Option<i64>) {
        self.workspace_panel.set_active(id);
        if let Err(e) = self.settings_store.set_active_workspace(id) {
            eprintln!("workspaces: не удалось запомнить активное пространство: {e}");
        }
    }

    /// Открыть на старте то пространство, в котором браузер закрыли (PRISM-9):
    /// оно важнее пространства активной вкладки — так пустое пространство
    /// остаётся выбранным, а не подменяется чужим. Если такого пространства
    /// больше нет, остаётся выбор из сессии.
    pub(crate) fn restore_active_workspace(&mut self) {
        let Some(id) = self.settings_store.active_workspace() else {
            return;
        };
        if !self.workspace_panel.workspaces.iter().any(|w| w.id == id) {
            // Пространство удалили, пока браузер был закрыт.
            let _ = self.settings_store.set_active_workspace(None);
            return;
        }
        self.select_workspace(Some(id));
    }

    /// Переключить активное пространство (PRISM-9). Полоса показывает только
    /// вкладки выбранного пространства: если активная вкладка осталась в
    /// другом, фокус уходит на первую вкладку нового, а пустое пространство
    /// открывает вкладку — иначе полоса показала бы «0 вкл» над чужой
    /// страницей.
    pub(crate) fn select_workspace(&mut self, id: Option<i64>) {
        self.set_active_workspace(id);
        let order = self.tab_strip.visible_indices(id);
        if !order.contains(&self.tab_strip.active) {
            match order.first() {
                Some(&first) => self.switch_tab(first),
                None => {
                    self.open_new_tab();
                    let idx = self.tab_strip.active;
                    self.tab_strip.set_tab_workspace(idx, id);
                }
            }
        }
        // PRISM-5: в полосе видны только группы этого пространства.
        self.reload_workspace_groups();
        self.relayout_chrome_host();
    }

    /// Тумблер изоляции куков пространства (PRISM-4): `cookie_partition`
    /// в SQLite по id, флаг — в панель-кэш; партиция вкладок без аккаунта
    /// меняется, как при смене аккаунта (PRISM-1): активная вкладка
    /// перезагружается, фоновые — при следующем выборе.
    pub(crate) fn toggle_workspace_isolation(&mut self, id: i64) {
        let isolated = self
            .workspaces
            .get(id)
            .ok()
            .flatten()
            .is_some_and(|w| w.cookie_partition.is_some());
        let next = if isolated { None } else { Some(format!("ws-{id}")) };
        if self.workspaces.set_cookie_partition(id, next.as_deref()).is_err() {
            return;
        }
        self.refresh_workspaces();
        // Смена партиции действительна с загрузки: замороженные страницы
        // прошлой партиции сбрасываем, активную — грузим заново.
        self.bfcache.clear();
        self.parked_pages.clear();
        if !matches!(self.source, PageSource::Empty | PageSource::AboutBlank) {
            self.reload();
        }
        for snapshot in self.bg_tabs.values_mut() {
            snapshot.bfcache.clear();
            snapshot.parked_pages.clear();
            snapshot.pending_reload.set(true);
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Reload the profile list from `ProfileRegistry` into the dropdown's
    /// cache (DS-14). Cheap — the registry only ever holds a handful of
    /// rows — called each time the dropdown opens so it reflects any
    /// external edit to `profiles.db` between sessions.
    pub(crate) fn refresh_profile_menu_entries(&mut self) {
        let entries: Vec<panels::profile_menu::ProfileEntry> = self
            .profiles
            .list_all()
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(i, p)| panels::profile_menu::ProfileEntry {
                id: p.id,
                name: p.name.clone(),
                color: panels::profile_menu::color_for_profile(&p.name, i),
            })
            .collect();
        self.profile_menu.set_entries(entries);
    }

    /// `true` while the active profile is the seeded Anonymous profile
    /// (DS-16 ephemeral slice, ADR-020) — gates history writes, the
    /// history-panel banner, and which cookie jar navigation uses.
    pub(crate) fn active_profile_is_anonymous(&self) -> bool {
        self.profile_menu
            .active_entry()
            .is_some_and(|e| panels::profile_menu::is_anonymous(&e.name))
    }

    /// `true` while the active profile presents the shared crowd identity
    /// (`en-US` + UTC): the Anonymous and the Guest profile
    /// (COMPAT-PRIVACY-UNBREAK-PROFILE, [`panels::profile_menu::IdentityMode`]).
    pub(crate) fn active_profile_is_crowd(&self) -> bool {
        self.profile_menu.active_entry().is_some_and(|e| {
            panels::profile_menu::identity_mode(&e.name) == panels::profile_menu::IdentityMode::Crowd
        })
    }

    /// Cookie jar used for outgoing HTTP requests on the active tab (PRISM-1):
    /// the jar of the active tab's partition in the active profile's set. A tab
    /// without an account reads the shared jar — for every profile except
    /// Anonymous, which gets its own ephemeral set (DS-16) so its cookies never
    /// leak into — or persist past — any other profile's browsing; a tab with
    /// an account reads that account's own jar.
    pub(crate) fn active_cookie_jar(&self) -> Arc<lumen_storage::CookieJar> {
        self.cookie_jar_for(self.active_partition())
    }

    /// The jar of partition `partition` in the active profile's set: Anonymous
    /// reads its own ephemeral set, every other profile the regular one (ADR-020).
    pub(crate) fn cookie_jar_for(
        &self,
        partition: tabs::containers::TabPartition,
    ) -> Arc<lumen_storage::CookieJar> {
        if self.active_profile_is_anonymous() {
            self.anonymous_cookie_jars.get(partition)
        } else {
            self.cookie_jars.get(partition)
        }
    }

    /// The partition the active tab's state lives in (PRISM-1): its account,
    /// its workspace's own partition (PRISM-4 when the tab has no account), or
    /// shared.
    pub(crate) fn active_partition(&self) -> tabs::containers::TabPartition {
        self.tab_strip
            .tabs
            .get(self.tab_strip.active)
            .map_or(tabs::containers::TabPartition::Shared, |tab| {
                self.partition_of(tab.container, tab.workspace)
            })
    }

    /// The partition of tab `tab_id`; a tab the strip no longer holds is shared.
    pub(crate) fn partition_for_tab(&self, tab_id: usize) -> tabs::containers::TabPartition {
        self.tab_strip
            .tabs
            .iter()
            .find(|tab| tab.id == tab_id)
            .map_or(tabs::containers::TabPartition::Shared, |tab| {
                self.partition_of(tab.container, tab.workspace)
            })
    }

    /// PRISM-9: the partition of a tab of `workspace`, not of the *active*
    /// one — a tab reads the same jar whether or not its workspace is on
    /// screen. An unbound tab follows the active workspace (PRISM-4): it is
    /// shown in every space, so it lives in the one being worked in.
    pub(crate) fn partition_of(
        &self,
        container: tabs::containers::ContainerKind,
        workspace: Option<i64>,
    ) -> tabs::containers::TabPartition {
        let isolated = self.isolated_workspace_of(workspace.or(self.workspace_panel.active_id));
        tabs::containers::TabPartition::resolve(container, isolated)
    }

    /// `workspace`'s id when its cookie isolation is on (PRISM-4), else
    /// `None` — no workspace or the isolation toggle is off.
    fn isolated_workspace_of(&self, workspace: Option<i64>) -> Option<i64> {
        let id = workspace?;
        self.workspace_panel
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .filter(|w| w.isolated)?;
        Some(id)
    }

    /// UX-PARTITION: удалить все данные `site` из хранилищ профиля и
    /// из памяти вкладок (localStorage/sessionStorage, решения разрешений).
    /// Затрагивает каждую партицию: общую и все открытые аккаунты (PRISM-1).
    pub(crate) fn clear_site_data(&mut self, site: &lumen_storage::PartitionKey) {
        // Storage keys carry the account's key after the origin (PRISM-1);
        // a site match runs on the origin part alone.
        let hit = |key: &str| site.matches(tabs::containers::storage_key_origin(key));
        self.ls_storage.retain(|origin, _| !hit(origin));
        self.ss_storage.retain(|origin, _| !hit(origin));
        self.permission.forget_site(site);
        self.forget_site_signals(site);
        // Service Worker workers live in a store per partition: the window's
        // shared one plus one per account opened so far.
        let sw_stores = crate::resource_base::sw_fetch_interceptors()
            .map(|sw| sw.all_workers())
            .unwrap_or_default();
        for workers in sw_stores {
            if let Ok(mut workers) = workers.lock() {
                workers.retain(|(origin, _scope), _| !site.matches(origin));
            }
        }
        let bfcache_removed = self.bfcache.clear_site(site)
            + self.bg_tabs.values_mut().map(|t| t.bfcache.clear_site(site)).sum::<usize>();
        let sw_snapshots = self
            .sw_backend
            .lock()
            .map_err(|e| e.to_string())
            .and_then(|mut b| b.clear_matching(&|o| hit(o)).map_err(|e| e.to_string()));
        let jar = self.active_cookie_jar();
        let targets = lumen_storage::SiteDataTargets {
            cookies: Some(&*jar),
            permissions: Some(&*self.permissions_disk_store),
            cache_storage: Some(&*self.cache_store),
            service_workers: Some(&*self.sw_registry),
            notifications: Some(&*self.notifications_store),
            site_engagement: Some(&*self.site_engagement),
            csp_policies: Some(&*self.csp_policies),
            referrer_policies: Some(&*self.referrer_policies),
            permissions_policies: Some(&*self.permissions_policies),
            web_manifests: Some(&*self.web_manifests),
            autofill: crate::autofill_store::global(),
            idb_dir: self.idb_dir.as_deref(),
            ..lumen_storage::SiteDataTargets::default()
        };
        let mut report = lumen_storage::clear_site_data(site, &targets);
        // PRISM-1: every account's jar, in both profile sets, is the site's
        // cookie store too; so is every account's IndexedDB directory
        // (`<idb>/<partition key>/`).
        let mut seen_jars: Vec<Arc<lumen_storage::CookieJar>> = vec![Arc::clone(&jar)];
        for other in self
            .cookie_jars
            .all()
            .into_iter()
            .chain(self.anonymous_cookie_jars.all())
        {
            if seen_jars.iter().any(|seen| Arc::ptr_eq(seen, &other)) {
                continue;
            }
            seen_jars.push(Arc::clone(&other));
            match other.clear_site(site) {
                Ok(n) => report.removed.push(("cookies", n)),
                Err(e) => report.failed.push(("cookies", e.to_string())),
            }
        }
        if let Some(idb_dir) = self.idb_dir.as_deref() {
            for part_dir in account_idb_dirs(idb_dir) {
                let part = lumen_storage::clear_site_data(
                    site,
                    &lumen_storage::SiteDataTargets {
                        idb_dir: Some(&part_dir),
                        ..lumen_storage::SiteDataTargets::default()
                    },
                );
                report.removed.extend(part.removed);
                report.failed.extend(part.failed);
            }
        }
        report.removed.push(("http_cache", crate::config::clear_http_cache_site(site)));
        report.removed.push(("bfcache", bfcache_removed));
        match sw_snapshots {
            Ok(n) => report.removed.push(("sw_snapshots", n)),
            Err(e) => report.failed.push(("sw_snapshots", e)),
        }
        match self.push_store.clear_site(site) {
            Ok(n) => report.removed.push(("push_subscriptions", n)),
            Err(e) => report.failed.push(("push_subscriptions", e.to_string())),
        }
        match lumen_storage::clear_hsts_shared_site(site) {
            Ok(n) => report.removed.push(("hsts", n)),
            Err(e) => report.failed.push(("hsts", e.to_string())),
        }
        eprintln!(
            "clear_site_data {}: удалено {} записей, ошибок {}",
            site.site(),
            report.total(),
            report.failed.len()
        );
        for (store, err) in &report.failed {
            eprintln!("clear_site_data {store}: {err}");
        }
    }

    pub(crate) fn refresh_read_later(&mut self) {
        let mut entries = self
            .read_later_store
            .list_by_status(lumen_knowledge::ReadStatus::Unread, 50)
            .unwrap_or_default();
        entries.extend(
            self.read_later_store
                .list_by_status(lumen_knowledge::ReadStatus::Read, 50)
                .unwrap_or_default(),
        );
        self.read_later_panel.refresh(entries);
        if self.read_later_panel.visible {
            self.relayout_chrome_host();
        }
    }

    pub(crate) fn refresh_bookmarks(&mut self) {
        let entries = self
            .bookmarks
            .list_all()
            .unwrap_or_default()
            .into_iter()
            .map(|b| panels::bookmark_panel::BmEntry {
                id: b.id,
                url: b.url,
                title: b.title,
                folder: b.folder,
            })
            .collect();
        self.bookmark_panel.set_data(entries);
    }

    /// Reload the history panel data from `history_store`.
    ///
    /// When `history_panel.query` is non-empty, uses `HistoryFts::search` for
    /// full-text matching. Otherwise falls back to `History::recent(50)`.
    pub(crate) fn refresh_history(&mut self) {
        let query = self.history_panel.query.trim().to_owned();
        let items: Vec<panels::history_panel::HistoryItem> = if query.is_empty() {
            self.history_store
                .recent(50)
                .unwrap_or_default()
                .into_iter()
                .map(|e| panels::history_panel::HistoryItem {
                    id: e.id,
                    url: e.url,
                    title: e.title,
                    visit_date: e.visit_date,
                    visit_count: e.visit_count,
                })
                .collect()
        } else {
            self.history_fts
                .search(&query, 50)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
                .map(|(i, hit)| panels::history_panel::HistoryItem {
                    id: i as i64 + 1,
                    url: hit.url,
                    title: hit.title,
                    visit_date: 0,
                    visit_count: 1,
                })
                .collect()
        };
        self.history_panel.set_items(items);
    }

    /// PRISM-15: четыре раздела панели «Знания» — заметки, «читать позже»,
    /// закладки и история — каждый из своего хранилища, по одному списку.
    pub(crate) fn refresh_knowledge(&mut self) {
        use panels::knowledge_panel::KnowledgeRow;
        const PER_SOURCE: i64 = 20;
        let mut rows = Vec::new();

        let notes = self.notes_store.recent(PER_SOURCE).unwrap_or_default();
        rows.push(KnowledgeRow::Group(format!("Заметки ({})", notes.len())));
        rows.extend(notes.into_iter().map(|n| {
            let title = if !n.comment.trim().is_empty() { n.comment } else { n.selection };
            KnowledgeRow::Entry {
                title: first_line(&title),
                subtitle: if n.url.is_empty() { "без адреса".to_owned() } else { n.url.clone() },
                url: n.url,
            }
        }));

        let mut later = self
            .read_later_store
            .list_by_status(lumen_knowledge::ReadStatus::Unread, PER_SOURCE)
            .unwrap_or_default();
        rows.push(KnowledgeRow::Group(format!("Читать позже ({})", later.len())));
        rows.extend(later.drain(..).map(|e| KnowledgeRow::Entry {
            title: if e.title.is_empty() { e.url.clone() } else { e.title },
            subtitle: e.url.clone(),
            url: e.url,
        }));

        let bookmarks = self.bookmarks.list_all().unwrap_or_default();
        rows.push(KnowledgeRow::Group(format!("Закладки ({})", bookmarks.len())));
        rows.extend(bookmarks.into_iter().map(|b| KnowledgeRow::Entry {
            title: if b.title.is_empty() { b.url.clone() } else { b.title },
            subtitle: b.url.clone(),
            url: b.url,
        }));

        let history = self.history_store.recent(PER_SOURCE).unwrap_or_default();
        rows.push(KnowledgeRow::Group(format!("История ({})", history.len())));
        rows.extend(history.into_iter().map(|e| KnowledgeRow::Entry {
            title: if e.title.is_empty() { e.url.clone() } else { e.title },
            subtitle: e.url.clone(),
            url: e.url,
        }));

        self.knowledge_panel.set_rows(rows);
    }

    /// PRISM-15: все заметки в Markdown — для копирования в буфер.
    pub(crate) fn notes_markdown(&self) -> String {
        let notes = self.notes_store.recent(1000).unwrap_or_default();
        let mut out = String::from("# Заметки Lumen\n");
        for n in notes {
            out.push_str(&format!(
                "\n## {}\n\n{}\n",
                if n.url.is_empty() { "без адреса" } else { &n.url },
                if n.selection.trim().is_empty() { "—" } else { n.selection.trim() }
            ));
            if !n.comment.trim().is_empty() {
                out.push_str(&format!("\n{}\n", n.comment.trim()));
            }
        }
        out
    }

    /// Add the current page to bookmarks (Ctrl+D).
    ///
    /// No-op when the current page has no URL (e.g. blank tab). The active tab
    /// title is used when available, otherwise the URL stands in as the title.
    ///
    /// Also populates the AI summary/embedding (§12.8, Step 6) via
    /// [`Self::ai_backend`]: with the default [`lumen_core::NullAiBackend`]
    /// `summarise`/`embed` return empty, so `set_semantic` is simply skipped —
    /// no `feature = "ai"` gate needed here.
    /// UX-IMPORT: запустить фоновый перенос закладок/истории/паролей из
    /// найденных профилей Chrome/Edge/Firefox (`import_manager.rs`) и
    /// открыть менеджер закладок сразу — с тем, что уже есть; импортированное
    /// появится по завершении (`Self::import_manager.poll`, вызывается из
    /// `about_to_wait`, которое же показывает итог OS-уведомлением).
    pub(crate) fn import_browser_data(&mut self) {
        self.import_manager.start();
        self.bookmark_panel.visible = true;
        self.refresh_bookmarks();
    }

    pub(crate) fn bookmark_current_page(&mut self) {
        let url = self.current_display_url().to_owned();
        if url.is_empty() {
            return;
        };
        let title = self
            .tab_strip
            .tabs
            .get(self.tab_strip.active)
            .map(|t| t.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| url.clone());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let _ = self.bookmarks.add(&url, &title, "", &[], "", now);
        let summary = self.ai_backend.summarise(&self.current_page_text());
        if !summary.is_empty() {
            let embedding = self.ai_backend.embed(&summary);
            let embedding_bytes = (!embedding.is_empty())
                .then(|| lumen_storage::bookmarks::embedding_to_bytes(&embedding));
            let _ = self
                .bookmarks
                .set_semantic(&url, Some(&summary), embedding_bytes.as_deref());
        }
        if self.bookmark_panel.visible {
            self.refresh_bookmarks();
        }
    }
}

/// Первая строка текста, обрезанная до 80 символов — заголовок строки списка
/// «Знаний» (заметка — это абзац выделенного текста, в строку он не влезает).
fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        out.push('…');
    }
    out
}
