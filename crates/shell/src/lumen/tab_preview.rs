//! PRISM-16: the hover preview card over a sidebar tab row.
//!
//! The card is chrome DOM (`#prismTabPreview`, a floating panel — it hangs
//! over the page, right of the rail), but *when* it opens is shell state: the
//! row under the pointer, a delay, and leave/Esc closes. Display only — the
//! card takes no presses.

use crate::*;

/// Delay between the pointer settling on a row and the card appearing.
pub(crate) const TAB_PREVIEW_DELAY: std::time::Duration = std::time::Duration::from_millis(450);

impl Lumen {
    /// Tab id of the row under the chrome pointer, if it is inside `#sbTabs`.
    /// The horizontal strip's `.hbar-tab` carries the same `data-tab-id`, so
    /// the walk stops at the sidebar list: only rail rows get a preview.
    pub(crate) fn hovered_sidebar_tab(&self) -> Option<usize> {
        let (doc, _) = self.chrome_doc.as_ref()?;
        let list = doc.find_by_id(lumen_chrome::ids::SB_TABS)?;
        let mut cur = self.chrome_hovered_nid;
        while let Some(id) = cur {
            if id == list {
                return None;
            }
            if let Some(tab) = doc.get(id).get_attr("data-tab-id").and_then(|v| v.parse().ok()) {
                return Some(tab);
            }
            cur = doc.get(id).parent;
        }
        None
    }

    /// The card stays out of the way of a live tab drag, the tab context menu
    /// and every skin but «Призма» (the markup exists only there).
    fn tab_preview_blocked(&self) -> bool {
        self.chrome_skin != "prism" || self.tab_drag.is_some() || self.tab_context_menu.is_open()
    }

    /// Called on every chrome hover change (`CursorMoved`): arms, keeps or
    /// clears the preview. Closing relayouts (the card is chrome DOM); arming
    /// only records a deadline — `about_to_wait` wakes up for it.
    pub(crate) fn update_tab_preview(&mut self) {
        // Быстрый путь для указателя над страницей: сканировать документ
        // незачем, когда ни карточки, ни взведённого срока нет.
        if self.chrome_hovered_nid.is_none()
            && self.tab_preview_open.is_none()
            && self.tab_preview_pending.is_none()
        {
            return;
        }
        let hovered = if self.tab_preview_blocked() { None } else { self.hovered_sidebar_tab() };
        let current = self
            .tab_preview_open
            .map(|(id, _)| id)
            .or(self.tab_preview_pending.map(|(id, _)| id));
        if hovered == current {
            return;
        }
        self.tab_preview_pending = None;
        if self.tab_preview_open.take().is_some() {
            self.relayout_chrome_host();
            self.request_redraw();
        }
        if let Some(id) = hovered {
            self.tab_preview_pending = Some((id, std::time::Instant::now() + TAB_PREVIEW_DELAY));
        }
    }

    /// `about_to_wait`: opens the card once its deadline passed and the pointer
    /// is still on that row.
    pub(crate) fn promote_tab_preview(&mut self) {
        let Some((id, deadline)) = self.tab_preview_pending else { return };
        if std::time::Instant::now() < deadline {
            return;
        }
        self.tab_preview_pending = None;
        if self.tab_preview_blocked()
            || self.hovered_sidebar_tab() != Some(id)
            || !self.tab_strip.tabs.iter().any(|t| t.id == id)
        {
            return;
        }
        let Some(row_top) = self.sidebar_tab_top(id) else { return };
        self.tab_preview_open = Some((id, row_top.max(toolbar::CHROME_H + 6.0)));
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Closes the card without waiting for the pointer to move (Esc).
    pub(crate) fn close_tab_preview(&mut self) {
        self.tab_preview_pending = None;
        if self.tab_preview_open.take().is_some() {
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// Row box top for `tab_id` in the sidebar list.
    fn sidebar_tab_top(&self, tab_id: usize) -> Option<f32> {
        let (doc, _) = self.chrome_doc.as_ref()?;
        let (layout, _) = self.chrome_layout.as_ref()?;
        let list = doc.find_by_id(lumen_chrome::ids::SB_TABS)?;
        let row = doc.get(list).children.iter().copied().find(|&c| {
            doc.get(c).get_attr("data-tab-id").and_then(|v| v.parse::<usize>().ok()) == Some(tab_id)
        })?;
        lumen_layout::find_box_by_node(layout, row).map(|b| b.rect.y)
    }

    /// PRISM-16: the card's model for the current `#prismTabPreview` bind.
    pub(crate) fn tab_preview_model(&self) -> lumen_chrome::ChromeTabPreviewModel {
        let Some((id, top)) = self.tab_preview_open else { return Default::default() };
        let Some(tab) = self.tab_strip.tabs.iter().find(|t| t.id == id) else {
            return Default::default();
        };
        lumen_chrome::ChromeTabPreviewModel {
            open: true,
            title: tab.title.clone(),
            url: self.tab_address(id),
            meta: tab_preview_meta(
                tab.group_id.and_then(|g| self.tab_strip.group(g)).map(|g| g.label.as_str()),
                &self.tab_account(Some(tab)).name,
                tab.pinned,
                // Отчёта на одну вкладку в оболочке нет — есть только отчёт
                // окна (`automation_mem_report`); бриф разрешает не показывать
                // строку памяти, пока такого отчёта нет.
                None,
                self.tab_history_len(id),
            ),
            top,
        }
    }

    /// Address the tab shows (or would restore to) — empty for a tab that never
    /// loaded a page.
    fn tab_address(&self, id: usize) -> String {
        if self.tab_strip.tabs.get(self.tab_strip.active).is_some_and(|t| t.id == id) {
            return self.source.url_str().unwrap_or_default().to_owned();
        }
        if let Some(url) = self.lazy_tabs.get(&id) {
            return url.clone();
        }
        if let Some(meta) = self.hibernated_tabs.get(&id) {
            return meta.url.clone();
        }
        self.bg_tabs.get(&id).and_then(|s| s.source.url_str()).unwrap_or_default().to_owned()
    }

    /// Pages behind/forward of the tab's current one (current page included);
    /// `None` for a tab the shell keeps no page state for (lazy, hibernated).
    fn tab_history_len(&self, id: usize) -> Option<usize> {
        if self.tab_strip.tabs.get(self.tab_strip.active).is_some_and(|t| t.id == id) {
            return Some(self.nav_back.len() + self.nav_fwd.len() + 1);
        }
        self.bg_tabs.get(&id).map(|s| s.nav_back.len() + s.nav_fwd.len() + 1)
    }
}

/// PRISM-16: the card's single meta line — the mock's order
/// (group · account · pinned · memory · history), skipping what is missing.
pub(crate) fn tab_preview_meta(
    group: Option<&str>,
    account: &str,
    pinned: bool,
    memory: Option<&str>,
    history: Option<usize>,
) -> String {
    let mut parts = Vec::new();
    if let Some(group) = group {
        parts.push(format!("группа: {group}"));
    }
    parts.push(format!("аккаунт: {account}"));
    if pinned {
        parts.push("закреплена".to_owned());
    }
    if let Some(memory) = memory {
        parts.push(memory.to_owned());
    }
    if let Some(n) = history {
        parts.push(format!("{n} в истории"));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_names_group_account_pin_memory_and_history() {
        assert_eq!(
            tab_preview_meta(Some("Работа"), "Личный", true, Some("12 МБ"), Some(7)),
            "группа: Работа · аккаунт: Личный · закреплена · 12 МБ · 7 в истории"
        );
    }

    #[test]
    fn meta_skips_missing_group_memory_and_history_but_keeps_the_account() {
        assert_eq!(tab_preview_meta(None, "Обычная", false, None, None), "аккаунт: Обычная");
    }
}
