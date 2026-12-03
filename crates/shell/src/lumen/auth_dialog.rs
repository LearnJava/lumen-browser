//! Auth-диалог HTTP credentials (HTTP-AUTH-LIVE-1): вариант `#dialogBox`
//! с двумя полями — имя пользователя и пароль (рисуется `*`).
//!
//! Запросы приходят от процесс-глобального [`crate::auth_provider`]
//! (fetch-потоки на 401), а не от JS-потока, поэтому колея та же, что у
//! `lumen_js::dialog` (очередь + `AutomationWake` + `about_to_wait`), но
//! отдельная: page-диалоги и auth-диалог не смешиваются, и одновременно
//! открыт быть не могут — каждый `poll_*` уступает другому.
//!
//! Ввод: Tab/клик по полю — фокус, Enter — «Войти», Escape — «Отмена»,
//! текст — в поле с фокусом. «Отмена» → `None` → 401 рендерится как
//! сегодня, без retry.

use crate::*;
use crate::auth_provider::SessionAuthProvider;
use lumen_chrome::ChromeAuthModel;
use lumen_core::ext::HttpCredentials;

/// Какое поле auth-диалога в фокусе.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthField {
    Username,
    Password,
}

/// Решение [`AuthDialog::apply_key`] по нажатой клавише.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthKey {
    /// Enter — «Войти»: ответить creds.
    Submit,
    /// Escape — «Отмена»: ответить `None`.
    Cancel,
    /// Поля изменились — перерисовать chrome.
    Changed,
    /// Клавиша проглочена модалкой без эффекта.
    Ignored,
}

/// Открытый auth-диалог: запрос провайдера + введённые значения.
pub(crate) struct AuthDialog {
    /// Id запроса у `SessionAuthProvider` — им отвечаем.
    pub(crate) request_id: u64,
    /// Challenge сервера (для модели и повторного показа).
    pub(crate) challenge: lumen_core::ext::HttpAuthChallenge,
    pub(crate) username: String,
    pub(crate) password: String,
    pub(crate) focus: AuthField,
}

impl AuthDialog {
    /// Пароль для модели: звёздочка на каждый символ, сам текст не уходит
    /// в chrome-модель — она рисует то, что ей дали.
    fn masked_password(&self) -> String {
        "•".repeat(self.password.chars().count())
    }

    /// Решение по клавише (Pressed): Enter — Submit, Escape — Cancel,
    /// Tab — переключить фокус, Backspace — стереть символ, текст — в поле
    /// с фокусом. `allow_text` — `false` при зажатом Ctrl (шорткаты не
    /// должны печатать в поля). Чистая функция состояния — тестируется без
    /// `Lumen`.
    fn apply_key(&mut self, code: KeyCode, text: Option<&str>, allow_text: bool) -> AuthKey {
        match code {
            KeyCode::Enter | KeyCode::NumpadEnter => AuthKey::Submit,
            KeyCode::Escape => AuthKey::Cancel,
            KeyCode::Tab => {
                self.focus = if self.focus == AuthField::Username {
                    AuthField::Password
                } else {
                    AuthField::Username
                };
                AuthKey::Changed
            }
            KeyCode::Backspace => {
                self.field_mut().pop();
                AuthKey::Changed
            }
            _ if allow_text
                && let Some(text) = text
                && !text.is_empty()
                && !text.chars().any(char::is_control) =>
            {
                self.field_mut().push_str(text);
                AuthKey::Changed
            }
            _ => AuthKey::Ignored,
        }
    }

    /// Текст без `PhysicalKey::Code` (MCP-TOTAL-S6 OS-режим,
    /// `KEYEVENTF_UNICODE`) — в поле с фокусом. `false`, если диалог не
    /// открыт.
    fn push_text(&mut self, text: &str) -> bool {
        if text.is_empty() || text.chars().any(char::is_control) {
            return true;
        }
        self.field_mut().push_str(text);
        true
    }

    fn field_mut(&mut self) -> &mut String {
        match self.focus {
            AuthField::Username => &mut self.username,
            AuthField::Password => &mut self.password,
        }
    }
}

impl Lumen {
    /// Подключает UI-сторону провайдера (один раз) и забирает новый запрос,
    /// если auth-диалога и page-диалога сейчас нет. Зовётся из `about_to_wait`.
    pub(crate) fn poll_auth_dialog(&mut self) {
        if !self.auth_dialog_wired {
            self.auth_dialog_wired = true;
            let wake = self.load_proxy.clone();
            SessionAuthProvider::install_ui(std::sync::Arc::new(move || {
                let _ = wake.send_event(LoadEvent::AutomationWake);
            }));
        }
        if self.auth_dialog.is_some() || self.page_dialog.is_some() {
            return;
        }
        if let Some(req) = SessionAuthProvider::take_pending() {
            self.auth_dialog = Some(AuthDialog {
                request_id: req.id,
                challenge: req.challenge,
                username: String::new(),
                password: String::new(),
                focus: AuthField::Username,
            });
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// Модель `#dialogBox` для auth-варианта. Пока auth-диалог не открыт,
    /// возвращает дефолт (закрытый бокс) — вызывающий выбирает
    /// page-диалог первым.
    pub(crate) fn auth_dialog_model(&self) -> lumen_chrome::ChromeDialogModel {
        let Some(d) = self.auth_dialog.as_ref() else {
            return lumen_chrome::ChromeDialogModel::default();
        };
        let realm_msg = if d.challenge.realm.is_empty() {
            "Сервер требует имя пользователя и пароль.".to_owned()
        } else {
            format!("Область: {}", d.challenge.realm)
        };
        lumen_chrome::ChromeDialogModel {
            open: true,
            title: d.challenge.origin.clone(),
            message: realm_msg,
            input: None,
            show_cancel: true,
            ok_label: "Войти".into(),
            cancel_label: "Отмена".into(),
            auth: Some(ChromeAuthModel {
                username: d.username.clone(),
                password_masked: d.masked_password(),
                username_focused: d.focus == AuthField::Username,
            }),
        }
    }

    /// Закрывает auth-диалог и отвечает провайдеру: `accepted` — creds из
    /// полей (кэшируются по challenge), иначе `None` → 401 как сегодня.
    pub(crate) fn answer_auth_dialog(&mut self, accepted: bool) {
        let Some(d) = self.auth_dialog.take() else { return };
        self.relayout_chrome_host();
        self.request_redraw();
        let creds = accepted.then_some(HttpCredentials {
            username: d.username,
            password: d.password,
        });
        SessionAuthProvider::answer(d.request_id, creds);
    }

    /// Клик по полю auth-диалога (`dialog-focus-user`/`dialog-focus-pass`).
    pub(crate) fn focus_auth_field(&mut self, field: AuthField) {
        let Some(d) = self.auth_dialog.as_mut() else { return };
        if d.focus != field {
            d.focus = field;
            self.relayout_chrome_host();
            self.request_redraw();
        }
    }

    /// Клавиши auth-диалога: Enter — «Войти», Esc — «Отмена», Tab — фокус,
    /// Backspace/текст — в поле с фокусом. Как у page-диалога, возвращает
    /// `true` всегда, пока диалог открыт: ввод не уходит странице и хрому.
    pub(crate) fn handle_auth_dialog_key(&mut self, code: KeyCode, key_event: &KeyEvent) -> bool {
        let Some(d) = self.auth_dialog.as_mut() else { return false };
        if key_event.state != ElementState::Pressed {
            return true;
        }
        match d.apply_key(code, key_event.text.as_deref(), !self.modifiers.control_key()) {
            AuthKey::Submit => self.answer_auth_dialog(true),
            AuthKey::Cancel => self.answer_auth_dialog(false),
            AuthKey::Changed => {
                self.relayout_chrome_host();
                self.request_redraw();
            }
            AuthKey::Ignored => {}
        }
        true
    }

    /// Текст от клавиши без `PhysicalKey::Code` (MCP-TOTAL-S6 OS-режим,
    /// `KEYEVENTF_UNICODE`) — в поле с фокусом. Зовётся из `keyboard.rs` до
    /// `inject_char`: иначе OS-ввод печатал бы в страницу под модалкой.
    /// `true`, пока auth-диалог открыт (текст проглочен модалкой).
    pub(crate) fn handle_auth_dialog_text(&mut self, text: &str) -> bool {
        let Some(d) = self.auth_dialog.as_mut() else { return false };
        if d.push_text(text) {
            self.relayout_chrome_host();
            self.request_redraw();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> AuthDialog {
        AuthDialog {
            request_id: 1,
            challenge: lumen_core::ext::HttpAuthChallenge {
                origin: "http://localhost:9".into(),
                realm: "r".into(),
                scheme: lumen_core::ext::HttpAuthScheme::Basic,
            },
            username: String::new(),
            password: String::new(),
            focus: AuthField::Username,
        }
    }

    #[test]
    fn tab_toggles_focus_and_enter_submits() {
        let mut d = dialog();
        assert_eq!(d.apply_key(KeyCode::Tab, None, true), AuthKey::Changed);
        assert_eq!(d.focus, AuthField::Password);
        assert_eq!(d.apply_key(KeyCode::Tab, None, true), AuthKey::Changed);
        assert_eq!(d.focus, AuthField::Username);
        assert_eq!(d.apply_key(KeyCode::Enter, None, true), AuthKey::Submit);
        assert_eq!(d.apply_key(KeyCode::Escape, None, true), AuthKey::Cancel);
    }

    #[test]
    fn text_goes_to_focused_field_and_mask_grows() {
        let mut d = dialog();
        assert_eq!(d.apply_key(KeyCode::KeyU, Some("ann"), true), AuthKey::Changed);
        assert_eq!(d.username, "ann");
        assert_eq!(d.apply_key(KeyCode::Tab, None, true), AuthKey::Changed);
        assert_eq!(d.apply_key(KeyCode::KeyP, Some("секрет"), true), AuthKey::Changed);
        assert_eq!(d.password, "секрет");
        assert_eq!(d.masked_password(), "••••••");
        assert_eq!(d.apply_key(KeyCode::Backspace, None, true), AuthKey::Changed);
        assert_eq!(d.password, "секре");
    }

    #[test]
    fn control_and_control_chars_do_not_type() {
        let mut d = dialog();
        assert_eq!(d.apply_key(KeyCode::KeyA, Some("x"), false), AuthKey::Ignored);
        assert_eq!(d.username, "");
        assert_eq!(d.apply_key(KeyCode::KeyA, Some("\u{1}"), true), AuthKey::Ignored);
        assert!(d.push_text(""));
        assert_eq!(d.username, "");
    }
}
