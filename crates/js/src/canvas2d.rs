//! HTML Canvas 2D JS bindings (HTML Living Standard §4.12.4).
//!
//! Wires `canvas.getContext('2d')` to the CPU-rasterized [`lumen_canvas::Context2D`].
//! Drawing operations: `fillRect`, `clearRect`, `strokeRect`, `beginPath`,
//! `moveTo`, `lineTo`, `closePath`, `arc`, `ellipse`, `arcTo`, `rect`,
//! `bezierCurveTo`, `quadraticCurveTo`, `fill`, `stroke`, `save`, `restore`.
//! Transforms: `translate`, `rotate`, `scale`, `transform`, `setTransform`, `resetTransform`.
//! Properties: `fillStyle`, `strokeStyle`, `lineWidth`, `globalAlpha`,
//! `globalCompositeOperation`, `lineCap`, `lineJoin`, `miterLimit`.
//! Phase 5: `Path2D` object bindings — `_lumen_canvas2d_path2d_*` native functions;
//! fill/stroke/clip with Path2D; `isPointInPath` with Path2D.
//!
//! Each `<canvas>` is keyed by its DOM node index (`__nid__` on the JS side,
//! `LayoutBox::node.index()` on the layout side). The display list emits a
//! `DrawImage` with `src = "canvas:{nid}"`; the shell uploads the dirty pixel
//! buffer to the renderer under the same key.
//!
//! After any draw operation the canvas is marked "dirty". The shell drains
//! dirty buffers via [`flush_dirty`] each frame and uploads them to the GPU.

use std::cell::RefCell;
#[cfg(feature = "v8-backend")]
use std::cell::Cell;
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(feature = "v8-backend")]
use std::sync::atomic::Ordering;
use std::collections::HashMap;
#[cfg(feature = "v8-backend")]
use std::collections::HashSet;

#[cfg(feature = "v8-backend")]
use crate::img_bitmap_store;

use lumen_canvas::Context2D;
use lumen_core::{FontProvider as _, FontStyle};
// The rest of `lumen_canvas`'s paint model (gradients/patterns/paths/composite
// ops/text color) is reachable only from `install_canvas2d_bindings_v8` — the
// rquickjs installer that used to reach it too was removed in S12b-B30.
#[cfg(feature = "v8-backend")]
use lumen_canvas::{
    CanvasColor, CanvasGradient, CanvasNoiseGenerator, CanvasPattern, Path2dData, PaintSource,
    RepeatMode, CompositeOperation, LineCap, LineJoin,
};

thread_local! {
    /// Per-thread registry of live 2D contexts, keyed by DOM node index.
    static CANVASES: RefCell<HashMap<u32, Context2D>> = RefCell::new(HashMap::new());
    /// Node indices whose pixel buffer changed since the last [`flush_dirty`].
    static DIRTY: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// In-flight gradients awaiting `setFillStyle`/`setStrokeStyle`, keyed by
    /// object ID. `pub(crate)`: shared with [`crate::offscreen_canvas`], whose
    /// `createLinearGradient`/etc natives insert into the same table rather
    /// than keeping a second one — a `CanvasGradient` is plain data, not tied
    /// to either registry's canvas keying scheme (BUG-456).
    #[cfg(feature = "v8-backend")]
    pub(crate) static GRADIENTS: RefCell<HashMap<u32, CanvasGradient>> = RefCell::new(HashMap::new());
    /// In-flight patterns, keyed by object ID. `pub(crate)` — see [`GRADIENTS`].
    #[cfg(feature = "v8-backend")]
    pub(crate) static PATTERNS: RefCell<HashMap<u32, CanvasPattern>> = RefCell::new(HashMap::new());
    /// Auto-increment for gradient/pattern object IDs.
    #[cfg(feature = "v8-backend")]
    static NEXT_PAINT_ID: Cell<u32> = const { Cell::new(1) };
    /// Live `Path2D` objects, keyed by Path2D instance ID.
    #[cfg(feature = "v8-backend")]
    static PATHS: RefCell<HashMap<u32, Path2dData>> = RefCell::new(HashMap::new());
    /// Auto-increment for Path2D object IDs.
    #[cfg(feature = "v8-backend")]
    static NEXT_PATH_ID: Cell<u32> = const { Cell::new(1) };
    /// DOM canvas node indices whose control has been transferred to an OffscreenCanvas.
    ///
    /// Once transferred, `getContext()` returns null for these nids (HTML LS §4.12.14).
    #[cfg(feature = "v8-backend")]
    static TRANSFERRED: RefCell<HashSet<u32>> = RefCell::new(HashSet::new());
}

/// A copy of the live `Path2D` registered under `id` (the OffscreenCanvas context draws the
/// same objects the element contexts do).
#[cfg(feature = "v8-backend")]
pub(crate) fn path2d_snapshot(id: u32) -> Option<Path2dData> {
    PATHS.with(|p| p.borrow().get(&id).cloned())
}

/// The canvas-noise seed of a document of `origin`: «profile secret + eTLD+1»
/// (see [`crate::noise_key`]), `None` for a site exempt from noise. Stable
/// across restarts of one profile, different between sites and between
/// profiles. Shared with [`crate::offscreen_canvas`], which has no document
/// origin of its own to derive a seed from.
#[cfg(feature = "v8-backend")]
pub(crate) fn document_noise_seed(origin: &str) -> Option<u64> {
    crate::noise_key::noise_key(origin)
}

/// Whether newly-created canvases should have fingerprint noise armed
/// (BUG-1024/BUG-454-adjacent: without a profile secret the seed mixes
/// wall-clock time with the process ID, so it differs on every browser
/// launch, and `getImageData()` cannot be bit-exact across two separate runs
/// of the same page. WPT canvas conformance (`html/canvas`, `canvas-tests.js`'s
/// `_assertPixel`) requires exactly that, so `LUMEN_DISABLE_CANVAS_NOISE` (any value, checked once —
/// canvas construction is not hot enough to need caching beyond that) turns
/// noise off for the life of the process; unset in every normal browsing
/// session, so this changes nothing there. `docs/how-to-work/automation.md` §Flags.
#[cfg(feature = "v8-backend")]
pub(crate) fn canvas_noise_enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("LUMEN_DISABLE_CANVAS_NOISE").is_none())
}

/// Allocate a new unique object ID for a gradient or pattern.
/// `pub(crate)`: shared with [`crate::offscreen_canvas`] — see [`GRADIENTS`].
#[cfg(feature = "v8-backend")]
pub(crate) fn next_paint_id() -> u32 {
    NEXT_PAINT_ID.with(|c| {
        let id = c.get();
        c.set(id.wrapping_add(1).max(1));
        id
    })
}

/// Allocate a new unique object ID for a `Path2D`.
#[cfg(feature = "v8-backend")]
fn next_path_id() -> u32 {
    NEXT_PATH_ID.with(|c| {
        let id = c.get();
        c.set(id.wrapping_add(1).max(1));
        id
    })
}

/// Decode a hex string (`"ff00aa"`) into bytes. Silently ignores odd-length or bad chars.
/// `pub(crate)`: shared with [`crate::offscreen_canvas`]'s `putImageData` native.
#[cfg(feature = "v8-backend")]
pub(crate) fn decode_hex(s: &str) -> Vec<u8> {
    let s = s.trim_start_matches("0x");
    let n = s.len() / 2;
    let mut out = Vec::with_capacity(n);
    let bytes = s.as_bytes();
    for i in 0..n {
        let hi = hex_nibble(bytes[i * 2]);
        let lo = hex_nibble(bytes[i * 2 + 1]);
        out.push((hi << 4) | lo);
    }
    out
}

#[cfg(feature = "v8-backend")]
fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => 0,
    }
}

/// Maximum canvas dimension in CSS pixels. Clamps hostile/oversized buffers.
const MAX_CANVAS_DIM: u32 = 4096;

// ── Canvas text rendering helpers (Phase 4) ───────────────────────────────────

/// Bundled Inter font for canvas text operations.
const BUNDLED_FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-Regular.ttf");

/// Parse pixel size from a CSS font string, e.g. `"bold 16px sans-serif"` → 16.0.
///
/// Iterates space-separated tokens and takes the first one ending in `"px"`.
/// Falls back to the Canvas 2D spec default (10 px) if no token matches.
///
/// `pub(crate)`: shared with [`crate::offscreen_canvas`], whose 2D context is
/// its own independent registry (`OFFSCREEN_CANVASES`, keyed by `canvas_id`
/// rather than DOM `nid`) but measures text with the same bundled font and the
/// same font-string grammar — duplicating this parser would drift the two
/// contexts' `measureText` results apart for no reason (BUG-456).
pub(crate) fn parse_canvas_font_size(font: &str) -> f32 {
    for part in font.split_ascii_whitespace() {
        if let Some(px) = part.strip_suffix("px")
            && let Ok(v) = px.parse::<f32>()
        {
            return v.max(1.0);
        }
    }
    10.0
}

/// Part of a canvas font string after the `<size>` token — the family list.
/// CSS font grammar puts style/variant/weight before the size (`bold 16px/1.5
/// Arial, sans-serif`), so families are everything past the first `Npx` token
/// (an optional `/line-height` may trail it).
fn canvas_family_list(font_str: &str) -> &str {
    let bytes = font_str.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'p' && bytes[i + 1] == b'x' {
            let mut s = i;
            while s > 0 && !bytes[s - 1].is_ascii_whitespace() {
                s -= 1;
            }
            let tok = &font_str[s..i];
            let numeric = !tok.is_empty()
                && tok.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))
                && tok.bytes().any(|b| b.is_ascii_digit());
            if numeric {
                let mut e = i + 2;
                if e < bytes.len() && bytes[e] == b'/' {
                    e += 1;
                    while e < bytes.len() && (bytes[e].is_ascii_digit() || bytes[e] == b'.') {
                        e += 1;
                    }
                }
                while e < bytes.len() && bytes[e].is_ascii_whitespace() {
                    e += 1;
                }
                return &font_str[e..];
            }
        }
        i += 1;
    }
    font_str
}

/// `(weight, style)` requested by a canvas font string — `bold`/`700`,
/// `italic`/`oblique` keywords and numeric weights.
fn canvas_font_weight_style(font_str: &str) -> (u16, FontStyle) {
    let lower = font_str.to_ascii_lowercase();
    let (mut weight, mut italic, mut oblique) = (400u16, false, false);
    for tok in lower.split(|c: char| c.is_whitespace() || c == '/') {
        match tok {
            "bold" | "bolder" => weight = weight.max(700),
            "lighter" => weight = weight.saturating_sub(300).max(100),
            "italic" => italic = true,
            "oblique" => oblique = true,
            _ => {
                if let Ok(w) = tok.parse::<u16>()
                    && (100..=900).contains(&w)
                {
                    weight = w;
                }
            }
        }
    }
    let style = if italic {
        FontStyle::Italic
    } else if oblique {
        FontStyle::Oblique
    } else {
        FontStyle::Normal
    };
    (weight, style)
}

/// Resolve one family name to a face record — generic families go through the
/// platform candidate list (`sans-serif` → Arial on Windows), named families
/// through a direct lookup.
fn pick_canvas_face(
    family: &str,
    weight: u16,
    style: FontStyle,
) -> Option<lumen_core::FaceRecord> {
    let idx = lumen_font::shared_system_index();
    const GENERIC: [&str; 13] = [
        "serif", "sans-serif", "monospace", "cursive", "fantasy", "system-ui",
        "ui-serif", "ui-sans-serif", "ui-monospace", "ui-rounded", "math",
        "emoji", "fangsong",
    ];
    if GENERIC.contains(&family.to_ascii_lowercase().as_str()) {
        idx.pick_generic_face(family, weight, style, lumen_core::NORMAL_STRETCH_PERCENT)
            .or_else(|| idx.pick_face(family, weight, style, lumen_core::NORMAL_STRETCH_PERCENT))
    } else {
        idx.pick_face(family, weight, style, lumen_core::NORMAL_STRETCH_PERCENT)
    }
}

/// Font bytes for a canvas font string, resolved through the system font stack
/// the way Chrome does (`ctx.font = "16px Arial"` measures Arial, not the
/// bundled fallback). Cached per font string; misses fall back to bundled
/// Inter, which is also the answer for an empty font string.
fn canvas_font_data(font_str: &str) -> Arc<[u8]> {
    static CACHE: OnceLock<Mutex<HashMap<String, Arc<[u8]>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(font_str) {
        return hit.clone();
    }
    let effective = if font_str.trim().is_empty() {
        "10px sans-serif"
    } else {
        font_str
    };
    let (weight, style) = canvas_font_weight_style(effective);
    let mut data: Option<Arc<[u8]>> = None;
    for family in canvas_family_list(effective).split(',') {
        let family = family
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim();
        if family.is_empty() {
            continue;
        }
        if let Some(rec) = pick_canvas_face(family, weight, style)
            && let Ok(bytes) = std::fs::read(&rec.path)
        {
            data = Some(Arc::from(bytes));
            break;
        }
    }
    let data = data.unwrap_or_else(|| Arc::from(BUNDLED_FONT));
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(font_str.to_string(), data.clone());
    data
}

/// Measure total advance width of `text` in pixels using the bundled Inter font at `pixel_size`.
///
/// Returns a fallback estimate (0.55 × pixel_size per char) when font parsing fails.
///
/// `pub(crate)`: shared with [`crate::offscreen_canvas`] — see
/// [`parse_canvas_font_size`].
#[cfg_attr(not(test), allow(dead_code))] // production callers use `measure_text_width_for`
pub(crate) fn measure_text_width(text: &str, pixel_size: f32) -> f64 {
    measure_text_width_for("", text, pixel_size)
}

/// [`measure_text_width`] with an explicit canvas font string — the family
/// list resolves through the system font stack like Chrome's canvas.
pub(crate) fn measure_text_width_for(font_str: &str, text: &str, pixel_size: f32) -> f64 {
    let data = canvas_font_data(font_str);
    let Ok(font) = lumen_font::Font::parse(&data) else {
        return text.chars().count() as f64 * f64::from(pixel_size) * 0.55;
    };
    let Ok(head) = font.head() else {
        return text.chars().count() as f64 * f64::from(pixel_size) * 0.55;
    };
    let Ok(cmap) = font.cmap() else {
        return text.chars().count() as f64 * f64::from(pixel_size) * 0.55;
    };
    let Ok(hmtx) = font.hmtx() else {
        return text.chars().count() as f64 * f64::from(pixel_size) * 0.55;
    };
    let advance_scale = f64::from(pixel_size) / f64::from(head.units_per_em);
    text.chars()
        .map(|ch| {
            let gid = cmap.glyph_index(ch as u32).unwrap_or(0);
            f64::from(hmtx.advance_width(gid).unwrap_or(0)) * advance_scale
        })
        .sum()
}

/// Vertical position of the line named by `text_baseline`, in pixels above the
/// alphabetic baseline. Mirrors `render_text_to_canvas`'s own baseline table —
/// the metrics a page reads must describe the text the rasterizer draws.
fn baseline_offset_px(text_baseline: &str, ascent_px: f32, pixel_size: f32) -> f32 {
    match text_baseline {
        "top" => ascent_px,
        "hanging" => ascent_px * 0.85,
        "middle" => ascent_px - pixel_size * 0.5,
        "ideographic" | "bottom" => ascent_px - pixel_size,
        _ => 0.0, // "alphabetic" — the baseline itself
    }
}

/// The twelve `TextMetrics` attributes of `text` under the context's current
/// font, `textAlign` and `textBaseline` (canvas §4.12.5.1.13), in IDL order:
/// width, actualBoundingBox{Left,Right,Ascent,Descent},
/// fontBoundingBox{Ascent,Descent}, emHeight{Ascent,Descent},
/// hanging/alphabetic/ideographic baseline.
///
/// BUG-449: the shim used to report three of these and derive them from the
/// font size alone. Horizontal extents come from the real glyph bounding boxes,
/// vertical ones from `hhea`; every value is relative to the alignment point and
/// to the `textBaseline` line, as the spec measures them.
#[cfg(feature = "v8-backend")]
fn text_metrics(nid: u32, text: &str) -> Vec<f64> {
    let (font_str, text_align, text_baseline) = CANVASES.with(|c| {
        c.borrow()
            .get(&nid)
            .map(|ctx| (ctx.font.clone(), ctx.text_align.clone(), ctx.text_baseline.clone()))
            .unwrap_or_default()
    });
    text_metrics_for(&font_str, &text_align, &text_baseline, text)
}

/// Core of [`text_metrics`], decoupled from the DOM `nid`-keyed [`CANVASES`]
/// registry: takes the three state strings directly rather than looking them
/// up, so [`crate::offscreen_canvas`] (its own `canvas_id`-keyed registry) can
/// call it without duplicating the glyph-box math (BUG-456).
#[cfg(feature = "v8-backend")]
pub(crate) fn text_metrics_for(
    font_str: &str,
    text_align: &str,
    text_baseline: &str,
    text: &str,
) -> Vec<f64> {
    let pixel_size = parse_canvas_font_size(font_str);
    let width = measure_text_width_for(font_str, text, pixel_size);

    let font_data = canvas_font_data(font_str);
    let parsed = lumen_font::Font::parse(&font_data).ok();
    let tables = parsed.as_ref().and_then(|f| {
        match (f.head(), f.hhea(), f.cmap(), f.hmtx()) {
            (Ok(head), Ok(hhea), Ok(cmap), Ok(hmtx)) => Some((f, head, hhea, cmap, hmtx)),
            _ => None,
        }
    });
    let Some((font, head, hhea, cmap, hmtx)) = tables else {
        // No font: report the advance width and leave every box empty rather
        // than invent a shape for glyphs nothing could measure.
        return vec![width, 0.0, width, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    };
    let upem = f32::from(head.units_per_em).max(1.0);
    let scale = pixel_size / upem;
    let font_ascent = f32::from(hhea.ascent) * scale;
    let font_descent = f32::from(hhea.descent) * scale; // negative, y-up
    let baseline = baseline_offset_px(text_baseline, font_ascent, pixel_size);

    // Ink box of the whole run, in y-up pixels around the alphabetic baseline.
    let mut pen = 0.0f32;
    let (mut x_min, mut x_max, mut y_min, mut y_max) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for ch in text.chars() {
        let gid = cmap.glyph_index(ch as u32).unwrap_or(0);
        if let Ok(Some(glyph)) = font.glyph_resolved(gid)
            && !glyph.bbox.is_inverted()
            && (glyph.bbox.x_min != glyph.bbox.x_max || glyph.bbox.y_min != glyph.bbox.y_max)
        {
            // A blank glyph (a space) carries a degenerate box and contributes
            // nothing to the ink extents, only to the advance below.
            let bb = glyph.bbox;
            x_min = x_min.min(pen + f32::from(bb.x_min) * scale);
            x_max = x_max.max(pen + f32::from(bb.x_max) * scale);
            y_min = y_min.min(f32::from(bb.y_min) * scale);
            y_max = y_max.max(f32::from(bb.y_max) * scale);
        }
        pen += f32::from(hmtx.advance_width(gid).unwrap_or(0)) * scale;
    }
    if x_min > x_max {
        // Empty string, or a run of glyphs with no outline at all (a space).
        x_min = 0.0;
        x_max = 0.0;
        y_min = 0.0;
        y_max = 0.0;
    }
    // The horizontal extents are measured from the alignment point, which is
    // where the text is anchored — not from the pen start.
    let anchor = match text_align {
        "center" => width as f32 * 0.5,
        "right" | "end" => width as f32,
        _ => 0.0,
    };
    // Em square: its top sits at the ascent's share of the em, so that the box
    // spans exactly one em however the font splits ascent and descent.
    let em_top = pixel_size * (font_ascent / (font_ascent - font_descent).max(f32::EPSILON));
    let em_bottom = em_top - pixel_size;
    vec![
        width,
        f64::from(anchor - x_min),
        f64::from(x_max - anchor),
        f64::from(y_max - baseline),
        f64::from(baseline - y_min),
        f64::from(font_ascent - baseline),
        f64::from(baseline - font_descent),
        f64::from(em_top - baseline),
        f64::from(baseline - em_bottom),
        f64::from(font_ascent * 0.8 - baseline),
        f64::from(-baseline),
        f64::from(font_descent - baseline),
    ]
}

/// Render `text` at canvas position `(x, y)` with the given fill `color`.
///
/// `x` is the pen start; `y` is adjusted by `text_align` / `text_baseline` before use.
/// The baseline model matches HTML Canvas 2D §4.12.4: for the default `"alphabetic"` baseline,
/// `y` IS the baseline position (not the top of the glyph).
#[cfg(feature = "v8-backend")]
fn render_text_to_canvas(nid: u32, text: &str, x: f32, y: f32, color: CanvasColor) {
    with_canvas(nid, |ctx| render_text_glyphs_for(ctx, text, x, y, color));
}

/// Core of [`render_text_to_canvas`], operating directly on a `Context2D`
/// (its `font`/`text_align`/`text_baseline` fields) instead of looking them up
/// by DOM `nid` in [`CANVASES`] — shared with [`crate::offscreen_canvas`],
/// whose contexts live in a different registry keyed by `canvas_id` (BUG-456).
#[cfg(feature = "v8-backend")]
pub(crate) fn render_text_glyphs_for(ctx: &mut Context2D, text: &str, x: f32, y: f32, color: CanvasColor) {
    if text.is_empty() {
        return;
    }
    let font_data = canvas_font_data(&ctx.font);
    let Ok(font) = lumen_font::Font::parse(&font_data) else { return };
    let (Ok(head), Ok(hhea), Ok(cmap), Ok(hmtx)) = (
        font.head(), font.hhea(), font.cmap(), font.hmtx(),
    ) else { return };

    let font_str = ctx.font.clone();
    let text_align = ctx.text_align.clone();
    let text_baseline = ctx.text_baseline.clone();

    let pixel_size = parse_canvas_font_size(&font_str);
    let units_per_em = head.units_per_em;
    let advance_scale = pixel_size / f32::from(units_per_em);
    let ascent_px = f32::from(hhea.ascent) / f32::from(units_per_em) * pixel_size;

    // Compute start_x accounting for textAlign (HTML Canvas 2D §4.12.4).
    let text_w = measure_text_width_for(&font_str, text, pixel_size) as f32;
    let start_x = match text_align.as_str() {
        "center" => x - text_w * 0.5,
        "right" | "end" => x - text_w,
        _ => x,  // "left" | "start" (default)
    };

    // Compute baseline_y from textBaseline.
    let baseline_y = match text_baseline.as_str() {
        "top"      => y + ascent_px,
        "hanging"  => y + ascent_px * 0.85,
        "middle"   => y + ascent_px - pixel_size * 0.5,
        "ideographic" | "bottom" => y + ascent_px - pixel_size,
        _          => y,  // "alphabetic" (default) — y IS the baseline
    };

    let rasterizer = lumen_font::Rasterizer::new(pixel_size, units_per_em);
    // Collect (x_offset, baseline_y, w, h, pixels, color) for every glyph.
    let mut glyph_bufs: Vec<(f32, f32, u32, u32, Vec<u8>, CanvasColor)> = Vec::new();
    let mut cursor_x = start_x;
    for ch in text.chars() {
        let gid = cmap.glyph_index(ch as u32).unwrap_or(0);
        if let Ok(Some(glyph)) = font.glyph_resolved(gid)
            && let Some(bm) = rasterizer.rasterize(&glyph)
        {
            glyph_bufs.push((
                cursor_x + bm.left,
                baseline_y - bm.top,
                bm.width,
                bm.height,
                bm.pixels,
                color,
            ));
        }
        let adv = f32::from(hmtx.advance_width(gid).unwrap_or(0));
        cursor_x += adv * advance_scale;
    }

    if glyph_bufs.is_empty() {
        return;
    }
    // Build slice references and call into the canvas (separate borrow from above).
    #[allow(clippy::type_complexity)]
    let glyphs: Vec<(f32, f32, u32, u32, &[u8], CanvasColor)> = glyph_bufs
        .iter()
        .map(|(gx, gy, gw, gh, px, c)| (*gx, *gy, *gw, *gh, px.as_slice(), *c))
        .collect();
    ctx.fill_text_glyphs(&glyphs);
}

/// Run `f` against the context for `nid`, returning `R::default()` if absent.
#[cfg(feature = "v8-backend")]
fn with_canvas<F, R>(nid: u32, f: F) -> R
where
    F: FnOnce(&mut Context2D) -> R,
    R: Default,
{
    CANVASES.with(|c| {
        if let Ok(mut map) = c.try_borrow_mut()
            && let Some(ctx) = map.get_mut(&nid)
        {
            return f(ctx);
        }
        R::default()
    })
}

/// Mark `nid`'s pixel buffer as changed so the shell re-uploads it.
fn mark_dirty(nid: u32) {
    DIRTY.with(|d| {
        if let Ok(mut v) = d.try_borrow_mut()
            && !v.contains(&nid)
        {
            v.push(nid);
        }
    });
}

/// BUG-1798: rasterize the laid-out subtree of the node `nid` (pre-order first
/// box — a block-in-inline split would own several; the first is the main one)
/// and blend it into the canvas at `(dx, dy)` in its border-box size.
#[cfg(feature = "v8-backend")]
fn render_element_image(
    dst_nid: u32,
    root: &lumen_layout::LayoutBox,
    nid: u32,
    dx: f64,
    dy: f64,
) {
    let Some(b) = find_layout_box(root, nid) else { return };
    let rect = b.rect;
    let w = rect.width.ceil() as u32;
    let h = rect.height.ceil() as u32;
    if w == 0 || h == 0 {
        return;
    }
    // Rebase the subtree to the image origin: every command carries page
    // coordinates; the element's border-box origin becomes (0, 0). `translated`
    // conjugates nested transforms, and commands past the border box (ink
    // overflow the surface crops) keep their relative geometry.
    //
    // The ORDERED builder trio, over a synthetic root: the plain walk emits
    // mask/backdrop layer ops in an order the CPU rasterizer's backdrop
    // machinery resolves against the wrong layer, and `StackingTree::build`
    // never evaluates the root's own triggers — the drawn element carries them
    // itself (opacity/mask/backdrop-filter on the element = no-ops without the
    // wrapper). Same emission path the shell renders pages with.
    let wrapper = lumen_layout::LayoutBox::synthetic_paint_root(b);
    let tree = lumen_layout::StackingTree::build(&wrapper);
    let order = lumen_layout::PaintOrder::from_tree(&tree);
    let mut dl = lumen_paint::build_display_list_ordered(&wrapper, &tree, &order).0;
    for cmd in &mut dl {
        *cmd = cmd.translated(-rect.x, -rect.y);
    }
    // Decoded `<img>` bitmaps live on the shell side; without them an inline
    // raster draws its placeholder (`shortcut`, upgrade when a subtree with
    // raster images needs the element image).
    let Ok(img) = lumen_paint::cpu_raster::rasterize_cpu_element_image(w, h, &dl, &[])
    else {
        return;
    };
    with_canvas(dst_nid, |c| {
        c.draw_image_cropped(
            &img.data,
            img.width,
            img.height,
            0.0,
            0.0,
            img.width as f32,
            img.height as f32,
            dx as f32,
            dy as f32,
            img.width as f32,
            img.height as f32,
        );
        c.taint();
    });
    mark_dirty(dst_nid);
}

/// Pre-order first box whose node is `nid`.
#[cfg(feature = "v8-backend")]
fn find_layout_box(
    b: &lumen_layout::LayoutBox,
    nid: u32,
) -> Option<&lumen_layout::LayoutBox> {
    if b.node.raw() == nid {
        return Some(b);
    }
    b.children.iter().find_map(|c| find_layout_box(c, nid))
}

/// Present a WebGPU-rendered RGBA8 frame into the `<canvas>` `nid`'s CPU buffer.
///
/// Used by the WebGPU canvas-present path (`getContext('webgpu')` → render → `queue.submit`):
/// `lumen_paint::webgpu_compute::texture_read_rgba` reads the rendered texture back to dense
/// top-left-origin RGBA8, and this writes it into the same `Context2D` buffer the shell uploads
/// as `canvas:{nid}`. Creates the backing context if absent and resizes it to match the frame,
/// then marks the canvas dirty so `flush_dirty` re-uploads it next frame.
pub fn present_rgba(nid: u32, width: u32, height: u32, rgba: &[u8]) {
    let w = width.clamp(1, MAX_CANVAS_DIM);
    let h = height.clamp(1, MAX_CANVAS_DIM);
    CANVASES.with(|c| {
        if let Ok(mut map) = c.try_borrow_mut() {
            let ctx = map.entry(nid).or_insert_with(|| Context2D::new(w, h));
            if ctx.width() != w || ctx.height() != h {
                ctx.resize(w, h);
            }
            ctx.put_image_data(rgba, w, h, 0, 0);
        }
    });
    mark_dirty(nid);
}

/// Drain dirty canvases and return their current RGBA buffers.
///
/// Each tuple is `(node_index, width, height, rgba_pixels)` where `rgba_pixels`
/// is row-major RGBA8 (top-left origin). The shell uploads each as
/// `Renderer::register_image("canvas:{nid}", ...)` and requests a repaint.
///
/// Called from `QuickJsRuntime::flush_canvas_updates` once per frame.
pub fn flush_dirty() -> Vec<(u32, u32, u32, Vec<u8>)> {
    let dirty: Vec<u32> = DIRTY.with(|d| {
        d.try_borrow_mut()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    });
    if dirty.is_empty() {
        return Vec::new();
    }
    CANVASES.with(|c| {
        let Ok(map) = c.try_borrow() else {
            return Vec::new();
        };
        dirty
            .into_iter()
            .filter_map(|nid| {
                map.get(&nid)
                    .map(|ctx| (nid, ctx.width(), ctx.height(), ctx.pixels().to_vec()))
            })
            .collect()
    })
}

/// Native for `ImageBitmapRenderingContext.transferFromImageBitmap`. See its
/// native registration in [`install_canvas2d_bindings_v8`] for the contract.
#[cfg(feature = "v8-backend")]
fn bitmaprenderer_transfer_native(nid: u32, canvas_id: u32) -> bool {
    match crate::offscreen_canvas::take_offscreen_pixels(canvas_id) {
        Some((w, h, pixels)) => {
            present_rgba(nid, w, h, &pixels);
            true
        }
        None => false,
    }
}

/// Registers Canvas 2D natives on `rt` (Ph3 V8 migration S8; the rquickjs
/// `install_canvas2d_bindings` this ported from was removed in S12b-B30). All state
/// (`CANVASES`, `DIRTY`, `GRADIENTS`, `PATTERNS`, `PATHS`, `TRANSFERRED`) is
/// module-level `thread_local!`, keyed by DOM node index / auto-increment
/// object ID — not a `V8JsRuntime` field — so this needs no new runtime
/// plumbing, same pattern as `video_bindings_v8`/`audio_element_v8`. The
/// `getContext('2d')` JS shim already lives in `dom.rs::WEB_API_SHIM`, shared
/// by both engines, so this only registers the `_lumen_canvas2d_*`/
/// `_lumen_canvas_*` natives.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_canvas2d_bindings_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
    origin: &str,
    // BUG-1798: same-tick flush + embedded layout tree for `drawElementImage`
    // (see the native below). `None` in unit tests keeps the old stub behavior.
    flush: Option<crate::v8_runtime::style_flush::FlushHandles>,
    hit_test_tree: Option<Arc<Mutex<Option<Arc<lumen_layout::LayoutBox>>>>>,
) -> lumen_core::JsResult<()> {
    use crate::v8_compat::{
        into_v8_fn1, into_v8_fn2, into_v8_fn3, into_v8_fn4, into_v8_fn5, into_v8_fn6,
        into_v8_fn7,
    };

    // BUG-454: computed once here and moved into the closure by value, NOT read
    // from a thread-local at call time — `install_canvas2d_bindings_v8` and the
    // registered native run on different OS threads in this V8 compat layer (the
    // installer runs wherever `install_dom` was dispatched from; the actual
    // native call, like every `_lumen_*` invocation, runs on the isolate's own
    // dedicated thread), so a `thread_local!` set here would be read back as its
    // default on that other thread. `offscreen_canvas.rs`'s `_lumen_offscreen_canvas_new`
    // already used this shape; a `NOISE_SEED` thread-local variant of this that
    // set-here-read-there was measured to silently seed every canvas with 0.
    let noise_seed = document_noise_seed(origin);

    rt.register_native(
        "_lumen_canvas2d_create",
        into_v8_fn3(move |nid: u32, w: u32, h: u32| {
            let w = w.clamp(1, MAX_CANVAS_DIM);
            let h = h.clamp(1, MAX_CANVAS_DIM);
            CANVASES.with(|c| {
                if let Ok(mut map) = c.try_borrow_mut() {
                    map.entry(nid).or_insert_with(|| {
                        let mut ctx = Context2D::new(w, h);
                        if let Some(seed) = noise_seed.filter(|_| canvas_noise_enabled()) {
                            ctx.set_noise_generator(CanvasNoiseGenerator::new(seed));
                        }
                        ctx
                    });
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_resize",
        into_v8_fn3(|nid: u32, w: u32, h: u32| {
            let w = w.clamp(1, MAX_CANVAS_DIM);
            let h = h.clamp(1, MAX_CANVAS_DIM);
            with_canvas(nid, |c| c.resize(w, h));
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_scale_resize",
        into_v8_fn3(|nid: u32, w: u32, h: u32| {
            let w = w.clamp(1, MAX_CANVAS_DIM);
            let h = h.clamp(1, MAX_CANVAS_DIM);
            with_canvas(nid, |c| c.scale_resize(w, h));
            mark_dirty(nid);
        }),
    )?;

    // ── Rectangles ──────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_fill_rect",
        into_v8_fn5(|nid: u32, x: f64, y: f64, w: f64, h: f64| {
            with_canvas(nid, |c| c.fill_rect(x as f32, y as f32, w as f32, h as f32));
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_opaque",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.set_opaque());
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_clear_rect",
        into_v8_fn5(|nid: u32, x: f64, y: f64, w: f64, h: f64| {
            with_canvas(nid, |c| c.clear_rect(x as f32, y as f32, w as f32, h as f32));
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_stroke_rect",
        into_v8_fn5(|nid: u32, x: f64, y: f64, w: f64, h: f64| {
            with_canvas(nid, |c| c.stroke_rect(x as f32, y as f32, w as f32, h as f32));
            mark_dirty(nid);
        }),
    )?;

    // ── Paths ───────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_begin_path",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.begin_path());
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_move_to",
        into_v8_fn3(|nid: u32, x: f64, y: f64| {
            with_canvas(nid, |c| c.move_to(x as f32, y as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_line_to",
        into_v8_fn3(|nid: u32, x: f64, y: f64| {
            with_canvas(nid, |c| c.line_to(x as f32, y as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_close_path",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.close_path());
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_arc",
        into_v8_fn7(|nid: u32, cx: f64, cy: f64, r: f64, sa: f64, ea: f64, ccw: bool| {
            with_canvas(nid, |c| {
                c.arc(cx as f32, cy as f32, r as f32, sa as f32, ea as f32, ccw)
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_fill",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.fill());
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_stroke",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.stroke());
            mark_dirty(nid);
        }),
    )?;

    // ── Style setters ─────────────────────────────────────────────────────────
    // Оба сеттера цвета возвращают КАНОНИЧЕСКУЮ сериализацию принятого
    // значения (HTML LS §4.12.5.1.3) либо `null`, если строка цветом не
    // является. Шим хранит возвращённое, поэтому геттер отдаёт `'#00ff00'`
    // на `'#0F0'`, а невалидная запись не меняет ни атрибут, ни натив
    // (BUG-451).
    rt.register_native(
        "_lumen_canvas2d_set_fill_style",
        into_v8_fn2(|nid: u32, css: String| {
            let color = CanvasColor::from_css_str(&css)?;
            with_canvas(nid, |c| c.fill_style = PaintSource::Color(color));
            Some(color.to_css_string())
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_stroke_style",
        into_v8_fn2(|nid: u32, css: String| {
            let color = CanvasColor::from_css_str(&css)?;
            with_canvas(nid, |c| c.stroke_style = PaintSource::Color(color));
            Some(color.to_css_string())
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_line_width",
        into_v8_fn2(|nid: u32, w: f64| {
            if w.is_finite() && w > 0.0 {
                with_canvas(nid, |c| c.line_width = w as f32);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_global_alpha",
        into_v8_fn2(|nid: u32, a: f64| {
            if a.is_finite() && (0.0..=1.0).contains(&a) {
                with_canvas(nid, |c| c.global_alpha = a as f32);
            }
        }),
    )?;

    // ── State stack ───────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_save",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.save());
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_restore",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.restore());
        }),
    )?;

    // ── Transforms ────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_translate",
        into_v8_fn3(|nid: u32, tx: f64, ty: f64| {
            with_canvas(nid, |c| c.translate(tx as f32, ty as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_rotate",
        into_v8_fn2(|nid: u32, angle: f64| {
            with_canvas(nid, |c| c.rotate(angle as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_scale",
        into_v8_fn3(|nid: u32, sx: f64, sy: f64| {
            with_canvas(nid, |c| c.scale(sx as f32, sy as f32));
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_transform",
        into_v8_fn7(|nid: u32, a: f64, b: f64, c2: f64, d: f64, e: f64, f2: f64| {
            with_canvas(nid, |c| {
                c.transform(a as f32, b as f32, c2 as f32, d as f32, e as f32, f2 as f32);
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_transform",
        into_v8_fn7(|nid: u32, a: f64, b: f64, c2: f64, d: f64, e: f64, f2: f64| {
            with_canvas(nid, |c| {
                c.set_transform(a as f32, b as f32, c2 as f32, d as f32, e as f32, f2 as f32);
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_reset_transform",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.reset_transform());
        }),
    )?;

    // ── Bézier curves and additional path operations ───────────────────────────
    rt.register_native(
        "_lumen_canvas2d_bezier_curve_to",
        into_v8_fn7(|nid: u32, cp1x: f64, cp1y: f64, cp2x: f64, cp2y: f64, x: f64, y: f64| {
            with_canvas(nid, |c| {
                c.bezier_curve_to(
                    cp1x as f32, cp1y as f32,
                    cp2x as f32, cp2y as f32,
                    x as f32, y as f32,
                );
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_quadratic_curve_to",
        into_v8_fn5(|nid: u32, cpx: f64, cpy: f64, x: f64, y: f64| {
            with_canvas(nid, |c| {
                c.quadratic_curve_to(cpx as f32, cpy as f32, x as f32, y as f32);
            });
        }),
    )?;
    // Note: `ellipse` is implemented in the JS shim (dom.rs, shared by both engines).
    rt.register_native(
        "_lumen_canvas2d_arc_to",
        into_v8_fn6(|nid: u32, x1: f64, y1: f64, x2: f64, y2: f64, r: f64| {
            with_canvas(nid, |c| {
                c.arc_to(x1 as f32, y1 as f32, x2 as f32, y2 as f32, r as f32);
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_rect",
        into_v8_fn5(|nid: u32, x: f64, y: f64, w: f64, h: f64| {
            with_canvas(nid, |c| c.rect(x as f32, y as f32, w as f32, h as f32));
        }),
    )?;

    // ── Additional property setters ───────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_set_global_composite_operation",
        into_v8_fn2(|nid: u32, op: String| {
            if let Some(op) = CompositeOperation::from_str(&op) {
                with_canvas(nid, |c| c.composite_operation = op);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_line_cap",
        into_v8_fn2(|nid: u32, cap: String| {
            if let Some(cap) = LineCap::from_str(&cap) {
                with_canvas(nid, |c| c.line_cap = cap);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_line_join",
        into_v8_fn2(|nid: u32, join: String| {
            if let Some(join) = LineJoin::from_str(&join) {
                with_canvas(nid, |c| c.line_join = join);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_miter_limit",
        into_v8_fn2(|nid: u32, limit: f64| {
            if limit.is_finite() && limit > 0.0 {
                with_canvas(nid, |c| c.miter_limit = limit as f32);
            }
        }),
    )?;

    // ── Gradients ────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_create_linear_gradient",
        into_v8_fn5(|_nid: u32, x0: f64, y0: f64, x1: f64, y1: f64| -> u32 {
            let id = next_paint_id();
            GRADIENTS.with(|gs| {
                if let Ok(mut map) = gs.try_borrow_mut() {
                    map.insert(id, CanvasGradient::linear(x0 as f32, y0 as f32, x1 as f32, y1 as f32));
                }
            });
            id
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_create_radial_gradient",
        into_v8_fn7(|_nid: u32, x0: f64, y0: f64, r0: f64, x1: f64, y1: f64, r1: f64| -> u32 {
            let id = next_paint_id();
            GRADIENTS.with(|gs| {
                if let Ok(mut map) = gs.try_borrow_mut() {
                    map.insert(id, CanvasGradient::radial(
                        x0 as f32, y0 as f32, r0 as f32,
                        x1 as f32, y1 as f32, r1 as f32,
                    ));
                }
            });
            id
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_create_conic_gradient",
        into_v8_fn4(|_nid: u32, angle: f64, cx: f64, cy: f64| -> u32 {
            let id = next_paint_id();
            GRADIENTS.with(|gs| {
                if let Ok(mut map) = gs.try_borrow_mut() {
                    map.insert(id, CanvasGradient::conic(angle as f32, cx as f32, cy as f32));
                }
            });
            id
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_gradient_add_color_stop",
        into_v8_fn3(|grad_id: u32, offset: f64, css: String| {
            if let Some(color) = CanvasColor::from_css_str(&css) {
                GRADIENTS.with(|gs| {
                    if let Ok(mut map) = gs.try_borrow_mut()
                        && let Some(g) = map.get_mut(&grad_id)
                    {
                        g.add_color_stop(offset as f32, color);
                    }
                });
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_fill_style_gradient",
        into_v8_fn2(|nid: u32, grad_id: u32| {
            let grad = GRADIENTS.with(|gs| gs.try_borrow().ok()?.get(&grad_id).cloned());
            if let Some(g) = grad {
                with_canvas(nid, |c| c.fill_style = PaintSource::Gradient(g));
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_stroke_style_gradient",
        into_v8_fn2(|nid: u32, grad_id: u32| {
            let grad = GRADIENTS.with(|gs| gs.try_borrow().ok()?.get(&grad_id).cloned());
            if let Some(g) = grad {
                with_canvas(nid, |c| c.stroke_style = PaintSource::Gradient(g));
            }
        }),
    )?;

    // ── Patterns ─────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_create_pattern",
        into_v8_fn2(|src_nid: u32, repeat_str: String| -> u32 {
            let repeat = match repeat_str.as_str() {
                "repeat-x"  => RepeatMode::RepeatX,
                "repeat-y"  => RepeatMode::RepeatY,
                "no-repeat" => RepeatMode::NoRepeat,
                _            => RepeatMode::Repeat,
            };
            let pat = CANVASES.with(|c| {
                let map = c.try_borrow().ok()?;
                let src = map.get(&src_nid)?;
                Some(CanvasPattern::new(
                    src.pixels().to_vec(), src.width(), src.height(), repeat,
                    !src.is_origin_clean(),
                ))
            });
            let Some(p) = pat else { return 0; };
            let id = next_paint_id();
            PATTERNS.with(|ps| {
                if let Ok(mut map) = ps.try_borrow_mut() {
                    map.insert(id, p);
                }
            });
            id
        }),
    )?;
    // GAP-CANVASORIGIN: a pattern built from an already-tainted source taints
    // any canvas it is painted into. Approximated at `fillStyle`/`strokeStyle`
    // assignment time rather than at the next actual fill/stroke — simpler,
    // and no WPT-observable difference (both happen before any read of the
    // destination bitmap in the test sequences this is scoped for).
    rt.register_native(
        "_lumen_canvas2d_set_fill_style_pattern",
        into_v8_fn2(|nid: u32, pat_id: u32| {
            let pat = PATTERNS.with(|ps| ps.try_borrow().ok()?.get(&pat_id).cloned());
            if let Some(p) = pat {
                let tainted = p.tainted;
                with_canvas(nid, |c| {
                    c.fill_style = PaintSource::Pattern(p);
                    if tainted {
                        c.taint();
                    }
                });
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_stroke_style_pattern",
        into_v8_fn2(|nid: u32, pat_id: u32| {
            let pat = PATTERNS.with(|ps| ps.try_borrow().ok()?.get(&pat_id).cloned());
            if let Some(p) = pat {
                let tainted = p.tainted;
                with_canvas(nid, |c| {
                    c.stroke_style = PaintSource::Pattern(p);
                    if tainted {
                        c.taint();
                    }
                });
            }
        }),
    )?;

    // ── Shadow ───────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_set_shadow_color",
        into_v8_fn2(|nid: u32, css: String| {
            let color = CanvasColor::from_css_str(&css)?;
            with_canvas(nid, |c| c.shadow_color = color);
            Some(color.to_css_string())
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_shadow_blur",
        into_v8_fn2(|nid: u32, v: f64| {
            if v.is_finite() && v >= 0.0 {
                with_canvas(nid, |c| c.shadow_blur = v as f32);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_shadow_offset_x",
        into_v8_fn2(|nid: u32, v: f64| {
            if v.is_finite() {
                with_canvas(nid, |c| c.shadow_offset_x = v as f32);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_shadow_offset_y",
        into_v8_fn2(|nid: u32, v: f64| {
            if v.is_finite() {
                with_canvas(nid, |c| c.shadow_offset_y = v as f32);
            }
        }),
    )?;

    // ── Clip ─────────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_clip",
        into_v8_fn1(|nid: u32| {
            with_canvas(nid, |c| c.clip());
        }),
    )?;

    // ── drawImage ────────────────────────────────────────────────────────────
    // GAP-CANVASORIGIN (BUG-941): drawing a canvas source that is itself
    // already tainted taints the destination too (HTML LS §4.12.5.1.2) — the
    // taint bit is monotonic and infectious across drawImage chains.
    rt.register_native(
        "_lumen_canvas2d_draw_image",
        into_v8_fn6(|dst_nid: u32, src_nid: u32, dx: f64, dy: f64, dw: f64, dh: f64| {
            let (pixels, sw, sh, src_tainted) = CANVASES.with(|c| {
                let map = c.try_borrow().ok()?;
                let src = map.get(&src_nid)?;
                Some((src.pixels().to_vec(), src.width(), src.height(), !src.is_origin_clean()))
            }).unwrap_or_default();
            if sw > 0 && sh > 0 {
                with_canvas(dst_nid, |c| {
                    c.draw_image(&pixels, sw, sh, dx as f32, dy as f32, dw as f32, dh as f32);
                    if src_tainted {
                        c.taint();
                    }
                });
                mark_dirty(dst_nid);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_draw_image_crop",
        into_v8_fn3(|dst_nid: u32, src_nid: u32, coords_csv: String| {
            let r: Vec<f32> = coords_csv.split(',').filter_map(|s| s.parse().ok()).collect();
            if r.len() != 8 {
                return;
            }
            let (pixels, sw, sh, src_tainted) = CANVASES.with(|c| {
                let map = c.try_borrow().ok()?;
                let src = map.get(&src_nid)?;
                Some((src.pixels().to_vec(), src.width(), src.height(), !src.is_origin_clean()))
            }).unwrap_or_default();
            if sw > 0 && sh > 0 {
                with_canvas(dst_nid, |c| {
                    c.draw_image_cropped(
                        &pixels, sw, sh,
                        r[0], r[1], r[2], r[3],
                        r[4], r[5], r[6], r[7],
                    );
                    if src_tainted {
                        c.taint();
                    }
                });
                mark_dirty(dst_nid);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_draw_image_from_img",
        into_v8_fn6(|dst_nid: u32, img_nid: u32, dx: f64, dy: f64, dw: f64, dh: f64| {
            img_bitmap_store::with_img_bitmap(img_nid, |iw, ih, pixels, tainted| {
                let w = if dw > 0.0 { dw as f32 } else { iw as f32 };
                let h = if dh > 0.0 { dh as f32 } else { ih as f32 };
                with_canvas(dst_nid, |c| {
                    c.draw_image(pixels, iw, ih, dx as f32, dy as f32, w, h);
                    if tainted {
                        c.taint();
                    }
                });
                mark_dirty(dst_nid);
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_draw_image_crop_from_img",
        into_v8_fn3(|dst_nid: u32, img_nid: u32, coords_csv: String| {
            let r: Vec<f32> = coords_csv.split(',').filter_map(|s| s.parse().ok()).collect();
            if r.len() != 8 {
                return;
            }
            img_bitmap_store::with_img_bitmap(img_nid, |iw, ih, pixels, tainted| {
                with_canvas(dst_nid, |c| {
                    c.draw_image_cropped(
                        pixels, iw, ih,
                        r[0], r[1], r[2], r[3],
                        r[4], r[5], r[6], r[7],
                    );
                    if tainted {
                        c.taint();
                    }
                });
                mark_dirty(dst_nid);
            });
        }),
    )?;

    // ── drawElementImage (HTML-in-canvas, WICG) ─────────────────────────────────
    // BUG-1798: rasterize the element's laid-out subtree into the canvas at
    // (dx, dy). The subtree display list is emitted from the freshest layout
    // tree (the same-tick flush's basis when the embedded snapshot is stale —
    // the BUG-1202 rule `_lumen_element_from_point` uses), rebased so the
    // element's border-box origin is the image origin. Any element image taints
    // the canvas (same-origin provenance is not tracked yet — `shortcut`,
    // upgrade when an origin-clean path needs getImageData).
    rt.register_native(
        "_lumen_canvas2d_draw_element_image",
        into_v8_fn4(move |dst_nid: u32, element_nid: u32, dx: f64, dy: f64| {
            let Some(flush) = flush.as_ref() else {
                with_canvas(dst_nid, |c| c.taint());
                mark_dirty(dst_nid);
                return;
            };
            flush.maybe_flush();
            if flush.hit_tree_stale.load(Ordering::Relaxed) {
                let basis = flush.incr_basis.lock().unwrap_or_else(|e| e.into_inner());
                let Some(b) = basis.as_ref() else { return };
                render_element_image(dst_nid, &b.layout, element_nid, dx, dy);
            } else {
                let Some(tree) = hit_test_tree.as_ref() else { return };
                let root = tree.lock().unwrap_or_else(|e| e.into_inner());
                let Some(root) = root.as_ref() else { return };
                render_element_image(dst_nid, root, element_nid, dx, dy);
            }
        }),
    )?;

    // ── ImageData ────────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_put_image_data",
        into_v8_fn6(|nid: u32, hex: String, sw: u32, sh: u32, dx: i32, dy: i32| {
            let data = decode_hex(&hex);
            with_canvas(nid, |c| c.put_image_data(&data, sw, sh, dx, dy));
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_create_image_data",
        into_v8_fn2(|sw: u32, sh: u32| -> String {
            let data = Context2D::create_image_data(sw, sh);
            let mut s = String::with_capacity(data.len() * 2);
            use std::fmt::Write;
            for b in &data {
                let _ = write!(s, "{b:02x}");
            }
            s
        }),
    )?;

    // ── Text / Font ──────────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_set_font",
        into_v8_fn2(|nid: u32, font: String| {
            with_canvas(nid, |c| c.font = font);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_text_align",
        into_v8_fn2(|nid: u32, align: String| {
            with_canvas(nid, |c| c.text_align = align);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_set_text_baseline",
        into_v8_fn2(|nid: u32, baseline: String| {
            with_canvas(nid, |c| c.text_baseline = baseline);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_fill_text",
        into_v8_fn4(|nid: u32, text: String, x: f64, y: f64| {
            let color = CANVASES.with(|c| {
                c.borrow().get(&nid).map(|ctx| match &ctx.fill_style {
                    PaintSource::Color(col) => *col,
                    other => other.sample(x as f32, y as f32),
                })
            }).unwrap_or(CanvasColor::rgba(0, 0, 0, 255));
            render_text_to_canvas(nid, &text, x as f32, y as f32, color);
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_stroke_text",
        into_v8_fn4(|nid: u32, text: String, x: f64, y: f64| {
            let color = CANVASES.with(|c| {
                c.borrow().get(&nid).map(|ctx| match &ctx.stroke_style {
                    PaintSource::Color(col) => *col,
                    other => other.sample(x as f32, y as f32),
                })
            }).unwrap_or(CanvasColor::rgba(0, 0, 0, 255));
            render_text_to_canvas(nid, &text, x as f32, y as f32, color);
            mark_dirty(nid);
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_measure_text",
        into_v8_fn2(|nid: u32, text: String| -> f64 {
            let font_str = CANVASES.with(|c| {
                c.borrow().get(&nid).map(|ctx| ctx.font.clone()).unwrap_or_default()
            });
            let pixel_size = parse_canvas_font_size(&font_str);
            measure_text_width_for(&font_str, &text, pixel_size)
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_text_metrics",
        into_v8_fn2(|nid: u32, text: String| -> Vec<f64> { text_metrics(nid, &text) }),
    )?;
    // GAP-CANVASORIGIN (BUG-941): the shim consults this BEFORE calling
    // `_lumen_canvas2d_get_image_data`/`_lumen_canvas2d_to_data_url` and
    // throws `SecurityError` itself rather than this native — see
    // `crates/js/src/canvas2d.rs`'s module doc and HTML LS §4.12.5.1.2. An
    // unknown `nid` reports clean (matches every other native's "unknown
    // canvas behaves like a freshly created one" stance).
    rt.register_native(
        "_lumen_canvas2d_is_origin_clean",
        into_v8_fn1(|nid: u32| -> bool {
            CANVASES.with(|c| {
                c.try_borrow().ok().and_then(|m| m.get(&nid).map(Context2D::is_origin_clean)).unwrap_or(true)
            })
        }),
    )?;
    // BUG-448: the rectangle is a parameter, not a suggestion — the crop happens
    // here, where the bitmap already is, so a one-pixel read transports four
    // bytes rather than the whole canvas. Returns the RGBA8 bytes of the rect
    // (empty when the canvas is unknown or the area is unallocatable); the
    // shim owns the spec's argument checks and builds the `ImageData`.
    rt.register_native(
        "_lumen_canvas2d_get_image_data",
        into_v8_fn5(|nid: u32, sx: i32, sy: i32, sw: u32, sh: u32| -> Vec<u8> {
            CANVASES.with(|c| {
                let Ok(map) = c.try_borrow() else {
                    return Vec::new();
                };
                let Some(ctx) = map.get(&nid) else {
                    return Vec::new();
                };
                ctx.get_image_data_rect(sx, sy, sw, sh)
            })
        }),
    )?;
    // BUG-454 symptom 2: the old stub returned the SAME 1×1 PNG regardless of
    // the canvas's size, which is not a valid answer to HTML LS §4.12.5.7 (the
    // image must be exactly `width × height`). This encodes the real (already
    // noised — same `get_image_data()` `getImageData` uses, ADR-007 layer 4)
    // bitmap at its own size. Only PNG exists (no JPEG/WebP encoder), so the
    // MIME in the returned string is always `image/png` regardless of the
    // requested type — §4.12.5.7's fallback allowed by spec, done honestly
    // rather than silently relabelling a PNG as the requested type. The shim
    // calls `_lumen_canvas2d_create` first, so `nid` always has an entry here
    // (an untouched canvas is the all-transparent-black bitmap its attributes
    // declare, exactly like a freshly `getContext('2d')`-ed one).
    rt.register_native(
        "_lumen_canvas2d_to_data_url",
        into_v8_fn1(|nid: u32| -> String {
            let png = CANVASES.with(|c| -> Option<Vec<u8>> {
                let map = c.try_borrow().ok()?;
                let ctx = map.get(&nid)?;
                let img = lumen_image::Image {
                    width: ctx.width(),
                    height: ctx.height(),
                    format: lumen_image::PixelFormat::Rgba8,
                    data: ctx.get_image_data(),
                    icc_profile: None,
                    vector_source: None,
                };
                lumen_image::encode_png_rgba8(&img).ok()
            });
            match png {
                Some(bytes) => format!(
                    "data:image/png;base64,{}",
                    crate::sw_worker::base64_encode(&bytes)
                ),
                // Unencodable (e.g. borrow contention) — HTML LS §4.12.5.7 allows
                // "data:," for "the bitmap has no pixels".
                None => "data:,".to_string(),
            }
        }),
    )?;

    // ── Path2D bindings ──────────────────────────────────────────────────────
    rt.register_native(
        "_lumen_canvas2d_path2d_new",
        into_v8_fn1(|svg: String| -> u32 {
            let path = if svg.is_empty() { Path2dData::new() } else { Path2dData::from_svg_str(&svg) };
            let id = next_path_id();
            PATHS.with(|p| p.borrow_mut().insert(id, path));
            id
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_free",
        into_v8_fn1(|path_id: u32| {
            PATHS.with(|p| p.borrow_mut().remove(&path_id));
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_move_to",
        into_v8_fn3(|path_id: u32, x: f64, y: f64| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.move_to(x as f32, y as f32);
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_line_to",
        into_v8_fn3(|path_id: u32, x: f64, y: f64| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.line_to(x as f32, y as f32);
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_close",
        into_v8_fn1(|path_id: u32| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.close_path();
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_bezier",
        into_v8_fn7(|path_id: u32, cp1x: f64, cp1y: f64, cp2x: f64, cp2y: f64, x: f64, y: f64| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.bezier_curve_to(
                        cp1x as f32, cp1y as f32,
                        cp2x as f32, cp2y as f32,
                        x as f32, y as f32,
                    );
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_quadratic",
        into_v8_fn5(|path_id: u32, cpx: f64, cpy: f64, x: f64, y: f64| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.quadratic_curve_to(cpx as f32, cpy as f32, x as f32, y as f32);
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_arc",
        into_v8_fn7(|path_id: u32, x: f64, y: f64, r: f64, start: f64, end: f64, ccw: bool| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.arc(x as f32, y as f32, r as f32, start as f32, end as f32, ccw);
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_arc_to",
        into_v8_fn6(|path_id: u32, x1: f64, y1: f64, x2: f64, y2: f64, r: f64| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.arc_to(x1 as f32, y1 as f32, x2 as f32, y2 as f32, r as f32);
                }
            });
        }),
    )?;
    // _lumen_canvas2d_path2d_ellipse is exposed from the JS shim (dom.rs), same as QuickJS.
    rt.register_native(
        "_lumen_canvas2d_path2d_rect",
        into_v8_fn5(|path_id: u32, x: f64, y: f64, w: f64, h: f64| {
            PATHS.with(|p| {
                if let Some(pd) = p.borrow_mut().get_mut(&path_id) {
                    pd.rect(x as f32, y as f32, w as f32, h as f32);
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_path2d_add_path",
        into_v8_fn3(|dst_id: u32, src_id: u32, transform_csv: String| {
            let transform: Option<[f32; 6]> = if transform_csv.is_empty() {
                None
            } else {
                let parts: Vec<f32> = transform_csv.split(',').filter_map(|s| s.parse().ok()).collect();
                if parts.len() == 6 {
                    Some([parts[0], parts[1], parts[2], parts[3], parts[4], parts[5]])
                } else {
                    None
                }
            };
            PATHS.with(|p| {
                let map = p.borrow();
                if let Some(src) = map.get(&src_id) {
                    let src_clone = src.clone();
                    drop(map);
                    if let Some(dst) = p.borrow_mut().get_mut(&dst_id) {
                        dst.add_path(&src_clone, transform);
                    }
                }
            });
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_fill_path",
        into_v8_fn2(|nid: u32, path_id: u32| {
            let path = PATHS.with(|p| p.borrow().get(&path_id).cloned());
            if let Some(pd) = path {
                CANVASES.with(|c| {
                    if let Some(ctx2d) = c.borrow_mut().get_mut(&nid) {
                        ctx2d.fill_with_path2d(&pd);
                    }
                });
                mark_dirty(nid);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_stroke_path",
        into_v8_fn2(|nid: u32, path_id: u32| {
            let path = PATHS.with(|p| p.borrow().get(&path_id).cloned());
            if let Some(pd) = path {
                CANVASES.with(|c| {
                    if let Some(ctx2d) = c.borrow_mut().get_mut(&nid) {
                        ctx2d.stroke_with_path2d(&pd);
                    }
                });
                mark_dirty(nid);
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_clip_path",
        into_v8_fn2(|nid: u32, path_id: u32| {
            let path = PATHS.with(|p| p.borrow().get(&path_id).cloned());
            if let Some(pd) = path {
                CANVASES.with(|c| {
                    if let Some(ctx2d) = c.borrow_mut().get_mut(&nid) {
                        ctx2d.clip_with_path2d(&pd);
                    }
                });
            }
        }),
    )?;
    rt.register_native(
        "_lumen_canvas2d_is_point_in_path",
        into_v8_fn4(|nid: u32, path_id: u32, x: f64, y: f64| -> bool {
            let path = PATHS.with(|p| p.borrow().get(&path_id).cloned());
            path.is_some_and(|pd| {
                CANVASES.with(|c| {
                    c.borrow().get(&nid)
                        .is_some_and(|ctx2d| ctx2d.is_point_in_path2d(&pd, x as f32, y as f32))
                })
            })
        }),
    )?;

    // ── transferControlToOffscreen (HTML LS §4.12.14) ─────────────────────────
    //
    // `offscreen_canvas.rs` is V8-ported (P1-imagebitmap,
    // `offscreen_canvas::install_offscreen_canvas_bindings_v8`), so the
    // resulting OffscreenCanvas object is fully functional under v8-backend too.
    rt.register_native(
        "_lumen_canvas_transfer_control_to_offscreen",
        into_v8_fn1(move |nid: u32| -> String {
            let (w, h, pixels) = CANVASES.with(|c| {
                let Ok(mut map) = c.try_borrow_mut() else {
                    return (1u32, 1u32, vec![0u8; 4]);
                };
                let ctx2d = map.entry(nid).or_insert_with(|| Context2D::new(1, 1));
                (ctx2d.width(), ctx2d.height(), ctx2d.pixels().to_vec())
            });
            let offscreen_id = crate::offscreen_canvas::create_offscreen_from_pixels(w, h, pixels);
            if let Some(seed) = noise_seed {
                crate::offscreen_canvas::arm_noise(offscreen_id, seed);
            }
            TRANSFERRED.with(|t| {
                t.borrow_mut().insert(nid);
            });
            format!("{{\"__canvas_id__\":{offscreen_id},\"width\":{w},\"height\":{h}}}")
        }),
    )?;
    rt.register_native(
        "_lumen_canvas_is_transferred",
        into_v8_fn1(|nid: u32| -> bool { TRANSFERRED.with(|t| t.borrow().contains(&nid)) }),
    )?;

    // ── ImageBitmapRenderingContext.transferFromImageBitmap (HTML LS §4.12.5.1) ──
    rt.register_native(
        "_lumen_bitmaprenderer_transfer_from_image_bitmap",
        into_v8_fn2(bitmaprenderer_transfer_native),
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_canvas_font_size_extracts_px() {
        assert_eq!(parse_canvas_font_size("16px sans-serif"), 16.0);
        assert_eq!(parse_canvas_font_size("bold 12px Arial"), 12.0);
        assert_eq!(parse_canvas_font_size("italic 24px serif"), 24.0);
        assert_eq!(parse_canvas_font_size("10px sans-serif"), 10.0);
        // Default when no px found.
        assert_eq!(parse_canvas_font_size("sans-serif"), 10.0);
    }

    #[test]
    fn measure_text_width_returns_positive_for_ascii() {
        // Measure "A" at 16 px with bundled Inter — must be > 0 and < 16 px.
        let w = measure_text_width("A", 16.0);
        assert!(w > 0.0, "width should be positive, got {w}");
        assert!(w < 20.0, "single char at 16px should be < 20px, got {w}");
    }

    #[test]
    fn measure_text_width_proportional_to_length() {
        let w1 = measure_text_width("A", 16.0);
        let w3 = measure_text_width("AAA", 16.0);
        // 3× the same character should give 3× the width.
        assert!((w3 - w1 * 3.0).abs() < 0.1, "AAA should be 3× A: {w3} vs {}", w1 * 3.0);
    }

    #[test]
    fn measure_text_width_scales_with_font_size() {
        let w16 = measure_text_width("Hello", 16.0);
        let w32 = measure_text_width("Hello", 32.0);
        // 2× font size → 2× width.
        assert!((w32 - w16 * 2.0).abs() < 0.5, "32px should be 2× 16px: {w32} vs {}", w16 * 2.0);
    }

    /// [`present_rgba`] and [`flush_dirty`] are plain Rust functions with no JS
    /// engine involved — already engine-agnostic, no V8 port needed.
    #[test]
    fn present_rgba_writes_pixels_and_marks_dirty() {
        CANVASES.with(|c| c.borrow_mut().clear());
        DIRTY.with(|d| d.borrow_mut().clear());
        // 2×1 frame: red, green pixels — the WebGPU present path delivers dense RGBA8.
        let frame = [255u8, 0, 0, 255, 0, 255, 0, 255];
        present_rgba(77, 2, 1, &frame);
        let updates = flush_dirty();
        assert_eq!(updates.len(), 1, "present marks the canvas dirty exactly once");
        let (nid, w, h, pixels) = &updates[0];
        assert_eq!(*nid, 77);
        assert_eq!((*w, *h), (2, 1));
        assert_eq!(pixels, &frame, "presented pixels land in the canvas buffer verbatim");
    }
}

#[cfg(all(test, feature = "v8-backend"))]
mod tests_v8;
