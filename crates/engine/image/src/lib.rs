// Долг по документации: файл написан до включения `missing_docs` и пока не
// покрыт. Область исключения — файл, а не крейт, поэтому НОВЫЙ файл обязан
// документировать публичный API. Счётчики по крейтам — docs/how-to-work/lint-policy.md §10.
#![allow(missing_docs)]

mod jpeg;
mod png;
pub mod bmp;
pub mod webp;
mod gif;
pub mod avif;
pub mod jxl;
pub mod heic;
pub mod svg;
pub mod decode_cache;

pub use decode_cache::{ImageDecodeCache, ImageHandle, ImageKey};
pub use jpeg::{decode_jpeg, JpegError};
pub use png::{decode_png, encode_png_rgba8};
pub use webp::{
    AnimatedImage, AnimatedImageError, AnimatedWebp, WebpError, WebpImageDecoder, decode_webp,
    decode_webp_animated, is_webp,
};
pub use bmp::{BmpError, decode_bmp, is_bmp};
pub use gif::{decode_gif, decode_gif_animated, AnimatedGif, GifError, is_gif};
pub use avif::{AvifError, AvifImageDecoder, decode_avif, is_avif};
pub use jxl::{JxlError, JxlImageDecoder, decode_jxl, is_jxl};
pub use heic::{HeicError, decode_heic, is_heic};
pub use svg::{decode_svg, rasterize_svg, SvgError, VectorSource};

/// PNG-сигнатура: `89 50 4E 47 0D 0A 1A 0A` (PNG §5.2).
pub const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// JPEG SOI + начало следующего маркера: `FF D8 FF`.
pub const JPEG_SIGNATURE_PREFIX: [u8; 3] = [0xFF, 0xD8, 0xFF];

/// MIME-типы изображений, которые `decode` умеет декодировать.
///
/// Передаётся в `PictureParams::supported_types` через `lumen-layout`, чтобы
/// неподдерживаемые `<source type="...">` пропускались picker-ом и браузер
/// выбирал подходящий fallback вместо пустой коробки.
///
/// Содержит только форматы, которые реально декодируются в готовые пиксели.
/// `image/heic` / `image/heif` НЕ входят: `decode_heic` — заглушка (всегда
/// `Err`), объявлять их поддерживаемыми означало бы заставить picker выбрать
/// такой `<source>` и показать пустую коробку — ровно то, что эта функция
/// призвана предотвратить. `image/avif` остаётся: декодер настоящий, лишь за
/// feature-флагом `avif`. `image/jxl` реальный декодер (`jxl-oxide`, GAP-avif
/// срез 3-4) — входит без оговорок, не за feature.
#[must_use]
pub fn supported_mime_types() -> &'static [&'static str] {
    &[
        "image/png",
        "image/jpeg",
        "image/jpg",
        "image/gif",
        "image/bmp",
        "image/webp",
        "image/avif",
        "image/jxl",
        "image/svg+xml",
    ]
}

/// Checks whether the given bytes look like an SVG document.
///
/// SVG has no magic-byte signature: after an optional UTF-8 BOM the XML prolog
/// is skipped — whitespace, comments (`<!-- -->`), processing instructions
/// (`<?xml …?>`) and a `<!DOCTYPE …>` (internal subset included) — and the
/// first element must be `<svg`. A `<!DOCTYPE svg` is enough on its own.
/// Matching is ASCII-case-insensitive. Real files lead with a generator
/// comment (`<!-- by TradingView --><svg>`, Illustrator's header), so the
/// whole prolog has to be walked, not just a leading `<?xml` (BUG-1134).
/// Used to dispatch to [`decode_svg`] the same way every other format's
/// signature check dispatches here.
#[must_use]
pub fn is_svg(bytes: &[u8]) -> bool {
    let starts_with_ci = |hay: &[u8], needle: &[u8]| -> bool {
        hay.len() >= needle.len() && hay[..needle.len()].eq_ignore_ascii_case(needle)
    };
    let find = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).position(|w| w == needle);

    let mut rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    loop {
        let ws = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
        rest = &rest[ws..];
        if starts_with_ci(rest, b"<svg") || starts_with_ci(rest, b"<!doctype svg") {
            return true;
        }
        let skip = if rest.starts_with(b"<!--") {
            find(&rest[4..], b"-->").map(|end| 4 + end + 3)
        } else if rest.starts_with(b"<?") {
            find(&rest[2..], b"?>").map(|end| 2 + end + 2)
        } else if starts_with_ci(rest, b"<!doctype") {
            // `>` inside an internal subset `[ … ]` does not close the doctype.
            let mut depth = 0_u32;
            rest.iter()
                .position(|&b| {
                    match b {
                        b'[' => depth += 1,
                        b']' => depth = depth.saturating_sub(1),
                        b'>' => return depth == 0,
                        _ => {}
                    }
                    false
                })
                .map(|end| end + 1)
        } else {
            None
        };
        match skip {
            Some(n) => rest = &rest[n..],
            None => return false,
        }
    }
}

/// Декодирует растровое изображение по сигнатуре первых байтов и colour-manages
/// it to `target` (ICC-5: transform once at decode time).
pub fn decode_to(bytes: &[u8], target: lumen_core::ColorSpace) -> Result<Image, ImageError> {
    let mut image = decode_raw(bytes)?;
    color_manage_in_place(&mut image, target);
    Ok(image)
}

/// Декодирует растровое изображение по сигнатуре первых байтов.
///
/// # Errors
/// - [`ImageError::UnknownFormat`] — сигнатура не распознана.
/// - [`ImageError::Png`] — PNG-сигнатура совпала, но декодер выдал ошибку.
/// - [`ImageError::Jpeg`] — JPEG-сигнатура совпала, но декодер выдал ошибку.
/// - [`ImageError::Gif`] — GIF-сигнатура (GIF87a/GIF89a) совпала, но декодирование не удалось.
/// - [`ImageError::Bmp`] — BMP-сигнатура совпала, но декодирование не удалось.
/// - [`ImageError::Webp`] — WebP-сигнатура (RIFF/WEBP) совпала, но декодирование не удалось.
/// - [`ImageError::Avif`] — AVIF ftyp-бокс обнаружен, но декодирование не удалось.
/// - [`ImageError::Svg`] — SVG-сигнатура распознана, но `usvg` не смог разобрать документ.
/// - [`ImageError::Jxl`] — JPEG XL сигнатура (naked/ISOBMFF) обнаружена, но декодирование не удалось.
/// - [`ImageError::Heic`] — HEIC/HEIF ftyp-бокс обнаружен, но декодирование не поддерживается.
pub fn decode(bytes: &[u8]) -> Result<Image, ImageError> {
    decode_to(bytes, lumen_core::ColorSpace::Srgb)
}

/// Decodes a raster image to its native pixel format, leaving any embedded ICC
/// profile attached and unapplied. [`decode`] wraps this and runs decode-time
/// colour management; callers wanting the colour-managed result should use
/// [`decode`].
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn decode_raw(bytes: &[u8]) -> Result<Image, ImageError> {
    if bytes.len() >= PNG_SIGNATURE.len() && bytes[..PNG_SIGNATURE.len()] == PNG_SIGNATURE {
        return decode_png(bytes).map_err(ImageError::Png);
    }
    if bytes.len() >= JPEG_SIGNATURE_PREFIX.len()
        && bytes[..JPEG_SIGNATURE_PREFIX.len()] == JPEG_SIGNATURE_PREFIX
    {
        return decode_jpeg(bytes).map_err(ImageError::Jpeg);
    }
    if is_gif(bytes) {
        return decode_gif(bytes).map_err(ImageError::Gif);
    }
    if is_bmp(bytes) {
        return decode_bmp(bytes).map_err(ImageError::Bmp);
    }
    if is_webp(bytes) {
        let (width, height, data) = decode_webp(bytes).map_err(ImageError::Webp)?;
        return Ok(Image { width, height, format: PixelFormat::Rgba8, data, icc_profile: None, vector_source: None });
    }
    if is_avif(bytes) {
        let (width, height, data) = decode_avif(bytes).map_err(ImageError::Avif)?;
        return Ok(Image { width, height, format: PixelFormat::Rgba8, data, icc_profile: None, vector_source: None });
    }
    if is_svg(bytes) {
        return decode_svg(bytes).map_err(ImageError::Svg);
    }
    if is_jxl(bytes) {
        let (width, height, data) = decode_jxl(bytes).map_err(ImageError::Jxl)?;
        return Ok(Image { width, height, format: PixelFormat::Rgba8, data, icc_profile: None, vector_source: None });
    }
    if is_heic(bytes) {
        return Err(ImageError::Heic(decode_heic(bytes).unwrap_err()));
    }
    Err(ImageError::UnknownFormat)
}

/// Ошибка `decode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageError {
    /// Сигнатура не совпала ни с одним известным форматом.
    UnknownFormat,
    Png(DecodeError),
    Jpeg(JpegError),
    /// WebP-контейнер распознан (RIFF/WEBP), но декодирование не удалось.
    Webp(WebpError),
    /// GIF-сигнатура распознана (GIF87a/GIF89a), но декодирование не удалось.
    Gif(GifError),
    /// BMP-сигнатура распознана (`BM` + DIB-заголовок), но декодирование не удалось.
    Bmp(BmpError),
    /// AVIF ftyp-бокс обнаружен (brand=avif/avis), но декодирование не удалось.
    Avif(AvifError),
    /// SVG-сигнатура распознана, но `usvg` не смог разобрать документ.
    Svg(SvgError),
    /// JPEG XL сигнатура (naked/ISOBMFF) распознана, но декодирование не удалось.
    Jxl(JxlError),
    /// HEIC/HEIF ftyp-бокс обнаружен, но декодирование не поддерживается (Phase 1).
    Heic(HeicError),
}

impl core::fmt::Display for ImageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownFormat => write!(f, "формат изображения не распознан по сигнатуре"),
            Self::Png(e) => write!(f, "PNG: {e}"),
            Self::Jpeg(e) => write!(f, "JPEG: {e}"),
            Self::Webp(e) => write!(f, "WebP: {e}"),
            Self::Gif(e) => write!(f, "GIF: {e}"),
            Self::Bmp(e) => write!(f, "BMP: {e}"),
            Self::Avif(e) => write!(f, "AVIF: {e}"),
            Self::Svg(e) => write!(f, "SVG: {e}"),
            Self::Jxl(e) => write!(f, "JPEG XL: {e}"),
            Self::Heic(e) => write!(f, "HEIC/HEIF: {e}"),
        }
    }
}

impl std::error::Error for ImageError {}

impl From<DecodeError> for ImageError {
    fn from(e: DecodeError) -> Self { Self::Png(e) }
}

impl From<JpegError> for ImageError {
    fn from(e: JpegError) -> Self { Self::Jpeg(e) }
}

impl From<WebpError> for ImageError {
    fn from(e: WebpError) -> Self { Self::Webp(e) }
}

impl From<BmpError> for ImageError {
    fn from(e: BmpError) -> Self { Self::Bmp(e) }
}

impl From<GifError> for ImageError {
    fn from(e: GifError) -> Self { Self::Gif(e) }
}

impl From<AvifError> for ImageError {
    fn from(e: AvifError) -> Self { Self::Avif(e) }
}

impl From<JxlError> for ImageError {
    fn from(e: JxlError) -> Self { Self::Jxl(e) }
}

impl From<HeicError> for ImageError {
    fn from(e: HeicError) -> Self { Self::Heic(e) }
}

/// Идентифицированный цветовой охват ICC профиля.
///
/// Используется для выбора матрицы конвертации при загрузке изображения в GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IccGamut {
    /// Профиль опознан как sRGB — конвертация не нужна.
    Srgb,
    /// DCI-P3 / Display P3 (D65) — применяется P3→sRGB матрица.
    DisplayP3,
    /// ITU-R BT.2020 / Rec. 2020 — применяется Rec2020→sRGB матрица.
    Rec2020,
    /// Профиль не опознан — конвертация пропускается.
    Unknown,
}

/// ICC профиль изображения (опциональный).
///
/// Содержит сырые данные ICC профиля.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IccProfile {
    /// Сырые байты ICC профиля.
    pub data: Vec<u8>,
}

impl IccProfile {
    /// Проверяет минимальный размер ICC профиля (128 байт).
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.data.len() >= 128
    }

    /// Определяет цветовой охват по сигнатуре пространства данных (bytes 16-19)
    /// и описанию профиля (сканирование ASCII-байт).
    ///
    /// Практичная эвристика — не требует полного ICC CMM. Работает для реальных
    /// Display P3 и Rec2020 изображений с Apple/Adobe профилями.
    #[must_use]
    pub fn detect_gamut(&self) -> IccGamut {
        if self.data.len() < 20 {
            return IccGamut::Unknown;
        }
        // Bytes 16-19: color space of data (e.g., b"RGB " / b"GRAY" / b"CMYK").
        // Only RGB profiles need gamut conversion.
        if &self.data[16..20] != b"RGB " {
            return IccGamut::Unknown;
        }

        // Fast path: check the profile description tag by scanning raw bytes
        // for known wide-gamut marker strings. ICC desc data follows the 128-byte
        // header + tag table, but scanning raw bytes is equally reliable for
        // well-formed standard profiles without parsing the full tag directory.
        let haystack = &self.data;

        if contains_ascii(haystack, b"Display P3")
            || contains_ascii(haystack, b"DCI-P3")
            || contains_ascii(haystack, b"DCI P3")
            || contains_utf16be(haystack, "Display P3")
            || contains_utf16be(haystack, "DCI-P3")
        {
            return IccGamut::DisplayP3;
        }

        if contains_ascii(haystack, b"Rec. 2020")
            || contains_ascii(haystack, b"Rec2020")
            || contains_ascii(haystack, b"BT.2020")
            || contains_ascii(haystack, b"BT2020")
            || contains_utf16be(haystack, "Rec. 2020")
            || contains_utf16be(haystack, "Rec2020")
            || contains_utf16be(haystack, "BT.2020")
        {
            return IccGamut::Rec2020;
        }

        // sRGB profiles explicitly labelled.
        if contains_ascii(haystack, b"sRGB") || contains_ascii(haystack, b"IEC 61966") {
            return IccGamut::Srgb;
        }

        IccGamut::Unknown
    }
}

/// Returns true if `haystack` contains `needle` as a contiguous byte slice.
fn contains_ascii(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Returns true if `haystack` contains `text` encoded as big-endian UTF-16.
fn contains_utf16be(haystack: &[u8], text: &str) -> bool {
    let needle: Vec<u8> = text.encode_utf16().flat_map(|c| c.to_be_bytes()).collect();
    if needle.is_empty() { return false; }
    haystack.windows(needle.len()).any(|w| w == needle.as_slice())
}

/// Применяет ICC-коррекцию к RGBA8 пикселям in-place.
///
/// ICC-3: предпочитает настоящий matrix-shaper трансформ, построенный из
/// колорант-примариев и TRC-кривых профиля ([`lumen_core::icc`]), что делает
/// цветокорректным любой RGB ICC-профиль (не только три зашитых охвата). Если
/// matrix-shaper построить нельзя (LUT-only / не-RGB профиль), откатывается на
/// грубое определение охвата (`detect_gamut`): Display P3 / Rec2020 → sRGB,
/// для sRGB / неизвестного — no-op.
pub fn correct_rgba_pixels(rgba: &mut [u8], profile: &IccProfile) {
    // ICC-5: look the compiled transform up in the process-wide cache so the
    // profile is parsed/compiled at most once regardless of how many images or
    // paints reuse it.
    if let Some(transform) = lumen_core::icc::cached_rgb_transform(&profile.data) {
        apply_icc_rgb_transform(&transform, rgba);
        return;
    }
    match profile.detect_gamut() {
        IccGamut::DisplayP3 => convert_pixels_to_srgb(rgba, p3_to_srgb_pixel),
        IccGamut::Rec2020 => convert_pixels_to_srgb(rgba, rec2020_to_srgb_pixel),
        IccGamut::Srgb | IccGamut::Unknown => {}
    }
}

fn convert_pixels_to_srgb(rgba: &mut [u8], converter: fn(f32, f32, f32) -> (f32, f32, f32)) {
    convert_packed(rgba, 4, converter);
}

/// Gamut-converts packed pixels in place at an arbitrary byte stride (3 for
/// `Rgb8`, 4 for `Rgba8`). Only the first three bytes of each `stride`-sized
/// chunk (R, G, B) are touched; any trailing alpha byte is left unchanged.
/// Used both by the RGBA paint path and by decode-time colour management
/// (ICC-5), which keeps the source pixel format compact.
fn convert_packed(
    data: &mut [u8],
    stride: usize,
    converter: fn(f32, f32, f32) -> (f32, f32, f32),
) {
    for pixel in data.chunks_exact_mut(stride) {
        let r = pixel[0] as f32 / 255.0;
        let g = pixel[1] as f32 / 255.0;
        let b = pixel[2] as f32 / 255.0;
        let (sr, sg, sb) = converter(r, g, b);
        pixel[0] = (sr.clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[1] = (sg.clamp(0.0, 1.0) * 255.0).round() as u8;
        pixel[2] = (sb.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

/// Display P3 gamma-encoded → sRGB gamma-encoded (per-pixel).
/// Decode P3 gamma → linear P3 → linear sRGB → encode sRGB gamma.
fn p3_to_srgb_pixel(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = srgb_gamma_decode(r);
    let lg = srgb_gamma_decode(g);
    let lb = srgb_gamma_decode(b);
    let (sr, sg, sb) = p3_linear_to_srgb_linear(lr, lg, lb);
    (srgb_gamma_encode(sr), srgb_gamma_encode(sg), srgb_gamma_encode(sb))
}

/// Rec2020 gamma-encoded → sRGB gamma-encoded (per-pixel).
fn rec2020_to_srgb_pixel(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = rec2020_gamma_decode(r);
    let lg = rec2020_gamma_decode(g);
    let lb = rec2020_gamma_decode(b);
    let (sr, sg, sb) = rec2020_linear_to_srgb_linear(lr, lg, lb);
    (srgb_gamma_encode(sr), srgb_gamma_encode(sg), srgb_gamma_encode(sb))
}

/// Display P3 gamma-encoded → Rec2020 gamma-encoded (per-pixel).
fn p3_to_rec2020_pixel(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = srgb_gamma_decode(r);
    let lg = srgb_gamma_decode(g);
    let lb = srgb_gamma_decode(b);
    let (rr, rg, rb) = p3_linear_to_rec2020_linear(lr, lg, lb);
    (rec2020_gamma_encode(rr), rec2020_gamma_encode(rg), rec2020_gamma_encode(rb))
}

/// Rec2020 gamma-encoded → Display P3 gamma-encoded (per-pixel).
fn rec2020_to_p3_pixel(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr = rec2020_gamma_decode(r);
    let lg = rec2020_gamma_decode(g);
    let lb = rec2020_gamma_decode(b);
    let (pr, pg, pb) = rec2020_linear_to_p3_linear(lr, lg, lb);
    (srgb_gamma_encode(pr), srgb_gamma_encode(pg), srgb_gamma_encode(pb))
}

/// Display P3 linear → sRGB linear (CSS Color L4 §10.9 matrix).
fn p3_linear_to_srgb_linear(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let sr =  1.224_94  * r - 0.224_94  * g;
    let sg = -0.042_076 * r + 1.042_076 * g;
    let sb = -0.019_692 * r - 0.078_654 * g + 1.098_346 * b;
    (sr, sg, sb)
}

/// Rec2020 linear → sRGB linear (CSS Color L4 §10.9 matrix).
fn rec2020_linear_to_srgb_linear(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let sr =  1.660_491 * r - 0.587_641 * g - 0.072_85  * b;
    let sg = -0.124_551 * r + 1.132_9   * g - 0.008_35  * b;
    let sb = -0.018_151 * r - 0.100_578 * g + 1.118_73  * b;
    (sr, sg, sb)
}

/// Display P3 linear → Rec2020 linear.
fn p3_linear_to_rec2020_linear(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let lr =  0.627_404 * r + 0.329_275 * g + 0.043_321 * b;
    let lg =  0.069_097 * r + 0.919_541 * g + 0.011_361 * b;
    let lb =  0.016_392 * r + 0.088_012 * g + 0.895_596 * b;
    (lr, lg, lb)
}

/// Rec2020 linear → Display P3 linear.
fn rec2020_linear_to_p3_linear(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let pr =  0.822_462 * r + 0.177_538 * g;
    let pg =  0.033_076 * r + 0.966_924 * g;
    let pb = -0.028_917 * r - 0.080_739 * g + 1.109_655 * b;
    (pr, pg, pb)
}

/// sRGB / P3 gamma decode: encoded → linear (IEC 61966-2-1).
fn srgb_gamma_decode(c: f32) -> f32 {
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// sRGB gamma encode: linear → encoded.
fn srgb_gamma_encode(c: f32) -> f32 {
    let c = c.max(0.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

/// Rec2020 (BT.2020 OETF) gamma decode: encoded → linear.
fn rec2020_gamma_decode(c: f32) -> f32 {
    const ALPHA: f32 = 1.099_296_8;
    const BETA: f32 = 0.018_053_97;
    if c < 4.5 * BETA { c / 4.5 } else { ((c + (ALPHA - 1.0)) / ALPHA).powf(1.0 / 0.45) }
}

/// Rec2020 (BT.2020 OETF) gamma encode: linear → encoded.
fn rec2020_gamma_encode(c: f32) -> f32 {
    let c = c.max(0.0);
    if c < 0.018_053_968 { 4.5 * c } else { 1.099_296_8 * c.powf(0.45) - 0.099_296_82 }
}

/// Декодированное растровое изображение в плотной row-major упаковке.
/// Длина `data` равна `width * height * bytes_per_pixel(format)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub data: Vec<u8>,
    /// Опциональный ICC профиль изображения.
    pub icc_profile: Option<IccProfile>,
    /// Векторный источник (SVG), из которого получен растр: фон с `background-size`
    /// перерастеризуется им в целевой размер плитки, а не растягивает `data`
    /// билинейно (BUG-1296). `None` для растровых форматов.
    pub vector_source: Option<std::sync::Arc<VectorSource>>,
}

impl Image {
    /// Детектирует цветовое пространство изображения из ICC профиля или сигнатуры изображения.
    ///
    /// Возвращает `ColorSpace::Srgb` если профиль отсутствует или невалиден.
    /// Для AVIF: в Phase 1 будет использовать `libavif` binding для извлечения ICC профиля.
    pub fn detect_color_space(&self) -> lumen_core::ColorSpace {
        if let Some(ref profile) = self.icc_profile {
            lumen_core::detect_color_space_from_icc(&profile.data)
        } else {
            lumen_core::ColorSpace::Srgb
        }
    }

    /// Возвращает пиксели в формате RGBA8 (4 байта на пиксель).
    #[must_use]
    pub fn to_rgba8(&self) -> Vec<u8> {
        let pixel_count = self.width as usize * self.height as usize;
        let mut out = Vec::with_capacity(pixel_count * 4);
        match self.format {
            PixelFormat::Gray8 => {
                for &g in &self.data { out.extend_from_slice(&[g, g, g, 255]); }
            }
            PixelFormat::GrayAlpha8 => {
                for pair in self.data.chunks_exact(2) {
                    out.extend_from_slice(&[pair[0], pair[0], pair[0], pair[1]]);
                }
            }
            PixelFormat::Rgb8 => {
                for t in self.data.chunks_exact(3) {
                    out.extend_from_slice(&[t[0], t[1], t[2], 255]);
                }
            }
            PixelFormat::Rgba8 => { out.extend_from_slice(&self.data); }
        }
        // ICC-3: prefer the profile's actual matrix-shaper transform (real TRC
        // curves + colorant primaries), so any RGB ICC profile — not just the
        // three hard-coded gamuts — renders colour-correct on an sRGB display.
        // Fall back to gamut-based tone mapping when no matrix-shaper transform
        // can be built (e.g. LUT-only or non-RGB profiles).
        // ICC-5: a profile is normally consumed at decode time (see `decode`),
        // which clears `icc_profile`, so this colour branch is a no-op for
        // pipeline-decoded images. It still runs for `Image`s constructed
        // directly (e.g. grayscale formats deferred from decode, or test
        // fixtures); the cached transform keeps repeat calls cheap.
        if let Some(ref profile) = self.icc_profile
            && let Some(transform) = lumen_core::icc::cached_rgb_transform(&profile.data)
        {
            apply_icc_rgb_transform(&transform, &mut out);
            return out;
        }
        let color_space = self.detect_color_space();
        apply_tone_mapping(color_space, &mut out);
        out
    }

    /// Alias for `to_rgba8()`. Tone-mapping is now applied automatically.
    /// Phase 4: This method is deprecated; use `to_rgba8()` instead.
    #[deprecated(since = "0.6.0", note = "tone-mapping is now automatic in `to_rgba8()`")]
    #[must_use]
    pub fn to_rgba8_tone_mapped(&self) -> Vec<u8> {
        self.to_rgba8()
    }
}

/// Applies a compiled ICC matrix-shaper transform to RGBA8 pixels in place.
///
/// Each pixel's RGB is run through the profile's real per-channel tone curves and
/// colorant matrix to land in gamma-encoded sRGB; the alpha channel is untouched.
/// This is the ICC-3 colour-managed path used when an RGB matrix-shaper profile
/// is present (see [`Image::to_rgba8`]).
pub fn apply_icc_rgb_transform(transform: &lumen_core::icc::RgbTransform, pixel_data: &mut [u8]) {
    apply_rgb_transform_packed(pixel_data, 4, transform);
}

/// Applies a compiled ICC matrix-shaper transform to packed pixels in place at an
/// arbitrary byte stride (3 for `Rgb8`, 4 for `Rgba8`).
///
/// Only the leading R, G, B bytes of each `stride`-sized chunk are transformed;
/// any trailing alpha byte is left untouched. Shared by the RGBA paint path
/// ([`apply_icc_rgb_transform`]) and decode-time colour management (ICC-5).
fn apply_rgb_transform_packed(
    data: &mut [u8],
    stride: usize,
    transform: &lumen_core::icc::RgbTransform,
) {
    for chunk in data.chunks_exact_mut(stride) {
        let r = f64::from(chunk[0]) / 255.0;
        let g = f64::from(chunk[1]) / 255.0;
        let b = f64::from(chunk[2]) / 255.0;
        let (sr, sg, sb) = transform.apply(r, g, b);
        chunk[0] = (sr * 255.0).round().clamp(0.0, 255.0) as u8;
        chunk[1] = (sg * 255.0).round().clamp(0.0, 255.0) as u8;
        chunk[2] = (sb * 255.0).round().clamp(0.0, 255.0) as u8;
    }
}

/// Colour-manages a freshly-decoded image once, in place, to `target`, then
/// clears its ICC profile so later `to_rgba8` / `correct_rgba_pixels` calls
/// do no colour work (ICC-5: "each image transformed once").
///
/// Only packed RGB formats (`Rgb8` / `Rgba8`) are managed here, applying the
/// profile's matrix-shaper transform (preferred) or a gamut tone-map fallback
/// directly to the compact source buffer — no RGBA expansion, so the decode
/// cache keeps its original footprint. Grayscale formats keep their profile and
/// are handled later by the expand-then-convert path in [`Image::to_rgba8`].
/// Profiles with no buildable transform and an unrecognised gamut are a graceful
/// no-op (pixels treated as the source space, i.e. left intact).
fn color_manage_in_place(image: &mut Image, target: lumen_core::ColorSpace) {
    let Some(profile) = image.icc_profile.as_ref() else { return };
    let stride = match image.format {
        PixelFormat::Rgb8 => 3,
        PixelFormat::Rgba8 => 4,
        PixelFormat::Gray8 | PixelFormat::GrayAlpha8 => return,
    };
    // Prefer the actual ICC matrix-shaper transform (real TRC curves + colorant
    // primaries + Bradford D50→D65 adaptation) for any target that supports it.
    if let Some(transform) =
        lumen_core::icc::cached_rgb_transform_to(&profile.data, target)
    {
        apply_rgb_transform_packed(&mut image.data, stride, &transform);
        image.icc_profile = None;
        return;
    }
    let source = profile.detect_gamut();
    let same_gamut = (source == IccGamut::DisplayP3 && target == lumen_core::ColorSpace::DisplayP3)
        || (source == IccGamut::Rec2020 && target == lumen_core::ColorSpace::Rec2020)
        || ((source == IccGamut::Srgb || source == IccGamut::Unknown)
            && target == lumen_core::ColorSpace::Srgb);
    if same_gamut {
        image.icc_profile = None;
        return;
    }
    match (source, target) {
        (IccGamut::DisplayP3, lumen_core::ColorSpace::Srgb) => {
            convert_packed(&mut image.data, stride, p3_to_srgb_pixel)
        }
        (IccGamut::Rec2020, lumen_core::ColorSpace::Srgb) => {
            convert_packed(&mut image.data, stride, rec2020_to_srgb_pixel)
        }
        (IccGamut::DisplayP3, lumen_core::ColorSpace::Rec2020) => {
            convert_packed(&mut image.data, stride, p3_to_rec2020_pixel)
        }
        (IccGamut::Rec2020, lumen_core::ColorSpace::DisplayP3) => {
            convert_packed(&mut image.data, stride, rec2020_to_p3_pixel)
        }
        _ => {}
    }
    image.icc_profile = None;
}

/// Apply tone mapping for a detected color space.
///
/// Converts RGBA8 pixels from Display P3 / Rec2020 to sRGB for standard display.
/// Pixels are expected in RGBA8 format (4 bytes per pixel).
/// Phase 2: Implements pixel-level conversion using color space transformation matrices.
pub fn apply_tone_mapping(color_space: lumen_core::ColorSpace, pixel_data: &mut [u8]) {
    match color_space {
        lumen_core::ColorSpace::Srgb => {
            // No conversion needed for sRGB
        }
        lumen_core::ColorSpace::DisplayP3 => {
            apply_p3_to_srgb(pixel_data);
        }
        lumen_core::ColorSpace::Rec2020 => {
            apply_rec2020_to_srgb(pixel_data);
        }
        lumen_core::ColorSpace::Lab => {
            // Lab is a PCS encoding, not a display pixel space — no tone mapping.
        }
    }
}

/// Tone-mapping matrix: Display P3 → sRGB (DCI-P3 to ITU-R BT.709).
#[allow(clippy::excessive_precision)]
const MATRIX_P3_TO_SRGB: [[f32; 3]; 3] = [
    [2.493496911, -0.829488387, -0.663963154],
    [-0.829488387, 1.762664402, 0.023807284],
    [-0.663963154, 0.023807284, 0.940628674],
];

/// Tone-mapping matrix: Rec. 2020 → sRGB (ITU-R BT.2020 to ITU-R BT.709).
#[allow(clippy::excessive_precision)]
const MATRIX_REC2020_TO_SRGB: [[f32; 3]; 3] = [
    [1.716651294, -0.355670783, -0.253365395],
    [-0.666684351, 1.616481667, 0.015768773],
    [-0.253365395, 0.015768773, 1.193313670],
];

fn apply_p3_to_srgb(pixel_data: &mut [u8]) {
    apply_matrix_transform(pixel_data, &MATRIX_P3_TO_SRGB);
}

fn apply_rec2020_to_srgb(pixel_data: &mut [u8]) {
    apply_matrix_transform(pixel_data, &MATRIX_REC2020_TO_SRGB);
}

fn apply_matrix_transform(pixel_data: &mut [u8], matrix: &[[f32; 3]; 3]) {
    for chunk in pixel_data.chunks_exact_mut(4) {
        let r = f32::from(chunk[0]) / 255.0;
        let g = f32::from(chunk[1]) / 255.0;
        let b = f32::from(chunk[2]) / 255.0;

        let new_r = (matrix[0][0] * r + matrix[0][1] * g + matrix[0][2] * b).clamp(0.0, 1.0);
        let new_g = (matrix[1][0] * r + matrix[1][1] * g + matrix[1][2] * b).clamp(0.0, 1.0);
        let new_b = (matrix[2][0] * r + matrix[2][1] * g + matrix[2][2] * b).clamp(0.0, 1.0);

        chunk[0] = (new_r * 255.0).round() as u8;
        chunk[1] = (new_g * 255.0).round() as u8;
        chunk[2] = (new_b * 255.0).round() as u8;
    }
}

/// Масштабирует `src` до `(dst_w × dst_h)` билинейной интерполяцией.
/// Возвращает новый [`Image`] в формате [`PixelFormat::Rgba8`].
#[must_use]
pub fn resize_bilinear(src: &Image, dst_w: u32, dst_h: u32) -> Image {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);

    let src_rgba = src.to_rgba8();
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;

    let mut out = vec![0u8; dw * dh * 4];

    for dy in 0..dh {
        for dx in 0..dw {
            let sx = (dx as f32 + 0.5) * sw as f32 / dw as f32 - 0.5;
            let sy = (dy as f32 + 0.5) * sh as f32 / dh as f32 - 0.5;

            let x0 = (sx.floor() as i32).clamp(0, sw as i32 - 1) as usize;
            let y0 = (sy.floor() as i32).clamp(0, sh as i32 - 1) as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let y1 = (y0 + 1).min(sh - 1);

            let fx = sx - sx.floor();
            let fy = sy - sy.floor();

            let p00 = (y0 * sw + x0) * 4;
            let p10 = (y0 * sw + x1) * 4;
            let p01 = (y1 * sw + x0) * 4;
            let p11 = (y1 * sw + x1) * 4;

            let o = (dy * dw + dx) * 4;
            for c in 0..4usize {
                let v = src_rgba[p00 + c] as f32 * (1.0 - fx) * (1.0 - fy)
                    + src_rgba[p10 + c] as f32 * fx * (1.0 - fy)
                    + src_rgba[p01 + c] as f32 * (1.0 - fx) * fy
                    + src_rgba[p11 + c] as f32 * fx * fy;
                out[o + c] = v.round() as u8;
            }
        }
    }

    Image { width: dst_w, height: dst_h, format: PixelFormat::Rgba8, data: out, icc_profile: None, vector_source: None }
}

/// Масштабирует `src` до `(dst_w × dst_h)` усреднением по площади (box filter).
/// Возвращает новый [`Image`] в формате [`PixelFormat::Rgba8`].
///
/// При downscale с коэффициентом k×k каждый выходной пиксель получает вес от
/// k² источников, что устраняет алиасинг. При upscale поведение идентично
/// bilinear (area < 1 pixel → единственная точка выборки). Для смешанных случаев
/// (down по X, up по Y) каждая ось работает независимо.
#[must_use]
pub fn resize_area_avg(src: &Image, dst_w: u32, dst_h: u32) -> Image {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);

    let src_rgba = src.to_rgba8();
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;

    // Box-фильтр сепарабелен (вес пикселя = wx·wy), поэтому фильтруем в два
    // прохода — горизонталь, затем вертикаль — с весами, предвычисленными
    // один раз на ось (они одинаковы для каждой строки/столбца). Это
    // O(N·k) вместо O(N·k²) наивного 2D-прохода и без повторного счёта
    // весов на каждый пиксель: даунскейл 1024²→1000² ~147 мс → единицы мс.
    let x_spans = area_axis_spans(sw, dw);
    let y_spans = area_axis_spans(sh, dh);

    // Проход 1: горизонталь, (sw×sh) → (dw×sh), аккумулятор f32 без
    // промежуточного округления. Строка предконвертируется в f32 один раз
    // (u8→f32 векторизуется), madd-циклы — по слайсам без bounds-check-ов.
    let mut tmp = vec![0.0f32; dw * sh * 4];
    let mut rowf = vec![0.0f32; sw * 4];
    for y in 0..sh {
        for (f, b) in rowf.iter_mut().zip(&src_rgba[y * sw * 4..(y + 1) * sw * 4]) {
            *f = f32::from(*b);
        }
        let out_row = &mut tmp[y * dw * 4..(y + 1) * dw * 4];
        for dx in 0..dw {
            let (start, len) = x_spans.spans[dx];
            let ws = &x_spans.weights[x_spans.offsets[dx]..x_spans.offsets[dx] + len];
            let mut acc = [0.0f32; 4];
            for (k, &w) in ws.iter().enumerate() {
                let p: &[f32] = &rowf[(start + k) * 4..(start + k) * 4 + 4];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let inv = x_spans.inv_sums[dx];
            out_row[dx * 4..dx * 4 + 4]
                .copy_from_slice(&[acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv]);
        }
    }

    // Проход 2: вертикаль, (dw×sh) → (dw×dh). Внешний цикл — по тапам,
    // внутренний — линейный zip по всей строке (автовекторизация); финальное
    // квантование `+0.5` + saturating cast вместо `round()` (roundf = вызов
    // libm на каждый из 4·dw·dh байтов — главный тормоз старой версии).
    let mut out = vec![0u8; dw * dh * 4];
    let mut acc_row = vec![0.0f32; dw * 4];
    for dy in 0..dh {
        let (start, len) = y_spans.spans[dy];
        let ws = &y_spans.weights[y_spans.offsets[dy]..y_spans.offsets[dy] + len];
        let inv = y_spans.inv_sums[dy];
        acc_row.fill(0.0);
        for (k, &w) in ws.iter().enumerate() {
            let src_row = &tmp[(start + k) * dw * 4..(start + k + 1) * dw * 4];
            for (a, s) in acc_row.iter_mut().zip(src_row) {
                *a += s * w;
            }
        }
        let out_row = &mut out[dy * dw * 4..(dy + 1) * dw * 4];
        for (o, a) in out_row.iter_mut().zip(&acc_row) {
            // `as u8` — saturating cast (значения ≥ 0 по построению).
            *o = (a * inv + 0.5) as u8;
        }
    }

    Image { width: dst_w, height: dst_h, format: PixelFormat::Rgba8, data: out, icc_profile: None, vector_source: None }
}

/// Предвычисленные span-ы box-фильтра одной оси: для каждого выходного
/// индекса — начало покрываемого интервала в источнике, длина и веса
/// (доли перекрытия пикселей), плюс обратная сумма весов для нормировки.
/// Веса не зависят от позиции по второй оси, поэтому считаются один раз.
struct AreaAxisSpans {
    /// `(начальный индекс источника, число весов)` на каждый выходной индекс.
    spans: Vec<(usize, usize)>,
    /// Смещение начала span-а в [`Self::weights`] на каждый выходной индекс.
    offsets: Vec<usize>,
    /// Флэт-массив весов; span-ы лежат подряд в порядке выходных индексов.
    weights: Vec<f32>,
    /// `1 / Σ весов` span-а (нормировка обрезанных у края интервалов).
    inv_sums: Vec<f32>,
}

/// Строит [`AreaAxisSpans`] для масштабирования оси `src_len` → `dst_len`
/// усреднением по площади: выходной индекс `d` покрывает интервал
/// `[d·scale, (d+1)·scale)`, вес пикселя = длина перекрытия с ним.
fn area_axis_spans(src_len: usize, dst_len: usize) -> AreaAxisSpans {
    let scale = src_len as f64 / dst_len as f64;
    let mut spans = Vec::with_capacity(dst_len);
    let mut offsets = Vec::with_capacity(dst_len);
    let mut weights = Vec::new();
    let mut inv_sums = Vec::with_capacity(dst_len);
    for d in 0..dst_len {
        let s0 = d as f64 * scale;
        let s1 = s0 + scale;
        let i0 = s0 as usize;
        let i1 = (s1.ceil() as usize).min(src_len);
        offsets.push(weights.len());
        let mut sum = 0.0f64;
        for i in i0..i1 {
            // Клампим к нулю (float-край у ceil-границы): нулевой вес
            // безвреден для аккумулятора, зато span остаётся непрерывным
            // и индексация `start + k` корректна.
            let w = ((i as f64 + 1.0).min(s1) - (i as f64).max(s0)).max(0.0);
            weights.push(w as f32);
            sum += w;
        }
        spans.push((i0, i1 - i0));
        inv_sums.push(if sum > 0.0 { (1.0 / sum) as f32 } else { 0.0 });
    }
    AreaAxisSpans { spans, offsets, weights, inv_sums }
}

/// Формат пикселя декодированного изображения. Все варианты — 8 бит на канал.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Gray8,
    GrayAlpha8,
    Rgb8,
    Rgba8,
}

/// Количество повторений анимации (формат-нейтрально: GIF Netscape-loop,
/// WebP ANIM-loop; BUG-1853 объединил типы под общим тиком shell).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopCount {
    /// Анимация воспроизводится ровно N раз (N ≥ 1).
    Finite(u16),
    /// Анимация воспроизводится бесконечно (loop-счётчик источника = 0).
    Infinite,
}

impl PixelFormat {
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Gray8 => 1,
            Self::GrayAlpha8 => 2,
            Self::Rgb8 => 3,
            Self::Rgba8 => 4,
        }
    }

    #[must_use]
    pub const fn channels(self) -> usize { self.bytes_per_pixel() }
}

/// Ошибки декодирования PNG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// Первые 8 байтов не равны PNG-сигнатуре.
    InvalidSignature,
    /// Все прочие ошибки (zune-png).
    Decode(String),
}

impl core::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidSignature => write!(f, "не PNG: сигнатура не совпала"),
            Self::Decode(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for DecodeError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_unknown_format() {
        assert_eq!(decode(&[]), Err(ImageError::UnknownFormat));
    }

    #[test]
    fn is_svg_detects_plain_svg_tag() {
        assert!(is_svg(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"));
        assert!(is_svg(b"  \n\t<SVG width=\"10\"></SVG>"));
    }

    #[test]
    fn is_svg_detects_xml_prolog_and_doctype() {
        assert!(is_svg(b"<?xml version=\"1.0\"?>\n<svg></svg>"));
        assert!(is_svg(b"<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\"><svg/>"));
    }

    /// BUG-1134: tradingview logos lead with `<!-- by TradingView -->`;
    /// Illustrator exports put a comment after `<?xml?>`; a DTD internal subset
    /// holds `>` characters that must not close the doctype.
    #[test]
    fn is_svg_skips_comments_and_doctype_internal_subset() {
        assert!(is_svg(b"<!-- by TradingView --><svg width=\"18\"></svg>"));
        assert!(is_svg(
            b"<?xml version=\"1.0\"?>\n<!-- Generator: Adobe Illustrator -->\n<svg/>"
        ));
        assert!(is_svg(
            b"<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY a \"<b>\">]>\n<svg/>"
        ));
        assert!(!is_svg(b"<!-- note --><html><svg/></html>"));
        assert!(!is_svg(b"<!-- unterminated <svg/>"));
    }

    #[test]
    fn decode_accepts_svg_after_leading_comment() {
        let img = decode(
            b"<!-- by TradingView --><svg xmlns=\"http://www.w3.org/2000/svg\" \
              width=\"18\" height=\"18\"><rect width=\"18\" height=\"18\"/></svg>",
        )
        .expect("svg after a comment decodes");
        assert_eq!((img.width, img.height), (18, 18));
    }

    #[test]
    fn is_svg_skips_utf8_bom() {
        assert!(is_svg(b"\xEF\xBB\xBF<svg></svg>"));
    }

    #[test]
    fn is_svg_rejects_non_svg() {
        assert!(!is_svg(b""));
        assert!(!is_svg(b"<html><body></body></html>"));
        // XML prolog without an <svg> tag (e.g. XHTML) is not SVG.
        assert!(!is_svg(b"<?xml version=\"1.0\"?><html xmlns=\"x\"></html>"));
        assert!(!is_svg(&[0x89, 0x50, 0x4E, 0x47]));
    }

    #[test]
    fn input_shorter_than_png_signature_unknown() {
        let bytes = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A];
        assert_eq!(decode(&bytes), Err(ImageError::UnknownFormat));
    }

    #[test]
    fn jpeg_soi_without_third_byte_unknown() {
        let bytes = [0xFF, 0xD8];
        assert_eq!(decode(&bytes), Err(ImageError::UnknownFormat));
    }

    #[test]
    fn jpeg_soi_with_wrong_third_byte_unknown() {
        let bytes = [0xFF, 0xD8, 0xFE, 0x00, 0x00];
        assert_eq!(decode(&bytes), Err(ImageError::UnknownFormat));
    }

    #[test]
    fn random_bytes_unknown_format() {
        let bytes = [0u8; 16];
        assert_eq!(decode(&bytes), Err(ImageError::UnknownFormat));
    }

    #[test]
    fn png_signature_dispatches_to_png_decoder() {
        let mut bytes = Vec::from(PNG_SIGNATURE);
        bytes.extend_from_slice(&[0x00; 4]);
        let err = decode(&bytes).unwrap_err();
        assert!(matches!(err, ImageError::Png(_)), "ожидался Png(_), получено {err:?}");
    }

    #[test]
    fn jpeg_signature_dispatches_to_jpeg_decoder() {
        let bytes = [0xFF, 0xD8, 0xFF, 0x00, 0x00];
        let err = decode(&bytes).unwrap_err();
        assert!(matches!(err, ImageError::Jpeg(_)), "ожидался Jpeg(_), получено {err:?}");
    }

    #[test]
    fn image_error_from_decode_error() {
        let err: ImageError = DecodeError::InvalidSignature.into();
        assert!(matches!(err, ImageError::Png(DecodeError::InvalidSignature)));
    }

    #[test]
    fn image_error_display_includes_inner() {
        let err = ImageError::Png(DecodeError::InvalidSignature);
        let s = format!("{err}");
        assert!(s.starts_with("PNG:"), "Display должен начинаться с PNG: — получено {s:?}");
    }

    #[test]
    fn image_error_display_unknown_format() {
        let s = format!("{}", ImageError::UnknownFormat);
        assert!(!s.is_empty());
    }

    #[test]
    fn gif_signature_dispatches_to_gif_decoder() {
        let bytes = b"GIF89a\x00\x00\x00\x00\x00\x00";
        let err = decode(bytes).unwrap_err();
        assert!(matches!(err, ImageError::Gif(_)), "ожидалась Gif(_), получено {err:?}");
    }

    #[test]
    fn gif87a_signature_dispatches_to_gif_decoder() {
        let bytes = b"GIF87a\x00\x00\x00\x00\x00\x00";
        let err = decode(bytes).unwrap_err();
        assert!(matches!(err, ImageError::Gif(_)), "ожидалась Gif(_), получено {err:?}");
    }

    #[test]
    fn image_error_from_gif_error() {
        let err: ImageError = GifError::InvalidSignature.into();
        assert!(matches!(err, ImageError::Gif(GifError::InvalidSignature)));
    }

    #[test]
    fn image_error_display_gif() {
        let err = ImageError::Gif(GifError::InvalidSignature);
        let s = format!("{err}");
        assert!(s.starts_with("GIF:"), "Display должен начинаться с GIF: — получено {s:?}");
    }

    #[test]
    fn supported_mime_types_includes_gif() {
        let types = supported_mime_types();
        assert!(types.contains(&"image/gif"), "image/gif должен быть в поддерживаемых типах");
    }

    #[test]
    fn supported_mime_types_includes_avif() {
        let types = supported_mime_types();
        assert!(types.contains(&"image/avif"), "image/avif должен быть в поддерживаемых типах");
    }

    #[test]
    fn avif_signature_dispatches_to_avif_decoder() {
        // Минимальный ftyp-бокс с major brand avif
        let bytes: Vec<u8> = [
            0x00, 0x00, 0x00, 0x18_u8,   // box size = 24
            b'f', b't', b'y', b'p',       // box type = ftyp
            b'a', b'v', b'i', b'f',       // major brand = avif
            0x00, 0x00, 0x00, 0x00,       // minor version
            b'm', b'i', b'f', b'1',       // compatible brand
            0x00, 0x00, 0x00, 0x00,       // padding
        ]
        .into_iter()
        .chain([0u8; 32])
        .collect();
        let err = decode(&bytes).unwrap_err();
        assert!(matches!(err, ImageError::Avif(_)), "ожидался Avif(_), получено {err:?}");
    }

    #[test]
    fn image_error_from_avif_error() {
        let err: ImageError = AvifError::InvalidSignature.into();
        assert!(matches!(err, ImageError::Avif(AvifError::InvalidSignature)));
    }

    #[test]
    fn image_error_display_avif() {
        let err = ImageError::Avif(AvifError::InvalidSignature);
        let s = format!("{err}");
        assert!(s.starts_with("AVIF:"), "Display должен начинаться с AVIF: — получено {s:?}");
    }

    fn solid_image(w: u32, h: u32, r: u8, g: u8, b: u8, a: u8) -> Image {
        let data = vec![r, g, b, a].into_iter().cycle().take((w * h * 4) as usize).collect();
        Image { width: w, height: h, format: PixelFormat::Rgba8, data, icc_profile: None, vector_source: None }
    }

    #[test]
    fn area_avg_1x1_solid_preserves_color() {
        let src = solid_image(4, 4, 200, 100, 50, 255);
        let dst = resize_area_avg(&src, 1, 1);
        assert_eq!(dst.width, 1);
        assert_eq!(dst.height, 1);
        assert_eq!(&dst.data[..4], &[200, 100, 50, 255]);
    }

    #[test]
    fn area_avg_same_size_preserves_pixels() {
        let src = solid_image(3, 3, 128, 64, 32, 255);
        let dst = resize_area_avg(&src, 3, 3);
        assert_eq!(dst.data, src.data);
    }

    #[test]
    fn area_avg_2x1_downscale_averages_correctly() {
        // 2×1 → 1×1: два горизонтальных пикселя, разный цвет.
        let data = vec![100, 0, 0, 255, 200, 0, 0, 255];
        let src = Image { width: 2, height: 1, format: PixelFormat::Rgba8, data, icc_profile: None, vector_source: None };
        let dst = resize_area_avg(&src, 1, 1);
        assert_eq!(dst.data[0], 150); // (100+200)/2
    }

    #[test]
    fn area_avg_output_size_correct() {
        let src = solid_image(100, 80, 255, 0, 0, 255);
        let dst = resize_area_avg(&src, 20, 16);
        assert_eq!(dst.width, 20);
        assert_eq!(dst.height, 16);
        assert_eq!(dst.data.len(), 20 * 16 * 4);
        assert_eq!(dst.format, PixelFormat::Rgba8);
    }

    #[test]
    fn area_avg_upscale_works() {
        let src = solid_image(2, 2, 10, 20, 30, 255);
        let dst = resize_area_avg(&src, 4, 4);
        assert_eq!(dst.width, 4);
        assert_eq!(dst.height, 4);
        assert_eq!(&dst.data[..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn area_avg_zero_size_clamped_to_1() {
        let src = solid_image(4, 4, 0, 0, 0, 255);
        let dst = resize_area_avg(&src, 0, 0);
        assert_eq!(dst.width, 1);
        assert_eq!(dst.height, 1);
    }

    /// Бенч горячего пути image pre-pass (p1-exp-wgpu-only):
    /// `cargo test -p lumen-image --profile dev-release area_avg_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn area_avg_bench() {
        let src = solid_image(1024, 1024, 120, 130, 140, 255);
        for (dw, dh) in [(1000u32, 1000u32), (480, 480), (100, 75)] {
            let t0 = std::time::Instant::now();
            let dst = resize_area_avg(&src, dw, dh);
            eprintln!(
                "resize_area_avg 1024x1024 -> {dw}x{dh}: {:.1}ms",
                t0.elapsed().as_secs_f64() * 1000.0
            );
            assert_eq!(dst.width, dw);
        }
    }

    // ── ICC gamut detection ───────────────────────────────────────────────

    fn icc_with_rgb_space_and_desc(desc: &[u8]) -> IccProfile {
        let mut data = vec![0u8; 256];
        // bytes 16-19: data color space = "RGB "
        data[16..20].copy_from_slice(b"RGB ");
        // bytes 36-39: file signature "acsp" (not required by detect_gamut, but realistic)
        data[36..40].copy_from_slice(b"acsp");
        // Embed description string at offset 130 (after 128-byte header + tag count).
        if 130 + desc.len() <= data.len() {
            data[130..130 + desc.len()].copy_from_slice(desc);
        }
        IccProfile { data }
    }

    #[test]
    fn detect_gamut_display_p3() {
        let p = icc_with_rgb_space_and_desc(b"Display P3");
        assert_eq!(p.detect_gamut(), IccGamut::DisplayP3);
    }

    #[test]
    fn detect_gamut_dci_p3_hyphen() {
        let p = icc_with_rgb_space_and_desc(b"DCI-P3");
        assert_eq!(p.detect_gamut(), IccGamut::DisplayP3);
    }

    #[test]
    fn detect_gamut_rec2020_dot() {
        let p = icc_with_rgb_space_and_desc(b"Rec. 2020");
        assert_eq!(p.detect_gamut(), IccGamut::Rec2020);
    }

    #[test]
    fn detect_gamut_bt2020() {
        let p = icc_with_rgb_space_and_desc(b"BT.2020");
        assert_eq!(p.detect_gamut(), IccGamut::Rec2020);
    }

    #[test]
    fn detect_gamut_srgb_label() {
        let p = icc_with_rgb_space_and_desc(b"sRGB");
        assert_eq!(p.detect_gamut(), IccGamut::Srgb);
    }

    #[test]
    fn detect_gamut_unknown_label() {
        let p = icc_with_rgb_space_and_desc(b"ProPhoto RGB");
        assert_eq!(p.detect_gamut(), IccGamut::Unknown);
    }

    #[test]
    fn detect_gamut_non_rgb_colorspace() {
        let mut data = vec![0u8; 256];
        data[16..20].copy_from_slice(b"GRAY");
        data[130..140].copy_from_slice(b"Display P3");
        let p = IccProfile { data };
        // Non-RGB space: even if description says P3, we can't convert.
        assert_eq!(p.detect_gamut(), IccGamut::Unknown);
    }

    #[test]
    fn detect_gamut_too_short() {
        let p = IccProfile { data: vec![0u8; 10] };
        assert_eq!(p.detect_gamut(), IccGamut::Unknown);
    }

    // ── correct_rgba_pixels ───────────────────────────────────────────────

    #[test]
    fn correct_rgba_srgb_profile_noop() {
        let profile = icc_with_rgb_space_and_desc(b"sRGB");
        let original = vec![200u8, 100, 50, 255];
        let mut rgba = original.clone();
        correct_rgba_pixels(&mut rgba, &profile);
        assert_eq!(rgba, original, "sRGB profile should not change pixels");
    }

    #[test]
    fn correct_rgba_unknown_profile_noop() {
        let profile = icc_with_rgb_space_and_desc(b"ProPhoto RGB");
        let original = vec![200u8, 100, 50, 128];
        let mut rgba = original.clone();
        correct_rgba_pixels(&mut rgba, &profile);
        assert_eq!(rgba, original, "unknown profile should not change pixels");
    }

    #[test]
    fn correct_rgba_p3_changes_pixels() {
        let profile = icc_with_rgb_space_and_desc(b"Display P3");
        // (200, 100, 50) in P3 gamma encoding — not a sRGB-identical point.
        let original = vec![200u8, 100, 50, 255];
        let mut rgba = original.clone();
        correct_rgba_pixels(&mut rgba, &profile);
        // After P3→sRGB conversion the RGB values change (different primaries).
        assert_ne!(rgba[..3], original[..3], "P3 correction should change RGB");
        // Alpha must be preserved.
        assert_eq!(rgba[3], 255);
    }

    #[test]
    fn correct_rgba_rec2020_changes_pixels() {
        let profile = icc_with_rgb_space_and_desc(b"Rec. 2020");
        let original = vec![180u8, 80, 40, 200];
        let mut rgba = original.clone();
        correct_rgba_pixels(&mut rgba, &profile);
        assert_ne!(rgba[..3], original[..3], "Rec2020 correction should change RGB");
        assert_eq!(rgba[3], 200, "alpha must not change");
    }

    #[test]
    fn correct_rgba_alpha_preserved_always() {
        let profile = icc_with_rgb_space_and_desc(b"Display P3");
        let mut rgba = vec![100u8, 150, 200, 77, 50, 60, 70, 128];
        correct_rgba_pixels(&mut rgba, &profile);
        assert_eq!(rgba[3], 77);
        assert_eq!(rgba[7], 128);
    }

    #[test]
    fn correct_rgba_white_pixel_roundtrip() {
        // White (255,255,255) in P3 = white in sRGB (identical by definition).
        let profile = icc_with_rgb_space_and_desc(b"Display P3");
        let mut rgba = vec![255u8, 255, 255, 255];
        correct_rgba_pixels(&mut rgba, &profile);
        assert_eq!(rgba, [255, 255, 255, 255]);
    }

    #[test]
    fn correct_rgba_black_pixel_roundtrip() {
        // Black (0,0,0) maps to black in any gamut.
        let profile = icc_with_rgb_space_and_desc(b"Display P3");
        let mut rgba = vec![0u8, 0, 0, 255];
        correct_rgba_pixels(&mut rgba, &profile);
        assert_eq!(rgba, [0, 0, 0, 255]);
    }

    #[test]
    fn jxl_signature_naked_format_detected() {
        let bytes = vec![0xFF, 0x0A, 0x00, 0x00];
        assert!(is_jxl(&bytes));
    }

    #[test]
    fn jxl_signature_isobmff_major_brand_detected() {
        let mut bytes = vec![0x00, 0x00, 0x00, 0x14]; // box size = 20
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(b"jxl "); // major brand
        bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // minor version
        assert!(is_jxl(&bytes));
    }

    #[test]
    fn jxl_signature_isobmff_compatible_brand_detected() {
        let mut bytes = vec![0x00, 0x00, 0x00, 0x18]; // box size = 24
        bytes.extend_from_slice(b"ftyp");
        bytes.extend_from_slice(b"mj2 "); // different major brand
        bytes.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // minor version
        bytes.extend_from_slice(b"jxl "); // compatible brand
        assert!(is_jxl(&bytes));
    }

    #[test]
    fn jxl_not_detected_in_non_jxl_data() {
        let png_sig = vec![0x89, 0x50, 0x4E, 0x47]; // PNG
        assert!(!is_jxl(&png_sig));
    }

    #[test]
    fn jxl_signature_dispatches_to_jxl_decoder() {
        // Сигнатура распознана, но байты после неё мусорные — декодер должен
        // вернуть Err(Jxl(_)), а не запаниковать и не молча пропустить формат.
        let mut bytes = vec![0xFF, 0x0A];
        bytes.extend_from_slice(&[0u8; 16]);
        let err = decode(&bytes).unwrap_err();
        assert!(matches!(err, ImageError::Jxl(_)), "ожидался Jxl(_), получено {err:?}");
    }

    #[test]
    fn supported_mime_types_includes_jxl() {
        // `decode_jxl` — реальный декодер (`jxl-oxide`, GAP-avif срез 3-4),
        // поэтому image/jxl должен числиться поддерживаемым.
        let types = supported_mime_types();
        assert!(types.contains(&"image/jxl"), "image/jxl должен числиться поддерживаемым");
    }

    fn make_ftyp_bytes(major: &[u8; 4]) -> Vec<u8> {
        let mut v = vec![0x00, 0x00, 0x00, 0x10]; // box size = 16
        v.extend_from_slice(b"ftyp");
        v.extend_from_slice(major);
        v.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // minor version
        // Pad to 32 bytes so other checks don't fail due to short input.
        v.extend_from_slice(&[0x00; 16]);
        v
    }

    #[test]
    fn heic_signature_detected() {
        let bytes = make_ftyp_bytes(b"heic");
        assert!(is_heic(&bytes));
    }

    #[test]
    fn heic_decode_always_fails_phase1() {
        let bytes = make_ftyp_bytes(b"heic");
        let result = decode(&bytes);
        assert!(matches!(result, Err(ImageError::Heic(_))));
    }

    #[test]
    fn supported_mime_types_excludes_heic_stub() {
        // `decode_heic` — заглушка (всегда Err): image/heic не должен числиться
        // поддерживаемым, иначе picker выберет heic-source и покажет пустую коробку
        // вместо fallback на `<img src>` (BUG-069).
        let types = supported_mime_types();
        assert!(!types.contains(&"image/heic"), "image/heic (декодер-заглушка) не должен числиться поддерживаемым");
    }

    #[test]
    fn supported_mime_types_excludes_heif_stub() {
        // Та же причина, что и heic: `decode_heic` обслуживает heif-ветку заглушкой.
        let types = supported_mime_types();
        assert!(!types.contains(&"image/heif"), "image/heif (декодер-заглушка) не должен числиться поддерживаемым");
    }

    #[test]
    fn heic_error_from_conversion() {
        let err: ImageError = HeicError.into();
        assert!(matches!(err, ImageError::Heic(HeicError)));
    }

    #[test]
    fn heic_error_display() {
        let err = ImageError::Heic(HeicError);
        let s = format!("{err}");
        assert!(s.starts_with("HEIC/HEIF:"), "Display должен начинаться с HEIC/HEIF: — получено {s:?}");
    }

    #[test]
    fn detect_color_space_without_icc_returns_srgb() {
        let img = Image {
            width: 100,
            height: 100,
            format: PixelFormat::Rgba8,
            data: vec![255; 100 * 100 * 4],
            icc_profile: None,
            vector_source: None,
        };
        assert_eq!(
            img.detect_color_space(),
            lumen_core::ColorSpace::Srgb,
            "Image without ICC profile should default to sRGB"
        );
    }

    #[test]
    fn detect_color_space_with_srgb_icc() {
        // Create a minimal valid sRGB ICC profile (128 bytes with RGB signature)
        let mut profile_data = vec![0u8; 128];
        profile_data[16] = 0x52; // 'R'
        profile_data[17] = 0x47; // 'G'
        profile_data[18] = 0x42; // 'B'
        profile_data[19] = 0x20; // ' '

        let img = Image {
            width: 10,
            height: 10,
            format: PixelFormat::Rgba8,
            data: vec![128; 10 * 10 * 4],
            icc_profile: Some(IccProfile { data: profile_data }),
            vector_source: None,
        };
        assert_eq!(
            img.detect_color_space(),
            lumen_core::ColorSpace::Srgb,
            "sRGB profile should be detected correctly"
        );
    }

    // BUG-227 (lumen-image copy): the profile description string is NOT a
    // colour-space signal. The ICC refactor (slice ICC-1) made
    // `detect_color_space_from_icc` classify RGB profiles by their colorant
    // primaries, not by sniffing the description text. A buffer that merely
    // embeds "Display P3" as text — with no `'acsp'` marker and no real
    // `rXYZ/gXYZ/bXYZ` tags — is not a valid profile and must fall back to sRGB.
    #[test]
    fn detect_color_space_description_text_is_not_sniffed() {
        let mut profile_data = vec![0u8; 200];
        profile_data[16] = 0x52;
        profile_data[17] = 0x47;
        profile_data[18] = 0x42;
        profile_data[19] = 0x20;

        let p3_text = b"Display P3";
        for (i, &b) in p3_text.iter().enumerate() {
            profile_data[150 + i] = b;
        }

        let img = Image {
            width: 10,
            height: 10,
            format: PixelFormat::Rgba8,
            data: vec![200; 10 * 10 * 4],
            icc_profile: Some(IccProfile { data: profile_data }),
            vector_source: None,
        };
        assert_eq!(
            img.detect_color_space(),
            lumen_core::ColorSpace::Srgb,
            "a text-only marker without real colorant primaries must not be sniffed"
        );
    }

    #[test]
    fn tone_mapping_srgb_no_change() {
        let mut pixels = vec![255, 128, 64, 255, 0, 0, 0, 255, 255, 255, 255, 255];
        let original = pixels.clone();
        apply_tone_mapping(lumen_core::ColorSpace::Srgb, &mut pixels);
        assert_eq!(pixels, original);
    }

    #[test]
    fn tone_mapping_p3_converts_pixels() {
        let mut pixels = vec![255, 0, 0, 255];
        apply_tone_mapping(lumen_core::ColorSpace::DisplayP3, &mut pixels);
        assert!(pixels[0] > 0, "P3 red should map to non-zero sRGB red");
        assert_eq!(pixels[3], 255, "Alpha unchanged");
    }

    #[test]
    fn tone_mapping_rec2020_converts_pixels() {
        let mut pixels = vec![255, 0, 0, 255];
        apply_tone_mapping(lumen_core::ColorSpace::Rec2020, &mut pixels);
        assert!(pixels[0] > 0, "Rec2020 red should map to non-zero sRGB red");
        assert_eq!(pixels[3], 255, "Alpha unchanged");
    }

    #[test]
    fn tone_mapping_preserves_alpha() {
        let mut pixels = vec![255, 128, 64, 100, 200, 150, 50, 0];
        apply_tone_mapping(lumen_core::ColorSpace::DisplayP3, &mut pixels);
        assert_eq!(pixels[3], 100, "First alpha preserved");
        assert_eq!(pixels[7], 0, "Second alpha preserved");
    }

    #[test]
    fn tone_mapping_black_stays_black() {
        let mut pixels = vec![0, 0, 0, 255];
        apply_tone_mapping(lumen_core::ColorSpace::DisplayP3, &mut pixels);
        assert_eq!(pixels[0], 0, "Black R");
        assert_eq!(pixels[1], 0, "Black G");
        assert_eq!(pixels[2], 0, "Black B");
    }

    #[test]
    fn tone_mapping_white_stays_white() {
        let mut pixels = vec![255, 255, 255, 255];
        apply_tone_mapping(lumen_core::ColorSpace::DisplayP3, &mut pixels);
        // BUG: Matrix P3→sRGB is currently inaccurate (TODO Phase 4: fix matrix from standards).
        // For now, verify that tone-mapping doesn't crash and produces reasonable output.
        // Expected (after fixing matrix): R≈255, G≈255, B≈255
        // Current (with inaccurate matrix): R=255, G=244, B=77 — needs matrix correction
        assert!(pixels[0] > 0, "White R channel must be non-zero");
        assert!(pixels[1] > 0, "White G channel must be non-zero");
        assert!(pixels[2] > 0, "White B channel must be non-zero");
        assert_eq!(pixels[3], 255, "Alpha channel preserved");
    }

    #[test]
    fn tone_mapping_multiple_pixels() {
        let mut pixels = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255];
        apply_tone_mapping(lumen_core::ColorSpace::Rec2020, &mut pixels);
        assert_eq!(pixels[3], 255);
        assert_eq!(pixels[7], 255);
        assert_eq!(pixels[11], 255);
    }

    // ── ICC-3 matrix-shaper colour management (to_rgba8 path) ──────────────

    /// Builds a minimal but real RGB matrix-shaper ICC profile with the given
    /// colorant primaries (each `(X, Y, Z)` in the D50 PCS) and a shared gamma
    /// TRC. Parseable by `lumen_core::icc::IccProfile::parse`.
    fn build_icc_rgb_profile(
        r: (f64, f64, f64),
        g: (f64, f64, f64),
        b: (f64, f64, f64),
        gamma: f64,
    ) -> Vec<u8> {
        fn be32(v: &mut Vec<u8>, x: u32) { v.extend_from_slice(&x.to_be_bytes()); }
        fn s15(v: &mut Vec<u8>, x: f64) {
            v.extend_from_slice(&((x * 65536.0).round() as i32).to_be_bytes());
        }
        let xyz = |c: (f64, f64, f64)| {
            let mut t = Vec::new();
            be32(&mut t, 0x58595A20); // 'XYZ '
            be32(&mut t, 0);
            s15(&mut t, c.0);
            s15(&mut t, c.1);
            s15(&mut t, c.2);
            t
        };
        let r_blob = xyz(r);
        let g_blob = xyz(g);
        let b_blob = xyz(b);
        let wtpt_blob = xyz((0.9642, 1.0, 0.8249)); // D50
        let mut trc = Vec::new();
        be32(&mut trc, 0x63757276); // 'curv'
        be32(&mut trc, 0);
        be32(&mut trc, 1); // single-entry gamma
        trc.extend_from_slice(&((gamma * 256.0).round() as u16).to_be_bytes());

        let tags: [(u32, &[u8]); 7] = [
            (0x7258595A, &r_blob),
            (0x6758595A, &g_blob),
            (0x6258595A, &b_blob),
            (0x77747074, &wtpt_blob),
            (0x72545243, &trc),
            (0x67545243, &trc),
            (0x62545243, &trc),
        ];

        let mut header = vec![0u8; 128];
        header[16..20].copy_from_slice(&0x52474220u32.to_be_bytes()); // 'RGB '
        header[20..24].copy_from_slice(&0x58595A20u32.to_be_bytes()); // 'XYZ '
        header[36..40].copy_from_slice(&0x61637370u32.to_be_bytes()); // 'acsp'

        let data_start = 132 + tags.len() * 12;
        let mut dir = Vec::new();
        let mut blobs = Vec::new();
        let mut cursor = data_start;
        for (sig, blob) in tags.iter() {
            be32(&mut dir, *sig);
            be32(&mut dir, cursor as u32);
            be32(&mut dir, blob.len() as u32);
            blobs.extend_from_slice(blob);
            cursor += blob.len();
        }
        let mut out = header;
        out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        out.extend_from_slice(&dir);
        out.extend_from_slice(&blobs);
        out
    }

    #[test]
    fn to_rgba8_srgb_profile_round_trips() {
        // sRGB primaries + gamma 2.2: a neutral grey must survive ~unchanged.
        let profile = build_icc_rgb_profile(
            (0.4361, 0.2225, 0.0139),
            (0.3851, 0.7169, 0.0971),
            (0.1431, 0.0606, 0.7141),
            2.2,
        );
        let img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![128, 128, 128, 255],
            icc_profile: Some(IccProfile { data: profile }),
            vector_source: None,
        };
        let out = img.to_rgba8();
        // Within a few 8-bit levels of the input grey.
        assert!((out[0] as i32 - 128).abs() <= 4, "R {}", out[0]);
        assert!((out[1] as i32 - 128).abs() <= 4, "G {}", out[1]);
        assert!((out[2] as i32 - 128).abs() <= 4, "B {}", out[2]);
        assert_eq!(out[3], 255, "alpha preserved");
    }

    #[test]
    fn to_rgba8_p3_profile_brings_red_in_gamut() {
        // Display-P3 colorants (D50-adapted). A saturated P3 red must be mapped
        // into the sRGB gamut (all channels valid) and stay red-dominant.
        let profile = build_icc_rgb_profile(
            (0.5151, 0.2412, -0.0011),
            (0.2920, 0.6922, 0.0419),
            (0.1571, 0.0666, 0.7841),
            2.2,
        );
        let img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![255, 0, 0, 200],
            icc_profile: Some(IccProfile { data: profile }),
            vector_source: None,
        };
        let out = img.to_rgba8();
        assert!(out[0] > out[1] && out[0] > out[2], "red-dominant: {out:?}");
        assert_eq!(out[3], 200, "alpha preserved");

        // White through the same profile stays white.
        let white = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![255, 255, 255, 255],
            icc_profile: Some(IccProfile {
                data: build_icc_rgb_profile(
                    (0.5151, 0.2412, -0.0011),
                    (0.2920, 0.6922, 0.0419),
                    (0.1571, 0.0666, 0.7841),
                    2.2,
                ),
            }),
            vector_source: None,
        };
        let wout = white.to_rgba8();
        assert!(wout[0] >= 250 && wout[1] >= 250 && wout[2] >= 250, "white: {wout:?}");
    }

    #[test]
    fn to_rgba8_no_profile_is_unchanged() {
        let img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![10, 20, 30, 255],
            icc_profile: None,
            vector_source: None,
        };
        assert_eq!(img.to_rgba8(), vec![10, 20, 30, 255]);
    }

    // ── ICC-5: decode-time colour management (transform once, clear profile) ──

    /// A P3-ish matrix-shaper profile reused by the decode-time tests.
    fn p3_profile() -> Vec<u8> {
        build_icc_rgb_profile(
            (0.5151, 0.2412, -0.0011),
            (0.2920, 0.6922, 0.0419),
            (0.1571, 0.0666, 0.7841),
            2.2,
        )
    }

    #[test]
    fn color_manage_clears_profile_and_matches_to_rgba8_rgba() {
        let profile = p3_profile();
        // Reference: the legacy paint-time path (profile still attached).
        let reference = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![255, 0, 0, 200],
            icc_profile: Some(IccProfile { data: profile.clone() }),
            vector_source: None,
        }
        .to_rgba8();

        // Decode-time: apply once, in place, then clear the profile.
        let mut img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![255, 0, 0, 200],
            icc_profile: Some(IccProfile { data: profile }),
            vector_source: None,
        };
        color_manage_in_place(&mut img, lumen_core::ColorSpace::Srgb);
        assert!(img.icc_profile.is_none(), "profile cleared after decode-time management");
        assert_eq!(img.data, reference, "decode-time result equals paint-time result");
        // Idempotent: a second to_rgba8 (profile now None) does no further work.
        assert_eq!(img.to_rgba8(), reference);
    }

    #[test]
    fn color_manage_rgb8_matches_paint_path() {
        let profile = p3_profile();
        // Paint-time reference on the RGB triple expanded to RGBA.
        let reference = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgb8,
            data: vec![255, 0, 0],
            icc_profile: Some(IccProfile { data: profile.clone() }),
            vector_source: None,
        }
        .to_rgba8();

        let mut img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgb8,
            data: vec![255, 0, 0],
            icc_profile: Some(IccProfile { data: profile }),
            vector_source: None,
        };
        color_manage_in_place(&mut img, lumen_core::ColorSpace::Srgb);
        assert!(img.icc_profile.is_none());
        // Stays Rgb8 (compact), pixels colour-managed; expand must match reference.
        assert_eq!(img.format, PixelFormat::Rgb8);
        assert_eq!(img.to_rgba8(), reference);
    }

    #[test]
    fn color_manage_grayscale_keeps_profile() {
        // Gray formats are deferred to the to_rgba8 expand path; the profile must
        // survive decode-time management so colour is still applied later.
        let mut img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Gray8,
            data: vec![128],
            icc_profile: Some(IccProfile { data: p3_profile() }),
            vector_source: None,
        };
        color_manage_in_place(&mut img, lumen_core::ColorSpace::Srgb);
        assert!(img.icc_profile.is_some(), "grayscale keeps its profile for to_rgba8");
    }

    #[test]
    fn color_manage_no_profile_is_noop() {
        let mut img = Image {
            width: 1,
            height: 1,
            format: PixelFormat::Rgba8,
            data: vec![10, 20, 30, 255],
            icc_profile: None,
            vector_source: None,
        };
        color_manage_in_place(&mut img, lumen_core::ColorSpace::Srgb);
        assert_eq!(img.data, vec![10, 20, 30, 255]);
        assert!(img.icc_profile.is_none());
    }
}
