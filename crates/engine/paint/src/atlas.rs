//! Glyph atlas — кэш растеризованных глифов в одной 8-битной alpha-текстуре.
//!
//! Phase 0 — простейший shelf packer: атлас разбивается на горизонтальные
//! «полки», глиф кладётся слева направо в текущую полку; если ширина не
//! помещается — новая полка под текущей. Не оптимально по упаковке (есть
//! Skyline, MaxRects, Guillotine), но проще, и для 200–500 уникальных
//! глифов нашего scope хватает.
//!
//! Атлас сам по себе не знает про шрифты — принимает на вход уже
//! растеризованный `Bitmap` от `lumen-font::Rasterizer`. Так atlas
//! тестируется в изоляции, а renderer связывает font + atlas сам.
//!
//! Ключ кэша — структурированный `AtlasKey { face_id, glyph_id, size_q,
//! x_phase, coords_hash }`. Поля `size_q`/`x_phase` закрывают **точную
//! растеризацию под device-пиксель** (TEXTQ-1): `size_q` — размер глифа в
//! device px (`font_size × scale_factor`), квантованный до 1/4 px, без
//! корзин-bin и без масштабирования квада; `x_phase` — субпиксельная фаза
//! пера по X (`0…3` четвертей пикселя), контур глифа растрируется со сдвигом
//! на `x_phase / 4` px. `coords_hash` — 64-битный хэш normalized
//! variation coords, который добавляет **variable-fonts caching**: один
//! `(face, glyph, size)` для двух разных `font-variation-settings` дают
//! разные записи и не перезаписывают друг друга. Empty coords (default
//! instance) → `coords_hash = 0`, ключ совпадает с pre-variable-fonts
//! поведением (backward-compatible).

// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

use std::collections::HashMap;

use lumen_font::Bitmap;

/// Композитный ключ glyph-кэша. См. module-level docs.
///
/// Caller (Renderer) формирует key через `AtlasKey::new(...)`. `coords_hash`
/// вычисляется через `AtlasKey::hash_coords(coords)` из normalized axis
/// coordinates (Variable Fonts L1, normalized в `[-1.0, 1.0]` per axis,
/// длина = `Font::fvar().axis_count`). Empty coords → `hash_coords` → 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AtlasKey {
    pub face_id: u16,
    pub glyph_id: u16,
    /// Размер растеризации в device px × 4 (квант 1/4 px).
    pub size_q: u16,
    /// Субпиксельная фаза пера по X: сдвиг контура на `x_phase / 4` px.
    pub x_phase: u8,
    pub coords_hash: u64,
}

impl AtlasKey {
    pub fn new(face_id: u16, glyph_id: u16, size_q: u16, x_phase: u8, coords_hash: u64) -> Self {
        Self { face_id, glyph_id, size_q, x_phase, coords_hash }
    }

    /// Стабильный 64-битный хэш normalized variation coords для cache key.
    /// Empty / all-zeros coords → 0 (совпадает с default-instance путём и
    /// pre-variable-fonts поведением). f32 хэшится через побитовое
    /// представление (`to_bits()`), что даёт детерминированную канонизацию
    /// `±0.0` и `NaN`-pattern-ов; для variation-coords это корректно (caller
    /// нормализует к финальной float-форме до хэширования).
    pub fn hash_coords(coords: &[f32]) -> u64 {
        if coords.is_empty() || coords.iter().all(|&c| c == 0.0) {
            return 0;
        }
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for &c in coords {
            c.to_bits().hash(&mut hasher);
        }
        hasher.finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphEntry {
    /// Левый-верхний угол глифа в атласе, в пикселях.
    pub atlas_x: u32,
    pub atlas_y: u32,
    pub width: u32,
    pub height: u32,
    /// Timestamp последнего доступа (insert/access). Для LRU эвикции.
    pub last_accessed: u64,
}

#[derive(Debug)]
pub struct GlyphAtlas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    cache: HashMap<AtlasKey, GlyphEntry>,
    cursor_x: u32,
    shelf_y: u32,
    shelf_height: u32,
    /// Помечается при каждом `insert`. Renderer следит и заливает текстуру
    /// в GPU только когда `true`, потом вызывает `mark_clean()`.
    dirty: bool,
    /// Полуинтервал строк `[y0, y1)`, изменившихся с последнего `mark_clean()`
    /// (BUG-405 срез 11). `None` — изменений нет. Renderer заливает в GPU
    /// только эти строки: новый глиф трогает десятки строк из тысячи, а
    /// заливалась вся текстура целиком.
    dirty_rows: Option<(u32, u32)>,
    /// Логический timestamp (инкрементируется при каждом доступе).
    /// Используется для LRU эвикции.
    current_tick: u64,
    /// Был ли отказ `insert` **из-за нехватки места** с момента последнего
    /// [`take_exhausted`](GlyphAtlas::take_exhausted) (BUG-435). Отказ по
    /// пустому/слишком большому битмапу флаг не поднимает: там место ни при
    /// чём и повторная попытка ничего не изменит.
    exhausted: bool,
    /// Накопленные счётчики за сессию для `resource://x-font-stats`
    /// (MCP-TOTAL-S5e): новые глифы, попадания в кэш, отказы по битмапу,
    /// отказы по месту, вытесненные записи (LRU + сбросы), сбросы атласа.
    inserts: u64,
    hits: u64,
    rejected: u64,
    out_of_space: u64,
    evicted: u64,
    resets: u64,
}

/// Итог [`GlyphAtlas::try_insert`]. Отличает «нет места» от «класть нечего»:
/// первое лечится сбросом атласа, второе — свойство самого глифа, и caller
/// имеет право запомнить его навсегда (BUG-435).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertOutcome {
    /// Глиф в атласе (положен сейчас или уже был).
    Inserted(GlyphEntry),
    /// Битмап пуст или не влезает в атлас целиком — место ни при чём.
    Rejected,
    /// Место в атласе исчерпано.
    OutOfSpace,
}

const PADDING: u32 = 1;

impl GlyphAtlas {
    pub fn new(size: u32) -> Self {
        assert!(size > 0);
        Self {
            width: size,
            height: size,
            pixels: vec![0u8; (size * size) as usize],
            cache: HashMap::new(),
            cursor_x: 0,
            shelf_y: 0,
            shelf_height: 0,
            dirty: true,
            dirty_rows: Some((0, size)),
            current_tick: 0,
            exhausted: false,
            inserts: 0,
            hits: 0,
            rejected: 0,
            out_of_space: 0,
            evicted: 0,
            resets: 0,
        }
    }

    /// Расширяет диапазон изменившихся строк на `[y0, y1)`.
    fn mark_dirty_rows(&mut self, y0: u32, y1: u32) {
        let (y0, y1) = (y0.min(self.height), y1.min(self.height));
        if y0 >= y1 {
            return;
        }
        self.dirty = true;
        self.dirty_rows = Some(match self.dirty_rows {
            Some((a, b)) => (a.min(y0), b.max(y1)),
            None => (y0, y1),
        });
    }

    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn dirty(&self) -> bool {
        self.dirty
    }
    /// Строки `[y0, y1)`, изменившиеся с последнего [`mark_clean`](Self::mark_clean).
    /// `None` при `dirty() == false`; при `true` — всегда `Some`.
    pub fn dirty_rows(&self) -> Option<(u32, u32)> {
        self.dirty_rows
    }
    pub fn mark_clean(&mut self) {
        self.dirty = false;
        self.dirty_rows = None;
    }

    pub fn get(&self, key: AtlasKey) -> Option<&GlyphEntry> {
        self.cache.get(&key)
    }

    /// Обновляет timestamp доступа для существующей записи.
    pub fn access(&mut self, key: AtlasKey) -> Option<GlyphEntry> {
        if let Some(entry) = self.cache.get_mut(&key) {
            self.current_tick = self.current_tick.saturating_add(1);
            entry.last_accessed = self.current_tick;
            return Some(*entry);
        }
        None
    }

    /// Возвращает список ключей отсортированных по last_accessed (от самого старого к новому).
    pub fn get_lru_candidates(&self) -> Vec<(AtlasKey, u64)> {
        let mut candidates: Vec<_> = self.cache
            .iter()
            .map(|(k, v)| (*k, v.last_accessed))
            .collect();
        candidates.sort_by_key(|(_, last_accessed)| *last_accessed);
        candidates
    }

    /// Удаляет записи с указанными ключами из кэша.
    pub fn remove_keys(&mut self, keys: &[AtlasKey]) -> usize {
        let mut removed = 0;
        for key in keys {
            if self.cache.remove(key).is_some() {
                removed += 1;
                // Пиксели удалённой записи не трогаются, но флаг оставлен как
                // был (консервативно): диапазон — вся текстура.
                self.mark_dirty_rows(0, self.height);
            }
        }
        self.evicted += removed as u64;
        removed
    }

    /// Однострочная сводка атласа для `resource://x-font-stats`
    /// (MCP-TOTAL-S5e): текущее заполнение (число глифов и их байты против
    /// текстуры) и накопленные за сессию счётчики. Формат — в духе
    /// `texture_pool_report`.
    pub fn stats_line(&self) -> String {
        let glyph_bytes: u64 =
            self.cache.values().map(|e| (e.width * e.height) as u64).sum();
        let kib = |b: u64| b as f64 / 1024.0;
        format!(
            "glyph_atlas: glyphs {} / {:.1} KiB glyphs of {:.0} KiB texture | \
             inserts {} hits {} rejected {} out_of_space {} evicted {} resets {}",
            self.cache.len(),
            kib(glyph_bytes),
            kib(self.pixels.len() as u64),
            self.inserts,
            self.hits,
            self.rejected,
            self.out_of_space,
            self.evicted,
            self.resets,
        )
    }

    /// Кладёт растеризованный глиф в атлас. Возвращает `None` если место
    /// исчерпано **или** класть нечего; причину отказа даёт
    /// [`try_insert`](GlyphAtlas::try_insert).
    pub fn insert(&mut self, key: AtlasKey, bitmap: &Bitmap) -> Option<GlyphEntry> {
        match self.try_insert(key, bitmap) {
            InsertOutcome::Inserted(entry) => Some(entry),
            InsertOutcome::Rejected | InsertOutcome::OutOfSpace => None,
        }
    }

    /// Кладёт растеризованный глиф в атлас, различая причины отказа. Если ключ
    /// уже в кэше — возвращает существующую запись без перезаписи пикселей (но
    /// обновляет last_accessed). Отказ по месту поднимает флаг
    /// [`exhausted`](GlyphAtlas::exhausted).
    pub fn try_insert(&mut self, key: AtlasKey, bitmap: &Bitmap) -> InsertOutcome {
        if self.cache.contains_key(&key) {
            self.current_tick = self.current_tick.saturating_add(1);
            if let Some(e) = self.cache.get_mut(&key) {
                self.hits += 1;
                e.last_accessed = self.current_tick;
                return InsertOutcome::Inserted(*e);
            }
            return InsertOutcome::Rejected;
        }
        if bitmap.width == 0 || bitmap.height == 0 {
            self.rejected += 1;
            return InsertOutcome::Rejected;
        }
        if bitmap.width > self.width || bitmap.height > self.height {
            // Глиф больше всего атласа — сброс не поможет, это не исчерпание.
            self.rejected += 1;
            return InsertOutcome::Rejected;
        }

        // Помещается ли в текущую полку?
        if self.cursor_x + bitmap.width + PADDING > self.width {
            // Открываем новую полку под текущей.
            self.shelf_y += self.shelf_height + PADDING;
            self.cursor_x = 0;
            self.shelf_height = 0;
        }

        // Влезает ли по вертикали?
        let glyph_bottom = self.shelf_y + bitmap.height.max(self.shelf_height);
        if glyph_bottom > self.height {
            self.exhausted = true;
            self.out_of_space += 1;
            return InsertOutcome::OutOfSpace;
        }

        let x = self.cursor_x;
        let y = self.shelf_y;
        for row in 0..bitmap.height {
            let src_off = (row * bitmap.width) as usize;
            let dst_off = ((y + row) * self.width + x) as usize;
            self.pixels[dst_off..dst_off + bitmap.width as usize]
                .copy_from_slice(&bitmap.pixels[src_off..src_off + bitmap.width as usize]);
        }

        self.cursor_x += bitmap.width + PADDING;
        self.shelf_height = self.shelf_height.max(bitmap.height);
        self.mark_dirty_rows(y, y + bitmap.height);

        self.current_tick = self.current_tick.saturating_add(1);
        let entry = GlyphEntry {
            atlas_x: x,
            atlas_y: y,
            width: bitmap.width,
            height: bitmap.height,
            last_accessed: self.current_tick,
        };
        self.cache.insert(key, entry);
        self.inserts += 1;
        InsertOutcome::Inserted(entry)
    }

    /// Был ли отказ по месту с последнего [`take_exhausted`](GlyphAtlas::take_exhausted).
    pub fn exhausted(&self) -> bool {
        self.exhausted
    }

    /// Забирает флаг исчерпания, сбрасывая его. Renderer зовёт это на старте
    /// кадра: `true` — атлас пора сбросить и растеризовать глифы заново
    /// (BUG-435).
    pub fn take_exhausted(&mut self) -> bool {
        std::mem::take(&mut self.exhausted)
    }

    /// Полный сброс: кэш пуст, курсоры упаковки в начале, флаг исчерпания снят.
    /// Пиксели не обнуляются — их не с чем сэмплировать, пока на них не
    /// сошлётся новая запись.
    ///
    /// **Все внешние мемоизации записей атласа обязаны быть сброшены вместе с
    /// этим вызовом** (`Renderer::cached_glyphs`, `TextRunCache`): координаты
    /// старых записей после сброса будут переписаны новыми глифами.
    pub fn reset(&mut self) {
        self.evicted += self.cache.len() as u64;
        self.resets += 1;
        self.cache.clear();
        self.mark_dirty_rows(0, self.height);
        self.cursor_x = 0;
        self.shelf_y = 0;
        self.shelf_height = 0;
        self.exhausted = false;
    }

    /// React to an OS memory pressure event by evicting glyphs from the cache.
    ///
    /// - `Low`: no-op.
    /// - `Medium`: remove the LRU 50 % of cached glyphs.
    /// - `High`: clear the entire glyph cache. Glyphs are re-rasterized on demand.
    ///
    /// After eviction the atlas texture pixels are NOT compacted — removed cache
    /// entries simply become unreachable and their atlas regions will be reused
    /// when the atlas is rebuilt (typically on the next full re-render).
    pub fn on_memory_pressure(&mut self, level: lumen_core::MemoryPressureLevel) {
        use lumen_core::MemoryPressureLevel;
        match level {
            MemoryPressureLevel::Low => {}
            MemoryPressureLevel::Medium => {
                let mut candidates = self.get_lru_candidates();
                let evict_count = candidates.len() / 2;
                candidates.truncate(evict_count);
                let keys: Vec<_> = candidates.into_iter().map(|(k, _)| k).collect();
                self.remove_keys(&keys);
            }
            MemoryPressureLevel::High => self.reset(),
        }
    }
}

impl lumen_core::EvictableCache for GlyphAtlas {
    fn on_memory_pressure(&mut self, level: lumen_core::MemoryPressureLevel) {
        // Delegate to inherent method; inherent has priority over trait in
        // method resolution, so self.on_memory_pressure calls the inherent impl.
        GlyphAtlas::on_memory_pressure(self, level);
    }

    fn used_bytes(&self) -> usize {
        // The atlas pixel buffer always occupies width × height bytes in RAM
        // (and on the GPU when uploaded). Cache entries and HashMap metadata
        // are negligible relative to the texture.
        self.pixels.len()
    }

    fn budget_bytes(&self) -> usize {
        // Fixed-size atlas texture; no configurable budget.
        usize::MAX
    }

    fn clear(&mut self) {
        GlyphAtlas::reset(self);
    }

    fn cache_name(&self) -> &'static str {
        "glyph-atlas"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(w: u32, h: u32, fill: u8) -> Bitmap {
        Bitmap {
            width: w,
            height: h,
            pixels: vec![fill; (w * h) as usize],
            left: 0.0,
            top: 0.0,
        }
    }

    fn k(glyph: u16) -> AtlasKey {
        AtlasKey::new(0, glyph, 64, 0, 0)
    }

    #[test]
    fn insert_single_glyph_at_origin() {
        let mut atlas = GlyphAtlas::new(64);
        let entry = atlas.insert(k(42), &bitmap(10, 12, 200)).unwrap();
        assert_eq!(entry.atlas_x, 0);
        assert_eq!(entry.atlas_y, 0);
        assert_eq!(entry.width, 10);
        assert_eq!(entry.height, 12);
        assert!(entry.last_accessed > 0);
        // Pixel at (0, 0) and (9, 11) — значение из исходного bitmap-а.
        assert_eq!(atlas.pixels()[0], 200);
        assert_eq!(atlas.pixels()[(11 * 64 + 9) as usize], 200);
        // Pixel за пределами глифа — нуль.
        assert_eq!(atlas.pixels()[11_usize], 0);
    }

    #[test]
    fn second_glyph_placed_after_first_with_padding() {
        let mut atlas = GlyphAtlas::new(64);
        atlas.insert(k(1), &bitmap(10, 12, 100)).unwrap();
        let e2 = atlas.insert(k(2), &bitmap(8, 10, 80)).unwrap();
        assert_eq!(e2.atlas_x, 11); // 10 + 1 padding
        assert_eq!(e2.atlas_y, 0);
    }

    #[test]
    fn cached_glyph_returns_existing_entry() {
        let mut atlas = GlyphAtlas::new(64);
        let first = atlas.insert(k(1), &bitmap(10, 10, 100)).unwrap();
        // Повторный insert с тем же ключом и даже другим bitmap — должен
        // вернуть первую запись, не перезаписывая место в атласе.
        let second = atlas.insert(k(1), &bitmap(20, 20, 200)).unwrap();
        assert_eq!(first.atlas_x, second.atlas_x);
        assert_eq!(first.atlas_y, second.atlas_y);
        // Размер остался от первого insert.
        assert_eq!(second.width, 10);
        // Но last_accessed обновилась
        assert!(second.last_accessed > first.last_accessed);
    }

    #[test]
    fn different_keys_store_separate_entries() {
        let mut atlas = GlyphAtlas::new(64);
        let key_16 = AtlasKey::new(0, 1, 64, 0, 0);
        let key_32 = AtlasKey::new(0, 1, 128, 0, 0);
        let e16 = atlas.insert(key_16, &bitmap(10, 12, 100)).unwrap();
        let e32 = atlas.insert(key_32, &bitmap(20, 24, 100)).unwrap();
        assert_ne!(
            (e16.atlas_x, e16.atlas_y),
            (e32.atlas_x, e32.atlas_y),
            "разные ключи занимают разные места"
        );
        assert_eq!(atlas.get(key_16).map(|e| e.atlas_x), Some(e16.atlas_x));
        assert_eq!(atlas.get(key_32).map(|e| e.atlas_x), Some(e32.atlas_x));
    }

    #[test]
    fn different_variation_coords_store_separate_entries() {
        // Variable-fonts invariant: тот же `(face, glyph, size)`, но разные
        // normalized variation coords → разные cache-записи. Без этого
        // wght=400 и wght=700 глиф 'A' перезаписывали бы друг друга в
        // атласе, и второй вариант рисовался бы из глюк-пикселей первого.
        let mut atlas = GlyphAtlas::new(64);
        let coords_a = [0.0_f32];
        let coords_b = [1.0_f32];
        let k_a = AtlasKey::new(0, 1, 64, 0, AtlasKey::hash_coords(&coords_a));
        let k_b = AtlasKey::new(0, 1, 64, 0, AtlasKey::hash_coords(&coords_b));
        assert_ne!(k_a, k_b, "разные coords дают разные ключи");
        let ea = atlas.insert(k_a, &bitmap(10, 12, 100)).unwrap();
        let eb = atlas.insert(k_b, &bitmap(10, 12, 200)).unwrap();
        assert_ne!((ea.atlas_x, ea.atlas_y), (eb.atlas_x, eb.atlas_y));
    }

    #[test]
    fn empty_coords_hash_equals_zero() {
        // Backward-compatible: до variable-fonts default-instance glyph
        // (coords == []) должен попадать в ту же запись что и pre-VF код,
        // где coords_hash отсутствовал. Hash от пустого slice = 0.
        assert_eq!(AtlasKey::hash_coords(&[]), 0);
        // All-zero coords (CSS default normalized) тоже даёт 0 — один
        // glyph не растеризируется дважды при безсодержательной cascade.
        assert_eq!(AtlasKey::hash_coords(&[0.0]), 0);
        assert_eq!(AtlasKey::hash_coords(&[0.0, 0.0, 0.0]), 0);
    }

    #[test]
    fn non_zero_coords_hash_is_non_zero() {
        // Любая ненулевая coord — нетривиальный hash. (Защита от случая
        // когда DefaultHasher для [1.0] случайно вернёт 0 — теоретически
        // возможно, но крайне маловероятно для конкретной таблицы.)
        assert_ne!(AtlasKey::hash_coords(&[1.0]), 0);
        assert_ne!(AtlasKey::hash_coords(&[0.5, -0.5]), 0);
    }

    #[test]
    fn coords_hash_distinguishes_axis_order() {
        // [0.5, 0.0] и [0.0, 0.5] — разные variation-instance в разных
        // осях (например, wght=high vs wdth=high). Хэш должен различать.
        let h1 = AtlasKey::hash_coords(&[0.5, 0.0]);
        let h2 = AtlasKey::hash_coords(&[0.0, 0.5]);
        assert_ne!(h1, h2);
    }

    #[test]
    fn coords_hash_is_deterministic() {
        let h1 = AtlasKey::hash_coords(&[0.25, -0.5, 1.0]);
        let h2 = AtlasKey::hash_coords(&[0.25, -0.5, 1.0]);
        assert_eq!(h1, h2);
    }

    #[test]
    fn new_shelf_when_row_overflows() {
        let mut atlas = GlyphAtlas::new(32);
        atlas.insert(k(1), &bitmap(20, 10, 100)).unwrap(); // (0, 0); cursor=21
        // 21 + 20 + 1 = 42 > 32 → новая полка.
        let e2 = atlas.insert(k(2), &bitmap(20, 10, 100)).unwrap();
        assert_eq!(e2.atlas_x, 0);
        assert_eq!(e2.atlas_y, 11); // 10 + 1 padding
    }

    #[test]
    fn returns_none_when_vertically_out_of_space() {
        let mut atlas = GlyphAtlas::new(24);
        // 4 глифа 10×10 поместятся: 2 на полке × 2 полки.
        for id in 1..=4 {
            assert!(atlas.insert(k(id), &bitmap(10, 10, 100)).is_some(), "id {id}");
        }
        // 5-й уже не помещается.
        assert!(atlas.insert(k(5), &bitmap(10, 10, 100)).is_none());
    }

    #[test]
    fn dirty_flag_lifecycle() {
        let mut atlas = GlyphAtlas::new(32);
        assert!(atlas.dirty()); // свежий атлас — dirty (нужна первая загрузка пустой текстуры).
        atlas.mark_clean();
        assert!(!atlas.dirty());
        atlas.insert(k(1), &bitmap(8, 8, 50)).unwrap();
        assert!(atlas.dirty());
        atlas.mark_clean();
        // Повторный insert уже существующего ключа — НЕ пометит dirty (ничего не записано).
        atlas.insert(k(1), &bitmap(8, 8, 50)).unwrap();
        assert!(!atlas.dirty());
    }

    /// BUG-405 срез 11: диапазон изменившихся строк накрывает ровно вставленные
    /// глифы, а свежий атлас — всю текстуру.
    ///
    /// Гейт правки стоит здесь: заливается только `[y0, y1)`, поэтому строка
    /// глифа, оставшаяся ВНЕ диапазона, до GPU не доедет.
    #[test]
    fn dirty_rows_cover_inserted_glyphs() {
        let mut atlas = GlyphAtlas::new(32);
        assert_eq!(atlas.dirty_rows(), Some((0, 32)), "свежий атлас — вся текстура");
        atlas.mark_clean();
        assert_eq!(atlas.dirty_rows(), None, "после заливки диапазона нет");

        // Первая полка: глиф 8×6 в строках 0..6.
        atlas.insert(k(1), &bitmap(8, 6, 50)).unwrap();
        assert_eq!(atlas.dirty_rows(), Some((0, 6)));
        // Сосед по полке выше — диапазон растёт вверх по высоте, не по числу.
        atlas.insert(k(2), &bitmap(8, 9, 50)).unwrap();
        assert_eq!(atlas.dirty_rows(), Some((0, 9)));
        atlas.mark_clean();

        // Новая полка (глиф шире остатка первой): диапазон начинается с неё,
        // а не с нуля — иначе заливалась бы вся текстура и мерить было бы
        // нечего.
        atlas.insert(k(3), &bitmap(20, 9, 50)).unwrap();
        assert_eq!(atlas.dirty_rows(), Some((10, 19)));

        // Очистка кэша трогает пиксели всей текстуры — диапазон полный.
        atlas.mark_clean();
        atlas.on_memory_pressure(lumen_core::MemoryPressureLevel::High);
        assert_eq!(atlas.dirty_rows(), Some((0, 32)));
    }

    #[test]
    fn oversized_glyph_rejected() {
        let mut atlas = GlyphAtlas::new(16);
        assert!(atlas.insert(k(1), &bitmap(20, 10, 100)).is_none());
        assert!(atlas.insert(k(2), &bitmap(10, 20, 100)).is_none());
    }

    #[test]
    fn zero_sized_bitmap_rejected() {
        let mut atlas = GlyphAtlas::new(32);
        assert!(atlas.insert(k(1), &bitmap(0, 10, 100)).is_none());
        assert!(atlas.insert(k(2), &bitmap(10, 0, 100)).is_none());
    }

    #[test]
    fn lru_candidates_sorted_by_access_time() {
        let mut atlas = GlyphAtlas::new(100);
        atlas.insert(k(1), &bitmap(10, 10, 100)).unwrap();
        atlas.insert(k(2), &bitmap(10, 10, 100)).unwrap();
        atlas.insert(k(3), &bitmap(10, 10, 100)).unwrap();

        let candidates = atlas.get_lru_candidates();
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[0].0, k(1));
        assert_eq!(candidates[1].0, k(2));
        assert_eq!(candidates[2].0, k(3));
        assert!(candidates[0].1 < candidates[1].1);
        assert!(candidates[1].1 < candidates[2].1);
    }

    #[test]
    fn access_updates_timestamp() {
        let mut atlas = GlyphAtlas::new(64);
        let k1 = k(1);
        let insert_entry = atlas.insert(k1, &bitmap(10, 10, 100)).unwrap();
        let access_entry = atlas.access(k1).unwrap();

        assert!(access_entry.last_accessed > insert_entry.last_accessed);
    }

    #[test]
    fn remove_keys_deletes_from_cache() {
        let mut atlas = GlyphAtlas::new(100);
        atlas.insert(k(1), &bitmap(10, 10, 100)).unwrap();
        atlas.insert(k(2), &bitmap(10, 10, 100)).unwrap();
        atlas.insert(k(3), &bitmap(10, 10, 100)).unwrap();

        let removed = atlas.remove_keys(&[k(1), k(3)]);
        assert_eq!(removed, 2);
        assert!(atlas.get(k(1)).is_none());
        assert!(atlas.get(k(2)).is_some());
        assert!(atlas.get(k(3)).is_none());
    }

    #[test]
    fn on_memory_pressure_low_noop() {
        let mut atlas = GlyphAtlas::new(128);
        for id in 1..=4 {
            atlas.insert(k(id), &bitmap(10, 10, 100)).unwrap();
        }
        let count_before = atlas.cache.len();
        atlas.on_memory_pressure(lumen_core::MemoryPressureLevel::Low);
        assert_eq!(atlas.cache.len(), count_before);
    }

    #[test]
    fn on_memory_pressure_medium_evicts_half() {
        let mut atlas = GlyphAtlas::new(256);
        for id in 1..=6 {
            atlas.insert(k(id), &bitmap(8, 8, 100)).unwrap();
        }
        atlas.on_memory_pressure(lumen_core::MemoryPressureLevel::Medium);
        assert!(atlas.cache.len() <= 3, "Medium должен оставить ≤50% глифов");
    }

    #[test]
    fn on_memory_pressure_high_clears_all() {
        let mut atlas = GlyphAtlas::new(256);
        for id in 1..=4 {
            atlas.insert(k(id), &bitmap(8, 8, 100)).unwrap();
        }
        atlas.on_memory_pressure(lumen_core::MemoryPressureLevel::High);
        assert_eq!(atlas.cache.len(), 0, "High должен очистить весь кэш глифов");
        assert!(atlas.dirty(), "High должен пометить атлас dirty");
        // После High новые глифы должны вставляться с начала.
        assert_eq!(atlas.cursor_x, 0);
        assert_eq!(atlas.shelf_y, 0);
    }

    // ── BUG-435: исчерпание места отличимо и обратимо ────────────────────

    #[test]
    fn out_of_space_raises_the_exhausted_flag() {
        let mut atlas = GlyphAtlas::new(24);
        for id in 1..=4 {
            assert!(matches!(
                atlas.try_insert(k(id), &bitmap(10, 10, 100)),
                InsertOutcome::Inserted(_)
            ));
        }
        assert!(!atlas.exhausted(), "пока всё влезало, флага быть не должно");
        assert_eq!(atlas.try_insert(k(5), &bitmap(10, 10, 100)), InsertOutcome::OutOfSpace);
        assert!(atlas.exhausted());
        assert!(atlas.take_exhausted(), "флаг забирается");
        assert!(!atlas.exhausted(), "и снимается при взятии");
    }

    #[test]
    fn rejected_bitmap_is_not_exhaustion() {
        let mut atlas = GlyphAtlas::new(24);
        // Пустой битмап и глиф больше самого атласа — место ни при чём:
        // сброс их не спасёт, и caller вправе запомнить отказ навсегда.
        assert_eq!(atlas.try_insert(k(1), &bitmap(0, 10, 100)), InsertOutcome::Rejected);
        assert_eq!(atlas.try_insert(k(2), &bitmap(30, 10, 100)), InsertOutcome::Rejected);
        assert!(!atlas.exhausted());
    }

    #[test]
    fn reset_returns_capacity_after_exhaustion() {
        let mut atlas = GlyphAtlas::new(24);
        for id in 1..=4 {
            assert!(atlas.insert(k(id), &bitmap(10, 10, 100)).is_some());
        }
        assert_eq!(atlas.try_insert(k(5), &bitmap(10, 10, 100)), InsertOutcome::OutOfSpace);

        atlas.reset();
        assert!(!atlas.exhausted());
        assert!(atlas.get(k(1)).is_none(), "старые записи сброшены");
        assert!(
            matches!(atlas.try_insert(k(5), &bitmap(10, 10, 100)), InsertOutcome::Inserted(_)),
            "после сброса место снова есть"
        );
    }

    // ── MCP-TOTAL-S5e: счётчики для resource://x-font-stats ──────────────

    #[test]
    fn counters_track_inserts_hits_evictions_and_resets() {
        let mut atlas = GlyphAtlas::new(24);
        for id in 1..=4 {
            assert!(atlas.insert(k(id), &bitmap(10, 10, 100)).is_some());
        }
        assert_eq!(atlas.try_insert(k(5), &bitmap(10, 10, 100)), InsertOutcome::OutOfSpace);
        // Повтор существующего ключа — попадание, не новая вставка.
        assert!(atlas.insert(k(1), &bitmap(10, 10, 100)).is_some());
        // Отказ по битмапу — не вставка и не исчерпание места.
        assert_eq!(atlas.try_insert(k(6), &bitmap(0, 10, 100)), InsertOutcome::Rejected);

        atlas.on_memory_pressure(lumen_core::MemoryPressureLevel::Medium);
        let after_medium = atlas.stats_line();
        assert!(
            after_medium.contains("inserts 4 hits 1 rejected 1 out_of_space 1 evicted 2"),
            "Medium вытесняет LRU-половину: {after_medium}"
        );

        atlas.on_memory_pressure(lumen_core::MemoryPressureLevel::High);
        let line = atlas.stats_line();
        // High — reset: оставшиеся 2 записи выброшены, счётчик сбросов вырос.
        assert!(line.contains("evicted 4 resets 1"), "{line}");
        assert!(line.contains("glyphs 0 / 0.0 KiB glyphs of"), "{line}");
    }
}
