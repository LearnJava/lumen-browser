//! What a key press does before it can become text: the shell's key dispatch.
//!
//! `handle_key` is the single winit `KeyboardInput` entry point. It walks the
//! chrome front to back - overlays and panels first (each of
//! [`super::panel_keys`] answers "did this panel consume the key"), then the
//! address bar, then the page - so a shortcut can never reach the page behind
//! an open panel. Only what nothing above claimed becomes text, which is the
//! job of [`super::text_input`].
//!
//! SPLIT-SH6 (2026-08-27): moved verbatim out of `main.rs`. Behaviour and the
//! method body are unchanged; only the module path and the visibility of
//! `handle_key` differ.

use crate::*;
use super::text_input::{clipboard_op_for, history_op_for};

impl Lumen {
    /// PRISM-10: единственная точка включения/выключения vim: Ctrl+Alt+V,
    /// команда палитры и тумблер в настройках идут сюда, чтобы подпись
    /// «Normal/Insert/Выкл» в строке статуса и запись в settings.db не
    /// разъезжались.
    pub(crate) fn set_vim_mode(&mut self, on: bool) {
        self.vim_mode = on.then(input::vim::VimMode::new);
        if let Err(e) = self.settings_store.set_vim_mode(on) {
            eprintln!("vim: не удалось запомнить режим ввода: {e}");
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    /// PRISM-8: одна точка смены режима cookie-баннеров — Ctrl+Shift+K, строка
    /// настроек и команда палитры идут сюда, чтобы подпись строки и запись в
    /// `settings.db` не разъезжались. Новый режим действует со следующей загрузки.
    pub(crate) fn set_cookie_banner_mode(&mut self, mode: lumen_core::CookieBannerMode) {
        self.cookie_banner_mode = mode;
        if let Err(e) = self.settings_store.set_cookie_banner_mode(mode.as_str()) {
            eprintln!("cookie-banner: не удалось запомнить режим: {e}");
        }
        self.relayout_chrome_host();
        self.request_redraw();
    }

    #[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
    pub(crate) fn handle_key(&mut self, event_loop: &MainHandle<'_>, key_event: &KeyEvent) {
        // UX-CARET: typing (or any key) restarts the visible blink phase.
        if key_event.state == ElementState::Pressed {
            self.caret_restart();
            self.frustration_key();
        }
        // UX-CAPSLOCK: a Caps Lock press or an Alt+Shift layout switch changes the
        // badges over a focused password field; repaint now, not at the next blink.
        if self.focused_node.is_some_and(|nid| self.focused_field_snapshot.secret(nid)) {
            self.request_redraw();
        }
        if key_event.state != ElementState::Pressed {
            // UX-PAGE-KEYDOWN: a key the page saw go down owes it the `keyup`.
            if let PhysicalKey::Code(code) = key_event.physical_key {
                self.page_keyup(code, key_event);
            }
            return;
        }
        // GAP-LAYOUTSHIFT: mark real user input for the CLS `had_input` flag
        // (Layout Instability L1 §3), same as `on_mouse_input`'s press branch.
        self.last_input_epoch_s = self.epoch.elapsed().as_secs_f32();
        let PhysicalKey::Code(physical) = key_event.physical_key else {
            // MCP-TOTAL-S6: `KEYEVENTF_UNICODE` (OS-режим `type`) не несёт
            // физического кода — winit собирает такие нажатия в `text` без
            // `PhysicalKey::Code`. Скармливаем текст полю тем же путём, что
            // синтетический `Type` (`keydown` → `beforeinput`/`input` →
            // `keyup`); у настоящей клавиатуры этой ветки не бывает.
            // HTTP-AUTH-LIVE-1: текст идёт в auth-диалог, если он открыт —
            // иначе OS-ввод печатал бы в страницу под модалкой.
            if let Some(text) = key_event.text.as_ref()
                && self.handle_auth_dialog_text(text)
            {
                return;
            }
            if let Some(text) = key_event.text.as_ref() {
                for ch in text.chars() {
                    self.inject_char(ch);
                }
            }
            return;
        };
        // UX-HOTKEYS-LAYOUT: every browser-side shortcut table below sees the
        // Latin key of the active layout (physical position as the fallback);
        // only the page-facing `keydown` keeps the physical key.
        let code = shortcut_code(physical, key_event);

        // UX-DIALOGS: модальный диалог страницы забирает весь ввод.
        if self.handle_page_dialog_key(code, key_event, event_loop) {
            return;
        }

        // HTTP-AUTH-LIVE-1: auth-диалог credentials — тот же приоритет, что
        // у page-диалога; одновременно открытыми не бывают.
        if self.handle_auth_dialog_key(code, key_event) {
            return;
        }

        // MCP-STD-S7: consent-диалог управления — последний из модалок
        // `#dialogBox`; одновременно открытыми с остальными не бывают.
        if self.handle_consent_dialog_key(code, key_event) {
            return;
        }

        // Командная палитра — модальный overlay: пока открыта, перехватывает все
        // клавиши (Esc/Enter/↑/↓/Backspace/печать). Ctrl+K (toggle) пропускается
        // в глобальный keybinding-путь ниже, чтобы закрыть палитру.
        if self.command_palette.visible
            && !(code == KeyCode::KeyK && self.modifiers == ModifiersState::CONTROL)
            && self.handle_palette_key(code, key_event, event_loop)
        {
            return;
        }

        // Адресная строка (Ctrl+L) перехватывает ввод первой: Esc=close,
        // Enter=navigate, Backspace=удалить символ, иначе — текст URL.
        if self.address_bar.is_open() {
            self.handle_address_bar_key(code, key_event, event_loop);
            return;
        }

        // Когда find bar открыт — все клавиши идут в него: ввод символов,
        // Esc=close, Backspace=стирание, Enter/F3=next (Shift=prev). Это не
        // даёт случайно сработать Esc=Exit или Ctrl+R=Reload в момент поиска.
        if self.find.is_open() {
            self.handle_find_key(code, key_event);
            return;
        }

        // PRISM-3: открыт ряд переименования аккаунта — все клавиши идут в
        // буфер: Esc=отмена, Backspace=стирание, Enter=сохранить, иначе текст.
        if self.acct_rename.is_some() {
            self.handle_account_rename_key(code, key_event);
            return;
        }

        // Hint-режим: все клавиши идут в него пока активен.
        // Esc=close, буква=сужение/активация хинта.
        if self.hint.is_active() {
            self.handle_hint_key(code, key_event);
            return;
        }

        // Bookmark panel search box: when focused, printable input + Backspace +
        // Esc route to the search query. Modified keys (Ctrl/Cmd) fall through so
        // global shortcuts (e.g. Ctrl+Shift+O to close) keep working.
        if self.bookmark_panel.visible
            && self.bookmark_panel.search_active
            && self.handle_bookmark_key(code, key_event)
        {
            return;
        }

        // History panel search box: printable input + Backspace + Esc route here.
        // Arrow keys scroll the list. Modified keys fall through for global shortcuts.
        if self.history_panel.visible && self.handle_history_key(code, key_event) {
            return;
        }

        // Note viewer overlay: Escape closes it.
        if self.note_viewer.visible && code == KeyCode::Escape && !key_event.repeat {
            self.note_viewer.close();
            self.relayout_chrome_host();
            self.request_redraw();
            return;
        }

        // ph3-tls-hardening A6: cert interstitial blocks all other input
        // while shown — Escape dismisses it ("Back"; the failed navigation's
        // error stays settled, same as any other `LoadError`), Enter
        // triggers "Proceed anyway" (records the session bypass + retries).
        // The same two actions are the `#securityBox` buttons (UX-SECURITY-UI).
        if self.cert_interstitial.visible && !key_event.repeat {
            if code == KeyCode::Escape {
                self.cert_interstitial.close();
                self.relayout_chrome_host();
                self.request_redraw();
                return;
            }
            if code == KeyCode::Enter {
                self.proceed_cert_interstitial();
                self.request_redraw();
                return;
            }
        }

        // AI panel input: printable text, Backspace, Enter. Ctrl/Meta fall through.
        if self.ai_panel.visible && self.handle_ai_panel_key(code, key_event) {
            return;
        }

        // Settings panel text inputs + Esc. Modified keys fall through for global shortcuts.
        if self.print_panel.visible && self.handle_print_key(code, key_event) {
            return;
        }
        if self.settings_panel.visible && self.handle_settings_key(code, key_event) {
            return;
        }

        // Keyboard shortcuts panel — capture any keypress when rebinding (§D-4).
        if self.shortcuts_panel.visible && self.handle_shortcuts_key(code, key_event) {
            return;
        }

        // Vim keybinding mode: intercept navigation keys in Normal state.
        // In Insert state, PassThrough falls through to the keybinding table.
        if let Some(ref mut vm) = self.vim_mode {
            let action = vm.feed(code, self.modifiers);
            match action {
                input::vim::VimAction::PassThrough => {} // fall through below
                input::vim::VimAction::Consumed => return,
                input::vim::VimAction::Deactivate => {
                    self.set_vim_mode(false);
                    return;
                }
                input::vim::VimAction::EnterInsert | input::vim::VimAction::ExitInsert => {
                    // PRISM-10: подпись в строке статуса различает Normal и Insert.
                    self.relayout_chrome_host();
                    self.request_redraw();
                    return;
                }
                input::vim::VimAction::ScrollDown => {
                    self.scroll_active_pane(LINE_STEP_CSS_PX);
                    return;
                }
                input::vim::VimAction::ScrollUp => {
                    self.scroll_active_pane(-LINE_STEP_CSS_PX);
                    return;
                }
                input::vim::VimAction::ScrollHalfPageDown => {
                    let half = self.viewport_height_css() * 0.5;
                    self.scroll_active_pane(half);
                    return;
                }
                input::vim::VimAction::ScrollHalfPageUp => {
                    let half = self.viewport_height_css() * 0.5;
                    self.scroll_active_pane(-half);
                    return;
                }
                input::vim::VimAction::ScrollTop => {
                    self.scroll_active_pane_to(0.0);
                    return;
                }
                input::vim::VimAction::ScrollBottom => {
                    self.scroll_active_pane_to(f32::INFINITY);
                    return;
                }
                input::vim::VimAction::OpenFind => {
                    self.hint.close();
                    self.find.open();
                    self.relayout_chrome_host();
                    self.request_redraw();
                    return;
                }
                input::vim::VimAction::OpenHints | input::vim::VimAction::OpenHintsNewTab => {
                    if let (Some(lb), Some(src)) =
                        (self.layout_box.as_ref(), self.layout_source.as_ref())
                    {
                        let doc = src.document.lock().unwrap();
                        let elements = lumen_layout::collect_clickable_elements(lb, &doc);
                        drop(doc);
                        if !elements.is_empty() {
                            self.hint.open(elements);
                            self.request_redraw();
                        }
                    }
                    return;
                }
                input::vim::VimAction::Copy => {
                    // Copy the current page URL to the OS clipboard (task #26).
                    if let Some(url) = self.source.url_str() {
                        use lumen_core::ext::ClipboardProvider;
                        platform::clipboard::PlatformClipboard.write_text(url);
                        eprintln!("[vim] copy URL: {url}");
                    }
                    return;
                }
                input::vim::VimAction::HistoryBack => {
                    self.navigate_back();
                    return;
                }
                input::vim::VimAction::HistoryForward => {
                    self.navigate_forward();
                    return;
                }
            }
        }

        // Pointer Lock API (W3C Pointer Lock L2 §6.7): Escape releases pointer lock.
        // Must be processed before fullscreen so a locked pointer in fullscreen exits
        // lock first, letting a second Escape then exit fullscreen.
        #[cfg(feature = "v8")]
        if lumen_js::pointer_lock::is_pointer_locked()
            && code == KeyCode::Escape
            && self.modifiers.is_empty()
            && !key_event.repeat
        {
            lumen_js::pointer_lock::exit_pointer_lock();
            // Apply OS cursor release immediately (don't wait for about_to_wait).
            if let Some(window) = self.window.as_ref() {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
            }
            // Dispatch pointerlockchange so document.pointerLockElement clears in
            // JS. ADR-016 M2.2c-2d: fire-and-forget void eval через маршрутизатор —
            // под флагом off-UI-thread, без флага байт-идентично.
            route_eval_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                "document.dispatchEvent(new Event('pointerlockchange'))".to_string(),
            );
            return;
        }

        // Fullscreen API (WHATWG Fullscreen §4.6): Escape always exits fullscreen first.
        // If we are fullscreen and the user presses Escape (no repeat, no mods), exit
        // fullscreen before processing any other shortcut.
        if self.fullscreen_nid.is_some()
            && code == KeyCode::Escape
            && self.modifiers.is_empty()
            && !key_event.repeat
        {
            self.fullscreen_nid = None;
            let prev = self.window.as_ref().map(|w| {
                w.set_fullscreen(None);
                w.inner_size()
            });
            if let Some(prev) = prev {
                self.arm_fullscreen_resize(prev);
            }
            // Notify JS so fullscreenchange fires and document.fullscreenElement clears.
            // ADR-016 M2.2c-2d: fire-and-forget void eval через маршрутизатор — под
            // флагом off-UI-thread, без флага (по умолчанию) байт-идентично прежнему
            // `js.eval_js(…)` (при отсутствующем хэндле — no-op, как прежний `if let`).
            #[cfg(feature = "v8")]
            route_eval_js(
                self.engine_thread.as_ref(),
                self.js_ctx.as_ref(),
                "if(typeof _lumen_notify_fullscreen_exit==='function')_lumen_notify_fullscreen_exit()"
                    .to_string(),
            );
            return;
        }

        // CC-4: Escape closes the tab context menu before any other handling.
        if self.tab_context_menu.is_open()
            && code == KeyCode::Escape
            && self.modifiers.is_empty()
            && !key_event.repeat
        {
            self.tab_context_menu.close();
            self.relayout_chrome_host();
            self.request_redraw();
            return;
        }

        // PRISM-16: Escape dismisses the tab hover preview card.
        if self.tab_preview_open.is_some()
            && code == KeyCode::Escape
            && self.modifiers.is_empty()
            && !key_event.repeat
        {
            self.close_tab_preview();
            return;
        }

        // PRISM-19: Escape снимает Peek-карточку ссылки.
        if self.link_peek_open.is_some()
            && code == KeyCode::Escape
            && !key_event.repeat
        {
            self.close_link_peek();
            return;
        }

        // P3-spell срез 3: Escape closes the page spell suggestion menu.
        if self.page_context_menu.is_open()
            && code == KeyCode::Escape
            && self.modifiers.is_empty()
            && !key_event.repeat
        {
            self.page_context_menu.close();
            self.relayout_chrome_host();
            self.request_redraw();
            return;
        }

        // Focus mode (task #25): while active, Escape exits focus mode instead of
        // quitting the app. Ctrl+Shift+F falls through to the keybinding table so
        // it can toggle focus mode off.
        if self.focus.active
            && code == KeyCode::Escape
            && self.modifiers.is_empty()
            && !key_event.repeat
        {
            self.focus.exit();
            self.relayout_chrome_host();
            self.request_redraw();
            return;
        }

        // UX-PAGE-KEYDOWN: from here on the key is the page's to see first. A
        // handler that cancels `keydown` stops every default action below —
        // scrolling, hint mode, caret movement, typing, Tab focus.
        //
        // Keyboard modality for `:focus-visible` (CSS UI L4 §3.3): a key
        // that reaches the page marks the last interaction as keyboard.
        // Pointer presses clear it (`click.rs`), programmatic `focus()`
        // preserves it (the `about_to_wait` focus-request branch).
        // `set_focus_modality` queues the engine-thread mirror update BEFORE
        // the key events below dispatch, so a same-tick `getComputedStyle`
        // inside a `keydown` handler already sees keyboard modality.
        // Modifier-only presses are `RawKeyDown` in Chromium's event model and
        // do NOT flip `:focus-visible` modality — a bare Ctrl/Shift/Alt press
        // keeps the pointer modality (WPT `focus-visible-012`).
        let modifier_only = matches!(
            key_event.logical_key,
            winit::keyboard::Key::Named(
                winit::keyboard::NamedKey::Shift
                    | winit::keyboard::NamedKey::Control
                    | winit::keyboard::NamedKey::Alt
                    | winit::keyboard::NamedKey::Meta
                    | winit::keyboard::NamedKey::AltGraph
                    | winit::keyboard::NamedKey::CapsLock
                    | winit::keyboard::NamedKey::Fn
                    | winit::keyboard::NamedKey::FnLock
                    | winit::keyboard::NamedKey::NumLock
                    | winit::keyboard::NamedKey::ScrollLock
            )
        );
        if !modifier_only {
            self.set_focus_modality(true);
        }
        if self.page_keydown_cancelled(physical, key_event) {
            return;
        }

        // contenteditable key routing — before global keybindings so that
        // typing inside an editable region is not swallowed by scroll commands.
        // Only active when the focused node is inside a contenteditable host
        // and no modifier (Ctrl/Alt/Meta) is held (those go to keybindings).
        if (self.modifiers.is_empty() || self.modifiers == ModifiersState::SHIFT)
            && let (Some(nid), Some(src)) = (self.focused_node, self.layout_source.as_ref())
        {
            // ADR-016 M2.2c-2d: contenteditable-key void-eval через `route_eval_js` —
            // снимаем прямые `self.js_ctx`-обращения. DOM-read (`find_editing_host`)
            // остаётся на UI-потоке (читает разделяемый `src.document`, не JS-хэндл);
            // сами `_lumen_handle_contenteditable_key`-вызовы — чистый fire-and-forget
            // void без синхронного чтения результата следом, поэтому под флагом
            // (`LUMEN_ENGINE_THREAD=1`) уходят off-UI-thread одним `task`, без флага (по
            // умолчанию) — синхронный вызов по UI-хэндлу, байт-идентично. Гейт заменён
            // с `if let Some(js)` на `is_some()`, чтобы editing-host detection и eval
            // выполнялись только при наличии JS-контекста (как прежде).
            #[cfg(feature = "v8")]
            if self.js_present {
                // Check contenteditable by reading the DOM directly (eval_js returns ()).
                let editing_host = src
                    .document
                    .lock()
                    .ok()
                    .and_then(|doc| lumen_dom::find_editing_host(&doc, nid));
                if let Some(host) = editing_host {
                    let host_nid = host.index();
                    let handled = match code {
                        KeyCode::Backspace => {
                            route_eval_js(
                                self.engine_thread.as_ref(),
                                self.js_ctx.as_ref(),
                                format!(
                                    "_lumen_handle_contenteditable_key('deleteContentBackward',null,{})",
                                    host_nid
                                ),
                            );
                            true
                        }
                        KeyCode::Delete => {
                            route_eval_js(
                                self.engine_thread.as_ref(),
                                self.js_ctx.as_ref(),
                                format!(
                                    "_lumen_handle_contenteditable_key('deleteContentForward',null,{})",
                                    host_nid
                                ),
                            );
                            true
                        }
                        KeyCode::Enter | KeyCode::NumpadEnter => {
                            let input_type = if self.modifiers == ModifiersState::SHIFT {
                                "insertLineBreak"
                            } else {
                                "insertParagraph"
                            };
                            route_eval_js(
                                self.engine_thread.as_ref(),
                                self.js_ctx.as_ref(),
                                format!(
                                    "_lumen_handle_contenteditable_key('{}',null,{})",
                                    input_type, host_nid
                                ),
                            );
                            true
                        }
                        _ => {
                            // Printable key — extract text from logical key.
                            if let Some(text) = key_event.logical_key.to_text()
                                && !text.is_empty()
                                && text.chars().all(|c| !c.is_control())
                            {
                                let escaped =
                                    text.replace('\\', "\\\\").replace('\'', "\\'");
                                route_eval_js(
                                    self.engine_thread.as_ref(),
                                    self.js_ctx.as_ref(),
                                    format!(
                                        "_lumen_handle_contenteditable_key('insertText','{}',{})",
                                        escaped, host_nid
                                    ),
                                );
                                self.request_redraw();
                                return;
                            }
                            false
                        }
                    };
                    if handled {
                        self.request_redraw();
                        return;
                    }
                }
            }
        }

        // UX-ENTER-SUBMIT: Enter в текстовом поле формы — неявная отправка
        // (HTML §4.10.21.2). После contenteditable (там Enter вставляет абзац)
        // и после `keydown`, который страница не отменила.
        if self.implicit_submit_on_enter(code, key_event) {
            return;
        }

        // Text editing inside a typeable field ВНУТРИ фрейма (BUG-480 срез 22)
        // — та же логика и то же место, что у страницы ниже, но проверяется
        // ПЕРВОЙ: `self.focused_node` в этот момент указывает на host-элемент
        // `<iframe>` (срез 16), который не typeable, так что страничная ветка
        // всё равно бы не сработала — порядок только для ясности.
        if (self.modifiers.is_empty() || self.modifiers == ModifiersState::SHIFT)
            && let Some((idx, nid)) = self.focused_frame
            && self.frame_typeable_field(idx, nid).is_some()
        {
            if code == KeyCode::Backspace {
                self.inject_frame_backspace();
                self.request_redraw();
                return;
            }
            if let Some(text) = key_event.logical_key.to_text()
                && !text.is_empty()
                && text.chars().all(|c| !c.is_control())
            {
                for ch in text.chars() {
                    self.inject_frame_char(ch);
                }
                self.request_redraw();
                return;
            }
        }

        // Text editing inside a focused `<input>`/`<textarea>` — same placement
        // rationale as the contenteditable branch above: without it a printable
        // key falls through to the global keybinding table, where a bare `F`
        // opens hint mode and Space scrolls the page instead of reaching the
        // field. The insertion itself is the engine's own default action
        // (`inject_char` → `edit_focused_field`, BUG-436).
        if (self.modifiers.is_empty() || self.modifiers == ModifiersState::SHIFT)
            && self.focused_node.is_some_and(|nid| self.typeable_field(nid).is_some())
        {
            if code == KeyCode::Backspace {
                self.inject_backspace();
                self.request_redraw();
                return;
            }
            if let Some(text) = key_event.logical_key.to_text()
                && !text.is_empty()
                && text.chars().all(|c| !c.is_control())
            {
                for ch in text.chars() {
                    self.inject_char(ch);
                }
                self.request_redraw();
                return;
            }
        }

        // Clipboard commands in a focused typeable field (page or frame):
        // Ctrl+A/C/X/V, Ctrl+Insert, Shift+Insert, Shift+Delete (UX-CLIPBOARD).
        // Before the global table, where Ctrl+A/C/V mean nothing for a field,
        // and before the cursor branch below, whose Shift+Delete/Insert would
        // otherwise be dropped. Only when a typeable field actually has focus —
        // a bare Ctrl+C over page text still copies the selection (above).
        if let Some(op) = clipboard_op_for(code, self.modifiers) {
            let in_frame = self
                .focused_frame
                .is_some_and(|(idx, nid)| self.frame_typeable_field(idx, nid).is_some());
            let handled = if in_frame {
                self.frame_field_clipboard_op(op)
            } else if self.focused_node.is_some_and(|nid| self.typeable_field(nid).is_some()) {
                self.field_clipboard_op(op)
            } else {
                false
            };
            if handled {
                self.request_redraw();
                return;
            }
        }

        // Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z in a focused typeable field (UX-UNDO).
        if let Some(op) = history_op_for(code, self.modifiers) {
            let in_frame = self
                .focused_frame
                .is_some_and(|(idx, nid)| self.frame_typeable_field(idx, nid).is_some());
            let handled = if in_frame {
                self.frame_field_history_op(op)
            } else if self.focused_node.is_some_and(|nid| self.typeable_field(nid).is_some()) {
                self.field_history_op(op)
            } else {
                false
            };
            if handled {
                self.request_redraw();
                return;
            }
        }

        // Text-cursor movement inside a focused typeable field (page or
        // frame) — FRAME-2 п.1. Must run BEFORE the global keybinding table
        // below: KeyCode::ArrowLeft/Right/Home/End are bound there to
        // ScrollLine*/ScrollHome/ScrollEnd (`input/keybindings.rs`), so
        // without this branch Left/Right/Home/End while typing scroll the
        // page instead of moving the caret. Shift+Left/Right/Home/End
        // (FRAME-7 remainder 2) extends the field's text selection instead
        // of moving a bare cursor — same key set, `shift` below picks the
        // `extend_*`/`move_*`+`jump_*` pair. Ctrl combinations (word jump)
        // are left to the keybinding table/no-op — out of scope here, see
        // FRAME-2's queue note. Shift+Delete is deliberately left
        // unhandled here (falls through to the global keybinding table's
        // no-op) rather than guessing at "cut" semantics no other part of
        // this branch implements yet.
        if self.modifiers.is_empty() || self.modifiers == ModifiersState::SHIFT {
            let shift = self.modifiers == ModifiersState::SHIFT;
            let handled_in_frame = self
                .focused_frame
                .is_some_and(|(idx, nid)| self.frame_typeable_field(idx, nid).is_some())
                && match code {
                    KeyCode::ArrowLeft => {
                        if shift {
                            self.extend_focused_frame_selection(-1);
                        } else {
                            self.move_focused_frame_cursor(-1);
                        }
                        true
                    }
                    KeyCode::ArrowRight => {
                        if shift {
                            self.extend_focused_frame_selection(1);
                        } else {
                            self.move_focused_frame_cursor(1);
                        }
                        true
                    }
                    KeyCode::Home => {
                        if shift {
                            self.extend_focused_frame_selection_to_edge(true);
                        } else {
                            self.jump_focused_frame_cursor(true);
                        }
                        true
                    }
                    KeyCode::End => {
                        if shift {
                            self.extend_focused_frame_selection_to_edge(false);
                        } else {
                            self.jump_focused_frame_cursor(false);
                        }
                        true
                    }
                    KeyCode::Delete if !shift => {
                        self.inject_frame_delete_forward();
                        true
                    }
                    _ => false,
                };
            if handled_in_frame {
                self.request_redraw();
                return;
            }
            if self.focused_node.is_some_and(|nid| self.typeable_field(nid).is_some()) {
                let handled = match code {
                    KeyCode::ArrowLeft => {
                        if shift {
                            self.extend_focused_selection(-1);
                        } else {
                            self.move_focused_cursor(-1);
                        }
                        true
                    }
                    KeyCode::ArrowRight => {
                        if shift {
                            self.extend_focused_selection(1);
                        } else {
                            self.move_focused_cursor(1);
                        }
                        true
                    }
                    KeyCode::Home => {
                        if shift {
                            self.extend_focused_selection_to_edge(true);
                        } else {
                            self.jump_focused_cursor(true);
                        }
                        true
                    }
                    KeyCode::End => {
                        if shift {
                            self.extend_focused_selection_to_edge(false);
                        } else {
                            self.jump_focused_cursor(false);
                        }
                        true
                    }
                    KeyCode::Delete if !shift => {
                        self.inject_delete_forward();
                        true
                    }
                    _ => false,
                };
                if handled {
                    self.request_redraw();
                    return;
                }
            }
        }

        // Tab / Shift+Tab: page-wide sequential focus navigation (FRAME-7
        // срез 2, HTML Standard §6.6.6), and — since срез 4 — the frame's OWN
        // order first when focus is already inside one. Must run before the
        // global keybinding table below: the table binds only Ctrl+Tab (tab
        // switching, `KeyCommand::NextTab`), so a plain/Shift Tab reaching it
        // resolves to no command at all and did nothing before срез 2.
        // Always consumed regardless of outcome — a page must never be able
        // to make Tab fall through to some other action.
        if (self.modifiers.is_empty() || self.modifiers == ModifiersState::SHIFT)
            && code == KeyCode::Tab
            && !key_event.repeat
        {
            let forward = self.modifiers.is_empty();
            // Frame's own order first (срез 4); `advance_page_focus` is the
            // fallback that leaves the frame once IT reports exhausted —
            // `self.focused_node` still addresses the `<iframe>` host, so
            // that call lands on the right page-level sibling either way.
            let moved = match self.focused_frame {
                Some((idx, _)) => {
                    self.advance_frame_focus(idx, forward) || self.advance_page_focus(forward)
                }
                None => self.advance_page_focus(forward),
            };
            if moved {
                self.request_redraw();
            }
            return;
        }

        // CSS Overflow L5 §3.1.9: стрелки на сфокусированном
        // `::scroll-marker` листают маркеры его группы, а не страницу.
        // Только без модификаторов — Ctrl/Alt+стрелки остаются браузерными
        // шорткатами keybinding-таблицы ниже.
        let marker_arrow_edge = match code {
            KeyCode::ArrowUp => Some(lumen_layout::style::Edge::Top),
            KeyCode::ArrowRight => Some(lumen_layout::style::Edge::Right),
            KeyCode::ArrowDown => Some(lumen_layout::style::Edge::Bottom),
            KeyCode::ArrowLeft => Some(lumen_layout::style::Edge::Left),
            _ => None,
        };
        if self.modifiers.is_empty()
            && marker_arrow_edge.is_some_and(|edge| self.scroll_marker_arrow_key(edge))
        {
            self.request_redraw();
            return;
        }

        // Ctrl+C over a page-text selection copies it (minus `user-select:
        // none` text). A focused typeable field keeps its own handling.
        if code == KeyCode::KeyC
            && self.modifiers == ModifiersState::CONTROL
            && self.focused_node.is_none_or(|n| self.typeable_field(n).is_none())
            && self.copy_page_selection()
        {
            return;
        }

        let Some(cmd) = keybinding_for(code, self.modifiers) else {
            // UX-HOTKEYS-LAYOUT: an Alt chord no browser command claims is the
            // page's `accesskey`.
            if !key_event.repeat {
                self.activate_accesskey(physical, key_event);
            }
            return;
        };
        // Scroll-команды разрешаем на repeat (auto-repeat при удержании),
        // остальные — только на первое нажатие.
        let is_scroll = matches!(
            cmd,
            KeyCommand::ScrollLineDown
                | KeyCommand::ScrollLineUp
                | KeyCommand::ScrollPageDown
                | KeyCommand::ScrollPageUp
                | KeyCommand::ScrollHome
                | KeyCommand::ScrollEnd
                | KeyCommand::ScrollLineRight
                | KeyCommand::ScrollLineLeft
        );
        if key_event.repeat && !is_scroll {
            return;
        }
        match cmd {
            KeyCommand::Reload => {
                // HTML §8.1.4 «Event loop»: пользовательские действия (reload)
                // планируются через UserInteraction task source, а не вызываются
                // напрямую. `pending_reload` — флаг-мост: closure-задача может
                // быть `+ 'static`, Lumen — нет; Cell позволяет из замыкания
                // установить флаг, который `about_to_wait` проверяет и вызывает
                // `reload()` после дренажа очереди.
                let flag = Rc::clone(&self.pending_reload);
                self.runtime.handle().queue_task(
                    runtime::TaskSource::UserInteraction,
                    move || { flag.set(true); },
                );
            }
            KeyCommand::HardReload => {
                // Тот же путь, что у Reload; режим «без кэша» включается внутри
                // задачи и действует до следующей навигации.
                let flag = Rc::clone(&self.pending_reload);
                self.runtime.handle().queue_task(
                    runtime::TaskSource::UserInteraction,
                    move || {
                        crate::config::request_hard_reload();
                        flag.set(true);
                    },
                );
            }
            // BUG-1611: Esc останавливает идущую загрузку и больше ничего не делает —
            // выход идёт только через CloseRequested (beforeunload + сохранение сессии).
            KeyCommand::StopLoading => {
                if self.nav_start.is_some() {
                    self.stop_loading();
                }
            }
            KeyCommand::FindOpen => {
                self.hint.close();
                self.find.open();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::OpenAddressBar => {
                self.hint.close();
                let current = self.current_display_url().to_owned();
                self.address_bar.open(&current);
                // CC-7: reflect the now-open state (focus ring, value) in
                // the engine-rendered `#omniInput` — see the comment on the
                // matching call in `Self::handle_address_bar_key`.
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::HintModeOpen => {
                if let (Some(lb), Some(src)) =
                    (self.layout_box.as_ref(), self.layout_source.as_ref())
                {
                    let doc = src.document.lock().unwrap();
                    let elements = lumen_layout::collect_clickable_elements(lb, &doc);
                    drop(doc);
                    if !elements.is_empty() {
                        self.hint.open(elements);
                        self.request_redraw();
                    }
                }
            }
            KeyCommand::HistoryBack => self.navigate_back(),
            KeyCommand::HistoryForward => self.navigate_forward(),
            // FRAME-3 срез 2: клавиатурная прокрутка, пока фокус (`focused_frame`)
            // стоит внутри фрейма, адресует ЕГО под-документ, а не страницу —
            // `try_scroll_focused_frame{,_to}` возвращают `false` и без
            // фокуса во фрейме, и когда фрейм уже упёрся в свой край, так что
            // в обоих случаях жест уходит дальше по прежней ветке страницы
            // (тот же overscroll-chain, что у колеса, `try_scroll_frame`).
            KeyCommand::ScrollLineDown => {
                if !self.try_scroll_focused_frame(0.0, LINE_STEP_CSS_PX) {
                    self.scroll_active_pane(LINE_STEP_CSS_PX);
                }
            }
            KeyCommand::ScrollLineUp => {
                if !self.try_scroll_focused_frame(0.0, -LINE_STEP_CSS_PX) {
                    self.scroll_active_pane(-LINE_STEP_CSS_PX);
                }
            }
            KeyCommand::ScrollLineRight => {
                if !self.try_scroll_focused_frame(LINE_STEP_CSS_PX, 0.0) {
                    self.scroll_x_by(LINE_STEP_CSS_PX);
                }
            }
            KeyCommand::ScrollLineLeft => {
                if !self.try_scroll_focused_frame(-LINE_STEP_CSS_PX, 0.0) {
                    self.scroll_x_by(-LINE_STEP_CSS_PX);
                }
            }
            KeyCommand::ScrollPageDown => {
                // «Страница» под PageDown/Up внутри фрейма — это ЕГО
                // собственный вьюпорт (`FrameHandle::viewport`), а не вьюпорт
                // страницы-хозяина: иначе шаг съезжал бы с высотой ребёнка.
                let frame_step = self
                    .focused_frame
                    .map(|(idx, _)| page_step(self.frames[idx].viewport.height));
                let handled = frame_step.is_some_and(|s| self.try_scroll_focused_frame(0.0, s));
                if !handled {
                    let vh = self.viewport_height_css();
                    self.scroll_active_pane(page_step(vh));
                }
            }
            KeyCommand::ScrollPageUp => {
                let frame_step = self
                    .focused_frame
                    .map(|(idx, _)| page_step(self.frames[idx].viewport.height));
                let handled = frame_step.is_some_and(|s| self.try_scroll_focused_frame(0.0, -s));
                if !handled {
                    let vh = self.viewport_height_css();
                    self.scroll_active_pane(-page_step(vh));
                }
            }
            KeyCommand::ScrollHome => {
                if !self.try_scroll_focused_frame_to(0.0) {
                    self.scroll_active_pane_to(0.0);
                }
            }
            KeyCommand::ScrollEnd => {
                if !self.try_scroll_focused_frame_to(f32::INFINITY) {
                    self.scroll_active_pane_to(f32::INFINITY);
                }
            }
            KeyCommand::NewTab => self.open_new_tab_for_typing(),
            KeyCommand::ReopenClosedTab => self.reopen_closed_tab(),
            KeyCommand::CloseTab => {
                let idx = self.tab_strip.active;
                self.close_tab(idx, event_loop);
            }
            KeyCommand::NextTab => {
                // PRISM-9: Ctrl+Tab walks the active workspace's tabs only.
                let order = self.tab_strip.visible_indices(self.workspace_panel.active_id);
                let next = order
                    .iter()
                    .position(|&i| i == self.tab_strip.active)
                    .map_or(order.first(), |p| order.get((p + 1) % order.len()))
                    .copied();
                if let Some(next) = next {
                    self.switch_tab(next);
                }
            }
            KeyCommand::DownloadsPanel => {
                self.downloads.toggle_visible();
                self.request_redraw();
            }
            KeyCommand::SplitView => {
                if self.split_view.is_some() {
                    self.split_view = None;
                } else {
                    self.toggle_split_view();
                }
                self.request_redraw();
            }
            KeyCommand::SplitFocusSwitch => {
                if let Some(ref mut sv) = self.split_view {
                    sv.toggle_focus();
                    self.request_redraw();
                }
            }
            KeyCommand::VimModeToggle => {
                let on = self.vim_mode.is_none();
                self.set_vim_mode(on);
            }
            KeyCommand::ToggleVerticalTabs => {
                self.vertical_tabs.toggle();
                self.persist_tab_layout();
                // Viewport width changes — re-layout the current page (ADR-016
                // M2.2b: chrome-inset change, off-thread when the engine is on).
                // The chrome document itself must also be REBOUND: the
                // sidebar's visibility rides on `body[data-layout]`, which only
                // a host pass writes — a page-only relayout left the toggle
                // looking dead until the next unrelated rebuild (same shape as
                // `ToggleWorkspaces` below).
                self.relayout_chrome();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::ToggleTreeTabs => {
                self.tree_tabs.toggle();
                // Viewport width changes when switching to/from tree view
                // (ADR-016 M2.2b: async-safe chrome-inset relayout). Same
                // `body[data-layout]` chrome rebuild as ToggleVerticalTabs.
                self.relayout_chrome();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::ToggleWorkspaces => {
                self.toggle_workspace_bar();
                // Viewport height changes — re-layout so content doesn't hide
                // under bar (ADR-016 M2.2b: async-safe chrome-inset relayout).
                self.relayout_chrome();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::ToggleShields => {
                self.toggle_site_popover();
                self.request_redraw();
            }
            KeyCommand::TogglePermissions => {
                for kind in self.permission.toggle() {
                    self.settle_page_permission(kind, panels::permission_panel::PermissionState::Ask);
                }
                self.request_redraw();
            }
            KeyCommand::ToggleCookieBannerDismiss => {
                // PRISM-8: three modes now — Ctrl+Shift+K cycles reject → accept → off.
                let mode = self.cookie_banner_mode.cycle();
                self.set_cookie_banner_mode(mode);
            }
            KeyCommand::ToggleAiPanel => {
                self.ai_panel.toggle();
                // AI panel occupies right PANEL_WIDTH — relayout so main content
                // width adjusts accordingly. ADR-016 M2.2b-3: async-safe chrome
                // toggle (only the content viewport width shifts, no synchronous
                // geometry read follows), so route off-thread when the engine
                // thread is enabled; the panel itself draws on the redraw below.
                self.relayout_chrome();
                self.request_redraw();
            }
            KeyCommand::ToggleBookmarks => {
                self.bookmark_panel.toggle();
                if self.bookmark_panel.visible {
                    self.knowledge_panel.visible = false;
                    self.refresh_bookmarks();
                }
                self.request_redraw();
            }
            KeyCommand::ToggleHistory => {
                self.history_panel.toggle();
                if self.history_panel.visible {
                    self.knowledge_panel.visible = false;
                    self.refresh_history();
                }
                self.request_redraw();
            }
            KeyCommand::ToggleA11y => {
                if self.a11y_panel.visible {
                    self.close_a11y_panel();
                } else {
                    self.a11y_panel.load_draft(self.a11y_store.snapshot());
                    self.a11y_panel.visible = true;
                    self.relayout_chrome_host();
                }
                self.request_redraw();
            }
            KeyCommand::ToggleSettings => {
                if self.settings_panel.visible {
                    self.close_settings_panel();
                } else {
                    self.open_settings_panel();
                }
                self.request_redraw();
            }
            KeyCommand::ToggleCommandPalette => {
                self.command_palette.toggle();
                if self.command_palette.visible {
                    self.refresh_palette_items();
                }
                self.request_redraw();
                // CC-10: `#cpOverlay`'s engine-rendered open state/results
                // (`Self::chrome_model_snapshot`) is baked into
                // `self.chrome_layout` at `relayout_chrome_host` time, not
                // recomputed every `RedrawRequested` — same class of gap
                // CC-7/CC-9 found for the omnibox/find-bar. No-op off the flag.
                self.relayout_chrome_host();
            }
            KeyCommand::ToggleFocusMode => {
                // Enter with a default-length Pomodoro; re-baseline the timer so
                // the elapsed gap before the panel opened is not counted.
                self.focus.toggle(panels::focus_panel::DEFAULT_POMODORO_MIN);
                if self.focus.active {
                    let now_ms = self.epoch.elapsed().as_secs_f64() * 1000.0;
                    self.focus.tick(now_ms);
                }
                self.request_redraw();
            }
            KeyCommand::BookmarkCurrentPage => {
                self.bookmark_current_page();
                self.request_redraw();
            }
            KeyCommand::SetTabContainer(container) => {
                let idx = self.tab_strip.active;
                self.set_tab_container(idx, container);
            }
            KeyCommand::DevConsole => {
                self.devtools_console.toggle();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::DevInspector => {
                self.dom_inspector.toggle();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::DevNetwork => {
                self.network_panel.toggle();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::TogglePrivacy => {
                self.privacy.toggle();
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::TogglePip => {
                self.toggle_pip();
                self.request_redraw();
            }
            KeyCommand::ToggleReadLater => {
                self.read_later_panel.toggle();
                if self.read_later_panel.visible {
                    self.refresh_read_later();
                }
                self.relayout_chrome_host();
                self.request_redraw();
            }
            KeyCommand::ToggleReaderView => {
                self.toggle_reader_view();
            }
            KeyCommand::ViewSource => {
                self.show_view_source();
            }
            KeyCommand::ToggleShortcuts => {
                self.shortcuts_panel.toggle();
                self.request_redraw();
                self.relayout_chrome_host();
            }
            KeyCommand::TogglePrint => {
                self.print_panel.toggle();
                self.request_redraw();
                // CC-10: see the matching comment on `ToggleCommandPalette`.
                self.relayout_chrome_host();
            }
            KeyCommand::ToggleCert => {
                let cert = self.cert_info.clone();
                self.cert_panel.toggle(cert);
                self.request_redraw();
                // CC-10: see the matching comment on `ToggleCommandPalette`.
                self.relayout_chrome_host();
            }
            KeyCommand::ZoomIn => self.step_page_zoom(true),
            KeyCommand::ZoomOut => self.step_page_zoom(false),
            KeyCommand::ZoomReset => self.reset_page_zoom(),
            // PRISM-10: Ctrl+1…Ctrl+9 — пространство по номеру в порядке полосы.
            KeyCommand::SelectWorkspace(index) => {
                if let Some(id) = self.workspace_panel.workspaces.get(index).map(|w| w.id) {
                    self.select_workspace(Some(id));
                }
            }
        }
    }

    /// PRISM-3: keys while the account rename row is open. The shell owns
    /// the buffer (the same "engine renders, shell edits" split as the find
    /// bar's query): Esc cancels, Backspace erases, Enter commits through
    /// `Containers::rename`, printable text (IME-aware, from winit) appends.
    pub(crate) fn handle_account_rename_key(&mut self, code: KeyCode, key_event: &KeyEvent) {
        let ctrl_or_super = self.modifiers.control_key() || self.modifiers.super_key();
        match code {
            KeyCode::Escape if !key_event.repeat => {
                self.acct_rename = None;
                self.request_redraw();
            }
            KeyCode::Backspace => {
                if let Some((_, buffer)) = &mut self.acct_rename {
                    buffer.pop();
                }
                self.request_redraw();
            }
            KeyCode::Enter if !key_event.repeat => {
                if let Some((id, name)) = self.acct_rename.take() {
                    let name = name.trim();
                    if !name.is_empty()
                        && let Err(e) = self.accounts.store().rename(id, name)
                    {
                        eprintln!("accounts: cannot rename {id}: {e}");
                    }
                    self.accounts.reload();
                }
                self.request_redraw();
            }
            _ => {
                // Ctrl/Cmd + key — a shortcut, not text for the buffer.
                if ctrl_or_super {
                    return;
                }
                if let Some(text) = key_event.text.as_ref()
                    && !text.is_empty()
                    && let Some((_, buffer)) = &mut self.acct_rename
                {
                    buffer.push_str(text);
                }
                self.request_redraw();
            }
        }
    }

}
