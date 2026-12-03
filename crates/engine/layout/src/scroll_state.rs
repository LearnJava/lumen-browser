//! Состояния `scroll-state()` контейнера по раскладке (CSS Conditional 5
//! §«scroll-state container queries»).
//!
//! Считается один раз за проход контейнерных запросов
//! (`apply_container_styles`): `scrollable` — из геометрии и текущего `scroll_x`/
//! `scroll_y` бокса, логические стороны — из `writing-mode`/`direction`.
//! `scrolled`, `stuck`, `snapped` пока всегда «нет» (нужны направление
//! пользовательской прокрутки, липкий сдвиг и снап-позиция на момент прохода).
//!
//! Свежее дерево раскладки начинается с `scroll_x == scroll_y == 0`, а прежние
//! смещения возвращает `restore_scroll_positions` уже после прохода запросов.
//! Чтобы запрос видел текущую прокрутку, вызывающий ставит [`install_scroll_hints`]
//! на время раскладки: смещения из подсказок заменяют `scroll_x/y` бокса.

use crate::box_tree::{BoxKind, BoxRole, LayoutBox, PseudoKind};
use crate::style::{Direction, Edge, EdgeFlags, Overflow, ScrollStateInfo, WritingMode};
use crate::{padding_box, scrollable_extent_x, scrollable_extent_y};
use lumen_core::geom::Size;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// Текущая прокрутка для запросов `scroll-state()` на время раскладки.
#[derive(Debug, Clone, Default)]
pub struct ScrollHints {
    /// `NodeId::raw()` → `[scroll_x, scroll_y, ..]` прокручиваемых контейнеров.
    pub offsets: HashMap<u32, [f32; 4]>,
    /// Прокрутка страницы (вьюпорта): её контейнер — корневой элемент.
    pub page: (f32, f32),
    /// `NodeId::raw()` → стороны, к которым контейнер ещё можно прокрутить —
    /// по ним `::scroll-button():enabled`/`:disabled` отвечает на свежей
    /// раскладке (CSS Overflow L5 §3.2). Считается по ПРЕЖНЕМУ дереву до
    /// пересборки: геометрии нового ещё нет.
    pub edges: HashMap<u32, EdgeFlags>,
    /// CSS Overflow L5 §3.1.7 — `NodeId::raw()` цели → её отношение к
    /// активному `::scroll-marker` её группы ([`MARKER_BEFORE`]/
    /// [`MARKER_CURRENT`]/[`MARKER_AFTER`]). Считается по ПРЕЖНЕМУ дереву
    /// ([`scroll_marker_relations`]): позиции целей и смещения там финальные.
    pub markers: HashMap<u32, u8>,
    /// То же для anchor scroll markers (`<a>` в `scroll-target-group: auto`
    /// контейнерах, §3.1.2): `NodeId::raw()` САМОГО anchor → отношение к
    /// активному маркеру его группы. Отдельная карта: ключ здесь — маркер,
    /// а не цель, и `elem:target-current` не должен ложно матчить цель
    /// чужого `::scroll-marker` (см. [`scroll_anchor_marker_relations`]).
    pub anchor_markers: HashMap<u32, u8>,
}

/// `::scroll-marker` цели стоит в flat tree order ДО активного маркера её
/// scroll marker group (`:target-before`).
pub const MARKER_BEFORE: u8 = 1;
/// `::scroll-marker` — активный маркер группы (`:target-current`).
pub const MARKER_CURRENT: u8 = 2;
/// `::scroll-marker` цели стоит ПОСЛЕ активного маркера (`:target-after`).
pub const MARKER_AFTER: u8 = 3;

thread_local! {
    /// Подсказки текущей раскладки этого потока (см. [`install_scroll_hints`]).
    static HINTS: RefCell<Option<Rc<ScrollHints>>> = const { RefCell::new(None) };
}

/// Снимает подсказки прокрутки при выходе из области видимости.
#[must_use = "подсказки действуют, пока жив возвращённый охранник"]
pub struct ScrollHintsGuard(Option<Rc<ScrollHints>>);

impl Drop for ScrollHintsGuard {
    fn drop(&mut self) {
        HINTS.with(|h| *h.borrow_mut() = self.0.take());
    }
}

/// Текущая прокрутка для `@container scroll-state(…)` во время раскладки этого потока.
/// Без подсказок контейнер считается непрокрученным (свежее дерево). Прежние подсказки
/// возвращаются при сбросе охранника.
pub fn install_scroll_hints(hints: ScrollHints) -> ScrollHintsGuard {
    let prev = HINTS.with(|h| h.borrow_mut().replace(Rc::new(hints)));
    ScrollHintsGuard(prev)
}

/// `(NodeId::raw(), физическое направление)` → можно ли ещё прокрутить
/// контейнер в эту сторону — таблица [`BUTTON_ENABLED`].
type ButtonEnabledMap = HashMap<(u32, u8), bool>;

thread_local! {
    /// Активность `::scroll-button()` на время сборки псевдо-боксов одного
    /// ребёнка. Читается матчером (`style::pseudo`) для
    /// `:enabled`/`:disabled`; без записи кнопка считается активной.
    static BUTTON_ENABLED: RefCell<Option<Rc<ButtonEnabledMap>>> = const { RefCell::new(None) };
}

/// Снимает таблицу активности кнопок при выходе из области видимости.
#[must_use = "таблица действует, пока жив возвращённый охранник"]
pub struct ButtonStatesGuard(Option<Rc<ButtonEnabledMap>>);

impl Drop for ButtonStatesGuard {
    fn drop(&mut self) {
        BUTTON_ENABLED.with(|b| *b.borrow_mut() = self.0.take());
    }
}

/// Коды физических направлений `::scroll-button()` — порядок общий для
/// [`install_scroll_button_states`] и [`scroll_button_enabled`].
pub(crate) const DIR_UP: u8 = 0;
pub(crate) const DIR_DOWN: u8 = 1;
pub(crate) const DIR_LEFT: u8 = 2;
pub(crate) const DIR_RIGHT: u8 = 3;

/// Код физического направления кнопки (`"up"`/`"down"`/`"left"`/`"right"`).
pub(crate) fn scroll_dir_code(dir: &str) -> Option<u8> {
    Some(match dir {
        "up" => DIR_UP,
        "down" => DIR_DOWN,
        "left" => DIR_LEFT,
        "right" => DIR_RIGHT,
        _ => return None,
    })
}

/// Ставит таблицу «можно ли прокрутить в сторону кнопки» на время вычисления
/// стилей её псевдо-боксов. Прежняя таблица возвращается при сбросе охранника.
pub fn install_scroll_button_states(
    states: HashMap<(u32, u8), bool>,
) -> ButtonStatesGuard {
    let prev = BUTTON_ENABLED.with(|b| b.borrow_mut().replace(Rc::new(states)));
    ButtonStatesGuard(prev)
}

/// Активна ли `::scroll-button()` направления `dir` у узла `node` — `None`,
/// когда таблица не установлена или направления в ней нет (матчер тогда
/// считает кнопку активной: без данных о прокрутке `:disabled` не доказан).
pub(crate) fn scroll_button_enabled(node: lumen_dom::NodeId, dir: &str) -> Option<bool> {
    let code = scroll_dir_code(dir)?;
    BUTTON_ENABLED.with(|b| {
        b.borrow().as_ref().and_then(|m| m.get(&(node.raw(), code)).copied())
    })
}

/// Роль бокса относительно вьюпорта (CSS Overflow 3 §3.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewportRole {
    /// Обычный бокс.
    None,
    /// Корневой элемент: его прокручиваемая область — вьюпорт.
    Root,
    /// `body`, чей `overflow` ушёл во вьюпорт: контейнером прокрутки не остаётся.
    Propagated,
}

/// Таблица стилей спрашивает `scroll-state(…)`: после прокрутки контейнера запросы надо
/// пересчитать, то есть заново пройти раскладку (стили потомков строятся один раз).
pub fn sheet_has_scroll_state_queries(sheet: &lumen_css_parser::Stylesheet) -> bool {
    sheet.container_rules.iter().any(|r| r.preludes().any(|(_, c)| c.to_ascii_lowercase().contains("scroll-state(")))
}

/// Корневой элемент (`html`) — контейнер `scroll-state`: прокрутка страницы меняет ответы.
pub fn root_is_scroll_state_container(root: &LayoutBox) -> bool {
    root.children
        .iter()
        .find(|c| !matches!(c.kind, crate::box_tree::BoxKind::Skip))
        .is_some_and(|html| html.style.container_scroll_state)
}

/// Ненулевые смещения прокрутки дерева (`NodeId::raw()` → `[scroll_x, scroll_y, 0, 0]`) —
/// то, что [`install_scroll_hints`] и `restore_scroll_positions` возвращают в свежее дерево.
pub fn scroll_offsets(root: &LayoutBox) -> HashMap<u32, [f32; 4]> {
    let mut out = HashMap::new();
    let mut stack = vec![root];
    while let Some(b) = stack.pop() {
        if b.scroll_x != 0.0 || b.scroll_y != 0.0 {
            // Первый бокс узла в порядке обхода — главный.
            out.entry(b.node.raw()).or_insert([b.scroll_x, b.scroll_y, 0.0, 0.0]);
        }
        stack.extend(b.children.iter().rev());
    }
    out
}

/// Смещение контейнера: из подсказок, иначе из самого бокса.
fn current_offset(b: &LayoutBox, role: ViewportRole) -> (f32, f32) {
    HINTS
        .with(|h| {
            h.borrow().as_ref().and_then(|h| match role {
                ViewportRole::Root => Some(h.page),
                _ => h.offsets.get(&b.node.raw()).map(|s| (s[0], s[1])),
            })
        })
        .unwrap_or((b.scroll_x, b.scroll_y))
}

/// Допуск сравнения смещений прокрутки (CSS px).
const EPS: f32 = 0.5;

/// Физические стороны `block-start` и `inline-start` (CSS Writing Modes 4 §6.2).
fn logical_starts(mode: WritingMode, dir: Direction) -> (Edge, Edge) {
    let rtl = dir == Direction::Rtl;
    match mode {
        WritingMode::HorizontalTb => (Edge::Top, if rtl { Edge::Right } else { Edge::Left }),
        WritingMode::VerticalRl | WritingMode::SidewaysRl => (Edge::Right, if rtl { Edge::Bottom } else { Edge::Top }),
        WritingMode::VerticalLr => (Edge::Left, if rtl { Edge::Bottom } else { Edge::Top }),
        WritingMode::SidewaysLr => (Edge::Left, if rtl { Edge::Top } else { Edge::Bottom }),
    }
}

/// Стороны, к которым бокс ещё можно прокрутить, по физическим краям
/// `[top, right, bottom, left]`. `user_scrollable` решает, считается ли ось
/// прокручиваемой вообще (для `scroll-state()` — только `scroll`/`auto`,
/// для `::scroll-button()` — ещё и `hidden`: кнопки листают и её,
/// CSS Overflow L5 §3.2, WPT `scroll-buttons-disabled-snapping`).
fn scrollable_edges(
    b: &LayoutBox,
    role: ViewportRole,
    viewport: Size,
    user_scrollable: impl Fn(Overflow) -> bool,
) -> EdgeFlags {
    let s = &b.style;
    let (scroll_x, scroll_y) = current_offset(b, role);
    // Размер области прокрутки: padding box контейнера или вьюпорт.
    let (view_w, view_h) = match role {
        ViewportRole::Root => (viewport.width, viewport.height),
        _ => {
            let pb = padding_box(b);
            (pb.width, pb.height)
        }
    };
    let (mut top, mut right, mut bottom, mut left) = (false, false, false, false);
    if user_scrollable(s.overflow_x) {
        let (min_x, max_x) = scrollable_extent_x(b);
        let x = scroll_x.clamp(min_x, (max_x - view_w).max(min_x));
        left = x > min_x + EPS;
        right = x < max_x - view_w - EPS;
    }
    if user_scrollable(s.overflow_y) {
        let (min_y, max_y) = scrollable_extent_y(b);
        let y = scroll_y.clamp(min_y, (max_y - view_h).max(min_y));
        top = y > min_y + EPS;
        bottom = y < max_y - view_h - EPS;
    }
    EdgeFlags([top, right, bottom, left])
}

/// Состояния `scroll-state()` для бокса с `container-type: scroll-state`.
/// `role` — отношение бокса ко вьюпорту: у корневого элемента прокручивается вьюпорт
/// (смещение страницы, размер вьюпорта), а `body`, чей `overflow` ушёл во вьюпорт
/// (CSS Overflow 3 §3.5), контейнером прокрутки не остаётся.
pub(crate) fn scroll_state_info(b: &LayoutBox, role: ViewportRole, viewport: Size) -> ScrollStateInfo {
    let s = &b.style;
    let (block_start, inline_start) = logical_starts(s.writing_mode, s.direction);
    if role == ViewportRole::Propagated {
        return ScrollStateInfo { block_start, inline_start, ..ScrollStateInfo::default() };
    }
    // Пользователь прокручивает только `scroll`/`auto`; `hidden`/`clip`/`visible` — нет.
    // Вьюпорт прокручивается, пока его `overflow` не `hidden`/`clip`.
    let user_scrollable = |o: Overflow| match role {
        ViewportRole::Root => !matches!(o, Overflow::Hidden | Overflow::Clip),
        _ => matches!(o, Overflow::Scroll | Overflow::Auto),
    };
    ScrollStateInfo {
        scrollable: scrollable_edges(b, role, viewport, user_scrollable),
        block_start,
        inline_start,
        ..ScrollStateInfo::default()
    }
}

/// `overflow`, при котором `::scroll-button()` может сдвинуть бокс: кнопки
/// работают и на `hidden` (программная прокрутка — WPT `scroll-buttons-*`
/// гоняют `scrollLeft`/`scrollTop` именно на нём); `clip` и `visible`
/// прокрутки не имеют вовсе.
fn button_scrollable(o: Overflow) -> bool {
    matches!(o, Overflow::Scroll | Overflow::Auto | Overflow::Hidden)
}

/// Стороны, к которым каждый потенциальный scroll-контейнер ещё можно
/// прокрутить — `NodeId::raw()` → [`EdgeFlags`], для `ScrollHints::edges`.
/// Считается по уже свёрстанному дереву (геометрия готова); зовётся шеллом
/// ДО пересборки, чтобы новая раскладка увидела состояние прокрутки в
/// [`install_scroll_hints`]. Боксы без `overflow`-клиппинга и не-элементы
/// не записываются — у них кнопки всё равно `:disabled`.
pub fn scroll_state_edges(root: &LayoutBox, viewport: Size) -> HashMap<u32, EdgeFlags> {
    fn first_box(b: &LayoutBox) -> Option<&LayoutBox> {
        b.children.iter().find(|c| !matches!(c.kind, crate::box_tree::BoxKind::Skip))
    }
    let mut out = HashMap::new();
    // Роли вьюпорта — как у `viewport_propagating_nodes`: `html` всегда корневой
    // контеймент, `body` — только пока `overflow` корня `visible` (Overflow 3 §3.5).
    let (html_node, body_node) = match first_box(root) {
        Some(html) => {
            let body = if matches!(html.style.overflow_x, Overflow::Visible)
                && matches!(html.style.overflow_y, Overflow::Visible)
            {
                first_box(html).map(|b| b.node)
            } else {
                None
            };
            (html.node, body)
        }
        None => return out,
    };
    let mut stack: Vec<(&LayoutBox, ViewportRole)> = vec![(root, ViewportRole::None)];
    while let Some((b, role)) = stack.pop() {
        let role = if b.node == html_node {
            ViewportRole::Root
        } else if Some(b.node) == body_node {
            ViewportRole::Propagated
        } else {
            role
        };
        let s = &b.style;
        let clips = matches!(s.overflow_x, Overflow::Scroll | Overflow::Auto | Overflow::Hidden | Overflow::Clip)
            || matches!(s.overflow_y, Overflow::Scroll | Overflow::Auto | Overflow::Hidden | Overflow::Clip);
        if b.origin.role == crate::box_tree::BoxRole::Element && (clips || role == ViewportRole::Root) {
            let pred = |o: Overflow| match role {
                ViewportRole::Root => !matches!(o, Overflow::Hidden | Overflow::Clip),
                ViewportRole::Propagated => false,
                ViewportRole::None => button_scrollable(o),
            };
            out.insert(b.node.raw(), scrollable_edges(b, role, viewport, pred));
        }
        stack.extend(b.children.iter().map(|c| (c, ViewportRole::None)));
    }
    out
}

/// Отношение `::scroll-marker` узла `node` к активному маркеру его группы —
/// [`MARKER_BEFORE`]/[`MARKER_CURRENT`]/[`MARKER_AFTER`], `None` без данных
/// (матчер тогда не матчит `:target-*`).
pub(crate) fn scroll_marker_relation(node: lumen_dom::NodeId) -> Option<u8> {
    HINTS.with(|h| {
        h.borrow().as_ref().and_then(|h| h.markers.get(&node.raw()).copied())
    })
}

/// Отношение anchor scroll marker (`<a>` в `scroll-target-group: auto`)
/// узла `node` к активному маркеру его группы — [`MARKER_BEFORE`]/
/// [`MARKER_CURRENT`]/[`MARKER_AFTER`] из [`ScrollHints::anchor_markers`],
/// `None` без данных. Читается матчером для `:target-*` на настоящих
/// элементах (`style::matching::forms`).
pub(crate) fn scroll_anchor_marker_relation(node: lumen_dom::NodeId) -> Option<u8> {
    HINTS.with(|h| {
        h.borrow()
            .as_ref()
            .and_then(|h| h.anchor_markers.get(&node.raw()).copied())
    })
}

/// Подсказанные [`scroll_state_edges`] для узла на время текущей раскладки —
/// `None`, когда подсказок нет (первая раскладка, движок без keeping-scroll).
pub(crate) fn hinted_scroll_edges(node: lumen_dom::NodeId) -> Option<EdgeFlags> {
    HINTS.with(|h| {
        h.borrow().as_ref().and_then(|h| h.edges.get(&node.raw()).copied())
    })
}

/// Вьюпорт для позиционного выбора маркеров viewport-скроллера (корневой
/// элемент как scroll-контейнер, CSS Overflow L5 §3.1.8): его scrollport —
/// вьюпорт, смещение — прокрутка страницы, extent — scrollable extent
/// документа ([`crate::page_scrollable_extent`]). Без него геометрия
/// деградирует до html-бокса, который размером с документ и потому всегда
/// даёт нулевой диапазон прокрутки.
#[derive(Clone, Copy, Debug, Default)]
pub struct MarkerViewport {
    /// `(width, height)` вьюпорта в CSS px.
    pub size: (f32, f32),
    /// Текущее смещение страницы `(x, y)`.
    pub offset: (f32, f32),
}

/// CSS Overflow L5 §3.1.7/§3.1.8 — отношение каждого `::scroll-marker` к
/// активному маркеру его группы по УЖЕ свёрстанному дереву `root` (геометрия
/// и смещения финальные — зовётся шеллом до пересборки, результат уходит в
/// [`ScrollHints::markers`]).
///
/// `explicit` — `NodeId::raw()` scroll-контейнера → `NodeId::raw()` цели,
/// которую последняя активация маркера сделала current scroll target
/// (шелл помнит её между раскладками); она выигрывает у позиционного выбора.
/// Без неё активный маркер — последняя цель, чья scroll-into-view позиция по
/// главной прокручиваемой оси не дальше текущего смещения (спека выбирает по
/// «eventual scroll position» с redistribution краёв — здесь берётся
/// основная часть алгоритма без неё), при равенстве/пустом выборе — первая.
/// `viewport` — метрики вьюпорта для групп корневого (viewport) скроллера.
/// `doc` нужен позициям inline-целей: plain inline-элемент своего
/// `LayoutBox` не имеет (BUG-488), его геометрия собирается из `InlineFrag`.
/// Цели `::scroll-marker`, представленные боксом `b`: сам бокс, если он
/// `::scroll-marker` (не-inline-display маркеры и смешанный контент группы),
/// либо сегменты слитого inline-прогона — `display: inline` маркеры собираются
/// в один `InlineRun`, где цель несёт `source_node` сегмента с
/// `pseudo_kind == ScrollMarker` (тот же `NodeId`, что был `origin.node`
/// отдельного маркерного бокса до слияния).
fn push_marker_box_targets(b: &LayoutBox, out: &mut Vec<lumen_dom::NodeId>) {
    if b.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarker) {
        if let Some(n) = b.origin.node {
            out.push(n);
        }
        return;
    }
    if let BoxKind::InlineRun { segments, .. } = &b.kind {
        let mut last: Option<lumen_dom::NodeId> = None;
        for s in segments {
            if s.pseudo_kind == PseudoKind::ScrollMarker {
                if last != Some(s.source_node) {
                    out.push(s.source_node);
                    last = Some(s.source_node);
                }
            } else {
                last = None;
            }
        }
    }
}

pub fn scroll_marker_relations(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    explicit: &HashMap<u32, u32>,
    scroll_offsets: &HashMap<u32, [f32; 4]>,
    viewport: Option<MarkerViewport>,
) -> HashMap<u32, u8> {
    // Все `::scroll-marker-group` боксы дерева (каждый — одна группа).
    let mut groups: Vec<&LayoutBox> = Vec::new();
    let mut stack: Vec<&LayoutBox> = vec![root];
    while let Some(b) = stack.pop() {
        if b.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarkerGroup) {
            groups.push(b);
        }
        stack.extend(b.children.iter());
    }
    let mut out = HashMap::new();
    for g in groups {
        let Some(container) = g.origin.node else { continue };
        // Цели группы в flat tree order: прямой обход поддерева группы,
        // первый `::scroll-marker` бокс на ветку (его inline-run несёт тот же
        // `PseudoKind`, но не спускаемся внутрь найденного).
        let mut targets: Vec<lumen_dom::NodeId> = Vec::new();
        // Стек: `pop` снимает конец — детей кладём в обратном порядке, чтобы
        // обход шёл в flat tree order, как `collect_markers` собирал маркеры.
        let mut tstack: Vec<&LayoutBox> = g.children.iter().rev().collect();
        while let Some(b) = tstack.pop() {
            if b.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarker) {
                push_marker_box_targets(b, &mut targets);
                continue;
            }
            if let BoxKind::InlineRun { .. } = b.kind {
                push_marker_box_targets(b, &mut targets);
                continue;
            }
            tstack.extend(b.children.iter().rev());
        }
        if targets.is_empty() {
            continue;
        }
        let active_raw = explicit
            .get(&container.raw())
            .copied()
            .filter(|raw| targets.iter().any(|t| t.raw() == *raw));
        let active_idx = match active_raw {
            Some(raw) => targets.iter().position(|t| t.raw() == raw).unwrap_or(0),
            None => {
                marker_active_by_position(root, doc, container, &targets, scroll_offsets, viewport)
            }
        };
        for (i, t) in targets.iter().enumerate() {
            out.insert(
                t.raw(),
                if i < active_idx {
                    MARKER_BEFORE
                } else if i == active_idx {
                    MARKER_CURRENT
                } else {
                    MARKER_AFTER
                },
            );
        }
    }
    out
}

/// CSS Overflow L5 §3.1.2/§3.1.7 — anchor scroll markers: `<a>` элементы,
/// для которых ближайший ancestor `scroll-target-group` контейнер —
/// `auto`. Возвращает `NodeId::raw()` САМОГО anchor → отношение к активному
/// маркеру его группы ([`MARKER_BEFORE`]/[`MARKER_CURRENT`]/[`MARKER_AFTER`]).
///
/// Группа может покрывать несколько scroll-контейнеров (маркерен со
/// scroll-контейнером СВОЕЙ цели, §3.1.8): активный маркер выбирается
/// рекурсивным спуском от ближайшего общего scroll-контейнера целей вниз по
/// вложенным скроллерам — как Chromium `ScrollMarkerGroupData::
/// ChooseMarkerRecursively`. Позиции — у ЦЕЛЕЙ (у anchor-маркера бокс вне
/// скроллера и позиции не имеет), выбор на каждом уровне — тот же
/// [`marker_active_by_position`], что и у `::scroll-marker`. `viewport` —
/// метрики вьюпорта для уровней корневого (viewport) скроллера.
pub fn scroll_anchor_marker_relations(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    explicit: &HashMap<u32, u32>,
    scroll_offsets: &HashMap<u32, [f32; 4]>,
    viewport: Option<MarkerViewport>,
) -> HashMap<u32, u8> {
    use std::collections::HashSet;
    // Один обход дерева: nid'ы scroll-контейнеров (overflow ≠ visible/clip —
    // `hidden` тоже scroll-контейнер по CSS Overflow, просто не
    // wheel-скроллится) и nid'ы групп `scroll-target-group: auto`.
    let mut scrollers: HashSet<u32> = HashSet::new();
    let mut group_set: HashSet<u32> = HashSet::new();
    let mut stack: Vec<&LayoutBox> = vec![root];
    while let Some(b) = stack.pop() {
        if b.origin.role == BoxRole::Element {
            let scrollable = matches!(
                b.style.overflow_x,
                Overflow::Scroll | Overflow::Auto | Overflow::Hidden
            ) || matches!(
                b.style.overflow_y,
                Overflow::Scroll | Overflow::Auto | Overflow::Hidden
            );
            if scrollable {
                scrollers.insert(b.node.raw());
            }
            if b.style.scroll_target_group == crate::style::ScrollTargetGroup::Auto {
                group_set.insert(b.node.raw());
            }
        }
        stack.extend(b.children.iter());
    }
    if group_set.is_empty() {
        return HashMap::new();
    }
    // Viewport — всегда scroll-контейнер (viewscroll): цели вне явных
    // скроллеров принадлежат корневому элементу.
    if let Some(de) = doc.document_element() {
        scrollers.insert(de.raw());
    }
    let mut out = HashMap::new();
    'groups: for &g in &group_set {
        let Some(group_nid) = doc.resolve(g) else { continue };
        // Маркеры группы в flat tree order: DOM-обход поддерева группы,
        // вложенные `scroll-target-group` контейнеры пропускаются — их
        // маркеры принадлежат им, а не внешней группе.
        let mut markers: Vec<(lumen_dom::NodeId, lumen_dom::NodeId)> = Vec::new();
        collect_anchor_markers(doc, group_nid, &group_set, &mut markers);
        if markers.is_empty() {
            continue;
        }
        // `(anchor, target_scroller)`; `target` нужен только для позиции и
        // explicit-сравнения, поэтому хранится внутри `MarkerInfo`.
        struct MarkerInfo {
            anchor: lumen_dom::NodeId,
            target: lumen_dom::NodeId,
            ts: Option<lumen_dom::NodeId>,
        }
        let infos: Vec<MarkerInfo> = markers
            .iter()
            .map(|&(a, t)| MarkerInfo {
                anchor: a,
                target: t,
                ts: nearest_scroll_container(doc, &scrollers, t),
            })
            .collect();
        // Уникальные target-scrollers и их родительский уровень (ближайший
        // scroll-контейнер ВЫШЕ них) — для спуска по вложенным скроллерам.
        let mut ts_parent: HashMap<u32, Option<lumen_dom::NodeId>> = HashMap::new();
        for m in &infos {
            if let Some(t) = m.ts
                && !ts_parent.contains_key(&t.raw())
            {
                ts_parent.insert(t.raw(), parent_scroll_container(doc, &scrollers, t));
            }
        }
        // 1. NCA scroll-контейнеров всех целей → первый scroll-контейнер на
        // пути вверх (Chromium `NearestCommonAncestorScrollContainer`).
        let mut iter = infos.iter().filter_map(|m| m.ts);
        let Some(first) = iter.next() else { continue };
        let mut nca = first;
        for ts in iter {
            nca = match dom_common_ancestor(doc, nca, ts) {
                Some(a) => a,
                None => continue 'groups,
            };
        }
        let mut scroller = nca;
        loop {
            if scrollers.contains(&scroller.raw()) {
                break;
            }
            match doc.get(scroller).parent {
                Some(p) => scroller = p,
                None => break,
            }
        }
        if !scrollers.contains(&scroller.raw()) {
            continue;
        }
        // 3. Спуск: на каждом уровне кандидаты — маркеры, чья цель лежит
        // прямо в этом скроллере, и вложенные скроллеры, содержащие цели
        // группы; выбор — [`marker_active_by_position`]; явная
        // current-target (`explicit`) выигрывает у позиционной.
        // Кандидат уровня: позиция-источник, identity для explicit-
        // сравнения и что выбрано — маркер (индекс в `infos`) или
        // вложенный scroll-контейнер (дальше спуск).
        enum Cand {
            Marker(usize),
            Nested(lumen_dom::NodeId),
        }
        let mut active_marker: Option<usize> = None;
        let mut visited: HashSet<u32> = HashSet::new();
        while visited.insert(scroller.raw()) {
            let mut pos_sources: Vec<lumen_dom::NodeId> = Vec::new();
            let mut cand_target: Vec<lumen_dom::NodeId> = Vec::new();
            let mut cands: Vec<Cand> = Vec::new();
            let mut seen_nested: HashSet<u32> = HashSet::new();
            for (i, m) in infos.iter().enumerate() {
                match m.ts {
                    Some(t) if t == scroller => {
                        pos_sources.push(m.target);
                        cand_target.push(m.target);
                        cands.push(Cand::Marker(i));
                    }
                    Some(t)
                        if ts_parent.get(&t.raw()).copied().flatten() == Some(scroller)
                            && seen_nested.insert(t.raw()) =>
                    {
                        pos_sources.push(t);
                        cand_target.push(t);
                        cands.push(Cand::Nested(t));
                    }
                    _ => {}
                }
            }
            if pos_sources.is_empty() {
                break;
            }
            let chosen = explicit
                .get(&scroller.raw())
                .and_then(|raw| cand_target.iter().position(|t| t.raw() == *raw))
                .unwrap_or_else(|| {
                    marker_active_by_position(root, doc, scroller, &pos_sources, scroll_offsets, viewport)
                });
            match cands[chosen] {
                Cand::Marker(i) => {
                    active_marker = Some(i);
                    break;
                }
                Cand::Nested(nested) => scroller = nested,
            }
        }
        if let Some(ai) = active_marker {
            if std::env::var_os("LUMEN_SM_DEBUG").is_some() {
                eprintln!(
                    "[anchor-rel] group={g} markers={} active={ai} infos={:?}",
                    infos.len(),
                    infos.iter().map(|m| (m.anchor.index(), m.target.index(), m.ts.map(|t| t.index()))).collect::<Vec<_>>()
                );
            }
            for (i, m) in infos.iter().enumerate() {
                out.insert(
                    m.anchor.raw(),
                    if i < ai {
                        MARKER_BEFORE
                    } else if i == ai {
                        MARKER_CURRENT
                    } else {
                        MARKER_AFTER
                    },
                );
            }
        } else if std::env::var_os("LUMEN_SM_DEBUG").is_some() {
            eprintln!("[anchor-rel] group={g} markers={} NO-ACTIVE", infos.len());
        }
    }
    out
}

/// DOM-обход поддерева `nid`: `<a>` элементы с fragment-целью — anchor
/// scroll markers группы `group_set`, в tree order. Вложенные
/// scroll-target-group контейнеры не раскрываются (см.
/// [`scroll_anchor_marker_relations`]).
fn collect_anchor_markers(
    doc: &lumen_dom::Document,
    nid: lumen_dom::NodeId,
    group_set: &std::collections::HashSet<u32>,
    out: &mut Vec<(lumen_dom::NodeId, lumen_dom::NodeId)>,
) {
    for &child in &doc.get(nid).children {
        let node = doc.get(child);
        if let Some(name) = node.element_name()
            && name.local.eq_ignore_ascii_case("a")
            && let Some(target) = anchor_scroll_target(doc, node)
        {
            out.push((child, target));
        }
        if !group_set.contains(&child.raw()) {
            collect_anchor_markers(doc, child, group_set, out);
        }
    }
}

/// Scroll target `<a>`-маркера — «indicated part» его `href`: fragment,
/// резолвящийся в элемент документа (`#id`). Без fragment или с
/// несуществующим id scroll target отсутствует → узел не маркер (§3.1:
/// маркер — элемент С target'ом).
fn anchor_scroll_target(
    doc: &lumen_dom::Document,
    node: &lumen_dom::Node,
) -> Option<lumen_dom::NodeId> {
    let href = node
        .get_attr("href")
        .or_else(|| node.get_attr("xlink:href"))?;
    let frag = href.strip_prefix('#')?;
    if frag.is_empty() {
        return None;
    }
    let target = doc.find_by_id(frag)?;
    doc.try_get(target)?.element_name()?;
    Some(target)
}

/// Ближайший scroll-контейнер (`scrollers`) среди ancestor'ов `target`
/// (сам target не считается — §3.1.8 «nearest ancestor scroll container»).
/// Нет явного — viewport (корневой элемент).
fn nearest_scroll_container(
    doc: &lumen_dom::Document,
    scrollers: &std::collections::HashSet<u32>,
    target: lumen_dom::NodeId,
) -> Option<lumen_dom::NodeId> {
    let mut cur = doc.get(target).parent;
    while let Some(p) = cur {
        if scrollers.contains(&p.raw()) {
            return Some(p);
        }
        cur = doc.get(p).parent;
    }
    doc.document_element()
}

/// Ближайший scroll-контейнер ВЫШЕ `scroller` (сам `scroller` — уже
/// контейнер, поэтому старт с parent) — уровень, на котором он выступает
/// кандидатом при спуске группы.
fn parent_scroll_container(
    doc: &lumen_dom::Document,
    scrollers: &std::collections::HashSet<u32>,
    scroller: lumen_dom::NodeId,
) -> Option<lumen_dom::NodeId> {
    let mut cur = doc.get(scroller).parent;
    while let Some(p) = cur {
        if scrollers.contains(&p.raw()) {
            return Some(p);
        }
        cur = doc.get(p).parent;
    }
    None
}

/// Common ancestor двух DOM-узлов (по `parent`-цепочке).
fn dom_common_ancestor(
    doc: &lumen_dom::Document,
    mut a: lumen_dom::NodeId,
    mut b: lumen_dom::NodeId,
) -> Option<lumen_dom::NodeId> {
    fn depth(doc: &lumen_dom::Document, mut n: lumen_dom::NodeId) -> usize {
        let mut d = 0;
        while let Some(p) = doc.get(n).parent {
            n = p;
            d += 1;
        }
        d
    }
    let (mut da, mut db) = (depth(doc, a), depth(doc, b));
    while da > db {
        a = doc.get(a).parent?;
        da -= 1;
    }
    while db > da {
        b = doc.get(b).parent?;
        db -= 1;
    }
    while a != b {
        a = doc.get(a).parent?;
        b = doc.get(b).parent?;
    }
    Some(a)
}

/// Позиционный выбор активного маркера — пример алгоритма §3.1.8: ось —
/// block-ось writing-mode контейнера, если по ней есть диапазон прокрутки,
/// иначе inline-ось; позиции целей — scroll-into-view (start-align) с
/// redistribution краёв; активна наибольшая позиция, не дальше текущего
/// («eventual») смещения или не дальше полупорта ВПЕРЕДИ неё при условии,
/// что предыдущая цель дальше полупорта ПОЗАДИ; без кандидатов — первая.
fn marker_active_by_position(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    container: lumen_dom::NodeId,
    targets: &[lumen_dom::NodeId],
    scroll_offsets: &HashMap<u32, [f32; 4]>,
    viewport: Option<MarkerViewport>,
) -> usize {
    let Some(cbox) = find_element_box(root, container) else { return 0 };
    // Viewport-скроллер: `container` — корневой элемент (первый не-Skip
    // ребёнок документного бокса, как в `collect_page_scroll_containers`).
    // Его scrollport — вьюпорт, а не padding box размером с документ:
    // html-бокс дал бы `port == extent` и нулевой диапазон на любой оси,
    // поэтому выбор схлопывался бы к первому маркеру при любом смещении.
    let is_viewport_scroller = root
        .children
        .iter()
        .find(|c| !matches!(c.kind, BoxKind::Skip))
        .is_some_and(|h| h.node == container);
    if is_viewport_scroller && let Some(vp) = viewport {
        return marker_active_in_viewport(root, doc, cbox, targets, vp);
    }
    let clip = padding_box(cbox);
    // Смещения могут быть новее дерева (JS-флаш считает отношения по
    // basis-дереву предыдущего флаша, а `scroll_states` уже видит
    // same-tick `scrollLeft=`) — тогда карта побеждает запечённое в боксе.
    let (scroll_x, scroll_y) = scroll_offsets
        .get(&container.raw())
        .map(|s| (s[0], s[1]))
        .unwrap_or((cbox.scroll_x, cbox.scroll_y));
    // Главная ось — block-направление writing-mode: у `horizontal-tb` это Y,
    // у вертикальных/sideways — X.
    let primary_y = matches!(cbox.style.writing_mode, WritingMode::HorizontalTb);
    let axes = if primary_y { [true, false] } else { [false, true] };
    // `(offset, origin, scrollport, scroll_range)` выбранной оси.
    let mut axis = axes[0];
    let mut geom = (scroll_y, clip.y, clip.height, 0.0f32);
    for &a in &axes {
        let (extent_min, extent_max, port, off, orig) = if a {
            let (min_y, max_y) = scrollable_extent_y(cbox);
            (min_y, max_y, clip.height, scroll_y, clip.y)
        } else {
            let (min_x, max_x) = scrollable_extent_x(cbox);
            (min_x, max_x, clip.width, scroll_x, clip.x)
        };
        let range = extent_max - extent_min - port;
        if range > 0.5 {
            axis = a;
            geom = (off, orig, port, range);
            break;
        }
    }
    let (offset, origin, scrollport, scroll_range) = geom;
    // Scroll-into-view позиции целей вдоль оси (start-align: смещение, при
    // котором начало цели совпадает с началом scrollport). Цели без бокса
    // пропускаются — активный выбор идёт по остальным.
    let mut positions: Vec<Option<f32>> = Vec::with_capacity(targets.len());
    for &t in targets {
        positions.push(target_axis_position(root, doc, t, axis, origin));
    }
    choose_active_marker(positions, offset, scrollport, scroll_range)
}

/// Viewport-скроллер: scrollport — вьюпорт `(0,0,size)`, смещение — прокрутка
/// страницы, extent — [`crate::page_scrollable_extent`] документа. Позиции
/// целей — их документные координаты (начало scrollport при нулевой прокрутке
/// — начало документа).
fn marker_active_in_viewport(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    cbox: &LayoutBox,
    targets: &[lumen_dom::NodeId],
    vp: MarkerViewport,
) -> usize {
    let (extent_w, extent_h) = crate::page_scrollable_extent(root);
    let primary_y = matches!(cbox.style.writing_mode, WritingMode::HorizontalTb);
    let axes = if primary_y { [true, false] } else { [false, true] };
    // `(is_y, extent, port, offset)` выбранной оси.
    let mut axis = axes[0];
    let mut geom = (extent_h, vp.size.1, vp.offset.1);
    for &a in &axes {
        let (extent, port, off) = if a {
            (extent_h, vp.size.1, vp.offset.1)
        } else {
            (extent_w, vp.size.0, vp.offset.0)
        };
        if extent - port > 0.5 {
            axis = a;
            geom = (extent, port, off);
            break;
        }
    }
    let (extent, scrollport, offset) = geom;
    let scroll_range = (extent - scrollport).max(0.0);
    let positions: Vec<Option<f32>> = targets
        .iter()
        .map(|&t| target_axis_position(root, doc, t, axis, 0.0))
        .collect();
    let chosen = choose_active_marker(positions.clone(), offset, scrollport, scroll_range);
    if std::env::var_os("LUMEN_SM_DEBUG").is_some() {
        eprintln!(
            "[vp-active] axis_y={axis} offset={offset} port={scrollport} range={scroll_range} positions={positions:?} chosen={chosen}"
        );
    }
    chosen
}

/// Позиция scroll-цели вдоль оси в координатах её scroll-контейнера:
/// `rect - origin` у element-бокса; у plain inline-цели (своего `LayoutBox`
/// нет, BUG-488) — union её `InlineFrag`-ов, собранный
/// [`inline_target_doc_rect`].
fn target_axis_position(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    target: lumen_dom::NodeId,
    axis_y: bool,
    origin: f32,
) -> Option<f32> {
    if let Some(tb) = find_element_box(root, target) {
        return Some(if axis_y { tb.rect.y - origin } else { tb.rect.x - origin });
    }
    inline_target_doc_rect(root, doc, target)
        .map(|r| if axis_y { r[1] - origin } else { r[0] - origin })
}

/// Документный прямоугольник plain inline-элемента-цели: union фрагментов
/// `InlineRun`-боксов, чьи `source_node`-цепочки через
/// [`crate::clickable::inline_element_ancestors`] ведут к `target`.
/// `None`, когда элемент вовсе не отрисован (display: none и т.п.).
fn inline_target_doc_rect(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    target: lumen_dom::NodeId,
) -> Option<[f32; 4]> {
    let mut out: Option<[f32; 4]> = None;
    let mut stack: Vec<&LayoutBox> = vec![root];
    while let Some(b) = stack.pop() {
        if let BoxKind::InlineRun { lines, .. } = &b.kind {
            // Та же uniform-line-height модель, что у `collect_client_rects`:
            // высота строки — `font_size * line_height` бокса рана.
            let line_h = b.style.font_size * b.style.line_height;
            for (line_idx, line) in lines.iter().enumerate() {
                let line_y = b.rect.y + line_idx as f32 * line_h;
                for frag in line {
                    for span in crate::text_geometry::frag_source_spans(frag) {
                        if !crate::clickable::inline_element_ancestors(
                            doc,
                            span.source_node,
                            b.node,
                        )
                        .contains(&target)
                        {
                            continue;
                        }
                        let fx1 = b.rect.x + frag.x + span.x;
                        let fy1 = line_y;
                        let fx2 = fx1 + span.width;
                        let fy2 = fy1 + line_h;
                        out = Some(match out {
                            None => [fx1, fy1, fx2 - fx1, fy2 - fy1],
                            Some(cur) => {
                                let cx1 = cur[0].min(fx1);
                                let cy1 = cur[1].min(fy1);
                                let cx2 = (cur[0] + cur[2]).max(fx2);
                                let cy2 = (cur[1] + cur[3]).max(fy2);
                                [cx1, cy1, cx2 - cx1, cy2 - cy1]
                            }
                        });
                    }
                }
            }
        }
        stack.extend(b.children.iter());
        stack.extend(b.cv_hidden.iter());
    }
    out
}

/// Хвост позиционного выбора — общий для обычного и viewport-скроллера:
/// §3.1.8 redistribution краёв диапазона и Chromium-выбор
/// `ScrollMarkerChooser::ChooseInternal` по `positions` (start-align
/// scroll-into-view позиции целей вдоль оси), текущему `offset`,
/// `scrollport` и `scroll_range`.
fn choose_active_marker(
    mut positions: Vec<Option<f32>>,
    offset: f32,
    scrollport: f32,
    scroll_range: f32,
) -> usize {
    // §3.1.8 redistribution: недостижимые края диапазона сжимаются в
    // `distribute range = min(scrollport/8, scroll range/2)` у обоих концов.
    let dr = (scrollport / 8.0).min(scroll_range / 2.0);
    if dr > 0.0 {
        let mut before_min = f32::INFINITY;
        let mut after_max = f32::NEG_INFINITY;
        for p in positions.iter().flatten() {
            if *p < dr {
                before_min = before_min.min(*p);
            } else if *p > scroll_range - dr {
                after_max = after_max.max(*p);
            }
        }
        for p in positions.iter_mut().flatten() {
            if *p < dr && dr > before_min {
                *p = (*p - before_min) / (dr - before_min) * dr;
            } else if *p > scroll_range - dr && after_max > scroll_range - dr {
                *p = (*p - (scroll_range - dr)) / (after_max - (scroll_range - dr)) * dr
                    + (scroll_range - dr);
            }
        }
    }
    // Выбор — Chromium `ScrollMarkerChooser::ChooseInternal`: кандидаты по
    // возрастанию позиции; «before» — позиция <= текущего смещения (побеждает
    // наибольшая), «after» — позиция < смещения + полупорта (побеждает
    // наименьшая); after выигрывает только при строго меньшем расстоянии.
    // Первый кандидат всегда становится before-победителем — когда все цели
    // впереди, выбирается ближайшая к текущей позиции.
    let mut order: Vec<(f32, usize)> = positions
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.map(|p| (p, i)))
        .collect();
    order.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
    });
    let half = scrollport / 2.0;
    let intended = offset.abs();
    let mut before: Option<(f32, usize)> = None;
    let mut after: Option<(f32, usize)> = None;
    for &(pos, idx) in &order {
        let pos = pos.abs();
        match before {
            None => before = Some((pos, idx)),
            Some((bp, _)) if pos <= intended && pos > bp => before = Some((pos, idx)),
            _ => {}
        }
        if pos > intended && pos < intended + half && after.is_none_or(|(ap, _)| pos < ap) {
            after = Some((pos, idx));
        }
    }
    match (before, after) {
        (Some((bp, bi)), Some((ap, ai))) => {
            if ap - intended < intended - bp { ai } else { bi }
        }
        (Some((_, bi)), None) => bi,
        (None, Some((_, ai))) => ai,
        (None, None) => 0,
    }
}

/// Цели `::scroll-marker` группы контейнера `container` в flat tree order —
/// `origin.node` каждого `::scroll-marker` бокса, найденного внутри его
/// `::scroll-marker-group` (обход как в [`scroll_marker_relations`]). Пусто,
/// когда группы или маркеров нет. Зовётся шеллом для arrow-навигации
/// (§3.1.9: стрелки на сфокусированном маркере ходят по целям группы).
pub fn scroll_marker_group_order(root: &LayoutBox, container: lumen_dom::NodeId) -> Vec<lumen_dom::NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<&LayoutBox> = vec![root];
    while let Some(b) = stack.pop() {
        let is_group = b.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarkerGroup)
            && b.origin.node == Some(container);
        if is_group {
            let mut tstack: Vec<&LayoutBox> = b.children.iter().rev().collect();
            while let Some(m) = tstack.pop() {
                if m.origin.role == BoxRole::Pseudo(PseudoKind::ScrollMarker)
                    || matches!(m.kind, BoxKind::InlineRun { .. })
                {
                    push_marker_box_targets(m, &mut out);
                    continue;
                }
                tstack.extend(m.children.iter().rev());
            }
            return out;
        }
        stack.extend(b.children.iter());
    }
    out
}

/// Активная цель группы `::scroll-marker` контейнера `container` — явная
/// current-target (как в [`scroll_marker_relations`]) или позиционный выбор
/// ([`marker_active_by_position`]). `None`, когда группы или маркеров нет.
/// Зовётся шеллом при скролле: фокус на маркере следует за новой активной
/// целью (§3.1.8 scroll tracking + §3.3 focus).
pub fn scroll_marker_active_target(
    root: &LayoutBox,
    doc: &lumen_dom::Document,
    container: lumen_dom::NodeId,
    explicit: &HashMap<u32, u32>,
    scroll_offsets: &HashMap<u32, [f32; 4]>,
    viewport: Option<MarkerViewport>,
) -> Option<lumen_dom::NodeId> {
    let targets = scroll_marker_group_order(root, container);
    if targets.is_empty() {
        return None;
    }
    let active_raw = explicit
        .get(&container.raw())
        .copied()
        .filter(|raw| targets.iter().any(|t| t.raw() == *raw));
    let idx = match active_raw {
        Some(raw) => targets.iter().position(|t| t.raw() == raw)?,
        None => marker_active_by_position(root, doc, container, &targets, scroll_offsets, viewport),
    };
    Some(targets[idx])
}

/// CSS Overflow L5 §3.1.9 — сдвиг по группе `::scroll-marker` для стрелки,
/// указывающей в физическую сторону `edge`: `1` — по ходу чтения группы
/// (block-end/inline-end), `-1` — против хода. Порядок группы — flat tree
/// order ([`scroll_marker_group_order`]), совпадающий с порядком чтения.
pub fn scroll_marker_arrow_step(mode: WritingMode, dir: Direction, edge: Edge) -> i8 {
    let (block_start, inline_start) = logical_starts(mode, dir);
    let opposite = |e: Edge| match e {
        Edge::Top => Edge::Bottom,
        Edge::Right => Edge::Left,
        Edge::Bottom => Edge::Top,
        Edge::Left => Edge::Right,
    };
    if edge == opposite(block_start) || edge == opposite(inline_start) {
        1
    } else {
        -1
    }
}

/// Первый element-бокс узла `node` в pre-order (как `find_box_by_node`, но
/// только `BoxRole::Element` — псевдо-боксы делят `node` с родителем и не
/// должны перехватывать поиск).
fn find_element_box(root: &LayoutBox, node: lumen_dom::NodeId) -> Option<&LayoutBox> {
    if root.origin.role == BoxRole::Element && root.node == node {
        return Some(root);
    }
    root.children.iter().find_map(|c| find_element_box(c, node))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logical_starts_follow_writing_mode_and_direction() {
        use Direction::{Ltr, Rtl};
        assert_eq!(logical_starts(WritingMode::HorizontalTb, Ltr), (Edge::Top, Edge::Left));
        assert_eq!(logical_starts(WritingMode::HorizontalTb, Rtl), (Edge::Top, Edge::Right));
        assert_eq!(logical_starts(WritingMode::VerticalRl, Ltr), (Edge::Right, Edge::Top));
        assert_eq!(logical_starts(WritingMode::VerticalLr, Rtl), (Edge::Left, Edge::Bottom));
        assert_eq!(logical_starts(WritingMode::SidewaysLr, Ltr), (Edge::Left, Edge::Bottom));
    }

    /// WPT scroll-target-group-014: `scroll-target-group: auto` на `#nav`,
    /// anchor-маркеры → секции внутри `overflow: scroll` контейнера.
    /// На нулевом смещении `:target-current` — первый маркер.
    #[test]
    fn anchor_relations_pick_current_in_element_scroller() {
        let doc = lumen_html_parser::parse(
            r##"<div id="nav"><a id="a1" href="#s1">1</a><a id="a2" href="#s2">2</a><a id="a3" href="#s3">3</a></div>
               <div id="scroller"><div id="container"><section id="s1"></section><section id="s2"></section><section id="s3"></section></div></div>"##,
        );
        let sheet = lumen_css_parser::parse(
            "#nav{scroll-target-group:auto}#scroller{overflow:scroll;height:400px;width:100px}section{height:600px}",
        );
        let root = crate::box_tree::layout(&doc, &sheet, Size::new(800.0, 600.0));
        let rel = scroll_anchor_marker_relations(&root, &doc, &Default::default(), &Default::default(), None);
        let a1 = doc.find_by_id("a1").unwrap();
        let a2 = doc.find_by_id("a2").unwrap();
        let a3 = doc.find_by_id("a3").unwrap();
        assert_eq!(rel.get(&a1.raw()), Some(&MARKER_CURRENT), "{rel:?}");
        assert_eq!(rel.get(&a2.raw()), Some(&MARKER_AFTER), "{rel:?}");
        assert_eq!(rel.get(&a3.raw()), Some(&MARKER_AFTER), "{rel:?}");

        // Смещение 700 внутри скроллера — активен второй маркер.
        let scroller = doc.find_by_id("scroller").unwrap();
        let s2 = doc.find_by_id("s2").unwrap();
        let mut root2 = root.clone();
        crate::set_scroll_position(&mut root2, scroller, 0.0, 700.0);
        let offsets = scroll_offsets(&root2);
        let rel2 = scroll_anchor_marker_relations(&root2, &doc, &Default::default(), &offsets, None);
        let _ = s2;
        assert_eq!(rel2.get(&a2.raw()), Some(&MARKER_CURRENT), "{rel2:?}");
        assert_eq!(rel2.get(&a1.raw()), Some(&MARKER_BEFORE), "{rel2:?}");
        assert_eq!(rel2.get(&a3.raw()), Some(&MARKER_AFTER), "{rel2:?}");
    }

    /// WPT scroll-target-group-013/012: группа на фиксированном `#wrapper`,
    /// цели — в потоке документа → scroll-контейнер целей — viewport
    /// (корневой элемент). Выбор обязан идти по метрикам вьюпорта
    /// ([`MarkerViewport`]), а не по html-боксу размером с документ.
    #[test]
    fn anchor_relations_pick_current_in_viewport_scroller() {
        let doc = lumen_html_parser::parse(
            r##"<style>#wrapper{position:fixed;scroll-target-group:auto}.item{height:300px;margin:5px}</style>
               <div id="wrapper"><a id="a1" href="#t1">1</a><a id="a2" href="#t2">2</a></div>
               <div class="item" id="t1"></div><div class="item" id="t2"></div>
               <div class="item" id="t3"></div><div class="item" id="t4"></div>"##,
        );
        let sheet = lumen_css_parser::parse(
            "#wrapper{position:fixed;scroll-target-group:auto}.item{height:300px;margin:5px}",
        );
        let vp = Size::new(800.0, 600.0);
        let root = crate::box_tree::layout(&doc, &sheet, vp);
        let a1 = doc.find_by_id("a1").unwrap();
        let a2 = doc.find_by_id("a2").unwrap();
        // Нулевая прокрутка — первый маркер.
        let rel0 = scroll_anchor_marker_relations(
            &root,
            &doc,
            &Default::default(),
            &Default::default(),
            Some(MarkerViewport { size: (vp.width, vp.height), offset: (0.0, 0.0) }),
        );
        assert_eq!(rel0.get(&a1.raw()), Some(&MARKER_CURRENT), "{rel0:?}");
        // Прокрутка к ~300px — второй маркер (позиция t2 ≈ 310).
        let rel1 = scroll_anchor_marker_relations(
            &root,
            &doc,
            &Default::default(),
            &Default::default(),
            Some(MarkerViewport { size: (vp.width, vp.height), offset: (0.0, 320.0) }),
        );
        assert_eq!(rel1.get(&a2.raw()), Some(&MARKER_CURRENT), "{rel1:?}");
        assert_eq!(rel1.get(&a1.raw()), Some(&MARKER_BEFORE), "{rel1:?}");
    }

    /// WPT scroll-target-group-inline-targets: цели — inline `<a>` внутри
    /// скроллера. Позиции должны находиться и при offset=200 активен
    /// второй маркер.
    #[test]
    fn anchor_relations_pick_current_for_inline_targets() {
        let doc = lumen_html_parser::parse(
            r##"<div id="group"><a href="#a">a</a> <a href="#b">b</a></div>
               <div id="scroller"><a id="a">aa</a><div style="height:200px"></div><a id="b">bb</a><div style="height:200px"></div></div>"##,
        );
        let sheet = lumen_css_parser::parse(
            "#group{scroll-target-group:auto}#scroller{height:100px;overflow:auto}",
        );
        let vp = Size::new(800.0, 600.0);
        let mut root = crate::box_tree::layout(&doc, &sheet, vp);
        let scroller = doc.find_by_id("scroller").unwrap();
        crate::set_scroll_position(&mut root, scroller, 0.0, 200.0);
        let offsets = scroll_offsets(&root);
        let rel = scroll_anchor_marker_relations(&root, &doc, &Default::default(), &offsets, None);
        let group = doc.find_by_id("group").unwrap();
        let markers: Vec<_> = doc
            .get(group)
            .children
            .iter()
            .copied()
            .filter(|&c| doc.get(c).element_name().is_some())
            .collect();
        let (ma, mb) = (markers[0], markers[1]);
        assert_eq!(rel.get(&mb.raw()), Some(&MARKER_CURRENT), "{rel:?}");
        assert_eq!(rel.get(&ma.raw()), Some(&MARKER_BEFORE), "{rel:?}");
    }
}
