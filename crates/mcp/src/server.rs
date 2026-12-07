//! MCP сервер, оборачивающий [`BrowserSession`](lumen_driver::BrowserSession).
//!
//! Протокол и транспорт — официальный SDK `rmcp` (MCP-STD-S6, ADR-038):
//! рукопожатие `initialize`/`server/discover`, dual-era версионирование
//! 2026-07-28 и унаследованные ревизии, `ping`, `notifications/cancelled`
//! обслуживает SDK; [`Core`] хранит только доменную логику — ресурсы и
//! инструменты Lumen. Свои добавки: неблокирующее исполнение `tools/call`
//! на [`tokio::task::spawn_blocking`] (сессия `&mut`, рабочий поток),
//! `notifications/progress` с `progressToken` и проброс отмены в
//! [`lumen_driver::set_cancel_token`].

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use lumen_driver::{AuthAction, AwaitedPromise, BrowserSession, ConsoleLevel, InterceptRequestOverride};
use lumen_core::error::Result;
use std::time::{Duration, Instant};

use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, CallToolResponse, CancelledNotificationParam,
    ErrorCode, ErrorData as McpError, Implementation, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, Resource, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{NotificationContext, RequestContext};
use rmcp::{RoleServer, ServiceExt};
use serde::de::DeserializeOwned;

use crate::protocol::{McpRequest, McpResource, McpResponse, McpTool};

/// Инструкция для ИИ-агента, отдаётся в `initialize` (MCP §Lifecycle, `instructions`).
const SERVER_INSTRUCTIONS: &str = "Lumen is a browser you drive and inspect. Workflow: (1) `navigate` (current tab) or `new_tab` with a URL; (2) `wait` with condition document_ready, or network_idle for script-heavy pages — navigation returns before the page has finished loading; (3) read the page with `query` (CSS selector -> nodes with node_id, text, rect) or `eval` (JavaScript; the result is a string, so use JSON.stringify for structured data); (4) interact with `click` / `type` / `scroll`, then `wait` again. Raw input primitives — `pointer_move`, `pointer_down`, `pointer_up`, `key_down`, `key_up`, `type_focused`, `release_actions` (releases everything the input tools hold pressed), `wheel` (a wheel notch at a point: trusted wheel event, then the real scroll routing) — drive the live window directly and work only there (`--mcp-live-port`); a headless session answers an error. `set_files {target, paths}` fills an `<input type=file>` with real files so the page sees a FileList with readable content plus input/change events while the paths stay on the automation side — live window only too. JS dialogs (`alert`/`confirm`/`prompt`) block the page's JS thread until answered: `user_prompt` reads the open dialog, `handle_user_prompt {accept, user_text?}` answers it — both live window only, and `eval` answers busy while a dialog is open. Emulation tools flip what the page sees without touching its DOM — `set_offline`, `set_user_agent`, `set_timezone`, `set_permission` are process-global overrides (network, UA header + `navigator.userAgent`, `Intl`/`Date` timezone, permission states), `set_viewport {width?, height?}` emulates the page viewport in CSS px (layout, `innerWidth`/`innerHeight` and media queries follow it, the OS window keeps its real size; no arguments clears it) and `computed_a11y` reads an element's computed accessibility role and name; they work only in the live window except `set_user_agent`, which a headless session also accepts. Window management is live window only too: `set_fullscreen {enabled}` toggles OS fullscreen, `focus_window` raises the window, `get_window_rect` reports its {x, y, width, height, maximized, minimized}. Network interception, cookies and preload scripts are live window only (`--mcp-live-port`; a headless session answers an error): `add_intercept {phases, url_patterns, id?}` pauses matching requests at `beforeRequestSent`/`responseStarted` until `resolve_intercept {request_id, continue}` decides them — a `continue: true` may carry request overrides `url` (absolute redirect target), `method`, `headers` ({name, value} pairs) and `body` (base64), applied only to a `beforeRequestSent` pause (wrong phase is an error, not a silent drop); `phases` may also carry `authRequired` (a 401 with a recognized challenge) — answer such a pause with `continue_with_auth {request_id, action, username?, password?}` where `action` is `default` (normal credential flow), `provide` (retry with the credentials; the reply carries the final status after the retry) or `cancel` (the 401 goes through as usual), creds are only valid with `provide`, `poll_intercepts` lists the requests paused since the last call, and `get_response_body {request_id}` returns a recorded response body in BiDi form {body: {type: \"base64\", value}} (ids from `resource://network` lines and `poll_intercepts`; reading is repeatable, ring-capped), and `add_preload_script {function_declaration, id?}` runs a function in every document created from now on before its own scripts; `list_cookies` / `set_cookie` / `delete_cookie` read and write the active profile's real cookie jar — what `document.cookie` and requests see. Downloads (live window only): `start_download {url}` fetches a URL into the OS Downloads directory and returns its id, `list_downloads` reports every entry (`state` is pending / in_progress / completed / failed / cancelled; a completed entry's `path` holds where the file was written), `cancel_download {id}` aborts one. A popup (`window.open`, `target=_blank`) opens as a new tab but does not take over the tools: `list_tabs`, then `switch_tab` to it, and `close_tab` / `switch_tab` back when done. `target` of click/type/scroll is a CSS selector string, {selector}, {node_id} or {point: {x, y}}. `take_screenshot` returns the whole viewport as an image; `list_console_messages` / `list_network_requests` return only the records since your previous call (pass the previous reply's `next_cursor` as `since_cursor` to replay from an older point, `level` / `url_contains` filter); the `screenshot`, accessibility, layout, console and network resources return everything accumulated. These help to verify what is shown. `print_to_pdf {path, overwrite?}` renders the live document to PDF at `path` (an existing file is not replaced without `overwrite: true`). `eval` may time out on a busy page: raise `timeout_ms`. Tools prefixed `x-` are experimental (ADR-024): causal explanation of styles and layout (`x-computed-style`, `x-explain-element`, `x-explain-page`, `x-scope-layout`), their output format may change. Errors come back as JSON-RPC errors with a message; a failed tool does not close the session.";

/// Ядро MCP-сервера: браузерная сессия и состояние, которое меняют
/// обработчики запросов. Живёт под [`Mutex`] внутри [`LumenMcp`] — вызовы
/// `tools/call` исполняются в [`tokio::task::spawn_blocking`], поэтому
/// `&mut`-сессия остаётся однопоточной.
struct Core<S: BrowserSession> {
    /// Браузерная сессия.
    session: S,
    /// Счётчик opaque-идентификаторов, которые сервер генерирует сам, когда
    /// клиент не передал `id` (`add_intercept`, `add_preload_script` —
    /// MCP-TOTAL-S1d; по образцу BiDi `state.next_id`).
    id_counter: u64,
    /// Курсор «с прошлого вызова» `list_console_messages` (MCP-STD-S4):
    /// `next_cursor` последнего успешного ответа; 0 — записей ещё не
    /// доставлено, отдаётся всё накопленное.
    console_cursor: u64,
    /// То же для `list_network_requests`.
    network_cursor: u64,
}

impl<S: BrowserSession> Core<S> {
    fn new(session: S) -> Self {
        Self {
            session,
            id_counter: 0,
            console_cursor: 0,
            network_cursor: 0,
        }
    }

    /// Обработать один MCP запрос — диспетчер доменных методов. Рукопожатие,
    /// `initialize`, `server/discover`, `ping` и версионирование обслуживает
    /// SDK `rmcp` (MCP-STD-S6); здесь остаются только ресурсы и инструменты.
    fn handle_request(&mut self, req: &McpRequest) -> McpResponse {
        let id = req.id.clone().unwrap_or(json!(null));
        match req.method.as_str() {
            "resources/list" => self.on_resources_list(&id),
            "tools/list" => self.on_tools_list(&id),
            "resources/read" => self.on_resources_read(&id, &req.params),
            "tools/call" => self.on_tools_call(&id, &req.params),
            _ => McpResponse::err(id, -32601, "Method not found"),
        }
    }

    /// Список доступных ресурсов.
    fn on_resources_list(&self, id: &Value) -> McpResponse {
        let resources = vec![
            McpResource {
                uri: "resource://screenshot".to_string(),
                name: "screenshot".to_string(),
                description: "PNG screenshot of the current viewport".to_string(),
                mime_type: "image/png".to_string(),
                experimental: false,
            },
            McpResource {
                uri: "resource://a11y_tree".to_string(),
                name: "a11y_tree".to_string(),
                description: "Accessibility tree of the current page".to_string(),
                mime_type: "application/json".to_string(),
                experimental: false,
            },
            McpResource {
                uri: "resource://layout".to_string(),
                name: "layout".to_string(),
                description: "Layout box model snapshot".to_string(),
                mime_type: "application/json".to_string(),
                experimental: false,
            },
            McpResource {
                uri: "resource://console".to_string(),
                name: "console".to_string(),
                description: "Console log entries (log, warn, error)".to_string(),
                mime_type: "application/json".to_string(),
                experimental: false,
            },
            McpResource {
                uri: "resource://network".to_string(),
                name: "network".to_string(),
                description: "Network request log".to_string(),
                mime_type: "application/json".to_string(),
                experimental: false,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, DEVX-14): whole-page
            // display-list text dump, the same serialization `--dump-display-list`
            // prints, mechanically exposed over the wire.
            McpResource {
                uri: "resource://x-display-list".to_string(),
                name: "x-display-list".to_string(),
                description: "Full-page display list text dump (paint commands, stacking order)".to_string(),
                mime_type: "text/plain".to_string(),
                experimental: true,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, MCP-TOTAL-S5b):
            // the live window's memory report — the same numbers the periodic
            // `LUMEN_MEM_REPORT=1` log line prints. Live window only.
            McpResource {
                uri: "resource://x-mem-report".to_string(),
                name: "x-mem-report".to_string(),
                description: "Memory report of the live window (display list, caches, fonts, GIFs, JS heap)".to_string(),
                mime_type: "text/plain".to_string(),
                experimental: true,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, MCP-TOTAL-S5c):
            // the live window's per-frame paint statistics — the same numbers
            // the `[frame] total …` log line prints under `LUMEN_FRAME_LOG=1`.
            // Live window only.
            McpResource {
                uri: "resource://x-frame-stats".to_string(),
                name: "x-frame-stats".to_string(),
                description: "Per-frame paint statistics of the live window (frame total, renderer call, display list size; last 120 frames)".to_string(),
                mime_type: "text/plain".to_string(),
                experimental: true,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, MCP-TOTAL-S5d):
            // the live page's tracked animations — CSS animations, frame-loop
            // transitions and script (`element.animate`) animations, one JSON
            // array at the moment of the read. Live window only.
            McpResource {
                uri: "resource://x-animations".to_string(),
                name: "x-animations".to_string(),
                description: "Tracked animations of the live page (CSS animations, transitions, element.animate) as a JSON array".to_string(),
                mime_type: "application/json".to_string(),
                experimental: true,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, MCP-TOTAL-S5e):
            // the live window's renderer font diagnostics — glyph-atlas
            // session counters (fill, inserts, hits, evictions, resets) and
            // the loaded-face count. Live window only.
            McpResource {
                uri: "resource://x-font-stats".to_string(),
                name: "x-font-stats".to_string(),
                description: "Font diagnostics of the live window's renderer (glyph-atlas counters, loaded faces)".to_string(),
                mime_type: "text/plain".to_string(),
                experimental: true,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, MCP-TOTAL-S5f):
            // the live page's stylesheets — one entry per
            // `document.styleSheets` sheet (href, disabled, media, rule
            // count) as a JSON array at the moment of the read. Live window
            // only.
            McpResource {
                uri: "resource://x-stylesheets".to_string(),
                name: "x-stylesheets".to_string(),
                description: "Stylesheets of the live page (document.styleSheets: href, disabled, media, rule count) as a JSON array".to_string(),
                mime_type: "application/json".to_string(),
                experimental: true,
            },
        ];

        // Сериализация через `to_value`: маркер `experimental` уходит в `_meta`.
        let response = json!({
            "resources": resources.iter().map(McpResource::to_value).collect::<Vec<_>>()
        });

        McpResponse::ok(id.clone(), response)
    }

    /// Список доступных инструментов.
    fn on_tools_list(&self, id: &Value) -> McpResponse {
        let tools = vec![
            McpTool {
                name: "navigate".to_string(),
                title: "Navigate to a URL".to_string(),
                description: "Navigate the active tab to a URL (file://, http://, https://) and return once the navigation has been started. Returns {success, url}. The page may still be loading: follow with `wait` (document_ready or network_idle) before reading the DOM. Fails with an error for an unparsable URL or a failed load.".to_string(),
                annotations: annotations(false, false, true, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "URL to navigate to"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "new_tab".to_string(),
                title: "Open a new tab".to_string(),
                description: "Open a new tab, make it the active one and navigate it to a URL. Returns {success, url}. Subsequent tools act on this tab; call `wait` before reading the page.".to_string(),
                annotations: annotations(false, false, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "URL to load in the new tab"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "reload".to_string(),
                title: "Reload the page".to_string(),
                description: "Reload the active tab: the current page is fetched and rendered again. Returns {url, can_go_back, can_go_forward}. Navigation starts, not finishes: follow with `wait` (document_ready or network_idle) before reading the DOM. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, false, true, true),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "ignore_cache": {
                            "type": "boolean",
                            "description": "Request a cache-bypassing reload; the engine does not distinguish it from a normal reload yet"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "go_back".to_string(),
                title: "Go back in history".to_string(),
                description: "One step back in the active tab's session history. Returns {url, can_go_back, can_go_forward}; an error at the first history entry. Follow with `wait` before reading the DOM. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, false, false, true),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "go_forward".to_string(),
                title: "Go forward in history".to_string(),
                description: "One step forward in the active tab's session history. Returns {url, can_go_back, can_go_forward}; an error at the newest entry. Follow with `wait` before reading the DOM. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, false, false, true),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "list_tabs".to_string(),
                title: "List open tabs".to_string(),
                description: "List the open tabs of the live window in strip order. Returns {tabs: [{id, url, title, active}]}. `id` is stable for the session and is what `switch_tab` / `close_tab` take. A popup opened by `window.open()` or a `target=_blank` link shows up here as a new tab; the opener stays the target of the tools until you `switch_tab`.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                // MCP-STD-S4: скриншот вьюпорта инструментом — данные те же,
                // что у `resource://screenshot`, но агенту не нужно читать
                // ресурсы (ZCode их не показывает).
                name: "take_screenshot".to_string(),
                title: "Screenshot the viewport".to_string(),
                description: "PNG screenshot of the whole viewport as an image in `content` (the `structuredContent` carries its `width` and `height`). Works headless and in the live window; for a single element's border-box use `x-scope-screenshot`.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                // MCP-STD-S4: консоль инструментом с курсором «с прошлого
                // вызова» — ресурс `resource://console` остаётся и отдаёт
                // всё накопленное.
                name: "list_console_messages".to_string(),
                title: "List console messages".to_string(),
                description: "Captured console messages (log/info/warn/error), oldest first, as {messages, next_cursor}. Without `since_cursor` only records since your previous call of this tool are returned (the first call returns everything accumulated); pass the `next_cursor` of an earlier reply to replay from that point. `level` filters to one severity. The cursor is a through-number and survives page navigation. Live window only captures messages; a headless session answers an empty list.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "since_cursor": {
                            "type": "integer",
                            "description": "Cursor from a previous reply's next_cursor; omit for records since your last call"
                        },
                        "level": {
                            "type": "string",
                            "enum": ["log", "info", "warn", "error"],
                            "description": "Only messages of this severity"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                // MCP-STD-S4: сетевой лог инструментом с тем же курсорным
                // контрактом, что `list_console_messages`.
                name: "list_network_requests".to_string(),
                title: "List network requests".to_string(),
                description: "Recorded network requests, oldest first, as {requests, next_cursor}. Without `since_cursor` only requests since your previous call of this tool are returned (the first call returns everything accumulated); pass the `next_cursor` of an earlier reply to replay from that point. `url_contains` filters by a case-insensitive URL substring. The cursor is a through-number and survives page navigation. Live window only records requests; a headless session answers an empty list.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "since_cursor": {
                            "type": "integer",
                            "description": "Cursor from a previous reply's next_cursor; omit for records since your last call"
                        },
                        "url_contains": {
                            "type": "string",
                            "description": "Case-insensitive substring the request URL must contain"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "switch_tab".to_string(),
                title: "Switch active tab".to_string(),
                description: "Make a tab the active one and the target of every following tool (`navigate`, `click`, `eval`, `query`, `wait`, ...). Returns {success, id}. Errors if no tab has that id.".to_string(),
                annotations: annotations(false, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": {
                            "type": "integer",
                            "description": "Tab id from `list_tabs`"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "close_tab".to_string(),
                title: "Close a tab".to_string(),
                description: "Close a tab. Returns {success, id}. The tab that takes the foreground (the opener of a closed popup) becomes the target. Errors if no tab has that id or it is the last tab (closing it would exit the browser).".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": {
                            "type": "integer",
                            "description": "Tab id from `list_tabs`"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "click".to_string(),
                title: "Click an element".to_string(),
                description: "Click an element or a point. `target` is a CSS selector string, {selector}, {node_id} (from `query`) or {point: {x, y}} in document coordinates. Returns {success: true}. Errors if the selector matches nothing or the target is not in the layout (e.g. display:none) — `wait` for `visible` first.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["target"],
                    "properties": {
                        "target": {
                            "type": ["string", "object"],
                            "description": "Click target: a CSS-selector string,                                             {selector}, {node_id} or {point: {x, y}}"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "type".to_string(),
                title: "Type text into an element".to_string(),
                description: "Type text into an input or textarea: focuses the target and sends the characters. `target` has the same forms as for `click`. Returns {success, text}. Errors if the target does not exist; does not clear the existing value.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["target", "text"],
                    "properties": {
                        "target": {
                            "type": ["string", "object"],
                            "description": "Target element: a CSS-selector string,                                             {selector}, {node_id} or {point: {x, y}}"
                        },
                        "text": {
                            "type": "string",
                            "description": "Text to type"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "scroll".to_string(),
                title: "Scroll the page".to_string(),
                description: "Scroll the page or an element by a delta in logical pixels (positive y scrolls down). `target` has the same forms as for `click`. Returns {success, delta}. Content added by scrolling (lazy loading) appears asynchronously: `wait` afterwards.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["target", "delta"],
                    "properties": {
                        "target": {
                            "type": ["string", "object"],
                            "description": "Scroll target: a CSS-selector string,                                             {selector}, {node_id} or {point: {x, y}}"
                        },
                        "delta": {
                            "type": "object",
                            "properties": {
                                "x": {
                                    "type": "number",
                                    "description": "Horizontal scroll in logical pixels"
                                },
                                "y": {
                                    "type": "number",
                                    "description": "Vertical scroll in logical pixels"
                                }
                            }
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "pointer_move".to_string(),
                title: "Move the pointer".to_string(),
                description: "Move the mouse pointer to a point of the content area without pressing a button: the page receives pointermove/mouseover events and `:hover` applies. Coordinates are CSS px of the content viewport. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["x", "y"],
                    "properties": {
                        "x": {
                            "type": "number",
                            "description": "Viewport X, CSS px of the content area"
                        },
                        "y": {
                            "type": "number",
                            "description": "Viewport Y, CSS px of the content area"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "pointer_down".to_string(),
                title: "Press the mouse button".to_string(),
                description: "Press the left mouse button (the only supported button) at a point of the content area (CSS px of the content viewport): runs the press half of a click and arms text-selection drag. Complete the gesture with `pointer_up`. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["x", "y"],
                    "properties": {
                        "x": {
                            "type": "number",
                            "description": "Viewport X, CSS px of the content area"
                        },
                        "y": {
                            "type": "number",
                            "description": "Viewport Y, CSS px of the content area"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "pointer_up".to_string(),
                title: "Release the mouse button".to_string(),
                description: "Release the left mouse button pressed by `pointer_down`: ends the armed text-selection drag, the selection itself stays. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "key_down".to_string(),
                title: "Press a key".to_string(),
                description: "Send `keydown` for a non-text key to the focused element without clicking anywhere: `key` is the `KeyboardEvent.key` (`Escape`, `Enter`, `Shift`...), optional `code` is the `KeyboardEvent.code` (`KeyA`, `ShiftLeft`...) — derived from `key` when omitted; the arm recognizes modifiers (`Shift`, `Control`, `Alt`, `Meta`) by `key`. Complete with `key_up`. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["key"],
                    "properties": {
                        "key": {
                            "type": "string",
                            "description": "KeyboardEvent.key: Escape, Enter, Shift..."
                        },
                        "code": {
                            "type": "string",
                            "description": "KeyboardEvent.code: KeyA, ShiftLeft...; derived from key by default"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "key_up".to_string(),
                title: "Release a key".to_string(),
                description: "Send `keyup` for a non-text key to the focused element: the counterpart of `key_down`; `key`/`code` have the same meaning, `code` is derived from `key` when omitted. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["key"],
                    "properties": {
                        "key": {
                            "type": "string",
                            "description": "KeyboardEvent.key: Escape, Enter, Shift..."
                        },
                        "code": {
                            "type": "string",
                            "description": "KeyboardEvent.code: KeyA, ShiftLeft...; derived from key by default"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "type_focused".to_string(),
                title: "Type into the focused element".to_string(),
                description: "Type text into the currently focused element without clicking first (unlike `type`): the page receives per-character key/input events. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["text"],
                    "properties": {
                        "text": {
                            "type": "string",
                            "description": "Text to type into the focused element"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "release_actions".to_string(),
                title: "Release held input".to_string(),
                description: "Release everything the input tools hold pressed: the `pointer_down` button (the page gets pointerup/mouseup and `:active` clears) and every modifier held by `key_down` (each gets its keyup). Safe to call when nothing is held. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, false, true, true),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "set_input_mode".to_string(),
                title: "Set input delivery mode".to_string(),
                description: "Switch how this window's input tools deliver events: `synthetic` (default — trusted JS-dispatched events, deterministic) or `os` (real OS input via SendInput — native drag/selection/focus/IME, indistinguishable from a live mouse; requires the Lumen window in the foreground, `focus_window` raises it). The mode lives in the shell and covers every input command of this window, including BiDi `input.performActions`; switching while buttons or modifiers are held is an error — call `release_actions` first. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["mode"],
                    "properties": {
                        "mode": {
                            "type": "string",
                            "enum": ["synthetic", "os"],
                            "description": "Input delivery mode"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "wheel".to_string(),
                title: "Send a wheel event".to_string(),
                description: "A mouse-wheel notch at a point of the content area (CSS px of the content viewport): the page receives a trusted wheel event with these pixel deltas (positive y = down), then the scroll follows the same routing as a real wheel — frame, overflow container, smooth page scroll. The routing's modifier branches (Ctrl+wheel zooms, Shift+wheel scrolls horizontally) need held modifiers, which this tool does not take — a BiDi `wheel` source after a key source reaches them. A page's preventDefault() in the wheel handler does not cancel the scroll. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["x", "y"],
                    "properties": {
                        "x": {
                            "type": "number",
                            "description": "Viewport X, CSS px of the content area"
                        },
                        "y": {
                            "type": "number",
                            "description": "Viewport Y, CSS px of the content area"
                        },
                        "delta_x": {
                            "type": "number",
                            "description": "Wheel delta X, px (positive = right); 0 by default"
                        },
                        "delta_y": {
                            "type": "number",
                            "description": "Wheel delta Y, px (positive = down); 0 by default"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_files".to_string(),
                title: "Set files on a file input".to_string(),
                description: "Set files on an <input type=file> element (`target` has the same forms as for `click`) without the OS file dialog: every path must exist on the machine running the browser. The page gets a real FileList with readable content plus input/change events, and the `value` attribute becomes the first file's name; the paths themselves never reach the page. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["target", "paths"],
                    "properties": {
                        "target": {
                            "type": ["string", "object"],
                            "description": "Target element: a CSS-selector string,                                             {selector}, {node_id} or {point: {x, y}}"
                        },
                        "paths": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Absolute filesystem paths of the files to set"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "user_prompt".to_string(),
                title: "Read the open JS dialog".to_string(),
                description: "Read the JS dialog currently open in the live window (alert / confirm / prompt): {open, type, message} plus default_value for a prompt. While the dialog is open the page's JS thread is blocked — eval answers busy until you handle it. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "handle_user_prompt".to_string(),
                title: "Answer the JS dialog".to_string(),
                description: "Answer the JS dialog currently open in the live window: accept = OK / cancel, user_text replaces the text typed into a prompt. Errors when no dialog is open. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, false),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "accept": {
                            "type": "boolean",
                            "description": "true = OK, false = cancel (default true)"
                        },
                        "user_text": {
                            "type": "string",
                            "description": "Replacement text for an open prompt dialog"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "list_downloads".to_string(),
                title: "List downloads".to_string(),
                description: "List the downloads of the live window's download manager: {downloads: [{id, url, file_name, state, received_bytes, total_bytes, path}]}, state is pending / in_progress / completed / failed / cancelled. Terminal events are picked up on the call itself, so a download that just finished is reported completed right away. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "start_download".to_string(),
                title: "Start a download".to_string(),
                description: "Start downloading `url` into the OS Downloads directory — the same path a user-initiated download takes. Returns {success, id}; poll `list_downloads` until `state` is completed (the entry's `path` then holds where the file was written). Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["url"],
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "URL to download"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "cancel_download".to_string(),
                title: "Cancel a download".to_string(),
                description: "Cancel the download with this `id` (from `start_download` or `list_downloads`): the entry settles into state `cancelled`. Errors when no download has that id. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": {
                            "type": "integer",
                            "description": "Download id"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "print_to_pdf".to_string(),
                title: "Print to PDF".to_string(),
                description: "Render the live document to PDF at `path` — the same print pipeline the print dialog's confirm button runs, without opening the dialog (the dialog's current margin/scale/background/orientation settings apply). Returns {success, path, pages}. An existing file is left untouched unless `overwrite: true`. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["path"],
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Output PDF file path"
                        },
                        "overwrite": {
                            "type": "boolean",
                            "description": "Replace an existing file (default false)"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "wait".to_string(),
                title: "Wait for a condition".to_string(),
                description: "Block until a condition holds: document_ready (document parsed and load finished), network_idle (no requests in flight), js_idle (no pending JS tasks), visible / stable (need `selector`: element has a box / its box stopped moving). Returns {success, condition}; errors on timeout (`timeout_ms`, default 30000). Typical order: navigate, then wait document_ready or network_idle, then query / eval.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["condition"],
                    "properties": {
                        "condition": {
                            "type": "string",
                            "enum": ["document_ready", "visible", "stable", "network_idle", "js_idle"],
                            "description": "Wait condition type"
                        },
                        "selector": {
                            "type": "string",
                            "description": "CSS selector (for visible/stable conditions)"
                        },
                        "timeout_ms": {
                            "type": "integer",
                            "description": "Timeout in milliseconds (default 30000)"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "eval".to_string(),
                title: "Evaluate JavaScript".to_string(),
                description: "Run JavaScript in the page and return {success, result}, where `result` is a string. Evaluate an expression and serialize structured data yourself, e.g. `JSON.stringify(...)`, then parse it. With `await_promise: true` a promise-valued expression resolves to its settled value instead of the promise object (`{}`); a rejected promise answers an error carrying the reason. Errors carry the JS exception text. In the live window a busy engine thread makes the call fail after `timeout_ms` (default 5000; not applied with `await_promise`).".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["code"],
                    "properties": {
                        "code": {
                            "type": "string",
                            "description": "JavaScript code to execute"
                        },
                        "await_promise": {
                            "type": "boolean",
                            "description": "Await a promise-valued expression and return its settled value. Promises that settle on microtasks (Promise.resolve, sync async functions) resolve; one still pending on a timer/IO falls back to the promise object `{}`"
                        },
                        "timeout_ms": {
                            "type": "integer",
                            "description": "Live window only: how long to wait for a busy engine thread before reporting it busy (default 5000)"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "query".to_string(),
                title: "Find DOM elements".to_string(),
                description: "Find all DOM elements matching a CSS selector. Returns {nodes: [{node_id, tag_name, text_content, bounding_rect}]} (empty array when nothing matches; rect in document coordinates). Use node_id as `target` of click/type. Run after `wait`, otherwise the DOM may be incomplete.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": {
                            "type": "string",
                            "description": "CSS selector"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_offline".to_string(),
                title: "Toggle offline mode".to_string(),
                description: "Cut or restore the network: while offline every later request (navigation, `fetch()`/XHR, subresources) fails immediately instead of reaching the network. Returns {success, offline}. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["offline"],
                    "properties": {
                        "offline": {
                            "type": "boolean",
                            "description": "true to go offline, false to restore the network"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_user_agent".to_string(),
                title: "Override the user agent".to_string(),
                description: "Override the User-Agent string: later navigations send it as the HTTP header and `navigator.userAgent` of the current page switches immediately. Returns {success, user_agent}.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["user_agent"],
                    "properties": {
                        "user_agent": {
                            "type": "string",
                            "description": "User-Agent string to use from now on"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_timezone".to_string(),
                title: "Override the timezone".to_string(),
                description: "Override the timezone the page's JS sees: `Intl`/`Date` follow the IANA id (`Asia/Tokyo`, `America/New_York`...). Call without `timezone` (or with null) to restore the host timezone. Returns {success, timezone}. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "timezone": {
                            "type": ["string", "null"],
                            "description": "IANA timezone id; omit or null to restore the host timezone"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_permission".to_string(),
                title: "Set a permission state".to_string(),
                description: "Set a permission state without a prompt: `name` is a permission name (`geolocation`, `camera`, `notifications`...), `state` is `granted`, `denied` or `prompt`. Returns {success, accepted, name, state}; `accepted: false` means the engine does not know the name or the state. The override is global (not per-origin, unlike BiDi's `permissions.setPermission`) and survives navigation. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["name", "state"],
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Permission name: geolocation, camera, notifications..."
                        },
                        "state": {
                            "type": "string",
                            "enum": ["granted", "denied", "prompt"],
                            "description": "State to set"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_viewport".to_string(),
                title: "Emulate the viewport".to_string(),
                description: "Emulate the page viewport in CSS px: layout, `innerWidth`/`innerHeight` and media queries follow the emulated size while the OS window keeps its real size — the page paints into the top-left corner of the content region. Each missing/null dimension follows the real window; call with no arguments to clear the emulation. Layout is recomputed before the reply. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "width": {
                            "type": ["number", "null"],
                            "description": "Emulated viewport width in CSS px; omit or null to follow the real window"
                        },
                        "height": {
                            "type": ["number", "null"],
                            "description": "Emulated viewport height in CSS px; omit or null to follow the real window"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "set_fullscreen".to_string(),
                title: "Toggle fullscreen".to_string(),
                description: "Toggle the OS fullscreen of the live window: the page viewport follows the screen size the same way the Fullscreen API drives it (layout and `innerWidth`/`innerHeight` catch up once the OS applies the size). `enabled: false` returns the window to its previous size. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["enabled"],
                    "properties": {
                        "enabled": {
                            "type": "boolean",
                            "description": "true to enter fullscreen, false to leave it"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "focus_window".to_string(),
                title: "Focus the window".to_string(),
                description: "Bring the browser window to the foreground (the same call `browsingContext.activate` makes). Whether the OS actually grants focus depends on foreground privileges of the calling process. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "get_window_rect".to_string(),
                title: "Read the window rect".to_string(),
                description: "Read the live window's rect and state flags: {x, y, width, height, maximized, minimized}. Position and size are in CSS px of the window's outer bounds (fullscreen reports the screen size); this is the real OS window, unlike `set_viewport`'s emulated page viewport. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "computed_a11y".to_string(),
                title: "Read computed accessibility".to_string(),
                description: "Resolve a chain of CSS selectors — each selector after the first matches inside the previous match's shadow root — and return the final element's accessibility {role, name}; `null` when the chain matches nothing. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selectors"],
                    "properties": {
                        "selectors": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "CSS selectors, each matched inside the previous match's shadow root"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "add_intercept".to_string(),
                title: "Add a network intercept".to_string(),
                description: "Pause network requests whose URL matches one of `url_patterns` (exact-string match, empty array = all URLs) at the given phases, until decided: `beforeRequestSent` and `responseStarted` pauses are answered by `resolve_intercept`, an `authRequired` pause (a 401 with a recognized challenge) by `continue_with_auth`. `id` is optional — generated when omitted and returned. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["phases", "url_patterns"],
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Opaque intercept id; generated by the server when omitted"
                        },
                        "phases": {
                            "type": "array",
                            "items": { "type": "string", "enum": ["beforeRequestSent", "responseStarted", "authRequired"] },
                            "description": "Phases to pause matching requests at"
                        },
                        "url_patterns": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "URL patterns to match (exact string); empty array = all URLs"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "remove_intercept".to_string(),
                title: "Remove a network intercept".to_string(),
                description: "Remove a previously registered intercept rule by `id` (from `add_intercept`): later requests are no longer paused; requests already paused stay paused until resolved. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Intercept id from `add_intercept`" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "resolve_intercept".to_string(),
                title: "Resolve an intercepted request".to_string(),
                description: "Deliver a decision for a request paused by an intercept: `continue: true` lets it proceed — with optional overrides aimed at the pause's phase: request fields `url` (absolute redirect target), `method`, `body` (base64) apply only to a `beforeRequestSent` pause, the response field `status` (replace the response status code; an overridden 3xx with a `Location` header really redirects) only to a `responseStarted` pause, `headers` ({name, value} pairs) serve both phases — a wrong phase is an error, not a silent drop; `continue: false` fails the request. Returns `resolved: true` when `request_id` matched an outstanding pause; an unknown id is not an error (`resolved: false`). Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["request_id", "continue"],
                    "properties": {
                        "request_id": { "type": "string", "description": "Request id from `poll_intercepts`" },
                        "continue": { "type": "boolean", "description": "true = let the request proceed, false = fail it" },
                        "url": { "type": "string", "description": "Redirect the request to this absolute URL (beforeRequestSent pauses only)" },
                        "method": { "type": "string", "description": "Replace the HTTP method (beforeRequestSent pauses only)" },
                        "headers": { "type": "array", "items": { "type": "object", "properties": { "name": { "type": "string" }, "value": { "type": "string" } }, "required": ["name", "value"] }, "description": "Append {name, value} pairs to the wire request or the response header block (both phases)" },
                        "body": { "type": "string", "description": "Replace the request body, base64-encoded (beforeRequestSent pauses only)" },
                        "status": { "type": "integer", "description": "Replace the response status code (responseStarted pauses only)" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                // HTTP-AUTH-LIVE-3: решение паузы `authRequired` из MCP —
                // провод тот же, что у BiDi `network.continueWithAuth`
                // (`BrowserSession::resolve_auth_intercept`).
                name: "continue_with_auth".to_string(),
                title: "Answer an auth challenge".to_string(),
                description: "Deliver an auth decision for a request paused at the `authRequired` phase (a 401 with a recognized challenge, from `poll_intercepts`): `action: \"default\"` continues the normal credential flow (provider/cache dialog), `action: \"provide\"` retries with `username`/`password` — the `Authorization` header is built for the paused challenge's scheme (Basic/Digest), `action: \"cancel\"` answers the 401 as if no intercept existed. `username`/`password` are only valid with `action: \"provide\"`. The reply carries the final status of the request after the decision (the auth retry completes before the reply, bounded at ~10 s; `cancel` answers immediately) and `resolved: false` for an unknown id. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["request_id", "action"],
                    "properties": {
                        "request_id": { "type": "string", "description": "Request id from `poll_intercepts`" },
                        "action": { "type": "string", "enum": ["default", "provide", "cancel"], "description": "default = normal credential flow, provide = retry with username/password, cancel = answer the 401" },
                        "username": { "type": "string", "description": "Username for `action: \"provide\"`" },
                        "password": { "type": "string", "description": "Password for `action: \"provide\"`" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "poll_intercepts".to_string(),
                title: "Poll intercepted requests".to_string(),
                description: "List the requests newly paused by an active intercept since the last call: {requests: [{request_id, url, phase, status}]}. Poll after navigating — a pause holds the request until `resolve_intercept` decides it. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                // MCP-TOTAL-S7g-1: тела ответов пишутся кольцом в
                // `lumen_network` под chokepoint-id фетча; ids несут строки
                // `resource://network` и анонсы `poll_intercepts`.
                name: "get_response_body".to_string(),
                title: "Read a response body".to_string(),
                description: "Return the recorded response body of the request with this id, BiDi form {body: {type: \"base64\", value}}. Ids come from `resource://network` lines (`request_id`) and `poll_intercepts`. Reading is repeatable; a body evicted by the ring caps (or never recorded — cache hits, file:/data: URLs) answers an error. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["request_id"],
                    "properties": {
                        "request_id": { "type": "string", "description": "Request id from the network log or an intercept announcement" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "list_cookies".to_string(),
                title: "List cookies".to_string(),
                description: "List every non-expired cookie of the active profile's cookie jar, HttpOnly ones included — what `document.cookie` and later requests see. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: false,
            },
            McpTool {
                name: "set_cookie".to_string(),
                title: "Set a cookie".to_string(),
                description: "Store (or replace) a cookie in the active profile's cookie jar — pages read it through `document.cookie` and requests send it. `expiry` is a Unix timestamp in seconds, `0` = session cookie; `same_site` is `strict`, `lax`, `none` or `default`. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["name", "value", "domain", "path", "secure", "http_only", "same_site", "expiry"],
                    "properties": {
                        "name": { "type": "string", "description": "Cookie name" },
                        "value": { "type": "string", "description": "Cookie value" },
                        "domain": { "type": "string", "description": "Domain (lowercase host, no leading dot)" },
                        "path": { "type": "string", "description": "Path (/ by default)" },
                        "secure": { "type": "boolean", "description": "Secure flag" },
                        "http_only": { "type": "boolean", "description": "HttpOnly flag" },
                        "same_site": {
                            "type": "string",
                            "enum": ["strict", "lax", "none", "default"],
                            "description": "SameSite attribute (default = attribute absent)"
                        },
                        "expiry": { "type": "integer", "description": "Expiry as a Unix timestamp in seconds; 0 = session cookie" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "delete_cookie".to_string(),
                title: "Delete a cookie".to_string(),
                description: "Remove the cookie identified by the triple (`domain`, `path`, `name`) from the active profile's cookie jar. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["name", "domain", "path"],
                    "properties": {
                        "name": { "type": "string", "description": "Cookie name" },
                        "domain": { "type": "string", "description": "Cookie domain as stored in the jar" },
                        "path": { "type": "string", "description": "Cookie path" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "add_preload_script".to_string(),
                title: "Add a preload script".to_string(),
                description: "Run `function_declaration` (the source of a function, as `script.addPreloadScript` takes it) in every document created from now on, before any of that document's own scripts. `id` is optional — generated when omitted and returned; `remove_preload_script` takes it. Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, false, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["function_declaration"],
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Opaque preload-script id; generated by the server when omitted"
                        },
                        "function_declaration": {
                            "type": "string",
                            "description": "Source of a function to call in every new document"
                        }
                    }
                }),
                experimental: false,
            },
            McpTool {
                name: "remove_preload_script".to_string(),
                title: "Remove a preload script".to_string(),
                description: "Stop running a preload script in new documents by `id` (from `add_preload_script`). Live window only; a headless session answers an error.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["id"],
                    "properties": {
                        "id": { "type": "string", "description": "Preload-script id from `add_preload_script`" }
                    }
                }),
                experimental: false,
            },
            McpTool {
                // ADR-024 L1 (`x-` prefix + `experimental: true`, DEVX-10):
                // may change shape or vanish between commits. See
                // `docs/tasks/p1-introspection-track.md` §DEVX-10.
                name: "x-explain-element".to_string(),
                title: "Explain element rendering".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): causal chain for the first element \
                    matching a CSS selector — DOM -> style -> layout -> size -> stacking \
                    context -> paint commands -> clip depth -> compositor layer. Includes a \
                    best-effort `heuristic` field for why an element has no visible paint; \
                    that field is a guess, not a fact.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": {
                            "type": "string",
                            "description": "CSS selector"
                        }
                    }
                }),
                experimental: true,
            },
            McpTool {
                // ADR-024 L1 (`x-` prefix + `experimental: true`, DEVX-11):
                // may change shape or vanish between commits. See
                // `docs/tasks/p1-introspection-track.md` §DEVX-11.
                name: "x-explain-page".to_string(),
                title: "Explain page metrics".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): page-level aggregate — DEVX-8a/8b \
                    invariant-firing counts by category plus telemetry (box counts, anonymous \
                    boxes, overflow elements, display-list commands, max clip depth, relayout \
                    count, timing). Counters are for comparison (diff against a previous run of \
                    the same page, or a corpus profile), not standalone reading.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({ "type": "object", "additionalProperties": false }),
                experimental: true,
            },
            McpTool {
                // ADR-024 L1 (`x-` prefix + `experimental: true`, DEVX-12):
                // may change shape or vanish between commits. See
                // `docs/tasks/p1-introspection-track.md` §DEVX-12.
                name: "x-scope-layout".to_string(),
                title: "Subtree layout boxes".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): box-model of a selector's subtree only \
                    (the matched element plus every descendant), instead of the whole page. \
                    Empty array if the selector matches nothing.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": { "type": "string", "description": "CSS selector" }
                    }
                }),
                experimental: true,
            },
            McpTool {
                name: "x-scope-screenshot".to_string(),
                title: "Subtree screenshot".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): PNG screenshot cropped to a selector's \
                    border-box, instead of the whole viewport. Errors if the selector matches \
                    nothing or its box is fully outside the viewport.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": { "type": "string", "description": "CSS selector" }
                    }
                }),
                experimental: true,
            },
            McpTool {
                name: "x-scope-display-list".to_string(),
                title: "Subtree display list".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): display-list commands attributed (via \
                    DEVX-7 provenance) to a selector's subtree, in original paint order — the \
                    text serialization of just that region instead of the whole page's display \
                    list.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": { "type": "string", "description": "CSS selector" }
                    }
                }),
                experimental: true,
            },
            McpTool {
                name: "x-scope-query".to_string(),
                title: "Subtree DOM query".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): find DOM elements by CSS selector, \
                    restricted to the subtree of the first element matching `root_selector` — \
                    Element.querySelectorAll scoping, instead of `query`'s whole-document \
                    search.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["root_selector", "selector"],
                    "properties": {
                        "root_selector": { "type": "string", "description": "CSS selector for the subtree root" },
                        "selector": { "type": "string", "description": "CSS selector to match within the subtree" }
                    }
                }),
                experimental: true,
            },
            McpTool {
                name: "x-scope-relayout".to_string(),
                title: "Subtree relayout".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): re-run layout for a selector's subtree \
                    only, reusing the merged DirtyBits/mark_dirty/lay_out_incremental mechanism \
                    directly instead of a full-page relayout. Recomputes the selector's own style \
                    (not its descendants') before laying out, so a direct `el.style.x = ...` \
                    mutation is picked up. Precondition (not runtime-checked): the DOM structure \
                    under the selector must be unchanged since the last full layout, and any \
                    inherited-property change on the selector must not need to cascade to its \
                    descendants — use a normal mutating tool (full relayout) for those.".to_string(),
                annotations: annotations(false, true, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": { "type": "string", "description": "CSS selector" }
                    }
                }),
                experimental: true,
            },
            McpTool {
                name: "x-scope-eval".to_string(),
                title: "Subtree JavaScript eval".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): like `eval`, but relayouts only the \
                    given selector's subtree afterward (x-scope-relayout) instead of the whole \
                    page — for scripts known to mutate only that subtree.".to_string(),
                annotations: annotations(false, true, false, true),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector", "code"],
                    "properties": {
                        "selector": { "type": "string", "description": "CSS selector to relayout after eval" },
                        "code": { "type": "string", "description": "JavaScript code to execute" }
                    }
                }),
                experimental: true,
            },
            // ADR-024 L1 (`x-` prefix + `experimental: true`, DEVX-14): computed
            // CSS properties of one element, mechanically exposed over the wire
            // (already available in-process via `BrowserSession::computed_style`,
            // just not previously reachable from an MCP client).
            McpTool {
                name: "x-computed-style".to_string(),
                title: "Read computed style".to_string(),
                description: "EXPERIMENTAL (ADR-024 L1): computed CSS properties of the first \
                    element matching `selector` (property name → resolved value). `null` if the \
                    selector matches nothing or the match has no layout box.".to_string(),
                annotations: annotations(true, false, true, false),
                input_schema: json!({
                    "type": "object",
                    "required": ["selector"],
                    "properties": {
                        "selector": { "type": "string", "description": "CSS selector" }
                    }
                }),
                experimental: true,
            },
        ];

        // Сериализация через `to_value`: маркер `experimental` уходит в `_meta`.
        let response = json!({
            "tools": tools.iter().map(McpTool::to_value).collect::<Vec<_>>()
        });

        McpResponse::ok(id.clone(), response)
    }

    /// Чтение ресурса: приводит элементы `contents` к форме спецификации —
    /// `uri` + `text` либо `uri` + `blob` (base64) + `mimeType`.
    fn on_resources_read(&self, id: &Value, params: &Value) -> McpResponse {
        let mut response = self.read_resource(id, params);
        let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(Value::Array(items)) = response
            .result
            .as_mut()
            .and_then(|r| r.get_mut("contents"))
        {
            for item in items {
                let Some(obj) = item.as_object_mut() else { continue };
                obj.remove("type");
                if let Some(data) = obj.remove("data") {
                    obj.insert("blob".to_string(), data);
                }
                obj.insert("uri".to_string(), json!(uri));
            }
        }
        response
    }

    /// Чтение ресурса (внутренняя форма, до приведения к спецификации).
    fn read_resource(&self, id: &Value, params: &Value) -> McpResponse {
        let uri = match params.get("uri").and_then(|v| v.as_str()) {
            Some(u) => u,
            None => return McpResponse::err(id.clone(), -32602, "Missing uri parameter"),
        };

        match uri {
            "resource://screenshot" => {
                match self.session.screenshot() {
                    Ok(bytes) => {
                        let b64 = base64_encode(&bytes);
                        McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "image", "data": b64, "mimeType": "image/png" }] }))
                    }
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Screenshot error: {e}")),
                }
            }
            "resource://a11y_tree" => {
                match self.session.a11y_tree() {
                    Ok(tree) => {
                        let json_str = serde_json::to_string(&tree).unwrap_or_default();
                        McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": json_str, "mimeType": "application/json" }] }))
                    }
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("A11y tree error: {e}")),
                }
            }
            "resource://layout" => {
                match self.session.layout_snapshot() {
                    Ok(boxes) => {
                        let json_str = serde_json::to_string(&boxes).unwrap_or_default();
                        McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": json_str, "mimeType": "application/json" }] }))
                    }
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Layout error: {e}")),
                }
            }
            "resource://console" => {
                match self.session.console_log() {
                    Ok(logs) => {
                        let json_str = serde_json::to_string(&logs).unwrap_or_default();
                        McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": json_str, "mimeType": "application/json" }] }))
                    }
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Console log error: {e}")),
                }
            }
            "resource://network" => {
                match self.session.network_log() {
                    Ok(logs) => {
                        let json_str = serde_json::to_string(&logs).unwrap_or_default();
                        McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": json_str, "mimeType": "application/json" }] }))
                    }
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Network log error: {e}")),
                }
            }
            "resource://x-display-list" => {
                match self.session.display_list() {
                    Ok(dump) => McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": dump, "mimeType": "text/plain" }] })),
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Display list error: {e}")),
                }
            }
            "resource://x-mem-report" => {
                match self.session.mem_report() {
                    Ok(report) => McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": report, "mimeType": "text/plain" }] })),
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Mem report error: {e}")),
                }
            }
            "resource://x-frame-stats" => {
                match self.session.frame_stats() {
                    Ok(stats) => McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": stats, "mimeType": "text/plain" }] })),
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Frame stats error: {e}")),
                }
            }
            "resource://x-animations" => {
                match self.session.animation_list() {
                    Ok(list) => McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": list, "mimeType": "application/json" }] })),
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Animations error: {e}")),
                }
            }
            "resource://x-font-stats" => {
                match self.session.font_stats() {
                    Ok(stats) => McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": stats, "mimeType": "text/plain" }] })),
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Font stats error: {e}")),
                }
            }
            "resource://x-stylesheets" => {
                match self.session.stylesheets() {
                    Ok(list) => McpResponse::ok(id.clone(), json!({ "contents": [{ "type": "text", "text": list, "mimeType": "application/json" }] })),
                    Err(e) => McpResponse::err(id.clone(), -32603, format!("Stylesheets error: {e}")),
                }
            }
            _ => McpResponse::err(id.clone(), -32602, format!("Unknown resource: {uri}")),
        }
    }

    /// Вызов инструмента. Результат — по спецификации MCP: `content` + `isError`,
    /// данные инструмента — в `structuredContent` (MCP §Structured Content,
    /// MCP-STD-S3); в `content` — тот же JSON строкой (обратная совместимость
    /// по спецификации). Нестандартных полей верхнего уровня больше нет —
    /// потребители репозитория читают `structuredContent`.
    ///
    /// Ошибка выполнения инструмента (код -32603) уходит как `isError: true`
    /// результат, а не JSON-RPC-ошибка; JSON-RPC-ошибкой остаются только
    /// неизвестный инструмент и неверные параметры.
    fn on_tools_call(&mut self, id: &Value, params: &Value) -> McpResponse {
        let raw = self.dispatch_tool(id, params);
        if let Some(err) = &raw.error {
            if err.code != -32603 {
                return raw;
            }
            return McpResponse::ok(
                id.clone(),
                json!({
                    "content": [{ "type": "text", "text": err.message }],
                    "isError": true,
                }),
            );
        }
        let data = raw.result.unwrap_or_else(|| json!({}));
        // x-scope-screenshot: изображение в `content` (base64 PNG), размеры —
        // в `structuredContent`; сам base64 туда не дублируется.
        let image = data
            .get("png_base64")
            .and_then(|v| v.as_str())
            .map(|b64| {
                (
                    json!({ "type": "image", "data": b64, "mimeType": "image/png" }),
                    json!({
                        "width": data.get("width").cloned().unwrap_or(json!(null)),
                        "height": data.get("height").cloned().unwrap_or(json!(null)),
                    }),
                )
            });
        let (content, structured) = match image {
            Some((content, structured)) => (vec![content], structured),
            None => (
                vec![json!({
                    "type": "text",
                    "text": serde_json::to_string(&data).unwrap_or_default(),
                })],
                data,
            ),
        };
        McpResponse::ok(
            id.clone(),
            json!({
                "content": content,
                "isError": false,
                "structuredContent": structured,
            }),
        )
    }

    /// Диспетчер инструментов (внутренняя форма результата).
    fn dispatch_tool(&mut self, id: &Value, params: &Value) -> McpResponse {
        let name = match params.get("name").and_then(|v| v.as_str()) {
            Some(n) => n,
            None => return McpResponse::err(id.clone(), -32602, "Missing tool name"),
        };

        let default_args = json!({});
        let args = params.get("arguments").unwrap_or(&default_args);

        let result = match name {
            "navigate" => {
                let url = match args.get("url").and_then(|v| v.as_str()) {
                    Some(u) => u,
                    None => return McpResponse::err(id.clone(), -32602, "Missing url argument"),
                };
                match self.session.navigate(url) {
                    Ok(()) => json!({ "success": true, "url": url }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Navigate error: {e}")),
                }
            }
            "new_tab" => {
                let url = match args.get("url").and_then(|v| v.as_str()) {
                    Some(u) => u,
                    None => return McpResponse::err(id.clone(), -32602, "Missing url argument"),
                };
                match self.session.new_tab(url) {
                    Ok(()) => json!({ "success": true, "url": url }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("NewTab error: {e}")),
                }
            }
            // MCP-TOTAL-S7e: navigation through the tab's own session history;
            // the arm answers the address and the can-go-back/forward flags.
            "reload" => {
                let ignore_cache = args.get("ignore_cache").and_then(|v| v.as_bool()).unwrap_or(false);
                match self.session.reload(ignore_cache) {
                    Ok(s) => json!({ "url": s.url, "can_go_back": s.can_go_back, "can_go_forward": s.can_go_forward }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Reload error: {e}")),
                }
            }
            "go_back" => match self.session.traverse_history(-1) {
                Ok(s) => json!({ "url": s.url, "can_go_back": s.can_go_back, "can_go_forward": s.can_go_forward }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("GoBack error: {e}")),
            },
            "go_forward" => match self.session.traverse_history(1) {
                Ok(s) => json!({ "url": s.url, "can_go_back": s.can_go_back, "can_go_forward": s.can_go_forward }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("GoForward error: {e}")),
            },
            "list_tabs" => match self.session.list_tabs() {
                Ok(tabs) => json!({
                    "tabs": tabs.iter().map(|t| json!({
                        "id": t.id, "url": t.url, "title": t.title, "active": t.active,
                    })).collect::<Vec<_>>()
                }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("ListTabs error: {e}")),
            },
            // MCP-STD-S4: скриншот вьюпорта и логи — инструментами, без
            // чтения ресурсов.
            "take_screenshot" => match self.session.screenshot() {
                Ok(png) => {
                    // Размеры structuredContent (MCP-STD-S3) — из заголовка
                    // IHDR, тем же способом, что x-scope-screenshot.
                    let (width, height) = png_dimensions(&png).unwrap_or((0, 0));
                    json!({
                        "png_base64": base64_encode(&png),
                        "width": width,
                        "height": height,
                    })
                }
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("Screenshot error: {e}")),
            },
            "list_console_messages" => {
                let since = match args.get("since_cursor") {
                    None => self.console_cursor,
                    Some(v) => match v.as_u64() {
                        Some(n) => n,
                        None => {
                            return McpResponse::err(
                                id.clone(),
                                -32602,
                                "since_cursor must be a non-negative integer",
                            )
                        }
                    },
                };
                let level = match args.get("level").and_then(|v| v.as_str()) {
                    None => None,
                    Some(s) => match parse_console_level(s) {
                        Some(l) => Some(l),
                        None => {
                            return McpResponse::err(
                                id.clone(),
                                -32602,
                                "level must be one of log, info, warn, error",
                            )
                        }
                    },
                };
                match self.session.console_log_since(since) {
                    Ok((entries, next_cursor)) => {
                        // Курсор двигается и через отфильтрованные записи —
                        // иначе повторный вызов с тем же фильтром увидел бы
                        // их снова.
                        self.console_cursor = next_cursor;
                        let messages: Vec<_> = entries
                            .into_iter()
                            .filter(|e| level.is_none_or(|l| e.level == l))
                            .collect();
                        json!({ "messages": messages, "next_cursor": next_cursor })
                    }
                    Err(e) => {
                        return McpResponse::err(
                            id.clone(),
                            -32603,
                            format!("ConsoleLogSince error: {e}"),
                        )
                    }
                }
            }
            "list_network_requests" => {
                let since = match args.get("since_cursor") {
                    None => self.network_cursor,
                    Some(v) => match v.as_u64() {
                        Some(n) => n,
                        None => {
                            return McpResponse::err(
                                id.clone(),
                                -32602,
                                "since_cursor must be a non-negative integer",
                            )
                        }
                    },
                };
                let needle = args
                    .get("url_contains")
                    .and_then(|v| v.as_str())
                    .map(str::to_ascii_lowercase);
                match self.session.network_log_since(since) {
                    Ok((entries, next_cursor)) => {
                        self.network_cursor = next_cursor;
                        let requests: Vec<_> = entries
                            .into_iter()
                            .filter(|e| {
                                needle.as_ref().is_none_or(|n| e.url.to_ascii_lowercase().contains(n.as_str()))
                            })
                            .collect();
                        json!({ "requests": requests, "next_cursor": next_cursor })
                    }
                    Err(e) => {
                        return McpResponse::err(
                            id.clone(),
                            -32603,
                            format!("NetworkLogSince error: {e}"),
                        )
                    }
                }
            }
            "switch_tab" => {
                let Some(tab_id) = args.get("id").and_then(|v| v.as_u64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing id argument");
                };
                match self.session.switch_tab(tab_id as usize) {
                    Ok(()) => json!({ "success": true, "id": tab_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SwitchTab error: {e}")),
                }
            }
            "close_tab" => {
                let Some(tab_id) = args.get("id").and_then(|v| v.as_u64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing id argument");
                };
                match self.session.close_tab(tab_id as usize) {
                    Ok(()) => json!({ "success": true, "id": tab_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("CloseTab error: {e}")),
                }
            }
            "click" => {
                let target_obj = match args.get("target") {
                    Some(t) => t,
                    None => return McpResponse::err(id.clone(), -32602, "Missing target argument"),
                };
                let Some(target) = parse_target(target_obj) else {
                    return McpResponse::err(id.clone(), -32602, TARGET_ERROR);
                };
                match self.session.click(&target) {
                    Ok(()) => json!({ "success": true }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Click error: {e}")),
                }
            }
            "type" => {
                let target_obj = match args.get("target") {
                    Some(t) => t,
                    None => return McpResponse::err(id.clone(), -32602, "Missing target argument"),
                };
                let text = match args.get("text").and_then(|v| v.as_str()) {
                    Some(t) => t,
                    None => return McpResponse::err(id.clone(), -32602, "Missing text argument"),
                };
                let Some(target) = parse_target(target_obj) else {
                    return McpResponse::err(id.clone(), -32602, TARGET_ERROR);
                };
                match self.session.type_text(&target, text) {
                    Ok(()) => json!({ "success": true, "text": text }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Type error: {e}")),
                }
            }
            "scroll" => {
                let target_obj = match args.get("target") {
                    Some(t) => t,
                    None => return McpResponse::err(id.clone(), -32602, "Missing target argument"),
                };
                let Some(target) = parse_target(target_obj) else {
                    return McpResponse::err(id.clone(), -32602, TARGET_ERROR);
                };

                let delta_obj = match args.get("delta") {
                    Some(d) => d,
                    None => return McpResponse::err(id.clone(), -32602, "Missing delta argument"),
                };

                let delta_x = delta_obj.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let delta_y = delta_obj.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;

                let delta = lumen_driver::ScrollDelta { x: delta_x, y: delta_y };
                match self.session.scroll(&target, delta) {
                    Ok(()) => json!({ "success": true, "delta": { "x": delta_x, "y": delta_y } }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Scroll error: {e}")),
                }
            }
            "wait" => {
                let condition_str = match args.get("condition").and_then(|v| v.as_str()) {
                    Some(c) => c,
                    None => return McpResponse::err(id.clone(), -32602, "Missing condition argument"),
                };

                let selector = args.get("selector").and_then(|v| v.as_str()).unwrap_or("body");
                let timeout_ms = args.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(30000);

                let cond = match condition_str {
                    "document_ready" => lumen_driver::WaitCondition::DocumentReady,
                    "visible" => lumen_driver::WaitCondition::Visible(selector.to_string()),
                    "stable" => lumen_driver::WaitCondition::Stable(selector.to_string()),
                    "network_idle" => lumen_driver::WaitCondition::NetworkIdle,
                    "js_idle" => lumen_driver::WaitCondition::JsIdle,
                    _ => return McpResponse::err(id.clone(), -32602, format!("Unknown condition: {condition_str}")),
                };

                match self.session.wait(cond, timeout_ms) {
                    Ok(()) => json!({ "success": true, "condition": condition_str }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Wait error: {e}")),
                }
            }
            "eval" => {
                let code = match args.get("code").and_then(|v| v.as_str()) {
                    Some(c) => c,
                    None => return McpResponse::err(id.clone(), -32602, "Missing code argument"),
                };
                // MCP-TOTAL-S7f: `await_promise` ждёт промисное выражение через
                // общий `BrowserSession::eval_await_promise` (тот же приём, что
                // у BiDi `awaitPromise`); без флага — прежний путь.
                let result = if args.get("await_promise").and_then(|v| v.as_bool()).unwrap_or(false) {
                    self.session.eval_await_promise(code).map(|awaited| match awaited {
                        AwaitedPromise::Fulfilled(Some(json)) => json,
                        // Исполнен с `undefined` / ещё pending — тот же текст,
                        // что у eval без флага (`to_json_string` undefined —
                        // `null`, промис-объект — `{}`).
                        AwaitedPromise::Fulfilled(None) => "null".to_string(),
                        AwaitedPromise::Pending => "{}".to_string(),
                    })
                } else {
                    // BUG-1145: без `timeout_ms` — прежний путь с таймаутом живого
                    // окна по умолчанию.
                    match args.get("timeout_ms").and_then(|v| v.as_u64()) {
                        Some(ms) => self.session.eval_with_timeout(code, ms),
                        None => self.session.eval(code),
                    }
                };
                match result {
                    Ok(result) => json!({ "success": true, "result": result }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Eval error: {e}")),
                }
            }
            "query" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.query(selector) {
                    Ok(nodes) => json!({ "nodes": nodes }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Query error: {e}")),
                }
            }
            "pointer_move" => {
                let Some(x) = args.get("x").and_then(|v| v.as_f64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing x argument");
                };
                let Some(y) = args.get("y").and_then(|v| v.as_f64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing y argument");
                };
                match self.session.pointer_move(x as f32, y as f32) {
                    Ok(()) => json!({ "success": true }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("PointerMove error: {e}")),
                }
            }
            "pointer_down" => {
                let Some(x) = args.get("x").and_then(|v| v.as_f64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing x argument");
                };
                let Some(y) = args.get("y").and_then(|v| v.as_f64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing y argument");
                };
                match self.session.pointer_down(x as f32, y as f32) {
                    Ok(()) => json!({ "success": true }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("PointerDown error: {e}")),
                }
            }
            "pointer_up" => match self.session.pointer_up() {
                Ok(()) => json!({ "success": true }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("PointerUp error: {e}")),
            },
            // MCP-TOTAL-S7d: release everything the input tools hold pressed.
            "release_actions" => match self.session.release_actions() {
                Ok(()) => json!({ "success": true }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("ReleaseActions error: {e}")),
            },
            // MCP-TOTAL-S7d: a wheel notch at the point; modifiers are not
            // exposed here (the real handler reads none by default).
            "wheel" => {
                let Some(x) = args.get("x").and_then(|v| v.as_f64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing x argument");
                };
                let Some(y) = args.get("y").and_then(|v| v.as_f64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing y argument");
                };
                let dx = args.get("delta_x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let dy = args.get("delta_y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                match self.session.wheel(x as f32, y as f32, dx as f32, dy as f32, 0) {
                    Ok(()) => json!({ "success": true, "delta_x": dx, "delta_y": dy }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Wheel error: {e}")),
                }
            }
            "key_down" | "key_up" => {
                let Some(key) = args.get("key").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing key argument");
                };
                let code = match args.get("code").and_then(|v| v.as_str()) {
                    Some(c) => c.to_string(),
                    None => default_dom_code(key),
                };
                let down = name == "key_down";
                match self.session.press_key(key, &code, down) {
                    Ok(()) => json!({ "success": true, "key": key, "code": code, "down": down }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Key error: {e}")),
                }
            }
            // MCP-TOTAL-S6: режим доставки ввода окна (synthetic|os).
            "set_input_mode" => {
                let Some(mode_str) = args.get("mode").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing mode argument");
                };
                let mode = match mode_str {
                    "synthetic" => lumen_driver::InputMode::Synthetic,
                    "os" => lumen_driver::InputMode::Os,
                    other => {
                        return McpResponse::err(
                            id.clone(),
                            -32602,
                            format!("Invalid mode {other:?}: expected \"synthetic\" or \"os\""),
                        );
                    }
                };
                match self.session.set_input_mode(mode) {
                    Ok(()) => json!({ "success": true, "mode": mode_str }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetInputMode error: {e}")),
                }
            }
            "type_focused" => {
                let Some(text) = args.get("text").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing text argument");
                };
                match self.session.type_focused(text) {
                    Ok(()) => json!({ "success": true, "text": text }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("TypeFocused error: {e}")),
                }
            }
            "set_files" => {
                let target_obj = match args.get("target") {
                    Some(t) => t,
                    None => return McpResponse::err(id.clone(), -32602, "Missing target argument"),
                };
                let Some(target) = parse_target(target_obj) else {
                    return McpResponse::err(id.clone(), -32602, TARGET_ERROR);
                };
                let paths: Vec<String> = args
                    .get("paths")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect())
                    .unwrap_or_default();
                if paths.is_empty() {
                    return McpResponse::err(id.clone(), -32602, "paths must be a non-empty array of strings");
                }
                match self.session.set_files(&target, &paths) {
                    Ok(()) => json!({ "success": true, "count": paths.len() }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetFiles error: {e}")),
                }
            }
            "user_prompt" => {
                // MCP-TOTAL-S7a: the open dialog blocks the JS thread, so this
                // read never waits for it.
                match self.session.user_prompt() {
                    Ok(Some(d)) => {
                        let mut v = json!({ "open": true, "type": d.kind, "message": d.message });
                        if d.kind == "prompt" {
                            v["default_value"] = json!(d.default_value);
                        }
                        v
                    }
                    Ok(None) => json!({ "open": false }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("UserPrompt error: {e}")),
                }
            }
            "handle_user_prompt" => {
                // MCP-TOTAL-S7a: BiDi semantics — accept defaults to true,
                // user_text only reaches a prompt dialog.
                let accept = args.get("accept").and_then(|v| v.as_bool()).unwrap_or(true);
                let user_text = match args.get("user_text") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.as_str()),
                    Some(_) => {
                        return McpResponse::err(id.clone(), -32602, "user_text must be a string")
                    }
                };
                match self.session.handle_user_prompt(accept, user_text) {
                    Ok(()) => json!({ "success": true, "accept": accept }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("HandleUserPrompt error: {e}")),
                }
            }
            "list_downloads" => {
                match self.session.list_downloads() {
                    Ok(downloads) => json!({ "downloads": downloads }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ListDownloads error: {e}")),
                }
            }
            "start_download" => {
                let Some(url) = args.get("url").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing url argument");
                };
                match self.session.start_download(url) {
                    Ok(download_id) => json!({ "success": true, "id": download_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("StartDownload error: {e}")),
                }
            }
            "cancel_download" => {
                let Some(download_id) = args.get("id").and_then(|v| v.as_u64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing id argument");
                };
                match self.session.cancel_download(download_id as u32) {
                    Ok(()) => json!({ "success": true, "id": download_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("CancelDownload error: {e}")),
                }
            }
            "print_to_pdf" => {
                // MCP-TOTAL-S7h: существующий файл не перезаписывается
                // молча — проверка до вызова сессии, `overwrite` её снимает.
                let Some(path) = args.get("path").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing path argument");
                };
                let overwrite = args.get("overwrite").and_then(|v| v.as_bool()).unwrap_or(false);
                if std::path::Path::new(path).exists() && !overwrite {
                    return McpResponse::err(
                        id.clone(),
                        -32603,
                        format!("PrintToPdf error: file already exists: {path} (pass overwrite: true to replace it)"),
                    );
                }
                match self.session.print_to_pdf(path) {
                    Ok(pages) => json!({ "success": true, "path": path, "pages": pages }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("PrintToPdf error: {e}")),
                }
            }
            "set_offline" => {
                let Some(offline) = args.get("offline").and_then(|v| v.as_bool()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing offline argument");
                };
                match self.session.set_offline(offline) {
                    Ok(()) => json!({ "success": true, "offline": offline }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetOffline error: {e}")),
                }
            }
            "set_user_agent" => {
                let Some(ua) = args.get("user_agent").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing user_agent argument");
                };
                match self.session.set_user_agent(ua) {
                    Ok(()) => json!({ "success": true, "user_agent": ua }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetUserAgent error: {e}")),
                }
            }
            "set_timezone" => {
                let tz = match args.get("timezone") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => Some(s.as_str()),
                    Some(_) => {
                        return McpResponse::err(id.clone(), -32602, "timezone must be a string or null")
                    }
                };
                match self.session.set_timezone(tz) {
                    Ok(()) => json!({ "success": true, "timezone": tz }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetTimezone error: {e}")),
                }
            }
            "set_permission" => {
                let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing name argument");
                };
                let Some(state) = args.get("state").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing state argument");
                };
                match self.session.set_permission(name, state) {
                    Ok(accepted) => json!({ "success": true, "accepted": accepted, "name": name, "state": state }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetPermission error: {e}")),
                }
            }
            "set_viewport" => {
                // MCP-TOTAL-S4a: оба пропущены/null — сброс эмуляции; каждое
                // измерение валидируется по отдельности (число > 0).
                let dim = |key: &str| -> std::result::Result<Option<f32>, String> {
                    match args.get(key) {
                        None | Some(Value::Null) => Ok(None),
                        Some(Value::Number(n)) => match n.as_f64() {
                            Some(v) if v.is_finite() && v > 0.0 => Ok(Some(v as f32)),
                            _ => Err(format!("{key} must be a positive number or null")),
                        },
                        Some(_) => Err(format!("{key} must be a positive number or null")),
                    }
                };
                let (width, height) =
                    match dim("width").and_then(|w| dim("height").map(|h| (w, h))) {
                        Ok(v) => v,
                        Err(e) => return McpResponse::err(id.clone(), -32602, e),
                    };
                match self.session.set_viewport(width, height) {
                    Ok(()) => json!({ "success": true, "width": width, "height": height }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetViewport error: {e}")),
                }
            }
            "set_fullscreen" => {
                let Some(enabled) = args.get("enabled").and_then(|v| v.as_bool()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing enabled argument");
                };
                match self.session.set_fullscreen(enabled) {
                    Ok(()) => json!({ "success": true, "fullscreen": enabled }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetFullscreen error: {e}")),
                }
            }
            "focus_window" => match self.session.focus_window() {
                Ok(()) => json!({ "success": true }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("FocusWindow error: {e}")),
            },
            "get_window_rect" => match self.session.get_window_rect() {
                Ok(rect) => json!({
                    "x": rect.x, "y": rect.y,
                    "width": rect.width, "height": rect.height,
                    "maximized": rect.maximized, "minimized": rect.minimized,
                }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("GetWindowRect error: {e}")),
            },
            "computed_a11y" => {
                let Some(selectors) = args.get("selectors").and_then(|v| v.as_array()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing selectors argument");
                };
                let mut sels = Vec::with_capacity(selectors.len());
                for v in selectors {
                    let Some(s) = v.as_str() else {
                        return McpResponse::err(id.clone(), -32602, "selectors must be an array of strings");
                    };
                    sels.push(s.to_owned());
                }
                match self.session.computed_a11y(&sels) {
                    Ok(Some((role, name))) => json!({ "role": role, "name": name }),
                    Ok(None) => json!(null),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ComputedA11y error: {e}")),
                }
            }
            "add_intercept" => {
                let mut phases = Vec::new();
                match args.get("phases") {
                    None => return McpResponse::err(id.clone(), -32602, "Missing phases argument"),
                    Some(Value::Array(items)) => {
                        for v in items {
                            let Some(s) = v.as_str() else {
                                return McpResponse::err(id.clone(), -32602, "phases must be an array of strings");
                            };
                            // `authRequired` с HTTP-AUTH-LIVE-3 принимается:
                            // пауза решается инструментом `continue_with_auth`.
                            if s != "beforeRequestSent" && s != "responseStarted" && s != "authRequired" {
                                return McpResponse::err(
                                    id.clone(),
                                    -32602,
                                    format!("Unsupported phase: {s} (supported: beforeRequestSent, responseStarted, authRequired)"),
                                );
                            }
                            phases.push(s.to_owned());
                        }
                    }
                    Some(_) => return McpResponse::err(id.clone(), -32602, "phases must be an array of strings"),
                }
                let mut url_patterns = Vec::new();
                match args.get("url_patterns") {
                    None => return McpResponse::err(id.clone(), -32602, "Missing url_patterns argument"),
                    Some(Value::Array(items)) => {
                        for v in items {
                            let Some(s) = v.as_str() else {
                                return McpResponse::err(id.clone(), -32602, "url_patterns must be an array of strings");
                            };
                            url_patterns.push(s.to_owned());
                        }
                    }
                    Some(_) => return McpResponse::err(id.clone(), -32602, "url_patterns must be an array of strings"),
                }
                let intercept_id = match args.get("id").and_then(|v| v.as_str()) {
                    Some(s) => s.to_owned(),
                    None => {
                        self.id_counter += 1;
                        format!("intercept-{}", self.id_counter)
                    }
                };
                match self.session.add_intercept(&intercept_id, &phases, &url_patterns) {
                    Ok(()) => json!({ "success": true, "id": intercept_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("AddIntercept error: {e}")),
                }
            }
            "remove_intercept" => {
                let Some(intercept_id) = args.get("id").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing id argument");
                };
                match self.session.remove_intercept(intercept_id) {
                    Ok(()) => json!({ "success": true, "id": intercept_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("RemoveIntercept error: {e}")),
                }
            }
            "resolve_intercept" => {
                let Some(request_id) = args.get("request_id").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing request_id argument");
                };
                let Some(continue_request) = args.get("continue").and_then(|v| v.as_bool()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing continue argument");
                };
                // MCP-TOTAL-S7g-2: optional request overrides — same fields as
                // BiDi `network.continueRequest`; body base64. Wrong types are
                // an honest -32602, not a silent drop; the wrong PHASE is
                // rejected by the live-window session.
                let mut overrides = InterceptRequestOverride::default();
                if let Some(u) = args.get("url") {
                    match u.as_str() {
                        Some(s) => overrides.url = Some(s.to_owned()),
                        None => return McpResponse::err(id.clone(), -32602, "url must be a string"),
                    }
                }
                if let Some(m) = args.get("method") {
                    match m.as_str() {
                        Some(s) => overrides.method = Some(s.to_owned()),
                        None => return McpResponse::err(id.clone(), -32602, "method must be a string"),
                    }
                }
                if let Some(h) = args.get("headers") {
                    let Some(items) = h.as_array() else {
                        return McpResponse::err(id.clone(), -32602, "headers must be an array of {name, value}");
                    };
                    for item in items {
                        let (Some(name), Some(value)) = (
                            item.get("name").and_then(|v| v.as_str()),
                            item.get("value").and_then(|v| v.as_str()),
                        ) else {
                            return McpResponse::err(id.clone(), -32602, "each header must carry string name and value");
                        };
                        overrides.headers.push((name.to_owned(), value.to_owned()));
                    }
                }
                if let Some(b) = args.get("body") {
                    match b.as_str() {
                        Some(s) => overrides.body = Some(s.to_owned()),
                        None => return McpResponse::err(id.clone(), -32602, "body must be a base64 string"),
                    }
                }
                // MCP-TOTAL-S7g-3: response field `status` — only a
                // `responseStarted` pause can carry it (the wrong PHASE is
                // rejected by the live-window session). `reason_phrase` is
                // rejected outright: the engine carries no wire phrase (h1
                // drops it at parse, h2/h3 have none, every consumer derives
                // the text from the status code), so there is nothing to
                // apply it to — an honest error, not a silent drop.
                if args.get("reason_phrase").is_some() {
                    return McpResponse::err(
                        id.clone(),
                        -32602,
                        "reason_phrase is not supported: the engine derives status text from the status code",
                    );
                }
                if let Some(s) = args.get("status") {
                    match s.as_u64() {
                        Some(n @ 100..=599) => overrides.status = Some(n as u16),
                        _ => return McpResponse::err(id.clone(), -32602, "status must be an integer status code (100..=599)"),
                    }
                }
                match self.session.resolve_intercepted_request(request_id, continue_request, overrides) {
                    Ok(resolved) => json!({ "success": true, "request_id": request_id, "resolved": resolved }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ResolveIntercept error: {e}")),
                }
            }
            "continue_with_auth" => {
                let Some(request_id) = args.get("request_id").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing request_id argument");
                };
                let Some(action_str) = args.get("action").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing action argument");
                };
                // Creds легальны только при `provide`; чужая комбинация —
                // честный `-32602`, не молчаливая потеря (как в BiDi).
                let creds_given =
                    args.get("username").is_some() || args.get("password").is_some();
                let action = match action_str {
                    "provide" => {
                        let (Some(username), Some(password)) = (
                            args.get("username").and_then(|v| v.as_str()),
                            args.get("password").and_then(|v| v.as_str()),
                        ) else {
                            return McpResponse::err(
                                id.clone(),
                                -32602,
                                "`action: \"provide\"` requires string username and password",
                            );
                        };
                        AuthAction::Provide { username: username.to_owned(), password: password.to_owned() }
                    }
                    "default" | "cancel" => {
                        if creds_given {
                            return McpResponse::err(
                                id.clone(),
                                -32602,
                                "username/password are only valid with `action: \"provide\"`",
                            );
                        }
                        if action_str == "default" { AuthAction::Default } else { AuthAction::Cancel }
                    }
                    other => {
                        return McpResponse::err(
                            id.clone(),
                            -32602,
                            format!("unknown auth action: {other} (supported: default, provide, cancel)"),
                        );
                    }
                };
                // Ждать финальный статус имеет смысл только там, где решение
                // может отправить retry (`cancel` отвечает 401 сразу).
                let may_retry = matches!(action, AuthAction::Provide { .. } | AuthAction::Default);
                match self.session.resolve_auth_intercept(request_id, action) {
                    Ok(true) => {
                        // Итоговый статус: решение будит fetch-поток, retry
                        // доезжает асинхронно. Retry дозаписывает в журнал
                        // вторую запись с тем же request-id: сначала pending
                        // (status 0), затем завершённую. Ждём, пока последняя
                        // запись не станет завершённым не-401 (успех/другой
                        // финал) либо завершённым вторым 401 (creds отклонены
                        // — запрос снова на паузе authRequired, её видно
                        // следующему `poll_intercepts`); `cancel` отвечает
                        // сразу — его 401 финален (RequestCompleted эмитится
                        // до паузы). `default` без провайдера оставляет одну
                        // завершённую 401-запись — ждём до дедлайна.
                        let deadline = Instant::now() + Duration::from_secs(10);
                        let log_status = |request_id: &str| -> Option<(usize, u16)> {
                            let entries = self.session.network_log().ok()?;
                            let hits: Vec<u16> = entries
                                .iter()
                                .filter(|e| e.request_id.as_deref() == Some(request_id))
                                .map(|e| e.status)
                                .collect();
                            Some((hits.len(), *hits.last().unwrap_or(&0)))
                        };
                        let (mut count, mut status) = log_status(request_id).unwrap_or((0, 0));
                        while Instant::now() < deadline
                            && (status == 0 || (may_retry && status == 401 && count < 2))
                        {
                            std::thread::sleep(Duration::from_millis(50));
                            if let Some((c, s)) = log_status(request_id) {
                                count = c;
                                status = s;
                            }
                        }
                        json!({ "success": true, "request_id": request_id, "resolved": true, "status": status })
                    }
                    Ok(false) => json!({
                        "success": true, "request_id": request_id, "resolved": false, "status": Value::Null
                    }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ResolveAuthIntercept error: {e}")),
                }
            }
            "poll_intercepts" => match self.session.poll_intercepted_requests() {
                Ok(requests) => json!({ "requests": requests }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("PollIntercepts error: {e}")),
            },
            "get_response_body" => {
                let Some(request_id) = args.get("request_id").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing request_id argument");
                };
                match self.session.response_body(request_id) {
                    Ok(value) => json!({ "body": { "type": "base64", "value": value } }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("GetResponseBody error: {e}")),
                }
            }
            "list_cookies" => match self.session.get_cookies() {
                Ok(cookies) => json!({ "cookies": cookies }),
                Err(e) => return McpResponse::err(id.clone(), -32603, format!("ListCookies error: {e}")),
            },
            "set_cookie" => {
                let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing name argument");
                };
                let Some(value) = args.get("value").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing value argument");
                };
                let Some(domain) = args.get("domain").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing domain argument");
                };
                let Some(path) = args.get("path").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing path argument");
                };
                let Some(secure) = args.get("secure").and_then(|v| v.as_bool()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing secure argument");
                };
                let Some(http_only) = args.get("http_only").and_then(|v| v.as_bool()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing http_only argument");
                };
                let Some(same_site) = args.get("same_site").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing same_site argument");
                };
                let Some(expiry) = args.get("expiry").and_then(|v| v.as_u64()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing expiry argument");
                };
                let cookie = lumen_driver::AutomationCookie {
                    name: name.to_owned(),
                    value: value.to_owned(),
                    domain: domain.to_owned(),
                    path: path.to_owned(),
                    secure,
                    http_only,
                    same_site: same_site.to_owned(),
                    expiry,
                };
                match self.session.set_cookie(cookie) {
                    Ok(()) => json!({ "success": true }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("SetCookie error: {e}")),
                }
            }
            "delete_cookie" => {
                let Some(domain) = args.get("domain").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing domain argument");
                };
                let Some(path) = args.get("path").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing path argument");
                };
                let Some(name) = args.get("name").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing name argument");
                };
                match self.session.delete_cookie(domain, path, name) {
                    Ok(()) => json!({ "success": true }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("DeleteCookie error: {e}")),
                }
            }
            "add_preload_script" => {
                let Some(function_declaration) = args.get("function_declaration").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing function_declaration argument");
                };
                let script_id = match args.get("id").and_then(|v| v.as_str()) {
                    Some(s) => s.to_owned(),
                    None => {
                        self.id_counter += 1;
                        format!("preload-{}", self.id_counter)
                    }
                };
                match self.session.add_preload_script(&script_id, function_declaration) {
                    Ok(()) => json!({ "success": true, "id": script_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("AddPreloadScript error: {e}")),
                }
            }
            "remove_preload_script" => {
                let Some(script_id) = args.get("id").and_then(|v| v.as_str()) else {
                    return McpResponse::err(id.clone(), -32602, "Missing id argument");
                };
                match self.session.remove_preload_script(script_id) {
                    Ok(()) => json!({ "success": true, "id": script_id }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("RemovePreloadScript error: {e}")),
                }
            }
            "x-explain-element" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.explain_element(selector) {
                    Ok(explain) => match serde_json::to_value(&explain) {
                        Ok(v) => v,
                        Err(e) => return McpResponse::err(id.clone(), -32603, format!("Explain serialization error: {e}")),
                    },
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Explain error: {e}")),
                }
            }
            "x-explain-page" => {
                match self.session.explain_page() {
                    Ok(explain) => match serde_json::to_value(&explain) {
                        Ok(v) => v,
                        Err(e) => return McpResponse::err(id.clone(), -32603, format!("Explain serialization error: {e}")),
                    },
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("Explain error: {e}")),
                }
            }
            "x-scope-layout" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.layout_snapshot_scoped(selector) {
                    Ok(boxes) => json!({ "boxes": boxes }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ScopeLayout error: {e}")),
                }
            }
            "x-scope-screenshot" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.screenshot_scoped(selector) {
                    Ok(png) => {
                        // Размеры structuredContent (MCP §Structured Content,
                        // MCP-STD-S3) читаются из заголовка IHDR до base64.
                        let (width, height) = png_dimensions(&png).unwrap_or((0, 0));
                        json!({
                            "png_base64": base64_encode(&png),
                            "width": width,
                            "height": height,
                        })
                    }
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ScopeScreenshot error: {e}")),
                }
            }
            "x-scope-display-list" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.display_list_scoped(selector) {
                    Ok(dump) => json!({ "display_list": dump }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ScopeDisplayList error: {e}")),
                }
            }
            "x-scope-query" => {
                let root_selector = match args.get("root_selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing root_selector argument"),
                };
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.query_scoped(root_selector, selector) {
                    Ok(nodes) => json!({ "nodes": nodes }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ScopeQuery error: {e}")),
                }
            }
            "x-scope-relayout" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.relayout_scoped(selector) {
                    Ok(()) => json!({ "success": true }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ScopeRelayout error: {e}")),
                }
            }
            "x-scope-eval" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                let code = match args.get("code").and_then(|v| v.as_str()) {
                    Some(c) => c,
                    None => return McpResponse::err(id.clone(), -32602, "Missing code argument"),
                };
                match self.session.eval_scoped(selector, code) {
                    Ok(result) => json!({ "success": true, "result": result }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ScopeEval error: {e}")),
                }
            }
            "x-computed-style" => {
                let selector = match args.get("selector").and_then(|v| v.as_str()) {
                    Some(s) => s,
                    None => return McpResponse::err(id.clone(), -32602, "Missing selector argument"),
                };
                match self.session.computed_style(selector) {
                    Ok(Some(props)) => json!({ "properties": props.properties }),
                    Ok(None) => json!({ "properties": null }),
                    Err(e) => return McpResponse::err(id.clone(), -32603, format!("ComputedStyle error: {e}")),
                }
            }
            _ => {
                return McpResponse::err(id.clone(), -32601, format!("Unknown tool: {name}"));
            }
        };

        McpResponse::ok(id.clone(), result)
    }
}

// ── rmcp-интеграция (MCP-STD-S6, ADR-038) ─────────────────────────────────

/// Состояние, разделяемое всеми [`LumenMcp`]-экземплярами одного сервера —
/// нужно Streamable HTTP, где `service_factory` создаёт handler на каждую
/// MCP-сессию, а браузерная сессия и курсоры должны быть общими.
pub struct Shared2<S: BrowserSession> {
    core: Mutex<Core<S>>,
    /// id запросов, отменённых `notifications/cancelled` до их старта
    /// (семантика S5: pre-cancelled запрос не исполняется).
    cancelled: Mutex<std::collections::HashSet<Value>>,
    /// Сейчас исполняемый запрос и флаг прерывания — зеркало S5
    /// `Shared::inflight`: по флагу `AutomationHandle::execute` живого окна
    /// прекращает ожидание ответа (~50 мс).
    inflight: Mutex<Option<(Value, Arc<std::sync::atomic::AtomicBool>)>>,
    tools: Vec<Tool>,
    resources: Vec<Resource>,
    info: ServerConfig,
}

/// MCP-сервер на SDK `rmcp`: [`ServerHandler`] поверх [`Core`].
///
/// Рукопожатие, `initialize`/`server/discover`, dual-era версионирование,
/// `ping` и диспетчеризация `notifications/cancelled` → `context.ct`
/// принадлежат SDK. Здесь — доменная часть: `tools/list`, `resources/*`,
/// `tools/call` (на `spawn_blocking`, чтобы `&mut`-сессия не блокировала
/// async-цикл) и `notifications/progress` с `progressToken` из `_meta`.
#[derive(Clone)]
pub struct LumenMcp<S: BrowserSession> {
    shared: Arc<Shared2<S>>,
}

/// Период `notifications/progress` — не чаще раза в 100 мс (бриф S5).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Инструменты, для которых шлём `notifications/progress`, пока вызов
/// `BrowserSession` не завершился (MCP-STD-S5): долгие операции окна.
const PROGRESS_TOOLS: [&str; 5] = ["navigate", "new_tab", "wait", "eval", "print_to_pdf"];

impl<S: BrowserSession> LumenMcp<S> {
    /// Новый сервер с собственной сессией (stdio/TCP — одно соединение,
    /// HTTP-фабрика использует [`Self::from_shared`]).
    pub fn new(session: S) -> Self {
        Self::build(session)
    }

    /// Экземпляр на общем состоянии — для HTTP `service_factory`.
    pub fn from_shared(shared: Arc<Shared2<S>>) -> Self {
        Self { shared }
    }

    /// Общее состояние для HTTP-фабрики (см. [`crate::http`]).
    pub fn shared_state(session: S) -> Arc<Shared2<S>> {
        Arc::new(Self::build_inner(session))
    }

    fn build(session: S) -> Self {
        Self {
            shared: Arc::new(Self::build_inner(session)),
        }
    }

    fn build_inner(session: S) -> Shared2<S> {
        // Списки ресурсов и инструментов статичны для жизни процесса —
        // строим один раз через обычный диспетчер `Core`.
        let mut core = Core::new(session);
        let tools = Self::probe(&mut core, "tools/list", Value::Null)
            .and_then(|v| serde_json::from_value::<Vec<Tool>>(v["tools"].clone()).ok())
            .unwrap_or_default();
        let resources = Self::probe(&mut core, "resources/list", Value::Null)
            .and_then(|v| serde_json::from_value::<Vec<Resource>>(v["resources"].clone()).ok())
            .unwrap_or_default();
        let mut capabilities = ServerCapabilities::default();
        let mut resources_cap = rmcp::model::ResourcesCapability::default();
        resources_cap.subscribe = Some(false);
        capabilities.resources = Some(resources_cap);
        capabilities.tools = Some(rmcp::model::ToolsCapability::default());
        let mut info = ServerConfig::new(capabilities);
        info.server_info = Implementation::new("lumen", env!("CARGO_PKG_VERSION"));
        info.instructions = Some(SERVER_INSTRUCTIONS.to_string());
        Shared2 {
            core: Mutex::new(core),
            cancelled: Mutex::new(std::collections::HashSet::new()),
            inflight: Mutex::new(None),
            tools,
            resources,
            info,
        }
    }

    /// Один проход `Core::handle_request` для построения статических списков.
    fn probe(core: &mut Core<S>, method: &str, params: Value) -> Option<Value> {
        let resp = core.handle_request(&McpRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(Value::Null),
            method: method.to_string(),
            params,
        });
        resp.result
    }

    /// Диспетчер доменного метода под мьютексом — для неблокирующих
    /// обработчиков (`list_*`, `read_resource`).
    fn dispatch(&self, method: &str, params: Value) -> McpResponse {
        let mut core = self.shared.core.lock().unwrap_or_else(|e| e.into_inner());
        core.handle_request(&McpRequest {
            jsonrpc: "2.0".to_string(),
            id: Some(Value::Null),
            method: method.to_string(),
            params,
        })
    }


    /// Проставляет `resultType: "complete"` (SEP-2322) в результат,
    /// собранный `Core` вручную: конструкторы rmcp ставят поле сами,
    /// наш JSON-путь — нет, а схема 2026-07-28 требует его обязательным.
    /// Для legacy-пиров rmcp срежет поле сам
    /// (`strip_result_type_for_legacy_peer`).
    fn stamp_result_type(result: &mut Value) {
        if let Some(obj) = result.as_object_mut() {
            obj.insert("resultType".to_string(), json!("complete"));
        }
    }

    /// `McpResponse` → `std::result::Result<T, McpError>`: JSON-RPC-ошибка становится
    /// `Err`, результат десериализуется в тип SDK.
    fn into_result<T: DeserializeOwned>(resp: McpResponse) -> std::result::Result<T, McpError> {
        if let Some(err) = resp.error {
            return Err(McpError::new(
                ErrorCode(err.code),
                err.message,
                err.data,
            ));
        }
        serde_json::from_value(resp.result.unwrap_or_else(|| json!({}))).map_err(|e| {
            McpError::internal_error(format!("internal result decode: {e}"), None)
        })
    }

    /// Ответ «запрос отменён» — код -32800, как в неблокирующем цикле S5.
    fn cancelled_error() -> McpError {
        McpError::new(ErrorCode(-32800), "Request cancelled", None)
    }
}

impl<S: BrowserSession + Send + Sync + 'static> ServerHandler for LumenMcp<S> {
    fn get_info(&self) -> ServerConfig {
        self.shared.info.clone()
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = std::result::Result<ListToolsResult, McpError>> + Send + '_ {
        // Список статичен для жизни процесса — отдаём кэш без мьютекса.
        let result = serde_json::from_value::<ListToolsResult>(json!({
            "tools": &self.shared.tools,
            "resultType": "complete",
        }));
        std::future::ready(result.map_err(|e| {
            McpError::internal_error(format!("tools/list encode: {e}"), None)
        }))
    }

    fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = std::result::Result<ListResourcesResult, McpError>> + Send + '_ {
        let result = serde_json::from_value::<ListResourcesResult>(json!({
            "resources": &self.shared.resources,
            "resultType": "complete",
        }));
        std::future::ready(result.map_err(|e| {
            McpError::internal_error(format!("resources/list encode: {e}"), None)
        }))
    }

    fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<
        Output = std::result::Result<rmcp::model::ReadResourceResponse, McpError>,
    > + Send
           + '_ {
        let params = json!({ "uri": request.uri });
        let mut resp = self.dispatch("resources/read", params);
        if let Some(result) = resp.result.as_mut() {
            Self::stamp_result_type(result);
        }
        std::future::ready(Self::into_result::<rmcp::model::ReadResourceResult>(resp).map(Into::into))
    }

    /// `notifications/cancelled` (MCP-STD-S5): SDK уже отменил
    /// `context.ct` исполняемого запроса; здесь — учёт id для pre-cancelled
    /// случая и флаг прерывания `AutomationHandle::execute`.
    async fn on_cancelled(
        &self,
        notification: CancelledNotificationParam,
        _context: NotificationContext<RoleServer>,
    ) {
        let Some(request_id) = notification.request_id else { return };
        let id = serde_json::to_value(&request_id).unwrap_or(Value::Null);
        self.shared
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone());
        let inflight = self.shared.inflight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((inflight_id, flag)) = inflight.as_ref()
            && *inflight_id == id
        {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// `tools/call`: исполнение на `spawn_blocking` — `BrowserSession` `&mut`,
    /// async-цикл не должен ждать окно. `notifications/progress` шлёт тикер
    /// (≤1/100 мс) для долгих инструментов; `notifications/cancelled` SDK
    /// превращает в отмену `context.ct`, которую вотчер транслирует во
    /// флаг `lumen_driver::set_cancel_token` рабочего потока.
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, McpError> {
        let name = request.name.to_string();
        let id_val = serde_json::to_value(&context.id).unwrap_or(Value::Null);
        let pre_cancelled = self
            .shared
            .cancelled
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&id_val);
        if pre_cancelled {
            return Err(Self::cancelled_error());
        }

        // Флаг прерывания ожидания ответа окна (S5) — живёт в TLS рабочего
        // потока, который поднимет `execute` за ~50 мс.
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        *self.shared.inflight.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((id_val.clone(), flag.clone()));
        // Вотчер: rmcp отменяет context.ct по notifications/cancelled.
        let watcher = {
            let flag = flag.clone();
            let ct = context.ct.clone();
            tokio::spawn(async move {
                ct.cancelled().await;
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
            })
        };

        // Тикер прогресса — только для долгих инструментов и только при
        // наличии progressToken в `_meta` (MCP §Progress). rmcp переносит
        // `_meta` запроса в `context.meta` до вызова обработчика.
        let ticker = context
            .meta
            .get_progress_token()
            .filter(|_| PROGRESS_TOOLS.contains(&name.as_str()))
            .map(|token| {
                let peer = context.peer.clone();
                let name = name.clone();
                tokio::spawn(async move {
                    let mut progress = 0u64;
                    loop {
                        let _ = peer
                            .notify_progress(
                                rmcp::model::ProgressNotificationParam::new(
                                    token.clone(),
                                    progress as f64,
                                )
                                .with_message(format!("{name} in progress")),
                            )
                            .await;
                        progress += 1;
                        tokio::time::sleep(PROGRESS_INTERVAL).await;
                    }
                })
            });

        let shared = self.shared.clone();
        let params = json!({
            "name": name,
            "arguments": request.arguments.map(Value::Object).unwrap_or_else(|| json!({})),
        });
        let resp = tokio::task::spawn_blocking(move || {
            let result = {
                let mut core = shared.core.lock().unwrap_or_else(|e| e.into_inner());
                lumen_driver::set_cancel_token(Some(flag));
                let resp = core.on_tools_call(&id_val, &params);
                lumen_driver::set_cancel_token(None);
                resp
            };
            // Отмена во время исполнения: id в cancelled (on_cancelled) —
            // ответ заменяем ошибкой отмены, как в цикле S5.
            let cancelled_now = shared
                .cancelled
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&id_val);
            let mut resp = result;
            if cancelled_now {
                resp = McpResponse::err(id_val.clone(), -32800, "Request cancelled");
                shared
                    .cancelled
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id_val);
            }
            // Снять inflight, если это всё ещё наш запрос.
            {
                let mut inflight = shared.inflight.lock().unwrap_or_else(|e| e.into_inner());
                if inflight.as_ref().is_some_and(|(i, _)| *i == id_val) {
                    *inflight = None;
                }
            }
            resp
        })
        .await;

        watcher.abort();
        if let Some(t) = ticker {
            t.abort();
        }

        let resp = resp.map_err(|e| {
            McpError::internal_error(format!("tool worker failed: {e}"), None)
        })?;
        match resp.error {
            Some(err) => Err(McpError::new(ErrorCode(err.code), err.message, err.data)),
            None => {
                let mut result = resp.result.unwrap_or_else(|| json!({}));
                Self::stamp_result_type(&mut result);
                serde_json::from_value::<CallToolResult>(result)
                    .map(CallToolResponse::Complete)
                    .map_err(|e| {
                        McpError::internal_error(format!("tool result decode: {e}"), None)
                    })
            }
        }
    }
}

/// Запустить сервер на stdio (headless `lumen-mcp`, `--mcp` без порта).
/// Блокирует до закрытия транспорта.
pub fn serve_stdio<S>(session: S) -> Result<()>
where
    S: BrowserSession + Send + Sync + 'static,
{
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
    rt.block_on(async move {
        let handler = LumenMcp::new(session);
        let running = handler
            .serve(crate::transport::LineTransport::stdio())
            .await
            .map_err(|e| lumen_core::error::Error::Other(format!("MCP init: {e}")))?;
        running
            .waiting()
            .await
            .map_err(|e| lumen_core::error::Error::Other(format!("MCP worker: {e}")))?;
        Ok(())
    })
}

/// Обслужить одно TCP-соединение (accept-цикл остаётся синхронным —
/// соединения принимаются по одному, как раньше). Блокирует до разрыва.
pub fn serve_tcp<S>(session: S, stream: std::net::TcpStream, token: Option<String>) -> Result<()>
where
    S: BrowserSession + Send + Sync + 'static,
{
    serve_tcp_gated(
        session,
        stream,
        crate::transport::LineGate {
            token,
            consent: None,
        },
    )
}

/// `serve_tcp` с полным входным гейтом: токен + согласие пользователя
/// живого окна и одноразовый код доверия (MCP-STD-S7, `--mcp-live-port`).
pub fn serve_tcp_gated<S>(
    session: S,
    stream: std::net::TcpStream,
    gate: crate::transport::LineGate,
) -> Result<()>
where
    S: BrowserSession + Send + Sync + 'static,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
    rt.block_on(async move {
        let transport = crate::transport::LineTransport::tcp_gated(stream, gate)
            .map_err(|e| lumen_core::error::Error::Other(e.to_string()))?;
        let handler = LumenMcp::new(session);
        let running = handler
            .serve(transport)
            .await
            .map_err(|e| lumen_core::error::Error::Other(format!("MCP init: {e}")))?;
        running
            .waiting()
            .await
            .map_err(|e| lumen_core::error::Error::Other(format!("MCP worker: {e}")))?;
        Ok(())
    })
}

/// Размеры PNG из заголовка IHDR (байты 16–24, big endian); `None` — это не
/// PNG. Нужны `structuredContent` скриншот-инструмента (MCP-STD-S3) —
/// зависимость-декодер ради двух чисел не заводится.
fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    let signature: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if png.len() < 24 || png[..8] != signature {
        return None;
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    Some((width, height))
}

/// Аргумент `level` инструмента `list_console_messages` (MCP-STD-S4) в
/// [`ConsoleLevel`]; регистронезависимо, `None` — неизвестное значение.
fn parse_console_level(s: &str) -> Option<ConsoleLevel> {
    match s.to_ascii_lowercase().as_str() {
        "log" => Some(ConsoleLevel::Log),
        "info" => Some(ConsoleLevel::Info),
        "warn" => Some(ConsoleLevel::Warn),
        "error" => Some(ConsoleLevel::Error),
        _ => None,
    }
}

/// Подсказки `annotations` по фактическому эффекту инструмента
/// (MCP-STD-S3, правило брифа: destructive по умолчанию истина, ложь —
/// у чтений и навигации; idempotent — где повтор с теми же аргументами
/// сходится к тому же состоянию; openWorld — где эффект доходит до сети).
fn annotations(ro: bool, destr: bool, idem: bool, world: bool) -> Value {
    json!({
        "readOnlyHint": ro,
        "destructiveHint": destr,
        "idempotentHint": idem,
        "openWorldHint": world,
    })
}

/// `KeyboardEvent.code` по умолчанию из `key` (схема MCP: `code` необязателен).
/// Одна буква → `KeyA`, цифра → `Digit1`, пробел → `Space`, модификаторы — в
/// левую половину (`Shift` → `ShiftLeft`, как в DOM); у остальных (`Escape`,
/// `Enter`, `Tab`, `ArrowLeft`, `F1`…) `code` совпадает с `key`.
fn default_dom_code(key: &str) -> String {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => {
            return format!("Key{}", c.to_ascii_uppercase());
        }
        (Some(c), None) if c.is_ascii_digit() => return format!("Digit{c}"),
        (Some(' '), None) => return "Space".to_string(),
        _ => {}
    }
    match key {
        "Shift" => "ShiftLeft",
        "Control" => "ControlLeft",
        "Alt" => "AltLeft",
        "Meta" => "MetaLeft",
        _ => key,
    }
    .to_string()
}

/// Parse Target from JSON object.
/// Supports { "selector": "..." }, { "node_id": 123 }, or { "point": { "x": ..., "y": ... } }
fn parse_target(obj: &Value) -> Option<lumen_driver::Target> {
    // Голая строка — селектор. Это первая форма, которую пишет любой клиент
    // (`click {"target": "#b"}`), и до 2026-08-17 она проваливалась во все
    // ветки и молча превращалась в `body`: инструмент отвечал `success: true`,
    // клик уходил в центр страницы, а обработчик кнопки не срабатывал —
    // «клик через MCP ничего не делает» на ровном месте.
    if let Some(selector) = obj.as_str() {
        return Some(lumen_driver::Target::Selector(selector.to_string()));
    }

    if let Some(selector) = obj.get("selector").and_then(|v| v.as_str()) {
        return Some(lumen_driver::Target::Selector(selector.to_string()));
    }

    if let Some(node_id) = obj.get("node_id").and_then(|v| v.as_u64()) {
        return Some(lumen_driver::Target::NodeId(node_id as u32));
    }

    if let Some(point_obj) = obj.get("point").and_then(|v| v.as_object()) {
        let x = point_obj.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        let y = point_obj.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
        return Some(lumen_driver::Target::Point { x, y });
    }

    // Ни одна форма не подошла — это ошибка вызова, а не повод куда-нибудь
    // ткнуть. Прежний запасной `body` делал промах неотличимым от попадания.
    None
}

/// Сообщение об ошибке разбора цели — одно на все инструменты, принимающие
/// `target`, чтобы клиент видел полный список допустимых форм.
const TARGET_ERROR: &str =
    "Invalid target: expected a CSS-selector string, {\"selector\": \"…\"},      {\"node_id\": N} or {\"point\": {\"x\": …, \"y\": …}}";

// Helper function: base64 encode
fn base64_encode(data: &[u8]) -> String {
    use std::fmt::Write;

    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::new();

    let mut i = 0;
    while i < data.len() {
        let b1 = data[i];
        let b2 = if i + 1 < data.len() { data[i + 1] } else { 0 };
        let b3 = if i + 2 < data.len() { data[i + 2] } else { 0 };

        let n = ((b1 as u32) << 16) | ((b2 as u32) << 8) | (b3 as u32);

        let _ = write!(
            result,
            "{}{}{}{}",
            CHARSET[((n >> 18) & 0x3f) as usize] as char,
            CHARSET[((n >> 12) & 0x3f) as usize] as char,
            if i + 1 < data.len() {
                CHARSET[((n >> 6) & 0x3f) as usize] as char
            } else {
                '='
            },
            if i + 2 < data.len() {
                CHARSET[(n & 0x3f) as usize] as char
            } else {
                '='
            }
        );

        i += 3;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Минимальная заглушка BrowserSession для тестов MCP сервера.
    ///
    /// По умолчанию (`MockSession::default()`) все live-only методы отвечают
    /// честными Err-дефолтами трейта. `MockSession::auth_probe()` включает
    /// режим пробы HTTP-AUTH-LIVE-3: `resolve_auth_intercept` отвечает
    /// `Ok(false)` (неизвестный id) и запоминает дошедшее действие.
    struct MockSession {
        auth_probe: bool,
        auth_action: std::sync::Mutex<Option<AuthAction>>,
        /// MCP-STD-S4: журнал с неявными сквозными номерами (запись `i` имеет
        /// номер `i+1`, буфер только растёт) — как у живого окна, но проще:
        /// тесты наполняют напрямую и проверяют «с прошлого вызова».
        console: std::sync::Mutex<Vec<lumen_driver::ConsoleEntry>>,
        network: std::sync::Mutex<Vec<lumen_driver::NetworkEntry>>,
        /// MCP-STD-S5: искусственная задержка `wait` — чтобы тестировать
        /// неблокирующий цикл, отмену и прогресс на реальном времени.
        wait_sleep_ms: u64,
        /// Счётчик `wait`, прерванных отменой — наблюдаемость для тестов
        /// serve-цикла (ответ на отменённый запрос rmcp не отправляет).
        wait_cancelled: std::sync::Arc<std::sync::atomic::AtomicU32>,
    }

    impl MockSession {
        fn auth_probe() -> Self {
            Self {
                auth_probe: true,
                auth_action: std::sync::Mutex::new(None),
                console: std::sync::Mutex::new(Vec::new()),
                network: std::sync::Mutex::new(Vec::new()),
                wait_sleep_ms: 0,
                wait_cancelled: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            }
        }

        /// Ручка счётчика отмен — клонируется до переноса сессии в сервер.
        fn wait_cancelled(&self) -> std::sync::Arc<std::sync::atomic::AtomicU32> {
            std::sync::Arc::clone(&self.wait_cancelled)
        }

        /// Сессия с `wait`, который «выполняется» `ms` миллисекунд и
        /// прерывается по `lumen_driver::cancel_requested` (как живое окно).
        fn with_wait_sleep(ms: u64) -> Self {
            Self { wait_sleep_ms: ms, ..Self::default() }
        }

        fn push_console(&self, level: lumen_driver::ConsoleLevel, message: &str) {
            self.console.lock().unwrap_or_else(|e| e.into_inner()).push(lumen_driver::ConsoleEntry {
                level,
                message: message.to_owned(),
            });
        }

        fn push_network(&self, url: &str) {
            self.network.lock().unwrap_or_else(|e| e.into_inner()).push(lumen_driver::NetworkEntry {
                url: url.to_owned(),
                method: "GET".to_owned(),
                status: 200,
                size_bytes: 0,
                blocked: false,
                failed: false,
                reason: None,
                duration_ms: Some(1),
                request_id: None,
            });
        }
    }

    impl Default for MockSession {
        fn default() -> Self {
            Self {
                auth_probe: false,
                auth_action: std::sync::Mutex::new(None),
                console: std::sync::Mutex::new(Vec::new()),
                network: std::sync::Mutex::new(Vec::new()),
                wait_sleep_ms: 0,
                wait_cancelled: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
            }
        }
    }

    impl lumen_driver::BrowserSession for MockSession {
        fn resolve_auth_intercept(&mut self, _request_id: &str, action: AuthAction) -> Result<bool> {
            if !self.auth_probe {
                // Тот же честный дефолт, что у трейта (headless).
                return Err(lumen_core::error::Error::Other(
                    "resolve_auth_intercept: только для живого окна (--mcp-live-port)".into(),
                ));
            }
            *self.auth_action.lock().unwrap_or_else(|e| e.into_inner()) = Some(action);
            Ok(false)
        }
        fn screenshot(&self) -> lumen_core::error::Result<Vec<u8>> {
            Ok(b"PNG".to_vec())
        }

        fn a11y_tree(&self) -> lumen_core::error::Result<lumen_driver::A11yNode> {
            Ok(lumen_driver::A11yNode {
                node_id: 1,
                role: "document".to_string(),
                name: String::new(),
                description: String::new(),
                placeholder: String::new(),
                state: lumen_driver::A11yState::default(),
                bounds: None,
                children: vec![],
            })
        }

        fn query_a11y(&self, _q: &lumen_driver::AxQuery) -> lumen_core::error::Result<Option<lumen_driver::A11yNode>> {
            Ok(None)
        }

        fn query_a11y_all(&self, _q: &lumen_driver::AxQuery) -> lumen_core::error::Result<Vec<lumen_driver::A11yNode>> {
            Ok(vec![])
        }

        fn layout_snapshot(&self) -> lumen_core::error::Result<Vec<lumen_driver::BoxModel>> {
            Ok(vec![])
        }

        fn layout_snapshot_scoped(&self, _sel: &str) -> lumen_core::error::Result<Vec<lumen_driver::BoxModel>> {
            Ok(vec![])
        }

        fn screenshot_scoped(&self, _sel: &str) -> lumen_core::error::Result<Vec<u8>> {
            // Заголовок PNG с IHDR 37×53 — png_dimensions читает размеры
            // для structuredContent x-scope-screenshot (MCP-STD-S3).
            let mut png = vec![0x89u8, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
            png.extend_from_slice(&[0, 0, 0, 13]);
            png.extend_from_slice(b"IHDR");
            png.extend_from_slice(&37u32.to_be_bytes());
            png.extend_from_slice(&53u32.to_be_bytes());
            Ok(png)
        }

        fn display_list(&self) -> lumen_core::error::Result<String> {
            Ok(String::new())
        }

        fn display_list_scoped(&self, _sel: &str) -> lumen_core::error::Result<String> {
            Ok(String::new())
        }

        fn mem_report(&self) -> lumen_core::error::Result<String> {
            Ok("MEM_REPORT dl_cmds=0".to_string())
        }

        fn frame_stats(&self) -> lumen_core::error::Result<String> {
            Ok("FRAME_STATS shown=1 capacity=120 recorded=1".to_string())
        }

        fn animation_list(&self) -> lumen_core::error::Result<String> {
            Ok(r#"[{"kind":"script","node":4,"pseudo":null,"property":"opacity","state":"running"}]"#.to_string())
        }

        fn font_stats(&self) -> lumen_core::error::Result<String> {
            Ok("glyph_atlas: glyphs 4 / 0.4 KiB glyphs of 256 KiB texture | inserts 4 hits 1 rejected 0 out_of_space 0 evicted 0 resets 0\nfaces: 1".to_string())
        }

        fn stylesheets(&self) -> lumen_core::error::Result<String> {
            Ok(
                r#"[{"node":3,"href":null,"disabled":false,"media":"","rules":2},{"node":5,"href":"http://localhost/example.css","disabled":false,"media":"print","rules":0}]"#
                    .to_string(),
            )
        }

        // MCP-TOTAL-S7g-1: "req-1" serves "hello" in base64 ("aGVsbG8="),
        // any other id is an honest "no body" error — enough to exercise the
        // tool plumbing (arg parsing, BiDi response shape, error text).
        fn response_body(&self, request_id: &str) -> lumen_core::error::Result<String> {
            if request_id == "req-1" {
                Ok(lumen_core::hash::base64_encode(b"hello"))
            } else {
                Err(lumen_core::error::Error::Other(format!(
                    "response_body: нет тела для запроса {request_id}"
                )))
            }
        }

        fn computed_style(&self, _sel: &str) -> lumen_core::error::Result<Option<lumen_driver::ComputedProperties>> {
            Ok(None)
        }

        fn network_log(&self) -> lumen_core::error::Result<Vec<lumen_driver::NetworkEntry>> {
            Ok(self.network.lock().unwrap_or_else(|e| e.into_inner()).clone())
        }

        fn console_log(&self) -> lumen_core::error::Result<Vec<lumen_driver::ConsoleEntry>> {
            Ok(self.console.lock().unwrap_or_else(|e| e.into_inner()).clone())
        }

        // MCP-STD-S4: запись i имеет сквозной номер i+1; next_cursor —
        // номер следующей записи (len+1), «с прошлого вызова» работает,
        // потому что буфер только растёт.
        fn console_log_since(
            &self,
            since: u64,
        ) -> lumen_core::error::Result<(Vec<lumen_driver::ConsoleEntry>, u64)> {
            let log = self.console.lock().unwrap_or_else(|e| e.into_inner());
            let skip = since.saturating_sub(1) as usize;
            let skip = skip.min(log.len());
            Ok((log[skip..].to_vec(), log.len() as u64 + 1))
        }

        fn network_log_since(
            &self,
            since: u64,
        ) -> lumen_core::error::Result<(Vec<lumen_driver::NetworkEntry>, u64)> {
            let log = self.network.lock().unwrap_or_else(|e| e.into_inner());
            let skip = since.saturating_sub(1) as usize;
            let skip = skip.min(log.len());
            Ok((log[skip..].to_vec(), log.len() as u64 + 1))
        }

        fn computed_style_snapshot(&self, _sel: &str) -> lumen_core::error::Result<Option<lumen_driver::ComputedStyleSnapshot>> {
            Ok(None)
        }

        fn current_url(&self) -> String {
            "about:blank".to_string()
        }

        fn navigate(&mut self, url: &str) -> lumen_core::error::Result<()> {
            if url.starts_with("fail://") {
                return Err(lumen_core::error::Error::Network("boom".to_string()));
            }
            Ok(())
        }

        fn list_tabs(&self) -> lumen_core::error::Result<Vec<lumen_driver::TabInfo>> {
            Ok(vec![
                lumen_driver::TabInfo { id: 1, url: "https://a.test/".into(), title: "A".into(), active: false },
                lumen_driver::TabInfo { id: 2, url: "https://b.test/popup".into(), title: "B".into(), active: true },
            ])
        }

        fn switch_tab(&mut self, id: usize) -> lumen_core::error::Result<()> {
            if id > 2 {
                return Err(lumen_core::error::Error::Other(format!("нет вкладки {id}")));
            }
            Ok(())
        }

        fn close_tab(&mut self, id: usize) -> lumen_core::error::Result<()> {
            self.switch_tab(id)
        }

        fn click(&mut self, _t: &lumen_driver::Target) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn type_text(&mut self, _t: &lumen_driver::Target, _text: &str) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn scroll(&mut self, _t: &lumen_driver::Target, _d: lumen_driver::ScrollDelta) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn wait(&mut self, _c: lumen_driver::WaitCondition, _ms: u64) -> lumen_core::error::Result<()> {
            // MCP-STD-S5: «долгое» ожидание с проверкой отмены — как
            // `AutomationHandle::execute` живого окна.
            let deadline = std::time::Instant::now()
                + std::time::Duration::from_millis(self.wait_sleep_ms);
            while std::time::Instant::now() < deadline {
                if lumen_driver::cancel_requested() {
                    self.wait_cancelled
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    return Err(lumen_core::error::Error::Other("wait cancelled".into()));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(())
        }

        fn eval(&mut self, js: &str) -> lumen_core::error::Result<String> {
            // MCP-TOTAL-S7f: второй заход `eval_await_promise` читает глобал с
            // осевшим исходом — отвечаем исполнением с значением 42.
            if js.contains("__lumen_await") {
                Ok("{\"state\":\"fulfilled\",\"value\":42}".to_string())
            } else {
                Ok("null".to_string())
            }
        }

        fn eval_with_timeout(&mut self, _js: &str, timeout_ms: u64) -> lumen_core::error::Result<String> {
            Ok(format!("\"waited {timeout_ms}\""))
        }

        fn query(&self, _sel: &str) -> lumen_core::error::Result<Vec<lumen_driver::NodeRef>> {
            Ok(vec![])
        }

        fn query_scoped(&self, _root_sel: &str, _sel: &str) -> lumen_core::error::Result<Vec<lumen_driver::NodeRef>> {
            Ok(vec![])
        }

        fn relayout_scoped(&mut self, _sel: &str) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn eval_scoped(&mut self, _sel: &str, _js: &str) -> lumen_core::error::Result<String> {
            Ok("null".to_string())
        }

        fn layout_box_by_selector(&self, _sel: &str) -> lumen_core::error::Result<Option<lumen_driver::BoxModel>> {
            Ok(None)
        }

        fn all_layout_boxes_by_selector(&self, _sel: &str) -> lumen_core::error::Result<Vec<lumen_driver::BoxModel>> {
            Ok(vec![])
        }

        fn explain_element(&self, _sel: &str) -> lumen_core::error::Result<lumen_driver::ExplainElement> {
            Ok(lumen_driver::ExplainElement::default())
        }

        fn explain_page(&self) -> lumen_core::error::Result<lumen_driver::ExplainPage> {
            Ok(lumen_driver::ExplainPage::default())
        }

        fn fingerprint_profile(&self) -> lumen_driver::FingerprintProfile {
            lumen_driver::FingerprintProfile::Standard
        }

        fn set_fingerprint_profile(&mut self, _p: lumen_driver::FingerprintProfile) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn user_agent(&self) -> String {
            "Lumen/0.1".to_string()
        }

        fn set_user_agent(&mut self, _ua: &str) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn set_clock(&mut self, _mode: lumen_driver::ClockMode) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn set_rng_seed(&mut self, _seed: Option<u64>) -> lumen_core::error::Result<()> {
            Ok(())
        }

        fn freeze_fingerprint(&mut self, _profile: lumen_driver::FingerprintProfile) -> lumen_core::error::Result<()> {
            Ok(())
        }
    }

    fn make_request(method: &str, params: serde_json::Value) -> String {
        serde_json::to_string(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        }))
        .unwrap()
    }

    fn run_one<S: lumen_driver::BrowserSession>(
        server: &mut TestServer<S>,
        req_json: &str,
    ) -> McpResponse {
        let req: McpRequest = serde_json::from_str(req_json).expect("request json");
        server.core.handle_request(&req)
    }

    #[test]
    fn resources_list_returns_eleven_resources() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("resources/list", serde_json::json!({}));
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let resources = resp.result.unwrap()["resources"].as_array().cloned().unwrap_or_default();
        assert_eq!(resources.len(), 11);
        let uris: Vec<_> = resources.iter().map(|r| r["uri"].as_str().unwrap_or("")).collect();
        assert!(uris.contains(&"resource://screenshot"));
        assert!(uris.contains(&"resource://a11y_tree"));
        assert!(uris.contains(&"resource://layout"));
        assert!(uris.contains(&"resource://console"));
        assert!(uris.contains(&"resource://network"));
        assert!(uris.contains(&"resource://x-display-list"));
        assert!(uris.contains(&"resource://x-mem-report"));
        assert!(uris.contains(&"resource://x-frame-stats"));
        assert!(uris.contains(&"resource://x-animations"));
        assert!(uris.contains(&"resource://x-font-stats"));
        assert!(uris.contains(&"resource://x-stylesheets"));
    }

    /// ADR-024 L1: маркер `experimental` живёт в `_meta`
    /// (`dev.lumen/experimental`, MCP-STD-S3) — поле верхнего уровня
    /// нестандартно и ни у одного ресурса его быть не должно.
    #[test]
    fn resources_list_marks_only_x_prefixed_resources_as_experimental() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("resources/list", serde_json::json!({}));
        let resp = run_one(&mut server, &req);
        let resources = resp.result.unwrap()["resources"].as_array().cloned().unwrap_or_default();
        for resource in &resources {
            let uri = resource["uri"].as_str().unwrap_or("");
            assert!(
                resource.get("experimental").is_none(),
                "{uri} must not carry a top-level experimental key (it moved to _meta)"
            );
            if uri.starts_with("resource://x-") {
                assert_eq!(
                    resource["_meta"][crate::protocol::META_EXPERIMENTAL],
                    true,
                    "{uri} must be marked experimental in _meta"
                );
            } else {
                assert!(
                    resource.get("_meta").is_none(),
                    "{uri} must not carry a _meta key at all"
                );
            }
        }
    }

    #[test]
    fn tools_list_returns_sixty_two_tools() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("tools/list", serde_json::json!({}));
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let tools = resp.result.unwrap()["tools"].as_array().cloned().unwrap_or_default();
        assert_eq!(tools.len(), 62);
        let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap_or("")).collect();
        assert!(names.contains(&"navigate"));
        assert!(names.contains(&"new_tab"));
        assert!(names.contains(&"reload"));
        assert!(names.contains(&"go_back"));
        assert!(names.contains(&"go_forward"));
        assert!(names.contains(&"list_tabs"));
        // MCP-STD-S4: скриншот и логи — инструментами.
        assert!(names.contains(&"take_screenshot"));
        assert!(names.contains(&"list_console_messages"));
        assert!(names.contains(&"list_network_requests"));
        assert!(names.contains(&"switch_tab"));
        assert!(names.contains(&"close_tab"));
        assert!(names.contains(&"click"));
        assert!(names.contains(&"type"));
        assert!(names.contains(&"scroll"));
        assert!(names.contains(&"set_files"));
        assert!(names.contains(&"pointer_move"));
        assert!(names.contains(&"pointer_down"));
        assert!(names.contains(&"pointer_up"));
        assert!(names.contains(&"key_down"));
        assert!(names.contains(&"key_up"));
        assert!(names.contains(&"type_focused"));
        assert!(names.contains(&"release_actions"));
        assert!(names.contains(&"set_input_mode"));
        assert!(names.contains(&"wheel"));
        assert!(names.contains(&"user_prompt"));
        assert!(names.contains(&"handle_user_prompt"));
        assert!(names.contains(&"list_downloads"));
        assert!(names.contains(&"start_download"));
        assert!(names.contains(&"cancel_download"));
        assert!(names.contains(&"print_to_pdf"));
        assert!(names.contains(&"get_response_body"));
        assert!(names.contains(&"set_offline"));
        assert!(names.contains(&"set_user_agent"));
        assert!(names.contains(&"set_timezone"));
        assert!(names.contains(&"set_permission"));
        assert!(names.contains(&"set_viewport"));
        assert!(names.contains(&"set_fullscreen"));
        assert!(names.contains(&"focus_window"));
        assert!(names.contains(&"get_window_rect"));
        assert!(names.contains(&"computed_a11y"));
        assert!(names.contains(&"wait"));
        assert!(names.contains(&"eval"));
        assert!(names.contains(&"query"));
        assert!(names.contains(&"add_intercept"));
        assert!(names.contains(&"remove_intercept"));
        assert!(names.contains(&"resolve_intercept"));
        assert!(names.contains(&"continue_with_auth"));
        assert!(names.contains(&"poll_intercepts"));
        assert!(names.contains(&"list_cookies"));
        assert!(names.contains(&"set_cookie"));
        assert!(names.contains(&"delete_cookie"));
        assert!(names.contains(&"add_preload_script"));
        assert!(names.contains(&"remove_preload_script"));
        assert!(names.contains(&"x-explain-element"));
        assert!(names.contains(&"x-explain-page"));
        assert!(names.contains(&"x-scope-layout"));
        assert!(names.contains(&"x-scope-screenshot"));
        assert!(names.contains(&"x-scope-display-list"));
        assert!(names.contains(&"x-scope-query"));
        assert!(names.contains(&"x-scope-relayout"));
        assert!(names.contains(&"x-scope-eval"));
        assert!(names.contains(&"x-computed-style"));
    }

    /// MCP-STD-S4: `take_screenshot` — изображение в `content`, размеры в
    /// `structuredContent` (как у `x-scope-screenshot`, MCP-STD-S3), без
    /// чтения ресурсов.
    #[test]
    fn take_screenshot_returns_image_content() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "take_screenshot", "arguments": {} }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["type"], "image");
        assert_eq!(result["content"][0]["mimeType"], "image/png");
        assert!(result["content"][0]["data"].as_str().is_some_and(|d| !d.is_empty()));
        assert!(result["structuredContent"]["width"].is_u64());
        assert!(result["structuredContent"]["height"].is_u64());
    }

    /// MCP-STD-S4: без `since_cursor` первый вызов отдаёт всё накопленное,
    /// повторный — только записи, появившиеся после прошлого ответа; курсор
    /// двигается и через записи, снятые фильтром `level`.
    #[test]
    fn list_console_messages_returns_only_new_records() {
        let session = MockSession::default();
        session.push_console(lumen_driver::ConsoleLevel::Log, "hello");
        session.push_console(lumen_driver::ConsoleLevel::Error, "boom");
        let mut server = TestServer::new(session);

        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "list_console_messages", "arguments": {} }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        let messages = result["structuredContent"]["messages"].as_array().cloned().unwrap();
        assert_eq!(messages.len(), 2);
        let cursor = result["structuredContent"]["next_cursor"].as_u64().unwrap();
        assert_eq!(cursor, 3);

        // Новые записи + фильтр: курсор поглощает и отфильтрованное.
        server.core.session.push_console(lumen_driver::ConsoleLevel::Log, "later log");
        server.core.session.push_console(lumen_driver::ConsoleLevel::Error, "later error");
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "list_console_messages", "arguments": { "level": "error" } }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        let messages = result["structuredContent"]["messages"].as_array().cloned().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["message"], "later error");
        assert_eq!(result["structuredContent"]["next_cursor"].as_u64().unwrap(), 5);

        // Явный `since_cursor` отматывает назад — повторная выдача старых
        // записей не «с прошлого вызова», а по запросу.
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "list_console_messages", "arguments": { "since_cursor": 1 } }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        let messages = result["structuredContent"]["messages"].as_array().cloned().unwrap();
        assert_eq!(messages.len(), 4);

        // Неизвестный уровень — ошибка параметров, не результат isError.
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "list_console_messages", "arguments": { "level": "loud" } }),
        );
        let resp = run_one(&mut server, &req);
        assert_eq!(resp.error.unwrap().code, -32602);
    }

    /// MCP-STD-S4: тот же курсорный контракт у `list_network_requests`, плюс
    /// фильтр `url_contains` без учёта регистра.
    #[test]
    fn list_network_requests_cursor_and_url_filter() {
        let session = MockSession::default();
        session.push_network("https://a.test/one");
        session.push_network("https://b.test/two");
        let mut server = TestServer::new(session);

        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "list_network_requests", "arguments": {} }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        let requests = result["structuredContent"]["requests"].as_array().cloned().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(result["structuredContent"]["next_cursor"].as_u64().unwrap(), 3);

        server.core.session.push_network("https://a.test/three");
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "list_network_requests", "arguments": { "url_contains": "A.TEST" } }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        let requests = result["structuredContent"]["requests"].as_array().cloned().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0]["url"], "https://a.test/three");
        assert_eq!(result["structuredContent"]["next_cursor"].as_u64().unwrap(), 4);
    }

    /// MCP-STD-S4: все три инструмента — чтения: `readOnlyHint` и
    /// `destructiveHint: false` (правило брифа S3).
    #[test]
    fn s4_tools_are_read_only() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("tools/list", serde_json::json!({}));
        let tools = run_one(&mut server, &req).result.unwrap()["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for tool in &tools {
            let name = tool["name"].as_str().unwrap_or("");
            if matches!(name, "take_screenshot" | "list_console_messages" | "list_network_requests") {
                assert_eq!(tool["annotations"]["readOnlyHint"], true, "{name}");
                assert_eq!(tool["annotations"]["destructiveHint"], false, "{name}");
            }
        }
    }

    /// ADR-024 L1 + MCP-STD-S3: у каждого инструмента есть `title` и
    /// `annotations` с четырьмя подсказками; маркер `experimental` живёт
    /// в `_meta` (`dev.lumen/experimental`) — поля верхнего уровня
    /// `experimental` ни у одного инструмента быть не должно.
    #[test]
    fn tools_list_marks_only_x_prefixed_tools_as_experimental() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("tools/list", serde_json::json!({}));
        let resp = run_one(&mut server, &req);
        let tools = resp.result.unwrap()["tools"].as_array().cloned().unwrap_or_default();
        for tool in &tools {
            let name = tool["name"].as_str().unwrap_or("");
            assert!(
                tool.get("experimental").is_none(),
                "{name} must not carry a top-level experimental key (it moved to _meta)"
            );
            assert!(!tool["title"].as_str().unwrap_or("").is_empty(), "{name} must carry a title");
            let ann = &tool["annotations"];
            for hint in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
                assert!(ann[hint].is_boolean(), "{name}: annotations.{hint} must be a boolean");
            }
            if name.starts_with("x-") {
                assert_eq!(
                    tool["_meta"][crate::protocol::META_EXPERIMENTAL],
                    true,
                    "{name} must be marked experimental in _meta"
                );
            } else {
                assert!(
                    tool.get("_meta").is_none(),
                    "{name} must not carry a _meta key at all"
                );
            }
        }
    }

    /// Схема инструментов без аргументов — рекомендуемая спецификацией форма
    /// `{"type":"object","additionalProperties":false}` (MCP §Tools, MCP-STD-S3).
    #[test]
    fn tools_without_arguments_carry_closed_object_schema() {
        let no_arg_tools = [
            "go_back",
            "go_forward",
            "list_tabs",
            "pointer_up",
            "release_actions",
            "user_prompt",
            "list_downloads",
            "x-explain-page",
            "poll_intercepts",
            "list_cookies",
            "focus_window",
            "get_window_rect",
        ];
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("tools/list", serde_json::json!({}));
        let resp = run_one(&mut server, &req);
        let tools = resp.result.unwrap()["tools"].as_array().cloned().unwrap_or_default();
        for name in no_arg_tools {
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{name} must be listed"));
            assert_eq!(
                tool["inputSchema"],
                serde_json::json!({ "type": "object", "additionalProperties": false }),
                "{name}"
            );
        }
    }

    /// Порядок `tools/list` детерминированный (MCP §Tools SHOULD) — литерал,
    /// закреплён тестом: два вызова дают одну и ту же последовательность имён.
    #[test]
    fn tools_list_order_is_deterministic() {
        let names = |server: &mut TestServer<MockSession>| {
            let req = make_request("tools/list", serde_json::json!({}));
            let resp = run_one(server, &req);
            resp.result.unwrap()["tools"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|t| t["name"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        let mut a = TestServer::new(MockSession::default());
        let mut b = TestServer::new(MockSession::default());
        let first = names(&mut a);
        let second = names(&mut b);
        assert_eq!(first, second);
        assert_eq!(first.first().map(String::as_str), Some("navigate"));
    }

    /// MCP-TOTAL-S7h: существующий файл не перезаписывается молча — без
    /// `overwrite` граница MCP отвечает ошибкой до вызова сессии, а с
    /// `overwrite: true` проверка проходится и вызов доезжает до сессии
    /// (здесь — до честного headless-дефолта трейта).
    #[test]
    fn print_to_pdf_refuses_an_existing_file_without_overwrite() {
        let path = std::env::temp_dir().join("lumen-mcp-print-to-pdf-overwrite-test.pdf");
        std::fs::write(&path, b"stale").expect("write test file");

        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "print_to_pdf", "arguments": { "path": path.to_string_lossy() } }),
        );
        let resp = run_one(&mut server, &req);
        // -32603 на границе инструмента оседает isError-результатом
        // (`on_tools_call`), не JSON-RPC-ошибкой.
        let result = resp.result.expect("existing file without overwrite must be an error");
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("already exists"), "{text}");

        // Файл не тронут: ошибка дошла до клиента до всякой печати.
        assert_eq!(std::fs::read(&path).expect("file must survive"), b"stale");

        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({
                "name": "print_to_pdf",
                "arguments": { "path": path.to_string_lossy(), "overwrite": true }
            }),
        );
        let resp = run_one(&mut server, &req);
        let result = resp.result.expect("MockSession has no live window");
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            text.contains("только для живого окна"),
            "overwrite must reach the session call: {text}"
        );

        std::fs::remove_file(&path).ok();
    }

    /// Инструменты ввода, файлового input, JS-диалогов, загрузок и оконных
    /// вызовов — только для живого окна: сессия без живого окна отвечает
    /// `isError: true` с честным текстом дефолта трейта (MCP-TOTAL-S1b, S7a,
    /// S7b, S7c, S7d, S4b), а не молчаливым успехом.
    #[test]
    fn input_tools_error_without_a_live_window() {
        let calls = [
            ("pointer_move", serde_json::json!({ "x": 10.0, "y": 20.0 })),
            ("pointer_down", serde_json::json!({ "x": 10.0, "y": 20.0 })),
            ("pointer_up", serde_json::json!({})),
            ("key_down", serde_json::json!({ "key": "Escape" })),
            ("key_up", serde_json::json!({ "key": "Escape" })),
            ("type_focused", serde_json::json!({ "text": "hi" })),
            // MCP-TOTAL-S7e: навигация по истории — тоже только живого окна.
            ("reload", serde_json::json!({})),
            ("go_back", serde_json::json!({})),
            ("go_forward", serde_json::json!({})),
            // MCP-TOTAL-S7d: release_actions и колесо — тоже только живого окна.
            ("release_actions", serde_json::json!({})),
            // MCP-TOTAL-S6: режим ввода — тоже только живого окна.
            ("set_input_mode", serde_json::json!({ "mode": "os" })),
            ("wheel", serde_json::json!({ "x": 10.0, "y": 20.0, "delta_y": 120.0 })),
            // MCP-TOTAL-S7b: файловый input — тоже только живого окна.
            ("set_files", serde_json::json!({ "target": "#f", "paths": ["C:/tmp/a.txt"] })),
            // MCP-TOTAL-S7a: JS-диалоги — тоже только живого окна.
            ("user_prompt", serde_json::json!({})),
            ("handle_user_prompt", serde_json::json!({ "accept": true })),
            // MCP-TOTAL-S7c: загрузки — тоже только живого окна.
            ("list_downloads", serde_json::json!({})),
            ("start_download", serde_json::json!({ "url": "file:///tmp/a.bin" })),
            ("cancel_download", serde_json::json!({ "id": 1 })),
            // MCP-TOTAL-S7h: печать в PDF — тоже только живого окна
            // (путь несуществующий, чтобы дойти до сессии, а не до
            // overwrite-проверки на границе MCP).
            ("print_to_pdf", serde_json::json!({ "path": "out.pdf" })),
            // MCP-TOTAL-S4b: fullscreen, фокус и rect окна — тоже только
            // живого окна.
            ("set_fullscreen", serde_json::json!({ "enabled": true })),
            ("focus_window", serde_json::json!({})),
            ("get_window_rect", serde_json::json!({})),
        ];
        for (name, args) in calls {
            let mut server = TestServer::new(MockSession::default());
            let req = make_request("tools/call", serde_json::json!({ "name": name, "arguments": args }));
            let resp = run_one(&mut server, &req);
            assert!(resp.error.is_none(), "{name}");
            let result = resp.result.unwrap_or_else(|| panic!("{name} must answer"));
            assert_eq!(result["isError"], true, "{name}");
            let text = result["content"][0]["text"].as_str().unwrap_or("");
            assert!(text.contains("только для живого окна"), "{name}: {text}");
        }
    }

    /// Четыре инструмента эмуляции — только для живого окна (Err-дефолты
    /// трейта из MCP-TOTAL-S1a): сессия без живого окна отвечает
    /// `isError: true` с текстом дефолта, не молчаливым успехом;
    /// `set_user_agent` в headless-сессии работает (InProcessSession его
    /// реализует) — проверяем и это.
    #[test]
    fn emulation_tools_error_without_a_live_window() {
        let calls = [
            ("set_offline", serde_json::json!({ "offline": true })),
            ("set_timezone", serde_json::json!({ "timezone": "Asia/Tokyo" })),
            ("set_permission", serde_json::json!({ "name": "geolocation", "state": "granted" })),
            // MCP-TOTAL-S4a: эмуляция viewport — тоже только живого окна.
            ("set_viewport", serde_json::json!({ "width": 375.0, "height": 667.0 })),
            ("computed_a11y", serde_json::json!({ "selectors": ["button"] })),
        ];
        for (name, args) in calls {
            let mut server = TestServer::new(MockSession::default());
            let req = make_request("tools/call", serde_json::json!({ "name": name, "arguments": args }));
            let resp = run_one(&mut server, &req);
            assert!(resp.error.is_none(), "{name}");
            let result = resp.result.unwrap_or_else(|| panic!("{name} must answer"));
            assert_eq!(result["isError"], true, "{name}");
            let text = result["content"][0]["text"].as_str().unwrap_or("");
            assert!(text.contains("только для живого окна"), "{name}: {text}");
        }
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "set_user_agent", "arguments": { "user_agent": "Probe/1.0" } }),
        );
        let resp = run_one(&mut server, &req);
        let result = resp.result.unwrap();
        assert_eq!(result["isError"], false);
        assert_eq!(result["structuredContent"]["user_agent"], "Probe/1.0");
    }

    /// Десять инструментов перехвата, cookies и preload — только для живого
    /// окна (Err-дефолты трейта из MCP-TOTAL-S1a): сессия без живого окна
    /// отвечает `isError: true` с текстом дефолта, не молчаливым успехом
    /// (MCP-TOTAL-S1d).
    #[test]
    fn intercept_tools_error_without_a_live_window() {
        let calls = [
            ("add_intercept", serde_json::json!({ "phases": ["beforeRequestSent"], "url_patterns": ["http://localhost/"] })),
            ("remove_intercept", serde_json::json!({ "id": "intercept-1" })),
            ("resolve_intercept", serde_json::json!({ "request_id": "req-1", "continue": true })),
            ("continue_with_auth", serde_json::json!({ "request_id": "req-1", "action": "provide", "username": "u", "password": "p" })),
            ("poll_intercepts", serde_json::json!({})),
            ("list_cookies", serde_json::json!({})),
            ("set_cookie", serde_json::json!({
                "name": "k", "value": "v", "domain": "localhost", "path": "/",
                "secure": false, "http_only": false, "same_site": "lax", "expiry": 0
            })),
            ("delete_cookie", serde_json::json!({ "name": "k", "domain": "localhost", "path": "/" })),
            ("add_preload_script", serde_json::json!({ "function_declaration": "() => {}" })),
            ("remove_preload_script", serde_json::json!({ "id": "preload-1" })),
        ];
        for (name, args) in calls {
            let mut server = TestServer::new(MockSession::default());
            let req = make_request("tools/call", serde_json::json!({ "name": name, "arguments": args }));
            let resp = run_one(&mut server, &req);
            assert!(resp.error.is_none(), "{name}");
            let result = resp.result.unwrap_or_else(|| panic!("{name} must answer"));
            assert_eq!(result["isError"], true, "{name}");
            let text = result["content"][0]["text"].as_str().unwrap_or("");
            assert!(text.contains("только для живого окна"), "{name}: {text}");
        }
    }

    /// Неизвестная фаза перехвата и чужой тип аргумента — `-32602` до вызова
    /// сессии, не `-32603` (MCP-TOTAL-S1d). Фаза `authRequired` с
    /// HTTP-AUTH-LIVE-3 легальна — доезжает до сессии (MockSession отвечает
    /// честным Err-дефолтом), не `-32602`.
    #[test]
    fn add_intercept_rejects_unsupported_phase_and_wrong_types() {
        let calls = [
            (
                serde_json::json!({ "phases": ["bogus"], "url_patterns": [] }),
                "Unsupported phase",
            ),
            (
                serde_json::json!({ "phases": ["beforeRequestSent", 42], "url_patterns": [] }),
                "array of strings",
            ),
            (
                serde_json::json!({ "phases": ["beforeRequestSent"], "url_patterns": "http://x/" }),
                "array of strings",
            ),
        ];
        for (args, expected) in calls {
            let mut server = TestServer::new(MockSession::default());
            let req = make_request("tools/call", serde_json::json!({ "name": "add_intercept", "arguments": args }));
            let resp = run_one(&mut server, &req);
            let err = resp.error.unwrap_or_else(|| panic!("{args} must be a -32602 error"));
            assert_eq!(err.code, -32602, "{args}");
            assert!(err.message.contains(expected), "{args}: {}", err.message);
        }
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "add_intercept", "arguments": {
                "phases": ["authRequired"], "url_patterns": [] } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none(), "authRequired must reach the session");
        let result = resp.result.unwrap();
        assert_eq!(result["isError"], true);
        assert!(result["content"][0]["text"].as_str().unwrap_or("").contains("только для живого окна"));
    }

    /// MCP-TOTAL-S7g-2: неверный тип override-поля `resolve_intercept` —
    /// `-32602` до вызова сессии (чужая ФАЗА — не здесь, а честной ошибкой
    /// живого окна; она покрыта тестом драйвера).
    #[test]
    fn resolve_intercept_rejects_wrong_typed_override_values() {
        let calls = [
            serde_json::json!({ "request_id": "req-1", "continue": true, "url": 42 }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "method": 42 }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "headers": "X-Probe: 1" }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "headers": [{ "name": "X-Probe" }] }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "body": 42 }),
            // MCP-TOTAL-S7g-3: status — целое 100..=599, всё прочее — -32602.
            serde_json::json!({ "request_id": "req-1", "continue": true, "status": "404" }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "status": 42.5 }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "status": 99 }),
            serde_json::json!({ "request_id": "req-1", "continue": true, "status": 600 }),
        ];
        for args in calls {
            let mut server = TestServer::new(MockSession::default());
            let req = make_request("tools/call", serde_json::json!({ "name": "resolve_intercept", "arguments": args }));
            let resp = run_one(&mut server, &req);
            let err = resp.error.unwrap_or_else(|| panic!("{args} must be a -32602 error"));
            assert_eq!(err.code, -32602, "{args}");
        }
    }

    /// MCP-TOTAL-S7g-3: `reason_phrase` отвергается на границе MCP — движок
    /// не несёт wire-фразу (h1 бросает её при парсинге, h2/h3 не несут,
    /// потребители выводят текст из кода), применить её некуда; молчаливая
    /// потеря запрещена.
    #[test]
    fn resolve_intercept_rejects_reason_phrase() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "resolve_intercept", "arguments": {
                "request_id": "req-1", "continue": true, "reason_phrase": "Gone" } }),
        );
        let resp = run_one(&mut server, &req);
        let err = resp.error.expect("reason_phrase must be a -32602 error");
        assert_eq!(err.code, -32602);
        assert!(err.message.contains("status text"), "{}", err.message);
    }

    /// MCP-TOTAL-S7g-3: `status` парсится и доезжает до сессии (MockSession
    /// отвечает canned-ошибкой «только для живого окна» через `isError` —
    /// сам провод override-полей покрыт тестами драйвера).
    #[test]
    fn resolve_intercept_parses_status_field() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "resolve_intercept", "arguments": {
                "request_id": "req-1", "continue": true, "status": 404 } }),
        );
        let resp = run_one(&mut server, &req);
        // Parsing passed — the JSON-RPC error field is empty and the tool
        // layer reports the headless session's live-window rejection.
        assert!(resp.error.is_none());
        let result = resp.result.expect("headless session must answer");
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("только для живого окна"), "{text}");
    }

    /// HTTP-AUTH-LIVE-3: неверные аргументы `continue_with_auth` — честный
    /// `-32602` до вызова сессии: creds без `provide`, `provide` без полных
    /// creds, чужой тип, неизвестное действие, отсутствующие поля.
    #[test]
    fn continue_with_auth_rejects_bad_arguments() {
        let calls = [
            serde_json::json!({ "action": "provide", "username": "u", "password": "p" }),
            serde_json::json!({ "request_id": "req-1" }),
            serde_json::json!({ "request_id": "req-1", "action": "restart" }),
            // provide без полных creds.
            serde_json::json!({ "request_id": "req-1", "action": "provide" }),
            serde_json::json!({ "request_id": "req-1", "action": "provide", "username": "u" }),
            serde_json::json!({ "request_id": "req-1", "action": "provide", "username": 42, "password": "p" }),
            // creds только при provide.
            serde_json::json!({ "request_id": "req-1", "action": "default", "username": "u", "password": "p" }),
            serde_json::json!({ "request_id": "req-1", "action": "cancel", "username": "u" }),
        ];
        for args in calls {
            let mut server = TestServer::new(MockSession::default());
            let req = make_request("tools/call", serde_json::json!({ "name": "continue_with_auth", "arguments": args }));
            let resp = run_one(&mut server, &req);
            let err = resp.error.unwrap_or_else(|| panic!("{args} must be a -32602 error"));
            assert_eq!(err.code, -32602, "{args}");
        }
    }

    /// HTTP-AUTH-LIVE-3: строки действия доезжают до сессии как верные
    /// `AuthAction` (MockSession в режиме пробы отвечает `Ok(false)` —
    /// неизвестный id); в ответе `resolved: false` и `status: null` —
    /// читать нечего.
    #[test]
    fn continue_with_auth_maps_actions_and_unknown_id() {
        let cases = [
            (
                serde_json::json!({ "request_id": "req-1", "action": "provide", "username": "u", "password": "p" }),
                AuthAction::Provide { username: "u".into(), password: "p".into() },
            ),
            (
                serde_json::json!({ "request_id": "req-1", "action": "default" }),
                AuthAction::Default,
            ),
            (
                serde_json::json!({ "request_id": "req-1", "action": "cancel" }),
                AuthAction::Cancel,
            ),
        ];
        for (args, expected) in cases {
            let mut server = TestServer::new(MockSession::auth_probe());
            let req = make_request("tools/call", serde_json::json!({ "name": "continue_with_auth", "arguments": args }));
            let resp = run_one(&mut server, &req);
            assert!(resp.error.is_none(), "{args}");
            let result = resp.result.expect("{args} must answer");
            assert_eq!(result["isError"], false, "{args}");
            assert_eq!(result["structuredContent"]["resolved"], false, "{args}");
            assert_eq!(result["structuredContent"]["status"], serde_json::Value::Null, "{args}");
            assert_eq!(server.core.session.auth_action.lock().unwrap_or_else(|e| e.into_inner()).as_ref(), Some(&expected), "{args}");
        }
    }

    /// MCP-TOTAL-S7g-1: `get_response_body` отвечает формой BiDi
    /// `{body: {type: "base64", value}}`, неизвестный id — честная ошибка
    /// «нет тела» (здесь — canned-реализация `MockSession`; живой путь
    /// round-trip'а покрыт тестами драйвера).
    #[test]
    fn get_response_body_reads_body_and_errors_on_unknown_id() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "get_response_body", "arguments": { "request_id": "req-1" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let result = resp.result.expect("known id must answer");
        let body = result["structuredContent"]["body"].as_object().expect("BiDi body shape");
        assert_eq!(body["type"], "base64");
        // "hello" in base64 is "aGVsbG8="
        assert_eq!(body["value"], "aGVsbG8=");

        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "get_response_body", "arguments": { "request_id": "req-404" } }),
        );
        let resp = run_one(&mut server, &req);
        let result = resp.result.expect("unknown id must answer isError");
        assert_eq!(result["isError"], true);
        let text = result["content"][0]["text"].as_str().unwrap_or("");
        assert!(text.contains("нет тела для запроса req-404"), "{text}");
    }

    /// Схема MCP: `code` у `key_down`/`key_up` необязателен и выводится из
    /// `key` — буквы/цифры/пробел по DOM-правилу, модификаторы в левую
    /// половину, у именованных клавиш `code` совпадает с `key`.
    #[test]
    fn default_dom_code_follows_dom_rules() {
        assert_eq!(super::default_dom_code("a"), "KeyA");
        assert_eq!(super::default_dom_code("A"), "KeyA");
        assert_eq!(super::default_dom_code("1"), "Digit1");
        assert_eq!(super::default_dom_code(" "), "Space");
        assert_eq!(super::default_dom_code("Shift"), "ShiftLeft");
        assert_eq!(super::default_dom_code("Control"), "ControlLeft");
        assert_eq!(super::default_dom_code("Alt"), "AltLeft");
        assert_eq!(super::default_dom_code("Meta"), "MetaLeft");
        assert_eq!(super::default_dom_code("Escape"), "Escape");
        assert_eq!(super::default_dom_code("Enter"), "Enter");
        assert_eq!(super::default_dom_code("ArrowLeft"), "ArrowLeft");
        assert_eq!(super::default_dom_code("F5"), "F5");
    }

    #[test]
    fn tools_call_explain_element_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-explain-element", "arguments": { "selector": "#missing" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(result["structuredContent"]["in_dom"], false);
    }

    #[test]
    fn tools_call_explain_element_missing_selector_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-explain-element", "arguments": {} }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
    }

    #[test]
    fn tools_call_explain_page_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-explain-page", "arguments": {} }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(result["structuredContent"]["box_count"], 0);
    }

    #[test]
    fn tools_call_scope_layout_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-scope-layout", "arguments": { "selector": "#box" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert!(resp.result.unwrap()["structuredContent"]["boxes"].as_array().unwrap().is_empty());
    }

    #[test]
    fn tools_call_scope_layout_missing_selector_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("tools/call", serde_json::json!({ "name": "x-scope-layout", "arguments": {} }));
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
    }

    #[test]
    fn tools_call_scope_query_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-scope-query", "arguments": { "root_selector": "#a", "selector": "p" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert!(resp.result.unwrap()["structuredContent"]["nodes"].as_array().unwrap().is_empty());
    }

    #[test]
    fn tools_call_scope_query_missing_root_selector_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-scope-query", "arguments": { "selector": "p" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
    }

    #[test]
    fn tools_call_scope_relayout_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-scope-relayout", "arguments": { "selector": "#box" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["structuredContent"]["success"], true);
    }

    /// MCP-STD-S3: `x-scope-screenshot` — изображение в `content`, размеры —
    /// в `structuredContent`; base64 в structuredContent не дублируется.
    #[test]
    fn tools_call_scope_screenshot_has_image_and_dimensions() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-scope-screenshot", "arguments": { "selector": "#box" } }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        assert_eq!(result["isError"], false);
        assert_eq!(result["content"][0]["type"], "image");
        assert_eq!(result["content"][0]["mimeType"], "image/png");
        let structured = result["structuredContent"].as_object().expect("object result");
        assert_eq!(structured["width"], 37);
        assert_eq!(structured["height"], 53);
        assert!(structured.get("png_base64").is_none(), "base64 не дублируется в structuredContent");
    }

    #[test]
    fn tools_call_scope_eval_missing_code_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-scope-eval", "arguments": { "selector": "#box" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
    }

    #[test]
    fn tools_call_computed_style_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-computed-style", "arguments": { "selector": "#missing" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert!(resp.result.unwrap()["structuredContent"]["properties"].is_null());
    }

    #[test]
    fn tools_call_computed_style_missing_selector_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "x-computed-style", "arguments": {} }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
    }

    #[test]
    fn resources_read_screenshot_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://screenshot" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["uri"], "resource://screenshot");
        assert_eq!(contents[0]["mimeType"], "image/png");
        // "UE5H" is base64("PNG")
        assert_eq!(contents[0]["blob"], "UE5H");
    }

    #[test]
    fn resources_read_a11y_tree_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://a11y_tree" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let text = resp.result.unwrap()["contents"][0]["text"].as_str().unwrap().to_string();
        assert!(text.contains("document"));
    }

    #[test]
    fn resources_read_x_display_list_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://x-display-list" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["mimeType"], "text/plain");
    }

    #[test]
    fn resources_read_x_mem_report_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://x-mem-report" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["mimeType"], "text/plain");
        assert_eq!(contents[0]["text"], "MEM_REPORT dl_cmds=0");
    }

    #[test]
    fn resources_read_x_frame_stats_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://x-frame-stats" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["mimeType"], "text/plain");
        assert_eq!(contents[0]["text"], "FRAME_STATS shown=1 capacity=120 recorded=1");
    }

    #[test]
    fn resources_read_x_animations_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://x-animations" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["mimeType"], "application/json");
        let entry = serde_json::from_str::<serde_json::Value>(contents[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(entry[0]["kind"], "script");
        assert_eq!(entry[0]["state"], "running");
    }

    #[test]
    fn resources_read_x_font_stats_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://x-font-stats" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["mimeType"], "text/plain");
        let text = contents[0]["text"].as_str().unwrap();
        assert!(text.contains("glyph_atlas:") && text.contains("faces: 1"), "{text}");
    }

    #[test]
    fn resources_read_x_stylesheets_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://x-stylesheets" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let contents = &resp.result.unwrap()["contents"];
        assert_eq!(contents[0]["mimeType"], "application/json");
        let entries = serde_json::from_str::<serde_json::Value>(contents[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(entries.as_array().unwrap().len(), 2);
        assert_eq!(entries[0]["href"], serde_json::Value::Null);
        assert_eq!(entries[0]["rules"], 2);
        assert_eq!(entries[1]["href"], "http://localhost/example.css");
        assert_eq!(entries[1]["media"], "print");
    }

    #[test]
    fn resources_read_unknown_uri_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "resources/read",
            serde_json::json!({ "uri": "resource://nonexistent" }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
        assert_eq!(resp.error.unwrap().code, -32602);
    }

    /// Разбор цели инструментов `click`/`type`/`scroll`.
    ///
    /// Главная строка здесь — предпоследняя: форма, которую разобрать нельзя,
    /// обязана давать `None`. До 2026-08-17 на её месте стоял запасной
    /// `Selector("body")`, и промах по цели выглядел как успешный клик в центр
    /// страницы: инструмент отвечал `success: true`, обработчик кнопки не
    /// срабатывал, и дефект уезжал в движок, которого там не было.
    #[test]
    fn parse_target_forms() {
        use lumen_driver::Target;
        assert!(
            matches!(parse_target(&serde_json::json!("#b")), Some(Target::Selector(s)) if s == "#b"),
            "голая строка — самая частая форма вызова"
        );
        assert!(matches!(
            parse_target(&serde_json::json!({ "selector": "#b" })),
            Some(Target::Selector(s)) if s == "#b"
        ));
        assert!(matches!(
            parse_target(&serde_json::json!({ "node_id": 7 })),
            Some(Target::NodeId(7))
        ));
        assert!(matches!(
            parse_target(&serde_json::json!({ "point": { "x": 3.0, "y": 4.0 } })),
            Some(Target::Point { x, y }) if x == 3.0 && y == 4.0
        ));
        assert!(parse_target(&serde_json::json!({ "selektor": "#b" })).is_none());
        assert!(parse_target(&serde_json::json!({})).is_none());
        assert!(parse_target(&serde_json::json!(42)).is_none());
    }

    /// Тот же гейт на уровне протокола: нераспознанная цель — ошибка вызова,
    /// а не «успешный» клик неизвестно куда.
    #[test]
    fn tool_click_unrecognized_target_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "click", "arguments": { "target": { "sel": "#b" } } }),
        );
        let resp = run_one(&mut server, &req);
        assert_eq!(resp.error.expect("нераспознанная цель — ошибка").code, -32602);
    }

    /// Строковая цель доезжает до сессии (у `MockSession` клик всегда успешен —
    /// проверяется именно то, что вызов не отбит разбором).
    #[test]
    fn tool_click_accepts_bare_selector_string() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "click", "arguments": { "target": "#b" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["structuredContent"]["success"], true);
    }

    #[test]
    fn tool_navigate_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "navigate", "arguments": { "url": "https://example.com" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["structuredContent"]["success"], true);
    }

    #[test]
    fn tools_call_result_has_content_and_is_error_false() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "eval", "arguments": { "code": "1" } }),
        );
        let result = run_one(&mut server, &req).result.unwrap();
        assert_eq!(result["content"][0]["type"], "text");
        assert_eq!(result["isError"], false);
        // MCP-STD-S3: данные инструмента — в structuredContent, нестандартных
        // полей верхнего уровня больше нет; в content — тот же JSON строкой.
        assert_eq!(result["structuredContent"]["success"], true);
        assert_eq!(result["structuredContent"]["result"], "null");
        assert!(result.get("success").is_none());
        assert!(result.get("result").is_none());
        let text = result["content"][0]["text"].as_str().unwrap();
        let echoed: serde_json::Value = serde_json::from_str(text).expect("content echoes the JSON");
        assert_eq!(echoed, result["structuredContent"]);
    }

    #[test]
    fn tools_call_execution_failure_is_is_error_result_not_rpc_error() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "navigate", "arguments": { "url": "fail://x" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let result = resp.result.unwrap();
        assert_eq!(result["isError"], true);
        assert_eq!(result["content"][0]["type"], "text");
        assert!(result["content"][0]["text"].as_str().unwrap().contains("boom"));
    }

    #[test]
    fn tool_list_tabs_returns_id_url_title_active() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("tools/call", serde_json::json!({ "name": "list_tabs", "arguments": {} }));
        let result = run_one(&mut server, &req).result.unwrap();
        let tabs = result["structuredContent"]["tabs"].as_array().unwrap();
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[1]["id"], 2);
        assert_eq!(tabs[1]["url"], "https://b.test/popup");
        assert_eq!(tabs[1]["title"], "B");
        assert_eq!(tabs[1]["active"], true);
        assert_eq!(tabs[0]["active"], false);
        assert!(result.get("tabs").is_none(), "данные только в structuredContent");
    }

    #[test]
    fn tool_switch_and_close_tab_take_id() {
        let mut server = TestServer::new(MockSession::default());
        for name in ["switch_tab", "close_tab"] {
            let ok = make_request("tools/call", serde_json::json!({ "name": name, "arguments": { "id": 2 } }));
            let result = run_one(&mut server, &ok).result.unwrap();
            assert_eq!(result["structuredContent"]["success"], true, "{name}");
            assert_eq!(result["structuredContent"]["id"], 2, "{name}");
            let missing = make_request("tools/call", serde_json::json!({ "name": name, "arguments": {} }));
            assert!(run_one(&mut server, &missing).error.is_some(), "{name}: id обязателен");
            let unknown = make_request("tools/call", serde_json::json!({ "name": name, "arguments": { "id": 9 } }));
            let result = run_one(&mut server, &unknown).result.unwrap();
            assert_eq!(result["isError"], true, "{name}: неизвестный id — isError");
        }
    }

    #[test]
    fn tool_navigate_missing_url_errors() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "navigate", "arguments": {} }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
    }

    #[test]
    fn tool_eval_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "eval", "arguments": { "code": "1+1" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["structuredContent"]["success"], true);
    }

    #[test]
    fn tool_eval_timeout_ms_reaches_session() {
        // BUG-1145: `timeout_ms` уходит в `eval_with_timeout`, а не теряется.
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "eval", "arguments": { "code": "1+1", "timeout_ms": 30000 } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["structuredContent"]["result"], "\"waited 30000\"");
    }

    #[test]
    fn tool_eval_await_promise_returns_settled_value() {
        // MCP-TOTAL-S7f: `await_promise` идёт через `eval_await_promise`, а не
        // через обычный eval — MockSession отвечает на чтение исхода 42.
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({
                "name": "eval",
                "arguments": { "code": "Promise.resolve(41 + 1)", "await_promise": true }
            }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        // Контракт eval: `result` — строка (сериализация значения), «42».
        assert_eq!(resp.result.unwrap()["structuredContent"]["result"], "42");
    }

    #[test]
    fn tool_eval_without_await_promise_unchanged() {
        // Без флага — прежний путь: обычный eval, никакого ожидания промиса.
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({
                "name": "eval",
                "arguments": { "code": "Promise.resolve(42)" }
            }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        assert_eq!(resp.result.unwrap()["structuredContent"]["result"], "null");
    }

    #[test]
    fn tool_query_ok() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "query", "arguments": { "selector": "div" } }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_none());
        let nodes = resp.result.unwrap()["structuredContent"]["nodes"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(nodes.is_empty()); // MockSession returns []
    }

    #[test]
    fn unknown_method_returns_method_not_found() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request("foobarbaz", serde_json::json!({}));
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
        assert_eq!(resp.error.unwrap().code, -32601);
    }

    #[test]
    fn unknown_tool_returns_error() {
        let mut server = TestServer::new(MockSession::default());
        let req = make_request(
            "tools/call",
            serde_json::json!({ "name": "nonexistent_tool", "arguments": {} }),
        );
        let resp = run_one(&mut server, &req);
        assert!(resp.error.is_some());
        assert_eq!(resp.error.unwrap().code, -32601);
    }

    // ── ADR-024 §Access model (DEVX-15): token auth ──

    // ── MCP-STD-S5: неблокирующий цикл, отмена, прогресс ──

    /// Обёртка доменного [`Core`] для тестов методов без rmcp-цикла:
    /// протокол (initialize/ping/уведомления) теперь проверяет сам SDK.
    struct TestServer<S: BrowserSession> {
        core: Core<S>,
    }

    impl<S: BrowserSession> TestServer<S> {
        fn new(session: S) -> Self {
            Self { core: Core::new(session) }
        }
    }

    /// Запрос с произвольным id (make_request жёстко ставит id=1).
    fn request(id: serde_json::Value, method: &str, params: serde_json::Value) -> String {
        serde_json::to_string(&serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .unwrap()
    }

    /// `tools/call wait` с `_meta.progressToken` (опционально).
    fn wait_tool_call(id: u64, progress_token: Option<&str>) -> String {
        let meta = progress_token
            .map(|t| serde_json::json!({ "progressToken": t }))
            .unwrap_or(serde_json::Value::Null);
        request(
            serde_json::json!(id),
            "tools/call",
            serde_json::json!({
                "name": "wait",
                "arguments": { "condition": "document_ready", "timeout_ms": 60_000 },
                "_meta": meta,
            }),
        )
    }


    /// Поднять сервер на in-memory [`LineTransport::pair`] в отдельном
    /// потоке с tokio-runtime — протокол обслуживает rmcp (`serve`).
    fn spawn_server<S>(session: S) -> (crate::transport::LinePeer, std::thread::JoinHandle<()>)
    where
        S: BrowserSession + Send + Sync + 'static,
    {
        let (transport, peer) = crate::transport::LineTransport::pair();
        let handle = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            rt.block_on(async move {
                let running = LumenMcp::new(session)
                    .serve(transport)
                    .await
                    .expect("serve");
                let _ = running.waiting().await;
            });
        });
        (peer, handle)
    }

    /// `initialize`-рукопожатие legacy-клиента (rmcp отвечает
    /// согласованной ревизией); затем `notifications/initialized`.
    fn handshake(peer: &crate::transport::LinePeer) {
        peer.push(&request(
            serde_json::json!(0),
            "initialize",
            serde_json::json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "lumen-test", "version": "0" },
            }),
        ));
        wait_response(peer, 0);
        peer.push(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    }

    /// Читать исходящие строки до ответа с данным id (или таймаут).
    fn wait_response(peer: &crate::transport::LinePeer, id: u64) -> serde_json::Value {
        for _ in 0..100 {
            if let Some(line) = peer.recv(std::time::Duration::from_millis(100))
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                && v.get("id") == Some(&serde_json::json!(id))
            {
                return v;
            }
        }
        panic!("no response for id {id}");
    }

    /// join с таймаутом — зависший сервер не вешает тестовый прогон.
    fn join_timeout(handle: std::thread::JoinHandle<()>) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = handle.join();
            let _ = tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("server thread did not finish");
    }

    /// `initialize` через rmcp: сервер отвечает `ping`, `tools/list` —
    /// полный набор инструментов.
    #[test]
    fn initialize_lists_tools_and_ping() {
        let (peer, handle) = spawn_server(MockSession::default());
        handshake(&peer);

        peer.push(&request(serde_json::json!(2), "ping", serde_json::json!({})));
        let pong = wait_response(&peer, 2);
        assert!(pong.get("result").is_some(), "{pong}");

        peer.push(&request(serde_json::json!(3), "tools/list", serde_json::json!({})));
        let tools = wait_response(&peer, 3);
        let tools = tools["result"]["tools"].as_array().expect("tools");
        assert!(tools.len() >= 60, "tools: {}", tools.len());

        drop(peer);
        join_timeout(handle);
    }

    /// Во время `wait` (600 мс) `ping` получает ответ раньше завершения
    /// `wait` — обработчики rmcp идут параллельно (бриф S5).
    #[test]
    fn ping_answered_while_wait_runs() {
        let (peer, handle) = spawn_server(MockSession::with_wait_sleep(600));
        handshake(&peer);

        peer.push(&wait_tool_call(7, None));
        peer.push(&request(serde_json::json!(8), "ping", serde_json::json!({})));

        let pong = wait_response(&peer, 8);
        assert!(pong.get("result").is_some(), "{pong}");
        let wait_resp = wait_response(&peer, 7);
        assert!(
            wait_resp.get("result").is_some() || wait_resp.get("error").is_some(),
            "{wait_resp}"
        );

        drop(peer);
        join_timeout(handle);
    }

    /// `notifications/cancelled` во время `wait` прерывает ожидание в сессии
    /// и не ждёт конца 2-секундного ожидания (бриф S5). rmcp отменённому
    /// запросу ответ не отправляет — наблюдаем через счётчик сессии.
    #[test]
    fn cancelled_notification_aborts_wait() {
        let session = MockSession::with_wait_sleep(2_000);
        let cancel_count = session.wait_cancelled();
        let (peer, handle) = spawn_server(session);
        handshake(&peer);

        peer.push(&wait_tool_call(7, None));
        std::thread::sleep(std::time::Duration::from_millis(150));

        peer.push(
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#,
        );
        peer.push(&request(serde_json::json!(8), "ping", serde_json::json!({})));

        // ping отвечает, пока wait ещё «спит»; отмена доходит до сессии
        // за ~50 мс — задолго до 2-секундного дедлайна.
        let pong = wait_response(&peer, 8);
        assert!(pong.get("result").is_some(), "{pong}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while cancel_count.load(std::sync::atomic::Ordering::Relaxed) == 0
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            cancel_count.load(std::sync::atomic::Ordering::Relaxed) >= 1,
            "wait не прервался отменой"
        );

        drop(peer);
        join_timeout(handle);
    }

    /// `notifications/progress` с `progressToken` из `_meta` уходит клиенту,
    /// пока `wait` выполняется, и не чаще раза в 100 мс (бриф S5).
    #[test]
    fn progress_notifications_during_long_tool() {
        let (peer, handle) = spawn_server(MockSession::with_wait_sleep(550));
        handshake(&peer);

        peer.push(&wait_tool_call(7, Some("tok-1")));

        // Копим строки 750 мс — прогресс должен идти до финального ответа.
        let mut lines = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(750);
        while std::time::Instant::now() < deadline {
            if let Some(l) = peer.recv(std::time::Duration::from_millis(50)) {
                lines.push(l);
            }
        }
        let progress: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains("notifications/progress"))
            .collect();
        assert!(progress.len() >= 2, "ожидалось несколько progress: {lines:?}");
        for line in &progress {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(v["params"]["progressToken"], serde_json::json!("tok-1"), "{v}");
            assert!(v["params"]["progress"].is_number(), "{v}");
        }

        // wait (550 мс) завершился внутри окна сбора — финальный ответ id=7
        // уже среди собранных строк и идёт после всего прогресса.
        let wait_pos = lines.iter().position(|l| {
            serde_json::from_str::<serde_json::Value>(l)
                .ok()
                .is_some_and(|v| v.get("id") == Some(&serde_json::json!(7)))
        });
        let wait_pos = wait_pos.or_else(|| {
            // Страховка на медленной машине: дождаться ответ отдельным чтением.
            wait_response(&peer, 7);
            Some(lines.len())
        });
        let first_progress = lines
            .iter()
            .position(|l| l.contains("notifications/progress"));
        assert!(
            first_progress.is_some_and(|fp| fp < wait_pos.unwrap_or(usize::MAX)),
            "progress после ответа или без ответа: {lines:?}"
        );

        drop(peer);
        join_timeout(handle);
    }

    /// MCP-STD-S8: ответы modern-эры валидируются по официальной
    /// `schema.json` ревизии 2026-07-28 (вендорена в `crates/mcp/schema/`).
    /// Каждый ответ прогоняется через `jsonschema` против `$defs/<…>Response`
    /// — ловит отступления от спецификации до conformance-прогона.
    mod wire_schema {
        use super::*;

        const SCHEMA: &str = include_str!("../schema/schema-2026-07-28.json");

        fn validator(def: &str) -> jsonschema::Validator {
            let mut schema: serde_json::Value = serde_json::from_str(SCHEMA)
                .unwrap_or_else(|e| panic!("schema json: {e}"));
            schema["$ref"] = serde_json::json!(format!("#/$defs/{def}"));
            jsonschema::validator_for(&schema)
                .unwrap_or_else(|e| panic!("schema {def}: {e}"))
        }

        fn assert_valid(def: &str, instance: &serde_json::Value) {
            let v = validator(def);
            let errors: Vec<String> = v.iter_errors(instance).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{def}: {errors:?}\n{instance}");
        }

        /// Запрос modern-эры (2026-07-28): самоописательный `_meta` —
        /// рукопожатия `initialize` в этой ревизии нет, его место занимает
        /// `server/discover`.
        fn modern(id: u64, method: &str, params: serde_json::Value) -> String {
            let mut params = params;
            params["_meta"] = serde_json::json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": { "name": "schema-test", "version": "0" },
            });
            request(serde_json::json!(id), method, params)
        }

        #[test]
        fn modern_responses_match_schema_2026_07_28() {
            let (peer, handle) = spawn_server(MockSession::default());

            peer.push(&modern(1, "server/discover", serde_json::json!({})));
            let discover = wait_response(&peer, 1);
            assert_valid("DiscoverResultResponse", &discover);

            peer.push(&modern(2, "tools/list", serde_json::json!({})));
            let tools = wait_response(&peer, 2);
            assert_valid("ListToolsResultResponse", &tools);

            peer.push(&modern(
                3,
                "tools/call",
                serde_json::json!({ "name": "take_screenshot", "arguments": {} }),
            ));
            let call = wait_response(&peer, 3);
            assert_valid("CallToolResultResponse", &call);

            peer.push(&modern(4, "resources/list", serde_json::json!({})));
            let resources = wait_response(&peer, 4);
            assert_valid("ListResourcesResultResponse", &resources);

            peer.push(&modern(
                5,
                "resources/read",
                serde_json::json!({ "uri": "resource://console" }),
            ));
            let read = wait_response(&peer, 5);
            assert_valid("ReadResourceResultResponse", &read);

            // `ping` в 2026-07-28 убран из спеки (liveness неявный) —
            // rmcp отвечает method_not_found, это ожидаемое поведение,
            // а не проверка схемы ответа.

            drop(peer);
            join_timeout(handle);
        }
    }

}
