//! TrueType / OpenType парсер и растеризатор глифов для Lumen.
//!
//! Phase 0 минимум: загрузить шрифт, найти таблицы по тегу, прочитать
//! cmap → glyph index, glyf → outline, обнаружить advance widths из hmtx,
//! растеризовать outline в bitmap. Этого достаточно для текста Latin/
//! Cyrillic без hinting, kerning и ligatures.
//!
//! TTF/OTF — формат с большим количеством обязательных и опциональных
//! таблиц; реализуем по мере необходимости. Шейпинг — через `rustybuzz`
//! (LIB-1..LIB-3, ADR-027) за trait-anchor `lumen_core::ext::TextShaper`,
//! см. [`text_shaper::active_text_shaper`]. CFF outlines (PostScript-OpenType
//! `.otf`, U-2 этап 2) поддержаны — см. [`cff::Cff`] (Type 2 charstrings,
//! CID-keyed CFF).
//! Color glyphs: `COLR` v0 + `CPAL` поддержаны — см. [`colr::Colr`] и
//! [`cpal::Cpal`] (layered glyphs + палитры для CSS `font-palette`).
//! Не поддерживается (отложено): hinting (TT instructions), CFF2 (variable
//! PostScript outlines), сложные скрипты / mark-позиционирование, `COLR` v1
//! paint graph (градиенты/трансформы), sbix, bitmap strikes (EBDT/EBLC).

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

pub mod avar;
pub mod binary;
pub mod cff;
pub mod unicode_range;
pub mod woff2;
pub mod cmap;
pub mod colr;
pub mod cpal;
pub mod delta_set_index_map;
pub mod face;
mod font_cache;
pub mod fvar;
pub mod glyf;
pub mod gvar;
pub mod head;
pub mod text_shaper;
pub mod hvar;
pub mod item_variation;
pub mod hhea;
pub mod hmtx;
pub mod loca;
pub mod maxp;
pub mod metric_override;
pub mod mvar;
pub mod name;
pub mod os2;
pub mod post;
pub mod rasterizer;
pub mod font_registry;
pub mod system_fonts;
pub mod variation;
pub mod variation_coords;
pub mod variation_settings;
pub mod vvar;

pub use avar::{Avar, AxisValueMap, SegmentMap};
pub use binary::BinaryReader;
pub use cff::Cff;
pub use cmap::{Cmap, OwnedCmap};
pub use colr::{BaseGlyph, Colr, Layer, PALETTE_INDEX_FOREGROUND};
pub use cpal::{Cpal, PaletteColor};
pub use delta_set_index_map::{DeltaSetIndex, DeltaSetIndexMap};
pub use face::{Font, FontError, OffsetTable, TableRecord};
pub use fvar::{Fvar, NamedInstance, VariationAxis};
pub use glyf::{
    Anchor, BoundingBox, CompositeComponent, Contour, Glyf, Glyph, Outline, OutlinePoint,
};
pub use gvar::{GlyphVariationData, Gvar, PointNumbers, TupleVariation};
pub use head::{Head, IndexToLocFormat};
pub use text_shaper::{RustybuzzShaper, active_text_shaper, font_fingerprint};
pub use hvar::Hvar;
pub use item_variation::{
    ItemVariationData, ItemVariationStore, RegionAxisCoordinates, VariationRegion,
    VariationRegionList,
};
pub use hhea::Hhea;
pub use hmtx::Hmtx;
pub use loca::Loca;
pub use maxp::Maxp;
pub use metric_override::parse_metric_override_percent;
pub use mvar::{Mvar, ValueRecord};
pub use name::Name;
pub use os2::Os2;
pub use post::Post;
pub use rasterizer::{outline_polylines, Bitmap, Rasterizer};
pub use font_registry::FontRegistry;
pub use unicode_range::{UnicodeRange, parse_unicode_ranges, codepoint_in_ranges};
pub use system_fonts::{SystemFontIndex, shared_system_index};
pub use variation::apply_variations_to_simple_outline;
pub use variation_coords::VariationCoords;
pub use variation_settings::parse_variation_settings;
pub use vvar::Vvar;
pub use woff2::{decode_woff1, decode_woff2, is_woff1, is_woff2, maybe_decode_font};
