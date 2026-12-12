//! `#autoplayBar` — плашка «Автозапуск заблокирован» (PRISM-21).
//!
//! Движок не стартует `<video>/<audio autoplay>` без разрешения сайта
//! (`lumen_js::popup_policy`, kind `autoplay`): элемент остаётся на паузе, а
//! шелл получает блок из очереди рантайма (`take_autoplay_blocks`) и показывает
//! эту плашку. «Запустить вручную» проигрывает отложенные элементы
//! (`RESUME_BLOCKED_SCRIPT`), «Скрыть» убирает плашку до следующей навигации.
//! Разрешение ставится строкой «Автозапуск видео» в `#permPopover` и
//! запоминается по сайту (`permissions.db`).

/// Состояние `#autoplayBar`.
#[derive(Debug, Default)]
pub(crate) struct AutoplayBar {
    /// Есть незакрытый показанный блок.
    blocked: bool,
    /// Пользователь нажал «Скрыть» — до конца страницы плашка не возвращается.
    dismissed: bool,
}

impl AutoplayBar {
    /// Дренирован хотя бы один блок. `true`, если панель изменилась (нужна
    /// перерисовка хрома).
    pub(crate) fn note_blocked(&mut self, any: bool) -> bool {
        if !any || self.dismissed || self.blocked {
            return false;
        }
        self.blocked = true;
        true
    }

    /// «Скрыть»: плашка уходит и не возвращается до следующей навигации.
    pub(crate) fn dismiss(&mut self) {
        self.blocked = false;
        self.dismissed = true;
    }

    /// «Запустить вручную»: плашка гаснет, но следующая блокировка на этой же
    /// странице покажет её снова.
    pub(crate) fn resume(&mut self) {
        self.blocked = false;
    }

    /// Показана ли плашка (`ChromeModel::autoplay_bar`).
    pub(crate) fn shown(&self) -> bool {
        self.blocked
    }

    /// Страница сменилась: и показ, и «Скрыть» относились к прежней.
    pub(crate) fn reset_page(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_opens_once_and_stays_until_dismiss_or_new_page() {
        let mut bar = AutoplayBar::default();
        assert!(!bar.note_blocked(false), "no block, no change");
        assert!(bar.note_blocked(true));
        assert!(!bar.note_blocked(true), "a second block does not re-open what is already open");
        bar.resume();
        assert!(bar.note_blocked(true), "resume only hides, the next block shows the bar again");
        bar.dismiss();
        assert!(!bar.note_blocked(true), "dismiss lasts until the page changes");
        bar.reset_page();
        assert!(bar.note_blocked(true), "a new page starts fresh");
    }
}
