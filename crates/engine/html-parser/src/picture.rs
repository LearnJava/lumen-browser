//! Picker для `<picture>` элемента и одиночного `<img>` с `srcset` (HTML5
//! §4.8.4.4 «The picture element» + §4.8.4.3.7 «Updating the source set»).
//!
//! Алгоритм для `<picture>` (упрощённый):
//!  1. Walk дочерних узлов picture-элемента в source-order.
//!  2. Для каждого `<source>`:
//!     * пропустить, если у него нет атрибута `srcset`;
//!     * пропустить, если `type` задан и не входит в `supported_types`;
//!     * пропустить, если `media` задан и не матчит viewport;
//!     * иначе попытаться выбрать кандидата из `srcset` + `sizes`. Если
//!       picker отдал URL — это финальный результат.
//!  3. Если ни один `<source>` не подошёл — fallback на первый `<img>`
//!     ребёнок: `pick_img_source` поверх его `srcset`/`sizes`/`src`.
//!  4. Если ни `<source>`, ни `<img>` не дают результата — `None`.
//!
//! Phase 0: `media`-парсер у нас разделяет тот же AST, что и для
//! `sizes`-атрибута (см. [`crate::srcset::parse_media_condition`]) —
//! поддерживаются `(min-width: ...)`, `(max-width: ...)`, `(min-height: ...)`,
//! `(max-height: ...)`, `(orientation: portrait|landscape)` и AND-список
//! через ` and `. Это покрывает подавляющее большинство `<source media>`
//! в дикой природе; полный media-query parser CSS-уровня — отдельная
//! задача, когда упрёмся в `prefers-color-scheme` / `not` / `only`.
//!
//! Замечания:
//!  * picker НЕ резолвит URL относительно base — это работа shell-а
//!    (`Url::resolve`). Возвращаем строку как-есть из атрибута;
//!  * picker не делает DOM-обход глубже первого уровня детей `<picture>`:
//!    `<source>`/`<img>` по HTML5 спеке должны быть прямыми детьми;
//!  * если `srcset` атрибут есть, но в нём нет валидных кандидатов
//!    (например, пустая строка / только запятые) — `<source>` молча
//!    пропускается, **не** считается, что он «нашёл pick=None и
//!    выпал из дальнейшей цепочки» — это даёт шанс следующему `<source>`
//!    или fallback `<img>`. Поведение лояльнее spec, но удобнее на
//!    реальных страницах с ошибками разметки.

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use lumen_dom::{Document, NodeData, NodeId};

use crate::srcset::{
    SizesViewport, SrcsetCandidate, SrcsetDescriptor, evaluate_sizes, parse_media_condition,
    parse_sizes, parse_srcset, pick_best_for_density, pick_best_for_width,
};

/// Финальный URL выбранного источника плюс author-объявленные
/// intrinsic-размеры в CSS-пикселях (HTML5 §10 «Mapped attributes»:
/// `<source width|height>` и `<img width|height>` integer-атрибуты).
///
/// `intrinsic_width` / `intrinsic_height` существуют ДО загрузки
/// картинки и нужны для CLS-protection (Cumulative Layout Shift) —
/// layout резервирует место под коробку до декодирования. Если у
/// выбранного источника соответствующего атрибута нет либо он невалиден
/// (отрицательный, не-целое, `%`) — поле = `None`.
///
/// MIME-тип и реальные пиксельные размеры (после decode) — отдельная
/// история, остаются работой image-pipeline-а.
#[derive(Debug, Clone, PartialEq)]
pub struct PickedSource {
    pub url: String,
    pub intrinsic_width: Option<u32>,
    pub intrinsic_height: Option<u32>,
    /// HTML LS §4.8.4.3.7 «pixel density descriptor»: `width_descriptor /
    /// source_size_px` for the picked `Nw` candidate. `Some` only when the
    /// candidate was chosen by the width-picker (an `Nw` descriptor matched
    /// against `sizes`) — density-picker (`Nx`) and plain `src` fallbacks
    /// carry `None`, since they need no size correction. The consumer
    /// (`apply_intrinsic_size`) divides the raw decoded bitmap size by this
    /// value to get the CSS-pixel size the `sizes` attribute actually asked
    /// for — see BUG-969.
    pub density_correction: Option<f32>,
}

/// Параметры picker-а.
#[derive(Debug, Clone, Copy)]
pub struct PictureParams<'a> {
    /// Текущий viewport — для резолва `sizes`-атрибута и `media`-условий
    /// у `<source>`.
    pub viewport: SizesViewport,
    /// Device pixel ratio (типично 1.0 / 1.5 / 2.0 / 3.0).
    pub dpr: f32,
    /// Список MIME-типов, которые движок умеет декодировать. `None` —
    /// фильтр отключён (все `<source type=...>` принимаются). При `Some`
    /// сравнение ASCII case-insensitive.
    pub supported_types: Option<&'a [&'a str]>,
}

impl Default for PictureParams<'_> {
    fn default() -> Self {
        Self {
            viewport: SizesViewport::DEFAULT,
            dpr: 1.0,
            supported_types: None,
        }
    }
}

/// Выбрать источник для `<picture>` элемента. См. модульный заголовок.
///
/// Если `picture_node` не указывает на `<picture>` элемент — возвращает
/// `None` (защита от misuse).
pub fn pick_picture_source(
    document: &Document,
    picture_node: NodeId,
    params: &PictureParams,
) -> Option<PickedSource> {
    let node = document.get(picture_node);
    if !element_local_name_eq(node, "picture") {
        return None;
    }

    // Первый pass — пробуем каждый <source> в source-order.
    for &child_id in &node.children {
        let child = document.get(child_id);
        if !element_local_name_eq(child, "source") {
            continue;
        }
        if let Some(picked) = try_pick_source(document, child_id, params) {
            return Some(picked);
        }
    }

    // Второй pass — fallback на <img>. По спеке — последний или один из
    // детей; lenient: первый встретившийся.
    for &child_id in &node.children {
        let child = document.get(child_id);
        if element_local_name_eq(child, "img") {
            return pick_img_source(document, child_id, params.viewport, params.dpr);
        }
    }

    None
}

/// Выбрать источник для одиночного `<img>` элемента (`srcset` + `sizes` +
/// `src`). Полезно, когда `<img>` стоит вне `<picture>`.
///
/// Алгоритм:
///  1. Если `srcset` есть и в нём есть валидные кандидаты — picker по
///     descriptor-у: width-picker если хоть один Nw-кандидат, иначе
///     density-picker. Sizes используется только в width-picker-е;
///     отсутствие sizes даёт fallback `100vw`.
///  2. Если srcset-кандидат не выбрался (нет кандидатов или picker отдал
///     None) — fallback на атрибут `src`. Пустой `src` → `None`.
///  3. Без обоих атрибутов — `None`.
///
/// Если `img_node` не указывает на `<img>` — `None`.
pub fn pick_img_source(
    document: &Document,
    img_node: NodeId,
    viewport: SizesViewport,
    dpr: f32,
) -> Option<PickedSource> {
    let node = document.get(img_node);
    if !element_local_name_eq(node, "img") {
        return None;
    }

    if let Some(srcset) = node.get_attr("srcset")
        && let Some(mut picked) = pick_from_srcset(srcset, node.get_attr("sizes"), viewport, dpr)
    {
        fill_intrinsic_dims(node, &mut picked);
        return Some(picked);
    }

    let src = node.get_attr("src")?.trim();
    if src.is_empty() {
        return None;
    }
    let mut picked = PickedSource {
        url: src.to_string(),
        intrinsic_width: None,
        intrinsic_height: None,
        density_correction: None,
    };
    fill_intrinsic_dims(node, &mut picked);
    Some(picked)
}

/// Попытаться выбрать URL из одного `<source>` элемента.
/// Возвращает `None`, если source отфильтрован (type / media) или srcset
/// не дал кандидата.
fn try_pick_source(
    document: &Document,
    source_node: NodeId,
    params: &PictureParams,
) -> Option<PickedSource> {
    let node = document.get(source_node);
    let srcset = node.get_attr("srcset")?;

    if let Some(ty) = node.get_attr("type")
        && !type_is_supported(ty, params.supported_types)
    {
        return None;
    }

    if let Some(media) = node.get_attr("media")
        && !parse_media_condition(media).matches(params.viewport)
    {
        return None;
    }

    let mut picked =
        pick_from_srcset(srcset, node.get_attr("sizes"), params.viewport, params.dpr)?;
    fill_intrinsic_dims(node, &mut picked);
    Some(picked)
}

/// Прочитать author-объявленные `width` / `height` атрибуты у элемента
/// и записать их в `picked` (HTML5 §10 «mapped attributes»).
/// Невалидные значения (negative, non-integer, percentage) — оставляем
/// `None` (= author не дал hint).
fn fill_intrinsic_dims(node: &lumen_dom::Node, picked: &mut PickedSource) {
    if picked.intrinsic_width.is_none()
        && let Some(w) = node.get_attr("width").and_then(parse_dim_attr)
    {
        picked.intrinsic_width = Some(w);
    }
    if picked.intrinsic_height.is_none()
        && let Some(h) = node.get_attr("height").and_then(parse_dim_attr)
    {
        picked.intrinsic_height = Some(h);
    }
}

/// HTML5 «rules for parsing non-negative integers» (упрощённая для
/// presentational `<img|source width|height>`): trim, optional `+` или
/// digit-prefix, остаток после первой нецифры игнорируется. `-…` или
/// `…%` или пустые цифры → `None`. Pure integer пикселей; `%`-форма не
/// подходит для intrinsic-hint (нужен containing-block, которого здесь
/// нет — мы работаем в preload-scanner-е до layout-а).
fn parse_dim_attr(s: &str) -> Option<u32> {
    let s = s.trim();
    if s.is_empty() || s.ends_with('%') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if bytes[0] == b'+' {
        i = 1;
    } else if bytes[0] == b'-' {
        // Отрицательный intrinsic невалиден — даже если за минусом
        // идут цифры.
        return None;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return None;
    }
    s[start..i].parse::<u32>().ok()
}

/// Picker для пары (srcset, sizes). Width-picker используется, если есть
/// хоть один `Nw`-кандидат (mixed Nw+Nx нарушают spec, но мы lenient —
/// density-кандидаты будут проигнорированы width-picker-ом); иначе
/// density-picker.
fn pick_from_srcset(
    srcset: &str,
    sizes: Option<&str>,
    viewport: SizesViewport,
    dpr: f32,
) -> Option<PickedSource> {
    let candidates = parse_srcset(srcset);
    if candidates.is_empty() {
        return None;
    }
    let has_width = candidates
        .iter()
        .any(|c: &SrcsetCandidate| matches!(c.descriptor, SrcsetDescriptor::Width(_)));
    if has_width {
        let source_size_px = match sizes {
            Some(s) => evaluate_sizes(&parse_sizes(s), viewport),
            None => viewport.width_px, // HTML5 §4.8.4.4 default = 100vw
        };
        let picked = pick_best_for_width(&candidates, source_size_px, dpr)?;
        // Effective density (HTML5 §4.8.4.3.7): the same value
        // `pick_best_for_width` used to select this candidate, recomputed
        // here since the picker only returns the winning candidate, not its
        // density. Guaranteed `Some` — a `Width` descriptor is `pick_best_for_width`'s
        // only match arm, and `source_size_px` already passed its finite/positive
        // check inside that call (otherwise it returned `None` above).
        let density = match picked.descriptor {
            SrcsetDescriptor::Width(w) => (w as f32) / source_size_px,
            SrcsetDescriptor::Density(_) => unreachable!(
                "pick_best_for_width only ever selects a Width-descriptor candidate"
            ),
        };
        Some(PickedSource {
            url: picked.url.clone(),
            intrinsic_width: None,
            intrinsic_height: None,
            density_correction: Some(density),
        })
    } else {
        pick_best_for_density(&candidates, dpr).map(|c| PickedSource {
            url: c.url.clone(),
            intrinsic_width: None,
            intrinsic_height: None,
            density_correction: None,
        })
    }
}

/// `type` matcher. `None` в supported_types — фильтр отключён; иначе
/// ASCII case-insensitive lookup. Пустая `type` строка (после trim)
/// трактуется как «отсутствует» (= match-everything).
fn type_is_supported(ty: &str, supported: Option<&[&str]>) -> bool {
    let Some(list) = supported else {
        return true;
    };
    let trimmed = ty.trim();
    if trimmed.is_empty() {
        return true;
    }
    list.iter().any(|s| s.eq_ignore_ascii_case(trimmed))
}

/// ASCII case-insensitive проверка local name HTML-элемента.
fn element_local_name_eq(node: &lumen_dom::Node, want: &str) -> bool {
    match &node.data {
        NodeData::Element { name, .. } => name.local.eq_ignore_ascii_case(want),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree_builder::parse;
    use lumen_dom::Document;

    // ──────── helpers ────────

    /// Найти первый элемент с указанным local name в документе.
    fn first_element(doc: &Document, local: &str) -> Option<NodeId> {
        let mut stack: Vec<NodeId> = vec![doc.root()];
        while let Some(id) = stack.pop() {
            let node = doc.get(id);
            if element_local_name_eq(node, local) {
                return Some(id);
            }
            for &c in node.children.iter().rev() {
                stack.push(c);
            }
        }
        None
    }

    fn viewport_1024() -> SizesViewport {
        SizesViewport {
            width_px: 1024.0,
            height_px: 768.0,
            root_font_size_px: 16.0,
            prefers_dark: false,
        }
    }

    fn viewport_500() -> SizesViewport {
        SizesViewport {
            width_px: 500.0,
            height_px: 800.0,
            root_font_size_px: 16.0,
            prefers_dark: false,
        }
    }

    fn params(viewport: SizesViewport, dpr: f32) -> PictureParams<'static> {
        PictureParams {
            viewport,
            dpr,
            supported_types: None,
        }
    }

    // ──────── pick_img_source ────────

    #[test]
    fn img_with_src_only() {
        let doc = parse(r#"<img src="cat.png">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(picked.url, "cat.png");
    }

    #[test]
    fn img_with_srcset_density_chooses_best() {
        let doc = parse(r#"<img srcset="lo.png 1x, hi.png 2x" src="fallback.png">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 2.0).unwrap();
        assert_eq!(picked.url, "hi.png");
        // BUG-969: `Nx` picks carry no density correction — that's a
        // different, already-explicit hint, not `sizes`-derived.
        assert_eq!(picked.density_correction, None);
    }

    // ──────── BUG-969: `Nw`-descriptor density correction ────────

    #[test]
    fn bug969_nw_pick_reports_effective_density() {
        // sizes="400px" + candidate "100w" → density = 100/400 = 0.25.
        let doc = parse(r#"<img srcset="s.png 100w" sizes="400px">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(picked.url, "s.png");
        assert!((picked.density_correction.unwrap() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn bug969_nw_pick_no_sizes_uses_100vw_default() {
        // No `sizes` → source-size falls back to 100vw = viewport width
        // (1024). density = 512/1024 = 0.5.
        let doc = parse(r#"<img srcset="s.png 512w">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert!((picked.density_correction.unwrap() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn bug969_plain_src_no_density_correction() {
        let doc = parse(r#"<img src="cat.png">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(picked.density_correction, None);
    }

    #[test]
    fn img_srcset_width_with_sizes() {
        // viewport=1024, sizes="100vw" → source-size=1024. dpr=1.
        // effective: 480w/1024 = 0.47, 1024w/1024 = 1.0, 2048w/1024 = 2.0.
        // smallest sufficient >= 1.0 → 1024w.
        let doc = parse(
            r#"<img srcset="s.png 480w, m.png 1024w, l.png 2048w" sizes="100vw" src="x.png">"#,
        );
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(picked.url, "m.png");
    }

    #[test]
    fn img_srcset_width_no_sizes_defaults_to_100vw() {
        // Без sizes → source_size = viewport.width = 1024.
        let doc = parse(r#"<img srcset="s.png 480w, l.png 1024w" src="x.png">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(picked.url, "l.png");
    }

    #[test]
    fn img_srcset_empty_falls_back_to_src() {
        // Только запятые → нет валидных кандидатов; должны откатиться на src.
        let doc = parse(r#"<img srcset=",,," src="fallback.png">"#);
        let id = first_element(&doc, "img").unwrap();
        let picked = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(picked.url, "fallback.png");
    }

    #[test]
    fn img_no_src_no_srcset_returns_none() {
        let doc = parse(r#"<img alt="no source">"#);
        let id = first_element(&doc, "img").unwrap();
        assert!(pick_img_source(&doc, id, viewport_1024(), 1.0).is_none());
    }

    #[test]
    fn img_empty_src_returns_none() {
        let doc = parse(r#"<img src="">"#);
        let id = first_element(&doc, "img").unwrap();
        assert!(pick_img_source(&doc, id, viewport_1024(), 1.0).is_none());
    }

    #[test]
    fn img_misuse_on_non_img_returns_none() {
        let doc = parse(r#"<div src="x.png"></div>"#);
        let id = first_element(&doc, "div").unwrap();
        assert!(pick_img_source(&doc, id, viewport_1024(), 1.0).is_none());
    }

    // ──────── pick_picture_source: media фильтр ────────

    #[test]
    fn picture_media_matching_source_wins() {
        // viewport.width = 1024 → min-width:600 матчит, min-width:1200 нет.
        let html = r#"
            <picture>
              <source media="(min-width: 1200px)" srcset="huge.png">
              <source media="(min-width: 600px)" srcset="medium.png">
              <img src="small.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "medium.png");
    }

    #[test]
    fn picture_no_media_match_falls_back_to_img() {
        let html = r#"
            <picture>
              <source media="(min-width: 2000px)" srcset="huge.png">
              <source media="(min-width: 1500px)" srcset="medium.png">
              <img src="small.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "small.png");
    }

    #[test]
    fn picture_source_without_media_always_matches() {
        // Source без media считается всегда подходящим. Source-order: первый
        // подходящий выигрывает.
        let html = r#"
            <picture>
              <source srcset="any.png">
              <source media="(min-width: 600px)" srcset="medium.png">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "any.png");
    }

    #[test]
    fn picture_media_orientation_portrait() {
        // viewport_500 — высокий: 500×800, портрет.
        let html = r#"
            <picture>
              <source media="(orientation: portrait)" srcset="portrait.png">
              <source media="(orientation: landscape)" srcset="landscape.png">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_500(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "portrait.png");
    }

    // ──────── pick_picture_source: type фильтр ────────

    #[test]
    fn picture_type_filter_skips_unsupported() {
        // webp в supported_types нет → этот source скипается.
        let html = r#"
            <picture>
              <source type="image/webp" srcset="hero.webp">
              <source type="image/jpeg" srcset="hero.jpg">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let supported = ["image/jpeg", "image/png"];
        let p = PictureParams {
            viewport: viewport_1024(),
            dpr: 1.0,
            supported_types: Some(&supported),
        };
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "hero.jpg");
    }

    #[test]
    fn picture_type_filter_disabled_takes_first() {
        // supported_types=None → фильтр отключён, type-атрибут игнорится.
        let html = r#"
            <picture>
              <source type="image/webp" srcset="hero.webp">
              <source type="image/jpeg" srcset="hero.jpg">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "hero.webp");
    }

    #[test]
    fn picture_type_filter_case_insensitive() {
        let html = r#"
            <picture>
              <source type="Image/JPEG" srcset="hero.jpg">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let supported = ["image/jpeg"];
        let p = PictureParams {
            viewport: viewport_1024(),
            dpr: 1.0,
            supported_types: Some(&supported),
        };
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "hero.jpg");
    }

    // ──────── pick_picture_source: srcset интеграция ────────

    #[test]
    fn picture_source_uses_density_picker() {
        let html = r#"
            <picture>
              <source srcset="lo.png 1x, hi.png 2x">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 2.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "hi.png");
    }

    #[test]
    fn picture_source_uses_width_picker_with_sizes() {
        // sizes=50vw, viewport=1024 → source-size=512. dpr=1.
        // effective: 480w/512≈0.94, 1024w/512=2.0. smallest sufficient >= 1.0 = 1024w.
        let html = r#"
            <picture>
              <source srcset="s.png 480w, l.png 1024w" sizes="50vw">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "l.png");
    }

    #[test]
    fn picture_source_without_srcset_skipped() {
        // Source без srcset не считается кандидатом, идём к следующему.
        let html = r#"
            <picture>
              <source media="(min-width: 600px)" type="image/jpeg">
              <source media="(min-width: 600px)" srcset="real.jpg">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "real.jpg");
    }

    // ──────── pick_picture_source: fallback и edge cases ────────

    #[test]
    fn picture_no_img_no_match_returns_none() {
        let html = r#"
            <picture>
              <source media="(min-width: 5000px)" srcset="huge.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        assert!(pick_picture_source(&doc, id, &p).is_none());
    }

    #[test]
    fn picture_only_img_child() {
        let html = r#"<picture><img src="only.png"></picture>"#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "only.png");
    }

    #[test]
    fn picture_misuse_on_non_picture_returns_none() {
        let doc = parse(r#"<div><source srcset="x.png"><img src="y.png"></div>"#);
        let id = first_element(&doc, "div").unwrap();
        let p = params(viewport_1024(), 1.0);
        assert!(pick_picture_source(&doc, id, &p).is_none());
    }

    #[test]
    fn picture_falls_back_to_img_srcset_if_present() {
        // У <img> своя srcset + sizes — должна работать даже без <source>.
        let html = r#"
            <picture>
              <img srcset="lo.png 1x, hi.png 2x" src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 2.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "hi.png");
    }

    #[test]
    fn picture_first_source_in_order_wins_on_tie() {
        // Оба source матчат — берётся первый по порядку.
        let html = r#"
            <picture>
              <source media="(min-width: 100px)" srcset="first.png">
              <source media="(min-width: 100px)" srcset="second.png">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "first.png");
    }

    #[test]
    fn picture_source_invalid_media_never_matches() {
        // Не закрытая скобка → Unsupported, никогда не матчит. Следующий
        // valid source с матчем выигрывает.
        let html = r#"
            <picture>
              <source media="(min-width broken" srcset="broken.png">
              <source srcset="ok.png">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "ok.png");
    }

    #[test]
    fn picture_media_and_type_both_required() {
        // media матчит, но type — нет. Skip и идём к следующему.
        let html = r#"
            <picture>
              <source media="(min-width: 600px)" type="image/avif" srcset="hero.avif">
              <source media="(min-width: 600px)" type="image/jpeg" srcset="hero.jpg">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let supported = ["image/jpeg"];
        let p = PictureParams {
            viewport: viewport_1024(),
            dpr: 1.0,
            supported_types: Some(&supported),
        };
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "hero.jpg");
    }

    #[test]
    fn picture_empty_type_attribute_treated_as_absent() {
        // type="" → match-everything (даже с фильтром).
        let html = r#"
            <picture>
              <source type="" srcset="ok.png">
              <img src="x.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let supported = ["image/jpeg"]; // не содержит "" — но empty проходит
        let p = PictureParams {
            viewport: viewport_1024(),
            dpr: 1.0,
            supported_types: Some(&supported),
        };
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "ok.png");
    }

    // ──────── picture с text-узлами между source/img ────────

    #[test]
    fn picture_with_text_children_between_sources() {
        // Whitespace и текстовые узлы между source / img не должны мешать.
        let html = r#"
            <picture>
              text1
              <source media="(min-width: 600px)" srcset="medium.png">
              text2
              <img src="small.png">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "medium.png");
    }

    // ──────── PictureParams::default ────────

    #[test]
    fn default_params_use_desktop_viewport() {
        let p = PictureParams::default();
        assert!((p.viewport.width_px - 1024.0).abs() < f32::EPSILON);
        assert!((p.dpr - 1.0).abs() < f32::EPSILON);
        assert!(p.supported_types.is_none());
    }

    // ──────── intrinsic dimensions ────────

    #[test]
    fn img_width_height_attrs_become_intrinsic() {
        let doc = parse(r#"<img src="cat.png" width="320" height="240">"#);
        let id = first_element(&doc, "img").unwrap();
        let p = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(p.url, "cat.png");
        assert_eq!(p.intrinsic_width, Some(320));
        assert_eq!(p.intrinsic_height, Some(240));
    }

    #[test]
    fn img_no_dim_attrs_yields_none_intrinsic() {
        let doc = parse(r#"<img src="cat.png">"#);
        let id = first_element(&doc, "img").unwrap();
        let p = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(p.intrinsic_width, None);
        assert_eq!(p.intrinsic_height, None);
    }

    #[test]
    fn img_partial_dims_only_present_one() {
        let doc = parse(r#"<img src="cat.png" width="100">"#);
        let id = first_element(&doc, "img").unwrap();
        let p = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(p.intrinsic_width, Some(100));
        assert_eq!(p.intrinsic_height, None);
    }

    #[test]
    fn img_invalid_dim_attrs_drop_to_none() {
        // negative, percentage, нечисловое — все игнорируются.
        let doc = parse(r#"<img src="cat.png" width="-50" height="50%">"#);
        let id = first_element(&doc, "img").unwrap();
        let p = pick_img_source(&doc, id, viewport_1024(), 1.0).unwrap();
        assert_eq!(p.intrinsic_width, None);
        assert_eq!(p.intrinsic_height, None);
    }

    #[test]
    fn img_dim_attrs_via_srcset_pick() {
        // srcset-выбор не теряет intrinsic-атрибуты у `<img>`.
        let doc = parse(r#"<img srcset="lo.png 1x, hi.png 2x" width="500" height="250">"#);
        let id = first_element(&doc, "img").unwrap();
        let p = pick_img_source(&doc, id, viewport_1024(), 2.0).unwrap();
        assert_eq!(p.url, "hi.png");
        assert_eq!(p.intrinsic_width, Some(500));
        assert_eq!(p.intrinsic_height, Some(250));
    }

    #[test]
    fn picture_source_width_height_attrs() {
        // Выбранный <source> диктует intrinsic — `<img>`-fallback не дёргается.
        let html = r#"
            <picture>
              <source media="(min-width: 600px)" srcset="m.png" width="800" height="400">
              <img src="x.png" width="100" height="50">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "m.png");
        assert_eq!(picked.intrinsic_width, Some(800));
        assert_eq!(picked.intrinsic_height, Some(400));
    }

    #[test]
    fn picture_img_fallback_uses_img_dims() {
        // Ни один <source> не подошёл — fallback на <img>, intrinsic от него.
        let html = r#"
            <picture>
              <source media="(min-width: 2000px)" srcset="huge.png" width="1600" height="900">
              <img src="small.png" width="320" height="180">
            </picture>
        "#;
        let doc = parse(html);
        let id = first_element(&doc, "picture").unwrap();
        let p = params(viewport_1024(), 1.0);
        let picked = pick_picture_source(&doc, id, &p).unwrap();
        assert_eq!(picked.url, "small.png");
        assert_eq!(picked.intrinsic_width, Some(320));
        assert_eq!(picked.intrinsic_height, Some(180));
    }

    // ──────── parse_dim_attr ────────

    #[test]
    fn dim_attr_plain_integer() {
        assert_eq!(parse_dim_attr("100"), Some(100));
        assert_eq!(parse_dim_attr("  42  "), Some(42));
        assert_eq!(parse_dim_attr("0"), Some(0));
    }

    #[test]
    fn dim_attr_leading_plus_ok() {
        assert_eq!(parse_dim_attr("+50"), Some(50));
    }

    #[test]
    fn dim_attr_trailing_garbage_truncated() {
        // HTML5 «rules for parsing dimensions» — берёт digit-префикс.
        assert_eq!(parse_dim_attr("320px"), Some(320));
        assert_eq!(parse_dim_attr("128abc"), Some(128));
    }

    #[test]
    fn dim_attr_negative_rejected() {
        assert_eq!(parse_dim_attr("-100"), None);
        assert_eq!(parse_dim_attr("-0"), None);
    }

    #[test]
    fn dim_attr_percentage_rejected() {
        assert_eq!(parse_dim_attr("50%"), None);
        assert_eq!(parse_dim_attr("100%"), None);
    }

    #[test]
    fn dim_attr_empty_or_non_digit() {
        assert_eq!(parse_dim_attr(""), None);
        assert_eq!(parse_dim_attr("   "), None);
        assert_eq!(parse_dim_attr("auto"), None);
        assert_eq!(parse_dim_attr("+"), None);
    }
}
