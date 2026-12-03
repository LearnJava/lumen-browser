//! MCP-TOTAL-S6 (вариант A): input-команды automation в режиме
//! `InputMode::Os` уходят не в JS-dispatch, а в настоящий `SendInput` —
//! Windows доставляет их в окно Lumen как обычный ввод (isTrusted, user
//! activation, нативные drag/выделение/фокус/IME).
//!
//! Здесь только маршрутизация и честные ошибки; сама отправка —
//! `crate::platform::os_input`. `wheel`/`scroll` в OS-режиме остаются
//! синтетическими (дизайн §MCP-TOTAL-S6: wheel — trusted DOM-событие плюс
//! маршрутизация скролла, OS-wheel до страницы как DOM-событие не доходит).

use crate::platform::os_input::{self, OsEvent};
use crate::*;
use lumen_driver::{AutomationCommand, AutomationReply, InputMode, Target};

/// `(исходная точка курсора, точка, куда его поставил жест)` — параметры
/// отложенного восстановления после OS-команды.
type CursorRestore = ((i32, i32), (i32, i32));

impl Lumen {
    /// `true`, когда input-команды этого окна должны идти через `SendInput`.
    pub(crate) fn os_input_active(&self) -> bool {
        matches!(self.input_mode, InputMode::Os)
    }

    /// Вызывается в начале `drain_automation_commands` на каждом тике:
    /// settles отложенное восстановление курсора, оставленное прошлой
    /// OS-командой (`click`/`type` сдвигают курсор как побочный эффект).
    /// Курсор возвращаем, только если он всё ещё на целевой точке —
    /// сдвинувший его сам пользователь не отменяет.
    pub(crate) fn maybe_restore_os_cursor(&mut self) {
        let Some((origin, placed)) = self.pending_cursor_restore else {
            return;
        };
        match os_input::cursor_pos() {
            // Курсор доехал до точки, куда его поставил жест, — возвращаем.
            Some(pos) if pos == placed => {
                os_input::set_cursor_pos(origin.0, origin.1);
                self.pending_cursor_restore = None;
            }
            // Ввод ещё не обработан очередью ОС — точка пока исходная,
            // проверим на следующем тике.
            Some(pos) if pos == origin => {}
            // Позиция иная — курсор сдвинул пользователь (или его нет) —
            // не трогаем.
            _ => self.pending_cursor_restore = None,
        }
    }

    /// Точка в CSS px окна (клиентская область) → физические px экрана.
    fn window_css_to_screen(&self, x: f32, y: f32) -> Option<(i32, i32)> {
        let dpr = self
            .renderer
            .as_ref()
            .map_or(1.0_f64, |r| r.scale_factor())
            .max(1e-6);
        let w = self.window.as_ref()?;
        let inner = w.inner_position().ok()?;
        Some((
            inner.x + (f64::from(x) * dpr) as i32,
            inner.y + (f64::from(y) * dpr) as i32,
        ))
    }

    /// Точка content-viewport CSS px (контракт `PointerMove`/`PointerDown`)
    /// → физические px экрана: добавляем `page_offset` (хром над/слева от
    /// контента), как это делает synthetic-ветка.
    fn content_to_screen(&self, x: f32, y: f32) -> Option<(i32, i32)> {
        let (ox, oy) = self.page_offset();
        self.window_css_to_screen(x + ox, y + oy)
    }

    /// HWND OS-окна Lumen (`None` вне Windows).
    fn os_hwnd(&self) -> Option<isize> {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let w = self.window.as_ref()?;
        let handle = w.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }

    /// Предусловия OS-ввода: платформа и foreground. Ошибка — честный текст
    /// для automation-ответа (тихого отката на synthetic нет — решение №5).
    fn os_ready(&self) -> Result<(), String> {
        let Some(hwnd) = self.os_hwnd() else {
            return Err("OS-ввод (SendInput) доступен только на Windows".to_owned());
        };
        if !os_input::is_foreground(hwnd) {
            return Err("окно Lumen не на переднем плане — вызови focus_window".to_owned());
        }
        Ok(())
    }

    /// Отправить батч и при успехе запомнить отложенное восстановление
    /// курсора `(origin, placed)`.
    fn os_run(&mut self, events: &[OsEvent], restore: Option<CursorRestore>) -> AutomationReply {
        match os_input::send(events) {
            Ok(()) => {
                if restore.is_some() {
                    self.pending_cursor_restore = restore;
                }
                AutomationReply::Ack
            }
            Err(e) => AutomationReply::Error(e),
        }
    }

    /// Движение курсора в целевую точку экрана: событие `MouseMove` только
    /// если курсор ещё не там (дизайн: «если точка уже под курсором — не
    /// двигаем»). Возвращает `(origin, placed)` для restore — `None`, когда
    /// двигать не пришлось.
    /// `(события, отложенное восстановление курсора)` — restore `Some`,
    /// только когда курсор реально двигался.
    fn os_move_events(&self, target: (i32, i32)) -> (Vec<OsEvent>, Option<CursorRestore>) {
        let mut events = Vec::with_capacity(1);
        let mut restore = None;
        if let Some(before) = os_input::cursor_pos()
            && before != target
        {
            events.push(OsEvent::MouseMove { x: target.0, y: target.1 });
            restore = Some((before, target));
        }
        (events, restore)
    }

    /// `Click` в OS-режиме: resolve цели → та же hit-проверка, что у
    /// synthetic (честный miss до отправки) → move+down+up. Клик по chrome
    /// дополнительно не разводится: настоящее OS-событие само пройдёт
    /// обычный winit-путь с chrome-first dispatch.
    fn os_click(&mut self, target: &Target) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        let Some(resolved) = self.resolve_automation_target(target) else {
            return AutomationReply::Error("Element not found".to_owned());
        };
        if resolved.node.is_some()
            && let Some(err) = self.automation_hit_mismatch(&resolved)
        {
            return AutomationReply::Error(err);
        }
        let Some(pt) = self.window_css_to_screen(resolved.x, resolved.y) else {
            return AutomationReply::Error("у окна нет OS-позиции для ввода".to_owned());
        };
        let (mut events, restore) = self.os_move_events(pt);
        events.push(OsEvent::MouseButton { down: true });
        events.push(OsEvent::MouseButton { down: false });
        self.os_run(&events, restore)
    }

    /// `Type` в OS-режиме: настоящий клик по цели, если она ещё не в фокусе
    /// (`focused_node` — тот же источник, что обновляет клик), затем текст
    /// через `KEYEVENTF_UNICODE`.
    fn os_type(&mut self, target: &Target, text: &str) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        let Some(resolved) = self.resolve_automation_target(target) else {
            return AutomationReply::Error("Element not found".to_owned());
        };
        let needs_click = match (resolved.node, self.focused_node) {
            (Some(a), Some(b)) => a != b,
            _ => true,
        };
        let mut events = Vec::new();
        let mut restore = None;
        if needs_click {
            if resolved.node.is_some()
                && let Some(err) = self.automation_hit_mismatch(&resolved)
            {
                return AutomationReply::Error(err);
            }
            let Some(pt) = self.window_css_to_screen(resolved.x, resolved.y) else {
                return AutomationReply::Error("у окна нет OS-позиции для ввода".to_owned());
            };
            let (mut click_events, click_restore) = self.os_move_events(pt);
            click_events.push(OsEvent::MouseButton { down: true });
            click_events.push(OsEvent::MouseButton { down: false });
            events.append(&mut click_events);
            restore = click_restore;
        }
        push_unicode_text(&mut events, text);
        self.os_run(&events, restore)
    }

    /// `PointerMove`: курсор в точку content-viewport. Без restore —
    /// явная команда курсора, а не побочный эффект.
    fn os_pointer_move(&mut self, x: f32, y: f32) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        let Some(pt) = self.content_to_screen(x, y) else {
            return AutomationReply::Error("у окна нет OS-позиции для ввода".to_owned());
        };
        let (events, _) = self.os_move_events(pt);
        self.os_run(&events, None)
    }

    /// `PointerDown`: move (если нужно) + левый down; состояние кнопки
    /// запоминается для `release_actions` и запрета смены режима.
    fn os_pointer_down(&mut self, x: f32, y: f32) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        let Some(pt) = self.content_to_screen(x, y) else {
            return AutomationReply::Error("у окна нет OS-позиции для ввода".to_owned());
        };
        let (mut events, _) = self.os_move_events(pt);
        events.push(OsEvent::MouseButton { down: true });
        let reply = self.os_run(&events, None);
        if matches!(reply, AutomationReply::Ack) {
            self.os_button_down = true;
        }
        reply
    }

    /// `PointerUp`: левый up. Состояние кнопки сбрасывается и при том,
    /// что событие могло не уйти (ошибка send) — зажатой её не оставляем.
    fn os_pointer_up(&mut self) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        self.os_button_down = false;
        self.os_run(&[OsEvent::MouseButton { down: false }], None)
    }

    /// `Key` в OS-режиме: DOM `code`/`key` → VK → `SendInput`. Модификаторы
    /// запоминаются в `os_held_mods`; односоставный `key` без VK — Unicode.
    fn os_key(&mut self, key: &str, code: &str, down: bool) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        match os_input::vk_for_key(key, code) {
            Some(vk) => {
                let reply = self.os_run(&[OsEvent::Key { vk, down }], None);
                if matches!(reply, AutomationReply::Ack)
                    && os_input::is_modifier_vk(vk)
                {
                    if down {
                        if !self.os_held_mods.contains(&vk) {
                            self.os_held_mods.push(vk);
                        }
                    } else {
                        self.os_held_mods.retain(|&m| m != vk);
                    }
                }
                reply
            }
            None => {
                // Одиночный символ без VK — печатаем Unicode'ом; keyup для
                // него бессмыслен (пары down+up уходят сразу).
                let mut chars = key.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) if down => {
                        let mut events = Vec::new();
                        push_unicode_text(&mut events, &ch.to_string());
                        self.os_run(&events, None)
                    }
                    (Some(_), None) => AutomationReply::Ack,
                    _ => AutomationReply::Error(format!("неизвестная клавиша: key={key:?} code={code:?}")),
                }
            }
        }
    }

    /// `TypeFocused`: текст в уже сфокусированный элемент — только
    /// `KEYEVENTF_UNICODE`, без клика.
    fn os_type_focused(&mut self, text: &str) -> AutomationReply {
        if let Err(e) = self.os_ready() {
            return AutomationReply::Error(e);
        }
        let mut events = Vec::new();
        push_unicode_text(&mut events, text);
        self.os_run(&events, None)
    }

    /// `ReleaseActions`: отпускает и OS-состояние (кнопка + модификаторы,
    /// которые зажал `SendInput`), и JS-состояние synthetic-армов — в
    /// смешанном режиме безопаснее всего. Foreground не требуется: это
    /// восстановление, а не новый ввод.
    fn os_release_actions(&mut self) -> AutomationReply {
        self.release_automation_pointer();
        self.release_automation_modifiers();
        let mut events = Vec::new();
        if self.os_button_down {
            events.push(OsEvent::MouseButton { down: false });
            self.os_button_down = false;
        }
        for vk in self.os_held_mods.drain(..) {
            events.push(OsEvent::Key { vk, down: false });
        }
        if events.is_empty() {
            return AutomationReply::Ack;
        }
        self.os_run(&events, None)
    }

    /// Переключение `input_mode` (MCP `set_input_mode` → `SetInputMode`).
    /// Отказ при зажатом вводе — synthetic (`automation_button_down`,
    /// `injected_modifiers`) или OS (`os_button_down`, `os_held_mods`).
    pub(crate) fn set_input_mode(&mut self, mode: InputMode) -> AutomationReply {
        if mode != self.input_mode
            && input_held_for_mode_switch(
                self.automation_button_down.is_some(),
                self.injected_modifiers,
                self.os_button_down,
                &self.os_held_mods,
            )
        {
            return AutomationReply::Error(
                "нельзя сменить режим ввода при зажатых кнопках/модификаторах — сначала release_actions"
                    .to_owned(),
            );
        }
        self.input_mode = mode;
        AutomationReply::Ack
    }

    /// Если команда — input и режим OS, обрабатывает её через `SendInput` и
    /// возвращает ответ; `None` — команда не input (идёт обычным путём).
    pub(crate) fn dispatch_os_input(&mut self, cmd: &AutomationCommand) -> Option<AutomationReply> {
        let reply = match cmd {
            AutomationCommand::Click(target) => self.os_click(target),
            AutomationCommand::Type(target, text) => self.os_type(target, text),
            AutomationCommand::PointerMove { x, y } => self.os_pointer_move(*x, *y),
            AutomationCommand::PointerDown { x, y } => self.os_pointer_down(*x, *y),
            AutomationCommand::PointerUp => self.os_pointer_up(),
            AutomationCommand::Key { key, code, down } => self.os_key(key, code, *down),
            AutomationCommand::TypeFocused(text) => self.os_type_focused(text),
            AutomationCommand::ReleaseActions => self.os_release_actions(),
            _ => return None,
        };
        Some(reply)
    }
}

/// `true`, когда смена режима ввода должна быть отклонена: что-то зажато —
/// synthetic-кнопка/модификаторы или OS-кнопка/модификаторы (дизайн
/// MCP-TOTAL-S6 «Смешение»). Чистая функция — покрыта тестами без `Lumen`.
fn input_held_for_mode_switch(
    synthetic_button: bool,
    synthetic_mods: u8,
    os_button: bool,
    os_mods: &[u16],
) -> bool {
    synthetic_button || synthetic_mods != 0 || os_button || !os_mods.is_empty()
}

/// Дописать текст в батч как последовательность `KEYEVENTF_UNICODE`
/// down/up пар — по одной на UTF-16 code unit (символы вне BMP дают пару
/// суррогатов, как у настоящей клавиатуры).
fn push_unicode_text(events: &mut Vec<OsEvent>, text: &str) {
    for unit in text.encode_utf16() {
        events.push(OsEvent::Unicode { unit, down: true });
        events.push(OsEvent::Unicode { unit, down: false });
    }
}

#[cfg(test)]
mod tests {
    use super::input_held_for_mode_switch;

    #[test]
    fn mode_switch_allowed_when_nothing_held() {
        assert!(!input_held_for_mode_switch(false, 0, false, &[]));
    }

    #[test]
    fn mode_switch_refused_on_any_held_input() {
        // Synthetic-ветка.
        assert!(input_held_for_mode_switch(true, 0, false, &[]));
        assert!(input_held_for_mode_switch(false, 1, false, &[]));
        // OS-ветка.
        assert!(input_held_for_mode_switch(false, 0, true, &[]));
        assert!(input_held_for_mode_switch(false, 0, false, &[0x11]));
    }
}
