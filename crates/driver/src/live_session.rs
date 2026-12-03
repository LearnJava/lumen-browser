//! [`BrowserSession`] over a live shell window (SDC-2).
//!
//! `WinitSession` (see [`crate::winit_session`]) is a standalone skeleton
//! session, not the actual `lumen-shell` binary's window — the real live
//! window is `Lumen` (a private struct in `lumen-shell::main`), reachable
//! only through the [`AutomationHandle`] channel wired up in SDC-1b. This
//! module adapts that channel to the same [`BrowserSession`] trait every
//! other session implements, so `lumen-bidi-server` and `lumen-mcp` can
//! drive a real, visible window with the exact same API as headless tests.
//!
//! MVP scope (ROADMAP SDC-2): navigate/click/type/scroll/wait/eval/screenshot/
//! query/a11y_tree/console_log/layout_snapshot/network_log are real
//! round-trips to the live window (console_log added DEVX-1: reads the
//! DevTools console buffer, cleared on each `navigate()`; layout_snapshot/
//! network_log added DEVX-14: read the live window's layout tree and DevTools
//! network panel log respectively). The remaining `BrowserSession` methods
//! (scoped layout/display-list reads, computed style, fingerprint/clock/rng
//! isolation controls) are not yet threaded through `AutomationCommand` —
//! they return local, documented defaults so this type satisfies the trait
//! without silently pretending to support features the live channel doesn't
//! carry yet.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use lumen_core::error::{Error, Result};

use crate::{
    A11yNode, AuthAction, AutomationCommand, AutomationCookie, AutomationDialog, AutomationDownload, AutomationHandle, AutomationReply, AxQuery, AwaitedPromise, BoxModel,
    BrowserSession, ComputedProperties, ComputedStyleSnapshot, ConsoleEntry, ExplainElement,
    ExplainPage, FingerprintProfile, InputMode, InterceptedRequest, InterceptRequestOverride, NavigationSnapshot, NetworkEntry, NodeRef, ScrollDelta,
    TabInfo, Target, WaitCondition, WindowRect,
};

/// Default timeout for a single automation round-trip to the live window.
///
/// Generous enough for a real page navigation (network fetch + layout) but
/// still bounded — a hung shell must not block the caller forever. Must
/// exceed `lumen_network`'s `FETCH_READ_TIMEOUT` (60s, private to that
/// crate): the automation command channel is an ordered FIFO shared with
/// synchronous network reads (BUG-935 S4-S10), so any command queued behind
/// a slow-but-bounded fetch/handshake can legitimately take up to that long
/// to resolve — a shorter value here reports a spurious "automation command
/// timed out" for a shell that is not actually hung (BUG-935 S11).
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(65);

/// L-05 (portal.nextera.ru): сколько `eval_await_promise` опрашивает исход
/// промиса, оседающего на более поздней задаче, прежде чем ответить `Pending`.
const AWAIT_PROMISE_BUDGET: Duration = Duration::from_secs(10);
/// Каденция опроса между двумя чтениями; паузы — свободное время движка,
/// которое нужно странице для её таймеров.
const AWAIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// [`BrowserSession`] adapter that drives a live `lumen-shell` window through
/// its [`AutomationHandle`] channel (SDC-2).
///
/// One instance is bound to one live window process. The automation channel
/// has no dedicated "current URL" query, so `current_url` keeps the address of
/// the last requested navigation; it is only a fallback — the reader
/// ([`BrowserSession::current_url`]) asks the document itself, because the
/// requested address and the document's real one diverge on every server
/// redirect (BUG-757).
pub struct LiveWindowSession {
    handle: AutomationHandle,
    current_url: Mutex<String>,
}

impl LiveWindowSession {
    /// Bind a new session to `handle`, the sending half of a live window's
    /// automation channel (see `lumen-shell`'s `automation_sender()`).
    pub fn new(handle: AutomationHandle) -> Self {
        Self { handle, current_url: Mutex::new(String::new()) }
    }

    /// Send `command` and unwrap the expected reply variant, mapping
    /// `AutomationReply::Error` and any other unexpected reply to `Err`.
    fn execute(&self, command: AutomationCommand) -> Result<AutomationReply> {
        match self.handle.execute(command, DEFAULT_TIMEOUT)? {
            AutomationReply::Error(msg) => Err(Error::Other(msg)),
            other => Ok(other),
        }
    }
}

impl BrowserSession for LiveWindowSession {
    // ── Ресурсы ────────────────────────────────────────────────────────────

    fn screenshot(&self) -> Result<Vec<u8>> {
        match self.execute(AutomationCommand::Screenshot)? {
            AutomationReply::Screenshot(png) => Ok(png),
            other => Err(unexpected_reply("Screenshot", &other)),
        }
    }

    fn a11y_tree(&self) -> Result<A11yNode> {
        match self.execute(AutomationCommand::A11yTree)? {
            AutomationReply::A11yTree(tree) => Ok(*tree),
            other => Err(unexpected_reply("A11yTree", &other)),
        }
    }

    fn query_a11y(&self, query: &AxQuery) -> Result<Option<A11yNode>> {
        let tree = self.a11y_tree()?;
        Ok(find_a11y_node(&tree, query))
    }

    fn query_a11y_all(&self, query: &AxQuery) -> Result<Vec<A11yNode>> {
        let tree = self.a11y_tree()?;
        let mut out = Vec::new();
        find_all_a11y_nodes(&tree, query, &mut out);
        Ok(out)
    }

    /// Box-model snapshot of the whole page (DEVX-14) — round-trips through
    /// `AutomationCommand::LayoutSnapshot` to the live window's layout tree.
    fn layout_snapshot(&self) -> Result<Vec<BoxModel>> {
        match self.execute(AutomationCommand::LayoutSnapshot)? {
            AutomationReply::LayoutSnapshot(boxes) => Ok(boxes),
            other => Err(unexpected_reply("LayoutSnapshot", &other)),
        }
    }

    /// MCP-TOTAL-S2c: the subtree box-model snapshot round-trips through
    /// [`AutomationCommand::LayoutSnapshotScoped`]; a selector matching
    /// nothing is an empty snapshot — the same shape the headless sessions
    /// answer.
    fn layout_snapshot_scoped(&self, selector: &str) -> Result<Vec<BoxModel>> {
        match self.execute(AutomationCommand::LayoutSnapshotScoped { selector: selector.to_owned() })? {
            AutomationReply::LayoutSnapshot(boxes) => Ok(boxes),
            other => Err(unexpected_reply("LayoutSnapshot", &other)),
        }
    }

    /// MCP-TOTAL-S2e: the subtree PNG round-trips through
    /// [`AutomationCommand::ScreenshotScoped`] — the live window's CPU render
    /// cropped to the matched element's border box; a selector matching
    /// nothing (or an element outside the rendered viewport) is the arm's
    /// `Error`, the same shape the headless sessions answer.
    fn screenshot_scoped(&self, selector: &str) -> Result<Vec<u8>> {
        match self.execute(AutomationCommand::ScreenshotScoped { selector: selector.to_owned() })? {
            AutomationReply::Screenshot(png) => Ok(png),
            other => Err(unexpected_reply("Screenshot", &other)),
        }
    }

    /// MCP-TOTAL-S2b: the subtree dump round-trips through
    /// [`AutomationCommand::DisplayListScoped`]; a selector matching nothing
    /// is the arm's `Error` — the same shape the headless sessions answer.
    fn display_list_scoped(&self, selector: &str) -> Result<String> {
        match self.execute(AutomationCommand::DisplayListScoped { selector: selector.to_owned() })? {
            AutomationReply::DisplayList(text) => Ok(text),
            other => Err(unexpected_reply("DisplayList", &other)),
        }
    }

    /// MCP-TOTAL-S2b: the whole-page dump round-trips through
    /// [`AutomationCommand::DisplayList`] — the arm serializes the same
    /// display list the window paints (frame content included, BUG-480).
    fn display_list(&self) -> Result<String> {
        match self.execute(AutomationCommand::DisplayList)? {
            AutomationReply::DisplayList(text) => Ok(text),
            other => Err(unexpected_reply("DisplayList", &other)),
        }
    }

    /// MCP-TOTAL-S5b: the memory report round-trips through
    /// [`AutomationCommand::MemReport`] — the arm rebuilds the same numbers
    /// the periodic `LUMEN_MEM_REPORT` log line prints.
    fn mem_report(&self) -> Result<String> {
        match self.execute(AutomationCommand::MemReport)? {
            AutomationReply::MemReport(text) => Ok(text),
            other => Err(unexpected_reply("MemReport", &other)),
        }
    }

    /// MCP-TOTAL-S5c: the per-frame statistics round-trip through
    /// [`AutomationCommand::FrameStats`] — the arm formats the same ring the
    /// `[frame] total` log line numbers come from.
    fn frame_stats(&self) -> Result<String> {
        match self.execute(AutomationCommand::FrameStats)? {
            AutomationReply::FrameStats(text) => Ok(text),
            other => Err(unexpected_reply("FrameStats", &other)),
        }
    }

    /// MCP-TOTAL-S5e: the font diagnostics round-trip through
    /// [`AutomationCommand::FontStats`] — the arm reads the render thread's
    /// glyph-atlas counters by a synchronous round-trip.
    fn font_stats(&self) -> Result<String> {
        match self.execute(AutomationCommand::FontStats)? {
            AutomationReply::FontStats(text) => Ok(text),
            other => Err(unexpected_reply("FontStats", &other)),
        }
    }

    /// MCP-TOTAL-S5d: the tracked-animations dump round-trips through
    /// [`AutomationCommand::AnimationList`] — the arm merges the frame-loop
    /// schedulers and the JS animation model at the moment of the request.
    fn animation_list(&self) -> Result<String> {
        match self.execute(AutomationCommand::AnimationList)? {
            AutomationReply::AnimationList(text) => Ok(text),
            other => Err(unexpected_reply("AnimationList", &other)),
        }
    }

    /// MCP-TOTAL-S5f: the stylesheets dump round-trips through
    /// [`AutomationCommand::StyleSheets`] — the arm reads the same JS
    /// registry `document.styleSheets` serves from.
    fn stylesheets(&self) -> Result<String> {
        match self.execute(AutomationCommand::StyleSheets)? {
            AutomationReply::StyleSheets(text) => Ok(text),
            other => Err(unexpected_reply("StyleSheets", &other)),
        }
    }

    /// MCP-TOTAL-S7h: the live document's PDF export round-trips through
    /// [`AutomationCommand::PrintToPdf`] — the arm runs the same render the
    /// print dialog's confirm runs, without the dialog.
    fn print_to_pdf(&self, path: &str) -> Result<u32> {
        match self.execute(AutomationCommand::PrintToPdf { path: path.to_owned() })? {
            AutomationReply::PrintToPdf(pages) => Ok(pages),
            other => Err(unexpected_reply("PrintToPdf", &other)),
        }
    }

    /// MCP-TOTAL-S2d: the computed-style map round-trips through
    /// [`AutomationCommand::ComputedStyle`]; `None` — no page or no match,
    /// the same shape the headless sessions answer.
    fn computed_style(&self, selector: &str) -> Result<Option<ComputedProperties>> {
        match self.execute(AutomationCommand::ComputedStyle { selector: selector.to_owned() })? {
            AutomationReply::ComputedStyle(props) => Ok(props),
            other => Err(unexpected_reply("ComputedStyle", &other)),
        }
    }

    /// Not yet wired to the live window (SDC-2 MVP scope) — always `Err`
    /// (MCP-TOTAL-S2a), see `screenshot_scoped`.
    fn computed_style_snapshot(&self, _selector: &str) -> Result<Option<ComputedStyleSnapshot>> {
        Err(Error::Other("computed_style_snapshot: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }

    /// Not yet wired to the live window (SDC-2 MVP scope) — always `Err`
    /// (MCP-TOTAL-S2a), see `screenshot_scoped`.
    fn layout_box_by_selector(&self, _selector: &str) -> Result<Option<BoxModel>> {
        Err(Error::Other("layout_box_by_selector: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }

    /// Not yet wired to the live window (SDC-2 MVP scope) — always `Err`
    /// (MCP-TOTAL-S2a), see `screenshot_scoped`.
    fn all_layout_boxes_by_selector(&self, _selector: &str) -> Result<Vec<BoxModel>> {
        Err(Error::Other("all_layout_boxes_by_selector: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }

    /// MCP-TOTAL-S2d: the DEVX-10 chain round-trips through
    /// [`AutomationCommand::ExplainElement`] — the arm runs the same
    /// session-agnostic `lumen_driver::explain` path the headless sessions
    /// use.
    fn explain_element(&self, selector: &str) -> Result<ExplainElement> {
        match self.execute(AutomationCommand::ExplainElement { selector: selector.to_owned() })? {
            AutomationReply::ExplainElement(chain) => Ok(chain),
            other => Err(unexpected_reply("ExplainElement", &other)),
        }
    }

    /// MCP-TOTAL-S2d: the DEVX-11 aggregate round-trips through
    /// [`AutomationCommand::ExplainPage`]; `relayout_count` stays `None` —
    /// the live window doesn't track layout passes (documented gap, same as
    /// [`crate::WinitSession`]).
    fn explain_page(&self) -> Result<ExplainPage> {
        match self.execute(AutomationCommand::ExplainPage)? {
            AutomationReply::ExplainPage(page) => Ok(page),
            other => Err(unexpected_reply("ExplainPage", &other)),
        }
    }

    /// Network request log since the last `navigate()` (DEVX-14) —
    /// round-trips through `AutomationCommand::NetworkLog` to the live
    /// window's DevTools network panel log.
    fn network_log(&self) -> Result<Vec<NetworkEntry>> {
        match self.execute(AutomationCommand::NetworkLog)? {
            AutomationReply::NetworkLog(entries) => Ok(entries),
            other => Err(unexpected_reply("NetworkLog", &other)),
        }
    }

    /// MCP-TOTAL-S7g-1: the response body of the fetch with this chokepoint
    /// request id, base64 — round-trips through
    /// [`AutomationCommand::ResponseBody`] to the live window's
    /// `lumen_network` body ring.
    fn response_body(&self, request_id: &str) -> Result<String> {
        match self.execute(AutomationCommand::ResponseBody { request_id: request_id.to_owned() })? {
            AutomationReply::ResponseBody(value) => Ok(value),
            other => Err(unexpected_reply("ResponseBody", &other)),
        }
    }

    /// Captured JS console messages since the last `navigate()` (DEVX-1) —
    /// round-trips through `AutomationCommand::ConsoleLog` to the live
    /// window's DevTools console buffer.
    fn console_log(&self) -> Result<Vec<ConsoleEntry>> {
        match self.execute(AutomationCommand::ConsoleLog)? {
            AutomationReply::ConsoleLog(entries) => Ok(entries),
            other => Err(unexpected_reply("ConsoleLog", &other)),
        }
    }

    /// URL текущего документа живого окна.
    ///
    /// BUG-757: локальный слепок хранит адрес, который *запросили*, поэтому
    /// после серверного редиректа (и после любой навигации, инициированной
    /// самой страницей) он врёт. Авторитетный источник — сам документ, и он же
    /// теперь корректен, потому что база документа строится из финального URL
    /// ответа. Слепок остаётся фолбэком на случай, когда JS-контекста ещё нет
    /// (окно между навигациями, страница без исполненных скриптов) — там
    /// «адрес, который запросили» единственное, что вообще известно.
    fn current_url(&self) -> String {
        let snapshot = self.current_url.lock().map(|g| g.clone()).unwrap_or_default();
        match self.execute(AutomationCommand::Eval("location.href".to_owned(), None)) {
            Ok(AutomationReply::Eval(json)) => serde_json::from_str::<String>(&json)
                .ok()
                .filter(|u| !u.is_empty())
                .unwrap_or(snapshot),
            _ => snapshot,
        }
    }

    // ── Инструменты ────────────────────────────────────────────────────────

    fn navigate(&mut self, url: &str) -> Result<()> {
        self.execute(AutomationCommand::Navigate(url.to_owned()))?;
        if let Ok(mut cur) = self.current_url.lock() {
            *cur = url.to_owned();
        }
        Ok(())
    }

    fn new_tab(&mut self, url: &str) -> Result<()> {
        self.execute(AutomationCommand::NewTab(url.to_owned()))?;
        if let Ok(mut cur) = self.current_url.lock() {
            *cur = url.to_owned();
        }
        Ok(())
    }

    /// MCP-TOTAL-S7e: reload the current source; the arm answers with the
    /// address and the history flags of the tab.
    fn reload(&self, ignore_cache: bool) -> Result<NavigationSnapshot> {
        match self.execute(AutomationCommand::Reload { ignore_cache })? {
            AutomationReply::Navigation(snap) => Ok(snap),
            other => Err(unexpected_reply("Navigation", &other)),
        }
    }

    /// MCP-TOTAL-S7e: a step through the session history; a delta outside
    /// the history bounds is the arm's `Error`.
    fn traverse_history(&self, delta: i32) -> Result<NavigationSnapshot> {
        match self.execute(AutomationCommand::TraverseHistory { delta })? {
            AutomationReply::Navigation(snap) => Ok(snap),
            other => Err(unexpected_reply("Navigation", &other)),
        }
    }

    fn list_tabs(&self) -> Result<Vec<TabInfo>> {
        match self.execute(AutomationCommand::ListTabs)? {
            AutomationReply::Tabs(tabs) => Ok(tabs),
            other => Err(unexpected_reply("Tabs", &other)),
        }
    }

    /// MCP-TOTAL-S4a: emulate the page viewport; `None`/`None` clears it.
    fn set_viewport(&mut self, width: Option<f32>, height: Option<f32>) -> Result<()> {
        self.execute(AutomationCommand::SetViewport { width, height })?;
        Ok(())
    }

    /// MCP-TOTAL-S4b: toggle the OS fullscreen of the live window.
    fn set_fullscreen(&self, enabled: bool) -> Result<()> {
        self.execute(AutomationCommand::SetFullscreen { enabled })?;
        Ok(())
    }

    /// MCP-TOTAL-S4b: bring the live window to the foreground.
    fn focus_window(&self) -> Result<()> {
        self.execute(AutomationCommand::FocusWindow)?;
        Ok(())
    }

    /// MCP-TOTAL-S4b: the live window's rect and state flags.
    fn get_window_rect(&self) -> Result<WindowRect> {
        match self.execute(AutomationCommand::GetWindowRect)? {
            AutomationReply::WindowRect(rect) => Ok(rect),
            other => Err(unexpected_reply("WindowRect", &other)),
        }
    }

    /// MCP-TOTAL-S6: switch the window's input delivery mode.
    fn set_input_mode(&self, mode: InputMode) -> Result<()> {
        self.execute(AutomationCommand::SetInputMode { mode })?;
        Ok(())
    }

    fn switch_tab(&mut self, id: usize) -> Result<()> {
        self.execute(AutomationCommand::SwitchTab(id))?;
        Ok(())
    }

    fn close_tab(&mut self, id: usize) -> Result<()> {
        self.execute(AutomationCommand::CloseTab(id))?;
        Ok(())
    }

    fn click(&mut self, target: &Target) -> Result<()> {
        self.execute(AutomationCommand::Click(target.clone()))?;
        Ok(())
    }

    fn type_text(&mut self, target: &Target, text: &str) -> Result<()> {
        self.execute(AutomationCommand::Type(target.clone(), text.to_owned()))?;
        Ok(())
    }

    fn scroll(&mut self, target: &Target, delta: ScrollDelta) -> Result<()> {
        // MCP-TOTAL-S1e (хвост BUG-338): цель доезжает до окна — arm крутит
        // её ближайший скролл-контейнер, а не страницу.
        self.execute(AutomationCommand::Scroll { delta, target: Some(target.clone()) })?;
        Ok(())
    }

    fn wait(&mut self, cond: WaitCondition, timeout_ms: u64) -> Result<()> {
        // The live window polls the condition once per frame and only replies
        // once it's satisfied or its own deadline passes — give the round-trip
        // itself a little headroom over that deadline.
        let round_trip_timeout = Duration::from_millis(timeout_ms) + Duration::from_secs(2);
        match self.handle.execute(AutomationCommand::Wait(cond, timeout_ms), round_trip_timeout)? {
            AutomationReply::Error(msg) => Err(Error::Other(msg)),
            _ => Ok(()),
        }
    }

    fn eval(&mut self, js: &str) -> Result<String> {
        match self.execute(AutomationCommand::Eval(js.to_owned(), None))? {
            AutomationReply::Eval(json) => Ok(json),
            other => Err(unexpected_reply("Eval", &other)),
        }
    }

    /// BUG-1145: the live window waits `timeout_ms` for its engine thread
    /// (instead of its default) — the round-trip gets the same headroom
    /// `wait` gives its deadline, never less than [`DEFAULT_TIMEOUT`].
    fn eval_with_timeout(&mut self, js: &str, timeout_ms: u64) -> Result<String> {
        let round_trip = (Duration::from_millis(timeout_ms) + Duration::from_secs(2)).max(DEFAULT_TIMEOUT);
        match self.handle.execute(AutomationCommand::Eval(js.to_owned(), Some(timeout_ms)), round_trip)? {
            AutomationReply::Eval(json) => Ok(json),
            AutomationReply::Error(msg) => Err(Error::Other(msg)),
            other => Err(unexpected_reply("Eval", &other)),
        }
    }

    /// MCP-TOTAL-S7f + L-05 (portal.nextera.ru): два захода по умолчанию
    /// оселяют только микротаск-промисы — всё, что оседает на таймере
    /// страницы или сети, опаздывало ко второму заходу и отвечало `{}`
    /// (`sleep(N)` говорил `'done'` для 5–100 мс и 1500 мс, но `{}` для
    /// 200–800 мс на загруженной странице: зазор между заходами плавает
    /// от десятков миллисекунд до секунд). Опрашиваем глобал исхода вместо
    /// одного чтения: чтение → пауза → чтение, до бюджета. Промисы на
    /// микротасках по-прежнему отвечают на первом же чтении (чекпоинт в
    /// конце захода 1); паузы между чтениями — свободное время движка,
    /// которое нужно странице для её таймеров.
    fn eval_await_promise(&mut self, expr: &str) -> Result<AwaitedPromise> {
        let started = Instant::now();
        self.eval(&crate::await_setup_js(expr))
            .map_err(|e| Error::Other(format!("eval: {e}")))?;
        loop {
            let raw = self.eval(crate::AWAIT_READ_JS)
                .map_err(|e| Error::Other(format!("eval: {e}")))?;
            match crate::await_outcome(&raw)? {
                AwaitedPromise::Pending if started.elapsed() < AWAIT_PROMISE_BUDGET => {
                    std::thread::sleep(AWAIT_POLL_INTERVAL);
                }
                outcome => return Ok(outcome),
            }
        }
    }

    fn query(&self, selector: &str) -> Result<Vec<NodeRef>> {
        match self.execute(AutomationCommand::Query(selector.to_owned()))? {
            AutomationReply::Query(nodes) => Ok(nodes),
            other => Err(unexpected_reply("Query", &other)),
        }
    }

    /// MCP-TOTAL-S2c: the subtree-scoped DOM query round-trips through
    /// [`AutomationCommand::QueryScoped`] — Element.querySelectorAll scoping,
    /// the arm resolves `root_selector` and matches `selector` inside it.
    fn query_scoped(&self, root_selector: &str, selector: &str) -> Result<Vec<NodeRef>> {
        match self.execute(AutomationCommand::QueryScoped {
            root_selector: root_selector.to_owned(),
            selector: selector.to_owned(),
        })? {
            AutomationReply::Query(nodes) => Ok(nodes),
            other => Err(unexpected_reply("Query", &other)),
        }
    }

    /// MCP-TOTAL-S2e: the relayout round-trips through
    /// [`AutomationCommand::RelayoutScoped`] — the live window's standard
    /// relayout pass (it always rebuilds the tree from the shared `Document`),
    /// synchronous with the reply; an unmatched selector is the arm's `Error`.
    fn relayout_scoped(&mut self, selector: &str) -> Result<()> {
        match self.execute(AutomationCommand::RelayoutScoped { selector: selector.to_owned() })? {
            AutomationReply::Ack => Ok(()),
            other => Err(unexpected_reply("Relayout", &other)),
        }
    }

    /// MCP-TOTAL-S2e: eval + relayout round-trips through
    /// [`AutomationCommand::EvalScoped`] — the reply arrives after the relayout
    /// (the `Eval` machinery with a relayout slotted in at the reply point), so
    /// the caller's next read already sees the script's geometry; an unmatched
    /// selector is the arm's `Error`.
    fn eval_scoped(&mut self, selector: &str, js: &str) -> Result<String> {
        match self.execute(AutomationCommand::EvalScoped {
            selector: selector.to_owned(),
            code: js.to_owned(),
        })? {
            AutomationReply::Eval(json) => Ok(json),
            other => Err(unexpected_reply("Eval", &other)),
        }
    }

    // ── Ввод, cookies и preload живого окна ─────────────────────────────────

    fn pointer_move(&self, x: f32, y: f32) -> Result<()> {
        self.execute(AutomationCommand::PointerMove { x, y })?;
        Ok(())
    }

    fn pointer_down(&self, x: f32, y: f32) -> Result<()> {
        self.execute(AutomationCommand::PointerDown { x, y })?;
        Ok(())
    }

    fn pointer_up(&self) -> Result<()> {
        self.execute(AutomationCommand::PointerUp)?;
        Ok(())
    }

    fn press_key(&self, key: &str, code: &str, down: bool) -> Result<()> {
        self.execute(AutomationCommand::Key { key: key.to_owned(), code: code.to_owned(), down })?;
        Ok(())
    }

    fn type_focused(&self, text: &str) -> Result<()> {
        self.execute(AutomationCommand::TypeFocused(text.to_owned()))?;
        Ok(())
    }

    /// MCP-TOTAL-S7d: release everything automation holds pressed.
    fn release_actions(&self) -> Result<()> {
        self.execute(AutomationCommand::ReleaseActions)?;
        Ok(())
    }

    /// MCP-TOTAL-S7d: a wheel notch at the point; the shell runs the same
    /// `MouseWheel` handler a real wheel event takes.
    fn wheel(&self, x: f32, y: f32, delta_x: f32, delta_y: f32, modifiers: u8) -> Result<()> {
        self.execute(AutomationCommand::Wheel { x, y, delta_x, delta_y, modifiers })?;
        Ok(())
    }

    fn get_cookies(&self) -> Result<Vec<AutomationCookie>> {
        match self.execute(AutomationCommand::GetCookies)? {
            AutomationReply::Cookies(cookies) => Ok(cookies),
            other => Err(unexpected_reply("Cookies", &other)),
        }
    }

    fn set_cookie(&self, cookie: AutomationCookie) -> Result<()> {
        self.execute(AutomationCommand::SetCookie(cookie))?;
        Ok(())
    }

    fn delete_cookie(&self, domain: &str, path: &str, name: &str) -> Result<()> {
        self.execute(AutomationCommand::DeleteCookie {
            domain: domain.to_owned(),
            path: path.to_owned(),
            name: name.to_owned(),
        })?;
        Ok(())
    }

    fn add_preload_script(&self, id: &str, function_declaration: &str) -> Result<()> {
        self.execute(AutomationCommand::AddPreloadScript {
            id: id.to_owned(),
            function_declaration: function_declaration.to_owned(),
        })?;
        Ok(())
    }

    fn remove_preload_script(&self, id: &str) -> Result<()> {
        self.execute(AutomationCommand::RemovePreloadScript(id.to_owned()))?;
        Ok(())
    }

    /// MCP-TOTAL-S7a: the open JS dialog, read from the shell's UI state (the
    /// dialog blocks the JS thread, so this never round-trips through it).
    fn user_prompt(&self) -> Result<Option<AutomationDialog>> {
        match self.execute(AutomationCommand::UserPrompt)? {
            AutomationReply::UserPrompt(dialog) => Ok(dialog),
            other => Err(unexpected_reply("UserPrompt", &other)),
        }
    }

    /// MCP-TOTAL-S7a: answer the open JS dialog; errors when none is open.
    fn handle_user_prompt(&self, accept: bool, user_text: Option<&str>) -> Result<()> {
        self.execute(AutomationCommand::HandleUserPrompt {
            accept,
            user_text: user_text.map(str::to_owned),
        })?;
        Ok(())
    }

    /// MCP-TOTAL-S7b: fill a file input without the OS dialog; the shell arm
    /// validates the paths and answers `Error` with the reason.
    fn set_files(&self, target: &Target, paths: &[String]) -> Result<()> {
        self.execute(AutomationCommand::SetFiles {
            target: target.clone(),
            paths: paths.to_vec(),
        })?;
        Ok(())
    }

    /// MCP-TOTAL-S7c: the live window's download manager entries; the arm
    /// polls terminal events first, so a just-finished download is not
    /// reported a frame behind.
    fn list_downloads(&self) -> Result<Vec<AutomationDownload>> {
        match self.execute(AutomationCommand::GetDownloads)? {
            AutomationReply::Downloads(entries) => Ok(entries),
            other => Err(unexpected_reply("Downloads", &other)),
        }
    }

    /// MCP-TOTAL-S7c: start a download; the arm answers with the new id.
    fn start_download(&self, url: &str) -> Result<u32> {
        match self.execute(AutomationCommand::StartDownload { url: url.to_owned() })? {
            AutomationReply::DownloadId(id) => Ok(id),
            other => Err(unexpected_reply("DownloadId", &other)),
        }
    }

    /// MCP-TOTAL-S7c: cancel a download by id; an unknown id is an error.
    fn cancel_download(&self, id: u32) -> Result<()> {
        self.execute(AutomationCommand::CancelDownload { id })?;
        Ok(())
    }

    // ── Isolation & Fingerprinting ───────────────────────────────────────────
    // Not wired to the live window (SDC-2 MVP scope): the automation
    // channel carries page-interaction commands only, not per-session
    // isolation controls — honest `Err` (MCP-TOTAL-S1a), live wiring is
    // future work. `fingerprint_profile` stays a static `Standard`: the
    // channel has no query for it.

    fn fingerprint_profile(&self) -> FingerprintProfile {
        FingerprintProfile::Standard
    }

    fn set_fingerprint_profile(&mut self, _profile: FingerprintProfile) -> Result<()> {
        Err(Error::Other("set_fingerprint_profile: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }

    fn user_agent(&self) -> String {
        // BUG-1614: report what pages and the network see, not a Lumen token.
        #[cfg(feature = "v8")]
        {
            lumen_js::current_identity().user_agent
        }
        #[cfg(not(feature = "v8"))]
        {
            lumen_core::chrome_user_agent().to_string()
        }
    }

    /// BUG-295: round-trips to the live window, which threads the override
    /// into both the real HTTP `User-Agent` header (`lumen_network`'s
    /// process-global override) and `navigator.userAgent` (V8 runtime).
    fn set_user_agent(&mut self, ua: &str) -> Result<()> {
        self.execute(AutomationCommand::SetUserAgent(ua.to_owned()))?;
        Ok(())
    }

    /// BUG-295: round-trips to the live window, which flips
    /// `lumen_network`'s process-global offline flag — every fetch path
    /// (navigation, JS `fetch()`/XHR, subresources) fails immediately while
    /// active.
    fn set_offline(&mut self, offline: bool) -> Result<()> {
        self.execute(AutomationCommand::SetOffline(offline))?;
        Ok(())
    }

    /// BUG-295: round-trips to the live window, which sets a global marker
    /// and wraps `Intl.DateTimeFormat` to consult it at construction time
    /// (`v8_runtime::set_global_timezone_override`/`timezone_override_script`).
    fn set_timezone(&mut self, timezone_id: Option<&str>) -> Result<()> {
        self.execute(AutomationCommand::SetTimezone(timezone_id.map(str::to_owned)))?;
        Ok(())
    }

    /// BUG-1014: round-trips to the live window, which records the state
    /// process-globally (survives navigation) and pushes it into the current
    /// page's Permissions shim. `false` = unknown permission name / state.
    fn set_permission(&mut self, name: &str, state: &str) -> Result<bool> {
        match self.execute(AutomationCommand::SetPermission {
            name: name.to_owned(),
            state: state.to_owned(),
        })? {
            AutomationReply::Eval(json) => Ok(json.trim() == "true"),
            other => Err(unexpected_reply("SetPermission", &other)),
        }
    }

    /// BUG-1014: the live window resolves the selector chain against its DOM
    /// and reads role/name from the accessibility tree. `None` = no match.
    fn computed_a11y(&mut self, selectors: &[String]) -> Result<Option<(String, String)>> {
        match self.execute(AutomationCommand::ComputedA11y { selectors: selectors.to_vec() })? {
            AutomationReply::Eval(json) => {
                let v: serde_json::Value = serde_json::from_str(&json).map_err(|e| Error::Other(e.to_string()))?;
                Ok(match (v["role"].as_str(), v["name"].as_str()) {
                    (Some(r), Some(n)) => Some((r.to_owned(), n.to_owned())),
                    _ => None,
                })
            }
            other => Err(unexpected_reply("ComputedA11y", &other)),
        }
    }

    /// BUG-295 remainder: round-trips to the live window, which registers
    /// the rule in `lumen_network`'s process-global intercept registry —
    /// consulted at the same `fetch_with_redirect` chokepoint every fetch
    /// path already funnels through.
    fn add_intercept(&mut self, id: &str, phases: &[String], url_patterns: &[String]) -> Result<()> {
        self.execute(AutomationCommand::AddIntercept {
            id: id.to_owned(),
            phases: phases.to_vec(),
            url_patterns: url_patterns.to_vec(),
        })?;
        Ok(())
    }

    /// BUG-295 remainder: round-trips to the live window, which removes the
    /// rule from `lumen_network`'s process-global intercept registry.
    fn remove_intercept(&mut self, id: &str) -> Result<()> {
        self.execute(AutomationCommand::RemoveIntercept(id.to_owned()))?;
        Ok(())
    }

    /// BUG-295 remainder: round-trips to the live window, which delivers the
    /// decision to `lumen_network`'s paused-request registry — unblocking the
    /// fetch worker thread waiting on it, if any request is still paused
    /// under this id. Overrides are phase-checked field by field (S7g-2/S7g-3):
    /// request fields (`url`/`method`/`body`) apply only to a
    /// `beforeRequestSent` pause, the response field (`status`) only to a
    /// `responseStarted` pause — at `responseStarted` the request is already
    /// on the wire, at `beforeRequestSent` there is no response yet; `headers`
    /// serves both phases. The wrong phase is an honest error here rather
    /// than a silent drop at the network layer. An unknown id still resolves
    /// to `Ok(false)` — the bare-ACK tolerance for defensive resolvers.
    fn resolve_intercepted_request(
        &mut self,
        request_id: &str,
        continue_request: bool,
        overrides: InterceptRequestOverride,
    ) -> Result<bool> {
        let phase = lumen_network::intercept_phase(request_id);
        let has_request_fields = overrides.url.is_some() || overrides.method.is_some() || overrides.body.is_some();
        if has_request_fields && phase.as_deref() == Some("responseStarted") {
            return Err(Error::Other(format!(
                "resolve_intercepted_request: request override fields (url/method/body) apply only to a `beforeRequestSent` pause (request {request_id} is paused at `responseStarted`)",
            )));
        }
        if overrides.status.is_some() && phase.as_deref() == Some("beforeRequestSent") {
            return Err(Error::Other(format!(
                "resolve_intercepted_request: response override field `status` applies only to a `responseStarted` pause (request {request_id} is paused at `beforeRequestSent`)",
            )));
        }
        // HTTP-AUTH-LIVE-2: at an `authRequired` pause overrides mean nothing —
        // the request is already on the wire and its 401 has arrived. Bare
        // `continue_request = true` stays legal (maps to the `default` auth
        // action in the registry); any override field is an honest error.
        if (has_request_fields || overrides.status.is_some() || !overrides.headers.is_empty())
            && phase.as_deref() == Some("authRequired")
        {
            return Err(Error::Other(format!(
                "resolve_intercepted_request: override fields mean nothing at an `authRequired` pause (request {request_id} is already answered by its 401); use resolve_auth_intercept",
            )));
        }
        match self.execute(AutomationCommand::ResolveIntercept {
            request_id: request_id.to_owned(),
            continue_request,
            overrides,
        })? {
            AutomationReply::InterceptResolved(matched) => Ok(matched),
            other => Err(unexpected_reply("InterceptResolved", &other)),
        }
    }

    /// HTTP-AUTH-LIVE-2: round-trips the auth decision to the live window,
    /// which delivers it to `lumen_network::resolve_auth_intercept` —
    /// unblocking the fetch worker thread paused on the 401 challenge. A
    /// pause at a *different known* phase is an honest `Err` (mirrors the
    /// field-level phase checks of
    /// [`resolve_intercepted_request`](BrowserSession::resolve_intercepted_request));
    /// an unknown id still resolves to `Ok(false)` — bare-ACK tolerance.
    fn resolve_auth_intercept(&mut self, request_id: &str, action: AuthAction) -> Result<bool> {
        if let Some(phase) = lumen_network::intercept_phase(request_id)
            && phase != "authRequired"
        {
            return Err(Error::Other(format!(
                "resolve_auth_intercept: request {request_id} is paused at `{phase}`, not `authRequired`",
            )));
        }
        match self.execute(AutomationCommand::ResolveAuthIntercept {
            request_id: request_id.to_owned(),
            action,
        })? {
            AutomationReply::InterceptResolved(matched) => Ok(matched),
            other => Err(unexpected_reply("InterceptResolved", &other)),
        }
    }

    /// BUG-295 remainder: round-trips to the live window, which drains
    /// requests newly paused (since the last poll) from `lumen_network`'s
    /// registry — data for the `network.beforeRequestSent` event a BiDi
    /// connection should deliver.
    fn poll_intercepted_requests(&mut self) -> Result<Vec<InterceptedRequest>> {
        match self.execute(AutomationCommand::PollIntercepts)? {
            AutomationReply::Intercepts(requests) => Ok(requests),
            other => Err(unexpected_reply("Intercepts", &other)),
        }
    }

    fn set_clock(&mut self, _mode: crate::ClockMode) -> Result<()> {
        Err(Error::Other("set_clock: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }

    fn set_rng_seed(&mut self, _seed: Option<u64>) -> Result<()> {
        Err(Error::Other("set_rng_seed: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }

    fn freeze_fingerprint(&mut self, _profile: FingerprintProfile) -> Result<()> {
        Err(Error::Other("freeze_fingerprint: не реализовано для LiveWindowSession (SDC-2 MVP)".into()))
    }
}

fn unexpected_reply(expected: &str, got: &AutomationReply) -> Error {
    Error::Other(format!("live window: expected {expected} reply, got {got:?}"))
}

fn find_a11y_node(node: &A11yNode, query: &AxQuery) -> Option<A11yNode> {
    if matches_query(node, query) {
        return Some(node.clone());
    }
    node.children.iter().find_map(|c| find_a11y_node(c, query))
}

fn find_all_a11y_nodes(node: &A11yNode, query: &AxQuery, out: &mut Vec<A11yNode>) {
    if matches_query(node, query) {
        out.push(node.clone());
    }
    for child in &node.children {
        find_all_a11y_nodes(child, query, out);
    }
}

fn matches_query(node: &A11yNode, query: &AxQuery) -> bool {
    match query {
        AxQuery::Role { role, name } => {
            if !node.role.eq_ignore_ascii_case(role) {
                return false;
            }
            name.as_ref().is_none_or(|n| node.name.to_lowercase().contains(&n.to_lowercase()))
        }
        AxQuery::NameContains(name) => node.name.to_lowercase().contains(&name.to_lowercase()),
    }
}
