//! BUG-1059: the floating chrome panels (`#updateBar`, `#loginBar`,
//! `#mediaBar`, `#hangBar`, `#dialogBox`, `#securityBox`, `#profileFrame`) —
//! detaching them from the strip-clipped chrome box tree and routing presses
//! that land on them.
//!
//! Why these nodes cannot paint through the ordinary chrome overlay at all is
//! [`FloatingPanelDetachment`]'s doc comment; [`Lumen::floating_panel_press`]
//! is the input half (the boxes are no longer *in* `chrome_layout`, and they
//! sit inside `chrome_page_host_rect`, where [`Lumen::point_over_chrome`]
//! answers "not chrome").

use crate::*;

/// BUG-1077: `LUMEN_NO_DEMO_PANEL=1` скрывает плавающие панели хрома (не
/// рисуются и не ловят клики); обводку окна `#profileFrame` не прячет.
/// В эталоне Edge их нет, а поверх страницы они закрывают её угол —
/// `graphic_tests/run.py` ставит рычаг для живого окна.
pub(crate) fn demo_panel_hidden() -> bool {
    std::env::var_os("LUMEN_NO_DEMO_PANEL").is_some_and(|v| v != "0")
}

/// BUG-1059: what [`take_floating_panel`] removed from a chrome box tree —
/// enough for [`restore_floating_panel`] to put it back exactly, mirroring
/// [`ContentAreaDetachment`]'s shape but without a salvage step (a floating
/// panel paints as a single unclipped unit; nothing needs to stay behind in
/// the strip-clipped main tree).
pub(crate) struct FloatingPanelDetachment {
    /// Element id this box was found by (`ids::UPDATE_BAR`,
    /// `ids::DIALOG_BOX`, …) — what makes a hit on this box attributable to
    /// one panel without a second document lookup.
    pub(crate) panel_id: &'static str,
    /// Child-index path from the tree root down to the box that held this
    /// node (empty when the root itself held it).
    holder_path: Vec<usize>,
    /// Index the node occupied among that holder's children.
    slot: usize,
    /// The node's own box, detached as-is, always the CSS-computed geometry:
    /// it goes back into the incremental basis unchanged.
    pub(crate) removed: LayoutBox,
}

/// BUG-1059: these panels are `position:fixed` chrome content deliberately
/// positioned inside [`Lumen::chrome_page_host_rect`] — a floating panel over
/// the live page. `build_chrome_overlay_strips`'s 4-strip clip discards
/// anything entirely *inside* that rect by design (see that rect's own doc
/// comment), so these nodes never reach the screen unless detached from the
/// tree before the clip is built and painted through a separate, unclipped
/// display list (`Lumen::chrome_floating_dl`, appended to `overlay_buf` in
/// `RedrawRequested` the same way the omnibox caret already paints unclipped
/// on top of the strip-clipped segment). Mirrors [`take_content_area`]'s walk,
/// without its salvage step.
pub(crate) fn take_floating_panel(
    lb: &mut LayoutBox,
    node: lumen_dom::NodeId,
    panel_id: &'static str,
) -> Option<(Rect, FloatingPanelDetachment)> {
    let mut path = Vec::new();
    take_floating_panel_at(lb, node, panel_id, &mut path)
}

/// [`take_floating_panel`]'s recursion — same walk as `take_content_area_at`.
fn take_floating_panel_at(
    lb: &mut LayoutBox,
    node: lumen_dom::NodeId,
    panel_id: &'static str,
    path: &mut Vec<usize>,
) -> Option<(Rect, FloatingPanelDetachment)> {
    if let Some(slot) = lb.children.iter().position(|c| c.node == node) {
        let removed = lb.children.remove(slot);
        let rect = removed.rect;
        return Some((
            rect,
            FloatingPanelDetachment { panel_id, holder_path: path.clone(), slot, removed },
        ));
    }
    for (i, child) in lb.children.iter_mut().enumerate() {
        path.push(i);
        if let Some(found) = take_floating_panel_at(child, node, panel_id, path) {
            return Some(found);
        }
        path.pop();
    }
    None
}

/// Inverse of [`take_floating_panel`] — re-inserts the detached box at its
/// former slot. Returns `false` if the recorded path no longer addresses a
/// box, mirroring `restore_content_area`'s same-shaped guard: the caller
/// treats that as "no usable `prev`" and takes the full-layout path.
pub(crate) fn restore_floating_panel(
    root: &mut LayoutBox,
    detached: FloatingPanelDetachment,
) -> bool {
    let FloatingPanelDetachment { panel_id: _, holder_path, slot, removed } = detached;
    let Some(holder) = chrome_ui::follow_box_path_mut(root, &holder_path) else { return false };
    if slot > holder.children.len() {
        return false;
    }
    holder.children.insert(slot, removed);
    true
}

impl Lumen {
    /// BUG-1059: (re)builds [`Self::chrome_floating_dl`] from the boxes
    /// [`take_floating_panel`] detached this pass.
    pub(crate) fn rebuild_chrome_floating_dl(&mut self) {
        // UX-CHROME-PANELS срез 21: `#profileFrame` — обводка окна, а не
        // панель; рычаг `LUMEN_NO_DEMO_PANEL` её не прячет.
        let hidden = demo_panel_hidden();
        let mut dl = lumen_paint::DisplayList::new();
        for detached in &self.chrome_floating_detached {
            if hidden && !matches!(detached.panel_id, lumen_chrome::ids::PROFILE_FRAME | lumen_chrome::ids::PRISM_CORNERS) {
                continue;
            }
            dl.extend_from_slice(&paint_ordered(&detached.removed));
        }
        self.chrome_floating_dl = (!dl.is_empty()).then_some(dl);
    }

    /// BUG-1059: hit-tests the floating panels at window CSS coordinates,
    /// topmost first.
    ///
    /// Necessary as a separate entry point rather than a case of
    /// [`Self::chrome_hit_test`]: these boxes are no longer *in*
    /// `chrome_layout` (BUG-1059 detached them), and they sit inside
    /// `chrome_page_host_rect`, where [`Self::point_over_chrome`] answers
    /// "not chrome".
    ///
    /// Later entries in [`Self::chrome_floating_detached`] paint later, hence
    /// the reverse iteration.
    pub(crate) fn floating_panel_hit(
        &self,
        x_css: f32,
        y_css: f32,
    ) -> Option<(&'static str, lumen_paint::HitTestResult)> {
        if demo_panel_hidden() {
            return None;
        }
        self.chrome_floating_detached.iter().rev().find_map(|d| {
            // Обводка окна накрывает весь экран, но не принимает указатель;
            // PRISM-20: засечки рамки — тот же декор над всей страницей.
            if matches!(d.panel_id, lumen_chrome::ids::PROFILE_FRAME | lumen_chrome::ids::PRISM_CORNERS) {
                return None;
            }
            let r = d.removed.rect;
            if x_css < r.x || x_css >= r.right() || y_css < r.y || y_css >= r.bottom() {
                return None;
            }
            hit_test(Point::new(x_css, y_css), &d.removed).map(|h| (d.panel_id, h))
        })
    }

    /// PRISM-15/CC-10b: a press on the active `#contentArea` view
    /// (`#view-history`/`#view-bookmarks`/`#view-settings`/`#view-knowledge`).
    /// The view is salvaged out of the pruned content area and painted inside
    /// [`Self::chrome_page_host_rect`], where [`Self::point_over_chrome`] says
    /// "page" — so without this route its rows and buttons would never see a
    /// click. The view's box is still in `chrome_layout`; a hit resolves
    /// through the ordinary nearest-ancestor `data-action`, and a press on the
    /// view's background is swallowed: the view is opaque, the page under it
    /// must not receive the click.
    pub(crate) fn chrome_view_press(
        &mut self,
        x_css: f32,
        y_css: f32,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) -> bool {
        let Some(view_id) = self.active_content_view_id() else { return false };
        let Some(rect) = self.chrome_node_rect(view_id) else { return false };
        if x_css < rect.x || x_css >= rect.right() || y_css < rect.y || y_css >= rect.bottom() {
            return false;
        }
        if let Some(hit) = self.chrome_hit_test(x_css, y_css)
            && let Some((nid, action)) = self.chrome_action_at(&hit)
        {
            self.dispatch_chrome_action(nid, action, event_loop);
            self.request_redraw();
        }
        true
    }

    /// BUG-1059: routes a left-button press that landed on a floating panel.
    /// Returns `true` when the press belonged to a panel and must not fall
    /// through to the page or the legacy overlays underneath.
    ///
    /// The press is resolved through the ordinary [`Self::chrome_action_at`]
    /// nearest-ancestor `data-action` lookup. A press that resolves to no
    /// action is swallowed: the panel is opaque, a press on its background
    /// must not reach the page behind it.
    pub(crate) fn floating_panel_press(
        &mut self,
        x_css: f32,
        y_css: f32,
        event_loop: &crate::browser_thread::MainHandle<'_>,
    ) -> bool {
        let Some((_panel_id, hit)) = self.floating_panel_hit(x_css, y_css) else { return false };
        if let Some((nid, action)) = self.chrome_action_at(&hit) {
            self.dispatch_chrome_action(nid, action, event_loop);
            self.request_redraw();
        }
        true
    }
}
