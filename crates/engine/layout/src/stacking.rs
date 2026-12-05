//! Stacking context model (CSS 2.1 Appendix E + CSS Positioned Layout L3 §9.10).
//!
//! Stacking context — это элемент, формирующий собственный «слой» z-композиции.
//! Внутри контекста дети сортируются по z-index; снаружи контекста его дети
//! не могут оказаться между чужими z-уровнями.
//!
//! Контекст создают (CSS Positioned Layout L3 §9.10):
//! - корневой элемент,
//! - `position: absolute|relative` с z-index ≠ auto,
//! - `position: fixed|sticky` (всегда),
//! - `opacity < 1`,
//! - `transform` / `filter` / `clip-path` ≠ none,
//! - `mix-blend-mode` ≠ normal,
//! - `isolation: isolate`,
//! - `will-change: <stacking-property>` (e.g. `transform`, `opacity`,
//!   `filter`, `position`, `z-index`),
//! - flex/grid item с z-index ≠ auto.
//!
//! `StackingTree::build` строит плоское представление по `&LayoutBox`. Дочерние
//! stacking-контексты сортируются по z-index (`auto` трактуется как 0; stable
//! sort сохраняет древесный порядок для одинаковых z). Сам painting order
//! traversal (CSS 2.1 Appendix E, 7 фаз) — задача P2 п.2A.

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use crate::box_tree::{BoxKind, LayoutBox};
use crate::style::{BackgroundImage, ComputedStyle, ContainFlags, Isolation, MixBlendMode, Position};

/// Идентификатор stacking context-а. Монотонно растёт от 0; 0 = root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct StackingContextId(pub u32);

impl StackingContextId {
    /// Корневой stacking context документа (`<html>`).
    pub const ROOT: Self = Self(0);

    pub fn raw(self) -> u32 {
        self.0
    }
}

/// CSS 2.1 Appendix E — 7-уровневый порядок отрисовки внутри stacking context.
///
/// Внутри одного stacking-контекста элементы рисуются строго в этом порядке,
/// независимо от DOM-порядка. Один и тот же box обычно занимает уровень 1
/// (фон/бордер) и один из уровней 3-6 (содержимое), плюс корневой stacking-
/// context отрисовывается полностью раньше своих descendant-stacking-ов с
/// z-index ≥ 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PaintPhase {
    /// 1. Backgrounds + borders элемента, формирующего stacking context.
    RootBackground,
    /// 2. Дочерние stacking-контексты с отрицательным z-index (упорядочены
    ///    по возрастанию z, ties — по дереву).
    NegativeZ,
    /// 3. Backgrounds + borders блочных in-flow non-positioned потомков.
    BlockBackgrounds,
    /// 4. Floats и их содержимое.
    Floats,
    /// 5. In-flow inline-level non-positioned потомков (текст, inline-боксы).
    InlineContent,
    /// 6. Дочерние stacking-контексты с z-index `auto` (трактуется как 0)
    ///    и positioned-элементы с z-index `auto`.
    PositionedAndZAuto,
    /// 7. Дочерние stacking-контексты с положительным z-index.
    PositiveZ,
    /// 8. Закрывает слои SC (PopTransform / PopOpacity / PopBlendMode / PopFilter
    ///    и т.д.) — эмитится последним, ПОСЛЕ всех дочерних SC. Это гарантирует
    ///    правильное вложение: Push-команды родителя охватывают Push-команды детей.
    CloseLayer,
}

impl PaintPhase {
    /// Порядок обхода Painting Order traversal (CSS 2.1 Appendix E).
    pub const ORDER: [PaintPhase; 8] = [
        PaintPhase::RootBackground,
        PaintPhase::NegativeZ,
        PaintPhase::BlockBackgrounds,
        PaintPhase::Floats,
        PaintPhase::InlineContent,
        PaintPhase::PositionedAndZAuto,
        PaintPhase::PositiveZ,
        PaintPhase::CloseLayer,
    ];
}

/// Один stacking context: владелец-box + z-index + ссылки на дочерние
/// stacking-контексты, отсортированные по z-index (stable sort).
///
/// Phase 0 / Sprint 0: только структура. Заполнение / порядок traversal —
/// P1 п.2A / P2 п.2A.
#[derive(Debug, Clone, Default)]
pub struct StackingContext {
    pub id: StackingContextId,
    /// z-index собственного box-а. `None` = `auto` (для root всегда None).
    pub z_index: Option<i32>,
    /// Дочерние stacking-контексты. Порядок — по возрастанию z (stable),
    /// `auto` идёт между отрицательными и положительными.
    pub children: Vec<StackingContextId>,
}

/// Плоское представление stacking-дерева: вектор `StackingContext` + индексы
/// детей. `contexts[0]` всегда root.
#[derive(Debug, Clone, Default)]
pub struct StackingTree {
    pub contexts: Vec<StackingContext>,
}

impl StackingTree {
    /// Дерево с единственным root-контекстом без детей. Используется в
    /// тестах и как fallback для пустых layout-деревьев.
    pub fn empty_root() -> Self {
        Self {
            contexts: vec![StackingContext {
                id: StackingContextId::ROOT,
                z_index: None,
                children: Vec::new(),
            }],
        }
    }

    /// Построение stacking-дерева из layout-дерева.
    ///
    /// Корневой `LayoutBox` всегда создаёт root stacking context (CSS
    /// Positioned Layout L3 §9.10 п.1). Дальше дерево обходится pre-order:
    /// каждый box проверяется триггерами §9.10 — если создаёт собственный
    /// stacking context, в `contexts` добавляется новая запись, и она же
    /// становится текущим parent SC для своих потомков. Иначе потомки
    /// продолжают принадлежать тому же parent SC.
    ///
    /// После обхода children каждого SC сортируются stable по z-index
    /// (CSS Painting Order L3 §3): negative z, затем `auto` / 0, затем
    /// positive z. Ties — древесный порядок.
    pub fn build(root: &LayoutBox) -> Self {
        let mut tree = Self {
            contexts: vec![StackingContext {
                id: StackingContextId::ROOT,
                z_index: None,
                children: Vec::new(),
            }],
        };
        for child in &root.children {
            walk(child, StackingContextId::ROOT, &mut tree);
        }
        // Stable sort по z (CSS 2.1 Appendix E + Painting Order L3 §3).
        // Каждый SC хранит детей в древесном порядке; сортировка по z с
        // tie-breaking по дереву = stable sort с ключом z_or_zero.
        for ctx_idx in 0..tree.contexts.len() {
            let mut children = std::mem::take(&mut tree.contexts[ctx_idx].children);
            children.sort_by_key(|id| z_sort_key(&tree.contexts[id.0 as usize]));
            tree.contexts[ctx_idx].children = children;
        }
        tree
    }

    pub fn root(&self) -> &StackingContext {
        &self.contexts[0]
    }
}

/// Ключ сортировки SC по z-index. `auto` (None) → 0 (CSS Painting Order L3
/// §3 «auto value is treated as 0»). Возвращает `i32`, чтобы negative-z
/// корректно шли перед positive.
fn z_sort_key(ctx: &StackingContext) -> i32 {
    ctx.z_index.unwrap_or(0)
}

/// CSS Positioned Layout L3 §9.10 — создаёт ли элемент собственный
/// stacking context.
///
/// Триггеры (Phase 0 set):
/// - `position: fixed | sticky` — всегда;
/// - `position: relative | absolute` с явным `z-index` (≠ auto);
/// - `opacity < 1`;
/// - `transform != none` (непустой `Vec<TransformFn>`);
/// - `perspective != none` (CSS Transforms L2 §4: «establishes a stacking
///   context» — проекция детей эмитится обёрткой вокруг всех потомков SC);
/// - `filter != none` (непустой `Vec<FilterFn>`);
/// - `clip-path != none`;
/// - `mask-image != none` (любой слой, CSS Masking L1 §4.1);
/// - `mix-blend-mode != normal`;
/// - `isolation: isolate`;
/// - `will-change` с указанием stacking-свойства (`transform`, `opacity`,
///   `filter`, `position`, `z-index`, `clip-path`, `mask`, `mix-blend-mode`,
///   `isolation`, `perspective`).
///
/// Flex/grid item с `z-index` ≠ auto (Flexbox L1 §4.3, Grid L1 §6.4) — тоже
/// stacking context, даже при `position: static` (`ComputedStyle::is_flex_grid_item`,
/// ставится каскадом по `display` родителя).
pub fn creates_stacking_context(style: &ComputedStyle) -> bool {
    match style.position {
        Position::Fixed | Position::Sticky => return true,
        Position::Relative | Position::Absolute => {
            if style.z_index.is_some() {
                return true;
            }
        }
        // Flexbox L1 §4.3 / Grid L1 §6.4: flex and grid items honour `z-index`
        // even when `position: static` and then paint like a positioned box
        // with a stacking context of its own.
        Position::Static => {
            if style.is_flex_grid_item && style.z_index.is_some() {
                return true;
            }
        }
    }
    if style.opacity < 1.0 {
        return true;
    }
    // CSS Containment L1 §3.2 / §3.3: `contain: layout` and `contain: paint` each establish a
    // stacking context.
    if style.contain.0 & (ContainFlags::LAYOUT.0 | ContainFlags::PAINT.0) != 0 {
        return true;
    }
    if !style.transform.is_empty()
        || style.translate.is_some()
        || style.rotate.is_some()
        || style.scale.is_some()
    {
        return true;
    }
    // CSS Transforms L2 §4: `perspective` other than `none` establishes a
    // stacking context. The paint side relies on it: the perspective
    // projection wraps the box's whole descendant set, child SCs included,
    // via the SC's own root_bg/post slots (`box_layer_ops`).
    if style.perspective.is_some() {
        return true;
    }
    if !style.filter.is_empty() {
        return true;
    }
    // CSS Filter Effects L2 §2 / CSS Compositing L1: a `backdrop-filter` other
    // than `none` creates a stacking context (the element needs an isolated
    // layer to capture and filter the backdrop behind it).
    if !style.backdrop_filter.is_empty() {
        return true;
    }
    if style.clip_path.is_some() {
        return true;
    }
    // CSS Masking L1 §4.1: a computed `mask-image` other than `none` (any layer)
    // establishes a stacking context — descendants, positioned ones included,
    // are painted inside the mask group instead of escaping it.
    if style.mask_layers.iter().any(|l| !matches!(l.image, BackgroundImage::None)) {
        return true;
    }
    if style.mix_blend_mode != MixBlendMode::Normal {
        return true;
    }
    if style.isolation == Isolation::Isolate {
        return true;
    }
    if style.will_change.iter().any(|s| is_stacking_will_change(s)) {
        return true;
    }
    false
}

/// Проверка ident-а из `will-change` — называет ли он property, которое
/// при non-initial значении создаёт stacking context. Per CSS Will Change L1
/// §3 «If any non-initial value of a property would cause the element to
/// generate a stacking context, [...] specifying that property in will-change
/// must create a stacking context on the element».
fn is_stacking_will_change(ident: &str) -> bool {
    matches!(
        ident.trim().to_ascii_lowercase().as_str(),
        "transform"
            | "opacity"
            | "filter"
            | "position"
            | "z-index"
            | "clip-path"
            | "mask"
            | "mix-blend-mode"
            | "isolation"
            | "perspective"
    )
}

/// Анонимные / неучаствующие в layout box-ы не имеют DOM-элемента, к
/// которому может быть привязан собственный stacking context — их стиль
/// клонируется от родителя (включая non-inherited вроде `opacity`), и
/// если бы мы их учитывали, каждый текстовый InlineRun под opacity:0.5
/// порождал бы фантомный SC. Замечание: реальный DOM-элемент над таким
/// InlineRun-ом уже создаёт SC.
pub fn box_can_own_stacking_context(b: &LayoutBox) -> bool {
    matches!(
        b.kind,
        BoxKind::Block | BoxKind::FlowRoot | BoxKind::Table | BoxKind::Image { .. } | BoxKind::Canvas { .. } | BoxKind::Video { .. } | BoxKind::Iframe { .. } | BoxKind::Audio { .. } | BoxKind::FormControl { .. }
    )
}

/// CSS 2.1 Appendix E, step 8: a `position: relative | absolute` element with
/// `z-index: auto` does **not** create a stacking context, but it is painted
/// as if it did — atomically, in the «z-index: auto/0 and positioned
/// descendants» layer of the nearest real stacking context, i.e. above every
/// in-flow non-positioned box of that context regardless of DOM order.
///
/// Such a box gets its own node and paint bucket (`owns_paint_layer`) while the
/// stacking contexts and `z-index`ed descendants inside it stay children of the
/// *enclosing* context (`walk`), so their z-order is resolved there. Its own
/// `opacity`/`transform` triggers are absent by definition (they would have made
/// it a real context). `fixed`/`sticky` are always real contexts
/// (`creates_stacking_context`).
pub fn is_positioned_layer_auto(style: &ComputedStyle) -> bool {
    matches!(style.position, Position::Relative | Position::Absolute)
        && style.z_index.is_none()
        && !creates_stacking_context(style)
}

/// True when the box is painted in a layer of its own: a real stacking
/// context owner or a positioned `z-index: auto` box ([`is_positioned_layer_auto`]).
/// `StackingTree::build`, the display-list bucket walk and hit testing all key
/// on this one predicate so they enumerate the layers in the same order.
pub fn owns_paint_layer(b: &LayoutBox) -> bool {
    box_can_own_stacking_context(b)
        && (creates_stacking_context(&b.style) || is_positioned_layer_auto(&b.style))
}

/// Order-modified document order дочерних боксов flex/grid-контейнера
/// (CSS Flexbox L1 §5.4, CSS Grid L1 §6.3: `order` меняет и порядок
/// отрисовки, и порядок hit-теста, не только раскладку).
///
/// `Some(idx)` — индексы `b.children` в порядке отрисовки (стабильная
/// сортировка по `order`, ничья — порядок DOM). `None` — порядок DOM уже
/// верен: `b` не flex/grid-контейнер либо у всех детей одинаковый `order`.
/// Дерево боксов остаётся в порядке DOM (на нём держатся graft и
/// инкрементальный layout), поэтому потребители paint-порядка — stacking-дерево,
/// display-list builder, hit-test — обязаны ходить по детям через этот helper.
pub fn paint_child_order(b: &LayoutBox) -> Option<Vec<usize>> {
    use crate::style::Display;
    if !matches!(b.style.display, Display::Flex | Display::InlineFlex | Display::Grid | Display::InlineGrid) {
        return None;
    }
    let first = b.children.first()?.style.order;
    if b.children.iter().all(|c| c.style.order == first) {
        return None;
    }
    let mut idx: Vec<usize> = (0..b.children.len()).collect();
    idx.sort_by_key(|&i| b.children[i].style.order);
    Some(idx)
}

/// Pre-order обход layout-дерева с накоплением stacking-контекстов —
/// explicit heap-stack (LAYOUT-2 срез 2), not native recursion: nothing after
/// the loop over `children` reads a value the walk produced, so this is the
/// same safe mechanical class LAYOUT-1 already converted. Document order is
/// load-bearing (the stable z-sort in `StackingTree::build` uses tree order
/// as its tie-break), so children are pushed in reverse to keep the LIFO
/// stack's pop order identical to the old left-to-right recursion.
fn walk(root: &LayoutBox, root_sc: StackingContextId, tree: &mut StackingTree) {
    let mut stack: Vec<(&LayoutBox, StackingContextId)> = vec![(root, root_sc)];
    while let Some((b, parent_sc)) = stack.pop() {
        // A positioned `z-index: auto` box gets a node (its own paint layer) but is
        // not a stacking context: its descendants' contexts stay children of
        // `parent_sc`, so their z-order is resolved against the enclosing context.
        let current_sc = if owns_paint_layer(b) {
            let new_id = StackingContextId(tree.contexts.len() as u32);
            tree.contexts.push(StackingContext {
                id: new_id,
                z_index: b.style.z_index,
                children: Vec::new(),
            });
            tree.contexts[parent_sc.0 as usize].children.push(new_id);
            if creates_stacking_context(&b.style) { new_id } else { parent_sc }
        } else {
            parent_sc
        };
        // WICG html-in-canvas (BUG-1798): children of `<canvas layoutsubtree>`
        // are laid out for `drawElementImage` only — the page never paints them,
        // so they enter neither a stacking context nor a paint bucket. The
        // canvas box itself keeps its replaced-element paint above.
        if matches!(b.kind, BoxKind::Canvas { layout_subtree: true, .. }) {
            continue;
        }
        match paint_child_order(b) {
            Some(order) => {
                for &i in order.iter().rev() {
                    stack.push((&b.children[i], current_sc));
                }
            }
            None => {
                for child in b.children.iter().rev() {
                    stack.push((child, current_sc));
                }
            }
        }
    }
}

/// Painting order — линейная последовательность пар `(StackingContextId,
/// PaintPhase)`, в которой compositor / rasterizer обходит дерево. Один
/// сериализованный порядок paint, готовый к feed-у в display list builder.
///
/// Каждая запись интерпретируется как «нарисовать SC при этой фазе»:
/// - `RootBackground` (1) — собственный фон/бордеры SC-owner-а.
/// - `BlockBackgrounds` (3) — фоны/бордеры блочных in-flow non-positioned
///   потомков внутри этого SC.
/// - `Floats` (4) — float-потомки.
/// - `InlineContent` (5) — inline-level non-positioned потомки.
///
/// Фазы `NegativeZ` / `PositionedAndZAuto` / `PositiveZ` (2 / 6 / 7) — это
/// «места рекурсии в дочерние SC»; в выводе `from_tree` они **не появляются**
/// сами по себе, но соответствующие child-SC steps вставлены между
/// «paint-meaningful» фазами родителя в правильном порядке. То есть:
/// `[parent.RootBackground, ...neg children fully painted..., parent.BlockBackgrounds,
///  parent.Floats, parent.InlineContent, ...auto/0 children..., ...positive children...]`.
#[derive(Debug, Clone, Default)]
pub struct PaintOrder {
    pub steps: Vec<(StackingContextId, PaintPhase)>,
}

impl PaintOrder {
    /// Строит painting order по CSS 2.1 Appendix E + CSS Painting Order L3 §3.
    ///
    /// Рекурсивный обход stacking-дерева:
    /// - Для каждого SC сначала эмитим `RootBackground`;
    /// - затем разворачиваем все child-SC с отрицательным z-index (`children`
    ///   уже отсортированы stable по z в `StackingTree::build`, так что
    ///   достаточно фильтра по знаку);
    /// - эмитим `BlockBackgrounds` + `Floats` + `InlineContent` собственного SC;
    /// - разворачиваем child-SC с z-index `auto` / 0;
    /// - разворачиваем child-SC с положительным z-index.
    ///
    /// Layout-уровень разбиения boxes по фазам 3/4/5 (block vs float vs inline)
    /// — отдельная забота renderer-а: ему нужно walk-нуть `LayoutBox`-tree,
    /// отфильтровать по SC-принадлежности и `display`/`float` свойствам.
    /// Здесь даём только SC-уровневую последовательность.
    pub fn from_tree(tree: &StackingTree) -> Self {
        let mut steps = Vec::new();
        if !tree.contexts.is_empty() {
            paint_sc(tree, StackingContextId::ROOT, &mut steps);
        }
        Self { steps }
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }
}

/// Эмитит paint-фазы одного SC, рекурсивно разворачивая child-SC.
/// Children уже отсортированы stable по z в `StackingTree::build` —
/// мы только фильтруем по знаку z, не пере-сортируем.
fn paint_sc(
    tree: &StackingTree,
    sc_id: StackingContextId,
    out: &mut Vec<(StackingContextId, PaintPhase)>,
) {
    let sc = &tree.contexts[sc_id.0 as usize];

    out.push((sc_id, PaintPhase::RootBackground));

    // Phase 2: child-SC с z < 0 (в z-order, ties — древесный порядок).
    for &child_id in &sc.children {
        if tree.contexts[child_id.0 as usize]
            .z_index
            .is_some_and(|z| z < 0)
        {
            paint_sc(tree, child_id, out);
        }
    }

    // Phases 3, 4, 5: собственные блочные / float / inline-потомки.
    out.push((sc_id, PaintPhase::BlockBackgrounds));
    out.push((sc_id, PaintPhase::Floats));
    out.push((sc_id, PaintPhase::InlineContent));

    // Phase 6: child-SC с z `auto` (None) или 0.
    for &child_id in &sc.children {
        let z = tree.contexts[child_id.0 as usize].z_index;
        if z.is_none() || z == Some(0) {
            paint_sc(tree, child_id, out);
        }
    }

    // Phase 7: child-SC с z > 0.
    for &child_id in &sc.children {
        if tree.contexts[child_id.0 as usize]
            .z_index
            .is_some_and(|z| z > 0)
        {
            paint_sc(tree, child_id, out);
        }
    }

    // Phase 8: закрываем слои этого SC. Должен идти ПОСЛЕ всех дочерних SC,
    // чтобы Pop-команды родителя (PopTransform, PopOpacity и т.д.) охватывали
    // дочерние Push-команды — иначе вложенные transforms не компонуются (BUG-139).
    out.push((sc_id, PaintPhase::CloseLayer));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::box_tree::layout;
    use lumen_core::geom::Size;

    fn build_tree(html: &str, css: &str) -> StackingTree {
        let doc = lumen_html_parser::parse(html);
        let sheet = lumen_css_parser::parse(css);
        let root = layout(&doc, &sheet, Size::new(800.0, 600.0));
        StackingTree::build(&root)
    }

    #[test]
    fn root_id_is_zero() {
        assert_eq!(StackingContextId::ROOT.raw(), 0);
    }

    #[test]
    fn empty_tree_has_only_root() {
        let tree = StackingTree::empty_root();
        assert_eq!(tree.contexts.len(), 1);
        assert_eq!(tree.root().id, StackingContextId::ROOT);
        assert!(tree.root().children.is_empty());
        assert_eq!(tree.root().z_index, None);
    }

    #[test]
    fn paint_order_has_eight_phases() {
        assert_eq!(PaintPhase::ORDER.len(), 8);
        // Phases отсортированы возрастающе (Ord-совместимость).
        let mut sorted = PaintPhase::ORDER;
        sorted.sort();
        assert_eq!(sorted, PaintPhase::ORDER);
    }

    #[test]
    fn paint_order_from_root_only_emits_five_phases() {
        // Без child-SC: root эмитит RB / BB / F / IC / CloseLayer.
        // Фазы NegativeZ / PositionedAndZAuto / PositiveZ — маркеры рекурсии
        // в child-SC; в выводе не появляются, если детей нет.
        let tree = StackingTree::empty_root();
        let order = PaintOrder::from_tree(&tree);
        assert_eq!(
            order.steps,
            vec![
                (StackingContextId::ROOT, PaintPhase::RootBackground),
                (StackingContextId::ROOT, PaintPhase::BlockBackgrounds),
                (StackingContextId::ROOT, PaintPhase::Floats),
                (StackingContextId::ROOT, PaintPhase::InlineContent),
                (StackingContextId::ROOT, PaintPhase::CloseLayer),
            ]
        );
    }

    /// Хелпер для построения тестовых деревьев без layout: вручную набираем
    /// `StackingContext`-ы с заданными z и parent-ссылками.
    fn build_synthetic_tree(z_per_sc: &[Option<i32>], children_per_sc: &[Vec<u32>]) -> StackingTree {
        assert_eq!(z_per_sc.len(), children_per_sc.len());
        let contexts = z_per_sc
            .iter()
            .zip(children_per_sc.iter())
            .enumerate()
            .map(|(i, (z, children))| StackingContext {
                id: StackingContextId(i as u32),
                z_index: *z,
                children: children.iter().map(|&c| StackingContextId(c)).collect(),
            })
            .collect();
        StackingTree { contexts }
    }

    #[test]
    fn negative_z_child_painted_after_root_background() {
        // root (z=None) → один child с z=-1
        // root.RB → neg(RB/BB/F/IC/CL) → root.BB/F/IC/CL
        // CloseLayer в neg приходит до root.BB — neg полностью завёрнут в root.
        let tree = build_synthetic_tree(&[None, Some(-1)], &[vec![1], vec![]]);
        let order = PaintOrder::from_tree(&tree);
        let root = StackingContextId::ROOT;
        let neg = StackingContextId(1);
        assert_eq!(
            order.steps,
            vec![
                (root, PaintPhase::RootBackground),
                (neg,  PaintPhase::RootBackground),
                (neg,  PaintPhase::BlockBackgrounds),
                (neg,  PaintPhase::Floats),
                (neg,  PaintPhase::InlineContent),
                (neg,  PaintPhase::CloseLayer),
                (root, PaintPhase::BlockBackgrounds),
                (root, PaintPhase::Floats),
                (root, PaintPhase::InlineContent),
                (root, PaintPhase::CloseLayer),
            ]
        );
    }

    #[test]
    fn positive_z_child_painted_after_root_inline_content() {
        // root → один child с z=1
        // root.RB/BB/F/IC → pos(RB/BB/F/IC/CL) → root.CL
        // root.CloseLayer ПОСЛЕ pos — pos завёрнут в root.
        let tree = build_synthetic_tree(&[None, Some(1)], &[vec![1], vec![]]);
        let order = PaintOrder::from_tree(&tree);
        let root = StackingContextId::ROOT;
        let pos = StackingContextId(1);
        assert_eq!(
            order.steps,
            vec![
                (root, PaintPhase::RootBackground),
                (root, PaintPhase::BlockBackgrounds),
                (root, PaintPhase::Floats),
                (root, PaintPhase::InlineContent),
                (pos,  PaintPhase::RootBackground),
                (pos,  PaintPhase::BlockBackgrounds),
                (pos,  PaintPhase::Floats),
                (pos,  PaintPhase::InlineContent),
                (pos,  PaintPhase::CloseLayer),
                (root, PaintPhase::CloseLayer),
            ]
        );
    }

    #[test]
    fn auto_z_child_painted_in_phase_six() {
        // root → один child с z=None (auto). Phase 6: auto и 0 идут вместе
        // ПОСЛЕ inline content родителя, но ДО root.CloseLayer.
        let tree = build_synthetic_tree(&[None, None], &[vec![1], vec![]]);
        let order = PaintOrder::from_tree(&tree);
        // root(RB/BB/F/IC) → child(RB/BB/F/IC/CL) → root(CL) = 10 steps
        assert_eq!(order.len(), 10);
        assert_eq!(order.steps[3].1, PaintPhase::InlineContent);
        assert_eq!(order.steps[4].0, StackingContextId(1));
        assert_eq!(order.steps[4].1, PaintPhase::RootBackground);
        // root.CloseLayer comes AFTER child's last step
        assert_eq!(order.steps[9], (StackingContextId::ROOT, PaintPhase::CloseLayer));
    }

    #[test]
    fn zero_z_child_painted_same_phase_as_auto() {
        // CSS Painting Order L3 §3: `auto value is treated as 0`. Дети с
        // z=0 и z=None оба идут в фазе 6 родителя.
        let tree = build_synthetic_tree(&[None, Some(0)], &[vec![1], vec![]]);
        let order = PaintOrder::from_tree(&tree);
        assert_eq!(order.steps[4].0, StackingContextId(1));
        assert_eq!(order.steps[4].1, PaintPhase::RootBackground);
    }

    #[test]
    fn mixed_z_children_ordered_negative_auto_positive() {
        // root c тремя детьми: neg(z=-1), auto(z=None), pos(z=2).
        // children_per_sc сохраняет порядок, в котором мы их добавляем —
        // именно так StackingTree::build делает stable sort.
        // Порядок с CloseLayer:
        //  root.RB → neg(RB/BB/F/IC/CL) → root.BB/F/IC → auto(RB/BB/F/IC/CL) → pos(RB/BB/F/IC/CL) → root.CL
        //  1      +    5                  +    3         +       5              +        5            +   1  = 20
        let tree = build_synthetic_tree(
            &[None, Some(-1), None, Some(2)],
            &[vec![1, 2, 3], vec![], vec![], vec![]],
        );
        let order = PaintOrder::from_tree(&tree);
        let root = StackingContextId::ROOT;
        let neg  = StackingContextId(1);
        let auto = StackingContextId(2);
        let pos  = StackingContextId(3);
        assert_eq!(order.steps[0], (root, PaintPhase::RootBackground));
        // negative-z child block (5 phases)
        assert_eq!(order.steps[1], (neg, PaintPhase::RootBackground));
        assert_eq!(order.steps[2], (neg, PaintPhase::BlockBackgrounds));
        assert_eq!(order.steps[3], (neg, PaintPhase::Floats));
        assert_eq!(order.steps[4], (neg, PaintPhase::InlineContent));
        assert_eq!(order.steps[5], (neg, PaintPhase::CloseLayer));
        // own block/float/inline (3 phases)
        assert_eq!(order.steps[6],  (root, PaintPhase::BlockBackgrounds));
        assert_eq!(order.steps[7],  (root, PaintPhase::Floats));
        assert_eq!(order.steps[8],  (root, PaintPhase::InlineContent));
        // auto child block (5 phases)
        assert_eq!(order.steps[9],  (auto, PaintPhase::RootBackground));
        assert_eq!(order.steps[13], (auto, PaintPhase::CloseLayer));
        // pos full (5 phases)
        assert_eq!(order.steps[14], (pos, PaintPhase::RootBackground));
        assert_eq!(order.steps[18], (pos, PaintPhase::CloseLayer));
        // root.CL last
        assert_eq!(order.steps[19], (root, PaintPhase::CloseLayer));
        assert_eq!(order.len(), 20);
    }

    #[test]
    fn nested_child_sc_recurses_correctly() {
        // root → child(z=1) → grandchild(z=-1).
        // Порядок с CloseLayer:
        //  root(RB/BB/F/IC) → child(RB) → grand(RB/BB/F/IC/CL) → child(BB/F/IC/CL) → root(CL)
        //  4               +    1      +           5            +       4            +    1    = 15
        let tree = build_synthetic_tree(
            &[None, Some(1), Some(-1)],
            &[vec![1], vec![2], vec![]],
        );
        let order = PaintOrder::from_tree(&tree);
        let root  = StackingContextId::ROOT;
        let child = StackingContextId(1);
        let grand = StackingContextId(2);
        // root's own phases come first (child has z=1 → phase 7)
        assert_eq!(order.steps[0], (root, PaintPhase::RootBackground));
        assert_eq!(order.steps[3], (root, PaintPhase::InlineContent));
        assert_eq!(order.steps[4], (child, PaintPhase::RootBackground));
        // grandchild (z=-1) вклинивается сразу после child.RB
        assert_eq!(order.steps[5], (grand, PaintPhase::RootBackground));
        assert_eq!(order.steps[9], (grand, PaintPhase::CloseLayer));
        // child's own block/float/inline после grandchild
        assert_eq!(order.steps[10], (child, PaintPhase::BlockBackgrounds));
        assert_eq!(order.steps[11], (child, PaintPhase::Floats));
        assert_eq!(order.steps[12], (child, PaintPhase::InlineContent));
        assert_eq!(order.steps[13], (child, PaintPhase::CloseLayer));
        // root.CL last
        assert_eq!(order.steps[14], (root, PaintPhase::CloseLayer));
        assert_eq!(order.len(), 15);
    }

    #[test]
    fn empty_tree_emits_no_steps() {
        // Деградирующий случай: contexts вообще пустой (например, layout
        // не отработал). Ничего эмитить нельзя — нет даже root-а.
        let tree = StackingTree { contexts: vec![] };
        let order = PaintOrder::from_tree(&tree);
        assert!(order.is_empty());
    }

    #[test]
    fn real_document_with_opacity_paints_child_after_root_inline() {
        // E2E через layout: `<div style="opacity:0.5">x</div>` — div создаёт
        // SC (z=None → phase 6). Дочерний SC рисуется после root.IC, root.CL последним.
        let tree = build_tree(
            "<div>x</div>",
            "div { opacity: 0.5; }",
        );
        let order = PaintOrder::from_tree(&tree);
        // root + 1 child SC, всего 10 steps (5 + 5).
        assert_eq!(tree.contexts.len(), 2);
        assert_eq!(order.len(), 10);
        // root inline content на 4-й позиции, дочерний SC начинается с 5-й.
        assert_eq!(
            order.steps[3],
            (StackingContextId::ROOT, PaintPhase::InlineContent)
        );
        assert_eq!(
            order.steps[4].1,
            PaintPhase::RootBackground,
            "child SC начинается с RootBackground"
        );
        assert_eq!(order.steps[4].0, StackingContextId(1));
        // root.CloseLayer — последний, ПОСЛЕ child SC
        assert_eq!(
            order.steps[9],
            (StackingContextId::ROOT, PaintPhase::CloseLayer)
        );
    }

    #[test]
    fn document_without_triggers_has_only_root() {
        // Простая страница без триггеров — все боксы остаются в root SC.
        let tree = build_tree("<p>a</p><p>b</p>", "");
        assert_eq!(tree.contexts.len(), 1);
        assert!(tree.root().children.is_empty());
    }

    #[test]
    fn opacity_lt_one_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { opacity: 0.5; }");
        assert_eq!(tree.contexts.len(), 2);
        assert_eq!(tree.root().children.len(), 1);
        let child = &tree.contexts[1];
        assert_eq!(child.z_index, None);
    }

    #[test]
    fn opacity_one_does_not_create_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { opacity: 1; }");
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn transform_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { transform: rotate(45deg); }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn perspective_creates_stacking_context() {
        // CSS Transforms L2 §4: perspective other than `none` establishes a SC.
        let tree = build_tree("<div>x</div>", "div { perspective: 300px; }");
        assert_eq!(tree.contexts.len(), 2);
        let none = build_tree("<div>x</div>", "div { perspective: none; }");
        assert_eq!(none.contexts.len(), 1);
    }

    #[test]
    fn filter_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { filter: blur(2px); }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn mask_image_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { mask-image: linear-gradient(black, black); }");
        assert_eq!(tree.contexts.len(), 2);
        // `mask-image: none` (and a lone `mask-repeat`) does not.
        let tree = build_tree("<div>x</div>", "div { mask-image: none; mask-repeat: no-repeat; }");
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn clip_path_creates_stacking_context() {
        let tree = build_tree(
            "<div>x</div>",
            "div { clip-path: circle(50px at 50px 50px); }",
        );
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn backdrop_filter_creates_stacking_context() {
        // CSS Filter Effects L2 §2: backdrop-filter != none creates a stacking
        // context (regression: the trigger was missing, so the paint layer-ops
        // dropped PushBackdropFilter — empty display list for backdrop-only divs).
        let tree = build_tree("<div>x</div>", "div { backdrop-filter: blur(8px); }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn isolation_isolate_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { isolation: isolate; }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn isolation_auto_does_not_create_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { isolation: auto; }");
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn mix_blend_mode_non_normal_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { mix-blend-mode: multiply; }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn position_static_with_z_index_ignored() {
        // z-index применяется только к positioned (или flex/grid-item) — на
        // static-боксах он по spec игнорируется.
        let tree = build_tree("<div>x</div>", "div { z-index: 5; }");
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn flex_item_with_z_index_creates_stacking_context_without_position() {
        // Flexbox L1 §4.3: `z-index` applies to a static flex item.
        let tree = build_tree(
            "<div id=c><p>x</p></div>",
            "#c { display: flex; } p { z-index: 3; }",
        );
        assert_eq!(tree.contexts.len(), 2);
        assert_eq!(tree.contexts[1].z_index, Some(3));
    }

    #[test]
    fn grid_item_with_z_index_creates_stacking_context_without_position() {
        // Grid L1 §6.4: same for a static grid item.
        let tree = build_tree(
            "<div id=c><p>x</p></div>",
            "#c { display: grid; } p { z-index: -1; }",
        );
        assert_eq!(tree.contexts.len(), 2);
        assert_eq!(tree.contexts[1].z_index, Some(-1));
    }

    #[test]
    fn flex_item_with_z_index_auto_is_no_stacking_context() {
        let tree = build_tree("<div id=c><p>x</p></div>", "#c { display: flex; } p { z-index: auto; }");
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn grandchild_of_flex_container_ignores_z_index() {
        // Only direct children are items; `is_flex_grid_item` is not inherited.
        let tree = build_tree(
            "<div id=c><p><span style=\"display:block\">x</span></p></div>",
            "#c { display: flex; } span { z-index: 3; }",
        );
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn position_relative_with_z_index_creates_stacking_context() {
        let tree = build_tree(
            "<div>x</div>",
            "div { position: relative; z-index: 5; }",
        );
        assert_eq!(tree.contexts.len(), 2);
        assert_eq!(tree.contexts[1].z_index, Some(5));
    }

    #[test]
    fn position_relative_without_z_index_does_not_create_stacking_context() {
        let doc = lumen_html_parser::parse("<div>x</div>");
        let sheet = lumen_css_parser::parse("div { position: relative; }");
        let root = layout(&doc, &sheet, Size::new(800.0, 600.0));
        let mut stack = vec![&root];
        let mut found = None;
        while let Some(b) = stack.pop() {
            if b.style.position == Position::Relative && box_can_own_stacking_context(b) {
                found = Some(b);
            }
            stack.extend(b.children.iter());
        }
        let div = found.expect("positioned div");
        assert!(!creates_stacking_context(&div.style));
        // …but it is a paint layer of its own (App. E step 8): one node, z auto.
        assert!(owns_paint_layer(div));
        let tree = StackingTree::build(&root);
        assert_eq!(tree.contexts.len(), 2);
        assert_eq!(tree.contexts[1].z_index, None);
    }

    #[test]
    fn positioned_auto_layer_is_not_a_parent_of_inner_contexts() {
        // `.p` is positioned z-auto (a layer, not a context); the `z-index: 5`
        // box inside it is resolved against the enclosing (root) context, so
        // both nodes are children of the root and the inner one is not nested.
        let html = r#"<div class="p"><div class="z">x</div></div>"#;
        let css = ".p { position: relative; } .z { position: relative; z-index: 5; }";
        let tree = build_tree(html, css);
        assert_eq!(tree.contexts.len(), 3);
        assert_eq!(tree.root().children.len(), 2);
        assert!(tree.contexts[1].children.is_empty());
        let z: Vec<Option<i32>> =
            tree.root().children.iter().map(|id| tree.contexts[id.0 as usize].z_index).collect();
        assert_eq!(z, vec![None, Some(5)]);
    }

    #[test]
    fn positioned_auto_layer_paints_after_in_flow_siblings_in_dom_order() {
        // An absolute z-auto box that precedes an in-flow sibling in the DOM
        // still lands in phase 6, after the sibling's phase 3-5 content.
        let html = r#"<div class="a"></div><div class="f">x</div>"#;
        let css = ".a { position: absolute; }";
        let tree = build_tree(html, css);
        let order = PaintOrder::from_tree(&tree);
        let root_content = order
            .steps
            .iter()
            .position(|&(id, ph)| id == StackingContextId::ROOT && ph == PaintPhase::InlineContent)
            .unwrap();
        let layer = order
            .steps
            .iter()
            .position(|&(id, ph)| id.0 == 1 && ph == PaintPhase::RootBackground)
            .unwrap();
        assert!(layer > root_content);
    }

    #[test]
    fn position_fixed_creates_stacking_context_even_without_z_index() {
        let tree = build_tree("<div>x</div>", "div { position: fixed; }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn will_change_transform_creates_stacking_context() {
        let tree = build_tree("<div>x</div>", "div { will-change: transform; }");
        assert_eq!(tree.contexts.len(), 2);
    }

    #[test]
    fn will_change_color_does_not_create_stacking_context() {
        // color — не stacking-property, will-change на нём не создаёт SC.
        let tree = build_tree("<div>x</div>", "div { will-change: color; }");
        assert_eq!(tree.contexts.len(), 1);
    }

    #[test]
    fn nested_stacking_contexts_form_hierarchy() {
        // .outer создаёт SC (opacity); .inner — тоже (transform).
        // Дерево: root → outer → inner.
        let html = r#"<div class="outer"><div class="inner">x</div></div>"#;
        let css = ".outer { opacity: 0.5; } .inner { transform: scale(2); }";
        let tree = build_tree(html, css);
        assert_eq!(tree.contexts.len(), 3);
        // root → [outer]
        assert_eq!(tree.root().children.len(), 1);
        let outer_id = tree.root().children[0];
        // outer → [inner]
        assert_eq!(tree.contexts[outer_id.0 as usize].children.len(), 1);
    }

    #[test]
    fn descendant_without_trigger_attaches_to_nearest_ancestor_sc() {
        // .outer создаёт SC; .inner — нет. .inner всё равно «прилипает» к
        // outer-SC, но как обычный box, не как child SC.
        let html = r#"<div class="outer"><div class="inner">x</div></div>"#;
        let css = ".outer { opacity: 0.5; }";
        let tree = build_tree(html, css);
        // SC: root + outer.
        assert_eq!(tree.contexts.len(), 2);
        let outer = &tree.contexts[1];
        // outer не имеет child SC — inner унаследовал outer-SC, но без
        // создания собственного.
        assert!(outer.children.is_empty());
    }

    #[test]
    fn children_sorted_by_z_index_with_stable_order() {
        // Три SC с z 10, -5, 3 → ожидаем порядок: -5, 3, 10.
        let html = r#"<div class="a"></div><div class="b"></div><div class="c"></div>"#;
        let css = "
            div { position: relative; }
            .a { z-index: 10; }
            .b { z-index: -5; }
            .c { z-index: 3; }
        ";
        let tree = build_tree(html, css);
        assert_eq!(tree.root().children.len(), 3);
        let z: Vec<i32> = tree
            .root()
            .children
            .iter()
            .map(|id| tree.contexts[id.0 as usize].z_index.unwrap_or(0))
            .collect();
        assert_eq!(z, vec![-5, 3, 10]);
    }

    #[test]
    fn auto_z_treated_as_zero_in_sort() {
        // Три SC: opacity-trigger (z=auto → 0), positioned z=-1, positioned z=+1.
        // Порядок должен быть: -1, auto/0, +1.
        let html = r#"<div class="neg"></div><div class="auto"></div><div class="pos"></div>"#;
        let css = "
            .neg { position: relative; z-index: -1; }
            .auto { opacity: 0.5; }
            .pos { position: relative; z-index: 1; }
        ";
        let tree = build_tree(html, css);
        assert_eq!(tree.root().children.len(), 3);
        let z: Vec<Option<i32>> = tree
            .root()
            .children
            .iter()
            .map(|id| tree.contexts[id.0 as usize].z_index)
            .collect();
        assert_eq!(z, vec![Some(-1), None, Some(1)]);
    }

    #[test]
    fn stable_sort_preserves_tree_order_for_equal_z() {
        // Два SC с одинаковым z=5 — порядок в дереве должен сохраниться
        // (a перед b), так как stable sort.
        let html = r#"<div class="a"></div><div class="b"></div>"#;
        let css = "
            div { position: relative; z-index: 5; }
        ";
        let tree = build_tree(html, css);
        assert_eq!(tree.root().children.len(), 2);
        // Сравниваем по тому, какой LayoutBox-узел они представляют — но
        // у нас в SC нет ссылки на узел; полагаемся на порядок создания:
        // первый child вставлен раньше → имеет меньший id.
        let ids: Vec<u32> = tree.root().children.iter().map(|id| id.0).collect();
        assert!(ids[0] < ids[1], "expected stable order, got {ids:?}");
    }
}
