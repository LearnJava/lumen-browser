//! PRISM-18: ночной режим для сайта по адресу.
//!
//! Механика — та же, что у записей `css` пакета совместимости
//! (`crate::compat_inject`): текст сливается в каскад документа последним,
//! после авторских листов, и через `document.styleSheets` странице не виден.
//! Включение запоминается по origin в `settings.db`
//! ([`lumen_storage::BrowserSettings::set_night_mode`]) и возвращается при каждой
//! загрузке этого origin; выключение снимает таблицу с открытой страницы
//! (`DynamicCssBase::night_css` + пересборка каскада), без перезагрузки.
//!
//! Таблица нарочно не инвертирует цвета фильтром (`filter: invert` на корне
//! ломает `position: fixed` и тянет за собой весь рендер), а нормализует фон,
//! текст и границы. Побочный эффект — «аккуратность с уже тёмными сайтами»:
//! тёмный сайт остаётся тёмным, потому что таблица не делает светлым ничего,
//! она приводит к одному тёмному фону и наследуемому цвету текста.
//!
//! Ограничение: таблица попадает в документ главного фрейма; подфреймы
//! (`<iframe>`) собирают свой каскад в `frames.rs` и остаются как есть.

use crate::*;

/// Тёмная таблица ночного режима. Только свойства, которые точно разбирает
/// собственный CSS-парсер: `color-scheme`, `background-color`, `color`,
/// `border-color`, универсальный селектор и цепочка `:not()`.
pub(crate) const NIGHT_CSS: &str = "\
html{color-scheme:dark !important}\
html,body{background-color:#121212 !important;color:#cfcfcf !important}\
body *{background-color:transparent !important;color:inherit !important;border-color:#3a3a3a !important}\
a,a *{color:#7fb0ff !important}\
a:visited,a:visited *{color:#b48ef0 !important}\
input,textarea,select,button,option,optgroup{background-color:#1e1e1e !important;color:#e6e6e6 !important;border-color:#454545 !important}\
";

/// Текст таблицы для каскада: `""` — ночной режим выключен.
pub(crate) fn css() -> &'static str {
    NIGHT_CSS
}

/// Origin документа по его URL, в сериализованном виде (`scheme://host[:port]`).
/// `None` — у адреса нет tuple-origin (`about:`, `file:`, `data:`) или он битый.
pub(crate) fn origin_of_url(url: &str) -> Option<String> {
    let parsed = lumen_core::url::Url::parse(url).ok()?;
    lumen_network::Origin::from_url(&parsed).ok().map(|o| o.serialize())
}

impl Lumen {
    /// Ночная таблица для документа с базой `base`: включена ли она для его
    /// origin (PRISM-18). Пусто — записи нет.
    pub(crate) fn night_mode_css_for_base(&self, base: &ResourceBase) -> String {
        let Some(origin) = base.origin().map(|o| o.serialize()) else { return String::new() };
        if self.settings_store.night_mode_on(&origin) { css().to_owned() } else { String::new() }
    }

    /// Включён ли ночной режим для открытой страницы — состояние кнопки `🌓`.
    pub(crate) fn night_mode_on_now(&self) -> bool {
        origin_of_url(self.current_display_url())
            .is_some_and(|origin| self.settings_store.night_mode_on(&origin))
    }

    /// `🌓` в линзе: переключить ночной режим для origin открытой страницы.
    ///
    /// Запись живёт в `settings.db` и проверяется на каждой загрузке
    /// (`compat_inject_for_base` ниже по вызову — `night_mode_css_for_base`), а
    /// открытая страница получает/теряет таблицу сразу: текст кладётся в
    /// `DynamicCssBase::night_css`, и обычная пересборка каскада (как у позднего
    /// `<style>`) применяет его без сети и без перезагрузки.
    pub(crate) fn toggle_night_mode(&mut self) {
        let Some(origin) = origin_of_url(self.current_display_url()) else { return };
        let on = !self.settings_store.night_mode_on(&origin);
        if self.settings_store.set_night_mode(&origin, on).is_err() {
            return;
        }
        let rebuilt = if let Some(dyn_css) =
            self.layout_source.as_mut().and_then(|src| src.dynamic_css.as_mut())
        {
            dyn_css.night_css = if on { css().to_owned() } else { String::new() };
            dyn_css.night_dirty = true;
            true
        } else {
            false
        };
        // Пути восстановления (bfcache-thaw, разморозка вкладки) частей каскада
        // не хранят — там режим применится следующей загрузкой origin.
        if rebuilt && !self.submit_relayout_job() {
            self.relayout();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_of_url_skips_opaque_schemes() {
        assert_eq!(origin_of_url("https://habr.com/ru/articles/"), Some("https://habr.com".to_owned()));
        assert_eq!(origin_of_url("http://localhost:8080/a?b#c"), Some("http://localhost:8080".to_owned()));
        assert_eq!(origin_of_url("file:///tmp/a.html"), None);
        assert_eq!(origin_of_url("about:blank"), None);
        assert_eq!(origin_of_url(""), None);
    }

    #[test]
    fn night_sheet_overrides_a_light_page_after_the_author_sheet() {
        use lumen_dom::Document;

        let mut sheet = lumen_css_parser::parse("body{background-color:#fff;color:#000}");
        // Тот же слот каскада, что у первой сборки: сливается последним.
        sheet.merge_from(lumen_css_parser::parse(css()));

        let mut doc = Document::new();
        let body = doc.create_element(lumen_dom::QualName::html("body"));
        doc.append_child(doc.root(), body);
        let root_style = lumen_layout::style::ComputedStyle::root();
        let style = lumen_layout::style::compute_style(
            &doc,
            body,
            &sheet,
            &root_style,
            Size::new(1024.0, 768.0),
            false,
        );
        let bg = style.background_color.expect("фон body задан ночной таблицей");
        let resolved = bg.to_color_opt().expect("не currentcolor");
        assert!(resolved.r < 40 && resolved.g < 40 && resolved.b < 40, "фон тёмный: {resolved:?}");
        assert!(style.color.r > 150, "текст светлый: {:?}", style.color);
    }
}
