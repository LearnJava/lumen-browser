//! LOAD-0: метки загрузки страницы в живом окне.
//!
//! Три момента от старта навигации: первый кадр с контентом (потоковый
//! частичный DOM дал непустой display list), применение финальной страницы
//! (`apply_loaded_page`) и первый кадр после него. Отдельно от `nav_start`:
//! тот забирается в `RenderDone` для Navigation Timing, а метки живут до
//! финального кадра. Время передаётся параметром — логика проверяется без
//! часов.
//!
//! PRISM-11: здесь же — шесть этапов конвейера для «ЛУЧа». Времена
//! HTML/CSS/JS/LAYOUT меряет конвейер (`page_pipeline::parse_and_layout`),
//! PAINT — сборка display list, СЕТЬ — от `reset` до старта конвейера;
//! текущий этап виден хрому через [`current_stage`] (глобальный атомик:
//! конвейер живёт на своём потоке, как и метки `nav_timing`).

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

/// Этап конвейера загрузки (PRISM-11), в порядке отображения «ЛУЧа».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadStage {
    Network,
    Html,
    Css,
    Layout,
    Paint,
    Js,
}

impl LoadStage {
    /// Все шесть в порядке отображения — инспектор и ячейки «ЛУЧа».
    pub const ALL: [LoadStage; 6] = [
        LoadStage::Network,
        LoadStage::Html,
        LoadStage::Css,
        LoadStage::Layout,
        LoadStage::Paint,
        LoadStage::Js,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    /// Подпись для статус-строки и инспектора.
    pub fn label(self) -> &'static str {
        match self {
            LoadStage::Network => "СЕТЬ",
            LoadStage::Html => "HTML",
            LoadStage::Css => "CSS",
            LoadStage::Layout => "LAYOUT",
            LoadStage::Paint => "PAINT",
            LoadStage::Js => "JS",
        }
    }

    /// Крейт, который делает этап, — колонка инспектора.
    pub fn crate_name(self) -> &'static str {
        match self {
            LoadStage::Network => "lumen-network",
            LoadStage::Html => "lumen-html-parser",
            LoadStage::Css => "lumen-css-parser",
            LoadStage::Layout => "lumen-layout",
            LoadStage::Paint => "lumen-paint",
            LoadStage::Js => "lumen-js",
        }
    }
}

/// Стоимость каждого этапа последней загрузки, мс; `None` — этап не измерен.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StageTimes {
    ms: [Option<f64>; 6],
}

impl StageTimes {
    pub fn get(&self, stage: LoadStage) -> Option<f64> {
        self.ms[stage.index()]
    }

    pub fn set(&mut self, stage: LoadStage, ms: f64) {
        self.ms[stage.index()] = Some(ms);
    }
}

/// Текущий этап конвейера для статус-строки; `0` = идёт не навигация.
static CURRENT_STAGE: AtomicU8 = AtomicU8::new(0);

/// Публикует этап, который конвейер выполняет сейчас (`None` — никто).
pub fn set_current_stage(stage: Option<LoadStage>) {
    let v = stage.map_or(0, |s| s.index() as u8 + 1);
    CURRENT_STAGE.store(v, Ordering::Relaxed);
}

/// Этап, который конвейер выполняет сейчас, — для привязки хрома.
pub fn current_stage() -> Option<LoadStage> {
    match CURRENT_STAGE.load(Ordering::Relaxed) {
        0 => None,
        n => LoadStage::ALL.get(usize::from(n) - 1).copied(),
    }
}

/// Готовые метки, миллисекунды от старта навигации.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LoadTimings {
    pub first_content_ms: Option<f64>,
    pub final_applied_ms: f64,
    pub final_frame_ms: f64,
    /// LOAD-9: полных layout-проходов за навигацию (см. `ParsedPage::layout_passes`).
    pub layout_passes: u32,
    /// PRISM-11: шесть этапов конвейера этой навигации.
    pub stages: StageTimes,
}

#[derive(Debug, Default)]
pub struct LoadMarks {
    t0: Option<Instant>,
    first_content: Option<Instant>,
    final_applied: Option<Instant>,
    /// PRISM-11: конец сети — поток финального конвейера запущен.
    pipeline_started: Option<Instant>,
    /// PRISM-11: HTML/CSS/LAYOUT/JS от конвейера, PAINT — от `render_bytes`.
    stage_ms: StageTimes,
    layout_passes: u32,
    /// Итог уже выдан — повторные кадры ничего не пишут.
    reported: bool,
}

impl LoadMarks {
    /// Новая навигация: всё сбрасывается, отсчёт идёт от `now`.
    pub fn reset(&mut self, now: Instant) {
        *self = Self { t0: Some(now), ..Self::default() };
        set_current_stage(Some(LoadStage::Network));
    }

    /// PRISM-11: сеть кончилась, финальный конвейер уходит на свой поток.
    pub fn mark_pipeline_start(&mut self, now: Instant) {
        if self.t0.is_some() && self.pipeline_started.is_none() {
            self.pipeline_started = Some(now);
        }
    }

    /// PRISM-11: времена этапов, измеренные конвейером (HTML/CSS/LAYOUT/JS).
    pub fn set_stage_times(&mut self, times: StageTimes) {
        self.stage_ms = times;
    }

    /// LOAD-9: столько полных layout-проходов стоил pipeline этой навигации.
    pub fn set_layout_passes(&mut self, passes: u32) {
        self.layout_passes = passes;
    }

    /// Первый непустой display list потокового пути. Повторы игнорируются.
    pub fn mark_first_content(&mut self, now: Instant) {
        if self.t0.is_some() && self.first_content.is_none() && self.final_applied.is_none() {
            self.first_content = Some(now);
        }
    }

    /// Финальная страница применена.
    pub fn mark_final_applied(&mut self, now: Instant) {
        if self.t0.is_some() && self.final_applied.is_none() {
            self.final_applied = Some(now);
        }
    }

    /// Вызывается на каждом `RedrawRequested`. Первый кадр после применения
    /// финальной страницы возвращает итог (один раз за навигацию).
    pub fn mark_frame(&mut self, now: Instant) -> Option<LoadTimings> {
        let (t0, applied) = (self.t0?, self.final_applied?);
        if self.reported {
            return None;
        }
        self.reported = true;
        let ms = |t: Instant| t.saturating_duration_since(t0).as_secs_f64() * 1000.0;
        // PRISM-11: СЕТЬ — от `reset` до старта финального конвейера; если
        // навигация не дошла до него (ошибка), этапу остаётся `None`.
        let mut stages = self.stage_ms;
        if let Some(started) = self.pipeline_started {
            stages.set(LoadStage::Network, ms(started));
        }
        Some(LoadTimings {
            first_content_ms: self.first_content.map(ms),
            final_applied_ms: ms(applied),
            final_frame_ms: ms(now),
            layout_passes: self.layout_passes,
            stages,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn fills_in_order_and_reports_once() {
        let t0 = Instant::now();
        let mut m = LoadMarks::default();
        m.reset(t0);
        assert!(m.mark_frame(at(t0, 5)).is_none(), "кадр до применения ничего не даёт");
        m.mark_first_content(at(t0, 100));
        m.mark_first_content(at(t0, 200)); // повтор не сдвигает метку
        m.mark_final_applied(at(t0, 900));
        m.set_layout_passes(2);
        let t = m.mark_frame(at(t0, 920)).expect("итог");
        assert_eq!(t.first_content_ms, Some(100.0));
        assert_eq!(t.final_applied_ms, 900.0);
        assert_eq!(t.final_frame_ms, 920.0);
        assert_eq!(t.layout_passes, 2);
        assert!(m.mark_frame(at(t0, 950)).is_none(), "второй кадр молчит");
    }

    #[test]
    fn no_streaming_paint_leaves_first_content_empty() {
        let t0 = Instant::now();
        let mut m = LoadMarks::default();
        m.reset(t0);
        m.mark_final_applied(at(t0, 300));
        let t = m.mark_frame(at(t0, 310)).unwrap();
        assert_eq!(t.first_content_ms, None);
    }

    #[test]
    fn reset_clears_previous_navigation() {
        let t0 = Instant::now();
        let mut m = LoadMarks::default();
        m.reset(t0);
        m.mark_first_content(at(t0, 10));
        m.mark_final_applied(at(t0, 20));
        assert!(m.mark_frame(at(t0, 30)).is_some());
        let t1 = at(t0, 1000);
        m.reset(t1);
        assert!(m.mark_frame(at(t1, 5)).is_none());
        m.mark_final_applied(at(t1, 40));
        let t = m.mark_frame(at(t1, 50)).unwrap();
        assert_eq!(t.first_content_ms, None);
        assert_eq!(t.final_applied_ms, 40.0);
    }

    #[test]
    fn marks_before_reset_are_ignored() {
        let mut m = LoadMarks::default();
        let now = Instant::now();
        m.mark_first_content(now);
        m.mark_final_applied(now);
        assert!(m.mark_frame(now).is_none());
    }

    #[test]
    fn first_content_after_final_is_ignored() {
        let t0 = Instant::now();
        let mut m = LoadMarks::default();
        m.reset(t0);
        m.mark_final_applied(at(t0, 50));
        m.mark_first_content(at(t0, 60));
        assert_eq!(m.mark_frame(at(t0, 70)).unwrap().first_content_ms, None);
    }

    /// PRISM-11: шесть этапов идут в порядке отображения, у каждого свой
    /// индекс, подпись и крейт.
    #[test]
    fn stage_mapping_is_six_ordered_stages_with_own_crates() {
        assert_eq!(
            LoadStage::ALL.map(LoadStage::label),
            ["СЕТЬ", "HTML", "CSS", "LAYOUT", "PAINT", "JS"]
        );
        assert_eq!(
            LoadStage::ALL.map(LoadStage::crate_name),
            [
                "lumen-network",
                "lumen-html-parser",
                "lumen-css-parser",
                "lumen-layout",
                "lumen-paint",
                "lumen-js",
            ]
        );
        for (i, stage) in LoadStage::ALL.iter().enumerate() {
            assert_eq!(stage.index(), i, "{stage:?} sits at its own index");
        }
    }

    /// PRISM-11: времена этапов попадают в отчёт каждый в свою ячейку, а
    /// СЕТЬ считается от старта навигации до старта конвейера.
    #[test]
    fn stage_times_land_at_their_own_index() {
        let t0 = Instant::now();
        let mut m = LoadMarks::default();
        m.reset(t0);
        m.mark_pipeline_start(at(t0, 300));
        let mut times = StageTimes::default();
        for (stage, ms) in [
            (LoadStage::Html, 10.0),
            (LoadStage::Css, 20.0),
            (LoadStage::Layout, 30.0),
            (LoadStage::Paint, 40.0),
            (LoadStage::Js, 50.0),
        ] {
            times.set(stage, ms);
        }
        m.set_stage_times(times);
        m.mark_final_applied(at(t0, 900));
        let t = m.mark_frame(at(t0, 950)).unwrap();
        assert_eq!(t.stages.get(LoadStage::Network), Some(300.0));
        assert_eq!(t.stages.get(LoadStage::Html), Some(10.0));
        assert_eq!(t.stages.get(LoadStage::Css), Some(20.0));
        assert_eq!(t.stages.get(LoadStage::Layout), Some(30.0));
        assert_eq!(t.stages.get(LoadStage::Paint), Some(40.0));
        assert_eq!(t.stages.get(LoadStage::Js), Some(50.0));
    }

    #[test]
    fn stage_times_are_empty_without_a_pipeline() {
        let t0 = Instant::now();
        let mut m = LoadMarks::default();
        m.reset(t0);
        m.mark_final_applied(at(t0, 100));
        let t = m.mark_frame(at(t0, 110)).unwrap();
        assert_eq!(t.stages.get(LoadStage::Network), None);
        assert_eq!(t.stages.get(LoadStage::Layout), None);
    }
}
