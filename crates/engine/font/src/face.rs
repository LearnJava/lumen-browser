//! Корневая структура шрифта: разбор offset table и таблиц-каталога.
//!
//! Spec: <https://learn.microsoft.com/en-us/typography/opentype/spec/otff>.

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use std::fmt;

use crate::binary::BinaryReader;

/// Заголовок TTF/OTF файла. Указывает, сколько таблиц в шрифте.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffsetTable {
    pub sfnt_version: u32,
    pub num_tables: u16,
    pub search_range: u16,
    pub entry_selector: u16,
    pub range_shift: u16,
}

impl OffsetTable {
    /// `0x00010000` — TrueType outlines.
    pub const SFNT_TRUETYPE: u32 = 0x00010000;
    /// `'OTTO'` — CFF/PostScript outlines в OpenType.
    pub const SFNT_OPENTYPE: u32 = 0x4F54544F;
    /// `'true'` — старый формат TrueType на macOS.
    pub const SFNT_TRUE: u32 = 0x74727565;

    pub fn read(r: &mut BinaryReader) -> Result<Self, FontError> {
        Ok(Self {
            sfnt_version: r.read_u32().ok_or(FontError::UnexpectedEof)?,
            num_tables: r.read_u16().ok_or(FontError::UnexpectedEof)?,
            search_range: r.read_u16().ok_or(FontError::UnexpectedEof)?,
            entry_selector: r.read_u16().ok_or(FontError::UnexpectedEof)?,
            range_shift: r.read_u16().ok_or(FontError::UnexpectedEof)?,
        })
    }
}

/// Запись в каталоге таблиц: где в файле лежит конкретная таблица.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRecord {
    pub tag: [u8; 4],
    pub checksum: u32,
    pub offset: u32,
    pub length: u32,
}

impl TableRecord {
    pub fn read(r: &mut BinaryReader) -> Result<Self, FontError> {
        Ok(Self {
            tag: r.read_tag().ok_or(FontError::UnexpectedEof)?,
            checksum: r.read_u32().ok_or(FontError::UnexpectedEof)?,
            offset: r.read_u32().ok_or(FontError::UnexpectedEof)?,
            length: r.read_u32().ok_or(FontError::UnexpectedEof)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    UnexpectedEof,
    InvalidSfntVersion(u32),
    TableOutOfBounds([u8; 4]),
    TableNotFound([u8; 4]),
    InvalidTable([u8; 4]),
    /// Structural error in WOFF/WOFF2 container or unsupported feature.
    InvalidData(&'static str),
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => f.write_str("unexpected end of font data"),
            Self::InvalidSfntVersion(v) => write!(f, "invalid sfnt version: {v:#010x}"),
            Self::TableOutOfBounds(tag) => write!(f, "table {} out of bounds", tag_str(tag)),
            Self::TableNotFound(tag) => write!(f, "table {} not found", tag_str(tag)),
            Self::InvalidTable(tag) => write!(f, "table {} malformed", tag_str(tag)),
            Self::InvalidData(msg) => write!(f, "invalid font data: {msg}"),
        }
    }
}

impl std::error::Error for FontError {}

fn tag_str(tag: &[u8; 4]) -> String {
    String::from_utf8_lossy(tag).into_owned()
}

/// Распарсенный шрифт: каталог таблиц + ссылка на оригинальные байты.
/// Сами таблицы (cmap, glyf, …) разбираются по запросу.
#[derive(Debug, Clone)]
pub struct Font<'a> {
    data: &'a [u8],
    offset_table: OffsetTable,
    tables: Vec<TableRecord>,
}

impl<'a> Font<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, FontError> {
        let mut r = BinaryReader::new(data);
        let offset_table = OffsetTable::read(&mut r)?;
        match offset_table.sfnt_version {
            OffsetTable::SFNT_TRUETYPE
            | OffsetTable::SFNT_OPENTYPE
            | OffsetTable::SFNT_TRUE => {}
            other => return Err(FontError::InvalidSfntVersion(other)),
        }
        let mut tables = Vec::with_capacity(offset_table.num_tables as usize);
        for _ in 0..offset_table.num_tables {
            tables.push(TableRecord::read(&mut r)?);
        }
        Ok(Self {
            data,
            offset_table,
            tables,
        })
    }

    /// Байты шрифта, из которых он разобран.
    pub fn data(&self) -> &'a [u8] {
        self.data
    }

    pub fn offset_table(&self) -> &OffsetTable {
        &self.offset_table
    }

    pub fn tables(&self) -> &[TableRecord] {
        &self.tables
    }

    /// Возвращает байты таблицы по 4-байтовому тегу, либо `None`,
    /// если таблицы нет / она выходит за границы файла.
    pub fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        let rec = self.tables.iter().find(|t| &t.tag == tag)?;
        let start = rec.offset as usize;
        let end = start.checked_add(rec.length as usize)?;
        self.data.get(start..end)
    }

    pub fn head(&self) -> Result<crate::head::Head, FontError> {
        let data = self.table(b"head").ok_or(FontError::TableNotFound(*b"head"))?;
        crate::head::Head::parse(data)
    }

    pub fn maxp(&self) -> Result<crate::maxp::Maxp, FontError> {
        let data = self.table(b"maxp").ok_or(FontError::TableNotFound(*b"maxp"))?;
        crate::maxp::Maxp::parse(data)
    }

    pub fn cmap(&self) -> Result<crate::cmap::Cmap<'a>, FontError> {
        let data = self.table(b"cmap").ok_or(FontError::TableNotFound(*b"cmap"))?;
        crate::cmap::Cmap::parse(data)
    }

    pub fn hhea(&self) -> Result<crate::hhea::Hhea, FontError> {
        let data = self.table(b"hhea").ok_or(FontError::TableNotFound(*b"hhea"))?;
        crate::hhea::Hhea::parse(data)
    }

    pub fn hmtx(&self) -> Result<crate::hmtx::Hmtx<'a>, FontError> {
        let hhea = self.hhea()?;
        let maxp = self.maxp()?;
        let data = self.table(b"hmtx").ok_or(FontError::TableNotFound(*b"hmtx"))?;
        crate::hmtx::Hmtx::parse(data, hhea.number_of_h_metrics, maxp.num_glyphs)
    }

    pub fn loca(&self) -> Result<crate::loca::Loca<'a>, FontError> {
        let head = self.head()?;
        let maxp = self.maxp()?;
        let data = self.table(b"loca").ok_or(FontError::TableNotFound(*b"loca"))?;
        crate::loca::Loca::parse(data, head.index_to_loc_format, maxp.num_glyphs)
    }

    pub fn glyf(&self) -> Result<crate::glyf::Glyf<'a>, FontError> {
        let data = self.table(b"glyf").ok_or(FontError::TableNotFound(*b"glyf"))?;
        Ok(crate::glyf::Glyf::new(data))
    }

    /// `CFF ` — Compact Font Format (PostScript Type 2 outlines). Present in
    /// OpenType fonts with `'OTTO'` sfnt version instead of `glyf`/`loca`.
    /// Returns `Err(TableNotFound)` for TrueType-outline fonts. Outlines are
    /// produced as pre-flattened `Outline::Simple` glyphs, so callers use the
    /// same [`Font::glyph_resolved`] path regardless of outline format.
    pub fn cff(&self) -> Result<crate::cff::Cff<'a>, FontError> {
        let data = self.table(b"CFF ").ok_or(FontError::TableNotFound(*b"CFF "))?;
        crate::cff::Cff::parse(data)
    }

    /// `true` if the font stores outlines in a `CFF ` table (PostScript) rather
    /// than `glyf` (TrueType).
    pub fn has_cff(&self) -> bool {
        self.table(b"CFF ").is_some()
    }

    /// `COLR` — layered color glyph definitions (v0 records). Returns
    /// `Err(TableNotFound)` for a monochrome font. Pair with [`Font::cpal`]:
    /// a layer's `palette_index` addresses a CPAL palette entry, and a font
    /// with `COLR` but no `CPAL` is malformed (every layer would then paint
    /// in the text color).
    pub fn colr(&self) -> Result<crate::colr::Colr, FontError> {
        let data = self.table(b"COLR").ok_or(FontError::TableNotFound(*b"COLR"))?;
        crate::colr::Colr::parse(data)
    }

    /// `CPAL` — color palettes referenced by `COLR` layers. The CSS
    /// `font-palette` property (CSS Fonts L4 §11.3) selects among these.
    /// Returns `Err(TableNotFound)` for a monochrome font.
    pub fn cpal(&self) -> Result<crate::cpal::Cpal, FontError> {
        let data = self.table(b"CPAL").ok_or(FontError::TableNotFound(*b"CPAL"))?;
        crate::cpal::Cpal::parse(data)
    }

    pub fn name(&self) -> Result<crate::name::Name, FontError> {
        let data = self.table(b"name").ok_or(FontError::TableNotFound(*b"name"))?;
        crate::name::Name::parse(data)
    }

    pub fn os2(&self) -> Result<crate::os2::Os2, FontError> {
        let data = self.table(b"OS/2").ok_or(FontError::TableNotFound(*b"OS/2"))?;
        crate::os2::Os2::parse(data)
    }

    /// `post` — PostScript Information Table. Содержит italic angle и
    /// рекомендуемые underline metrics (position + thickness в font
    /// units), is_fixed_pitch hint. Используется `lumen-paint` для
    /// font-specific позиционирования underline-линий (раньше hardcoded
    /// ≈ baseline + 10% font_size — теперь можно брать `post`-значение
    /// и масштабировать по `font_size / units_per_em`). Phase 0 —
    /// только header; glyph name table (v2.0+) отложена.
    pub fn post(&self) -> Result<crate::post::Post, FontError> {
        let data = self.table(b"post").ok_or(FontError::TableNotFound(*b"post"))?;
        crate::post::Post::parse(data)
    }

    /// `fvar` (Font Variations) — описание variation axes (wght / wdth / slnt /
    /// opsz / ital / custom). Возвращает `Err(TableNotFound)` для non-variable
    /// fonts (обычные `.ttf` / `.otf` без вариаций — каков и bundled Inter
    /// Regular). Phase 0 — парсятся только axis records, без instances
    /// (Variable Fonts L1 enabler).
    pub fn fvar(&self) -> Result<crate::fvar::Fvar, FontError> {
        let data = self.table(b"fvar").ok_or(FontError::TableNotFound(*b"fvar"))?;
        crate::fvar::Fvar::parse(data)
    }

    /// `avar` (Axis Variations) — piecewise-linear перенормализация осей из
    /// linear-normalized `[-1, 0, 1]` в spec-correct normalized для lookup в
    /// `gvar`. Опционально: variable font может не иметь `avar`, и тогда
    /// все оси трактуются как identity (`Avar::default()` тоже identity).
    /// Возвращает `Err(TableNotFound)`, если таблицы нет — caller обычно
    /// fallback на identity.
    pub fn avar(&self) -> Result<crate::avar::Avar, FontError> {
        let data = self.table(b"avar").ok_or(FontError::TableNotFound(*b"avar"))?;
        crate::avar::Avar::parse(data)
    }

    /// `gvar` (Glyph Variations) — per-glyph variation deltas для outline
    /// points (включая 4 phantom points). При активном variation-instance
    /// rasterizer для каждого глифа: берёт base-outline из `glyf`, обходит
    /// tuple variations, вычисляет scalar по tent-функции (peak +
    /// опциональный intermediate region), умножает delta-векторы на scalar
    /// и прибавляет к координатам указанных точек; для не-упомянутых
    /// точек применяется IUP (Interpolation of Untouched Points).
    /// Phase 0 — parser; IUP и runtime в rasterizer-е — отдельная задача.
    /// Возвращает `Err(TableNotFound)` для non-variable fonts.
    pub fn gvar(&self) -> Result<crate::gvar::Gvar<'a>, FontError> {
        let data = self.table(b"gvar").ok_or(FontError::TableNotFound(*b"gvar"))?;
        crate::gvar::Gvar::parse(data)
    }

    /// `HVAR` (Horizontal Metrics Variations) — variation deltas для
    /// advance width / LSB / RSB per glyph. При активном variation-
    /// instance шрифта runtime берёт base-метрики из `hmtx`, ищет
    /// (outer, inner)-индекс через `Hvar::advance_width_index(glyph_id)`,
    /// вычисляет delta через `ItemVariationStore::evaluate(coords)` и
    /// прибавляет к base. Опционально — variable font может не иметь
    /// HVAR. Возвращает `Err(TableNotFound)` для не-VF и для VF без HVAR.
    pub fn hvar(&self) -> Result<crate::hvar::Hvar, FontError> {
        let data = self.table(b"HVAR").ok_or(FontError::TableNotFound(*b"HVAR"))?;
        crate::hvar::Hvar::parse(data)
    }

    /// Advance width for `glyph_id` with HVAR variation deltas applied.
    ///
    /// Returns the base advance width (from `hmtx`) adjusted by the HVAR
    /// delta at the given normalized axis `coords`. Falls back to base if
    /// `coords` is empty, HVAR is absent, or the delta lookup fails.
    ///
    /// `coords`: normalized axis values after `avar` renormalization, in
    /// `[-1.0, 1.0]` per axis. Length must equal `fvar.axis_count`; shorter
    /// vec → identity delta per `ItemVariationStore::evaluate` semantics.
    pub fn advance_width_varied(
        &self,
        glyph_id: u16,
        hmtx: &crate::hmtx::Hmtx<'_>,
        coords: &[f32],
    ) -> u16 {
        let base = hmtx.advance_width(glyph_id).unwrap_or(0);
        if coords.is_empty() {
            return base;
        }
        let Ok(hvar) = self.hvar() else {
            return base;
        };
        let idx = hvar.advance_width_index(glyph_id);
        let delta = hvar.store.evaluate(idx.outer, idx.inner, coords).unwrap_or(0.0);
        (base as f32 + delta).round().clamp(0.0, f32::from(u16::MAX)) as u16
    }

    /// `VVAR` (Vertical Metrics Variations) — зеркало `HVAR` для
    /// вертикальных метрик: advance height / TSB / BSB / vertical
    /// origin Y. Используется в шрифтах с поддержкой вертикального
    /// текста (CJK vertical, Mongolian). Возвращает
    /// `Err(TableNotFound)` для шрифтов без VVAR (большинство
    /// западных VF) и для не-VF.
    pub fn vvar(&self) -> Result<crate::vvar::Vvar, FontError> {
        let data = self.table(b"VVAR").ok_or(FontError::TableNotFound(*b"VVAR"))?;
        crate::vvar::Vvar::parse(data)
    }

    /// `MVAR` (Metrics Variations) — variation deltas для глобальных
    /// метрик шрифта: x-height (`xhgt`), cap-height (`cpht`), underline
    /// position/thickness (`undo`/`unds`), strikeout (`strs`/`stro`),
    /// sub/super-script offsets (`sbxs`/`sbxy`/`sbxo`/`sbyo`/`spxs`/
    /// `spxy`/`spxo`/`spyo`), ascender/descender и др. При активном
    /// variation-instance caller берёт base-метрику из соответствующей
    /// таблицы (`OS/2`/`hhea`/`post`/...), ищет ValueRecord через
    /// `Mvar::lookup(tag)` и прибавляет delta из
    /// `ItemVariationStore.evaluate(coords)` (когда `evaluate` будет
    /// реализован). Возвращает `Err(TableNotFound)` для не-VF и для VF
    /// без MVAR (legacy VF могут не иметь — в этом случае глобальные
    /// метрики не варьируются).
    pub fn mvar(&self) -> Result<crate::mvar::Mvar, FontError> {
        let data = self.table(b"MVAR").ok_or(FontError::TableNotFound(*b"MVAR"))?;
        crate::mvar::Mvar::parse(data)
    }

    /// Удобная обёртка: glyph_id → outline. `None`, если глиф пустой
    /// (например, space). Composite-глифы возвращаются с `Outline::Composite`
    /// (компонентами) — для разрешения в простые контуры используй
    /// [`Font::glyph_resolved`].
    pub fn glyph(&self, glyph_id: u16) -> Result<Option<crate::glyf::Glyph>, FontError> {
        let loca = self.loca()?;
        let glyf = self.glyf()?;
        match loca.glyph_range(glyph_id) {
            None => Ok(None),
            Some((offset, length)) => Ok(Some(glyf.glyph_at(offset, length)?)),
        }
    }

    /// Возвращает глиф с рекурсивно развёрнутыми composite-компонентами:
    /// все ссылки на другие глифы заменены их трансформированными контурами,
    /// результат всегда `Outline::Simple`.
    ///
    /// Ограничение глубины — 8 уровней (защита от циклических ссылок в битых
    /// шрифтах). При превышении и при ссылке на отсутствующий глиф компонент
    /// тихо пропускается.
    ///
    /// Для variable fonts с заданной точкой в пространстве осей используй
    /// [`Font::glyph_resolved_with_coords`].
    pub fn glyph_resolved(
        &self,
        glyph_id: u16,
    ) -> Result<Option<crate::glyf::Glyph>, FontError> {
        if self.has_cff() {
            return self.cff()?.glyph(glyph_id);
        }
        self.glyph_resolved_inner(glyph_id, &[], None, 0)
    }

    /// Variable-fonts вариант [`Font::glyph_resolved`]: применяет gvar deltas
    /// в указанной точке пространства осей.
    ///
    /// `coords` — normalized axis coordinates (per-axis в `[-1.0, 1.0]`, длина
    /// = `fvar.axis_count` = `gvar.axis_count`). Если `coords` пуст или у
    /// шрифта нет `gvar` — функция эквивалентна `glyph_resolved` (deltas не
    /// применяются). Если длина `coords` не совпадает с `gvar.axis_count` —
    /// per-variation скип в `apply_variations_to_simple_outline` (defensive
    /// против malformed input).
    ///
    /// Для composite-глифа deltas применяются к outline-ам *каждого
    /// child-компонента независимо* до transform-а. Phase 0 ограничение:
    /// component-level gvar variations (которые сдвигают origin компонентов
    /// относительно parent-а) **не применяются** — это требует варьирования
    /// `CompositeComponent.anchor`, что отложено. На практике для variable
    /// fonts с simple-outline кириллицей (Inter-Variable строит А/В/Е/К/...
    /// composite из Latin) toggling wght/wdth корректно варьирует толщину
    /// штрихов через base-glyphs, но позиционирование компонент остаётся
    /// фиксированным (как в `Regular` instance).
    ///
    /// Глубина рекурсии — 8 уровней; защита от циклических ссылок та же,
    /// что в `glyph_resolved`.
    pub fn glyph_resolved_with_coords(
        &self,
        glyph_id: u16,
        coords: &[f32],
    ) -> Result<Option<crate::glyf::Glyph>, FontError> {
        // CFF (v1) has no variation deltas — `coords` is ignored and the static
        // outline is returned. CFF2 (variable PostScript outlines) is deferred.
        if self.has_cff() {
            return self.cff()?.glyph(glyph_id);
        }
        // Caching gvar один раз перед спуском — у composite будет много
        // обращений к `parse_glyph(child_id)`, и каждое требует `Gvar`.
        let gvar = if coords.is_empty() {
            None
        } else {
            self.gvar().ok()
        };
        self.glyph_resolved_inner(glyph_id, coords, gvar.as_ref(), 0)
    }

    fn glyph_resolved_inner(
        &self,
        glyph_id: u16,
        coords: &[f32],
        gvar: Option<&crate::gvar::Gvar<'a>>,
        depth: u32,
    ) -> Result<Option<crate::glyf::Glyph>, FontError> {
        const MAX_DEPTH: u32 = 8;
        if depth > MAX_DEPTH {
            return Ok(None);
        }

        let Some(mut glyph) = self.glyph(glyph_id)? else {
            return Ok(None);
        };
        let components = match glyph.outline {
            crate::glyf::Outline::Simple(ref mut contours) => {
                if let Some(g) = gvar
                    && !coords.is_empty()
                    && let Ok(Some(gvd)) = g.parse_glyph(glyph_id)
                {
                    crate::variation::apply_variations_to_simple_outline(
                        contours,
                        &gvd.tuple_variations,
                        coords,
                    );
                }
                return Ok(Some(glyph));
            }
            crate::glyf::Outline::Composite(c) => c,
        };

        let mut merged: Vec<crate::glyf::Contour> = Vec::new();
        for comp in components {
            let Some(sub) =
                self.glyph_resolved_inner(comp.glyph_id, coords, gvar, depth + 1)?
            else {
                continue;
            };
            let crate::glyf::Outline::Simple(sub_contours) = sub.outline else {
                continue; // не должно случаться после рекурсии, но защитимся
            };

            // Считаем XY-смещение компонента в координатах parent-а.
            // Anchor::Offset — берём напрямую. Anchor::Points — ищем
            // parent.point[parent_idx] в `merged` (уже-собранные контуры
            // от предыдущих компонент) и child.point[child_idx] в
            // `sub_contours` после применения transform-а; смещение =
            // parent_xy − transformed_child_xy.
            let (dx, dy) = match comp.anchor {
                crate::glyf::Anchor::Offset(dx, dy) => (dx, dy),
                crate::glyf::Anchor::Points { parent: pi, child: ci } => {
                    let parent_xy = nth_point_xy(&merged, pi as usize);
                    let transformed_child = nth_point_xy(&sub_contours, ci as usize)
                        .map(|(cx, cy)| {
                            let tx = comp.transform[0] * cx + comp.transform[2] * cy;
                            let ty = comp.transform[1] * cx + comp.transform[3] * cy;
                            (tx, ty)
                        });
                    match (parent_xy, transformed_child) {
                        (Some((px, py)), Some((tx, ty))) => (px - tx, py - ty),
                        // Если хотя бы одна точка не найдена (битый шрифт
                        // или out-of-range index) — fallback на (0, 0);
                        // компонент окажется в parent-origin. Визуально
                        // приемлемо для legacy edge-case (раньше офсет
                        // всегда был (0, 0)).
                        _ => (0.0, 0.0),
                    }
                }
            };

            // Подавляющее большинство компонентов реальных шрифтов ставит
            // базовый глиф на место без поворота и масштаба: у корпуса Inter
            // (382 gid, достижимых через cmap) таких 450 компонентов из 450.
            // Для них общая формула вырождается в целое сложение — см.
            // `shift_points` (BUG-405 срез 19).
            let shift = integer_shift(&comp.transform, dx, dy);

            for contour in sub_contours {
                let points = match shift {
                    Some((dxi, dyi)) => shift_points(contour.points, dxi, dyi),
                    None => transform_points(contour.points, &comp.transform, dx, dy),
                };
                merged.push(crate::glyf::Contour { points });
            }
        }

        // BUG-423: bbox берём по собранным контурам, а не из заголовка
        // composite-глифа. Заголовочный bbox описывает parent-а до сборки и в
        // реальных шрифтах бывает попросту битым — «YS Text Home» (ya.ru)
        // пишет у кириллических композитов сдвинутую четвёрку, где `x_max <
        // x_min`; растеризатор на таком боксе отдавал `None`, и буква молча
        // исчезала со страницы, оставляя пробел своей ширины (advance берётся
        // из `hmtx` и оставался верным). Пустой `merged` (все компоненты
        // пропущены) — оставляем заголовочный bbox, рисовать всё равно нечего.
        let bbox = crate::glyf::bbox_from_contours(&merged).unwrap_or(glyph.bbox);
        Ok(Some(crate::glyf::Glyph {
            bbox,
            outline: crate::glyf::Outline::Simple(merged),
        }))
    }
}

/// 2×2 матрица компонента, не меняющая форму: `[a, b, c, d] = [1, 0, 0, 1]`.
/// Ровно это значение кладёт разбор composite-глифа (`glyf::parse_composite`),
/// когда у компонента нет ни одного из флагов масштаба (`WE_HAVE_A_SCALE` и
/// соседей), поэтому сравнение точное, а не с допуском.
const IDENTITY_TRANSFORM: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

/// Условие, при котором сборка компонента сводится к целому сложению:
/// матрица тождественна и сдвиг целый. Возвращает сам сдвиг, чтобы вызывающий
/// не считал его повторно.
///
/// Предикат намеренно узкий: любой масштаб, поворот или дробный сдвиг уводит
/// компонент на общую формулу [`transform_points`], где f32-арифметика
/// обязательна. Расширять его «почти-тождественными» матрицами нельзя —
/// эквивалентность в [`shift_points`] доказывается точностью f32 на целых, а
/// не близостью значений.
fn integer_shift(transform: &[f32; 4], dx: f32, dy: f32) -> Option<(i32, i32)> {
    if *transform == IDENTITY_TRANSFORM && dx.fract() == 0.0 && dy.fract() == 0.0 {
        Some((dx as i32, dy as i32))
    } else {
        None
    }
}

/// Общий случай: `(x', y') = (a·x + c·y + dx, b·x + d·y + dy)` в f32.
fn transform_points(
    points: Vec<crate::glyf::OutlinePoint>,
    transform: &[f32; 4],
    dx: f32,
    dy: f32,
) -> Vec<crate::glyf::OutlinePoint> {
    points
        .into_iter()
        .map(|p| {
            let x = p.x as f32;
            let y = p.y as f32;
            let nx = transform[0] * x + transform[2] * y + dx;
            let ny = transform[1] * x + transform[3] * y + dy;
            crate::glyf::OutlinePoint {
                x: nx.round() as i16,
                y: ny.round() as i16,
                on_curve: p.on_curve,
            }
        })
        .collect()
}

/// Частный случай [`transform_points`] при тождественной матрице и целых
/// `dx`/`dy` — целое сложение вместо четырёх умножений, двух сложений и двух
/// `round()` на точку (BUG-405 срез 19: 0.94 мс из 1.08 мс статьи сборки).
///
/// Результат совпадает с общей формулой **побитово**, а не приближённо:
/// - при `a = d = 1, b = c = 0` формула вырождается в `x + dx`;
/// - `x` — это `i16`, `dx` — целое из `i16`/`i8` (`Anchor::Offset`) либо
///   разность двух таких же целых (`Anchor::Points` при тождественной
///   матрице), поэтому `|x| + |dx| < 2^17` и сложение в f32 точно (мантисса
///   24 бита);
/// - `round()` над целым значением — тождество;
/// - каст `f32 as i16` в Rust насыщающий, что здесь повторяет `clamp`.
fn shift_points(
    points: Vec<crate::glyf::OutlinePoint>,
    dx: i32,
    dy: i32,
) -> Vec<crate::glyf::OutlinePoint> {
    points
        .into_iter()
        .map(|p| crate::glyf::OutlinePoint {
            x: (p.x as i32 + dx).clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            y: (p.y as i32 + dy).clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            on_curve: p.on_curve,
        })
        .collect()
}

/// Возвращает XY n-ой точки в линейном обходе всех контуров. Per
/// OpenType spec точки composite-глифа индексируются глобально по
/// всем контурам подряд. Используется для point-based выравнивания
/// компонент в `glyph_resolved_inner`.
fn nth_point_xy(contours: &[crate::glyf::Contour], idx: usize) -> Option<(f32, f32)> {
    let mut counter = 0usize;
    for contour in contours {
        if idx < counter + contour.points.len() {
            let p = contour.points[idx - counter];
            return Some((p.x as f32, p.y as f32));
        }
        counter += contour.points.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_offset_table(out: &mut Vec<u8>, num_tables: u16) {
        out.extend_from_slice(&OffsetTable::SFNT_TRUETYPE.to_be_bytes());
        out.extend_from_slice(&num_tables.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes()); // search_range
        out.extend_from_slice(&0u16.to_be_bytes()); // entry_selector
        out.extend_from_slice(&0u16.to_be_bytes()); // range_shift
    }

    fn write_record(out: &mut Vec<u8>, tag: &[u8; 4], offset: u32, length: u32) {
        out.extend_from_slice(tag);
        out.extend_from_slice(&0u32.to_be_bytes()); // checksum
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&length.to_be_bytes());
    }

    #[test]
    fn parse_empty_font() {
        let mut bytes = Vec::new();
        write_offset_table(&mut bytes, 0);
        let font = Font::parse(&bytes).unwrap();
        assert_eq!(font.offset_table.num_tables, 0);
        assert!(font.tables.is_empty());
    }

    #[test]
    fn parse_with_two_tables() {
        let mut bytes = Vec::new();
        write_offset_table(&mut bytes, 2);
        write_record(&mut bytes, b"head", 100, 54);
        write_record(&mut bytes, b"glyf", 200, 50);

        let font = Font::parse(&bytes).unwrap();
        assert_eq!(font.tables.len(), 2);
        assert_eq!(&font.tables[0].tag, b"head");
        assert_eq!(font.tables[0].offset, 100);
        assert_eq!(&font.tables[1].tag, b"glyf");
    }

    #[test]
    fn table_lookup_returns_correct_slice() {
        let mut bytes = Vec::new();
        write_offset_table(&mut bytes, 1);
        // длина offset table = 12, длина одной записи = 16 → таблица начинается с 28.
        write_record(&mut bytes, b"data", 28, 4);
        bytes.extend_from_slice(b"hi!!");

        let font = Font::parse(&bytes).unwrap();
        assert_eq!(font.table(b"data"), Some(&b"hi!!"[..]));
        assert_eq!(font.table(b"nope"), None);
    }

    #[test]
    fn table_out_of_bounds_returns_none() {
        let mut bytes = Vec::new();
        write_offset_table(&mut bytes, 1);
        // offset за пределами файла
        write_record(&mut bytes, b"bad!", 9999, 4);
        let font = Font::parse(&bytes).unwrap();
        assert_eq!(font.table(b"bad!"), None);
    }

    #[test]
    fn invalid_sfnt_rejected() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&0xdeadbeefu32.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        match Font::parse(&bytes) {
            Err(FontError::InvalidSfntVersion(v)) => assert_eq!(v, 0xdeadbeef),
            other => panic!("expected InvalidSfntVersion, got {other:?}"),
        }
    }

    #[test]
    fn truncated_record_rejected() {
        let mut bytes = Vec::new();
        write_offset_table(&mut bytes, 1);
        // только половина записи (8 байт вместо 16)
        bytes.extend_from_slice(b"head");
        bytes.extend_from_slice(&0u32.to_be_bytes());
        assert!(matches!(Font::parse(&bytes), Err(FontError::UnexpectedEof)));
    }

    #[test]
    fn opentype_sfnt_accepted() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&OffsetTable::SFNT_OPENTYPE.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        let font = Font::parse(&bytes).unwrap();
        assert_eq!(font.offset_table.sfnt_version, OffsetTable::SFNT_OPENTYPE);
    }

    fn make_contour(points: &[(i16, i16)]) -> crate::glyf::Contour {
        crate::glyf::Contour {
            points: points
                .iter()
                .map(|&(x, y)| crate::glyf::OutlinePoint {
                    x,
                    y,
                    on_curve: true,
                })
                .collect(),
        }
    }

    #[test]
    fn nth_point_xy_first_contour() {
        // Один контур из 3 точек: индексы 0..2 возвращают эти точки.
        let contours = vec![make_contour(&[(10, 20), (30, 40), (50, 60)])];
        assert_eq!(super::nth_point_xy(&contours, 0), Some((10.0, 20.0)));
        assert_eq!(super::nth_point_xy(&contours, 1), Some((30.0, 40.0)));
        assert_eq!(super::nth_point_xy(&contours, 2), Some((50.0, 60.0)));
    }

    #[test]
    fn nth_point_xy_crosses_contour_boundary() {
        // Два контура — глобальный index продолжается во второй после
        // окончания первого. Per OpenType spec точки composite-глифа
        // нумеруются последовательно по всем контурам.
        let contours = vec![
            make_contour(&[(0, 0), (1, 1)]),
            make_contour(&[(2, 2), (3, 3)]),
        ];
        assert_eq!(super::nth_point_xy(&contours, 0), Some((0.0, 0.0)));
        assert_eq!(super::nth_point_xy(&contours, 1), Some((1.0, 1.0)));
        assert_eq!(super::nth_point_xy(&contours, 2), Some((2.0, 2.0)));
        assert_eq!(super::nth_point_xy(&contours, 3), Some((3.0, 3.0)));
    }

    #[test]
    fn nth_point_xy_out_of_range_returns_none() {
        let contours = vec![make_contour(&[(0, 0), (1, 1)])];
        assert_eq!(super::nth_point_xy(&contours, 5), None);
        assert_eq!(super::nth_point_xy(&[], 0), None);
    }

    // ─── advance_width_varied ────────────────────────────────────────────────

    /// Builds a minimal TTF with a single HVAR table that contains an empty
    /// ItemVariationStore (no regions, no data blocks). The identity advance-
    /// width mapping applies: outer=0, inner=glyph_id. With no data blocks,
    /// evaluate(0, glyph_id, coords) → None → delta=0.
    fn build_font_with_minimal_hvar() -> Vec<u8> {
        // IVS: format=1, region_list_offset=8, dataCount=0.
        // VariationRegionList: axisCount=1, regionCount=0.
        let mut ivs = Vec::<u8>::new();
        ivs.extend_from_slice(&1u16.to_be_bytes()); // format
        ivs.extend_from_slice(&8u32.to_be_bytes()); // region_list_offset (relative to IVS start)
        ivs.extend_from_slice(&0u16.to_be_bytes()); // itemVariationDataCount = 0
        ivs.extend_from_slice(&1u16.to_be_bytes()); // axisCount = 1
        ivs.extend_from_slice(&0u16.to_be_bytes()); // regionCount = 0
        // Total IVS = 14 bytes.

        // HVAR header: major=1, minor=0, store_offset=20 (after 4×4+4 header bytes),
        //              aw_map_offset=0 (identity), lsb_offset=0, rsb_offset=0.
        let mut hvar = Vec::<u8>::new();
        hvar.extend_from_slice(&1u16.to_be_bytes()); // major
        hvar.extend_from_slice(&0u16.to_be_bytes()); // minor
        let store_offset: u32 = 20; // 4 × u32 fields + version(4) = 20 bytes
        hvar.extend_from_slice(&store_offset.to_be_bytes());
        hvar.extend_from_slice(&0u32.to_be_bytes()); // aw_map_offset = 0
        hvar.extend_from_slice(&0u32.to_be_bytes()); // lsb_map_offset = 0
        hvar.extend_from_slice(&0u32.to_be_bytes()); // rsb_map_offset = 0
        hvar.extend_from_slice(&ivs); // IVS bytes appended at store_offset=20

        // Font: offset table (12) + one record (16) + hvar data.
        let hvar_offset: u32 = 12 + 16; // = 28
        let hvar_len = hvar.len() as u32;

        let mut font_bytes = Vec::new();
        write_offset_table(&mut font_bytes, 1);
        write_record(&mut font_bytes, b"HVAR", hvar_offset, hvar_len);
        font_bytes.extend_from_slice(&hvar);
        font_bytes
    }

    #[test]
    fn advance_width_varied_empty_coords_returns_base() {
        // When coords is empty, no HVAR lookup is attempted — base is returned.
        let font_bytes = build_font_with_minimal_hvar();
        let font = Font::parse(&font_bytes).unwrap();
        let mut hmtx_data = Vec::new();
        hmtx_data.extend_from_slice(&600u16.to_be_bytes()); // advance_width
        hmtx_data.extend_from_slice(&80i16.to_be_bytes());  // lsb
        let hmtx = crate::hmtx::Hmtx::parse(&hmtx_data, 1, 1).unwrap();
        assert_eq!(font.advance_width_varied(0, &hmtx, &[]), 600);
    }

    #[test]
    fn advance_width_varied_no_hvar_returns_base() {
        // Font without HVAR table: falls through to base even with non-empty coords.
        let mut font_bytes = Vec::new();
        write_offset_table(&mut font_bytes, 0);
        let font = Font::parse(&font_bytes).unwrap();
        let mut hmtx_data = Vec::new();
        hmtx_data.extend_from_slice(&800u16.to_be_bytes());
        hmtx_data.extend_from_slice(&0i16.to_be_bytes());
        let hmtx = crate::hmtx::Hmtx::parse(&hmtx_data, 1, 1).unwrap();
        assert_eq!(font.advance_width_varied(0, &hmtx, &[0.5]), 800);
    }

    #[test]
    fn advance_width_varied_hvar_empty_store_returns_base() {
        // Font with HVAR but empty IVS: evaluate() returns None → delta = 0.0 → base.
        let font_bytes = build_font_with_minimal_hvar();
        let font = Font::parse(&font_bytes).unwrap();
        let mut hmtx_data = Vec::new();
        hmtx_data.extend_from_slice(&1000u16.to_be_bytes());
        hmtx_data.extend_from_slice(&50i16.to_be_bytes());
        let hmtx = crate::hmtx::Hmtx::parse(&hmtx_data, 1, 1).unwrap();
        // coords non-empty, HVAR present but empty store → delta=0 → base=1000.
        assert_eq!(font.advance_width_varied(0, &hmtx, &[0.7]), 1000);
    }

    /// Гейт среза 19 BUG-405, первое плечо: целочисленный сдвиг компонента
    /// обязан совпадать с общей f32-формулой **побитово**, а не приближённо.
    ///
    /// Проверяются те входы, где «очевидная» реализация расходится с общей
    /// формулой: переполнение i16 (каст `f32 as i16` в Rust насыщающий, а
    /// `i16::wrapping_add` — нет), отрицательные сдвиги и сами границы
    /// диапазона. Гейт живёт на уровне функций, потому что после правки
    /// одинаковый вход через оба тела шрифтом не пропустишь: тождественный
    /// компонент всегда уходит в быстрый путь.
    #[test]
    fn shift_points_matches_general_formula_bit_for_bit() {
        let pts: Vec<crate::glyf::OutlinePoint> = [
            (0i16, 0i16),
            (17, -42),
            (i16::MAX, i16::MIN),
            (i16::MIN, i16::MAX),
            (30000, -30000),
            (-1, 1),
        ]
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| crate::glyf::OutlinePoint {
            x,
            y,
            on_curve: i % 2 == 0,
        })
        .collect();

        for (dx, dy) in [
            (0i32, 0i32),
            (10, -20),
            (-500, 500),
            (i16::MAX as i32, i16::MIN as i32),
            (i16::MIN as i32, i16::MAX as i32),
        ] {
            let fast = shift_points(pts.clone(), dx, dy);
            let general =
                transform_points(pts.clone(), &IDENTITY_TRANSFORM, dx as f32, dy as f32);
            assert_eq!(fast, general, "сдвиг ({dx}, {dy}) разошёлся с общей формулой");
        }
    }

    /// Гейт среза 19 BUG-405, второе плечо: предикат быстрого пути.
    ///
    /// Реальный шрифт это плечо не гейтит — у Inter все 450 компонентов
    /// корпуса тождественные, поэтому расширение предиката (например, «считать
    /// тождественной любую матрицу без поворота») не уронило бы ни сквозной
    /// гейт, ни побитовые тесты растеризатора: масштабированного компонента им
    /// просто неоткуда взять.
    #[test]
    fn integer_shift_accepts_only_identity_with_whole_offset() {
        assert_eq!(integer_shift(&IDENTITY_TRANSFORM, 12.0, -30.0), Some((12, -30)));
        assert_eq!(integer_shift(&IDENTITY_TRANSFORM, 0.0, 0.0), Some((0, 0)));
        // Дробный сдвиг: `round()` общей формулы — не усечение, повторить его
        // целым сложением нельзя.
        assert_eq!(integer_shift(&IDENTITY_TRANSFORM, 0.5, 0.0), None);
        assert_eq!(integer_shift(&IDENTITY_TRANSFORM, 1.0, -0.25), None);
        // Масштаб, зеркало, сдвиговая и поворотная матрицы.
        assert_eq!(integer_shift(&[0.5, 0.0, 0.0, 0.5], 0.0, 0.0), None);
        assert_eq!(integer_shift(&[1.0, 0.0, 0.0, -1.0], 0.0, 0.0), None);
        assert_eq!(integer_shift(&[1.0, 0.0, 0.25, 1.0], 0.0, 0.0), None);
        assert_eq!(integer_shift(&[0.707, 0.707, -0.707, 0.707], 0.0, 0.0), None);
        // Почти-тождественная матрица — тоже общий путь: доказательство
        // побитовости опирается на точное равенство, а не на близость.
        assert_eq!(integer_shift(&[0.999_99, 0.0, 0.0, 1.0], 3.0, 4.0), None);
    }
}
