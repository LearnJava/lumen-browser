//! PRISM-13: вес страницы для линзы «Призмы».
//!
//! Два числа: сумма тел ответов текущей загрузки (журнал сети чистится на
//! навигации, см. `devtools::network_panel`) и блокирующий JS на каркасе —
//! этап JS конвейера ([`crate::load_marks`]). Модуль чистый: считает подписи
//! и порог, журнал и часы остаются у вызывающего.

/// Блокирующий JS дольше этого — страница «тяжёлая» (PRISM-13).
pub const HEAVY_JS_MS: f64 = 500.0;

/// Подпись веса: «940 Б» / «12 КБ» / «1.2 МБ» — те же единицы, что у загрузок.
pub fn weight_label(bytes: u64) -> String {
    crate::download::human_bytes(bytes)
}

/// `true` — блокирующий JS последней загрузки перешёл порог.
pub fn is_heavy(js_ms: Option<f64>) -> bool {
    js_ms.is_some_and(|ms| ms > HEAVY_JS_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_threshold_is_500_ms() {
        assert!(!is_heavy(None));
        assert!(!is_heavy(Some(0.0)));
        assert!(!is_heavy(Some(HEAVY_JS_MS)));
        assert!(is_heavy(Some(HEAVY_JS_MS + 1.0)));
    }

    #[test]
    fn weight_label_uses_the_download_units() {
        assert_eq!(weight_label(0), "0 Б");
        assert_eq!(weight_label(1536), "2 КБ");
        assert_eq!(weight_label(3 * 1024 * 1024), "3.0 МБ");
    }
}
