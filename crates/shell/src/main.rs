//! Lumen shell — точка входа браузера.
//!
//! Режимы запуска:
//! - `lumen` — открыть пустое окно.
//! - `lumen <path.html>` — распарсить файл, layout, paint, нарисовать в окне.
//! - `lumen <http(s)://...>` — загрузить страницу по сети, layout, paint.
//! - `lumen --dump-source <path-or-url>` — печать декодированного HTML в stdout.
//! - `lumen --dump-layout <path-or-url>` — печать layout-дерева в stdout.
//! - `lumen --dump-display-list <path-or-url>` — печать display list в stdout.
//! - `lumen --print-to-pdf <out.pdf> <path-or-url>` — сохранить страницу как PDF (A4).
//! - `lumen --screenshot <out.png> <path-or-url>` — детерминированный CPU-снимок страницы в PNG.
//! - `lumen --trace-nav <out.json> <path-or-url>` — таймлайн одной навигации в Chrome-trace формате (Perfetto/chrome://tracing).
//! - `lumen --devtools-port <N>` — запустить DevTools WebSocket сервер на порту N.
//! - `lumen --bidi-port <N>` — запустить WebDriver BiDi WebSocket сервер на порту N
//!   (SDC-2: если совмещён с открытым окном — реальные navigate/eval/captureScreenshot).
//! - `lumen --mcp [url]` — MCP-сервер (stdio) для AI-агентов (Claude, Browser Use…), headless.
//! - `lumen --mcp-port <N> [url]` — MCP-сервер на TCP порту N (отладка через netcat), headless.
//! - `lumen --mcp-live-port <N> <path-or-url>` — MCP-сервер на TCP порту N против ЖИВОГО
//!   окна (SDC-2, `LiveWindowSession`): `screenshot`/`eval` возвращают реальный результат.
//!
//! Dump-режимы не создают окна и не инициализируют wgpu — pipeline прогоняется
//! до нужной фазы, результат сериализуется и пишется в stdout. Полезно для CI
//! (без GPU), отладки сложных страниц и сравнения вывода между версиями.
//!
//! Внешние CSS: `<link rel="stylesheet" href="...">` загружается с диска или
//! по сети — в зависимости от того, каким способом загружена страница.

mod adblock;
mod auth_provider;
mod load_marks;
mod address_bar;
mod assets;
mod app;
mod browser_thread;
mod animation_scheduler;
mod automation_server;
mod click_log;
mod compat_pack_remote;
mod compat_signals;
mod health_log;
mod backend_factory;
mod bench_frames;
mod caret_blink;
mod close_warning;
mod status_bubble;
mod chrome_float;
mod chrome_action;
mod chrome_preview;
mod chrome_ui;
mod cli_args;
mod diag_stderr;
mod doc_extract;
mod web_font_usage;
mod web_font_fetch;
mod display_list_metrics;
mod dump_mode;
mod dump_tls;
mod event_sink;
mod focus_nav;
mod frame_pacing;
mod js_escape;
mod layout_metrics;
mod layout_walk;
mod autoplay_bar;
mod media_bar;
mod nav_history;
mod night_mode;
mod prism_links;
mod no_paint_backend;
mod noise_secret;
mod os_locale;
mod page_source;
mod page_shot;
mod page_weight;
mod paint_worklet_host;
mod page_state;
mod present_log;
mod async_scripts;
mod parallel_fetch;
mod resource_base;
mod css_url_rebase;
mod stylesheets;
mod subresources;
mod system_proxy;
mod text_cursor;
mod view_transition;
mod window_metrics;
mod window_mode;
// Private `use` in the crate root is visible to descendants, so these lines
// double as a re-export for the `use crate::*;` of every submodule — no call
// site elsewhere in the crate had to change when SH-3a moved the bodies out.
use automation_server::{run_ipc_server, run_mcp_mode};
use assets::{INTER_FONT, SPELL_DICTS};
use event_sink::StdoutEventSink;
use frame_pacing::{RAF_MIN_INTERVAL_MS, fast_scroll_degrade_disabled, page_offset_fast_disabled};
use lumen::Lumen;
use window_mode::run_window_mode;
use page_load::{LateStylesheet, LoadEvent, STREAM_PAINT_INTERVAL_MS};
use view_transition::{ViewTransitionEvent, ViewTransitionState};
use cli_args::*;
use dump_tls::run_dump_tls;
use dump_mode::{
    PrintOptions, canvas_updates_as_images, default_pdf_output_path, do_print_to_pdf_with_opts,
    render_source_to_png, run_dump_mode, run_print_to_pdf, run_screenshot, run_trace_nav,
};
use layout_metrics::{count_layout_boxes, count_rendered_units};
use nav_history::{JsNavigateRequest, NavEntry, PendingIntercepted};
use page_source::{
    PageSource, RawPage, javascript_url_code, page_source_for_automation_url,
    resolve_js_navigation,
};
use subresources::{
    LoadedWebFont, PendingWebFont, fetch_and_decode_background_images, fetch_vtt_text,
    load_font_faces, rule_to_font_face,
};
// Only `tests/` calls the helper directly, so an unconditional re-export
// would be an unused import in the ordinary build (SH-3a: a re-export must
// repeat the cfg of whatever actually uses it).
#[cfg(test)]
use page_source::cache_control_no_store;
use persistent_js::PersistentJs;
#[cfg(feature = "v8")]
use persistent_js::V8PersistentJs;
// Used only from `tests/`, so an unconditional re-export would be an unused
// import in the ordinary build.
#[cfg(test)]
use chrome_ui::chrome_node_changes;
#[cfg(test)]
use dump_mode::encode_images_as_pdf;
#[cfg(all(test, feature = "v8"))]
use persistent_js::popstate_eval_source;
use lumen_bidi_server::spawn as bidi_spawn;
mod config;
mod deterministic;
mod devtools;
mod engine_bridge;
mod crash_page;
mod cert_cause;
mod net_error_page;
mod gate_detect;
mod gate_page;
mod net_probe;
mod engine_thread;
mod download;
mod external_browser;
mod handoff_page;
mod compat_page;
mod compat_inject;
mod compat_indicator;
mod compat_panel;
mod compat_report;
mod report_page;
mod compat_frustration;
mod import_manager;
mod translate_manager;
mod find;
mod layout_fix;
mod layout_shift;
mod frame_ancestry;
mod frame_dynamic_load;
mod frame_lazy;
mod frame_log;
mod forms;
mod frames;
mod dynamic_image_hook;
mod gc_tick;
mod hints;
mod image_cache;
mod memory_poll;
mod newtab;
mod input;
mod js_precollect;
#[allow(dead_code)] // UX-AUTOFILL: потребители — срезы 2–4
mod autofill_form;
mod autofill_store;
mod threat_feeds;
mod threat_store;
mod card_store;
mod login_form;
mod password_store;
mod links;
mod lumen;
mod momentum_anim;
mod nav_timing;
mod notification;
mod omnibox;
mod page_context_menu;
mod page_load;
mod page_pipeline;
mod page_shape_images;
mod persistent_js;
mod panels;
mod platform;
mod prefetch;
mod reader_view;
mod video_open;
mod video_tick;
mod relayout;
mod relayout_job;
mod render_thread;
mod resource_timing;
mod source_view;
mod spellcheck;
mod startup_trace;
mod storage_stores;
pub mod surface;
mod text_fragment;
mod runtime;
mod scripts;
mod script_hang;
mod site_memory;
mod csp_enforce;
mod scroll;
mod scroll_anim;
mod wheel_scroll;
mod extensions;
mod scrollbar;
mod session_persist;
mod tab_lifecycle;
mod tabs;
mod theme_tokens;
mod toolbar;
mod touch_state;
mod tracks;
mod update;
mod update_ui;
mod zip_reader;
mod zoom;
mod network_service;
mod renderer_process;

// SPLIT SH-5: helpers that used to live at the bottom of this file.
use crate::display_list_metrics::{
    build_split_placeholder, content_height_of, content_width_of, next_dl_epoch, paint_ordered, paint_ordered_cached,
};
use crate::app::automation_cmds::{PendingEval, PendingWait};
use crate::doc_extract::{
    DynamicCssBase, collect_style_attr_csp_blocked, extract_style_blocks, extract_style_chunks,
    extract_title, inline_style_fingerprint, merge_sheet_chunks, stylesheet_link_fingerprint, window_title,
};
use crate::input::dnd::DndState;
use crate::page_pipeline::{
    JsLayoutSnapshot, LayoutSource, LoadedPage, RenderOutcome, dispatch_preload_hints,
    effective_base, parse_and_layout, render_bytes,
};
#[cfg(test)]
use crate::page_pipeline::is_xml_flavoured_document;
#[cfg(test)]
use crate::page_pipeline::{
    mpa_view_transition_allowed, mpa_view_transition_departure_candidate,
    view_transition_navigation_opted_in,
};
use crate::scripts::{
    collect_inline_scripts, collect_scripts_ordered, resolve_script_sources,
    run_scripts_with_dom,
};
#[cfg(test)]
use crate::scripts::{ParserInsertLog, ResolvedScript, ScriptSource, run_scripts};
use crate::frames::FrameHandle;
use crate::frames::{apply_iframe_sandbox_gates, base_url_string, load_frame_sub_documents};
#[cfg(test)]
use crate::frames::{
    fetch_frame_background_images, fetch_frame_subresources, fetch_iframe_source,
    frame_access_allowed, frame_error_document, load_frame_fonts,
};
use crate::chrome_ui::{
    ChromeOverlayFrameCache, ContentAreaDetachment,
    chrome_overlay_cache_disabled, chrome_overlay_digest_reuse_disabled, chrome_overlay_segment,
};
use crate::chrome_float::{
    FloatingPanelDetachment, restore_floating_panel, take_floating_panel,
};
use crate::engine_bridge::{
    EngineCommit, EngineJsState, route_eval_js, route_poll_js, route_query_js, route_task_js,
    spawn_engine_thread_if_enabled, spawn_layout_thread_if_enabled,
};
// Only `tests/` calls the pure decision behind `engine_thread_enabled` directly,
// so an unconditional re-export would be an unused import in the ordinary build.
#[cfg(test)]
use crate::engine_bridge::engine_thread_enabled_from;
use crate::frame_log::{
    compose_outcome_label, frame_log_nanos, frame_phase_ms, post_cache_nanos, pre_marks_nanos,
    tail_nanos,
};
use crate::relayout::{
    ContentVisibilityChange, collect_cv_auto, diff_cv_state, meta_initial_scale, relayout_page,
    chrome_measurer, system_font_faces,
};
use crate::storage_stores::{
    account_idb_dirs, idb_dir_for, idb_store_for_base, idb_store_for_url, ls_store_for_base,
    lumen_idb_dir, ss_store_for_base, stores_for_source, sw_store_for_base,
};
#[cfg(test)]
use crate::chrome_ui::{restore_content_area, take_content_area};
use crate::layout_walk::{collect_box_styles, find_video_source, promote_will_change_layers};
use crate::window_metrics::{FullscreenPoll, content_layout_viewport, decide_fullscreen_poll};
use crate::page_state::{PARKED_PAGES_MAX, PageSnapshot, ParkedPage};
use crate::subresources::{decode_image, fetch_and_decode_images, fetch_font_bytes, fetch_image_bytes};
use crate::stylesheets::{
    StylesheetNodeEntry, build_stylesheet_node_registry, link_media_matches,
    load_linked_stylesheets, print_media_context, resolve_inline_style_imports, screen_media_context,
    LateCssFeed,
};
#[cfg(test)]
use crate::stylesheets::{collect_link_hrefs, contains_ignore_ascii_case, inline_css_imports};
use crate::parallel_fetch::parallel_map;
use crate::resource_base::{
    DocCookieJar, ResolvedResource, ResourceBase, ResourceBaseKind, SW_FETCH_INTERCEPTORS,
    SwInterceptors, path_to_file_url,
};
use crate::input::keybindings::{KeyCommand, TypeableField, keybinding_for};
use crate::input::layout_keys::{accesskey_chars, shortcut_code};
use crate::input::winit_events::{css_cursor_to_winit, cursor_icon_for_hover, winit_modifiers_state};
#[cfg(feature = "v8")]
use crate::js_escape::js_string_literal;
use crate::js_escape::{escape_js_string, escape_js_string_char};
use crate::text_cursor::{
    char_len, char_range, delete_char_after, delete_char_before, delete_char_range, insert_char_at,
    insert_str_at, parse_maxlength, sanitize_paste, EditKind, FieldHistory, FieldSnapshot,
};
use crate::panels::doc_pip_os_window::DocPipOsWindow;
use crate::panels::pip_os_window::PipOsWindow;
use crate::scroll::metrics::{LINE_STEP_CSS_PX, clamp_scroll, page_step};
use crate::session_persist::{dom_blob_of, should_restore_session, source_url_string};
use crate::tab_lifecycle::state::TabState;
use std::cell::Cell;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use lumen_core::event::{Event, FetchPriority, SubresourceKind};
use lumen_core::ext::{DisplayColorProfile, EventSink, HyphenationProvider, NullHyphenationProvider, SuspendedHeap};
use lumen_core::geom::{Point, Rect, Size};
use lumen_core::ColorSpace;
use lumen_encoding::KnuthLiangHyphenation;
use lumen_devtools::DevToolsServer;
use lumen_driver::BrowserSession;
use lumen_knowledge::HistoryFts;
use lumen_storage::session_export::{self, ExportedTab, SessionFile};
use lumen_storage::{BfCache, BfCacheEntry, BfCachePayload, FrozenPage, History, SearchHistory};
use lumen_dom::{
    Document, Namespace, NodeData, NodeId, check_form_gate, check_navigation_gate,
    collect_iframes, check_popup_gate,
    DomPosition, Range, delete_range, insert_text_at, locate_text_offset_range, node_text_content,
};
use std::collections::HashMap;
use lumen_layout::{LayoutBox, Mat4, PaintOrder, SnapContainer, StackingTree, TransitionScheduler};
use lumen_layout::{StartingStyleTracker, compute_style_from_declarations, resolve_starting_style};
use lumen_layout::{collect_scroll_containers_for_js_state, collect_snap_containers, find_snap_target, set_scroll_position};
#[cfg(feature = "v8")]
use lumen_layout::{collect_client_rects, collect_computed_styles, collect_custom_properties, collect_layout_rects, collect_pseudo_computed_styles, collect_sticky_geoms};
use lumen_layout::apply_intrinsic_size;
use lumen_layout::style::{ComputedStyle, ScrollBehavior};
use lumen_layout::computed_style_to_map;
use lumen_paint::{
    build_display_list_ordered, build_display_list_ordered_with_anim_split, hit_test, DisplayList,
    RenderBackend,
};
use lumen_driver::{
    AuthAction, AutomationCommand, AutomationDialog, AutomationDownload, AutomationHandle, AutomationReply, AutomationRequest, BoxModel, ConsoleEntry,
    ConsoleLevel as DriverConsoleLevel, InterceptAuthChallenge, InterceptedRequest, NavigationSnapshot, NetworkEntry as DriverNetworkEntry,
    WaitCondition, WindowRect,
};
use browser_thread::MainHandle;
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{DeviceEvent, DeviceId, ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{CursorGrabMode, CursorIcon, Window, WindowId};

/// Switches the process's console output code page to UTF-8 (65001).
///
/// Rust's `println!`/`eprintln!` write the string's raw UTF-8 bytes; a
/// console left on the OS default code page (866/1251 on Russian Windows)
/// decodes those bytes one at a time, turning every non-ASCII character
/// (Cyrillic log text, `—`, `→`, …) into mojibake. No-op if the call fails
/// (e.g. stdout redirected to a file, or a non-console handle) — output is
/// unaffected either way since only the *interpretation* of already-correct
/// bytes changes.
#[cfg(target_os = "windows")]
fn set_console_utf8() {
    unsafe extern "system" {
        fn SetConsoleOutputCP(wCodePageId: u32) -> i32;
    }
    const CP_UTF8: u32 = 65001;
    // SAFETY: `SetConsoleOutputCP` takes a plain code page id, no pointers.
    unsafe {
        SetConsoleOutputCP(CP_UTF8);
    }
}

/// Запускает [`cli_args::run_cli`] на потоке с увеличенным стеком.
///
/// BUG-1027: резерв стека главного потока на Windows ставит линкер
/// (`/STACK:` в `build.rs`), но на Unix размер главного стека берётся из
/// `RLIMIT_STACK` (обычно 8 МиБ) и на этапе линковки не меняется. UI-поток
/// при этом гоняет обходы, рекурсивные по глубине DOM (streaming-layout в
/// `paint_partial_dom`, синхронный relayout, chrome, dump-режимы), а они
/// тратят ~10.4 КБ стека на уровень — 8 МиБ кончаются на ~790 уровнях.
/// Поэтому вся работа уезжает на собственный поток с
/// [`lumen_core::DEEP_TREE_STACK_BYTES`]; event loop winit получает
/// `with_any_thread(true)` (`window_mode.rs`), т.к. живёт теперь не на
/// главном потоке процесса.
#[cfg(all(unix, not(target_os = "macos")))]
fn run_cli_on_deep_stack() -> ExitCode {
    match lumen_core::run_on_deep_stack("lumen-main", cli_args::run_cli) {
        Ok(code) => code,
        Err(err) => {
            // ОС отказала в создании потока — работаем на штатном стеке:
            // мелкие страницы отрисуются, глубокие упрутся в прежний предел.
            eprintln!("не удалось создать главный поток с увеличенным стеком: {err}");
            cli_args::run_cli()
        }
    }
}

/// Windows: резерв главного потока уже поднят линкером (`build.rs`), так
/// что хоп не нужен. macOS исключён отдельно: там event loop обязан жить на
/// главном потоке процесса, `with_any_thread` для него не существует.
#[cfg(not(all(unix, not(target_os = "macos"))))]
fn run_cli_on_deep_stack() -> ExitCode {
    cli_args::run_cli()
}

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    set_console_utf8();
    // BUG-770: install the non-blocking stderr sink before anything can print.
    // A parent that captures stderr as a pipe and stops reading it used to
    // block whichever thread called `eprintln!` next — with the UI thread that
    // froze the whole window mid-run. No-op unless stderr really is a pipe.
    diag_stderr::install();
    let code = run_cli_on_deep_stack();
    // PERF-12: closes the startup accounting — see `startup_trace::log_exit`.
    // Before `diag_stderr::flush`, so the line survives the bounded wait below.
    startup_trace::log_exit();
    // The writer thread is detached, so the tail of the log would be lost when
    // `main` returns. Bounded wait: a parent that never reads must not turn
    // process exit into a second hang.
    diag_stderr::flush(std::time::Duration::from_secs(2));
    code
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod navigate_by;
