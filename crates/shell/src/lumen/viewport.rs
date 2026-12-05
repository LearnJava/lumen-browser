//! The handful of one-line answers the rest of the shell asks `Lumen` for:
//! ask the OS window for a frame, what URL the address bar is showing, what
//! colour space to render into, and how many CSS pixels of viewport the page
//! actually gets.
//!
//! The viewport figures are not `window.inner_size()` divided by the scale
//! factor - every piece of chrome that eats vertical space (the tab strip, a
//! docked sidebar, the find bar) and the page zoom are folded in here, which
//! is why layout, paint, scrolling and the automation surfaces all read the
//! page's size through these four methods rather than computing it again.

use crate::*;

impl Lumen {
    pub(crate) fn request_redraw(&self) {
        if let Some(w) = self.window.as_ref() {
            w.request_redraw();
        }
    }

    /// Returns the URL to display in the address bar and use for history / bookmarks.
    ///
    /// When `history.pushState` / `history.replaceState` has updated the virtual
    /// URL without a page load, `display_url` overrides the real `source` URL.
    pub(crate) fn current_display_url(&self) -> &str {
        self.display_url
            .as_deref()
            .or_else(|| self.source.url_str())
            .unwrap_or("")
    }

    /// BUG-1156: the `Referer` a page-initiated top-level navigation to
    /// `target` carries — the current document's URL filtered by its referrer
    /// policy (header + `<meta name=referrer>`), overridden by the initiating
    /// element's `referrerpolicy` attribute; `rel=noreferrer` suppresses it
    /// (HTML LS §4.6.7.2). `None` when no `Referer` goes out.
    pub(crate) fn initiator_referrer(
        &self,
        target: &str,
        element_policy: Option<&str>,
        rel: &str,
    ) -> Option<String> {
        if rel.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("noreferrer")) {
            return None;
        }
        let mut policy = match self.layout_source.as_ref() {
            Some(ls) => crate::resource_base::document_referrer_policy(&*ls.document.lock().ok()?),
            None => lumen_network::ReferrerPolicy::default_policy(),
        };
        if let Some(p) = element_policy.and_then(lumen_network::ReferrerPolicy::parse) {
            policy = p;
        }
        let from = lumen_core::url::Url::parse(self.current_display_url()).ok()?;
        let to = lumen_core::url::Url::parse(target).ok()?;
        lumen_network::referrer_policy::compute_referrer(policy, &from, &to)
    }

    /// Returns the detected target `ColorSpace` for the active display.
    ///
    /// Used by the paint layer to decide wide-gamut output (Step 4) and
    /// by ICC transforms (Step 2). Defaults to `ColorSpace::Srgb` when
    /// the OS query fails or the display is sRGB-only.
    #[allow(dead_code)] // consumer: ph3-color-management Steps 2+4
    pub(crate) fn target_color_space(&self) -> ColorSpace {
        self.display_color_profile.active_profile()
    }

    /// Текущая логическая (CSS px) высота viewport-а. Если окно ещё не создано —
    /// fallback на layout-viewport 720 px, который у нас hardcoded в pipeline.
    pub(crate) fn viewport_height_css(&self) -> f32 {
        // MCP-TOTAL-S4a: эмуляция (`set_viewport`) перекрывает реальное окно —
        // клампинг скролла, колесо и автоматика читают эмулированную высоту.
        if let Some((_, h)) = self.emulated_content_viewport() {
            return h;
        }
        self.real_viewport_height_css()
    }

    /// Реальная высота viewport-а без эмуляции (`set_viewport`) — база
    /// разрешения `emulated_content_viewport`, когда измерение не задано.
    pub(crate) fn real_viewport_height_css(&self) -> f32 {
        // The live `#contentArea` rect is the truth when chrome is up — the
        // CHROME_H formula cannot know the deck skin's own chrome height
        // (see `relayout_viewport`, same source).
        if self.window.is_some()
            && let Some(host) = self.chrome_page_host_rect
        {
            return host.height.max(0.0);
        }
        let total = match (self.window.as_ref(), self.renderer.as_ref()) {
            (Some(w), Some(r)) => {
                let phys = w.inner_size().height as f32;
                let dpr = (r.scale_factor() as f32).max(1e-6);
                phys / dpr
            }
            _ => 720.0,
        };
        let ws_bar = if self.workspace_panel.visible {
            panels::workspace_panel::SWITCHER_HEIGHT
        } else {
            0.0
        };
        (total - toolbar::CHROME_H - ws_bar).max(0.0)
    }

    /// Full logical (CSS px) window height including the tab bar. Used to
    /// clamp the tab context menu (CC-4) so it stays on-screen. Fallback 720.
    pub(crate) fn window_height_css(&self) -> f32 {
        match (self.window.as_ref(), self.renderer.as_ref()) {
            (Some(w), Some(r)) => {
                let phys = w.inner_size().height as f32;
                let dpr = (r.scale_factor() as f32).max(1e-6);
                phys / dpr
            }
            _ => 720.0,
        }
    }

    /// CSS px ширина viewport-а — полная ширина окна, нужна scrollbar-overlay-у
    /// для размещения у правого края. Fallback на layout-viewport 1024 px (тот
    /// же hardcoded размер, что и в pipeline до создания окна).
    pub(crate) fn viewport_width_css(&self) -> f32 {
        // MCP-TOTAL-S4a: эмулированная ширина перекрывает реальную — см.
        // `viewport_height_css`.
        if let Some((w, _)) = self.emulated_content_viewport() {
            return w;
        }
        self.real_viewport_width_css()
    }

    /// Реальная ширина viewport-а без эмуляции — база разрешения
    /// `emulated_content_viewport`.
    pub(crate) fn real_viewport_width_css(&self) -> f32 {
        match (self.window.as_ref(), self.renderer.as_ref()) {
            (Some(w), Some(r)) => {
                let phys = w.inner_size().width as f32;
                let dpr = (r.scale_factor() as f32).max(1e-6);
                phys / dpr
            }
            _ => 1024.0,
        }
    }

    /// Разрешённый эмулированный viewport (MCP-TOTAL-S4a): `None` измерение
    /// следует реальному окну; нижний зажим 1 px против вырожденного размера,
    /// из-за которого relayout молча пропускался бы. `None` — эмуляции нет.
    pub(crate) fn emulated_content_viewport(&self) -> Option<(f32, f32)> {
        let (ew, eh) = self.emulated_viewport?;
        Some((
            ew.unwrap_or_else(|| self.real_viewport_width_css()).max(1.0),
            eh.unwrap_or_else(|| self.real_viewport_height_css()).max(1.0),
        ))
    }

    /// CSS px ширина области контента страницы — полная ширина окна минус
    /// ширина вертикальных панелей вкладок (слева) и sidebar (справа), если
    /// они видимы. Используется для клампинга горизонтального скролла.
    pub(crate) fn page_content_width_css(&self) -> f32 {
        self.viewport_width_css().max(0.0)
    }
}

/// BUG-1878: the window is created as `page viewport + toolbar::CHROME_H`, but
/// a skin's chrome may be taller (the deck's top/film/dock bands add 100 px) —
/// the page then silently loses the difference. Returns the window size that
/// gives the page `want` while keeping the chrome bands (`win - host`) it
/// already has, or `None` when the live host rect already matches `want` (a
/// steady state never asks winit for a resize). Callers must pass the window
/// size the host rect was laid out at (`viewport` of the same pass), never a
/// newer one: a fresh window with a stale host rect compounds the correction.
pub(crate) fn corrected_window_size(
    want: (f32, f32),
    host: (f32, f32),
    win: (f32, f32),
) -> Option<(f32, f32)> {
    let shortfall = (want.0 - host.0, want.1 - host.1);
    (shortfall.0.abs() > 0.5 || shortfall.1.abs() > 0.5)
        .then_some((win.0 + shortfall.0, win.1 + shortfall.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrected_window_size_adds_a_taller_skins_chrome() {
        // The deck: window 792 (720 + CHROME_H 72) but the page host is 620.
        assert_eq!(
            corrected_window_size((1024.0, 720.0), (1024.0, 620.0), (1024.0, 792.0)),
            Some((1024.0, 892.0))
        );
        // Steady state: the page already has the requested size.
        assert_eq!(
            corrected_window_size((1024.0, 720.0), (1024.0, 720.0), (1024.0, 892.0)),
            None
        );
        // A narrower host (vertical tab column) widens the window the same way.
        assert_eq!(
            corrected_window_size((1024.0, 720.0), (800.0, 720.0), (1024.0, 792.0)),
            Some((1248.0, 792.0))
        );
    }
}
