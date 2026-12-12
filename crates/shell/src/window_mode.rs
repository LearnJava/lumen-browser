//! Starting the window mode: build the event loop, the renderer backend and
//! the [`Lumen`] state, then hand control to winit.
//!
//! One function, and it is long because a window has many parts to assemble
//! before the first frame — the automation servers a `--bidi-port`/`--mcp-live-port`
//! run needs, the persistent stores, the session restore. What happens *after*
//! `run_app` takes over lives in `crate::app`.
//!
//! SPLIT-SH6 (2026-08-27): moved verbatim out of `main.rs`; only visibility
//! changed.

use crate::*;

#[allow(clippy::too_many_arguments)]
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn run_window_mode(
    source: PageSource,
    event_sink: Arc<dyn EventSink>,
    blocked_log: Arc<std::sync::Mutex<panels::shields_panel::BlockedLog>>,
    network_log: Arc<std::sync::Mutex<devtools::network_panel::NetworkLog>>,
    initial_scroll: (f32, f32),
    no_scrollbar: bool,
    maximized: bool,
    forced_colors: bool,
    deterministic: deterministic::DetConfig,
    viewport_override: Option<(f32, f32)>,
    automation_handle: AutomationHandle,
    automation_cmd_tx: std::sync::mpsc::Sender<AutomationRequest>,
    automation_rx: std::sync::mpsc::Receiver<AutomationRequest>,
    automation_mode: bool,
) -> ExitCode {
    // Streaming pipeline: окно создаётся немедленно, загрузка стартует
    // после `resumed` в background-потоке. До прихода данных рисуем пустую страницу.
    // UX-OSPARAMS: a deterministic run (golden dumps, graphic tests) ignores the
    // machine's input/accessibility settings, so they cannot move a pixel.
    if deterministic.enabled {
        platform::os_params::freeze_defaults();
    }
    // Load the registry now so `os_params_gen` below starts from its real value.
    let _ = platform::os_params::current();
    let mut event_loop_builder = EventLoop::<LoadEvent>::with_user_event();
    // BUG-1027: на Unix (кроме macOS) `main()` уводит всю работу на поток
    // `lumen-main` со 128 МиБ стека — иначе рекурсивные по глубине DOM обходы
    // UI-потока умирают на ~790 уровнях вложенности. winit по умолчанию
    // отказывается строить event loop вне главного потока процесса; на
    // Wayland/X11 это разрешается явным `with_any_thread`. Флаг выставляется
    // обоим бэкендам: какой из них живой, решается в рантайме.
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        winit::platform::wayland::EventLoopBuilderExtWayland::with_any_thread(
            &mut event_loop_builder,
            true,
        );
        winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(
            &mut event_loop_builder,
            true,
        );
    }
    let event_loop = match event_loop_builder.build() {
        Ok(el) => el,
        Err(err) => {
            eprintln!("Не удалось создать event loop: {err}");
            return ExitCode::FAILURE;
        }
    };
    let load_proxy = event_loop.create_proxy();
    // ADR-032: состояние `Lumen` живёт на потоке браузера, главный поток —
    // только переходник winit. `LUMEN_NO_BROWSER_THREAD=1` — прежняя схема.
    if browser_thread::browser_thread_disabled() {
        return run_window_mode_inner(
            source,
            event_sink,
            blocked_log,
            network_log,
            initial_scroll,
            no_scrollbar,
            maximized,
            forced_colors,
            deterministic,
            viewport_override,
            automation_handle,
            automation_cmd_tx,
            automation_rx,
            automation_mode,
            load_proxy,
            LoopMode::Direct(event_loop),
            None,
        );
    }
    let (ui_tx, ui_rx) = std::sync::mpsc::channel::<browser_thread::UiMsg>();
    let scroll_shared = wheel_scroll::ScrollShared::new(ui_tx.clone());
    let browser_scroll_shared = Arc::clone(&scroll_shared);
    let guard_proxy = load_proxy.clone();
    let spawned = std::thread::Builder::new()
        .name("lumen-browser".to_owned())
        .stack_size(lumen_core::DEEP_TREE_STACK_BYTES)
        .spawn(move || {
            // Любой выход потока (в том числе паника) гасит цикл главного потока.
            let _exit_main = browser_thread::ExitMainOnDrop(guard_proxy);
            run_window_mode_inner(
                source,
                event_sink,
                blocked_log,
                network_log,
                initial_scroll,
                no_scrollbar,
                maximized,
                forced_colors,
                deterministic,
                viewport_override,
                automation_handle,
                automation_cmd_tx,
                automation_rx,
                automation_mode,
                load_proxy,
                LoopMode::Thread(ui_rx),
                Some(browser_scroll_shared),
            )
        });
    let browser = match spawned {
        Ok(h) => h,
        Err(err) => {
            eprintln!("Не удалось создать поток браузера: {err}");
            return ExitCode::FAILURE;
        }
    };
    let forwarder = browser_thread::MainForwarder {
        tx: ui_tx,
        wheel: wheel_scroll::WheelRouter::new(scroll_shared),
    };
    let mut forwarder = forwarder;
    if let Err(err) = event_loop.run_app(&mut forwarder) {
        eprintln!("Ошибка event loop: {err}");
        return ExitCode::FAILURE;
    }
    browser.join().unwrap_or(ExitCode::FAILURE)
}

/// Где крутится цикл: на главном потоке (прежняя схема) или на потоке браузера.
// Размеры вариантов платформенно разные: winit `EventLoop` на linux/macOS
// крупнее, чем на Windows, а clippy workspace идёт только по ubuntu/macOS —
// large_enum_variant гасим локально, код не трогаем.
#[allow(clippy::large_enum_variant)]
enum LoopMode {
    Direct(EventLoop<LoadEvent>),
    Thread(std::sync::mpsc::Receiver<browser_thread::UiMsg>),
}

/// Открыть хранилище в `<exe>/data/<file>`; при ошибке (нет прав, битый файл)
/// падаем на in-memory — окно важнее истории.
#[allow(clippy::expect_used)]  // in-memory SQLite не падает, docs/how-to-work/lint-policy.md §10
pub(crate) fn open_persistent<T, E: std::fmt::Display + std::fmt::Debug>(
    file: &str,
    open: impl FnOnce(std::path::PathBuf) -> Result<T, E>,
    in_memory: impl FnOnce() -> Result<T, E>,
    what: &str,
) -> T {
    let dir = adblock::browser_data_dir();
    let _ = std::fs::create_dir_all(&dir);
    open(dir.join(file)).unwrap_or_else(|e| {
        eprintln!("[lumen] {what}: {e}; using in-memory store");
        in_memory().expect("in-memory store always opens")
    })
}

/// Does this session write browser data to disk at all? `no_persistent_state`
/// (automation) and the Tor profile keep everything in memory — the same rule
/// `Config::apply_http` applies to everything else that would hit the disk.
fn persistent_state_ok() -> bool {
    let cfg = config::global();
    !(cfg.no_persistent_state || cfg.http_profile == lumen_network::HttpProfile::TorBrowser)
}

/// `<data>/cookies` — where every account's cookie jar lives (PRISM-1).
/// `None` in a session that keeps no persistent state: the account jars then
/// stay in memory.
fn account_cookies_dir() -> Option<std::path::PathBuf> {
    if !persistent_state_ok() {
        return None;
    }
    Some(adblock::browser_data_dir().join("cookies"))
}

/// `<data>/containers.db` — the named accounts registry (PRISM-2), same
/// no-persistent-state rule as [`account_cookies_dir`].
fn accounts_db_path() -> Option<std::path::PathBuf> {
    if !persistent_state_ok() {
        return None;
    }
    Some(adblock::browser_data_dir().join("containers.db"))
}

/// `<data>/workspaces.db` — the tab workspaces (WS-DISK), same
/// no-persistent-state rule as [`account_cookies_dir`].
fn workspaces_db_path() -> Option<std::path::PathBuf> {
    if !persistent_state_ok() {
        return None;
    }
    Some(adblock::browser_data_dir().join("workspaces.db"))
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn run_window_mode_inner(
    source: PageSource,
    event_sink: Arc<dyn EventSink>,
    blocked_log: Arc<std::sync::Mutex<panels::shields_panel::BlockedLog>>,
    network_log: Arc<std::sync::Mutex<devtools::network_panel::NetworkLog>>,
    initial_scroll: (f32, f32),
    no_scrollbar: bool,
    maximized: bool,
    forced_colors: bool,
    deterministic: deterministic::DetConfig,
    viewport_override: Option<(f32, f32)>,
    automation_handle: AutomationHandle,
    automation_cmd_tx: std::sync::mpsc::Sender<AutomationRequest>,
    automation_rx: std::sync::mpsc::Receiver<AutomationRequest>,
    automation_mode: bool,
    load_proxy: EventLoopProxy<LoadEvent>,
    mode: LoopMode,
    scroll_shared: Option<Arc<wheel_scroll::ScrollShared>>,
) -> ExitCode {
    let browser_proxy = load_proxy.clone();
    println!("Lumen v{} — Phase 2 (Interactive) complete", env!("CARGO_PKG_VERSION"));

    // Wire navigator.clipboard to the OS clipboard (task #26). Process-global,
    // installed once; the JS bindings _lumen_clipboard_read/_write forward here.
    #[cfg(feature = "v8")]
    lumen_js::set_clipboard_provider(std::sync::Arc::new(
        platform::clipboard::PlatformClipboard,
    ));

    // Wire navigator.mediaDevices.getUserMedia({audio}) to the platform audio
    // capture backend (PH3-3). Process-global; installed before any JS context starts.
    #[cfg(feature = "v8")]
    lumen_js::set_audio_capture_provider(std::sync::Arc::new(
        platform::audio_capture::PlatformAudioCapture,
    ));

    // P3-spell срез 2: словари Hunspell грузятся фоном (разворачивание аффиксов
    // больших словарей занимает секунды) — старт окна не ждёт.
    std::thread::spawn(|| {
        let dicts = spellcheck::load_dictionaries(&spellcheck::spell_data_dir());
        if !dicts.is_empty() {
            use lumen_core::ext::SpellChecker;
            println!("Spell: словари загружены ({})", dicts.locale());
        }
        let _ = SPELL_DICTS.set(dicts);
    });

    // Wire HTMLAudioElement play/pause/seek to the platform audio playback
    // backend (PH3-11). Process-global; installed before any JS context starts.
    #[cfg(feature = "v8")]
    lumen_js::set_audio_playback_provider(std::sync::Arc::new(
        platform::audio_player::PlatformAudioPlayer::new(),
    ));

    // Public Suffix List for `Origin.prototype.isSameSite()` (GAP-ORIGIN):
    // lumen-storage owns the table but depends on lumen-js, so it is handed
    // over here instead of linked. Process-global; before any JS context starts.
    #[cfg(feature = "v8")]
    lumen_js::set_public_suffix_list(std::sync::Arc::new(lumen_storage::PslProvider::new()));

    // Wire Screen Wake Lock API to the platform backend (PH3-13).
    // Prevents the display from sleeping while JS holds an active WakeLockSentinel.
    #[cfg(feature = "v8")]
    lumen_js::set_wake_lock_provider(std::sync::Arc::new(
        platform::wake_lock::PlatformWakeLock::new(),
    ));

    // Wire Screen Capture API to the platform backend (PH3-17).
    // Enables navigator.mediaDevices.getDisplayMedia() to capture the primary monitor.
    #[cfg(feature = "v8")]
    lumen_js::set_screen_capture_provider(std::sync::Arc::new(
        platform::screen_capture::PlatformScreenCapture,
    ));

    // UX-VIDEO-NATIVE: контейнерный декодер `<video>` — до создания JS-контекстов
    // (canPlayType и `__lumen_video_container_load` читают его при установке биндингов).
    // С фичей `ffmpeg-video` вместо собственного декодера встаёт FFmpeg (dev-бэкенд).
    #[cfg(all(feature = "v8", not(feature = "ffmpeg-video")))]
    lumen_js::set_video_decoder(std::sync::Arc::new(
        lumen_media_native::NativeVideoDecoder::default(),
    ));
    #[cfg(all(feature = "v8", feature = "ffmpeg-video"))]
    lumen_js::set_video_decoder(std::sync::Arc::new(lumen_media_ffmpeg::FfmpegVideoDecoder));

    // Wire HTMLVideoElement GIF playback store (PH3-12).
    // The same Arc is shared with JS native bindings and the shell's render tick.
    #[cfg(feature = "v8")]
    let video_gif_store = {
        let store = std::sync::Arc::new(lumen_js::VideoGifStore::default());
        lumen_js::set_video_gif_store(store.clone());
        store
    };
    #[cfg(not(feature = "v8"))]
    let video_gif_store: std::sync::Arc<lumen_js::VideoGifStore> =
        std::sync::Arc::new(lumen_js::VideoGifStore::default());

    // Wire the TextTrack store (P3-webvtt slice 4) — mirrors parsed `<track>`
    // cues into the JS `video.textTracks` API. Same Arc shared with bindings.
    #[cfg(feature = "v8")]
    let text_track_store = {
        let store = std::sync::Arc::new(lumen_js::TextTrackStore::default());
        lumen_js::set_text_track_store(store.clone());
        store
    };
    #[cfg(not(feature = "v8"))]
    let text_track_store: std::sync::Arc<lumen_js::TextTrackStore> =
        std::sync::Arc::new(lumen_js::TextTrackStore::default());

    // Apply the fingerprint profile's navigator/screen/timezone values (9F.1).
    // Process-global; consumed by lumen_js when each page's JS context spins up.
    #[cfg(feature = "v8")]
    config::global().install_navigator();

    // Install + enable the process-global ad-block filter (consulted by every
    // HttpClient on all fetch paths). Matches the initial tab's default (on);
    // the per-tab checkbox flips it via lumen_network::set_global_adblock_enabled.
    // Returns the persistent store; offline-first (cached lists / bundled fallback).
    let adblock_store = config::init_adblock();
    crate::threat_store::install_subresource_filter();

    // Background refresh of external filter lists (EasyList/EasyPrivacy):
    // conditional GET of any list past its ~4-day expiry, then hot-swap the
    // reparsed filter. Best-effort — network errors keep the cached version;
    // panics are isolated to this thread and never crash the browser.
    {
        let store = std::sync::Arc::clone(&adblock_store);
        let http = config::global().apply_http(lumen_network::HttpClient::new());
        std::thread::Builder::new()
            .name("adblock-refresh".to_owned())
            .spawn(move || {
                if adblock::refresh(&store, &http) {
                    let count = adblock::load_and_install(&store);
                    eprintln!("adblock: lists updated, filter hot-swapped ({count} rules)");
                }
            })
            .ok();
    }

    // UX-SECURITY-UI: фоновая загрузка списков фишинга/вредоносных сайтов.
    {
        let http = config::global().apply_http(lumen_network::HttpClient::new());
        std::thread::Builder::new()
            .name("threat-feeds".to_owned())
            .spawn(move || crate::threat_feeds::refresh(&http))
            .ok();
    }

    // COMPAT-PACK-REMOTE: опрос удалённой доставки пакета совместимости —
    // первый сразу на старте, дальше раз в 6 ч внутри потока.
    crate::compat_pack_remote::spawn_poll_thread();

    // SDC-1b/SDC-2: automation command channel for BiDi/MCP/graphic_tests control.
    // Created by main() (not here) so front-ends spawned before the window
    // exists (bidi_spawn) already hold a valid handle — see call site.
    //
    // Attach the wake callback now that `load_proxy` exists: without it, a
    // command enqueued from a BiDi/MCP thread has no way to interrupt a
    // parked `ControlFlow::Wait` event loop (no OS event, timer, or redraw
    // is inherently triggered by an mpsc send from an unrelated thread) and
    // could sit undrained indefinitely. `set_wake` updates the shared cell
    // every clone of `automation_handle` — including the ones already handed
    // to `bidi_spawn`/`lumen_mcp::spawn_live` in `main()` — points to.
    {
        let wake_proxy = load_proxy.clone();
        automation_handle.set_wake(std::sync::Arc::new(move || {
            let _ = wake_proxy.send_event(LoadEvent::AutomationWake);
        }));
    }
    // COMPAT-HANG: сторож зависших JS-задач будит цикл событий, чтобы плашка
    // «Страница не отвечает» появилась, не дожидаясь ввода пользователя.
    {
        let hang_proxy = load_proxy.clone();
        lumen_core::script_stall::set_wake(move || {
            let _ = hang_proxy.send_event(LoadEvent::AutomationWake);
        });
    }
    let (input_tx, input_rx) = input::channel();
    let (read_later_tx, read_later_rx) =
        std::sync::mpsc::channel::<(String, String, Vec<u8>)>();

    // DS-14: persistent profile registry — first run seeds the 4 default
    // profiles and makes the first one ("Личный") active. On later runs the
    // registry already has rows and an active pointer, so this block is a
    // no-op past the `count() == 0` check (persists across restart).
    let profiles_registry = {
        let path = adblock::browser_data_dir().join("profiles.db");
        let reg = lumen_storage::ProfileRegistry::open(&path).unwrap_or_else(|e| {
            eprintln!(
                "profiles: cannot open {} ({e}); using in-memory store",
                path.display()
            );
            lumen_storage::ProfileRegistry::open_in_memory()
                .expect("in-memory profiles always opens")
        });
        if reg.count().unwrap_or(0) == 0 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            for (name, slug, _color) in panels::profile_menu::DEFAULT_PROFILES {
                let _ = reg.create(name, &format!("profiles/{slug}/"), "", now);
            }
            if let Ok(Some(first)) = reg.get_by_name(panels::profile_menu::DEFAULT_PROFILES[0].0) {
                let _ = reg.set_active(Some(first.id));
            }
        }
        reg
    };
    let profile_entries: Vec<panels::profile_menu::ProfileEntry> = profiles_registry
        .list_all()
        .unwrap_or_default()
        .iter()
        .enumerate()
        .map(|(i, p)| panels::profile_menu::ProfileEntry {
            id: p.id,
            name: p.name.clone(),
            color: panels::profile_menu::color_for_profile(&p.name, i),
        })
        .collect();
    let active_profile_id = profiles_registry.active().ok().flatten().map(|p| p.id);

    // UX-PERMISSIONS: решения сайтов на диске; делится с push_store.
    let permissions_store = Arc::new(open_persistent(
        "permissions.db",
        lumen_storage::Permissions::open,
        lumen_storage::Permissions::open_in_memory,
        "permissions init",
    ));
    let external_browser_rules = Arc::new(open_persistent(
        "external_browser_rules.db",
        lumen_storage::ExternalBrowserRules::open,
        lumen_storage::ExternalBrowserRules::open_in_memory,
        "external_browser_rules init",
    ));
    let _ = external_browser_rules.purge_expired(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX)),
    );
    let (compat_signals, compat_signal_store) = lumen::signals::open_signal_log();
    let mut app = Lumen {
        display_list: Vec::new(),
        display_list_epoch: 1,
        tile_grid: lumen_paint::TileGrid::default_size(),
        display_list_cache: lumen_paint::DisplayListCache::new(),
        title: None,
        pending_images: Vec::new(),
        page_font_registry: Arc::new(lumen_font::FontRegistry::new()),
        web_fonts: Vec::new(),
        requested_web_fonts: std::collections::HashSet::new(),
        deferred_web_fonts: Vec::new(),
        web_font_fetches: crate::web_font_usage::FontUrlFetches::default(),
        source,
        event_sink,
        modifiers: ModifiersState::empty(),
        window: None,
        last_resized_physical: None,
        display_color_profile: platform::display_color_profile::PlatformDisplayColorProfile::new(),
        renderer: None,
        chrome_doc: Some(lumen_chrome::parse_document(chrome_preview::HTML)),
        chrome_layout: None,
        chrome_page_host_rect: None,
        chrome_hovered_nid: None,
        chrome_tooltip: None,
        chrome_tooltip_pending: None,
        tab_preview_open: None,
        tab_preview_pending: None,
        link_peek_open: None,
        link_peek_pending: None,
        chrome_active_nid: None,
        chrome_omni_input_rect: None,
        chrome_omni_font_size: 12.5,
        chrome_sidebar_collapsed: false,
        chrome_skin: "default".to_owned(),
        chrome_skin_before_zen: None,
        deck_cards_open: false,
        deck_zen_open: false,
        chrome_settings_section: "general".to_owned(),
        chrome_animation_scheduler: animation_scheduler::AnimationScheduler::new(),
        chrome_transition_scheduler: TransitionScheduler::new(),
        chrome_prev_styles: Default::default(),
        chrome_content_area_detached: None,
        chrome_floating_detached: Vec::new(),
        chrome_floating_dl: None,
        chrome_popover_dl: None,
        click_streak: Default::default(),
        chrome_prev_cascade_styles: lumen_layout::CascadeStyles::default(),
        chrome_restyle_indexes: lumen_layout::style::RestyleIndexCache::default(),
        chrome_prev_interactive: (None, None, None),
        chrome_prev_viewport: None,
        chrome_prev_forced_colors: false,
        chrome_dl_content_hash: None,
        chrome_layout_generation: 0,
        chrome_loading_shown: false,
        chrome_anim_redraw_at: None,
        page_anim_redraw_at: None,
        chrome_emit_cache: lumen_paint::SubtreeEmitCache::new(),
        chrome_overlay_frame_cache: None,
        chrome_anim_frame: None,
        runtime: runtime::EventLoop::new(),
        animation_scheduler: animation_scheduler::AnimationScheduler::new(),
        transition_scheduler: TransitionScheduler::new(),
        starting_style_tracker: StartingStyleTracker::new(),
        prev_styles: Default::default(),
        page_prev_cascade_styles: None,
        page_prev_interactive: (None, None, None),
        page_prev_pseudo_focus: None,
        anim_frame: None,
        layout_box: None,
        last_frame_scroll_y: 0.0,
        scroll_state_page_seen: (0.0, 0.0),
        scroll_velocity: 0.0,
        fast_scroll: false,
        page_tracks: tracks::PageTracks::default(),
        snap_containers: Vec::new(),
        scroll_containers: Vec::new(),
        epoch: std::time::Instant::now(),
        last_raf_batch_ms: -RAF_MIN_INTERVAL_MS,
        last_mem_report_s: 0.0,
        frame_stats: lumen_paint::FrameStats::new(),
        frame_ring: crate::frame_log::FrameRing::new(),
        engine_stats: lumen_paint::FrameStats::new(),
        last_frame_fp: None,
        scroll_cache: lumen_paint::ScrollCache::default_overscan(),
        find: find::FindState::default(),
        target_text_highlight: None,
        target_text_highlight_color: None,
        address_bar: address_bar::AddressBarState::default(),
        hint: hints::HintState::default(),
        scroll_y: initial_scroll.1,
        scroll_x: initial_scroll.0,
        content_height: 0.0,
        content_width: 0.0,
        cv_skipped: Vec::new(),
        cv_relevant: std::collections::HashSet::new(),
        cv_auto_state: std::collections::HashMap::new(),
        cv_events: Vec::new(),
        prev_layout_shift_rects: std::collections::HashMap::new(),
        last_input_epoch_s: f32::NEG_INFINITY,
        page_keys_down: Vec::new(),
        transition_events: Vec::new(),
        animation_events: Vec::new(),
        dark_mode: false,
        os_params_gen: platform::os_params::generation(),
        caret_blink: crate::caret_blink::CaretBlink::new(std::time::Instant::now()),
        status_bubble: crate::status_bubble::StatusBubble::default(),
        status_hover_source: None,
        // CSS UI L4 §3.3: until the first pointer press on a click-focusable
        // element the modality reads as keyboard — script `focus()` on a
        // fresh page matches `:focus-visible` (WPT
        // `focus-visible-script-focus-001`, `focus-visible-010`).
        focus_from_keyboard: true,
        injected_modifiers: 0,
        input_mode: lumen_driver::InputMode::Synthetic,
        os_held_mods: Vec::new(),
        os_button_down: false,
        pending_cursor_restore: None,
        window_focused: true,
        cursor_position: None,
        pending_pointer_moves: Vec::new(),
        hovered_nid: None,
        hovered_frame: None,
        active_nid: None,
        active_from_keyboard: false,
        scroll_drag: None,
        hscroll_drag: None,
        last_thumb_states: Default::default(),
        frame_scroll_drag: None,
        scroll_anim: None,
        scroll_shared,
        scroll_link: None,
        scroll_snapshot_sent: None,
        scroll_adopted_gen: 0,
        scroll_cmd_epoch: 0,
        scroll_cmd_containers: Vec::new(),
        momentum_anim: None,
        touchpad_vel: (0.0, 0.0),
        touchpad_vel_time_ms: 0.0,
        last_cursor_icon: None,
        layout_source: None,
        pending_reload: Rc::new(Cell::new(false)),
        pending_js_navigate: None,
        js_nav_inbox: Arc::new(std::sync::Mutex::new(None)),
        click_proceed_inbox: Arc::new(std::sync::Mutex::new(Vec::new())),
        pending_clicks: Vec::new(),
        automation_hit_override: None,
        automation_button_down: None,
        next_click_proceed_id: 0,
        pending_submits: Vec::new(),
        js_url_inbox: Arc::new(std::sync::Mutex::new(Vec::new())),
        load_proxy,
        stream_builder: None,
        stream_last_paint: std::time::Instant::now(),
        stream_sheet: lumen_css_parser::Stylesheet::default(),
        stream_layout_seeded: false,
        layout_box_draft: false,
        stream_cascade: None,
        stream_sig: std::collections::HashMap::new(),
        stream_sheet_rev: None,
        stream_prev_sheet: None,
        preload_dispatched: std::collections::HashSet::new(),
        stream_images_requested: Arc::default(),
        stream_image_sizes: HashMap::new(),
        stream_image_pixels: HashMap::new(),
        stream_image_sizes_dirty: false,
        stream_image_errors: std::collections::HashSet::new(),
        stream_image_events_fired: std::collections::HashSet::new(),
        pending_window_load: None,
        pending_restore_scroll: None,
        pending_pageshow_persisted: false,
        pending_post_reload_traversal: None,
        traversal_crossed_document: false,
        load_generation: 0,
        applied_page_generation: None,
        pending_late_stylesheets: Vec::new(),
        pending_late_css: None,
        document_base: None,
        engine_thread: spawn_engine_thread_if_enabled(),
        layout_thread: spawn_layout_thread_if_enabled(),
        engine_job_generation: 0,
        engine_applied_generation: 0,
        m4_swap_backoff: 0,
        m4_swap_penalty: 0,
        m4_full_cost_ms: None,
        ime_composing: None,
        bfcache: BfCache::new(16),
        frozen_styles: HashMap::new(),
        parked_pages: Vec::new(),
        nav_back: Vec::new(),
        nav_fwd: Vec::new(),
        nav_key_counter: 0,
        current_nav_key: "nav-0".to_string(),
        pending_intercepted: None,
        form_state: HashMap::new(),
        validation_tooltip: None,
        color_picker_node: None,
        date_picker_node: None,
        datalist_picker_node: None,
        date_picker_year: 0,
        date_picker_month: 0,
        select_dropdown_node: None,
        input_picker_sentinel: None,
        modal_dialog_cache: (0, Vec::new()),
        focused_field_snapshot: lumen::FocusedFieldSnapshot::default(),
        select_dropdown_snapshot: lumen::SelectDropdownSnapshot::default(),
        ls_storage: HashMap::new(),
        ss_storage: HashMap::new(),
        idb_dir: lumen_idb_dir(),
        sw_backend: Arc::new(std::sync::Mutex::new(lumen_storage::store::InMemoryStorage::new())),
        sw_worker_store: std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        cache_store: Arc::new(
            lumen_storage::CacheStorage::open_in_memory().expect("cache_store init"),
        ),
        push_store: Arc::new(lumen_storage::PushStore::new(
            Arc::new(lumen_storage::PushSubscriptions::open_in_memory().expect("push_store init")),
            permissions_store.clone(),
        )),
        sw_registry: Arc::new(
            lumen_storage::ServiceWorkers::open_in_memory().expect("sw_registry init"),
        ),
        notifications_store: Arc::new(
            lumen_storage::Notifications::open_in_memory().expect("notifications_store init"),
        ),
        csp_policies: Arc::new(lumen_storage::CspPolicies::open_in_memory().expect("csp_policies init")),
        referrer_policies: Arc::new(
            lumen_storage::ReferrerPolicies::open_in_memory().expect("referrer_policies init"),
        ),
        permissions_policies: Arc::new(
            lumen_storage::PermissionsPolicies::open_in_memory().expect("permissions_policies init"),
        ),
        web_manifests: Arc::new(lumen_storage::WebManifests::open_in_memory().expect("web_manifests init")),
        site_engagement: Arc::new(
            lumen_storage::SiteEngagementStore::open_in_memory().expect("site_engagement init"),
        ),
        // PRISM-1: the shared jar stays in memory as before; every account's
        // jar is a file under `<data>/cookies/`, except in a session that keeps
        // no persistent state (automation, Tor) — there all of them are in memory.
        cookie_jars: lumen::cookie_jars::CookieJars::with_dir(account_cookies_dir())
            .expect("cookie_jar init"),
        // DS-16: Anonymous profile's own cookie jars — kept separate from
        // `cookie_jars` so Anonymous browsing never mixes cookies with
        // Personal/Work/Guest, accounts included. Replaced by a fresh set
        // every time Anonymous becomes the active profile — see
        // `active_cookie_jar`/`ProfileMenuHit::SwitchTo`.
        anonymous_cookie_jars: lumen::cookie_jars::CookieJars::in_memory()
            .expect("anonymous_cookie_jar init"),
        js_ctx: None,
        js_present: false,
        raf_pending_flag: None,
        dom_dirty_flag: None,
        navigate_listeners_flag: None,
        dom_touched_drain: None,
        dom_touched_ack_reader: None,
        layout_basis_sig: None,
        pseudo_styles_needed_flag: None,
        custom_props_needed_flag: None,
        computed_styles_needed_flag: None,
        cascade_feed: None,
        raf_task_inflight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        pump_task_inflight: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        raf_drain_gate: false,
        pending_lazy_image_reqs: Arc::new(Mutex::new(Vec::new())),
        paint_jobs_sent: Vec::new(),
        no_scrollbar,
        maximized,
        first_paint_delivered: false,
        first_contentful_paint_delivered: false,
        load_failed: false,
        load_error_message: None,
        nav_start: None,
        load_marks: Default::default(),
        last_load_ms: None,
        last_load_stages: None,
        history_fts: open_persistent(
            "history_fts.db",
            HistoryFts::open,
            HistoryFts::open_in_memory,
            "history_fts init",
        ),
        notes_store: lumen_knowledge::Notes::open_in_memory().expect("notes_store init"),
        search_history: SearchHistory::open_in_memory().expect("search_history init"),
        // Rowid в history_fts переживает перезапуск: микросекунды эпохи
        // не пересекаются с rowid прошлых сессий.
        next_history_id: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_micros() as i64)
            .unwrap_or(1),
        hyp_provider: Arc::new(KnuthLiangHyphenation::new()),
        animated_gifs: HashMap::new(),
        gif_last_frame: HashMap::new(),
        video_gif_last_frame: HashMap::new(),
        video_gif_frames: HashMap::new(),
        video_sessions: HashMap::new(),
        video_last_ms: HashMap::new(),
        video_audio_sinks: HashMap::new(),
        media_panel_hits: Vec::new(),
        media_panel_drag: None,
        video_last_audio_ms: HashMap::new(),
        pending_video_opens: Vec::new(),
        mse_sessions: HashMap::new(),
        frames: Vec::new(),
        frame_env: None,
        frame_nav_requests: Vec::new(),
        frame_nav_in_flight: Vec::new(),
        pending_new_frames: Vec::new(),
        pending_frame_load_dispatch: Vec::new(),
        frame_scan_retry: false,
        video_gif_store,
        text_track_store,
        image_cache: lumen_image::ImageDecodeCache::new(),
        automation_rx,
        automation_cmd_tx,
        pending_waits: Vec::new(),
        pending_evals: Vec::new(),
        automation_tab: None,
        input_rx,
        input_tx,
        focused_node: None,
        focused_pseudo: None,
        pseudo_nav_pending: false,
        scroll_marker_targets: std::collections::HashMap::new(),
        eventual_scroll_offsets: std::collections::HashMap::new(),
        focused_frame: None,
        frame_text_cursor: HashMap::new(),
        field_history: HashMap::new(),
        frame_text_selection_anchor: HashMap::new(),
        frame_color_picker: None,
        frame_date_picker: None,
        frame_date_picker_year: 0,
        frame_date_picker_month: 0,
        frame_select_dropdown: None,
        text_drag: None,
        doc_select: None,
        active_frame: None,
        downloads: download::DownloadManager::open_history(
            adblock::browser_data_dir().join("downloads.db"),
        ),
        import_manager: import_manager::ImportManager::new(),
        translate_manager: translate_manager::TranslateManager::default(),
        update_ui: update_ui::UpdateUi::new(),
        login_offer: None,
        media_bar: crate::media_bar::MediaBar::default(),
        autoplay_bar: crate::autoplay_bar::AutoplayBar::default(),
        script_hang: crate::script_hang::ScriptHang::default(),
        js_stall: None,
        page_dialog: None,
        page_dialog_wired: false,
        auth_dialog: None,
        auth_dialog_wired: false,
        consent_dialog: None,
        consent_dialog_wired: false,
        pending_leave: None,
        leave_confirmed: false,
        autofill_offer: None,
        card_offer: None,
        card_menu: Vec::new(),
        login_fill: None,
        login_gen: None,
        tab_strip: tabs::strip::TabStrip::new(),
        bg_tabs: HashMap::new(),
        lazy_tabs: HashMap::new(),
        hibernated_tabs: HashMap::new(),
        crashed: None,
        net_error_retries: None,
        tab_snapshots: lumen_storage::TabSnapshotStore::open_in_memory()
            .expect("tab_snapshots in-memory"),
        t2_store: lumen_storage::SleepingTabStore::open_in_memory()
            .expect("t2_store in-memory"),
        t2_restore_start_ms: None,
        session_store: session_persist::open_store(),
        lifecycle_mgr: {
            let mut mgr = tab_lifecycle::TabLifecycleManager::new(
                tab_lifecycle::TierTimeouts::default(),
                8, // max 8 non-hibernated background tabs
            );
            // Register the initial blank tab (id=0) as the active tab.
            mgr.open_tab(0);
            mgr
        },
        lifecycle_last_tick: std::time::Instant::now(),
        split_view: None,
        vim_mode: None,
        vertical_tabs: panels::vertical_tabs::VerticalTabsPanel::new(),
        tree_tabs: panels::tree_tabs::TreeTabsPanel::new(),
        workspace_panel: panels::workspace_panel::WorkspacePanel::new(),
        workspaces: match workspaces_db_path() {
            Some(path) => lumen_storage::Workspaces::open(&path).unwrap_or_else(|e| {
                eprintln!(
                    "workspaces: cannot open {} ({e}); using in-memory store",
                    path.display()
                );
                lumen_storage::Workspaces::open_in_memory().expect("workspaces in-memory")
            }),
            None => lumen_storage::Workspaces::open_in_memory().expect("workspaces in-memory"),
        },
        accounts: lumen::accounts::Accounts::open(accounts_db_path()),
        acct_popover_tab: None,
        prism_inspector_open: false,
        prism_weight_open: false,
        prism_spectrum_full: false,
        prism_stage_seen: None,
        prism_net_seen: 0,
        tab_ws_move: None,
        acct_manage: false,
        acct_rename: None,
        profile_menu: {
            let mut pm = panels::profile_menu::ProfileMenuPanel::new();
            pm.set_entries(profile_entries);
            pm.set_active(active_profile_id);
            pm
        },
        profiles: profiles_registry,
        shields: panels::shields_panel::ShieldsPanel::new(blocked_log),
        permission: panels::permission_panel::PermissionPanel::new().with_store(permissions_store.clone()),
        blocked_popups: std::collections::HashMap::new(),
        compat_applied: Vec::new(),
        permissions_disk_store: permissions_store,
        external_browser_rules,
        sidebar: panels::sidebar_panel::SidebarPanel::new(),
        ai_panel: panels::ai_panel::AiPanel::new(),
        note_viewer: panels::note_viewer::NoteViewerPanel::new(),
        ai_backend: Box::new(lumen_core::NullAiBackend),
        // UX-IMPORT: закладки переживают перезапуск (раньше были только
        // in-memory — закладка пропадала при выходе, в т.ч. импортированные).
        bookmarks: open_persistent(
            "bookmarks.db",
            lumen_storage::Bookmarks::open,
            lumen_storage::Bookmarks::open_in_memory,
            "bookmarks init",
        ),
        bookmark_panel: panels::bookmark_panel::BookmarkPanel::new(),
        // PRISM-5: группы переживают перезапуск; состав (вкладки) — сессия.
        tab_groups: open_persistent(
            "tab_groups.db",
            lumen_storage::TabGroups::open,
            lumen_storage::TabGroups::open_in_memory,
            "tab_groups init",
        ),
        history_store: open_persistent(
            "history.db",
            History::open,
            History::open_in_memory,
            "history_store init",
        ),
        history_panel: panels::history_panel::HistoryPanel::new(),
        knowledge_panel: panels::knowledge_panel::KnowledgePanel::new(),
        command_palette: panels::command_palette::CommandPalette::new(),
        focus: panels::focus_panel::FocusModePanel::new(),
        pip: panels::pip_window::PipWindow::new(),
        pip_controller: panels::pip_os_window::PipController::new(),
        pip_os: None,
        doc_pip_controller: panels::doc_pip_os_window::DocPipController::new(),
        doc_pip_os: None,
        gesture: input::gesture::GestureRecognizer::new(),
        omnibox_aliases: lumen_storage::OmniboxAliases::open_in_memory()
            .expect("omnibox_aliases init"),
        newtab_tiles: {
            let path = adblock::browser_data_dir().join("newtab_tiles.db");
            lumen_storage::NewtabTiles::open(&path).unwrap_or_else(|e| {
                eprintln!(
                    "newtab_tiles: cannot open {} ({e}); using in-memory store",
                    path.display()
                );
                lumen_storage::NewtabTiles::open_in_memory()
                    .expect("in-memory newtab_tiles always opens")
            })
        },
        notes: Vec::new(),
        read_later_store: lumen_knowledge::ReadLater::open_in_memory()
            .expect("read_later in-memory"),
        read_later_panel: panels::read_later_panel::ReadLaterPanel::new(),
        read_later_rx,
        read_later_tx,
        cookie_banner_mode: lumen_core::CookieBannerMode::default(),
        cookie_banner_closed: 0,
        gc_tick: gc_tick::GcTick::new(),
        memory_poll: memory_poll::MemoryPollTick::new(memory_poll::platform_source()),
        cache_registry: lumen_core::ext::CacheRegistry::new(),
        deterministic,
        viewport_override,
        emulated_viewport: None,
        devtools_console: devtools::console_panel::ConsolePanel::new(),
        dom_inspector: devtools::inspector::DomInspectorPanel::new(),
        network_panel: devtools::network_panel::NetworkPanel::new(std::sync::Arc::clone(
            &network_log,
        )),
        privacy: panels::privacy_panel::PrivacyPanel::new(network_log),
        a11y_store: {
            // BUG-755: `--forced-colors`/`LUMEN_FORCED_COLORS=1` is the only
            // way to enable Forced Colors Mode without a live a11y-panel
            // toggle — set it before the first layout so headless/automated
            // runs (WPT `forced-colors-mode`) actually exercise the mode
            // instead of passing vacuously with it permanently off.
            let store = lumen_storage::A11yPrefs::open_in_memory()
                .expect("a11y_prefs in-memory");
            if forced_colors {
                store
                    .set_forced_colors(true)
                    .expect("a11y_prefs set_forced_colors");
            }
            store
        },
        a11y_panel: panels::a11y_panel::A11yPanel::new(),
        platform_bridge: lumen_a11y::platform::platform_bridge(),
        print_panel: panels::print_panel::PrintPanel::new(),
        settings_store: {
            let path = adblock::browser_data_dir().join("settings.db");
            let store = lumen_storage::BrowserSettings::open(&path).unwrap_or_else(|e| {
                eprintln!(
                    "settings: cannot open {} ({e}); using in-memory store",
                    path.display()
                );
                lumen_storage::BrowserSettings::open_in_memory()
                    .expect("in-memory settings always opens")
            });
            // COMPAT-TRUST-NUC: hosts the user agreed to open under the Russian state CA.
            lumen_network::tls::nuc::load_consents(&store.nuc_consent_hosts());
            store
        },
        settings_panel: panels::settings_panel::SettingsPanel::new(),
        adblock_store: std::sync::Arc::clone(&adblock_store),
        shortcuts_panel: {
            let ks = lumen_storage::KeyboardShortcuts::open_in_memory()
                .expect("shortcuts in-memory");
            panels::shortcuts_panel::ShortcutsPanel::new(&ks.all())
        },
        fallbacks_preloaded: false,
        zoom_factor: zoom::ZOOM_DEFAULT,
        laid_out_zoom_factor: zoom::ZOOM_DEFAULT,
        zoom_host: None,
        pending_zoom_relayout: None,
        pending_font_relayout: None,
        display_url: None,
        current_history_state_json: String::from("null"),
        fullscreen_nid: None,
        fullscreen_resize_pending: None,
        view_transition: None,
        pending_mpa_view_transition_snapshot: None,
        pending_pagereveal_transition: false,
        archive: tabs::archive::TabArchive::new(),
        restore_spinner_start_ms: None,
        resize_active: None,
        tab_drag: None,
        dnd_state: None,
        tab_context_menu: tabs::context_menu::TabContextMenu::default(),
        hbar_freeze: None,
        closed_tabs: tabs::closed::ClosedTabs::default(),
        page_context_menu: page_context_menu::PageContextMenu::default(),
        compat_signals,
        gate_loop: gate_detect::GateLoop::default(),
        fix_panel: compat_panel::CompatPanel::default(),
        report: Default::default(),
        frustration: compat_frustration::Frustration::default(),
        compat_signal_store,
        spell_user_words: spellcheck::load_user_words(&spellcheck::user_words_path()),
        spell_ignored: std::collections::HashSet::new(),
        shell_theme: panels::themes::ShellTheme::default(),
        reader_original_source: None,
        cert_info: None,
        cert_panel: panels::cert_panel::CertPanel::new(),
        cert_interstitial: panels::cert_interstitial::CertInterstitial::new(),
    };
    // UX-PERMISSIONS-3: a persisted Anonymous profile must not write decisions to disk.
    app.sync_permission_store();
    // Chrome skin: persisted in settings.db, normalised to a known id — an
    // unknown stored value must not leave `body[data-skin]` dangling.
    app.chrome_skin = lumen_chrome::skin_or_default(&app.settings_store.skin()).to_owned();
    // PRISM-8: cookie-banner policy and the closed-banner counter survive a
    // restart; the owner's default (reject) applies only with no stored key.
    app.cookie_banner_mode =
        lumen_core::CookieBannerMode::from_settings(&app.settings_store.cookie_banner_mode());
    app.cookie_banner_closed = u64::try_from(app.settings_store.cookie_banner_closed()).unwrap_or(0);
    // PRISM-11: «Спектр: полный ряд» переживает перезапуск.
    app.prism_spectrum_full = app.settings_store.prism_spectrum_full();
    // COMPAT-PRIVACY-UNBREAK-LOCALE: a persisted Anonymous profile starts with en-US.
    app.sync_profile_locale();
    // COMPAT-REPORT: «сайт, о котором вы сообщали, теперь работает».
    app.announce_fixed_reports();
    // UX-USER-ACTIVATION: popups, clipboard writes and permission prompts need
    // a user gesture in the interactive browser; `LUMEN_ALLOW_POPUPS=1` lifts
    // the gate for automation that drives pages with `eval`.
    lumen_js::popup_policy::set_gate_enabled(std::env::var_os("LUMEN_ALLOW_POPUPS").is_none());
    // BUG-411: seed the shields fallback from the persisted "Блокировать
    // рекламу" setting and push it at the process-global filter, which
    // `config::init_adblock` deliberately leaves off. Before this the setting
    // was write-only — nothing read `BrowserSettings::shields_enabled` back —
    // and after CC-15 removed the in-tab checkbox there was no reachable UI
    // that enabled filtering at all.
    //
    // BUG-800: `LUMEN_NO_ADBLOCK=1` overrides the persisted default to off.
    // EasyList's 100K+ rules false-positive on WPT's own test-infra request
    // shapes (e.g. `common/security-features/subresource/document.py?...
    // action=purge...`) — the request is silently blocked, the navigation
    // that depended on it fails without an error (BUG-438), and the stale
    // document poisons the next result. `tools/wptrunner/wptrunner/browsers/
    // lumen.py` sets this for every automation-launched process.
    {
        let no_adblock = std::env::var_os("LUMEN_NO_ADBLOCK").is_some();
        let on = !no_adblock && app.settings_store.shields_enabled();
        app.shields.set_default_enabled(on);
        app.frustration = lumen::frustration::load_frustration(&app.settings_store);
        app.sync_adblock_filter();
        // COMPAT-NOPROXY: список «этот сайт без прокси» из хранилища — в
        // реестр сети, чтобы правило действовало с первого запроса.
        app.sync_no_proxy_rules();
    }
    // PH3-20: install the session's Service Worker fetch interceptors.
    // The shared one shares the same `sw_worker_store` + `cache_store` the page
    // runtime uses, so an activated SW serves cache-first responses to
    // subresource/`fetch()` requests; every account gets a worker store and an
    // interceptor of its own on first use (PRISM-1), so a Service Worker of one
    // account never answers another's requests. The SQLite `ServiceWorkers`
    // store is an empty in-memory instance: the shell keeps SW registrations
    // in-memory, and the interceptor routes via `sw_worker_store` (scope-prefix
    // match) independently of it.
    {
        let interceptor = lumen_storage::ServiceWorkerInterceptor::new(
            Arc::new(
                lumen_storage::ServiceWorkers::open_in_memory().expect("sw registry init"),
            ),
            Arc::clone(&app.cache_store),
        )
        .with_sw_workers(Arc::clone(&app.sw_worker_store));
        let _ = SW_FETCH_INTERCEPTORS.set(SwInterceptors::new(
            Arc::new(interceptor) as Arc<dyn lumen_core::ext::FetchInterceptor>,
            Arc::clone(&app.sw_worker_store),
            Arc::clone(&app.cache_store),
        ));
    }
    // Restore the previous session only when launched without an explicit page
    // (no file/url argument and no --import-session), so we never clobber an
    // argv-requested page. Sets the active tab's source before `run_app`, so the
    // streaming load in `resumed` picks it up.
    //
    // Also skipped in automation mode (BUG-296): an automation driver's own
    // `browsingContext.navigate` races a leftover `last_session.db` tab (saved
    // by a prior interactive run from the same working directory — the session
    // store's on-disk file is a bare CWD-relative path, see `session_persist.rs`)
    // restoring into the same top-level context, sometimes landing *after* the
    // driver's navigate and silently leaving `window`/`document` pointed at the
    // stale page. `lumen --bidi-port`/`--mcp-live-port` are documented as
    // opening an empty window (`print_usage`'s "пустое окно") — automation
    // callers always drive their own first navigation, so restoring a session
    // here would violate that contract even without the race.
    if should_restore_session(&app.source, automation_mode) {
        app.restore_session();
    }
    // UPD-9: throttled (≤1/24 h) background update check. Not in
    // deterministic runs (graphic tests must not grow an infobar) nor in
    // `no_persistent_state` sessions (automation, Tor — never touch the
    // network or `data/update/` on the user's behalf there).
    if !app.deterministic.enabled && !config::global().no_persistent_state {
        app.update_ui.start_check(false);
    }
    match mode {
        LoopMode::Direct(event_loop) => {
            if let Err(err) = event_loop.run_app(&mut app) {
                eprintln!("Ошибка event loop: {err}");
                return ExitCode::FAILURE;
            }
        }
        LoopMode::Thread(ui_rx) => {
            let handle = MainHandle::remote(browser_proxy);
            app.run_browser_loop(&handle, &ui_rx);
            app.on_exiting();
        }
    }
    // UPD-9: «Перезапустить и обновить» already swapped the binaries and
    // saved the session; start the new one only after this process has let
    // go of everything it holds (stores, network service).
    let restart = app.update_ui.restart_requested();
    drop(app);
    if restart && let Err(e) = update::spawn_new_instance() {
        eprintln!("update: restart failed: {e}");
    }
    ExitCode::SUCCESS
}
