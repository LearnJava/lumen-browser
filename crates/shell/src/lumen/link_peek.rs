//! PRISM-19: Peek-карточка ссылки — адрес и место, куда ссылка откроется,
//! до клика по ней.
//!
//! Карточка — DOM хрома (`#prismLinkPeek`, плавающая панель: она висит над
//! страницей у курсора, поэтому её изымает `chrome_float` и по ней же
//! маршрутизируются «Закрыть»/«Открыть»), а вот когда она выходит — состояние
//! оболочки: ссылка под курсором, задержка наведения и `Alt`, показывающий её
//! сразу. Закрытие — увод курсора со ссылки, `Esc`, «Закрыть» и сама навигация.
//!
//! Цвета строки назначения — те же, что у двух половин подчёркивания
//! (`crates/shell/src/prism_links.rs`): пространство вкладки и её аккаунт.

use crate::*;

/// Задержка наведения перед показом — та же, что у превью вкладки (PRISM-16).
pub(crate) const LINK_PEEK_DELAY: std::time::Duration = std::time::Duration::from_millis(450);
/// Ширина карточки из CSS скина; высота — типичная для трёх строк с кнопками.
/// Нужны только что бы угол карточки не уезжал за окно.
const CARD_W: f32 = 290.0;
const CARD_H: f32 = 112.0;
/// Отступ от курсора (макет `docs/design/proposals-2026-12/prism-v2.html`).
const CURSOR_GAP: f32 = 18.0;
/// Цвет строки назначения, когда пространства (или аккаунта) нет: серый «без
/// аккаунта» — тот же, что у `prism_links::NO_ACCOUNT`, и серый рейки без
/// пространства — тот же, что у фолбэка `prism_link_css`.
const NEUTRAL: &str = "#9AA0A6";
const NO_WORKSPACE: &str = "#656D76";

/// Открытая карточка: куда ведёт ссылка и где она нарисована.
#[derive(Debug, Clone)]
pub(crate) struct LinkPeek {
    /// Разрешённый адрес — его показывает `.lp-url` и ведёт «Открыть».
    pub(crate) url: String,
    /// Название ссылки: `title`/текст `<a>`, а если пусто — хост адреса.
    pub(crate) title: String,
    /// Узел `<a>` — карточка живёт, пока курсор на той же ссылке.
    pub(crate) anchor: lumen_dom::NodeId,
    /// Левый верхний угол в CSS px окна.
    pub(crate) left: f32,
    /// То же по вертикали.
    pub(crate) top: f32,
}

impl Lumen {
    /// Наведение (`CursorMoved`): взвод, смена цели или закрытие карточки.
    /// `alt` — показать сразу, без задержки: `Alt` и есть жест Peek.
    pub(crate) fn update_link_peek(&mut self, x_css: f32, y_css: f32, alt: bool) {
        if self.link_peek_blocked() {
            self.close_link_peek();
            return;
        }
        // Курсор на самой карточке — цель не меняется: карточка висит над
        // страницей, и под ней может лежать совсем другая ссылка.
        if self.link_peek_open.is_some() && self.point_in_link_peek(x_css, y_css) {
            return;
        }
        // Сплит: правое окно — замороженный снимок, ссылок у него нет (клик там
        // только переводит фокус, `mouse_input.rs`); раскладка страницы при этом
        // полная, так что левая половина не «видит» то, что уехало за разделитель.
        let split_x = (self.viewport_width_css() / 2.0).floor();
        let over_right_pane = self
            .split_view
            .as_ref()
            .is_some_and(|sv| sv.cursor_in_right(x_css, split_x));
        if over_right_pane {
            self.close_link_peek();
            return;
        }
        let Some(link) = self.link_peek_link() else { return };
        let Some((anchor, url)) = link else {
            self.close_link_peek();
            return;
        };
        let same = self
            .link_peek_open
            .as_ref()
            .is_some_and(|p| p.anchor == anchor)
            || self.link_peek_pending.as_ref().is_some_and(|(p, _)| p.anchor == anchor);
        if same {
            return;
        }
        self.link_peek_pending = None;
        let closed = self.link_peek_open.take().is_some();
        let (left, top) = self.link_peek_origin(x_css, y_css);
        let peek = LinkPeek { url, title: self.link_peek_label(anchor), anchor, left, top };
        if alt {
            self.link_peek_open = Some(peek);
        } else {
            self.link_peek_pending = Some((peek, std::time::Instant::now() + LINK_PEEK_DELAY));
        }
        if closed || self.link_peek_open.is_some() {
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// `about_to_wait`: карточка выходит, когда срок прошёл и курсор всё ещё
    /// на той же ссылке.
    pub(crate) fn promote_link_peek(&mut self) {
        let Some((_, deadline)) = self.link_peek_pending.as_ref() else { return };
        if std::time::Instant::now() < *deadline {
            return;
        }
        let Some((mut peek, _)) = self.link_peek_pending.take() else { return };
        // Позиция берётся в момент взвода; курсор мог уйти по странице, не
        // сменив ссылку, — тогда карточка встаёт там, где курсор сейчас.
        if let Some((x, y)) = self.cursor_css_position()
            && !self.point_in_link_peek(x, y)
        {
            (peek.left, peek.top) = self.link_peek_origin(x, y);
        }
        self.link_peek_open = Some(peek);
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// Закрыть карточку без ожидания увода курсора (`Esc`, «Закрыть», клики).
    pub(crate) fn close_link_peek(&mut self) {
        self.link_peek_pending = None;
        if self.link_peek_open.take().is_some() {
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// Ссылка под курсором: `(узел `<a>`, разрешённый адрес)`. `Some(None)` —
    /// ссылки нет; `None` — цель не выяснена (документ занят), состояние
    /// карточки не трогаем.
    fn link_peek_link(&self) -> Option<Option<(lumen_dom::NodeId, String)>> {
        let Some(node) = self.status_hover_source else { return Some(None) };
        let Some(src) = self.layout_source.as_ref() else { return Some(None) };
        let Ok(doc) = src.document.try_lock() else { return None };
        let Some((anchor, raw)) = links::find_link(&doc, node) else { return Some(None) };
        Some(Some((anchor, self.source.resolve_href(&raw))))
    }

    /// Название ссылки — читается только при взводе карточки, не на каждый
    /// `CursorMoved` (обход детей `<a>` на движении мыши стоил бы раскладки).
    fn link_peek_label(&self, anchor: lumen_dom::NodeId) -> String {
        let Some(src) = self.layout_source.as_ref() else { return String::new() };
        let Ok(doc) = src.document.try_lock() else { return String::new() };
        link_label(&doc, anchor)
    }

    /// Угол карточки у курсора, прижатый к области страницы: левее рейки и
    /// выше строки статуса карточка вставала бы поверх хрома.
    fn link_peek_origin(&self, x_css: f32, y_css: f32) -> (f32, f32) {
        let host = self.chrome_page_host_rect.unwrap_or(lumen_core::geom::Rect::new(
            0.0,
            toolbar::CHROME_H,
            self.viewport_width_css(),
            (self.window_height_css() - toolbar::CHROME_H).max(CARD_H + 16.0),
        ));
        let min_x = host.x + 8.0;
        let min_y = host.y + 8.0;
        let left = (x_css + CURSOR_GAP)
            .min((host.right() - CARD_W - 8.0).max(min_x))
            .max(min_x);
        let top = (y_css - 40.0)
            .min((host.bottom() - CARD_H - 8.0).max(min_y))
            .max(min_y);
        (left, top)
    }

    /// Курсор внутри прямоугольника карточки (она снята с `chrome_layout`,
    /// поэтому проверяется её отсоединённый бокс, а не `chrome_hit_test`).
    fn point_in_link_peek(&self, x_css: f32, y_css: f32) -> bool {
        self.chrome_floating_detached
            .iter()
            .any(|d| d.panel_id == lumen_chrome::ids::PRISM_LINK_PEEK && point_in_rect(x_css, y_css, d.removed.rect))
    }

    fn cursor_css_position(&self) -> Option<(f32, f32)> {
        let p = self.cursor_position?;
        let dpr = self.renderer.as_ref().map_or(1.0, |r| r.scale_factor()).max(1e-6) as f32;
        Some((p.x as f32 / dpr, p.y as f32 / dpr))
    }

    /// Карточка живёт только в «Призме» (её разметка есть лишь там) и не
    /// мешает открытым меню, диалогу и снимку.
    fn link_peek_blocked(&self) -> bool {
        self.chrome_skin != "prism"
            || self.deterministic.enabled
            || self.page_dialog.is_some()
            || self.tab_context_menu.is_open()
            || self.page_context_menu.is_open()
    }

    /// PRISM-19: модель `#prismLinkPeek`. Строка назначения говорит, где
    /// откроется ссылка, теми же цветами, что половины подчёркивания.
    pub(crate) fn link_peek_model(&self) -> lumen_chrome::ChromeLinkPeekModel {
        let Some(peek) = self.link_peek_open.as_ref() else { return Default::default() };
        let tab = self.tab_strip.tabs.get(self.tab_strip.active);
        let ws = tab
            .and_then(|t| t.workspace)
            .or(self.workspace_panel.active_id)
            .and_then(|id| self.workspace_panel.workspaces.iter().find(|w| w.id == id));
        let account = tab
            .filter(|t| !matches!(t.container, tabs::containers::ContainerKind::None))
            .map(|t| self.tab_account(Some(t)));
        lumen_chrome::ChromeLinkPeekModel {
            open: true,
            title: peek.title.clone(),
            url: peek.url.clone(),
            workspace: match ws {
                Some(w) => format!("в пространстве «{}»", w.name),
                None => "без пространства".to_owned(),
            },
            ws_color: ws.map_or_else(|| NO_WORKSPACE.to_owned(), |w| Self::chrome_hex_color(w.accent)),
            account: format!("аккаунт «{}»", account.as_ref().map_or("Обычная", |a| a.name.as_str())),
            acct_color: account.and_then(|a| a.color).unwrap_or_else(|| NEUTRAL.to_owned()),
            left: peek.left,
            top: peek.top,
        }
    }

    /// «Открыть»: ведёт ссылку той же вкладкой, где она наведена. Ссылки есть
    /// только в живом левом окне сплита (правое заморожено и клики не принимает,
    /// `mouse_input.rs`), поэтому активной — значит нужной.
    pub(crate) fn open_link_peek_target(&mut self) {
        let Some(peek) = self.link_peek_open.take() else { return };
        self.link_peek_pending = None;
        let current = self.source.url_str().unwrap_or_default();
        if let Some(rest) = current.split_once('#').map(|(before, _)| before)
            && peek.url.split_once('#').is_some_and(|(before, _)| before == rest)
        {
            let frag = peek.url.split_once('#').map_or("", |(_, f)| f).to_owned();
            self.navigate_fragment(frag);
        } else {
            self.navigate_to(PageSource::from_arg(Some(&peek.url)));
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }
}

/// Название ссылки: `title`/`aria-label`, иначе её текст, иначе хост адреса.
fn link_label(doc: &lumen_dom::Document, anchor: lumen_dom::NodeId) -> String {
    let Some(node) = doc.try_get(anchor) else { return String::new() };
    for attr in ["title", "aria-label"] {
        if let Some(v) = node.get_attr(attr).map(str::trim).filter(|v| !v.is_empty()) {
            return truncate_label(v);
        }
    }
    let mut text = String::new();
    let mut stack = node.children.iter().rev().copied().collect::<Vec<_>>();
    while let Some(id) = stack.pop() {
        let Some(child) = doc.try_get(id) else { continue };
        if let lumen_dom::NodeData::Text(data) = &child.data {
            text.push_str(data);
        }
        stack.extend(child.children.iter().rev().copied());
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        // Пустая по тексту ссылка (иконка) — показываем адрес.
        node.get_attr("href").map(truncate_label).unwrap_or_default()
    } else {
        truncate_label(&text)
    }
}

/// Подпись в карточке — в одну строку; длинная режется на границе слова.
fn truncate_label(s: &str) -> String {
    const MAX: usize = 80;
    if s.chars().count() <= MAX {
        return s.to_owned();
    }
    let cut: String = s.chars().take(MAX).collect();
    match cut.rfind(' ') {
        Some(i) if i > 20 => cut[..i].to_owned(),
        _ => cut,
    }
}

fn point_in_rect(x: f32, y: f32, r: lumen_core::geom::Rect) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_labels_cut_at_a_word_boundary() {
        let long = "слово ".repeat(30).trim().to_owned();
        let cut = truncate_label(&long);
        assert!(cut.chars().count() <= 80, "{cut}");
        assert!(!cut.ends_with(' '), "{cut:?}");
        assert_eq!(truncate_label("короткая"), "короткая");
    }

    #[test]
    fn the_card_waits_a_third_of_a_second() {
        assert_eq!(LINK_PEEK_DELAY, std::time::Duration::from_millis(450));
    }
}
