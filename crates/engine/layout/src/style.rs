//! Style cascade с поддержкой compound и complex selectors, attribute и
//! pseudo-class matching, specificity по CSS Selectors Level 3.
//!
//! Алгоритм каскада: для каждого правила в stylesheet проверяем, матчит ли оно
//! целевой элемент. Если матчит — для каждой декларации записываем «применять с
//! приоритетом (specificity, source_order)». В конце сортируем все
//! применимые декларации по этому ключу (по возрастанию) и применяем — так
//! правило с большей specificity перекрывает меньшую, а при равенстве выигрывает
//! более позднее.
//!
//! Matching complex selector-а — справа налево, жадно: для каждого combinator-а
//! берём первого подходящего предка/sibling-а без back-tracking. Для большинства
//! реальных страниц этого достаточно; патологические случаи `a b c` с
//! вложенными `a`-предками могут промахнуться — это известное упрощение, до
//! фазы со «честным» Selectors-движком.

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use lumen_core::geom::Size;
use lumen_css_parser::Declaration;
// Вызывателей внутри производственного `style.rs` у этой четвёрки нет —
// только `style::tests::*` через цепочку `use super::*` (тот же приём, что у
// `NodeData`/`MathStyle` ниже), с уходом региона SPLIT-ST18: `Cell`/`HashMap`
// читают `style::tests::{restyle,anchor_positioning_tests}`,
// `NodeId`/`Stylesheet` — `style::tests::{node_fanout_tests,shadow_dom_selectors}`.
#[cfg(test)]
use std::cell::Cell;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use lumen_css_parser::Stylesheet;
#[cfg(test)]
use lumen_dom::NodeId;

// Разбор CSS-значений, применение значений и табличные справочники, вынесенные
// из этого файла батчами SPLIT-ST3…ST10 (docs/tasks/p1-monolith-split-queue.md §4).
// `matching` — матчинг селекторов (SPLIT-ST12): `matches_complex`/`matches_slotted_complex`
// вызываются отсюда, поэтому реэкспорт/импорт ниже, в блоке ST-12.
mod adjust;
pub(crate) mod ancestor_filter;
mod apply;
mod calc;
mod cascade;
mod cascade_index;
mod computed;
mod container;
mod container_scroll;
mod env;
pub(crate) mod invalidation;
mod logical;
mod math_value;
pub(crate) mod has_cache;
mod matching;
mod parse;
pub(crate) mod pre_match;
mod presentational;
mod property_syntax;
pub(crate) mod pseudo;
mod quirks;
mod restyle;
mod restyle_cache;
mod rule_roots;
mod share_cache;
mod share_safety;
mod shorthand;
mod substitute;
mod syntax_string;
mod ua;
mod values;
mod zoom;

// SPLIT-ST15. `ComputedStyle` (объявление + `impl`) уехала в `style::computed`.
// Это центральный тип публичной поверхности крейта: `lib.rs` реэкспортирует его
// наружу, а по репозиторию его зовут по старому пути `lumen_layout::style::
// ComputedStyle`, поэтому реэкспорт обязателен (правило §2.1).
pub use computed::{ComputedStyle, CqLengthProp, SvgColorInterpolation, SvgColorInterpolationFilters};
// SPLIT-ST8: сама `apply_declaration` вместе со своим `match prop` уехала в
// `style::apply`; вызыватели в этом файле остались на прежнем имени.
use apply::apply_declaration;
// SPLIT-ST14. Главный проход каскада уехал в `style::cascade`. `compute_style`
// и `take_compute_style_calls` — публичная поверхность крейта (`pub mod style`
// в `lib.rs`, реэкспорт `compute_style` из `lib.rs`; зовут `box_tree.rs`,
// `lumen-driver` и census-тест `lumen-shell`), поэтому реэкспорт обязателен
// даже без вызывателя внутри `style.rs` (правило §2.1). `parse_zoom` зовёт
// только `style::tests::cascade` через цепочку `use super::*` — отсюда
// `#[cfg(test)]` на её реэкспорте (прецедент SH-3a/SPLIT-ST11).
pub use cascade::{compute_style, take_compute_style_calls};
pub(crate) use cascade::compute_style_restricted;
#[cfg(test)]
pub(in crate::style) use cascade::parse_zoom;
pub(crate) use zoom::{scale_inherited_lengths, scale_visual_lengths, ZoomDeclared};
// THREAD-4 срез 2: intra-pass structural memo for `compute_style` — see
// `share_cache`'s module doc. Sole consumer is `counters::walk`.
pub(crate) use share_cache::ShareCache;
// SPLIT-ST18. Кэш индекса каскада и его BUG-341 диагностика уехали в
// `style::cascade_index`. Восемь имён ниже — публичная поверхность крейта
// (`pub mod style` в `lib.rs`; `box_tree.rs`/`counters.rs`/
// `crates/shell/src/tests/*` зовут их по старому пути), реэкспорт обязателен
// даже там, где вызывателя внутри `style.rs` нет (правило §2.1).
pub use cascade_index::{
    add_cascade_index_stats, add_pseudo_cascade_sites, add_pseudo_cascade_stats,
    clear_rule_idx_cache, clear_shadow_sheets, set_pseudo_cascade_diagnostics, set_shadow_sheets,
    sheet_has_pseudo_counters, sheet_has_quote_content, sheet_has_scroll_button_state,
    sheet_has_scroll_marker_target_state, sheet_targets_pseudo, take_cascade_index_stats,
    take_pseudo_cascade_sites, take_pseudo_cascade_stats, CascadeIndexStats, PseudoCascadeStats,
};
// Видны только сиблингам `style::cascade_index` — `style::cascade`/
// `style::pseudo`/`style::adjust`/`style::env`/`style::matching::forms` (не
// потомкам, иначе видимость была бы даром), поэтому сужено до
// `pub(in crate::style)`, приём SPLIT-ST3 (`encode_srgb`).
pub(in crate::style) use cascade_index::{
    ensure_cascade_index, note_pseudo_cascade, with_cascade_index, with_front_cascade_index,
    PSEUDO_STATS_ON, SHADOW_HOST_SCOPE, SHADOW_SHEETS,
};
// `reset_pseudo_base_builds`/`pseudo_base_builds` были `pub(crate)` в доноре —
// реэкспорт сохраняет ту же видимость. Вызывателя внутри производственного
// `style.rs` у этой пятёрки и `CASCADE_INDEX_SLOTS`/
// `reset_scrollbar_pseudo_cascades`/`scrollbar_pseudo_cascades`/
// `SCROLLBAR_PSEUDO_CASCADES` нет — только `style::tests::restyle` через
// цепочку `use super::*` и (двух статиков) `style::adjust`/`style::pseudo`
// напрямую, отсюда `#[cfg(test)]`-импорт прямо здесь (приём SPLIT-ST3b/ST9
// «пользуются только тестами»). `all_rules` вызывателя нигде вне
// `cascade_index.rs` не имеет (единственное внешнее упоминание — комментарий
// в `restyle.rs`, ловушка «grep считает комментарии», SPLIT-ST3) — реэкспорта
// не получила и осталась приватной.
#[cfg(test)]
pub(crate) use cascade_index::{pseudo_base_builds, reset_pseudo_base_builds};
#[cfg(test)]
pub(in crate::style) use cascade_index::{
    reset_scrollbar_pseudo_cascades, scrollbar_pseudo_cascades, CASCADE_INDEX_SLOTS,
    PSEUDO_BASE_BUILDS, SCROLLBAR_PSEUDO_CASCADES,
};
pub(crate) use presentational::slot_assigned_directionality;
// `NodeData` перестала быть нужна производственному `style.rs` вместе с
// `compute_style`, но её по-прежнему читают `style::tests::{color,restyle}`
// через `use super::*` — отсюда `cfg`-импорт (тот же приём, что у
// `presentational::parse_legacy_color_html_attr` из SPLIT-ST11).
#[cfg(test)]
use lumen_dom::NodeData;
// SPLIT-ST17. `Document`/`DocumentMode` перестали быть нужны производственному
// `style.rs` вместе с регионом, что уехал в `style::container`, но их
// по-прежнему читает `style::tests::{cascade,node_fanout_tests}` через
// `use super::*` — та же ловушка SH-3a, седьмой раз подряд.
#[cfg(test)]
use lumen_dom::{Document, DocumentMode};
// SPLIT-ST15. `MathStyle` и `Ruby*` держали только поля `ComputedStyle`, но их
// по-прежнему читает `style::tests` (`mod.rs`, ruby- и mathml-кейсы) через `use super::*` — та же
// ловушка SH-3a, что и у `NodeData` выше, шестой раз подряд. `ResolvedFontPalette`
// вместе с полем ушла насовсем и импорта здесь больше не имеет.
#[cfg(test)]
use crate::mathml::MathStyle;
#[cfg(test)]
use crate::ruby::{RubyAlign, RubyMerge, RubyPosition};
// SPLIT-ST13. Пост-каскадные правки (`style::adjust`), псевдоэлементы
// (`style::pseudo`) и валидация `@property`-синтаксиса (`style::property_syntax`).
// Три `pub fn` из них — публичная поверхность крейта (`pub mod style` в `lib.rs`;
// `box_tree.rs`/`counters.rs`/`lib.rs` зовут их по старому пути), поэтому реэкспорт
// обязателен даже там, где вызывателя внутри `style.rs` не осталось (правило §2.1).
use adjust::{
    apply_forced_colors_mode, apply_webkit_scrollbar_pseudos, coerce_overflow_axes,
    resolve_system_colors_in_style,
};
pub use property_syntax::validate_against_syntax;
pub(crate) use property_syntax::initial_value_equivalent;
use property_syntax::{apply_property_initial_values, compute_registered_values};
// BUG-531: `CSS.registerProperty()` (`crates/js/src/css_properties_values_api.rs`)
// is the only consumer outside `crate::style` — reachable only through this
// re-export, since `syntax_string` itself stays private (§2.1).
pub use syntax_string::validate_registered_property;
pub use pseudo::{
    is_highlight_pseudo, compute_pseudo_element_style, compute_pseudo_element_style_cached, compute_selection_style, compute_target_text_style,
    compute_view_transition_pseudo_style, compute_view_transition_tree_style, merge_pseudo_inherited, ua_quote_content, ViewTransitionPart,
};
pub(in crate::style) use pseudo::pseudo_element_name;
pub(crate) use pseudo::highlight_inherited_style;
// Пост-каскадная `resolve_logical_properties` дописана в созданный ST-7
// `style::logical` тем же батчем; её единственный вызыватель — `compute_style`.
use logical::resolve_logical_properties;
// CSS Overflow L3 §logical (BUG-505) — same shape as `resolve_logical_properties`
// above: private `use` here, reachable from `style::cascade` (a descendant module)
// via `crate::style::resolve_overflow_logical_properties`.
use logical::resolve_overflow_logical_properties;
// CSS Overscroll Behavior L1 §2 (BUG-516) — same shape as
// `resolve_overflow_logical_properties` above.
use logical::resolve_overscroll_behavior_logical_properties;
// Реэкспорт со старого пути: `resolve_logical_property` — публичный API крейта
// (`pub mod style` в `lib.rs`), вызывателей внутри `style.rs` у неё нет, поэтому
// без реэкспорта путь `lumen_layout::style::resolve_logical_property` пропал бы.
pub use logical::resolve_logical_property;
pub use parse::color::{canonical_specified_color, parse_color, parse_color_function, system_color};
// Реэкспорт со старого пути: этих троих зовут `lib.rs` и `animation.rs`, то есть
// потребитель вне `crate::style` (правило §2.1 очереди SPLIT).
pub use parse::image::{parse_background_gradient, parse_gradient_stops};
pub use parse::webkit_gradient::{parse_webkit_gradient, webkit_gradient_value_valid};
pub use parse::transform::parse_transform_list;
use parse::color::{named_color, parse_color_legacy};
// SPLIT-ST9. `CalcNode`/`MathFn`/`RoundStrategy`/`Length`/`LengthOrAuto`/
// `parse_length` — публичная поверхность крейта (`pub mod style` в `lib.rs`,
// обращения `lumen_layout::style::<Имя>` из шести крейтов), поэтому реэкспорт
// обязателен даже там, где вызывателя внутри `style.rs` уже нет (правило §2.1).
pub use calc::{CalcNode, MathFn, RoundStrategy};
// CSSOM-2 срез 16: internal-only serializer, not crate-public API like the
// three re-exports above — `selector_query::length_to_css`'s `Length::Calc`
// arm is its only caller.
pub(crate) use calc::calc_node_to_css;
pub use math_value::canonical_specified_numeric_math;
pub use parse::box_sides::canonical_specified_anchor;
pub use values::length::{
    canonical_specified_contain_intrinsic, canonical_specified_length, canonical_specified_line_width,
    canonical_specified_min_max_size, canonical_specified_sizing_length,
    canonical_specified_block_step_size, canonical_specified_overflow_clip_margin,
    overflow_clip_margin_serialize, parse_length, parse_overflow_clip_margin,
    resolve_block_step_size, Length, LengthOrAuto,
};
pub use values::multicol_cssom::canonical_specified_multicol;
pub(crate) use values::multicol_cssom::insert_multicol_computed;
// SPLIT-ST16. Типы значений — типографика/текст, цвет, бокс-модель, тайминг —
// уехали в `style::values::{typography,color,box_model,timing}`. Все четыре
// группы — публичная поверхность крейта (`pub mod style` в `lib.rs`; `box_tree.rs`,
// `lumen-paint`, `lumen-shell` и другие крейты зовут их по старому пути
// `lumen_layout::style::<Имя>`), поэтому реэкспорт обязателен даже там, где
// вызывателя внутри `style.rs` уже нет (правило §2.1).
pub use values::typography::{
    ColorScheme, CssContinue, Cursor, Direction, Display, FontFeatureSetting, FontOpticalSizing,
    FontStretch, FontStyle, font_style_to_css, FontVariantCaps, FontVariantEmoji, FontVariantLigatures,
    FontVariantNumeric, NumericSpacing, FontVariantPosition, FontVariationSetting, FontWeight, ForcedColorAdjust, Overflow, TextAlign, TextAlignLast, TextDecorationLine,
    TextDecorationSkipInk, TextDecorationSkipSpaces, TextDecorationStyle, TextDecorationThickness, TextEmphasisPosition,
    TextEmphasisShape, TextEmphasisStyle, TextOverflow, TextShadow, TextTransform, TextTransformExtra, TextCssomExtra, TextJustify, CaseLang, resolve_match_parent, resolve_match_parent_last,
    TextUnderlinePosition, UnicodeBidi, Visibility, WebkitBoxAlign, WebkitBoxDirection, WebkitBoxOrient, WebkitBoxPack, WhiteSpace,
    WhiteSpaceCollapse, BoxShadow, text_font_features, text_variation_axes, with_text_variation_axes,
};
pub use values::color::{Color, ColorFloat, CssColor, SystemColor};
// BUG-508 — CSS Color HDR L1 `dynamic-range-limit`: own module (not folded
// into an existing values:: group), since it's a standalone spec unrelated
// to the color/box-model/typography groups above.
pub use values::dynamic_range_limit::{DynamicRangeLimit, DynamicRangeLimitKeyword, DynamicRangeLimitMix};
// BUG-513 — CSS Text Size Adjustment Module L1 `text-size-adjust`: own
// module for the same reason as `dynamic_range_limit` above.
pub use values::text_size_adjust::TextSizeAdjust;
pub use values::box_model::{
    BorderCollapse, BorderStyle, BoxSizing, BreakValue, CaptionSide, ClearSide, EmptyCells, FillRule, TableLayout,
    FloatSide, Isolation, MixBlendMode, OutlineColor, OutlineStyle, PaintOrderSlot, Position,
    StrokeLinecap, StrokeLinejoin, SvgGradientDef, SvgGradientUnits, SvgPaint, SvgPaintOrder, SvgPatternDef,
    VerticalAlign,
};
pub use values::timing::{
    AnimationComposition, AnimationDirection, AnimationFillMode, AnimationPlayState, AnimationTimeline, CssWideKeyword,
    CustomProps, IterationCount, LinearEasingPoint, StepPosition, TimingFunction, TransitionBehavior,
    parse_css_wide_keyword,
};
// SPLIT-ST17. Хвост типов значений — содержимое/списки/перенос/интерактивность
// (`style::values::misc`), containment и контейнерные запросы (`style::container`,
// не тип значения, а вычисление), формы/мотион-путь/письмо/scroll-snap
// (`style::values::scroll`), градиенты/фон/маски (`style::values::background`),
// flex/grid/выравнивание (`style::values::flexgrid`), clip-path/transform/filter/mask
// (`style::values::transform`). Все шесть групп — публичная поверхность крейта
// (`pub mod style` в `lib.rs`; `style::apply::*` и другие крейты зовут их по
// старому пути `lumen_layout::style::<Имя>`), поэтому реэкспорт обязателен даже
// там, где вызывателя внутри `style.rs` уже нет (правило §2.1).
pub(crate) use values::rule_computed::insert_gap_rule_computed;
pub use values::grid_cssom::canonical_specified_grid;
pub use values::misc_cssom::canonical_specified_misc;
pub use values::text_cssom::{canonical_specified_text, transform_text_after_by_value, transform_text_by_value};
pub use values::background_cssom::{canonical_specified_background, serialize_border_radius};
pub use values::mask_cssom::{canonical_specified_mask, expand_mask, mask_shorthand_value};
pub use values::font_cssom::{canonical_specified_font, expand_font, expand_font_variant, font_shorthand_value};
pub use values::rule_cssom::{GapDecl, expand_gap_rule_declaration, gap_rule_longhand_names, gap_rule_shorthand_value};
pub use values::rule_interp::{canonical_gap_rule_value, interpolate_gap_rule_value, is_interpolable_gap_rule_property};
pub use values::rule_anim::{
    GapRuleOverride, PAINTED_GAP_RULE_PROPERTIES, gap_rule_computed_css, gap_rule_endpoint_css,
    transition_token_covers,
};
pub use values::caret::{CaretAnimation, CaretShape};
pub use values::border_image::{
    BorderImage, BorderImageOutset, BorderImageRepeat, BorderImageSlice, BorderImageWidth,
    canonical_specified_border_image,
};
pub use values::input_security::InputSecurity;
pub use values::interactivity::Interactivity;
pub use values::rule_list::{RuleItem, RuleList};
pub use values::misc::{
    Appearance, BlockStepAlign, BlockStepInsert, BlockStepRound, Content, ContentItem,
    FieldSizing, Hyphens, LineBreak, ListStylePosition,
    ListStyleType, OverflowAnchor, OverflowClipMarginBox, OverflowWrap, PointerEvents, Quotes, Resize,
    RuleBreak, RuleInset, RuleInsets, RuleOverlap, RuleVisibilityItems,
    ScrollMarkerGroup, ScrollMarkerGroupMode, ScrollMarkerGroupPlacement, ScrollTargetGroup,
    ScrollbarGutter, ScrollbarWidth, TouchAction, WordBreak,
};
pub use container::{
    apply_container_rules, apply_matched_container_rules, evaluate_container_condition,
    evaluate_container_query, matching_container_rules, query_mentions_style, query_reads_standard_property,
    ContainFlags,
    ContainerContext, ContainerKinds, ContainerType, size_containment_ineligible, ContentVisibility, InterpolateSizeMode,
};
pub use container_scroll::{Edge, EdgeFlags, ScrollStateInfo};
pub use values::scroll::{
    FontSizeAdjust, OffsetRotate, OverscrollBehavior, PrintColorAdjust, ScrollBehavior,
    ScrollInitialTarget, ScrollSnapAlign, ScrollSnapAlignKeyword, ScrollSnapAxis, ScrollSnapStop, ScrollSnapStrictness,
    ScrollSnapType, ShapeOutside, TextOrientation, UserSelect, WritingMode,
};
pub use values::background::{
    BackgroundAttachment, BackgroundClip, BackgroundImage, BackgroundLayer, BackgroundOrigin,
    BackgroundRepeat, RepeatStyle, BackgroundSize, BackgroundSpecified, BgSizeAxis, GradientCorner, ImageRendering, MaskClip,
    ObjectFit, ParsedGradient, RadialShape, RadialSize, radial_gradient_radii,
};
pub use values::grid_lanes::{FlowTolerance, GridLanes, LanesAxis, LanesDirection};
pub use values::flexgrid::{
    AlignValue, ContentAlignExtra, ContentSide, FlexBasis, FlexDirection, FlexWrap, GridAutoFlow,
    GridLine, GridRepeat, GridTrackSize, MasonryAutoFlow, NameFill, ObjectPosition, PositionComponent,
    RepeatCount, RepeatLineNames, TextWrapMode, TextWrapStyle,
};
// `parse_auto_repeat` была `pub(crate)` в доноре (зовёт только `style::apply::layout`
// внутри крейта, не публичная поверхность наружу) — реэкспорт сужен так же.
pub(crate) use values::flexgrid::{parse_auto_repeat, parse_subgrid_name_fill, parse_track_line_names};
// `parse_position_component` тоже была приватной в доноре, но её зовёт
// сосед `style::apply::motion` — реэкспорт сужен до `crate::style`.
pub(in crate::style) use values::flexgrid::{parse_position_axis, parse_position_component};
pub use values::svg_filter::{
    FeBlendMode, FeColorMatrix, FeCompositeOp, FeEdgeMode, FeElementPicture, FeImageFit, FeInput, FeLight, FeLighting, FePrimitive,
    FeTransfer, SvgFilter, SvgFilterPrimitive,
};
pub use values::transform::{
    BackfaceVisibility, ClipPath, GeometryBox, SvgClipPath, SvgClipPlacement, SvgClipSubpath, FilterFn, FilterUrl, GradientStop, MaskComposite, MaskLayer, MaskMode,
    ShapeValue, TransformBox, TransformFn, TransformStyle,
};
// Вызывателей внутри производственного `style.rs` у них нет — только
// `style::tests::*` через цепочку `use super::*` (тот же приём, что у
// `NodeData`/`MathStyle` выше, SPLIT-ST16).
#[cfg(test)]
use values::color::srgb_gamma_decode;
#[cfg(test)]
use crate::scroll_timeline::ScrollAxis;
// `expand_vars_and_env` — `pub(crate)`, её зовёт `lib.rs`; остальные видны только
// внутри `style` и его потомков, поэтому и реэкспорт сужен до `crate::style`.
pub(crate) use substitute::{expand_custom_property_value, expand_vars_and_env};
// `env_calls_well_formed` — публичная: ею же inline-`style` CSSOM (`crates/js`)
// решает, принять ли значение с `env()` (BUG-514).
pub use substitute::env_calls_well_formed;
pub(in crate::style) use substitute::{
    expand_attr_val, expand_custom_functions_scoped, expand_mixin_apply, expand_vars,
};
pub(in crate::style) use values::length::{is_negative_literal, parse_length_q, parse_sizing_length};
use parse::font_size::{FontSizeBasis, apply_font_size};

// SPLIT-ST10. Окружение прохода уехало в `style::env`, фан-аут рестайла — в
// `style::restyle`. `pub`-функции обоих — публичная поверхность крейта
// (`pub mod style` в `lib.rs`; `box_tree.rs`/`incremental.rs`/`lib.rs` зовут их
// по старому пути), поэтому реэкспорт обязателен даже там, где вызывателя
// внутри `style.rs` нет (правило §2.1).
pub use env::{
    clear_animated_heights, clear_cq_context, clear_interactive_state, cq_axes, cq_context_active, cq_scope_doc,
    cq_units_seen, cq_units_used_by, cq_unscope_doc,
    forced_colors_active, pop_ch_ex_context, pop_lh_context, pop_root_font_metrics, push_root_font_metrics, root_font_metrics, print_media_active, push_ch_ex_context, push_lh_context,
    restore_cq_axes,
    set_animated_heights, set_cq_axes, set_cq_context, set_forced_colors, set_interactive_state,
    set_keyboard_focus, set_active_keyboard,
    set_pseudo_focus, pseudo_focus, PseudoFocus,
    set_print_media, StyleEnvSnapshot, set_device_pixel_ratio, device_pixel_ratio,
};
pub(crate) use env::{animated_height_for, animated_heights_active, note_cq_unit};
pub use rule_roots::{restyle_roots_for_rule_changes, RuleChangeNotExpressible};
pub use restyle_cache::RestyleIndexCache;
pub use restyle::{
    restyle_node_index, restyle_node_index_shared, restyle_state_index_owned, restyle_root_set_for_modality_change, restyle_root_set_for_node_change, restyle_root_set_for_state_change,
    restyle_roots_for_node_changes, restyle_roots_for_node_changes_with_basis, restyle_state_index, NodeChange, NodeRestyleIndex, OwnedNodeChange, RestyleRoots, StateRestyleIndex,
};
pub use invalidation::{
    InvalidatedRules, InvalidationIndex, MatchRestriction, MatchedRule, RuleBlock, RuleRef,
};
// `CONTAINER_CQ`/`FONT_CH_EX` читает `style::values::length` по старому пути
// `crate::style::…` (SPLIT-ST9): это реэкспорт, а не импорт, — своих вызывателей
// в `style.rs` у обеих нет.
pub(in crate::style) use env::{CONTAINER_CQ, FONT_CH_EX, FONT_LH, ROOT_FONT_METRICS};
// `media_context_from_viewport` перестала быть нужна и производственному
// `style.rs`, и его реэкспорту — `style::cascade_index` (SPLIT-ST18) зовёт её
// напрямую по пути `crate::style::env::media_context_from_viewport`, минуя это
// место; здесь остался только `node_in_scope` (нужен `style::cascade`).
use env::node_in_scope;
// `media_context_from_viewport` перестала быть нужна производственному
// `style.rs` вместе с регионом SPLIT-ST18, но её по-прежнему читает
// `style::tests` (`mod.rs`) через `use super::*` — та же ловушка SH-3a.
#[cfg(test)]
use env::media_context_from_viewport;

// SPLIT-ST12. Матчинг селекторов уехал в `style::matching`; `matches_complex`
// уже был `pub(crate)` — сохраняем путь `crate::style::matches_complex`
// (сторонние читатели вне `style`: `selector_query.rs`, `starting_style.rs`,
// `style::env`). `matches_simple` был приватным, но её путь `crate::style::
// matches_simple` читает `style::restyle` (сосед `style::matching`, не его
// потомок) — тот же реэкспорт, суженный до `crate::style`.
// `complex_has_host`/`matches_slotted_complex` вызывает только сам `style.rs`.
pub(crate) use matching::matches_complex;
#[cfg(test)]
pub(crate) use matching::matches_complex_reference;
pub(in crate::style) use matching::matches_simple;
use matching::{complex_has_host, matches_slotted_complex};
pub(in crate::style) use matching::matches_part_complex;

/// Check if element matches `:dir(ltr|rtl)` pseudo-class.
/// Used by shim's element.matches() for :dir() pseudo-class.
pub fn element_matches_dir(doc: &lumen_dom::Document, node: lumen_dom::NodeId, dir: &str) -> bool {
    matching::forms::element_matches_dir(doc, node, dir)
}

// SPLIT-ST11. UA-таблица (`style::ua`), презентационные HTML-атрибуты
// (`style::presentational`), quirks-режим (`style::quirks`) и шрифтовые
// парсеры (`style::parse::font`) уехали из этого файла; вызыватели в этом
// файле и в `style::tests::*` (через цепочку `use super::*`) остались на
// прежних именах, поэтому реэкспорт нужен даже там, где `pub` не требуется
// снаружи крейта (правило §2.1 очереди SPLIT).
use presentational::{
    apply_align_presentational_hint, apply_background_image_presentational_hint,
    apply_bgcolor_presentational_hint, apply_bordercolor_presentational_hint,
    apply_cellspacing_presentational_hint, apply_dir_presentational_hint,
    apply_font_element_presentational_hints, apply_image_presentational_hints, apply_svg_presentational_hints,
    apply_table_cell_width_hint, apply_text_color_presentational_hint,
};
// Вызывателя внутри производственного `style.rs` у неё нет — только
// `style::tests::ua` (правило SH-3a про cfg-реэкспорт «пользуются только
// тестами», подтверждено уже на SPLIT-ST3b/ST9). `hex_digit_value`/
// `is_svg_presentational_element`/`parse_html_dimension`/
// `parse_html_length_attr` зовутся только изнутри `presentational.rs` самой
// же, реэкспорт им не нужен вовсе.
#[cfg(test)]
use presentational::parse_legacy_color_html_attr;
use quirks::{apply_quirks_html_height, apply_quirks_line_height, apply_quirks_table_reset};
use ua::{
    apply_ua_block_margins, snapshot_ua_block_box, swap_ua_block_box_for_vertical, apply_ua_body_margin, apply_ua_dialog_display, apply_ua_fieldset_style, read_ua_fieldset_fields, redo_ua_fieldset_for_writing_mode, parse_writing_mode, apply_ua_form_controls,
    apply_ua_form_controls_field_sizing_clear, apply_ua_heading_style, apply_ua_hidden,
    apply_ua_hr_style, apply_ua_inert_important, apply_ua_interactivity, apply_ua_list, apply_ua_slot, apply_ua_table_cell_padding, apply_ua_table_styles,
    apply_ua_text_decoration, apply_ua_vtt,
    default_display, is_appearance_disabling_property, is_disableable_widget,
    strip_ua_appearance_box_styling, ua_font_family, ua_font_size_factor,
    ua_font_style, ua_font_weight, ua_link_color, ua_text_align, ua_vertical_align, ua_white_space,
    ua_cursor,
    apply_ua_focus_ring,
};
pub use ua::ua_form_element_colors;
// Восемь `pub` item-ов — публичная поверхность крейта (`pub mod style` в
// `lib.rs`; `font_palette.rs`/`animation.rs`/`lib.rs` и другие крейты зовут их
// по старому пути `lumen_layout::style::<Имя>`), реэкспорт обязателен даже там,
// где вызывателя внутри `style.rs` нет (правило §2.1).
pub use parse::font::{
    default_font_family, parse_font_family, parse_font_feature_settings, parse_font_palette,
    parse_font_variation_settings, FontPalette, DEFAULT_FONT_FAMILY, ROOT_FONT_SIZE,
};
use parse::font::parse_font_weight;

/// Build a `ComputedStyle` from a flat list of declarations with neutral context.
///
/// Used by `@starting-style` cascade wiring: converts the declarations returned by
/// `resolve_starting_style()` into a `ComputedStyle` that serves as the
/// *before-change* style for CSS entry transitions (CSS Transitions L2 §3.4).
///
/// Context defaults: em_basis = 16 px, inherited = default, non-quirks mode.
/// Suitable for transition value extraction (`opacity`, `color`, `background-color`,
/// `transform`).
pub fn compute_style_from_declarations(decls: &[Declaration], viewport: Size) -> ComputedStyle {
    let inherited = ComputedStyle::root();
    let mut style = inherited.clone();
    for decl in decls {
        apply_declaration(&mut style, decl, 16.0, viewport, FontWeight::NORMAL, &inherited, &inherited, false, false);
    }
    style
}

/// Разбивает строку на куски по запятым, не пересекая `(...)` (для
/// shadow-list, где цвет может быть `rgba(0, 0, 0, 0.5)` с запятыми).
fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

/// Парсит одну box-shadow спецификацию. Формат:
/// `[inset]? <length>{2,4} <color>?` — токены произвольно перемешаны.
fn parse_box_shadow_one(s: &str, em_basis: f32, viewport: Size, is_quirks: bool) -> Option<BoxShadow> {
    // Сложность: цветовые функции (`rgba(...)`) содержат пробелы — наивный
    // split_whitespace их разорвёт. Восстанавливаем токены, балансируя `()`.
    let mut tokens: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' => { depth += 1; buf.push(c); }
            ')' => { depth -= 1; buf.push(c); }
            ws if ws.is_whitespace() && depth == 0 => {
                if !buf.is_empty() {
                    tokens.push(std::mem::take(&mut buf));
                }
            }
            _ => buf.push(c),
        }
    }
    if !buf.is_empty() { tokens.push(buf); }

    let mut inset = false;
    let mut color: Option<Color> = None;
    let mut lengths: Vec<f32> = Vec::new();

    for tok in tokens {
        if tok.eq_ignore_ascii_case("inset") {
            inset = true;
        } else if let Some(c) = parse_color_legacy(&tok, is_quirks) {
            color = Some(c);
        } else if let Some(len) = parse_length(&tok)
            && let Some(px) = match len {
                Length::Percent(_) => None,
                other => other.resolve(em_basis, None, viewport),
            }
        {
            lengths.push(px);
        }
    }

    // Должно быть 2-4 длины (offset-x, offset-y, blur?, spread?).
    let (offset_x, offset_y, blur, spread) = match lengths.as_slice() {
        [x, y] => (*x, *y, 0.0, 0.0),
        [x, y, b] => (*x, *y, *b, 0.0),
        [x, y, b, sp] => (*x, *y, *b, *sp),
        _ => return None,
    };

    Some(BoxShadow { offset_x, offset_y, blur, spread, color, inset })
}

/// Парсит одну text-shadow спецификацию. Формат:
/// `<length>{2,3} <color>?` (без inset, без spread).
fn parse_text_shadow_one(s: &str, em_basis: f32, viewport: Size, is_quirks: bool) -> Option<TextShadow> {
    // Тот же tokenization-трюк, что у box-shadow — балансируем `()`,
    // чтобы цветовые функции не разрывались.
    let mut tokens: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '(' => { depth += 1; buf.push(c); }
            ')' => { depth -= 1; buf.push(c); }
            ws if ws.is_whitespace() && depth == 0 => {
                if !buf.is_empty() {
                    tokens.push(std::mem::take(&mut buf));
                }
            }
            _ => buf.push(c),
        }
    }
    if !buf.is_empty() { tokens.push(buf); }

    let mut color: Option<Color> = None;
    let mut lengths: Vec<f32> = Vec::new();

    for tok in tokens {
        if let Some(c) = parse_color_legacy(&tok, is_quirks) {
            color = Some(c);
        } else if let Some(len) = parse_length(&tok)
            && let Some(px) = match len {
                Length::Percent(_) => None,
                other => other.resolve(em_basis, None, viewport),
            }
        {
            lengths.push(px);
        }
    }

    let (offset_x, offset_y, blur) = match lengths.as_slice() {
        [x, y] => (*x, *y, 0.0),
        [x, y, b] => (*x, *y, *b),
        _ => return None,
    };

    Some(TextShadow { offset_x, offset_y, blur, color })
}

/// CSS UI L4 §8.1: парсит keyword в `Cursor`. None = неизвестное.
fn parse_cursor_kw(s: &str) -> Option<Cursor> {
    Some(match s {
        "auto" => Cursor::Auto,
        "default" => Cursor::Default,
        "none" => Cursor::None,
        "context-menu" => Cursor::ContextMenu,
        "help" => Cursor::Help,
        "pointer" => Cursor::Pointer,
        "progress" => Cursor::Progress,
        "wait" => Cursor::Wait,
        "cell" => Cursor::Cell,
        "crosshair" => Cursor::Crosshair,
        "text" => Cursor::Text,
        "vertical-text" => Cursor::VerticalText,
        "alias" => Cursor::Alias,
        "copy" => Cursor::Copy,
        "move" => Cursor::Move,
        "no-drop" => Cursor::NoDrop,
        "not-allowed" => Cursor::NotAllowed,
        "grab" => Cursor::Grab,
        "grabbing" => Cursor::Grabbing,
        "all-scroll" => Cursor::AllScroll,
        "col-resize" => Cursor::ColResize,
        "row-resize" => Cursor::RowResize,
        "n-resize" => Cursor::NResize,
        "e-resize" => Cursor::EResize,
        "s-resize" => Cursor::SResize,
        "w-resize" => Cursor::WResize,
        "ne-resize" => Cursor::NeResize,
        "nw-resize" => Cursor::NwResize,
        "se-resize" => Cursor::SeResize,
        "sw-resize" => Cursor::SwResize,
        "ew-resize" => Cursor::EwResize,
        "ns-resize" => Cursor::NsResize,
        "nesw-resize" => Cursor::NeswResize,
        "nwse-resize" => Cursor::NwseResize,
        "zoom-in" => Cursor::ZoomIn,
        "zoom-out" => Cursor::ZoomOut,
        _ => return None,
    })
}

/// CSS Overflow L3: парсит keyword в `Overflow`. None = неизвестное.
fn parse_overflow_kw(s: &str) -> Option<Overflow> {
    match s {
        "visible" => Some(Overflow::Visible),
        "hidden" => Some(Overflow::Hidden),
        "clip" => Some(Overflow::Clip),
        "scroll" => Some(Overflow::Scroll),
        // Legacy value alias (CSS Overflow L3 §3.1): `overlay` ≡ `auto`;
        // computed value is `auto`. Lumen's scrollbars are overlay anyway.
        "auto" | "overlay" => Some(Overflow::Auto),
        _ => None,
    }
}

/// CSSOM-2 (BUG-484, срез 7): validates and canonicalizes a specified value
/// against a fixed keyword grammar (`clear`, `float`, `visibility`,
/// `box-sizing` — CSS syntax keywords are ASCII case-insensitive, so a
/// case-insensitive match against `allowed` is correct even where the
/// internal cascade parser these longhands otherwise go through happens to
/// be case-sensitive, e.g. `parse_overflow_kw` above). Returns the matching
/// entry of `allowed` (already lowercase canonical form), or `None` if `s`
/// doesn't match any of them. Not used for `overflow`/`overflow-x`/`-y` —
/// `overflow` is a two-token shorthand, out of scope for this flat grammar.
pub fn canonical_specified_keyword(s: &str, allowed: &[String]) -> Option<String> {
    let v = s.trim();
    allowed
        .iter()
        .find(|kw| kw.eq_ignore_ascii_case(v))
        .cloned()
}















































fn expand_grouped_transition_property(prop: &str) -> Vec<String> {
    // WHATWG Compat §3: `transition-property: -webkit-transform` names `transform`.
    let prop = lumen_css_parser::canonical_property_name(prop).unwrap_or(prop);
    let lower = prop.to_ascii_lowercase();
    match lower.as_str() {
        "margin" => vec!["margin-top", "margin-right", "margin-bottom", "margin-left"]
            .into_iter().map(|s| s.to_string()).collect(),
        "padding" => vec!["padding-top", "padding-right", "padding-bottom", "padding-left"]
            .into_iter().map(|s| s.to_string()).collect(),
        "border" => vec!["border-top", "border-right", "border-bottom", "border-left"]
            .into_iter().map(|s| s.to_string()).collect(),
        "border-radius" => vec!["border-top-left-radius", "border-top-right-radius", "border-bottom-right-radius", "border-bottom-left-radius"]
            .into_iter().map(|s| s.to_string()).collect(),
        _ => vec![prop.to_string()],
    }
}

#[allow(clippy::too_many_arguments)]
/// CSS Inline Layout L3 §5 — parse `initial-letter: normal | <number> <integer>?`.
///
/// Returns `(size, sink)`: `size` is the cap height in lines (≥ 1, may be
/// fractional) and `sink` is the number of in-flow lines the letter occupies
/// (`0` = `auto`, later resolved to `floor(size)`). `normal` → `(1.0, 0)`.
/// Returns `None` on malformed input, so the declaration is ignored and the
/// previous value is kept (CSS error recovery).
fn parse_initial_letter(val: &str) -> Option<(f32, u32, u8)> {
    let v = val.trim();
    if v.eq_ignore_ascii_case("normal") {
        return Some((1.0, 0, 0));
    }
    let toks: Vec<&str> = v.split_whitespace().collect();
    let keyword = |t: &str| match t.to_ascii_lowercase().as_str() {
        "drop" => Some(1u8),
        "raise" => Some(2u8),
        _ => None,
    };
    let size = |t: &str| t.parse::<f32>().ok().filter(|n| n.is_finite() && *n >= 1.0);
    match toks.as_slice() {
        [n] => Some((size(n)?, 0, 0)),
        // `drop` sinks the letter by `floor(size)` lines (`auto`), `raise` by one.
        [n, k] | [k, n] if keyword(k).is_some() => {
            let kw = keyword(k)?;
            Some((size(n)?, if kw == 2 { 1 } else { 0 }, kw))
        }
        [n, i] => {
            // A `calc()` sink is substituted as a number before this point; an `<integer>`
            // computed from a fractional result rounds to the nearest one.
            let sink = i.parse::<f32>().ok().filter(|n| n.is_finite())?.round();
            (sink >= 1.0).then_some((size(n)?, sink as u32, 0))
        }
        _ => None,
    }
}


/// CSS Grid L1 §7.3 — parse `grid-template-areas` value.
///
/// Input: a CSS string value like `'"header header" "sidebar main"'`.
/// Each quoted string defines one row; tokens within the string are cell
/// names. `"."` (dot) is the null cell token (unnamed). Returns a 2D grid:
/// outer vec = rows top-to-bottom, inner vec = column names left-to-right.
///
/// Malformed rows (different column count) are silently dropped to keep the
/// grid rectangular.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub fn parse_grid_template_areas(val: &str) -> Vec<Vec<String>> {
    // Extract all quoted strings in order.
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut s = val.trim();
    while !s.is_empty() {
        s = s.trim_start();
        if s.starts_with('"') || s.starts_with('\'') {
            let quote = s.chars().next().unwrap();
            s = &s[1..];
            let end = s.find(quote).unwrap_or(s.len());
            let row_str = &s[..end];
            s = if end < s.len() { &s[end + 1..] } else { "" };
            let cells: Vec<String> = row_str
                .split_whitespace()
                .map(|t| t.to_string())
                .collect();
            if !cells.is_empty() {
                rows.push(cells);
            }
        } else {
            // Skip unexpected token.
            let next = s.find(|c: char| c.is_whitespace() || c == '"' || c == '\'').unwrap_or(s.len());
            s = &s[next..];
        }
    }
    // Ensure all rows have the same column count (take minimum; drop trailing).
    if rows.is_empty() {
        return rows;
    }
    let cols = rows.iter().map(Vec::len).min().unwrap_or(0);
    rows.retain(|r| r.len() == cols);
    rows
}

/// CSS Sizing L4 §6.1 — парсит `<ratio>`: либо одно положительное
/// число (трактуется как W:1), либо `W / H` пара. Phase 0 не
/// поддерживает `auto <ratio>` форму (она бы хранилась как fallback,
/// но требует расширения структуры).
fn parse_aspect_ratio_value(s: &str) -> Option<(f32, f32)> {
    let s = s.trim();
    if let Some((w_str, h_str)) = s.split_once('/') {
        let w = w_str.trim().parse::<f32>().ok()?;
        let h = h_str.trim().parse::<f32>().ok()?;
        if w > 0.0 && h > 0.0 {
            return Some((w, h));
        }
        return None;
    }
    // Single number — W:1.
    let v = s.parse::<f32>().ok()?;
    if v > 0.0 {
        Some((v, 1.0))
    } else {
        None
    }
}

/// CSS Sizing L4 §6.1 — the `auto && <ratio>` form (`auto 3 / 1`, `3 / 1 auto`): the
/// `<ratio>` part, or `None` when `s` is not that form.
fn parse_auto_aspect_ratio_value(s: &str) -> Option<(f32, f32)> {
    let s = s.trim();
    let rest = match (s.get(..4), s.len().checked_sub(4).and_then(|i| s.get(i..))) {
        (Some(head), _) if head.eq_ignore_ascii_case("auto") => &s[4..],
        (_, Some(tail)) if tail.eq_ignore_ascii_case("auto") => &s[..s.len() - 4],
        _ => return None,
    };
    // `auto3/1` is not a valid token sequence — a separator must follow/precede `auto`.
    let separated = if s.len() > rest.len() && s[..4].eq_ignore_ascii_case("auto") {
        rest.starts_with(char::is_whitespace)
    } else {
        rest.ends_with(char::is_whitespace)
    };
    separated.then(|| parse_aspect_ratio_value(rest)).flatten()
}

#[cfg(test)]
mod tests;
