//! Box tree: block-флоу + inline-флоу.
//!
//! Каждый DOM-элемент даёт один LayoutBox. Блочные элементы стэкаются
//! вертикально. Текстовые узлы и inline-элементы (`<a>`, `<span>`, `<em>`,
//! `<strong>`, и т.д.) объединяются в `InlineRun` — анонимный бокс, в
//! котором слова переносятся как единый поток. Слова с одинаковым стилем
//! на одной строке объединяются в один фрагмент (→ один DrawText).
//!
//! Whitespace-only текст и комментарии пропускаются.

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use lumen_core::geom::{Rect, Size};
use lumen_core::ext::{HyphenationProvider, NullHyphenationProvider};
use lumen_css_parser::Stylesheet;
use lumen_dom::{build_flat_tree, Document, FlatTree, NodeData, NodeId};
use lumen_html_parser::{
    PictureParams, SizesViewport, pick_img_source, pick_picture_source,
};

use crate::style::{
    clear_cq_context, compute_pseudo_element_style, compute_pseudo_element_style_cached, compute_style,
    set_cq_axes, AlignValue,
    BackgroundImage, BorderCollapse, BoxSizing, ClearSide, ContainFlags, ContainerContext, ContainerType, Content,
    ContentItem, ComputedStyle, Direction, Display, FlexBasis, FlexDirection, FlexWrap, FloatSide,
    FontVariantCaps,
    GridAutoFlow, GridLine, GridTrackSize, Hyphens, Length, LengthOrAuto, LineBreak,
    ListStylePosition,
    ListStyleType, Overflow, OverflowWrap, Position, ScrollbarGutter, ScrollbarWidth,
    TextAlign, TextAlignLast, TextOverflow,
    TextWrapMode, TextWrapStyle,
    VerticalAlign, WordBreak,
};
use crate::counters::{precompute_counters, CounterMap, CounterStyleRegistry, QuoteSlot,
                      build_counter_style_registry, format_counter_with_registry,
                      build_list_marker_text};
use crate::subgrid::{SubgridContext, SUBGRID_COL_CTX, SUBGRID_ROW_CTX};
use crate::anchor::{collect_anchors_inline, InsetAreaKeyword};
use crate::field_sizing::field_sizing_content_intrinsic;
use crate::style::FieldSizing;
use crate::{ShapeParams, TextMeasurer};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

mod container_anchor;
pub use container_anchor::apply_container_styles;
use container_anchor::apply_anchor_positions;

mod inline_justify;
mod inline_wrap;
mod inline_wrap_preserved;
mod inline_text_overflow;
use inline_text_overflow::apply_text_overflow_string;
pub use inline_wrap::{measure_text_w, measure_text_w_families, measure_text_w_varied};
pub(crate) use inline_wrap::{measure_text_w_styled, strip_soft_hyphens};
use inline_wrap::{
    align_lines, align_one_line, ellipsize_last_line,
    apply_text_overflow_ellipsis, balance_wrap, one_line_fallback, pretty_wrap, step_line_height, wrap_inline_run,
};
// Used only by `mod tests` (super::super::X) — never called from this file's own non-test code.
#[cfg(test)]
use inline_wrap::{caps_synthesis, char_break_offset, try_hyp_break, SMALL_CAPS_SCALE};

mod grid;
mod grid_auto_cols;
mod grid_row_subgrid;
mod grid_lanes;
pub use grid::resolve_auto_fill_fit_count;
pub(crate) use grid::add_area_line_names;

mod baseline;
use baseline::BaselineSide;
mod flex;
use flex::UsedSizeOverride;
mod flex_balance;

mod multicol_abspos;
mod multicol_break;
mod multicol_flow;
mod multicol_nested;
mod multicol_table;
mod multicol_fragmentation;
mod multicol_span;
use multicol_abspos::lay_out_abs_children;
pub(crate) use multicol_abspos::establishes_abs_cb;

mod table;
mod table_anon;
mod table_collapse;
use table::{lay_out_table_row, table_intrinsic_content_width};

mod diagnostics;
pub use diagnostics::{
    BoxBuildStats, BoxCopyStats, FlexColumnCensus, LayoutInPlaceStats, LayoutKeyCensus,
    LayoutResultCacheStats,
    incremental_box_build_enabled, layout_in_place_reuse_enabled, layout_result_cache_enabled,
    set_box_build_diagnostics, set_box_time_diagnostics, set_flex_column_census,
    set_incremental_box_build, set_layout_in_place_reuse, set_layout_key_census,
    set_layout_result_cache, set_layout_result_cache_lazy, take_box_build_log,
    take_box_build_stats, take_box_build_time_log, take_box_copy_stats, take_box_probe_ns,
    take_flex_column_census, take_layout_in_place_stats, take_layout_key_census,
    take_layout_result_cache_stats,
};
use diagnostics::{
    BOX_BUILD_STATS, BOX_BUILD_TIME_LOG, BOX_CLONE_BOXES, BOX_CLONE_NS, BOX_TIME_LOG_ON,
    CV_AUTO_TOUCHED, FlexProbeKey, FLEX_COLUMN_PROBE_HEIGHTS, INDEFINITE_HEIGHT_CONSULTED,
    LAYOUT_RESULT_CACHE, LAYOUT_RESULT_CACHE_SEEN, LAYOUT_RESULT_CACHE_STATS,
    LayoutInPlaceKey, LayoutPassGuard, LayoutResultCacheMode, LayoutResultEntry, LayoutResultKey,
    UsedSizeOverrideBits, add_box_build_stats, box_build_diagnostics_on,
    cacheable_for_layout_result_cache, count_boxes, flex_column_census_on, layout_in_place_hit,
    layout_result_cache_mode, note_box_built, note_flex_column, record_layout_in_place,
    note_display_probe, note_prev_index, note_style_miss, record_layout_key_occurrence,
    resolve_block_size,
};

mod predicates;
// `pub(crate)`, not private: `vertical.rs` (crate root sibling of `box_tree`,
// not a submodule) needs `scrollbar_gutter_block`/`_block_start` — the block
// axis is physically horizontal under a vertical writing mode, so those (not
// the `_inline` pair) are the ones that apply there.
pub(crate) use predicates::{
    canvas_has_layout_subtree, embedded_document_url, embedded_image, embedded_resource_url, is_audio_element, is_canvas_element,
    is_iframe_element, is_image_element,
    blockified_legend_display, is_fieldset_element, is_fieldset_legend, is_inline_replaced_media_element, is_picture_element, is_ruby_element,
    is_ruby_base_element, is_ruby_parenthesis_element, is_ruby_text_container_element, is_ruby_text_element,
    is_video_element, rendered_legend_index, scrollbar_gutter_block, video_has_vtt_cue_tree,
    scrollbar_gutter_block_start, scrollbar_gutter_inline, scrollbar_gutter_inline_start,
};

// EE-3: when true, `lay_out` checks `b.dirty.is_clean()` and skips clean subtrees.
thread_local! {
    static INCREMENTAL_LAYOUT_MODE: Cell<bool> = const { Cell::new(false) };
}

/// Whether the deferred-clear incremental window is open — dirty bits are
/// meaningful only inside it (post-`lay_out_incremental_begin`, pre-`_finish`).
/// `apply_container_styles` uses this to tell "clean because reused" from
/// "clean because the tree is fresh" (fresh boxes default to `CLEAN`).
pub(crate) fn incremental_layout_mode() -> bool {
    INCREMENTAL_LAYOUT_MODE.with(|m| m.get())
}

thread_local! {
    /// BUG-341 S4 — master on/off switch for incremental box-build
    /// (`build_box_or_reuse`'s whole-subtree clone path), mirroring
    /// `counters::INCREMENTAL_RESTYLE`'s pattern. Off by default; S15 turns it
    /// on around `layout_mutation_incremental_restyle` at the pipeline call
    /// sites, alongside `counters::set_incremental_restyle`.
    static INCREMENTAL_BOX_BUILD: Cell<bool> = const { Cell::new(false) };
}

mod svg;
mod svg_clip;
pub(crate) use svg_clip::resolve_clip_path_url;
mod svg_filter;
pub(crate) use svg_filter::resolve_filter_url;
pub(crate) use svg::lay_out_svg_children_positions;
pub use svg::{
    FormControlKind, PreserveAspectRatio, SvgAlignX, SvgAlignY, SvgBaselineShift,
    SvgDominantBaseline, SvgMeetOrSlice, SvgShapeKind, SvgTextAnchor, SvgTransform, ViewBox,
    collect_selectlist_label, is_open_details, is_selectlist, select_widget_arrow_width,
    select_widget_font_size, SELECT_WIDGET_PAD_PX,
};
use svg::{
    build_svg_children, collect_select_label, collect_textarea_content, is_closed_popover,
    is_details_element, is_form_control_element, is_summary_element, is_svg_defs, is_svg_root,
    lay_out_svg_root, parse_preserve_aspect_ratio, parse_view_box, svg_root_own_size, ImageSource,
};
#[cfg(test)]
use svg::{
    compute_preserve_aspect_ratio_transform, parse_svg_points, parse_svg_transform,
    points_to_path_d, svg_intrinsic_ratio,
};

mod image_requests;
pub use image_requests::{
    apply_intrinsic_size, collect_background_image_requests, collect_cascade_background_image_requests,
    collect_image_requests, collect_shape_image_requests, pick_image_request_url, CrossOriginMode, ImageRequest,
};
use image_requests::resolve_image_source;

mod types;
pub use types::{AnchorScroll, AnchorScroller, BidiScope, BoxKind, BoxOrigin, BoxRole, FieldsetLegend, InlineEffectScope, InlineFrag, InlineSegment, MergedSource, LayoutBox, PseudoKind, UsedGridTracks, SvgMaskContent};

mod pseudo_text;
use pseudo_text::{
    apply_first_letter_style, apply_first_line_pseudo_styles, extract_first_letter_float,
    extract_initial_letter, first_letter_text_len, split_first_line_boxes,
    split_segments_at_first_line,
};
#[cfg(test)]
use pseudo_text::is_first_letter_box;

mod entry;
mod segment_break;
use entry::{is_collapsible_whitespace, is_discardable_text, is_invisible_control, is_wrap_whitespace, split_css_whitespace, strip_invisible_controls};
#[cfg(test)]
use entry::{apply_font_size_adjust, font_size_adjust_used};
pub use entry::{
    build_iframe_document, canvas_background_color, lay_out_incremental, layout, layout_measured,
    layout_measured_hyp, layout_measured_hyp_with_counters, layout_measured_with_counters,
    layout_mutation_incremental, layout_mutation_incremental_restyle, layout_mutation_incremental_with_counters,
    layout_metrics_relayout, layout_streaming_incremental, layout_streaming_incremental_delta,
    layout_streaming_incremental_with_counters,
};

mod inline_build;
use inline_build::{
    anon_inline_block_row, anon_inline_run, anon_style, breaks_inline_row, build_anon_text_item,
    collect_inline_segments, control_value_segments, flatten_contents, inject_marker, inject_pseudo,
    inline_baseline, inline_run_advance, inline_run_lead_space, inline_v_align, is_atomic_inline_level,
    is_inline_content, li_ordinal, probe_display, split_inline_pieces, assign_first_line_style,
    InlineEscape,
};

mod scroll_pseudos;
pub(crate) use scroll_pseudos::button_keywords;
pub use scroll_pseudos::{scroll_button_box_enabled, scroll_button_dir_enabled};
use scroll_pseudos::{inject_all_scroll_pseudos, ScrollPseudoCx};

mod build;
use build::{build_box, build_box_or_reuse};
pub use build::incremental_build_box;

mod intrinsic;
mod stretch_basis;
pub(crate) use intrinsic::{
    max_content_outer_height, max_content_outer_width, min_content_outer_width_of_contents,
};
use intrinsic::{
    flex_auto_base_main_width, flex_auto_base_main_width_from, flex_item_max_main_outer, flex_item_min_main_width,
    form_control_fit_content_width, min_content_outer_width,
    preferred_inline_block_width, preferred_inline_block_width_in_height,
};

mod shapes_floats;
mod inline_shape_wrap;
mod shape_resolve;
// `shift_tree` is also `incremental::translate_subtree`: one relocation, one implementation
// (rect + `svg_paint_matrix` + `<mask>` content move together).
pub(crate) use shapes_floats::shift_tree;
// `FloatContext` is also the float state of a vertical block (`vertical::VerticalInit`).
pub(crate) use shapes_floats::FloatContext;
use shapes_floats::shift_y_box;
// Used only by `mod tests` (super::super::X) — never called from this file's
// own non-test code.
#[cfg(test)]
use shapes_floats::{
    parse_shape_path_px, polygon_edge_x_at_y_margin, polygon_left_edge_at_y, polygon_right_edge_at_y,
};

mod bfc;
mod line_clamp_flow;
mod layout_cache;
mod layout_dispatch;
mod block_flow_trampoline;
mod fieldset;
mod flex_trampoline;
mod grid_abspos;
mod grid_trampoline;
mod grid_vertical;
mod table_height;
mod table_trampoline;
mod table_valign;
mod table_vertical;
mod multicol_trampoline;
mod multicol_vertical;
mod vertical_trampoline;
mod self_align;
mod block_align_content;
mod abs_static_align;
mod vertical_row;
mod vertical_float;
mod vertical_margins;
pub(crate) use vertical_margins::{escapes_end, escapes_start};
// WebVTT §7.2 (VTT-RENDER-S6): обход перекрытий cue-боксов контейнера cue;
// вызывает `layout_dispatch::finish_after_match`.
mod vtt_cues;

use bfc::{
    collapsed_bottom_margin, collapsed_top_margin, contained_content_height,
    has_in_flow_content, last_collapsible_child, MarginCollapseCache,
};
// Also read by `vertical::build_vertical_init` (which boxes enclose their floats).
pub(crate) use bfc::establishes_bfc;
use layout_dispatch::{lay_out, lay_out_with_used_size};

#[cfg(test)]
mod tests;

