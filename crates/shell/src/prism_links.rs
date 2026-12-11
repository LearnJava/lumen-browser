//! PRISM-19: двухцветное подчёркивание ссылок — левая половина цвета
//! пространства, правая — цвета аккаунта вкладки (без аккаунта серая).
//!
//! Обе половины — CSS-переменные на самой ссылке, в изолированной таблице
//! каскада (тот же слот, что у ночного режима): цвета едут в вычисленном
//! стиле, поэтому paint режет линию пополам и читает их оттуда
//! (`crates/engine/paint/src/display_list/svg_text_decoration.rs`), а не
//! получает вторым входом билдера display list-а.
//!
//! shortcut: таблица собирается при загрузке страницы — смена пространства или
//! аккаунта перекрашивает подчёркивание со следующей загрузки (карточка Peek
//! читает модель живьём). Когда нужна живая смена без перезагрузки: своя строка
//! в `DynamicCssBase` с флагом готовности — по образцу `night_css`/`night_dirty`.

/// Цвет правой половины, когда у вкладки нет аккаунта.
pub(crate) const NO_ACCOUNT: &str = "#9AA0A6";

/// Цвет левой половины (и подписи пространства в Peek), когда активного
/// пространства нет — тот же серый, каким «Призма» красит рамку вьюпорта
/// (`bind_prism` в `crates/chrome/src/model.rs`).
pub(crate) const NO_WORKSPACE: &str = "#656D76";

/// Таблица для каскада страницы. `!important` — авторский лист не должен
/// перекрашивать половину подчёркивания.
pub(crate) fn css(workspace: &str, account: Option<&str>) -> String {
    format!(
        "a[href], area[href] {{ --lumen-link-ws: {workspace} !important; --lumen-link-acct: {} !important; }}",
        account.unwrap_or(NO_ACCOUNT)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_halves_are_set_from_the_two_colours() {
        let text = css("#8B5CF6", Some("#1F9D55"));
        assert!(text.contains("--lumen-link-ws: #8B5CF6 !important"), "{text}");
        assert!(text.contains("--lumen-link-acct: #1F9D55 !important"), "{text}");
        assert!(text.starts_with("a[href], area[href]"), "{text}");
    }

    #[test]
    fn no_account_paints_the_right_half_grey() {
        let text = css("#8B5CF6", None);
        assert!(text.contains(&format!("--lumen-link-acct: {NO_ACCOUNT} !important")), "{text}");
    }
}
