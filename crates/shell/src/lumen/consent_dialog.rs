//! Диалог согласия пользователя на управление браузером агентом
//! (MCP-STD-S7): chrome-вариант `#dialogBox` «<клиент> запрашивает
//! управление Lumen» с кнопками «Разрешить»/«Отклонить».
//!
//! Запросы приходят от процесс-глобального [`lumen_mcp::consent`]
//! (TCP-поток `--mcp-live-port` или spawn_blocking HTTP-фронта
//! `--mcp-http-port`), а не от JS-потока — колея та же, что у
//! `auth_dialog` (очередь + `AutomationWake` + `about_to_wait`), но
//! отдельная: page-, auth- и consent-диалог не смешиваются и
//! одновременно открытыми не бывают — каждый `poll_*` уступает
//! остальным, а модель выбирает один `#dialogBox`.
//!
//! Ввод: Enter — «Разрешить», Escape — «Отклонить» (полей ввода нет).
//! Соединение ждёт ответа до 60 с (`CONSENT_TIMEOUT`); по таймауту
//! `poll_consent_dialog` закрывает диалог сам — `awaiting` уже `false`,
//! и агент получил отказ.

use crate::*;

/// Открытый consent-диалог: ждущий запрос брокера.
pub(crate) struct ConsentDialog {
    /// Id запроса у `lumen_mcp::consent` — им отвечаем.
    pub(crate) request_id: u64,
    /// Имя клиента из `clientInfo` — для текста диалога.
    pub(crate) client: String,
}

impl Lumen {
    /// Подключает UI-сторону брокера согласия (один раз) и забирает новый
    /// запрос, если ни одного диалога сейчас нет. Зовётся из
    /// `about_to_wait`. Закрывает диалог, чей запрос уже не ждёт
    /// (`awaiting == false` — соединение получило отказ по таймауту).
    pub(crate) fn poll_consent_dialog(&mut self) {
        if !self.consent_dialog_wired {
            self.consent_dialog_wired = true;
            let wake = self.load_proxy.clone();
            lumen_mcp::consent::install_ui(std::sync::Arc::new(move || {
                let _ = wake.send_event(LoadEvent::AutomationWake);
            }));
        }
        if let Some(d) = self.consent_dialog.as_ref()
            && !lumen_mcp::consent::awaiting(d.request_id)
        {
            self.consent_dialog = None;
            self.relayout_chrome_host();
            self.request_redraw();
        }
        if self.consent_dialog.is_some()
            || self.page_dialog.is_some()
            || self.auth_dialog.is_some()
        {
            return;
        }
        if let Some(req) = lumen_mcp::consent::take_pending() {
            self.consent_dialog = Some(ConsentDialog {
                request_id: req.id,
                client: req.client,
            });
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// Модель `#dialogBox` для consent-варианта. Пока диалог не открыт,
    /// возвращает дефолт (закрытый бокс) — вызывающий выбирает его
    /// последним, после page- и auth-диалогов.
    pub(crate) fn consent_dialog_model(&self) -> lumen_chrome::ChromeDialogModel {
        let Some(d) = self.consent_dialog.as_ref() else {
            return lumen_chrome::ChromeDialogModel::default();
        };
        lumen_chrome::ChromeDialogModel {
            open: true,
            title: "Управление браузером".into(),
            message: format!("{} запрашивает управление Lumen.", d.client),
            input: None,
            show_cancel: true,
            ok_label: "Разрешить".into(),
            cancel_label: "Отклонить".into(),
            auth: None,
        }
    }

    /// Закрывает consent-диалог и отвечает брокеру: `allowed` —
    /// «Разрешить», иначе «Отклонить» (соединение получит отказ).
    pub(crate) fn answer_consent_dialog(&mut self, allowed: bool) {
        let Some(d) = self.consent_dialog.take() else { return };
        self.relayout_chrome_host();
        self.request_redraw();
        lumen_mcp::consent::answer(d.request_id, allowed);
        // Следующий запрос из очереди показываем сразу, не дожидаясь тика.
        self.poll_consent_dialog();
    }

    /// Клавиши consent-диалога: Enter — «Разрешить», Escape —
    /// «Отклонить». Как у page-диалога, возвращает `true` всегда, пока
    /// диалог открыт: ввод не уходит странице и хрому.
    pub(crate) fn handle_consent_dialog_key(&mut self, code: KeyCode, key_event: &KeyEvent) -> bool {
        if self.consent_dialog.is_none() {
            return false;
        }
        if key_event.state != ElementState::Pressed {
            return true;
        }
        match code {
            KeyCode::Enter | KeyCode::NumpadEnter => self.answer_consent_dialog(true),
            KeyCode::Escape => self.answer_consent_dialog(false),
            _ => {}
        }
        true
    }
}
