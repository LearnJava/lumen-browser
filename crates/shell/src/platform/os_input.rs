//! Настоящий ввод уровня ОС через `SendInput` (MCP-TOTAL-S6).
//!
//! Используется только когда окно в режиме `InputMode::Os` (`set_input_mode`):
//! синтетические JS-события заменяются реальными нажатиями, которые Windows
//! доставляет в окно Lumen как обычный ввод — `isTrusted`, user activation,
//! нативные drag/выделение/фокус/IME. События ставятся в очередь ОС одним
//! `SendInput`-батчем на команду; ответ automation уходит сразу после
//! постановки, эффекты доезжают на следующем тике.
//!
//! Только Windows: на остальных платформах API честно отвечает `Err`, режим
//! `os` там неработоспособен (живое окно проекта — Windows).

/// Одно событие OS-ввода. Координаты мыши — физические пиксели экрана
/// (как у `GetCursorPos`/`SendInput` absolute).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsEvent {
    /// Переместить курсор в абсолютную точку экрана (physical px).
    MouseMove {
        /// X экрана, px.
        x: i32,
        /// Y экрана, px.
        y: i32,
    },
    /// Нажать/отпустить левую кнопку мыши в текущей позиции курсора.
    MouseButton {
        /// `true` — down, `false` — up.
        down: bool,
    },
    /// Нажать/отпустить клавишу по виртуальному коду Windows (`VK_*`).
    Key {
        /// Виртуальный код клавиши.
        vk: u16,
        /// `true` — down, `false` — up.
        down: bool,
    },
    /// Ввести один UTF-16 code unit через `KEYEVENTF_UNICODE` — так печатается
    /// любой текст, включая символы вне BMP (пара суррогатов = два события).
    Unicode {
        /// Кодовая единица UTF-16.
        unit: u16,
        /// `true` — down, `false` — up.
        down: bool,
    },
}

/// Поставить батч событий в очередь ввода ОС. События режутся на вызовы
/// `SendInput` по 256 штук — один гигантский массив не нужен даже для
/// длинного `type`. Возвращает число принятых событий или текст ошибки.
#[cfg(target_os = "windows")]
pub fn send(events: &[OsEvent]) -> Result<(), String> {
    imp::send(events)
}

#[cfg(not(target_os = "windows"))]
pub fn send(_events: &[OsEvent]) -> Result<(), String> {
    Err("OS-ввод (SendInput) есть только на Windows".to_owned())
}

/// Текущая позиция курсора в физических пикселях экрана.
#[cfg(target_os = "windows")]
pub fn cursor_pos() -> Option<(i32, i32)> {
    imp::cursor_pos()
}

#[cfg(not(target_os = "windows"))]
pub fn cursor_pos() -> Option<(i32, i32)> {
    None
}

/// Вернуть курсор в точку (восстановление после automation-жеста).
#[cfg(target_os = "windows")]
pub fn set_cursor_pos(x: i32, y: i32) -> bool {
    imp::set_cursor_pos(x, y)
}

#[cfg(not(target_os = "windows"))]
pub fn set_cursor_pos(_x: i32, _y: i32) -> bool {
    false
}

/// `true`, если передний план Windows принадлеж `hwnd` (HWND окна Lumen).
#[cfg(target_os = "windows")]
pub fn is_foreground(hwnd: isize) -> bool {
    imp::is_foreground(hwnd)
}

#[cfg(not(target_os = "windows"))]
pub fn is_foreground(_hwnd: isize) -> bool {
    false
}

/// `true`, если виртуальный код — модификатор (Shift/Ctrl/Alt/Win, обе стороны).
pub fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x10 | 0x11 | 0x12 | // VK_SHIFT / VK_CONTROL / VK_MENU (generic)
        0xA0..=0xA5 |         // VK_LSHIFT..VK_RMENU
        0x5B | 0x5C           // VK_LWIN / VK_RWIN
    )
}

/// Виртуальный код клавиши по DOM `KeyboardEvent.code` (а при его отсутствии —
/// по `key`). `None` — клавиша не распознана: вызывающий решает, уйти ли в
/// `KEYEVENTF_UNICODE` (одиночный символ) или ответить ошибкой.
///
/// Раскладка не учитывается: `SendInput` с `wVk` печатает символ текущей
/// раскладки, как и настоящее нажатие физической клавиши — это и есть смысл
/// OS-режима. Буквы/цифры берутся по DOM-кодам (`KeyA`, `Digit3`), поэтому
/// физическая клавиша соответствует коду, а не символу `key`.
pub fn vk_for_key(key: &str, code: &str) -> Option<u16> {
    vk_for_dom_code(code).or_else(|| vk_for_key_name(key))
}

fn vk_for_dom_code(code: &str) -> Option<u16> {
    let b = code.as_bytes();
    if b.len() == 4 && b[0] == b'K' && b[1] == b'e' && b[2] == b'y' {
        let c = b[3];
        if c.is_ascii_uppercase() {
            return Some(u16::from(c));
        }
    }
    if b.len() == 6 && b[0] == b'D' && b[1] == b'i' && b[2] == b'g' && b[3] == b'i' && b[4] == b't' {
        let c = b[5];
        if c.is_ascii_digit() {
            return Some(u16::from(c));
        }
    }
    if let Some(d) = code.strip_prefix("Numpad") {
        let b = d.as_bytes();
        if b.len() == 1 && b[0].is_ascii_digit() {
            return Some(0x60 + u16::from(b[0] - b'0'));
        }
        return match d {
            "Multiply" => Some(0x6A),
            "Add" => Some(0x6B),
            "Subtract" => Some(0x6D),
            "Decimal" => Some(0x6E),
            "Divide" => Some(0x6F),
            _ => None,
        };
    }
    if let Some(n) = code.strip_prefix('F').and_then(|s| s.parse::<u16>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x6F + n);
    }
    Some(match code {
        "Escape" => 0x1B,
        "Tab" => 0x09,
        "CapsLock" => 0x14,
        "Backspace" => 0x08,
        "Enter" | "NumpadEnter" => 0x0D,
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Pause" => 0x13,
        "PrintScreen" => 0x2C,
        "ScrollLock" => 0x91,
        "NumLock" => 0x90,
        "ContextMenu" => 0x5D,
        "MetaLeft" => 0x5B,
        "MetaRight" => 0x5C,
        "ShiftLeft" => 0xA0,
        "ShiftRight" => 0xA1,
        "ControlLeft" => 0xA2,
        "ControlRight" => 0xA3,
        "AltLeft" => 0xA4,
        "AltRight" => 0xA5,
        // OEM punctuation (US layout): физическая клавиша, а не символ.
        "Minus" => 0xBD,
        "Equal" => 0xBB,
        "BracketLeft" => 0xDB,
        "BracketRight" => 0xDD,
        "Backslash" => 0xDC,
        "Semicolon" => 0xBA,
        "Quote" => 0xDE,
        "Backquote" => 0xC0,
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "IntlBackslash" => 0xE2,
        _ => return None,
    })
}

/// `key` без `code` (MCP `key_down` выводит code сам, но BiDi/ручные вызовы
/// могут прислать только `key`): имена функциональных клавиш → VK.
fn vk_for_key_name(key: &str) -> Option<u16> {
    Some(match key {
        "Escape" => 0x1B,
        "Tab" => 0x09,
        "CapsLock" => 0x14,
        "Backspace" => 0x08,
        "Enter" => 0x0D,
        " " | "Spacebar" | "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Pause" => 0x13,
        "PrintScreen" => 0x2C,
        "ScrollLock" => 0x91,
        "NumLock" => 0x90,
        "ContextMenu" => 0x5D,
        "Meta" | "OS" | "Super" => 0x5B,
        "Shift" => 0xA0,
        "Control" => 0xA2,
        "Alt" => 0xA4,
        _ => {
            let b = key.as_bytes();
            if b.len() == 1 && b[0].is_ascii_uppercase() {
                return Some(u16::from(b[0]));
            }
            if b.len() == 1 && b[0].is_ascii_digit() {
                return Some(u16::from(b[0]));
            }
            return None;
        }
    })
}

#[cfg(target_os = "windows")]
mod imp {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK,
        MOUSEINPUT, SendInput,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetForegroundWindow, GetSystemMetrics, SetCursorPos, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    };

    use super::OsEvent;

    /// `SendInput` принимает до ~1000 событий за вызов; батч automation
    /// режется на куски по 256, чтобы один `type` длинного текста не упирался
    /// в лимит и не держал очередь ввода дольше необходимого.
    const CHUNK: usize = 256;

    pub(super) fn send(events: &[OsEvent]) -> Result<(), String> {
        for chunk in events.chunks(CHUNK) {
            let inputs: Vec<INPUT> = chunk.iter().map(to_input).collect();
            // SAFETY: `inputs` живёт до конца вызова, размер совпадает с
            // размером INPUT этой версии windows-sys.
            let sent = unsafe {
                SendInput(
                    inputs.len() as u32,
                    inputs.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                )
            };
            if sent as usize != inputs.len() {
                return Err(format!("SendInput принял {sent}/{} событий", inputs.len()));
            }
        }
        Ok(())
    }

    fn to_input(ev: &OsEvent) -> INPUT {
        let mut input = INPUT {
            r#type: 0,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: 0, time: 0, dwExtraInfo: 0 },
            },
        };
        match *ev {
            OsEvent::MouseMove { x, y } => {
                input.r#type = INPUT_MOUSE;
                let (vx, vy, vw, vh) = virtual_screen();
                let span_x = (vw - 1).max(1) as i64;
                let span_y = (vh - 1).max(1) as i64;
                let nx = ((i64::from(x) - i64::from(vx)) * 65535 / span_x).clamp(0, 65535) as u32;
                let ny = ((i64::from(y) - i64::from(vy)) * 65535 / span_y).clamp(0, 65535) as u32;
                input.Anonymous.mi = MOUSEINPUT {
                    dx: nx as i32,
                    dy: ny as i32,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                };
            }
            OsEvent::MouseButton { down } => {
                input.r#type = INPUT_MOUSE;
                input.Anonymous.mi = MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: if down { MOUSEEVENTF_LEFTDOWN } else { MOUSEEVENTF_LEFTUP },
                    time: 0,
                    dwExtraInfo: 0,
                };
            }
            OsEvent::Key { vk, down } => {
                input.r#type = INPUT_KEYBOARD;
                input.Anonymous.ki = KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: if down { 0 } else { KEYEVENTF_KEYUP },
                    time: 0,
                    dwExtraInfo: 0,
                };
            }
            OsEvent::Unicode { unit, down } => {
                input.r#type = INPUT_KEYBOARD;
                input.Anonymous.ki = KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | if down { 0 } else { KEYEVENTF_KEYUP },
                    time: 0,
                    dwExtraInfo: 0,
                };
            }
        }
        input
    }

    /// Геометрия виртуального экрана (может быть шире основного при
    /// нескольких мониторах) — база нормализации absolute-координат мыши.
    fn virtual_screen() -> (i32, i32, i32, i32) {
        // SAFETY: GetSystemMetrics — чистое чтение метрик системы.
        unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    }

    pub(super) fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: `p` — валидный POINT, живёт до конца вызова.
        if unsafe { GetCursorPos(&mut p) } != 0 {
            Some((p.x, p.y))
        } else {
            None
        }
    }

    pub(super) fn set_cursor_pos(x: i32, y: i32) -> bool {
        // SAFETY: чистый вызов API; координаты уже в physical px.
        unsafe { SetCursorPos(x, y) != 0 }
    }

    pub(super) fn is_foreground(hwnd: isize) -> bool {
        // SAFETY: GetForegroundWindow не имеет предусловий.
        unsafe { GetForegroundWindow() as isize == hwnd }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_maps_dom_codes() {
        assert_eq!(vk_for_key("a", "KeyA"), Some(0x41));
        assert_eq!(vk_for_key("3", "Digit3"), Some(0x33));
        assert_eq!(vk_for_key("Enter", "NumpadEnter"), Some(0x0D));
        assert_eq!(vk_for_key("F5", "F5"), Some(0x74));
        assert_eq!(vk_for_key("Escape", "Escape"), Some(0x1B));
        assert_eq!(vk_for_key("ArrowLeft", "ArrowLeft"), Some(0x25));
        assert_eq!(vk_for_key("Shift", "ShiftLeft"), Some(0xA0));
        assert_eq!(vk_for_key("Meta", "MetaRight"), Some(0x5C));
        assert_eq!(vk_for_key("x", "IntlBackslash"), Some(0xE2));
    }

    #[test]
    fn vk_falls_back_to_key_name() {
        // key без code: функциональные имена распознаются, одиночные буквы —
        // только заглавные ASCII (строчная 'a' — это текст, не VK).
        assert_eq!(vk_for_key("Escape", ""), Some(0x1B));
        assert_eq!(vk_for_key("Enter", ""), Some(0x0D));
        assert_eq!(vk_for_key("Shift", ""), Some(0xA0));
        assert_eq!(vk_for_key("A", ""), Some(0x41));
        assert_eq!(vk_for_key("a", ""), None);
        assert_eq!(vk_for_key("Ё", ""), None);
        assert_eq!(vk_for_key("Unidentified", "Unidentified"), None);
    }

    #[test]
    fn modifiers_are_recognized() {
        assert!(is_modifier_vk(0xA0));
        assert!(is_modifier_vk(0xA3));
        assert!(is_modifier_vk(0x5B));
        assert!(!is_modifier_vk(0x41));
        assert!(!is_modifier_vk(0x0D));
    }
}
