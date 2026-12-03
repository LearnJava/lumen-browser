//! `WgpuBackend` — обёртка над [`Renderer`] реализующая [`RenderBackend`].
//!
//! Транслирует [`wgpu::SurfaceError`] и [`ImageRegisterError`] в [`RenderError`],
//! предоставляя единый контракт трейта независимо от wgpu-версии.
//!
//! Phase 1: текущий бэкенд по умолчанию.
//! Phase 2: будет вытеснен `FemtovgBackend` (ADR-010).

use std::sync::Arc;

use lumen_core::ColorSpace;
use lumen_core::ext::{FontProvider, MemoryPressureLevel};
use lumen_core::geom::Size;
use lumen_image::Image;

use crate::backend::{RenderBackend, RenderError};
use crate::renderer::Renderer;
use crate::DisplayCommand;

// ─── Конвертация ошибок ───────────────────────────────────────────────────────

/// Преобразует [`wgpu::SurfaceError`] в [`RenderError`].
///
/// `Lost`/`Outdated`/`Timeout` — оба означают, что поверхность нужно
/// пересоздать; shell вызовет [`RenderBackend::resize`] и повторит кадр.
/// `OutOfMemory` / `Other` — фатальные; shell переключится на fallback.
fn surface_error_to_render_error(e: wgpu::SurfaceError) -> RenderError {
    match e {
        wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Timeout => {
            RenderError::SurfaceLost
        }
        wgpu::SurfaceError::OutOfMemory => {
            RenderError::DeviceLost("wgpu: out of memory".into())
        }
        wgpu::SurfaceError::Other => {
            RenderError::Other("wgpu: unknown surface error".into())
        }
    }
}

// ─── WgpuBackend ─────────────────────────────────────────────────────────────

/// wgpu-бэкенд: тонкая обёртка над [`Renderer`], реализующая [`RenderBackend`].
///
/// Единственная задача — трансляция ошибок. Вся GPU-логика остаётся в
/// [`Renderer`]; `WgpuBackend` не добавляет состояния.
///
/// `screenshot_rgba()` возвращает `None` — windowed режим не поддерживает
/// readback. Для headless-рендера используйте [`Renderer::render_to_image`]
/// напрямую через [`WgpuBackend::renderer_mut`].
pub struct WgpuBackend {
    /// Внутренний wgpu-растеризатор.
    renderer: Renderer,
    /// Target color space for wide-gamut output (ph3-color-management Step 4).
    /// Mirrors [`Renderer::target_color_space`] so shell can gate wide-gamut
    /// features (Step 7) without downcasting.
    target_color_space: ColorSpace,
}

impl WgpuBackend {
    /// Создаёт оконный бэкенд из winit-окна.
    ///
    /// # Errors
    /// Возвращает `Err` если GPU-адаптер недоступен или инициализация шейдеров
    /// завершилась ошибкой.
    pub fn new(
        window: Arc<crate::SurfaceWindow>,
        font_bytes: Vec<u8>,
        target_color_space: ColorSpace,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            renderer: Renderer::new(window, font_bytes, target_color_space)?,
            target_color_space,
        })
    }

    /// Создаёт headless-бэкенд для тестов и `--print-to-pdf`.
    ///
    /// # Errors
    /// Возвращает `Err` если GPU-адаптер недоступен.
    pub fn new_headless(
        font_bytes: Vec<u8>,
        width: u32,
        height: u32,
        target_color_space: ColorSpace,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            renderer: Renderer::new_headless(font_bytes, width, height, target_color_space)?,
            target_color_space,
        })
    }

    /// Target color space selected for the output surface.
    ///
    /// `Srgb` — legacy 8-bit path (existing behaviour).
    /// `DisplayP3` / `Rec2020` — wide-gamut surface was requested (Step 4);
    /// Step 7 gates wide-gamut exposure to this value.
    #[must_use]
    pub fn target_color_space(&self) -> ColorSpace {
        self.target_color_space
    }

    /// `true` если текущий вывод configured для wide-gamut (Display P3 или Rec.2020).
    ///
    /// Используется в shell/driver для:
    /// - гейта wide-gamut фич (Step 7);
    /// - выбора ICC-трансформа для изображений (Step 6).
    #[must_use]
    pub fn is_wide_gamut(&self) -> bool {
        matches!(self.target_color_space, ColorSpace::DisplayP3 | ColorSpace::Rec2020)
    }

    /// Неизменяемый доступ к внутреннему [`Renderer`].
    ///
    /// Используется для операций, не охватываемых трейтом
    /// (например, `render_to_image`, `render_print_pages`).
    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// Изменяемый доступ к внутреннему [`Renderer`].
    pub fn renderer_mut(&mut self) -> &mut Renderer {
        &mut self.renderer
    }

    /// BUG-453: как [`surface_error_to_render_error`], но сперва проверяет
    /// [`Renderer::device_lost_reason`] — если GPU-устройство потеряно
    /// (подтверждено драйвером через `Device::set_device_lost_callback`),
    /// это сильнее любого кода в `wgpu::SurfaceError`: `Lost`/`Outdated`
    /// после реальной потери устройства означают «переключиться на
    /// fallback-бэкенд», а не generic `SurfaceLost` («пересоздать surface и
    /// повторить»), который `resize()` на потерянном устройстве больше не
    /// выполняет (см. правку в `Renderer::resize`).
    fn map_surface_error(&self, e: wgpu::SurfaceError) -> RenderError {
        if let Some(reason) = self.renderer.device_lost_reason() {
            return RenderError::DeviceLost(reason);
        }
        surface_error_to_render_error(e)
    }
}

impl RenderBackend for WgpuBackend {
    /// BUG-272 срез 21: пул offscreen-слоёв — единственное хранилище дефолтного
    /// бэкенда, которое могло расти неограниченно, поэтому `LUMEN_MEM_REPORT`
    /// показывает именно его (у femtovg-бэкенда отчёт свой, срез 16).
    fn debug_mem_report(&self) -> String {
        self.renderer.texture_pool_report()
    }

    /// MCP-TOTAL-S5e (`resource://x-font-stats`): счётчики глиф-атласа
    /// рендерера и число загруженных face-ов.
    fn debug_font_stats(&self) -> String {
        self.renderer.font_stats_report()
    }

    fn render(
        &mut self,
        content: &[DisplayCommand],
        overlay: &[DisplayCommand],
        scroll_y: f32,
        scroll_x: f32,
    ) -> Result<(), RenderError> {
        self.renderer
            .render(content, overlay, scroll_y, scroll_x)
            .map_err(|e| self.map_surface_error(e))
    }

    fn render_with_anim(
        &mut self,
        content: &[DisplayCommand],
        overlay: &[DisplayCommand],
        scroll_y: f32,
        scroll_x: f32,
        anim_ranges: &[std::ops::Range<usize>],
    ) -> Result<(), RenderError> {
        self.renderer
            .render_with_anim(content, overlay, scroll_y, scroll_x, anim_ranges)
            .map_err(|e| self.map_surface_error(e))
    }

    fn set_content_epoch(&mut self, epoch: u64) {
        self.renderer.set_content_epoch(epoch);
    }

    fn set_overlay_digest_reuse(&mut self, reuse: Option<(usize, Vec<u64>)>) {
        self.renderer.set_overlay_digest_reuse(reuse);
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.renderer.resize(width, height);
    }

    fn set_scale_factor(&mut self, scale: f64) {
        self.renderer.set_scale_factor(scale);
    }

    fn set_canvas_background(&mut self, color: Option<lumen_layout::Color>) {
        self.renderer.set_canvas_background(color);
    }

    /// BUG-405 срез 38: фаст-пас ADR-016 M0.4 включается по этой паре методов,
    /// а до среза их отвечал только femtovg — на штатном (с миграции
    /// wgpu-default) бэкенде шелл каждый кадр копировал весь display list ради
    /// одного `PushTransform`. Теперь смещение накладывает рендерер, а список
    /// рисуется по ссылке.
    fn set_page_offset(&mut self, x: f32, y: f32) {
        self.renderer.set_page_offset(x, y);
    }

    fn supports_page_offset(&self) -> bool {
        true
    }

    fn register_image(&mut self, src: String, image: Arc<Image>) -> Result<(), String> {
        // BUG-272 срез 17: the wgpu `Renderer` only keeps a CPU copy under the
        // `LUMEN_NO_IMAGE_MIPS` kill-switch (default mip path reads the GPU
        // texture directly), so it takes `&Image` — deref the Arc here.
        self.renderer
            .register_image(src, &image)
            .map_err(|e| e.to_string())
    }

    fn clear_images(&mut self) {
        self.renderer.clear_images();
    }

    fn register_snapshot(&mut self, id: u64, image: &Image) -> Result<(), String> {
        // The wgpu snapshot uploader takes straight `Rgba8` bytes; convert any
        // other source format first (mirrors `register_image`).
        let rgba = image.to_rgba8();
        self.renderer
            .upload_layer_snapshot(id, &rgba, image.width, image.height)
            .map_err(|e| e.to_string())
    }

    fn clear_snapshots(&mut self) {
        self.renderer.clear_layer_snapshots();
    }

    fn set_font_provider(&mut self, provider: Option<Arc<dyn FontProvider>>) {
        self.renderer.set_font_provider(provider);
    }

    fn viewport_size(&self) -> Size {
        let s = self.renderer.viewport_size();
        Size { width: s.width as f32, height: s.height as f32 }
    }

    fn scale_factor(&self) -> f64 {
        self.renderer.scale_factor()
    }

    fn preload_curated_fallbacks(&mut self) {
        self.renderer.preload_curated_fallbacks();
    }

    fn on_layer_memory_pressure(&mut self, level: MemoryPressureLevel) {
        self.renderer.layer_cache_mut().on_memory_pressure(level);
    }

    fn on_atlas_memory_pressure(&mut self, level: MemoryPressureLevel) {
        self.renderer.atlas_on_memory_pressure(level);
    }

    fn promote_layer(&mut self, node_id: u32, width: u32, height: u32) {
        self.renderer.promote_layer(node_id, width, height);
    }

    fn is_layer_promoted(&self, node_id: u32) -> bool {
        self.renderer.is_layer_promoted(node_id)
    }

    fn demote_layer(&mut self, node_id: u32) {
        self.renderer.demote_layer(node_id);
    }

    // screenshot_rgba() → None (windowed; default impl)
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::RenderError;

    // Тесты без GPU: проверяем только конвертацию ошибок и Send-совместимость.

    #[test]
    fn surface_lost_maps_to_render_error_surface_lost() {
        assert_eq!(
            surface_error_to_render_error(wgpu::SurfaceError::Lost),
            RenderError::SurfaceLost,
        );
    }

    #[test]
    fn surface_outdated_maps_to_render_error_surface_lost() {
        assert_eq!(
            surface_error_to_render_error(wgpu::SurfaceError::Outdated),
            RenderError::SurfaceLost,
        );
    }

    #[test]
    fn surface_timeout_maps_to_render_error_surface_lost() {
        assert_eq!(
            surface_error_to_render_error(wgpu::SurfaceError::Timeout),
            RenderError::SurfaceLost,
        );
    }

    #[test]
    fn surface_oom_maps_to_device_lost() {
        match surface_error_to_render_error(wgpu::SurfaceError::OutOfMemory) {
            RenderError::DeviceLost(_) => {}
            other => panic!("ожидали DeviceLost, получили {other:?}"),
        }
    }

    #[test]
    fn surface_other_maps_to_render_error_other() {
        match surface_error_to_render_error(wgpu::SurfaceError::Other) {
            RenderError::Other(_) => {}
            other => panic!("ожидали Other, получили {other:?}"),
        }
    }

    /// `WgpuBackend: Send` — необходимо для передачи в `ThreadedCompositor`.
    #[test]
    fn wgpu_backend_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<WgpuBackend>();
    }
}
