//! Секции `install_dom`: консоль, часы, геометрия, скролл, окно, криптография.
//!
//! Вырезано из `V8JsRuntime::install_dom` батчем SPLIT-JS6 без правки тел:
//! секции жили внутри замыкания `self.run(…)` на отступе 4, то есть ровно на
//! отступе тела функции, а единственной правкой стала приставка контекста у
//! площадок `reg!` — см. [`super::reg`].

use super::reg;
#[allow(unused_imports)]
use super::super::*;

/// `console.log`/`warn`/`error` sinks feeding the shell's message buffer.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_console(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    console_messages: Arc<Mutex<Vec<(u8, String)>>>,
) -> JsResult<()> {
    // ── console ──────────────────────────────────────────────────────────────
    {
        let buf_log = Arc::clone(&console_messages);
        reg!(scope, ctx, store, "_lumen_console_log", move |msg: String| {
            eprintln!("[JS] {msg}");
            buf_log.lock().unwrap().push((0, msg));
        });
        let buf_warn = Arc::clone(&console_messages);
        reg!(scope, ctx, store, "_lumen_console_warn", move |msg: String| {
            eprintln!("[JS warn] {msg}");
            buf_warn.lock().unwrap().push((1, msg));
        });
        let buf_err = Arc::clone(&console_messages);
        reg!(scope, ctx, store, "_lumen_console_error", move |msg: String| {
            eprintln!("[JS error] {msg}");
            buf_err.lock().unwrap().push((2, msg));
        });
    }
    Ok(())
}

/// `_lumen_cookie_banner_closed()` — the cookie-banner shim reports one closed
/// banner (PRISM-8); the shell drains the total into the settings counter.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_cookie_banner_counter(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    closed: Arc<AtomicU64>,
) -> JsResult<()> {
    reg!(scope, ctx, store, "_lumen_cookie_banner_closed", move || {
        closed.fetch_add(1, Ordering::Relaxed);
    });
    Ok(())
}

/// `window.print()` — queues a print-preview request for the shell (W-2).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_print(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    print_requests: Arc<Mutex<Vec<crate::dom::PrintRequest>>>,
) -> JsResult<()> {
    // ── window.print() (W-2) ──────────────────────────────────────────────────
    {
        let pr = Arc::clone(&print_requests);
        reg!(scope, ctx, store, "_lumen_print_dialog", move || {
            eprintln!("[window.print()] Opening print preview dialog");
            pr.lock().unwrap().push(PrintRequest::default());
        });
    }
    Ok(())
}

/// `alert`/`confirm`/`prompt`/`beforeunload`: блокирующий модальный диалог
/// (UX-DIALOGS). Ответ — строка: `"1"` + текст при согласии, `"0"` при отказе.
pub(crate) fn install_dialogs(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
) -> JsResult<()> {
    reg!(scope, ctx, store, "_lumen_dialog", |kind: String, message: String, default_value: String, origin: String| -> String {
        let kind = match kind.as_str() {
            "confirm" => crate::dialog::DialogKind::Confirm,
            "prompt" => crate::dialog::DialogKind::Prompt,
            "beforeunload" => crate::dialog::DialogKind::BeforeUnload,
            _ => crate::dialog::DialogKind::Alert,
        };
        let reply = crate::dialog::request(kind, &message, &default_value, &origin);
        if reply.accepted { format!("1{}", reply.text) } else { "0".to_owned() }
    });
    Ok(())
}

/// `<dialog>` focus/blur requests (HTML LS §6.6.3).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_dialog_focus(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    pending_focus_requests: Arc<Mutex<Vec<Option<u32>>>>,
    focused_nid: Arc<Mutex<Option<u32>>>,
) -> JsResult<()> {
    // ── dialog focus management (HTML LS §6.6.3) ─────────────────────────────
    // `showModal()` calls `_lumen_request_focus(nid)` to focus the first autofocus
    // element (or the dialog itself).  `close()` calls `_lumen_request_focus(prev)`
    // to restore focus to the element that was active before the dialog opened.
    // The shell drains these via `take_focus_requests()` after each JS pump.
    // BUG-560: `focused_nid` is updated in the same call, synchronously — it is
    // the engine thread's own same-tick view of focus, read by selector matching
    // and the same-tick style flush so `:focus`/`:focus-within` do not have to
    // wait for the shell's next pump to apply `pending_focus_requests`.
    {
        let pfr = Arc::clone(&pending_focus_requests);
        let fnid = Arc::clone(&focused_nid);
        reg!(scope, ctx, store, "_lumen_request_focus", move |nid: u32| {
            pfr.lock().unwrap().push(Some(nid));
            *fnid.lock().unwrap() = Some(nid);
        });
        let pfr2 = Arc::clone(&pending_focus_requests);
        let fnid2 = Arc::clone(&focused_nid);
        reg!(scope, ctx, store, "_lumen_request_blur", move || {
            pfr2.lock().unwrap().push(None);
            *fnid2.lock().unwrap() = None;
        });
    }
    Ok(())
}

/// `_lumen_request_picker(nid)` — UA-picker requests from
/// `HTMLSelectElement.showPicker()` and the picker-capable input types.
/// Queued like the dialog focus requests; the shell drains them in
/// `about_to_wait` and opens the matching native picker (select dropdown,
/// color/date picker, file picker), which is also what flips `:open`.
pub(crate) fn install_picker_requests(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    pending_picker_requests: Arc<Mutex<Vec<u32>>>,
) -> JsResult<()> {
    reg!(scope, ctx, store, "_lumen_request_picker", move |nid: u32| {
        pending_picker_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(nid);
    });
    Ok(())
}

/// `performance.now()` / `Date.now()` clock source, deterministic mode included.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_performance_now(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    deterministic_seed: Option<u64>,
    monotonic_clock: bool,
    deterministic_clock_ms: Arc<AtomicU64>,
) -> JsResult<()> {
    // ── performance.now() — high-resolution timestamp ────────────────────────
    // Returns milliseconds since Unix epoch as f64; JS shim subtracts
    // the time-origin captured at install_dom_api time to give DOMHighResTimeStamp.
    // In deterministic mode (8F) always returns 0 so Date.now()/performance.now()
    // are frozen at the epoch, making rendering output independent of wall-clock
    // time — unless DEVX-16's `--monotonic-clock` is set, in which case each
    // call advances `deterministic_clock_ms` by 1 ms instead of staying at 0.
    let det_time = deterministic_seed.is_some();
    reg!(scope, ctx, store, "_lumen_now_ms", move || -> f64 {
        if det_time {
            if monotonic_clock {
                deterministic_clock_ms.fetch_add(1, Ordering::Relaxed) as f64
            } else {
                // Замороженные часы стоят на 0, пока headless-снимок не сдвинет их
                // `advance_deterministic_clock` (WPT-RUN-15, ожидание `reftest-wait`).
                deterministic_clock_ms.load(Ordering::Relaxed) as f64
            }
        } else {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64() * 1000.0)
                .unwrap_or(0.0)
        }
    });
    Ok(())
}

/// Milliseconds an activation-triggering input event stays "active" for HTML
/// LS §6.4 transient activation, before `navigator.userActivation.isActive`
/// decays back to `false` on its own (mirrors Chromium/Firefox's 5 s window —
/// the spec deliberately leaves the exact duration to the user agent).
const ACTIVATION_WINDOW_MS: u64 = 5000;

/// Reads the same clock `install_performance_now`'s `_lumen_now_ms` uses,
/// without advancing `deterministic_clock_ms` — that counter is
/// `_lumen_now_ms`'s own tick under `--monotonic-clock`, and peeking it here
/// too would silently double-advance `performance.now()` on every activating
/// input event.
fn activation_now_ms(deterministic: bool, deterministic_clock_ms: &AtomicU64) -> u64 {
    if deterministic {
        deterministic_clock_ms.load(Ordering::Relaxed)
    } else {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

/// HTML LS §6.4 transient activation backing `navigator.userActivation`
/// (GAP-USERACT, BUG-751). `_lumen_mark_user_activation` is called from the
/// shim's trusted-input dispatch helpers (`_lumen_dispatch_bubble`'s 'click'
/// branch, `_lumen_dispatch_mouse_event`, `_lumen_dispatch_pointer_event`,
/// `_lumen_dispatch_key_event` in `web_api_shim_mid.js`) — never from a
/// page-authored `dispatchEvent()`, per `crates/shell/src/input/mod.rs`'s
/// isTrusted=true guarantee for real input. `_lumen_consume_user_activation`
/// is the "consume user activation" algorithm the File System Access, Window
/// Management, Local Font Access and Screen Capture gates each call once
/// their check passes.
///
/// Deterministic-mode caveat: with `--deterministic` and no
/// `--monotonic-clock`, the clock is frozen, so a single mark keeps
/// `isActive` `true` until an explicit consume — the automation-friendly
/// behaviour BUG-751 asked for, not a bug in this implementation.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]
pub(crate) fn install_user_activation(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    deterministic_seed: Option<u64>,
    deterministic_clock_ms: Arc<AtomicU64>,
    activation_last_ms: Arc<AtomicU64>,
    activation_ever: Arc<AtomicBool>,
    activation_consumed: Arc<AtomicBool>,
) -> JsResult<()> {
    let det = deterministic_seed.is_some();
    {
        let clock = Arc::clone(&deterministic_clock_ms);
        let last = Arc::clone(&activation_last_ms);
        let ever = Arc::clone(&activation_ever);
        let consumed = Arc::clone(&activation_consumed);
        reg!(scope, ctx, store, "_lumen_mark_user_activation", move || {
            last.store(activation_now_ms(det, &clock), Ordering::Relaxed);
            ever.store(true, Ordering::Relaxed);
            consumed.store(false, Ordering::Relaxed);
        });
    }
    // UX-FOCUS-ARBITER: `true` while the address bar holds the keyboard — the
    // `autofocus` flush and a script's `element.focus()` read it and stay put.
    reg!(scope, ctx, store, "_lumen_chrome_owns_keyboard", || -> bool {
        crate::chrome_input::chrome_owns_keyboard()
    });
    {
        let consumed = Arc::clone(&activation_consumed);
        reg!(scope, ctx, store, "_lumen_consume_user_activation", move || {
            consumed.store(true, Ordering::Relaxed);
        });
    }
    {
        let clock = Arc::clone(&deterministic_clock_ms);
        let last = Arc::clone(&activation_last_ms);
        let ever = Arc::clone(&activation_ever);
        let consumed = Arc::clone(&activation_consumed);
        reg!(scope, ctx, store, "_lumen_user_activation_is_active", move || -> bool {
            if !ever.load(Ordering::Relaxed) || consumed.load(Ordering::Relaxed) {
                return false;
            }
            let now = activation_now_ms(det, &clock);
            now.saturating_sub(last.load(Ordering::Relaxed)) < ACTIVATION_WINDOW_MS
        });
    }
    {
        let ever = Arc::clone(&activation_ever);
        reg!(scope, ctx, store, "_lumen_user_activation_has_been_active", move || -> bool {
            ever.load(Ordering::Relaxed)
        });
    }
    Ok(())
}

/// Timer and `requestAnimationFrame` wakeup notifications for the shell.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_timer_wakeup(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    timer_wakeup: Arc<Mutex<Option<f64>>>,
    raf_pending: Arc<AtomicBool>,
) -> JsResult<()> {
    // ── timer wakeup notification ─────────────────────────────────────────────
    // Called by _lumen_tick_timers / setTimeout / setInterval JS shims when a
    // timer is scheduled. Stores the earliest pending deadline (Unix epoch ms)
    // so the shell event loop can set ControlFlow::WaitUntil accordingly.
    {
        let tw = Arc::clone(&timer_wakeup);
        reg!(scope, ctx, store, "_lumen_request_wakeup", move |deadline_ms: f64| {
            let mut lock = tw.lock().unwrap();
            match *lock {
                None => *lock = Some(deadline_ms),
                Some(prev) if deadline_ms < prev => *lock = Some(deadline_ms),
                _ => {}
            }
        });
    }

    // Called by requestAnimationFrame when a callback is queued.
    // Shell reads this after each rendering step to decide whether to request
    // the next redraw for JS animation loops.
    {
        let raf = Arc::clone(&raf_pending);
        reg!(scope, ctx, store, "_lumen_mark_raf_pending", move || {
            raf.store(true, Ordering::Relaxed);
        });
    }
    Ok(())
}

/// Element box geometry backing `getBoundingClientRect` and the observers.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]  // GAP-VVPORT: +zoom_factor
pub(crate) fn install_element_geometry(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    layout_rects: Arc<Mutex<HashMap<u32, [f32; 4]>>>,
    client_rects: Arc<Mutex<HashMap<u32, Vec<[f32; 4]>>>>,
    viewport_size: Arc<Mutex<[f32; 2]>>,
    zoom_factor: Arc<Mutex<f32>>,
    meta_viewport_scale: Arc<Mutex<f32>>,
    flush: FlushHandles,
) -> JsResult<()> {
    // ── element geometry (for getBoundingClientRect / ResizeObserver / IntersectionObserver) ──
    // Returns [x, y, width, height] for the given NodeId in viewport-relative CSS px,
    // or undefined if the node has no layout box (display:none, not laid out yet, etc.).
    // CSSOM-4/BUG-493: force a synchronous style+layout flush first, so a
    // node mutated/created earlier in this same script turn reports its
    // up-to-date rect instead of a stale/absent snapshot.
    {
        let lr = Arc::clone(&layout_rects);
        let flush_bcr = flush.clone();
        reg!(scope, ctx, store, "_lumen_get_bounding_rect", move |nid: u32| -> Option<Vec<f64>> {
            flush_bcr.maybe_flush();
            let guard = lr.lock().unwrap();
            let r = guard.get(&nid).copied();
            if std::env::var_os("LUMEN_BCR_DEBUG").is_some() {
                eprintln!("[bcr-lookup] nid={nid} -> {r:?}");
            }
            if r.is_none() && std::env::var_os("LUMEN_BCR_DEBUG").is_some() {
                let idx = nid & 0xFF_FFFF;
                eprintln!(
                    "[bcr-miss] nid={nid} idx={idx} idx_hit={:?} len={}",
                    guard.get(&idx).map(|r| [r[0], r[1], r[2], r[3]]),
                    guard.len()
                );
            }
            r.map(|r| vec![f64::from(r[0]), f64::from(r[1]), f64::from(r[2]), f64::from(r[3])])
        });
    }

    // How far the scrolling of ancestor scroll containers has moved `nid` away from the document
    // position `_lumen_get_bounding_rect` answers with: `[dx, dy, anchor_dx, anchor_dy]`, the
    // second pair being only the share that comes from the scroll containers of the anchor `nid` is
    // positioned against (CSS Anchor Positioning L1 §4.3) — the part `offsetLeft`/`offsetTop` keep.
    // The document element is the viewport, whose scrolling is not applied (BUG-1166).
    {
        let flush_shift = flush.clone();
        reg!(scope, ctx, store, "_lumen_get_scroll_shift", move |nid: u32| -> Vec<f64> {
            flush_shift.maybe_flush();
            // Lock order of the flush itself: document first, scroll states after.
            let doc = flush_shift.doc.lock().unwrap();
            let ss = flush_shift.scroll_states.lock().unwrap();
            if ss.values().all(|s| s[0] == 0.0 && s[1] == 0.0) {
                return vec![0.0; 4];
            }
            let offset = |raw: u32| ss.get(&raw).map_or((0.0, 0.0), |s| (f64::from(s[0]), f64::from(s[1])));
            let (mut ax, mut ay) = (0.0, 0.0);
            let key = NodeId::from_raw(nid).index() as u32;
            if let Some(list) = flush_shift.anchor_scrollers.lock().unwrap().get(&key) {
                for &(raw, follow_x, follow_y) in list {
                    let (x, y) = offset(raw);
                    ax += if follow_x { x } else { 0.0 };
                    ay += if follow_y { y } else { 0.0 };
                }
            }
            let (mut dx, mut dy) = (ax, ay);
            let parent = |n: NodeId| doc.try_get(n).and_then(|node| node.parent);
            let mut cur = NodeId::from_raw(nid);
            // Stops below the document element: its scrolling is the page's, not an ancestor's.
            while let Some(par) = parent(cur) {
                if parent(par).and_then(parent).is_none() {
                    break;
                }
                let (x, y) = offset(par.raw());
                dx += x;
                dy += y;
                cur = par;
            }
            vec![dx, dy, ax, ay]
        });
    }

    // BUG-1468: the stuck shift of a `position: sticky` box inside a scroll container —
    // `[cdx, cdy]` in CSS px to add on top of `_lumen_get_scroll_shift` so
    // `getBoundingClientRect` reports the box where it actually sticks, not where
    // normal flow left it. The static geometry (insets + scrollport + nearest
    // container) comes from the flush; the current scroll is read from
    // `scroll_states` (published by both relayout and scroll paths), so this stays
    // correct without a relayout on every scroll. `[0, 0]` for a non-sticky box or
    // a page-level sticky (its stuck shift depends on the page scroll — BUG-1166).
    {
        let flush_sticky = flush.clone();
        reg!(scope, ctx, store, "_lumen_get_sticky_shift", move |nid: u32| -> Vec<f64> {
            flush_sticky.maybe_flush();
            let g = flush_sticky.sticky_geoms.lock().unwrap().get(&nid).copied();
            let Some(g) = g else { return vec![0.0, 0.0] };
            let flow = flush_sticky.layout_rects.lock().unwrap().get(&nid).copied();
            let Some(flow) = flow else { return vec![0.0, 0.0] };
            let (sx, sy) = flush_sticky
                .scroll_states
                .lock()
                .unwrap()
                .get(&g.container)
                .map_or((0.0, 0.0), |s| (s[0], s[1]));
            let [cdx, cdy] = g.correction(flow, sx, sy);
            vec![f64::from(cdx), f64::from(cdy)]
        });
    }

    // GAP-HLHITTEST: which character of which text node is laid out under a
    // viewport point — flat `[nid, utf16Offset, nid, utf16Offset, …]`,
    // usually zero or one pair. Backs `CSS.highlights.highlightsFromPoint()`.
    // The first call opts the page into collecting the per-text-node table on
    // every later flush (see `FlushHandles::text_frags_needed`).
    {
        let table = Arc::clone(&flush.text_frag_rects);
        let needed = Arc::clone(&flush.text_frags_needed);
        let flush_tp = flush.clone();
        reg!(scope, ctx, store, "_lumen_text_at_point", move |x: f64, y: f64| -> Vec<u32> {
            needed.store(true, Ordering::Relaxed);
            flush_tp.maybe_flush();
            let t = table.lock().unwrap();
            lumen_layout::text_hits_at_point(&t, x as f32, y as f32)
                .into_iter()
                .flat_map(|(nid, off)| [nid, off])
                .collect()
        });
    }

    // BUG-1558: the laid-out fragments of one text node — flat `[x, y, w, h, utf16Start, utf16End,
    // …]` per fragment, in line order — backing `Range.getClientRects()` (CSSOM View §«Range»: a
    // rect per line for the selected part of every Text node). Same opt-in table as above.
    {
        let table = Arc::clone(&flush.text_frag_rects);
        let needed = Arc::clone(&flush.text_frags_needed);
        let flush_tf = flush.clone();
        reg!(scope, ctx, store, "_lumen_text_frag_rects", move |nid: u32| -> Vec<f64> {
            needed.store(true, Ordering::Relaxed);
            flush_tf.maybe_flush();
            let t = table.lock().unwrap();
            t.get(&nid)
                .map(|frags| {
                    frags
                        .iter()
                        .flat_map(|f| {
                            let [x, y, w, h] = f.rect;
                            [x, y, w, h, f.start as f32, f.end as f32].map(f64::from)
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
    }

    // CSSOM-11: border box and edge widths of a pseudo-element box, backing `CSSPseudoElement`'s
    // geometry — `[x, y, w, h, border t/r/b/l, padding t/r/b/l, margin t/r/b/l]`, or `undefined`
    // when the pseudo-element owns no box (not generated, `display: none`, or inline — see
    // `lumen_layout::collect_pseudo_rects`). The first call opts the page into collecting the
    // table on every later flush (`FlushHandles::pseudo_rects_needed`).
    {
        let table = Arc::clone(&flush.pseudo_rects);
        let needed = Arc::clone(&flush.pseudo_rects_needed);
        let flush_pg = flush.clone();
        reg!(scope, ctx, store, "_lumen_get_pseudo_geometry", move |nid: u32, name: String| -> Option<Vec<f64>> {
            needed.store(true, Ordering::Relaxed);
            flush_pg.maybe_flush();
            table.lock().unwrap().get(&(nid, name)).map(|g| g.iter().map(|v| f64::from(*v)).collect())
        });
    }

    // BUG-1007: per-fragment rects backing `Element.prototype.getClientRects()`/
    // `getBoxQuads()` — one `[x, y, width, height]` per CSS fragment (visual
    // line, for a multi-line plain inline element) instead of the single
    // union `_lumen_get_bounding_rect` above answers with. Returns `[]` for a
    // node with no layout box, same convention `_lumen_elements_from_point`
    // uses rather than `undefined`, since the JS caller always wraps the
    // result in a `DOMRectList`/quad array regardless of length.
    {
        let cr = Arc::clone(&client_rects);
        reg!(scope, ctx, store, "_lumen_get_client_rects", move |nid: u32| -> JsValue {
            flush.maybe_flush();
            let rects = cr.lock().unwrap();
            let list = rects.get(&nid).map(Vec::as_slice).unwrap_or(&[]);
            JsValue::Array(
                list.iter()
                    .map(|r| {
                        JsValue::Array(vec![
                            JsValue::Number(f64::from(r[0])),
                            JsValue::Number(f64::from(r[1])),
                            JsValue::Number(f64::from(r[2])),
                            JsValue::Number(f64::from(r[3])),
                        ])
                    })
                    .collect(),
            )
        });
    }

    // Returns [width, height] of the current viewport in CSS px.
    {
        let vs = Arc::clone(&viewport_size);
        reg!(scope, ctx, store, "_lumen_get_viewport_size", move || -> Vec<f64> {
            let s = *vs.lock().unwrap();
            vec![f64::from(s[0]), f64::from(s[1])]
        });
    }

    // Current page zoom factor (Ctrl+=/Ctrl+-/Ctrl+0). GAP-VVPORT срез 3: no
    // longer backs `visualViewport.scale` (see `_lumen_get_meta_viewport_scale`
    // below) — kept as a native for any future consumer that wants the raw
    // page-zoom ratio itself.
    {
        let zf = Arc::clone(&zoom_factor);
        reg!(scope, ctx, store, "_lumen_get_zoom_factor", move || -> f64 {
            f64::from(*zf.lock().unwrap())
        });
    }

    // `<meta name=viewport initial-scale>` of the current document (GAP-VVPORT
    // срез 3), backing `visualViewport.scale`/`width`/`height` — the ratio
    // between the layout viewport (`_lumen_get_viewport_size`) and the visual
    // viewport.
    {
        let mvs = Arc::clone(&meta_viewport_scale);
        reg!(scope, ctx, store, "_lumen_get_meta_viewport_scale", move || -> f64 {
            f64::from(*mvs.lock().unwrap())
        });
    }
    Ok(())
}

/// Point-to-node hit testing backing `document.elementFromPoint`/
/// `elementsFromPoint` (CSSOM View §3, BUG-464/BUG-477).
///
/// Reuses `lumen_paint::hit_test`/`hit_test_all` — the same stacking-aware
/// algorithm (z-index groups, transform inversion, `pointer-events`/`display`
/// filtering) that already backs click/cursor dispatch in the shell — against
/// a `LayoutBox` snapshot pushed alongside `layout_rects`, so a result agrees
/// with whatever `getBoundingClientRect` already reports for the same point.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_point_hit_test(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    hit_test_tree: Arc<Mutex<Option<Arc<lumen_layout::LayoutBox>>>>,
    flush: FlushHandles,
) -> JsResult<()> {
    // BUG-1202: flush first (as `getClientRects` does), then hit-test the flush's own tree when it
    // is newer than the embedder-pushed snapshot — a node inserted this tick must be found.
    {
        let tree = Arc::clone(&hit_test_tree);
        let flush = flush.clone();
        reg!(scope, ctx, store, "_lumen_element_from_point", move |x: f64, y: f64| -> Vec<u32> {
            flush.maybe_flush();
            let p = lumen_core::geom::Point::new(x as f32, y as f32);
            let hit = if flush.hit_tree_stale.load(Ordering::Relaxed)
                && let Some(b) = flush.incr_basis.lock().unwrap().as_ref()
            {
                lumen_paint::hit_test(p, &b.layout)
            } else {
                let Some(root) = tree.lock().unwrap().clone() else { return Vec::new(); };
                lumen_paint::hit_test(p, &root)
            };
            hit.iter().flat_map(hit_ids).collect()
        });
    }
    {
        let tree = Arc::clone(&hit_test_tree);
        let flush = flush.clone();
        reg!(scope, ctx, store, "_lumen_elements_from_point", move |x: f64, y: f64| -> Vec<u32> {
            flush.maybe_flush();
            let p = lumen_core::geom::Point::new(x as f32, y as f32);
            let hits = if flush.hit_tree_stale.load(Ordering::Relaxed)
                && let Some(b) = flush.incr_basis.lock().unwrap().as_ref()
            {
                lumen_paint::hit_test_all(p, &b.layout)
            } else {
                let Some(root) = tree.lock().unwrap().clone() else { return Vec::new(); };
                lumen_paint::hit_test_all(p, &root)
            };
            let mut seen = std::collections::HashSet::new();
            hits.iter().flat_map(hit_ids).filter(|idx| seen.insert(*idx)).collect()
        });
    }
    // Shell-side click dispatch asks the same question the two natives above
    // answer for JS, but needs the `HitTestResult` identity fields
    // (`node`/`source_node`/`inline_source`) back on the UI thread: the embedder's
    // committed layout can lag a same-tick flush by a scroll or a style write,
    // and a synthetic click dispatched against it lands on the wrong element
    // (WPT `focus-visible-018-2`). Returns `[node, source, inline]` as raw
    // `NodeId`s (`-1` when the point hits nothing); the caller rebuilds a
    // `HitTestResult` whose geometry fields it does not consume.
    {
        let tree = Arc::clone(&hit_test_tree);
        reg!(scope, ctx, store, "_lumen_hit_test_at_point", move |x: f64, y: f64| -> Vec<f64> {
            flush.maybe_flush();
            let p = lumen_core::geom::Point::new(x as f32, y as f32);
            let hit = if flush.hit_tree_stale.load(Ordering::Relaxed)
                && let Some(b) = flush.incr_basis.lock().unwrap().as_ref()
            {
                lumen_paint::hit_test(p, &b.layout)
            } else {
                let Some(root) = tree.lock().unwrap().clone() else { return Vec::new(); };
                lumen_paint::hit_test(p, &root)
            };
            match hit {
                Some(h) => {
                    // Элементы 4–5 — псевдоэлементный hit (CSS Overflow L5
                    // scroll-маркеры/кнопки): вид `PseudoKind` как u8 и
                    // `origin.node` (target/владелец), оба -1 для обычных
                    // элементов. Нужны shell-активации `::scroll-marker` —
                    // DOM-узла у псевдоэлемента нет.
                    let (pk, po) = match h.pseudo {
                        Some(p) => (p.kind as u8 as f64, f64::from(p.origin.raw())),
                        None => (-1.0, -1.0),
                    };
                    vec![
                        f64::from(h.node.raw()),
                        f64::from(h.source_node.raw()),
                        h.inline_source.map_or(-1.0, |n| f64::from(n.raw())),
                        pk,
                        po,
                    ]
                }
                None => Vec::new(),
            }
        });
    }
    Ok(())
}

/// Marks a source id in the `_lumen_element(s)_from_point` result as an inline fragment's
/// source (to be expanded by the shim) rather than a box's own node.
const INLINE_SRC_FLAG: u32 = 1 << 31;

/// Node ids one hit contributes to `elementFromPoint`/`elementsFromPoint`: the inline fragment's
/// source node (text node or inline element under the point) first, then the box's own node. The
/// shim expands the first into the inline-element chain up to the second (CSSOM View §3 — `<a>`,
/// `<span>` are hit, not just their block container; BUG-1557).
fn hit_ids(r: &lumen_paint::HitTestResult) -> Vec<u32> {
    // Псевдо-бокс (`::scroll-button()`/`::scroll-marker`) не имеет DOM-узла:
    // elementFromPoint/element(s)FromPoint отвечают originating-элементом
    // (`PseudoHit.origin`), тем же, кому адресован клик по нему.
    if let Some(p) = r.pseudo {
        return vec![p.origin.raw()];
    }
    r.inline_source
        .filter(|s| *s != r.node)
        .map(|s| s.raw() | INLINE_SRC_FLAG)
        .into_iter()
        .chain([r.node.raw()])
        .collect()
}

/// `window.matchMedia` evaluation (CSS Media Queries L4 §4.2).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_match_media(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
) -> JsResult<()> {
    // ── window.matchMedia (CSS Media Queries L4 §4.2) ────────────────────────
    // Parses `query` as a media query and evaluates it against an ad-hoc
    // MediaContext built from the supplied viewport size + user-preference
    // flags (dark, reduced-motion, forced-colors) + device pixel ratio. Pure function — no captures: parse_media_query and MediaQuery::matches
    // are stateless. Returns `true` when the query currently matches.
    reg!(scope, ctx, store, 
        "_lumen_match_media",
        |query: String, w: f64, h: f64, dark: bool, reduced_motion: bool, forced_colors: bool, dpr: f64, device: Vec<f64>| -> bool {
            let mq = lumen_css_parser::parse_media_query(&query);
            let device_w = device.first().copied().unwrap_or(0.0);
            let device_h = device.get(1).copied().unwrap_or(0.0);
            let ctx = lumen_css_parser::MediaContext {
                media_type: "screen".to_owned(),
                width: w as f32,
                height: h as f32,
                device_width: if device_w.is_finite() && device_w > 0.0 { device_w as f32 } else { 0.0 },
                device_height: if device_h.is_finite() && device_h > 0.0 { device_h as f32 } else { 0.0 },
                prefers_dark: dark,
                prefers_reduced_motion: reduced_motion,
                forced_colors,
                resolution_dppx: if dpr.is_finite() && dpr > 0.0 { dpr as f32 } else { 1.0 },
                ..Default::default()
            };
            mq.matches(&ctx)
        }
    );
    // Media Queries L4 §Serializing a media query list — `MediaQueryList.media`
    // must report the canonical form (whitespace collapsed, invalid clauses
    // replaced with `not all`), not an echo of the constructor argument
    // (BUG-526). Re-parses the query; cheap (query strings are tiny and this
    // only runs once per `matchMedia()` call / listener registration).
    reg!(scope, ctx, store,
        "_lumen_serialize_media_query",
        |query: String| -> String {
            lumen_css_parser::parse_media_query(&query).serialize()
        }
    );
    Ok(())
}

/// `true` when `value` contains an `env(...)` call whose parens hold nothing
/// but whitespace (`env()`, `env(   )`) — syntactically invalid per CSS
/// Environment Variables L1 (`env() = env( <custom-ident> , ... )`, the name
/// is mandatory). Case-insensitive to match `ENV(` per CSS Syntax's function
/// token rules. Plain substring scan, not a real parse: good enough to reject
/// the one malformed shape `CSS.supports()` is spec-required to reject
/// (BUG-514) without pulling in
/// `lumen_layout::style::substitute`'s `pub(crate)` balanced-paren scanner.
fn value_has_empty_env_call(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel_pos) = lower[search_from..].find("env(") {
        let after_paren = search_from + rel_pos + "env(".len();
        if value[after_paren..].trim_start().starts_with(')') {
            return true;
        }
        search_from = after_paren;
    }
    false
}

/// `CSS.supports()` backing — and, sharing the region, the lazy-image load queue.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_css_supports_and_lazy_images(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    lazy_img_requests: Arc<Mutex<Vec<(u32, String)>>>,
) -> JsResult<()> {
    // ── CSS.supports() backing (CSS Conditional Rules L3 §6) ──────────────────
    // Two-argument form: CSS.supports(property, value) → check property name.
    // Intentionally ignores value in Phase 0 (property-name check is sufficient
    // for the feature-detection patterns real sites use). CSS Variables L1 §2:
    // a custom property (`--x`) accepts any token sequence as its value, so
    // once a UA implements custom properties at all it must always answer
    // supported for one — same wildcard rule BUG-501 already applied to the
    // one-argument `SupportsCondition::evaluate` path (BUG-502 gap 1: this
    // two-argument path never got it, so `CSS.supports('--my-angle', …)`
    // stayed `false` for every registered custom property).
    //
    // One narrow exception to "value is ignored" (BUG-514): `env()` (CSS
    // Environment Variables L1) requires a `<custom-ident>` name argument —
    // `env()` with nothing inside its parens is syntactically invalid, so
    // `CSS.supports('background', 'env()')` must answer `false` even though
    // `background` itself is supported. `env(name)`/`env(name, fallback)` —
    // any non-empty content before the closing paren — stay `true`.
    reg!(scope, ctx, store,
        "_lumen_css_supports_prop",
        |prop: String, value: String| -> bool {
            if prop.starts_with("--") {
                return true;
            }
            if value_has_empty_env_call(&value) {
                return false;
            }
            // Compat Standard §3: невалидный `-webkit-linear/radial-gradient()`
            // (отрицательные радиусы, пропущенная запятая) — не поддерживается.
            if !lumen_layout::style::webkit_gradient_value_valid(&value) {
                return false;
            }
            // border-image*: значение разбирается движком (отрицательный slice, лишний
            // `fill`, три слова в `repeat` — не поддержаны). CSS-wide ключевые слова и `var()`
            // валидны всегда.
            let lower = prop.to_ascii_lowercase();
            if lower.starts_with("border-image") {
                let v = value.trim().to_ascii_lowercase();
                let wide = matches!(v.as_str(), "inherit" | "initial" | "unset" | "revert" | "revert-layer");
                if !wide
                    && !v.contains("var(")
                    && lumen_layout::style::canonical_specified_background(&lower, &value).is_none()
                {
                    return false;
                }
            }
            lumen_css_parser::SUPPORTED_PROPERTIES
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&prop))
        }
    );
    // One-argument form: CSS.supports(conditionText) → parse + evaluate.
    // CSSOM `supports(conditionText)`: if conditionText parses/evaluates as
    // a <supports-condition> directly, use that; otherwise retry with
    // conditionText wrapped in parens — the common `CSS.supports('prop:value')`
    // idiom is a bare <declaration>, not itself a valid <supports-condition>
    // (BUG-501 gap 1).
    reg!(scope, ctx, store,
        "_lumen_css_supports_cond",
        |condition: String| -> bool {
            let direct = lumen_css_parser::parse_supports_condition(&condition)
                .evaluate(lumen_css_parser::SUPPORTED_PROPERTIES);
            if direct {
                return true;
            }
            lumen_css_parser::parse_supports_condition(&format!("({condition})"))
                .evaluate(lumen_css_parser::SUPPORTED_PROPERTIES)
        }
    );

    // `env()`/`var()` grammar check for inline-`style` values (BUG-514): a value with
    // `var()`/`env()` bypasses the per-property canonicalizers (its grammar is
    // checked only after substitution), but a malformed `env()` call itself
    // (`env(10px)`, `var(--x ())`) is a parse-time error. Same validator the
    // cascade uses, so the two cannot disagree.
    reg!(scope, ctx, store,
        "_lumen_css_env_well_formed",
        |value: String| -> bool {
            lumen_layout::style::env_calls_well_formed(&value)
        }
    );

    // Canonical `<color>` serialization for inline-`style` color properties
    // (CSSOM §6.7.3, BUG-465) — used by `_lumen_make_style`'s `setProperty` in
    // web_api_shim_mid.js to validate+canonicalize `el.style['color'] = …`
    // and friends. Returns `None` for a syntactically invalid `<color>`, so
    // the shim can reject the assignment instead of storing it verbatim.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_color",
        |value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_color(&value)
        }
    );

    // A `<color>` the Web Animations shim cannot parse itself (named colours, `hsl()`, `oklch()`,
    // ...) as `rgb()`/`rgba()` text, so shadow and border colours interpolate (BUG-1305).
    // `None` = not a plain colour (`currentcolor`, a system colour, junk).
    reg!(scope, ctx, store,
        "_lumen_css_color_rgba",
        |value: String| -> Option<String> {
            let c = lumen_layout::parse_color(&value)?;
            Some(if c.a == 255 {
                format!("rgb({},{},{})", c.r, c.g, c.b)
            } else {
                format!("rgba({},{},{},{:.4})", c.r, c.g, c.b, f32::from(c.a) / 255.0)
            })
        }
    );

    // CSS Gap Decorations L1 §4.7 — interpolation of `*-rule-width`/`-color`/
    // `-inset-*` between two specified values (Web Animations shim,
    // `_wa_gap_compute`). `None` = the pair does not interpolate (the caller
    // flips discretely at 50%).
    reg!(scope, ctx, store,
        "_lumen_css_interpolate_gap_rule",
        |prop: String, from: String, to: String, t: f64| -> Option<String> {
            lumen_layout::style::interpolate_gap_rule_value(&prop, &from, &to, t)
        }
    );

    // Initial value of a property (`getComputedStyle()` form) and whether it inherits: what
    // `initial`/`unset` mean inside `@keyframes` and Web Animations keyframes (BUG-1437).
    reg!(scope, ctx, store,
        "_lumen_css_initial_value",
        |prop: String| -> Option<String> {
            lumen_layout::initial_computed_value(&prop)
        }
    );
    reg!(scope, ctx, store,
        "_lumen_css_is_inherited",
        |prop: String| -> bool {
            lumen_layout::is_inherited_property(&prop)
        }
    );

    // CSS Transforms L2 §15 — interpolation of two `transform` values given as text
    // (BUG-1293, the JS read-time transition/animation overlay). `w`/`h` are the
    // element's border box, the base of `translate*()` percentages. Answers the resolved
    // value (`matrix()`); `None` = an end does not parse or the matrices do not
    // decompose, the caller flips at 50%.
    reg!(scope, ctx, store,
        "_lumen_css_interpolate_transform",
        |from: String, to: String, t: f64, w: f64, h: f64| -> Option<String> {
            lumen_layout::interpolate_transform_value(&from, &to, t, w as f32, h as f32)
        }
    );

    // The resolved value of one `transform` value (`rotate(30deg)` -> `matrix(...)`), for
    // the end a discrete flip lands on.
    reg!(scope, ctx, store,
        "_lumen_css_resolve_transform",
        |value: String, w: f64, h: f64| -> Option<String> {
            lumen_layout::resolve_transform_value(&value, w as f32, h as f32)
        }
    );

    // CSS Gap Decorations L1 §4.7 — computed-form serialization of one specified
    // value (`red` → `rgb(255, 0, 0)`, `thin` → `1px`, `repeat()` form kept), used
    // where an animation/transition flips discretely and no arithmetic runs.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_gap_rule",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_gap_rule_value(&prop, &value)
        }
    );

    // CSS Gap Decorations L1 §3–§4 in the inline-`style` CSSOM: one `rule*` /
    // `{column,row}-rule*` declaration → canonical longhands. Returns JSON
    // `{"k":"not"|"invalid"|"ok","l":[[longhand,value],…]}` (`not` = not a gap
    // property, the shim takes its usual path; `invalid` = declaration dropped).
    reg!(scope, ctx, store,
        "_lumen_css_expand_gap_rule",
        |prop: String, value: String| -> String {
            use lumen_layout::style::{GapDecl, expand_gap_rule_declaration};
            match expand_gap_rule_declaration(&prop, &value) {
                GapDecl::NotGap => r#"{"k":"not"}"#.to_string(),
                GapDecl::Invalid => r#"{"k":"invalid"}"#.to_string(),
                GapDecl::Longhands(l) => serde_json::json!({ "k": "ok", "l": l }).to_string(),
            }
        }
    );

    // Longhand names a gap property sets (JSON array; `[]` = not a gap property).
    reg!(scope, ctx, store,
        "_lumen_css_gap_rule_longhands",
        |prop: String| -> String {
            serde_json::to_string(&lumen_layout::style::gap_rule_longhand_names(&prop))
                .unwrap_or_else(|_| "[]".to_string())
        }
    );

    // Shorthand value of a gap property from the stored longhands (`obj` is a JSON
    // object of longhand → value); `None` when it cannot be composed.
    reg!(scope, ctx, store,
        "_lumen_css_gap_rule_shorthand",
        |prop: String, obj: String| -> Option<String> {
            let map: std::collections::HashMap<String, String> = serde_json::from_str(&obj).ok()?;
            lumen_layout::style::gap_rule_shorthand_value(&prop, &|n| map.get(n).cloned())
        }
    );

    // Canonical `<length-percentage>` serialization for inline-`style`
    // margin-*/padding-* longhands (CSS Box §8, CSSOM-2/BUG-484) — same role
    // as `_lumen_css_canonical_color` above but for lengths: rejects a
    // syntactically invalid value (e.g. unitless non-zero numbers in
    // standards mode) instead of storing it verbatim, and canonicalizes the
    // accepted form (`"0"` → `"0px"`). `allow_auto`/`non_negative` encode the
    // per-property grammar difference (margin allows `auto` and negative
    // values, padding allows neither).
    reg!(scope, ctx, store,
        "_lumen_css_canonical_length",
        |value: String, allow_auto: bool, non_negative: bool| -> Option<String> {
            lumen_layout::style::canonical_specified_length(&value, allow_auto, non_negative)
        }
    );

    // BUG-1430: specified value of a number / time / angle property whose whole value is one
    // math function. `""` — untouched, `"!"` — drop the assignment, else the stored form.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_math",
        |prop: String, value: String| -> String {
            lumen_layout::style::canonical_specified_numeric_math(&prop, &value)
        }
    );

    // BUG-1402: grammar and canonical form of `column-count`/`column-width`/`column-height`
    // and the `columns` shorthand for inline-`style` (`None` — the assignment is dropped).
    reg!(scope, ctx, store,
        "_lumen_css_canonical_multicol",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_multicol(&prop, &value)
        }
    );

    // Canonical `<line-width>` serialization for inline-`style`
    // border-*-width longhands (CSS Backgrounds L3 §4.2, CSSOM-2/BUG-484
    // second slice) — same role as `_lumen_css_canonical_length` above, but
    // the grammar additionally allows the `thin`/`medium`/`thick` keywords
    // (which serialize as themselves, not as a resolved px value).
    reg!(scope, ctx, store,
        "_lumen_css_canonical_line_width",
        |value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_line_width(&value)
        }
    );

    // Canonical form of `content`, `font-family`, `font-size`, `list-style-image` for inline-`style`
    // (BUG-1551): double-quoted strings, `url("…")`, unquoted identifier family names, `0.5%`.
    // `None` — the assignment is dropped.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_misc",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_misc(&prop, &value)
        }
    );

    // Grammar check for the inline-`style` grid family (`grid-*`, `flex-grow`/
    // `flex-shrink`, `flow-tolerance`; BUG-1315): the trimmed value when it parses,
    // `None` when the assignment must be dropped. `web_api_shim_mid.js`
    // `_LUMEN_GRID_PROPERTIES` lists the keys routed here.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_grid",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_grid(&prop, &value)
        }
    );

    // Grammar + canonical form of the CSS Text longhands with length / compound values in
    // inline-`style` (`tab-size`, `letter-spacing`, `word-spacing`, `text-indent`,
    // `text-transform`; BUG-1325). `None` — the assignment is dropped.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_text",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_text(&prop, &value)
        }
    );

    // Grammar + canonical form of the CSS Backgrounds properties in inline-`style`
    // (`background-{image,size,repeat,attachment,clip,origin,position*}`, `box-shadow`,
    // `border-radius` and its four longhands; BUG-1297). `None` — the assignment is dropped.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_background",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_background(&prop, &value)
        }
    );

    // Grammar + canonical form of the CSS Masking longhands in inline-`style`
    // (`mask-{image,size,repeat,position*,origin,clip,composite,mode}`; BUG-1408).
    // `None` - the assignment is dropped.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_mask",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_mask(&prop, &value)
        }
    );

    // Grammar + canonical form of the CSS Fonts keyword properties in inline-`style`
    // (`font-kerning`, `font-optical-sizing`, `font-palette`, `font-synthesis*`,
    // `font-variant-{caps,ligatures,numeric,east-asian,position,emoji}`; BUG-1408).
    // `None` - the assignment is dropped.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_font",
        |prop: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_font(&prop, &value)
        }
    );

    // CSS Fonts L4 §9 `font-variant` shorthand in inline-`style`: expands to its six longhands
    // (BUG-1408 slice 5). JSON `{"k":"ok","l":[[longhand,value],...]}` or `{"k":"invalid"}`.
    reg!(scope, ctx, store,
        "_lumen_css_expand_font_variant",
        |value: String| -> String {
            match lumen_layout::style::expand_font_variant(&value) {
                Some(l) => serde_json::json!({ "k": "ok", "l": l }).to_string(),
                None => r#"{"k":"invalid"}"#.to_string(),
            }
        }
    );

    // CSS Fonts L4 §6.10 `font` shorthand in inline-`style`: expands to its seven longhand
    // groups (BUG-1408 slice 8). JSON `{"k":"ok","l":[[longhand,value],...]}` or `{"k":"invalid"}`.
    reg!(scope, ctx, store,
        "_lumen_css_expand_font",
        |value: String| -> String {
            match lumen_layout::style::expand_font(&value) {
                Some(l) => serde_json::json!({ "k": "ok", "l": l }).to_string(),
                None => r#"{"k":"invalid"}"#.to_string(),
            }
        }
    );

    // `font` shorthand value from the stored longhands (`obj` is a JSON object of
    // longhand → value); `None` when it cannot be composed.
    reg!(scope, ctx, store,
        "_lumen_css_font_shorthand",
        |obj: String| -> Option<String> {
            let map: std::collections::HashMap<String, String> = serde_json::from_str(&obj).ok()?;
            lumen_layout::style::font_shorthand_value(&|n| map.get(n).cloned())
        }
    );

    // CSS Masking L1 §4.1 `mask` shorthand in inline-`style`: expands to its layer longhands
    // (plus the `mask-border-*` initial values it resets; BUG-1408 slice 7). JSON
    // `{"k":"ok","l":[[longhand,value],...]}` or `{"k":"invalid"}`.
    reg!(scope, ctx, store,
        "_lumen_css_expand_mask",
        |value: String| -> String {
            match lumen_layout::style::expand_mask(&value) {
                Some(l) => serde_json::json!({ "k": "ok", "l": l }).to_string(),
                None => r#"{"k":"invalid"}"#.to_string(),
            }
        }
    );

    // `mask` shorthand value from the stored layer longhands (`obj` is a JSON object of
    // longhand → value); `None` when it cannot be composed.
    reg!(scope, ctx, store,
        "_lumen_css_mask_shorthand",
        |obj: String| -> Option<String> {
            let map: std::collections::HashMap<String, String> = serde_json::from_str(&obj).ok()?;
            lumen_layout::style::mask_shorthand_value(&|n| map.get(n).cloned())
        }
    );

    // `text-transform` over a text string with the layout's own casing rules, so that
    // `innerText` matches what is painted (BUG-1329). `value` is the computed
    // `text-transform`, `lang` the element's `lang`/`xml:lang` ("" when unset).
    reg!(scope, ctx, store,
        "_lumen_text_transform",
        |text: String, value: String, lang: String, before: String| -> String {
            lumen_layout::style::transform_text_after_by_value(&value, &lang, &before, &text)
        }
    );

    // Canonical sizing serialization for inline-`style` `width`/`height`
    // (CSS Sizing L3 §4, CSSOM-2/BUG-484 third slice) — same role as
    // `_lumen_css_canonical_length` above, but the grammar additionally
    // allows `min-content`/`max-content`/`fit-content(<length-percentage>)`.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_sizing_length",
        |value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_sizing_length(&value)
        }
    );

    // Canonical `min-/max-width|height` (`auto`/`none` side-specific keyword
    // plus the sizing grammar, BUG-1391) and `contain-intrinsic-*`
    // (`auto? [none | <length>]`, shorthand `{1,2}` axes, BUG-1391).
    reg!(scope, ctx, store,
        "_lumen_css_canonical_min_max_size",
        |value: String, is_max: bool| -> Option<String> {
            lumen_layout::style::canonical_specified_min_max_size(&value, is_max)
        }
    );
    reg!(scope, ctx, store,
        "_lumen_css_canonical_contain_intrinsic",
        |key: String, value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_contain_intrinsic(&key, &value)
        }
    );

    // Canonical top-level `anchor()` / `anchor-size()` serialization for
    // inline-`style` inset/margin/sizing properties (CSS Anchor Positioning L1
    // §3.1/§4, BUG-563, GAP-ANCHORCSSOM-S2). `allow_anchor` — `anchor()` is
    // valid only in the inset properties, `anchor-size()` also in margin and
    // sizing ones. `None` = invalid, so the shim rejects the assignment.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_anchor",
        |value: String, allow_anchor: bool| -> Option<String> {
            lumen_layout::style::canonical_specified_anchor(&value, allow_anchor)
        }
    );

    // Canonical `overflow-clip-margin` serialization for inline-`style`
    // (CSS Overflow L3 §overflow-clip-margin, BUG-505 срез 4) — same role as
    // `_lumen_css_canonical_length` above, but the grammar is
    // `[<visual-box> || <length [0,∞]>]` (an optional box keyword plus an
    // optional length, order-independent, no percentage anywhere — even
    // nested inside `calc()`) rather than a bare `<length-percentage>`.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_overflow_clip_margin",
        |value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_overflow_clip_margin(&value)
        }
    );

    // Canonical `block-step-size` serialization for inline-`style`
    // (CSS Rhythmic Sizing L1 §3.2, BUG-517) — same role as
    // `_lumen_css_canonical_overflow_clip_margin` above, but the grammar is
    // bare `none | <length [0,∞]>` (no box keyword).
    reg!(scope, ctx, store,
        "_lumen_css_canonical_block_step_size",
        |value: String| -> Option<String> {
            lumen_layout::style::canonical_specified_block_step_size(&value)
        }
    );

    // Canonical keyword-enum serialization for inline-`style` longhands whose
    // whole grammar is a fixed keyword list (CSSOM-2/BUG-484 срез 7 — `clear`,
    // `float`, `visibility`, `box-sizing`) — same role as the canonicalizers
    // above, but generic over the keyword set instead of one per property:
    // `_LUMEN_KEYWORD_PROPERTIES` in the shim passes the allowed list per
    // call. `overflow`/`overflow-x`/`-y` are NOT wired through this — the
    // shorthand needs 1-or-2-token expansion, out of scope here.
    reg!(scope, ctx, store,
        "_lumen_css_canonical_keyword",
        |value: String, allowed: Vec<String>| -> Option<String> {
            lumen_layout::style::canonical_specified_keyword(&value, &allowed)
        }
    );

    // Queues a lazy image load request.  Called by `_lumen_deliver_lazy_images()` in JS
    // when an image registered via `_lumen_init_lazy_images` enters the lazy-load margin.
    // Shell drains via `QuickJsRuntime::take_lazy_image_requests` after each layout.
    {
        let req = Arc::clone(&lazy_img_requests);
        reg!(scope, ctx, store, "_lumen_request_lazy_image_load", move |nid: u32, url: String| {
            req.lock().unwrap().push((nid, url));
        });
    }
    Ok(())
}

/// Horizontal page scroll as JS sees it (SMOOTH-SCROLL): the shell's applied
/// position next to the last instant `window.scrollTo` request it has not
/// drained yet — the `x` twin of `page_scroll_y` + the instant tail of
/// `pending_page_scrolls`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PageScrollX {
    /// Position the shell has applied (pushed by `set_page_scroll_x`).
    pub committed: f32,
    /// Last instant request still waiting in the queue; the last one wins.
    pub pending: Option<f32>,
}

/// Scroll offsets and scroll requests for containers and the page.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]  // SMOOTH-SCROLL added the 8th (page_scroll_x); mirrors the rest of this file's install_* fns
pub(crate) fn install_scroll_state(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    pending_scrolls: Arc<Mutex<Vec<(u32, f32, f32)>>>,
    pending_page_scrolls: Arc<Mutex<Vec<(f32, bool)>>>,
    page_scroll_y: Arc<Mutex<f32>>,
    page_scroll_x: Arc<Mutex<PageScrollX>>,
    flush: FlushHandles,
) -> JsResult<()> {
    // ── scroll state (for scrollTop/scrollLeft/scrollWidth/scrollHeight) ─────────
    // Returns [scroll_x, scroll_y, scroll_width, scroll_height] for an overflow container,
    // or undefined if the node is not a scroll container.
    // BUG-504 part 10: force a synchronous style+layout flush first, same
    // rationale as `_lumen_get_bounding_rect` (CSSOM-4/BUG-493) — a style
    // mutation (e.g. `overflow` flipping to `clip`) that clamps this
    // container's scroll offset must be visible to a same-tick read.
    // `flush.scroll_states` is the same Arc `update_scroll_states` writes —
    // no separate parameter needed. Cloned out before `flush` itself is moved
    // into the `_lumen_get_scroll_state` closure below — `_lumen_request_scroll`
    // (BUG-975) needs its own handle on the same cache plus `computed_styles`.
    let ss_for_request = Arc::clone(&flush.scroll_states);
    let smt_for_clear = Arc::clone(&flush.shell_marker_targets);
    let sst_for_targets = Arc::clone(&flush.smooth_scroll_targets);
    let cs_for_request = Arc::clone(&flush.computed_styles);
    // BUG-935 S44: this closure is the one non-`getComputedStyle`-family
    // reader of `computed_styles` (S42's audit) — it must set the same
    // "needed" flag the collector in `FlushHandles::maybe_flush` gates on,
    // or a page that only ever scrolls an `overflow: clip` container (never
    // calling `getComputedStyle`) would see the cache permanently empty.
    let cs_needed_for_request = Arc::clone(&flush.computed_styles_needed);
    let flush_for_request = flush.clone();
    let flush_for_page = flush.clone();
    {
        let ss = Arc::clone(&flush.scroll_states);
        reg!(scope, ctx, store, "_lumen_get_scroll_state", move |nid: u32| -> Option<Vec<f64>> {
            flush.maybe_flush();
            ss.lock()
                .unwrap()
                .get(&nid)
                .map(|s| vec![f64::from(s[0]), f64::from(s[1]), f64::from(s[2]), f64::from(s[3])])
        });
    }
    // Queues a programmatic scroll request.  Shell drains via `take_scroll_requests()`
    // (`about_to_wait`'s idle tick) and reclamps for real against the live layout
    // tree — that stays the source of truth. BUG-975: until that tick runs, a
    // synchronous `scrollLeft`/`scrollTop` read in the SAME script turn saw the
    // stale pre-request value, because `_lumen_get_scroll_state` only ever reads
    // `scroll_states` and nothing feeds this queue into it early. Optimistically
    // mirror the request into `scroll_states` here too, so a same-tick read sees
    // it immediately; the shell's next tick overwrites this with the authoritative
    // clamped value regardless; applying the same value twice is idempotent. Left
    // unclamped against `scrollWidth`/`scrollHeight` (indices 2/3) — that pair is
    // the content-size *magnitude*, not the `[min, max]` endpoints
    // `set_scroll_position` clamps against (which can be negative, e.g.
    // `writing-mode: vertical-rl`), and this cache carries no min/max — but
    // `overflow: clip` pins an axis to 0 unconditionally regardless of requested
    // value or geometry, which `computed_styles` already lets us honor exactly.
    // BUG-975 (part 2): inserts a fresh entry when the node has none yet, not
    // just updates an existing one — the "update only" gate broke the very
    // first synchronous scroll on a page (`scrollTo` on line 1, before any
    // layout ever ran): `scroll_states` was completely empty, so the write was
    // dropped, and the read right after it forced `FlushHandles::maybe_flush`'s
    // *first* flush, which seeds every real scroll container fresh from layout
    // with no knowledge of the just-dropped request. A bogus insert for a node
    // that ISN'T actually a scroll container is harmless: `maybe_flush` doesn't
    // merge `scroll_states`, it *replaces* the whole map from
    // `collect_scroll_containers_for_js_state`'s fresh enumeration, so a
    // placeholder entry for a non-container node is discarded wholesale on the
    // very next flush, same as before this change; and until that flush runs,
    // nothing reads `scroll_states` except through `_lumen_get_scroll_state`,
    // which always flushes first.
    {
        let ps = Arc::clone(&pending_scrolls);
        reg!(scope, ctx, store, "_lumen_request_scroll", move |nid: u32, x: f64, y: f64| {
            cs_needed_for_request.store(true, Ordering::Relaxed);
            ps.lock().unwrap().push((nid, x as f32, y as f32));
            let mut states = ss_for_request.lock().unwrap();
            let styles = cs_for_request.lock().unwrap();
            let overflow = styles.get(&nid);
            let is_clip = |prop: &str| {
                overflow
                    .and_then(|m| m.get(prop))
                    .is_some_and(|v| v == "clip")
            };
            let s = states.entry(nid).or_insert([0.0, 0.0, 0.0, 0.0]);
            s[0] = if is_clip("overflow-x") { 0.0 } else { x as f32 };
            s[1] = if is_clip("overflow-y") { 0.0 } else { y as f32 };
            drop(styles);
            drop(states);
            // CQ-SCROLL-STATE-2: `scroll-state()` queries follow the offset.
            flush_for_request.note_scroll_moved();
        });
    }
    // CSS Overflow L5 §2.1: a programmatic scroll drops the container's
    // explicit `::scroll-marker` current target — the same rule the shell's
    // scroll drain applies to `scroll_marker_targets`, mirrored here so a
    // same-turn `getComputedStyle` sees the clear before the drain runs.
    {
        reg!(scope, ctx, store, "_lumen_marker_target_clear", move |nid: u32| {
            smt_for_clear
                .lock()
                .unwrap()
                .remove(&nid);
        });
    }
    // CSS Overflow L5 §3.1.8 «eventual scroll position»: шим присылает
    // сериализованную карту `"nid,tx,ty;…"` финальных позиций всех активных
    // smooth-анимаций (пустая строка — анимаций нет). Полная замена зеркала —
    // это состояние, а не очередь. Страница-скролл (`p`) не представим
    // NodeId и пока не передаётся.
    {
        let sst = Arc::clone(&sst_for_targets);
        reg!(scope, ctx, store, "_lumen_smooth_targets", move |data: String| {
            let mut map = HashMap::new();
            for part in data.split(';') {
                let mut it = part.split(',');
                let (Some(nid), Some(x), Some(y)) = (it.next(), it.next(), it.next())
                else {
                    continue;
                };
                if let (Ok(n), Ok(x), Ok(y)) =
                    (nid.parse::<u32>(), x.parse::<f32>(), y.parse::<f32>())
                {
                    map.insert(n, (x, y));
                }
            }
            *sst.lock().unwrap() = map;
        });
    }
    // Queues a page-level scroll request from window.scrollTo/scrollBy.
    // `smooth=1` → start_smooth_scroll; `smooth=0` → scroll_to (instant).
    {
        let pps = Arc::clone(&pending_page_scrolls);
        let flush_page = flush_for_page.clone();
        reg!(scope, ctx, store, "_lumen_request_page_scroll", move |y: f64, smooth: u32| {
            pps.lock().unwrap().push((y as f32, smooth != 0));
            if smooth == 0 {
                flush_page.note_scroll_moved();
            }
        });
    }
    // Returns current page scroll Y for window.scrollY / window.pageYOffset.
    {
        // BUG-949: CSSOM View — a read right after `scrollTo()` sees the new
        // position. The shell only applies the queue on its next pass, so an
        // instant request still waiting there is reflected here (the last
        // request wins; a trailing smooth one is animated, so the committed
        // value stays until the shell moves it).
        let psy = Arc::clone(&page_scroll_y);
        let pps = Arc::clone(&pending_page_scrolls);
        reg!(scope, ctx, store, "_lumen_get_page_scroll_y", move || -> f64 {
            match pps.lock().unwrap().last() {
                Some(&(y, false)) => f64::from(y.max(0.0)),
                _ => f64::from(*psy.lock().unwrap()),
            }
        });
        // The position the shell has actually applied — for the scroll
        // promise's "did anything move" check, which must not see the queue.
        let psy = Arc::clone(&page_scroll_y);
        reg!(scope, ctx, store, "_lumen_get_committed_page_scroll_y", move || -> f64 {
            f64::from(*psy.lock().unwrap())
        });
        // SMOOTH-SCROLL: horizontal page scroll — `window.scrollX`/`pageXOffset`,
        // `document.scrollingElement.scrollLeft` and the x half of every
        // `window.scrollTo`/`scrollIntoView`. Instant only: a smooth sequence
        // is driven from the shim, one instant request per frame.
        let px = Arc::clone(&page_scroll_x);
        reg!(scope, ctx, store, "_lumen_request_page_scroll_x", move |x: f64| {
            px.lock().unwrap().pending = Some(x as f32);
            flush_for_page.note_scroll_moved();
        });
        let px = Arc::clone(&page_scroll_x);
        reg!(scope, ctx, store, "_lumen_get_page_scroll_x", move || -> f64 {
            let p = px.lock().unwrap();
            f64::from(p.pending.map_or(p.committed, |x| x.max(0.0)))
        });
        let px = Arc::clone(&page_scroll_x);
        reg!(scope, ctx, store, "_lumen_get_committed_page_scroll_x", move || -> f64 {
            f64::from(px.lock().unwrap().committed)
        });
    }
    Ok(())
}

/// `window.open()` popup requests drained by the shell.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_window_open(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    window_open_requests: Arc<Mutex<Vec<crate::dom::PopupRequest>>>,
    autoplay_blocks: Arc<Mutex<Vec<String>>>,
) -> JsResult<()> {
    // ── window.open() popup requests ────────────────────────────────────────────
    // Queues a popup window request. Shell drains via `take_window_open_requests()`.
    // `features` is the raw feature string ("width=800,height=600,..."); we parse
    // `width=` and `height=` here so the shell receives typed values.
    //
    // GAP-NAVCTX срез 4 (BUG-797): mints a `window_messaging` token and returns
    // it to JS so the `WindowProxy` stub `window.open()` hands back can queue
    // `.postMessage()` calls before the shell has created the real tab — see
    // `crate::window_messaging` module docs for the full addressing scheme.
    {
        let wor = Arc::clone(&window_open_requests);
        reg!(scope, ctx, store,
            "_lumen_window_open",
            move |url: String, target: String, features: String| -> u32 {
                let mut width: u32 = 800;
                let mut height: u32 = 600;
                // GAP-NAVCTX срез 11 (BUG-797): `noopener`/`noreferrer` are
                // boolean features (HTML LS §7.2.2.1) — comma-separated
                // tokens, not `key=value` pairs like `width`/`height` above.
                let mut no_opener = false;
                for part in features.split(',') {
                    let part = part.trim();
                    if let Some(v) = part.strip_prefix("width=") {
                        width = v.trim().parse().unwrap_or(800);
                    } else if let Some(v) = part.strip_prefix("height=") {
                        height = v.trim().parse().unwrap_or(600);
                    } else if part.eq_ignore_ascii_case("noopener") || part.eq_ignore_ascii_case("noreferrer") {
                        no_opener = true;
                    }
                }
                let token = crate::window_messaging::alloc_token();
                wor.lock().unwrap().push(PopupRequest { url, target, width, height, token, no_opener, blocked: false });
                token
            }
        );
    }
    // UX-USER-ACTIVATION: `window.open()` without a live activation returned
    // `null` in JS; this only reports the attempt, so the shell can light the
    // blocked-popup indicator. `_lumen_gesture_required(origin, kind)` is the
    // gate itself (`crate::popup_policy`): `true` when the call needs a gesture.
    {
        let wor = Arc::clone(&window_open_requests);
        reg!(scope, ctx, store,
            "_lumen_popup_blocked",
            move |url: String, target: String| {
                wor.lock().unwrap().push(PopupRequest {
                    url, target, width: 0, height: 0, token: 0, no_opener: false, blocked: true,
                });
            }
        );
        reg!(scope, ctx, store,
            "_lumen_gesture_required",
            move |origin: String, kind: String| -> bool {
                crate::popup_policy::gesture_required(&origin, &kind)
            }
        );
        // PRISM-21: the autoplay gate blocked a start on this page; the shell
        // drains the queue each tick and opens `#autoplayBar`. The element
        // itself is already parked in `__lumen_C.__lumenAutoplayHooks` — the
        // «Запустить вручную» button replays it via
        // `popup_policy::RESUME_BLOCKED_SCRIPT`.
        let ab = Arc::clone(&autoplay_blocks);
        reg!(scope, ctx, store,
            "_lumen_autoplay_blocked",
            move |origin: String| {
                ab.lock().unwrap().push(origin);
            }
        );
    }
    // ── window.open()/window.opener postMessage (GAP-NAVCTX срез 4, BUG-797) ────
    // Both natives only queue into the process-global hub — actual delivery
    // (an `eval_js` call on the addressed tab's, possibly parked, runtime) is
    // the shell's job each `about_to_wait` tick, since a native here has no
    // way to reach another tab's `PersistentJs` handle. See
    // `crate::window_messaging` module docs.
    {
        reg!(scope, ctx, store,
            "_lumen_window_postmessage_to_token",
            move |token: u32, json: String, origin: String| {
                crate::window_messaging::post_to_token(token, json, origin);
            }
        );
        reg!(scope, ctx, store,
            "_lumen_window_postmessage_to_opener",
            move |target_tab_id: u32, from_tab_id: u32, json: String, origin: String| {
                crate::window_messaging::post_to_opener(target_tab_id, from_tab_id, json, origin);
            }
        );
        // Pull side: shell already knows which tab id this call is reaching
        // (the active one, or a parked one it is calling into directly), so
        // it passes it as a plain numeric literal in the `eval_js` source —
        // see `_lumen_window_pump_messages` in the shim.
        reg!(scope, ctx, store,
            "_lumen_window_take_messages",
            move |tab_id: u32| -> String {
                crate::window_messaging::drain_json(tab_id)
            }
        );
    }
    Ok(())
}

/// Fullscreen API requests (WHATWG Fullscreen §4).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_fullscreen(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    fullscreen_requests: Arc<Mutex<Vec<crate::dom::FullscreenRequest>>>,
) -> JsResult<()> {
    // ── Fullscreen API (WHATWG Fullscreen §4) ────────────────────────────────────
    // Shell drains via `take_fullscreen_requests()` and calls `window.set_fullscreen()`.
    {
        let fs_req = Arc::clone(&fullscreen_requests);
        reg!(scope, ctx, store, "_lumen_fs_enter", move |nid: u32| {
            fs_req.lock().unwrap().push(FullscreenRequest::Enter { nid });
        });
    }
    {
        let fs_req = Arc::clone(&fullscreen_requests);
        reg!(scope, ctx, store, "_lumen_fs_exit", move || {
            fs_req.lock().unwrap().push(FullscreenRequest::Exit);
        });
    }
    Ok(())
}

/// CSS Animations L2 §«CSSAnimation»: a script that drives an animation's clock
/// (`cancel()`, `play()`, `startTime`/`currentTime`, `finish()`) tells the frame
/// loop's `AnimationScheduler` too — the painted frame and the `getComputedStyle()`
/// it feeds follow the animation's own clock (CSSANIM-MODEL-2 срез S4).
///
/// Shell drains the queue with `take_css_motion_cmds()` right before its per-frame
/// tick. A `cancel` also settles the node's computed-style snapshot here, in the
/// script's own task: WPT reads `getComputedStyle(el).transform` right after
/// `cancel()`, before any frame could deliver the command. The `tcancel`/`tseek`
/// kinds do the same for a `CSSTransition` and the `TransitionScheduler` (срез S5),
/// keyed by the kebab-case property; `tcancel` settles that property alone, so an
/// animation still running on the same node keeps its painted value.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_css_motion(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    cmds: Arc<Mutex<Vec<crate::dom::CssMotionCmd>>>,
    computed_styles: Arc<Mutex<HashMap<u32, lumen_layout::StyleMap>>>,
) -> JsResult<()> {
    reg!(scope, ctx, store, "_lumen_css_motion_cmd",
        move |kind: String, nid: u32, name: String, current_time_ms: f64| {
            let cmd = match kind.as_str() {
                "cancel" => {
                    let mut styles = computed_styles.lock().unwrap();
                    if let Some(entry) = styles.get_mut(&nid) {
                        lumen_layout::settle_animated_style(entry);
                    }
                    crate::dom::CssMotionCmd::Cancel { node: nid, name }
                }
                "restore" => crate::dom::CssMotionCmd::Restore { node: nid, name },
                "seek" => crate::dom::CssMotionCmd::Seek { node: nid, name, current_time_ms },
                "tcancel" => {
                    let mut styles = computed_styles.lock().unwrap();
                    if let Some(entry) = styles.get_mut(&nid) {
                        lumen_layout::settle_animated_property(entry, &name);
                    }
                    crate::dom::CssMotionCmd::TransitionCancel { node: nid, property: name }
                }
                "tseek" => crate::dom::CssMotionCmd::TransitionSeek {
                    node: nid,
                    property: name,
                    current_time_ms,
                },
                _ => return,
            };
            cmds.lock().unwrap().push(cmd);
        }
    );
    Ok(())
}

/// `_lumen_url_parse(href, base?)` — LIB-11 (BUG-693): native URL parser
/// binding onto `lumen_core::url::Url` (see `crate::js_url` for the shared
/// mapping/resolution logic and rationale). Registered here, inside the
/// same closure that runs before `URL_PARSE_SHIM`/`URL_SHIM` are evaluated,
/// because `install_v8!`-style post-closure installs run too late — the
/// shim calls `_lumen_url_parse` unconditionally at eval time.
pub(crate) fn install_url_parse(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
) -> JsResult<()> {
    reg!(
        scope,
        ctx,
        store,
        "_lumen_url_parse",
        move |href: String, base: Option<String>| -> Option<JsValue> {
            crate::js_url::url_parse_native(href, base)
        }
    );
    // GAP-ORIGIN: `Origin.from()` (`shim/origin_shim.js`) — same eval-time
    // reason as `_lumen_url_parse` above.
    reg!(
        scope,
        ctx,
        store,
        "_lumen_url_origin",
        move |href: String| -> Option<JsValue> { crate::origin::url_origin_native(&href) }
    );
    Ok(())
}

/// Pointer Lock API stubs (W3C Pointer Lock L2 §2-4).
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_pointer_lock(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
) -> JsResult<()> {
    // ── Pointer Lock API (W3C Pointer Lock L2 §2-4) ────────────────────────────────
    // requestPointerLock(element_nid) — lock pointer to element.
    // Phase 0: in-memory lock. Phase 1: integrate with shell to capture cursor.
    reg!(scope, ctx, store, "_lumen_ptr_lock_request", move |nid: u32| {
        crate::pointer_lock::request_pointer_lock(nid);
    });

    // exitPointerLock() — release pointer lock.
    reg!(scope, ctx, store, "_lumen_exit_ptr_lock", move || {
        crate::pointer_lock::exit_pointer_lock();
    });

    // pointerLockElement getter — returns locked element or null.
    reg!(scope, ctx, store, "_lumen_ptr_lock_element", move || -> Option<u32> {
        crate::pointer_lock::get_locked_element_nid()
    });
    Ok(())
}

/// Computed style of a highlight pseudo-element (`::selection`, `::target-text`,
/// `::spelling-error`, `::grammar-error`, `::highlight(name)`) of node `nid`. These have no
/// box in the layout tree, so — unlike `::before` — the cascade snapshot cannot carry them:
/// they are computed on demand from the DOM and the stylesheet.
fn highlight_pseudo_style(flush: &FlushHandles, nid: u32, kind: &str) -> Option<HashMap<String, String>> {
    let sheet = flush.stylesheet.lock().ok()?.clone()?;
    let [w, h] = *flush.viewport_size.lock().ok()?;
    let doc = flush.doc.lock().ok()?;
    let node = NodeId::from_raw(nid);
    if !doc.contains_id(node) {
        return None;
    }
    // The element's own colour and font size, from the cascade snapshot: what a highlight
    // that declares neither inherits.
    let base = {
        let styles = flush.computed_styles.lock().ok()?;
        let own = styles.get(&nid);
        let get = |p: &str| own.and_then(|m| m.get(p)).map(String::as_str);
        lumen_layout::originating_base(get("color"), get("font-size"))
    };
    let style =
        lumen_layout::compute_highlight_style(&doc, &sheet, lumen_core::geom::Size::new(w, h), false, node, kind, &base)?;
    Some(lumen_layout::computed_style_to_map(&style))
}

/// The cascaded style of a `::before`/`::after` of node `nid` that generated no box, from the
/// DOM and the stylesheet. Inheritance is not modelled (the parent is the initial style): the
/// callers read properties that do not inherit (`animation-*`, `transition-*`, `content`).
fn generated_pseudo_style(flush: &FlushHandles, nid: u32, kind: &str) -> Option<HashMap<String, String>> {
    if kind != "before" && kind != "after" {
        return None;
    }
    let sheet = flush.stylesheet.lock().ok()?.clone()?;
    // The sheet the flush cascades against: the pushed one plus every `<style>` and CSSOM edit
    // the page has made since.
    let sheet = flush.cssom_patched_sheet(&sheet).unwrap_or(sheet);
    let [w, h] = *flush.viewport_size.lock().ok()?;
    let doc = flush.doc.lock().ok()?;
    let node = NodeId::from_raw(nid);
    if !doc.contains_id(node) {
        return None;
    }
    let parent = lumen_layout::ComputedStyle::root();
    // This on-demand cascade runs AFTER `maybe_flush` returned, when the
    // flush's `set_interactive_state`/`clear_interactive_state` pair has
    // already reset the thread-locals — without re-installing them a rule
    // like `input:focus-visible::before` would cascade as if nothing were
    // focused (WPT `focus-visible-originating-element`). Mirrors read the
    // same `FlushHandles` the flush itself consumed.
    let interactive = {
        let focus = flush.focused_nid.lock().unwrap_or_else(|e| e.into_inner()).map(lumen_dom::NodeId::from_raw);
        let hover = flush.hovered_nid.lock().unwrap_or_else(|e| e.into_inner()).map(lumen_dom::NodeId::from_raw);
        let keyboard = flush.keyboard_focus.load(Ordering::Relaxed);
        (hover, focus, keyboard)
    };
    lumen_layout::set_interactive_state(interactive.0, interactive.1, None);
    lumen_layout::set_keyboard_focus(interactive.2);
    let style = lumen_layout::style::compute_pseudo_element_style(
        &doc,
        node,
        kind,
        &sheet,
        &parent,
        lumen_core::geom::Size::new(w, h),
        false,
    );
    lumen_layout::clear_interactive_state();
    let style = style?;
    Some(lumen_layout::computed_style_to_map(&style))
}

/// The computed style of one node of the `::view-transition` pseudo-tree as a property map:
/// the UA sheet under the page's rules (CSS View Transitions L1 §6). `kind` is
/// `view-transition` or `view-transition-<group|image-pair|old|new>(<name>)`; `copied` are the
/// properties the group takes from the captured element once the transition is activated.
/// Whether the node exists (a transition is active and `name` is one of its captures) is the
/// caller's question — the shim answers it.
fn view_transition_tree_style(
    flush: &FlushHandles,
    kind: &str,
    copied: &[(String, String)],
) -> Option<HashMap<String, String>> {
    use lumen_layout::ViewTransitionPart as Part;
    let (base, name) = match kind.split_once('(') {
        Some((b, rest)) => (b, rest.strip_suffix(')')?),
        None => (kind, ""),
    };
    let part = match base {
        "view-transition" => None,
        "view-transition-group" => Some(Part::Group),
        "view-transition-image-pair" => Some(Part::ImagePair),
        "view-transition-old" => Some(Part::Old),
        "view-transition-new" => Some(Part::New),
        _ => return None,
    };
    let sheet = flush.stylesheet.lock().ok()?.clone()?;
    let sheet = flush.cssom_patched_sheet(&sheet).unwrap_or(sheet);
    let [w, h] = *flush.viewport_size.lock().ok()?;
    let doc = flush.doc.lock().ok()?;
    let style = lumen_layout::compute_view_transition_tree_style(
        &doc,
        &sheet,
        part,
        name,
        copied,
        lumen_core::geom::Size::new(w, h),
        false,
    )?;
    Some(lumen_layout::computed_style_to_map(&style))
}

/// `window.getComputedStyle` and custom-property reads off the cascade snapshot.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]
pub(crate) fn install_computed_styles(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    computed_styles: Arc<Mutex<HashMap<u32, lumen_layout::StyleMap>>>,
    pseudo_computed_styles: Arc<Mutex<PseudoComputedStyles>>,
    custom_properties: Arc<Mutex<CustomPropertySnapshot>>,
    flush: FlushHandles,
    pseudo_styles_needed: Arc<AtomicBool>,
    custom_props_needed: Arc<AtomicBool>,
    computed_styles_needed: Arc<AtomicBool>,
) -> JsResult<()> {
    // ── Computed styles (window.getComputedStyle) ────────────────────────────────
    // Returns the resolved CSS value for `prop` on node `nid`, or "" if unknown.
    // CSSOM-4/BUG-493: force a synchronous style+layout flush first, so a
    // value mutated earlier in this same script turn reads back up to date
    // instead of the pre-mutation (or entirely absent) snapshot.
    {
        let cs = Arc::clone(&computed_styles);
        let flush = flush.clone();
        let needed = Arc::clone(&computed_styles_needed);
        reg!(scope, ctx, store, "_lumen_get_computed_style", move |nid: u32, prop: String| -> String {
            needed.store(true, Ordering::Relaxed);
            // CSSOM-9: the snapshot's stashed computed values are not properties.
            if prop.starts_with(lumen_layout::COMPUTED_VALUE_KEY_PREFIX) && prop != lumen_layout::BOXLESS_KEY {
                return String::new();
            }
            flush.maybe_flush();
            cs.lock()
                .unwrap()
                .get(&nid)
                .and_then(|m| m.get(&prop))
                .cloned()
                .unwrap_or_default()
        });
    }
    // CSSANIM-MODEL-2: the number of real style recomputes the flush has published. The
    // transitions overlay only looks for a style change among the properties it snapshotted
    // when this moved (`_wa_motion_tr_sync`). 0 — no recompute ever ran in this context (a
    // worker, a unit-test harness with no stylesheet) — means "always look".
    {
        let epoch = Arc::clone(&flush.style_epoch);
        reg!(scope, ctx, store, "_lumen_style_epoch", move || -> f64 {
            epoch.load(Ordering::Relaxed) as f64
        });
    }
    // PERF-ANIM-CANDIDATES: `document.getAnimations()`' candidate list —
    // `[[node, pseudo|null], …]` for every element/pseudo whose computed
    // style names a CSS animation, republished by each flush. The shim's
    // `_css_an_update_all` walks this instead of `querySelectorAll('*')`
    // plus a computed-style read per element per pseudo-element.
    {
        let cands = Arc::clone(&flush.animation_candidates);
        let handles = flush.clone();
        reg!(scope, ctx, store, "_lumen_animation_candidates", move || -> String {
            handles.maybe_flush();
            let c = cands.lock().unwrap_or_else(|e| e.into_inner());
            serde_json::to_string(&*c).unwrap_or_else(|_| "[]".to_string())
        });
    }
    // CSSANIM-MODEL-3 срез 2: the document «style change event». The flush this call forces keeps,
    // for every node whose style names a transition, the entries the recompute replaced; comparing
    // them with the fresh ones names the properties that actually moved — the before-change values
    // `document.getAnimations()` starts its transitions from, so a change nobody read starts one
    // too (CSS Transitions L1 §3). `[[node, its old colour, [[property, from, to], …]], …]`.
    {
        // `(property, before, after)` / `(node, its old colour, its changes)`.
        type PropChange = (String, String, String);
        type NodeChanges = (u32, String, Vec<PropChange>);
        let stale = Arc::clone(&flush.transition_stale);
        let cs = Arc::clone(&computed_styles);
        let needed = Arc::clone(&flush.transition_stale_needed);
        let handles = flush.clone();
        reg!(scope, ctx, store, "_lumen_style_change_events", move || -> String {
            needed.store(true, Ordering::Relaxed);
            handles.maybe_flush();
            let stale = stale.lock().unwrap_or_else(|e| e.into_inner());
            let Some(cs) = cs.lock().ok() else { return "[]".to_string() };
            let mut out: Vec<NodeChanges> = Vec::new();
            let mut key = String::with_capacity(48);
            for (&nid, old) in stale.iter() {
                let Some(new) = cs.get(&nid) else { continue };
                // The same cascaded style object and the same used geometry: no value can have
                // moved, and only such a node is cheap to answer.
                if old.same_style(new) {
                    continue;
                }
                let mut changed: Vec<PropChange> = Vec::new();
                for (k, v) in old.iter() {
                    if k.starts_with(lumen_layout::COMPUTED_VALUE_KEY_PREFIX) {
                        continue;
                    }
                    let (from, to) = if k == "transform" {
                        let from = old.get(lumen_layout::TRANSFORM_LIST_KEY).unwrap_or(v).clone();
                        let Some(to) = new
                            .get(lumen_layout::TRANSFORM_LIST_KEY)
                            .or_else(|| new.get(k))
                        else {
                            continue;
                        };
                        (from, to.clone())
                    } else {
                        key.clear();
                        key.push_str(lumen_layout::COMPUTED_VALUE_KEY_PREFIX);
                        key.push_str(k);
                        let from = old.get(&key).unwrap_or(v).clone();
                        let Some(to) = new.get(&key).or_else(|| new.get(k)) else { continue };
                        (from, to.clone())
                    };
                    if from != to {
                        changed.push((k.to_owned(), from, to));
                    }
                }
                if !changed.is_empty() {
                    let colour = old.get("color").cloned().unwrap_or_default();
                    out.push((nid, colour, changed));
                }
            }
            serde_json::to_string(&out).unwrap_or_else(|_| "[]".to_string())
        });
    }
    // VT-API: every rendered element carrying a `view-transition-name`, as a JSON
    // `[[nodeIndex, name], …]` ordered by node index. The View Transitions shim
    // (`view_transitions.rs`) checks it for duplicate names at the capture and
    // activation steps; reading the whole snapshot here costs one pass, where a
    // JS-side `getComputedStyle` walk would cost one flush-checked call per element.
    {
        let cs = Arc::clone(&computed_styles);
        let flush = flush.clone();
        let needed = Arc::clone(&computed_styles_needed);
        reg!(scope, ctx, store, "_lumen_vt_named_elements", move || -> String {
            needed.store(true, Ordering::Relaxed);
            flush.maybe_flush();
            let mut named: Vec<(u32, String)> = cs
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, m)| !m.contains_key(lumen_layout::BOXLESS_KEY))
                .filter_map(|(nid, m)| {
                    let name = m.get("view-transition-name")?;
                    (name != "none").then(|| (*nid, name.clone()))
                })
                .collect();
            named.sort_unstable();
            serde_json::to_string(&named).unwrap_or_else(|_| "[]".to_string())
        });
    }
    // Scoped View Transitions: the rendered elements with `view-transition-scope: all`, as a
    // JSON `[nodeIndex, …]`. Name discovery of an enclosing transition stops at them.
    {
        let cs = Arc::clone(&computed_styles);
        let flush = flush.clone();
        let needed = Arc::clone(&computed_styles_needed);
        reg!(scope, ctx, store, "_lumen_vt_scope_roots", move || -> String {
            needed.store(true, Ordering::Relaxed);
            flush.maybe_flush();
            let mut roots: Vec<u32> = cs
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, m)| m.get("view-transition-scope").is_some_and(|v| v == "all"))
                .map(|(nid, _)| *nid)
                .collect();
            roots.sort_unstable();
            serde_json::to_string(&roots).unwrap_or_else(|_| "[]".to_string())
        });
    }
    // CSS View Transitions L1 §6: `getComputedStyle(html, '::view-transition…')` while a
    // transition is active. Answers the style map of one pseudo-tree node as JSON (`{}` when
    // the kind is not one); `copied_json` is `[[property, value], …]` for the group.
    {
        let flush = flush.clone();
        reg!(scope, ctx, store, "_lumen_vt_tree_style", move |kind: String, copied_json: String| -> String {
            flush.maybe_flush();
            let copied: Vec<(String, String)> = serde_json::from_str(&copied_json).unwrap_or_default();
            let map = view_transition_tree_style(&flush, &kind, &copied).unwrap_or_default();
            serde_json::to_string(&map).unwrap_or_else(|_| "{}".to_string())
        });
    }
    // CSSOM-6 (BUG-490): `getComputedStyle(el, pseudoElt)` — same lookup as
    // `_lumen_get_computed_style` above, but keyed by `(nid, pseudo name)`.
    // `kind` is the JS shim's already-normalized pseudo name ("before"/"after"/
    // "first-line"/"first-letter"); anything else answers "" (matches the
    // no-such-pseudo-element case, since `pseudo_computed_styles` never has
    // that key either).
    {
        let pcs = Arc::clone(&pseudo_computed_styles);
        let flush = flush.clone();
        let needed = Arc::clone(&pseudo_styles_needed);
        reg!(scope, ctx, store, "_lumen_get_computed_style_pseudo", move |nid: u32, kind: String, prop: String| -> String {
            needed.store(true, Ordering::Relaxed);
            flush.maybe_flush();
            if lumen_layout::is_highlight_pseudo(&kind) {
                return highlight_pseudo_style(&flush, nid, &kind)
                    .and_then(|m| m.get(&prop).cloned())
                    .unwrap_or_default();
            }
            let guard = pcs.lock().unwrap();
            if let Some(m) = guard.get(&(nid, kind.clone())) {
                return m.get(&prop).cloned().unwrap_or_default();
            }
            drop(guard);
            // `::before`/`::after` whose `content` generates nothing to draw (`content: ''`)
            // have no box and so no snapshot entry; CSS Animations still run on them and
            // `getAnimations()` lists them, so their style is cascaded on demand.
            generated_pseudo_style(&flush, nid, &kind)
                .and_then(|m| m.get(&prop).cloned())
                .unwrap_or_default()
        });
    }
    // Iteration source for the pseudo-element form's `length`/`item`/
    // `Symbol.iterator` — same `[name, value]` JSON shape as
    // `_lumen_get_computed_style_entries` below.
    {
        let pcs = Arc::clone(&pseudo_computed_styles);
        let flush = flush.clone();
        let needed = Arc::clone(&pseudo_styles_needed);
        reg!(scope, ctx, store, "_lumen_get_computed_style_pseudo_entries", move |nid: u32, kind: String| -> String {
            needed.store(true, Ordering::Relaxed);
            flush.maybe_flush();
            if lumen_layout::is_highlight_pseudo(&kind) {
                let pairs: Vec<(String, String)> =
                    highlight_pseudo_style(&flush, nid, &kind).map(|m| m.into_iter().collect()).unwrap_or_default();
                return _style_entries_to_json(pairs);
            }
            let pairs: Vec<(String, String)> = pcs
                .lock()
                .unwrap()
                .get(&(nid, kind.clone()))
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();
            if !pairs.is_empty() {
                return _style_entries_to_json(pairs);
            }
            // `::before`/`::after` whose `content` draws nothing have no box and so no snapshot
            // entry; the same on-demand cascade as the per-property native above — a transition
            // or animation on such a pseudo-element still has a computed style.
            let on_demand: Vec<(String, String)> = generated_pseudo_style(&flush, nid, &kind)
                .map(|m| m.into_iter().collect())
                .unwrap_or_default();
            _style_entries_to_json(on_demand)
        });
    }
    // Resolved value of the custom property `prop` (`--`-prefixed) on node
    // `nid`, or "" when the node declares/inherits none (BUG-732). Separate
    // from `_lumen_get_computed_style` because custom properties live in their
    // own inherited, `Arc`-shared map — see `V8JsRuntime::custom_properties`.
    {
        let cp = Arc::clone(&custom_properties);
        let needed = Arc::clone(&custom_props_needed);
        reg!(scope, ctx, store, "_lumen_get_custom_property", move |nid: u32, prop: String| -> String {
            needed.store(true, Ordering::Relaxed);
            flush.maybe_flush();
            cp.lock()
                .unwrap()
                .get(&nid)
                .and_then(|m| m.get(&prop))
                .cloned()
                .unwrap_or_default()
        });
    }
    Ok(())
}

/// `_lumen_drain_microtasks` — a no-op under V8, kept so the global exists.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_microtask_drain(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
) -> JsResult<()> {
    // ── Microtask drain ─────────────────────────────────────────────────────
    // TODO(v8-s3): needs isolate access — draining V8's microtask queue requires
    // `scope.perform_microtask_checkpoint()` on the isolate, which compat-layer
    // closures (JsValue-level only) cannot reach. Stubbed as a no-op so the global
    // exists; V8 auto-runs microtasks after each script/task by default so this
    // primitive (only used to force-flush in QuickJS unit tests) is not required
    // for correctness under V8. Revisit if a future slice needs manual draining.
    reg!(scope, ctx, store, "_lumen_drain_microtasks", move || {});
    Ok(())
}

/// Web Crypto and SubtleCrypto — and, sharing the region, Trusted Types, `chrome.runtime` and CSS Typed OM.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]
pub(crate) fn install_crypto_and_typed_om(
    scope: &mut v8::PinScope<'_, '_>,
    ctx: v8::Local<'_, v8::Context>,
    store: &mut Vec<OwnedNativeFn>,
    doc: Arc<Mutex<lumen_dom::Document>>,
    dom_dirty: Arc<AtomicBool>,
    flush_stale: Arc<AtomicBool>,
    dom_touched: Arc<Mutex<DomTouched>>,
    computed_styles: Arc<Mutex<HashMap<u32, lumen_layout::StyleMap>>>,
    custom_properties: Arc<Mutex<CustomPropertySnapshot>>,
    flush: FlushHandles,
    custom_props_needed: Arc<AtomicBool>,
) -> JsResult<()> {
    // ── Web Crypto API ──────────────────────────────────────────────────────
    {
        // `_lumen_get_random_bytes`, `_lumen_sha_digest` and the `_lumen_subtle_*` family are
        // shared with every worker flavour (BUG-1688) — see `crate::web_crypto_natives`.
        for (name, native) in crate::web_crypto_natives::web_crypto_natives() {
            register_v8_native(scope, ctx, store, name, native)?;
        }

        // Compression Streams codecs (`CompressionStream` /
        // `DecompressionStream`). Stateful and keyed by an opaque handle
        // because the spec compresses/decompresses per chunk — the one-shot
        // `bytes -> bytes` pair these replaced had nowhere to keep the codec
        // between chunks, so nothing was decoded until `writer.close()`
        // (BUG-846). Status-byte protocol: `crate::compression`.
        reg!(scope, ctx, store, "_lumen_cs_new", |format: String, decompress: bool| -> f64 {
            f64::from(crate::compression::cs_new(&format, decompress))
        });
        reg!(scope, ctx, store, "_lumen_cs_push", |handle: f64, data: Vec<u8>| -> Vec<u8> {
            crate::compression::cs_push(handle as u32, &data)
        });
        reg!(scope, ctx, store, "_lumen_cs_finish", |handle: f64| -> Vec<u8> {
            crate::compression::cs_finish(handle as u32)
        });
        reg!(scope, ctx, store, "_lumen_cs_free", |handle: f64| {
            crate::compression::cs_free(handle as u32);
        });
    }

    // Trusted Types API: trustedTypes.createPolicy(), TrustedHTML/Script/ScriptURL
    // (S12b-24-trusted-types) The shim itself is plain JS (`TRUSTED_TYPES_SHIM`, no
    // rquickjs-specific API), so it's evaluated inline alongside `WEB_API_SHIM` further
    // down in this function rather than reusing `crate::trusted_types::install_trusted_types_bindings`
    // (that helper takes an `rquickjs::Ctx` and stays QuickJS-only).

    // D-6: Extension system — chrome.runtime.sendMessage() native binding.
    // Phase 0: no-op; the message is logged to stderr for debugging.
    // Phase 1: shell wires a real IPC channel between content scripts and extension background.
    reg!(scope, ctx, store, "_lumen_chrome_runtime_send_message", |msg: String| {
        let _ = msg;
    });

    // CSS Typed OM API: element.attributeStyleMap / computedStyleMap()
    //
    // BUG-387: the two maps have **separate** backing bindings on purpose.
    // `attributeStyleMap` reflects only the inline `style=""` attribute (that is
    // what the spec says a mutable `StylePropertyMap` is), while
    // `computedStyleMap()` must answer from the cascade — it reads the same
    // `computed_styles` / `custom_properties` snapshots as
    // `window.getComputedStyle` (`_lumen_get_computed_style`,
    // `_lumen_get_custom_property` above), never the inline attribute.
    {
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_style_property", move |nid: u32, prop: String| -> String {
            if let Ok(doc) = d.lock() {
                // BUG-1031-class: stale/foreign NodeId — degrade instead of panicking
                // (same guard as `_lumen_get_tag_name`, BUG-986/BUG-1024).
                if let Some(node) = doc.try_get(NodeId::from_raw(nid))
                    && let Some(style_attr) = node.get_attr("style")
                {
                    let parsed = _parse_style_string(style_attr);
                    return parsed.get(&_css_property_key(&prop)).cloned().unwrap_or_default();
                }
            }
            String::new()
        });
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_set_style_property", move |nid: u32, prop: String, val: String| {
            if let Ok(mut doc) = d.lock() {
                let node_id = NodeId::from_raw(nid);
                // BUG-1031-class: stale/foreign NodeId — no-op instead of panicking.
                if doc.try_get(node_id).is_none() {
                    return;
                }
                let old_style = doc.get(node_id).get_attr("style").map(|s| s.to_string());
                let mut parsed = if let Some(style) = old_style.as_deref() {
                    _parse_style_string(style)
                } else {
                    std::collections::HashMap::new()
                };
                parsed.insert(_css_property_key(&prop), val);
                let css_text = _serialize_style_map(&parsed);
                set_attribute(&mut doc, node_id, "style", &css_text);
                if old_style.as_deref() != Some(css_text.as_str()) {
                    record_dom_touch_attr(&touched, node_id, "style", None);
                }
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        });
        let d = Arc::clone(&doc);
        let dirty = Arc::clone(&dom_dirty);
        let stale = Arc::clone(&flush_stale);
        let touched = Arc::clone(&dom_touched);
        reg!(scope, ctx, store, "_lumen_delete_style_property", move |nid: u32, prop: String| {
            if let Ok(mut doc) = d.lock() {
                let node_id = NodeId::from_raw(nid);
                // BUG-1031-class: stale/foreign NodeId — no-op instead of panicking.
                if doc.try_get(node_id).is_none() {
                    return;
                }
                let old_style = doc.get(node_id).get_attr("style").map(|s| s.to_string());
                let mut parsed = if let Some(style) = old_style.as_deref() {
                    _parse_style_string(style)
                } else {
                    std::collections::HashMap::new()
                };
                parsed.remove(&_css_property_key(&prop));
                let css_text = _serialize_style_map(&parsed);
                if css_text.is_empty() {
                    remove_attribute(&mut doc, node_id, "style");
                } else {
                    set_attribute(&mut doc, node_id, "style", &css_text);
                }
                let new_style = if css_text.is_empty() { None } else { Some(css_text.as_str()) };
                if old_style.as_deref() != new_style {
                    record_dom_touch_attr(&touched, node_id, "style", None);
                }
                dirty.store(true, Ordering::Relaxed);
                stale.store(true, Ordering::Relaxed);
            }
        });
        // No `_lumen_has_style_property` here any more (BUG-387): `has()` is
        // now `get() !== undefined` on both maps, which is what §6.1 says it
        // means and keeps the two answers from ever disagreeing. The old native
        // answered a `contains_key` over the inline attribute and was reachable
        // from the inline map only — exactly the kind of second reader this bug
        // was about.
        //
        // Declarations of the inline `style=""` attribute, as a JSON array of
        // `[property, value]` pairs sorted by property name — the iteration
        // source of `attributeStyleMap`. Used to return the literal `"[]"`
        // (BUG-387): the map's `entries()`/`keys()`/`values()` were dead, and
        // dead in a way that threw, since the JS shim called `.entries()` on
        // that *string*.
        let d = Arc::clone(&doc);
        reg!(scope, ctx, store, "_lumen_get_style_entries", move |nid: u32| -> String {
            let mut pairs: Vec<(String, String)> = Vec::new();
            if let Ok(doc) = d.lock() {
                // BUG-1031-class: stale/foreign NodeId — degrade instead of panicking.
                if let Some(node) = doc.try_get(NodeId::from_raw(nid))
                    && let Some(style_attr) = node.get_attr("style")
                {
                    pairs = _parse_style_string(style_attr).into_iter().collect();
                }
            }
            _style_entries_to_json(pairs)
        });
        // CSSOM-9 (BUG-472): `computedStyleMap().get(prop)` — the *computed*
        // value, where `_lumen_get_computed_style` answers the resolved one.
        // The snapshot keeps the two apart only for the geometry properties
        // layout replaced with used px values (`COMPUTED_VALUE_KEY_PREFIX`);
        // every other property's computed value is its resolved value.
        {
            let cs = Arc::clone(&computed_styles);
            let flush = flush.clone();
            let needed = Arc::clone(&flush.computed_styles_needed);
            reg!(scope, ctx, store, "_lumen_get_computed_value", move |nid: u32, prop: String| -> String {
                needed.store(true, Ordering::Relaxed);
                flush.maybe_flush();
                let map = cs.lock().unwrap_or_else(|e| e.into_inner());
                let Some(m) = map.get(&nid) else { return String::new() };
                if prop.starts_with(lumen_layout::COMPUTED_VALUE_KEY_PREFIX) {
                    return String::new();
                }
                m.get(&format!("{}{prop}", lumen_layout::COMPUTED_VALUE_KEY_PREFIX))
                    .or_else(|| m.get(&prop))
                    .cloned()
                    .unwrap_or_default()
            });
        }
        // BUG-1293: the `transform` function list a box carries next to its resolved
        // `matrix()` (`TRANSFORM_LIST_KEY`), the value CSS Transitions/Animations interpolate.
        {
            let cs = Arc::clone(&computed_styles);
            let flush = flush.clone();
            let needed = Arc::clone(&flush.computed_styles_needed);
            reg!(scope, ctx, store, "_lumen_get_transform_list", move |nid: u32| -> String {
                needed.store(true, Ordering::Relaxed);
                flush.maybe_flush();
                let map = cs.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&nid)
                    .and_then(|m| m.get(lumen_layout::TRANSFORM_LIST_KEY))
                    .cloned()
                    .unwrap_or_default()
            });
        }
        // BUG-1293: whether the frame loop's scheduler wrote this property's value (a live
        // CSS transition/animation the Rust side drives) — the JS overlay then stands aside.
        {
            let cs = Arc::clone(&computed_styles);
            reg!(scope, ctx, store, "_lumen_computed_is_animated", move |nid: u32, prop: String| -> bool {
                let map = cs.lock().unwrap_or_else(|e| e.into_inner());
                map.get(&nid).is_some_and(|m| m.get(&lumen_layout::animated_marker_key(&prop)).is_some())
            });
        }
        // Iteration source of both `getComputedStyle()` (`computed == false`:
        // resolved values) and `computedStyleMap()` (`computed == true`:
        // computed values, CSSOM-9) — standard properties plus this node's
        // resolved custom properties (BUG-732 keeps the latter in their own
        // `Arc`-shared map, so they are merged here rather than stored per
        // node).
        let cs = Arc::clone(&computed_styles);
        let cp = Arc::clone(&custom_properties);
        let computed_styles_needed_for_entries = Arc::clone(&flush.computed_styles_needed);
        reg!(scope, ctx, store, "_lumen_get_computed_style_entries", move |nid: u32, computed: bool| -> String {
            // BUG-935 S43/S44: `computedStyleMap()` merges custom properties
            // into its answer (below) and is itself a `computed_styles` read,
            // so both "needed" flags must be set here.
            custom_props_needed.store(true, Ordering::Relaxed);
            computed_styles_needed_for_entries.store(true, Ordering::Relaxed);
            // CSSOM-4/BUG-493: same same-tick staleness as `getComputedStyle`
            // itself — `computedStyleMap()` reads the identical snapshot.
            flush.maybe_flush();
            let mut pairs: Vec<(String, String)> = Vec::new();
            if let Ok(map) = cs.lock()
                && let Some(m) = map.get(&nid)
            {
                let prefix = lumen_layout::COMPUTED_VALUE_KEY_PREFIX;
                pairs.extend(m.iter().filter(|(k, _)| !k.starts_with(prefix)).map(|(k, v)| {
                    let v = if computed { m.get(&format!("{prefix}{k}")).unwrap_or(v) } else { v };
                    (k.to_owned(), v.clone())
                }));
            }
            if let Ok(map) = cp.lock()
                && let Some(m) = map.get(&nid)
            {
                // A custom property that could not be resolved is published
                // with an empty value (guaranteed-invalid); the Typed OM map
                // has nothing to hand out for it, so it is not an entry.
                pairs.extend(
                    m.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.clone(), v.clone())),
                );
            }
            _style_entries_to_json(pairs)
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::value_has_empty_env_call;

    #[test]
    fn empty_env_call_detected() {
        assert!(value_has_empty_env_call("env()"));
        assert!(value_has_empty_env_call("env(  )"));
        assert!(value_has_empty_env_call("background: env()"));
    }

    #[test]
    fn non_empty_env_call_not_flagged() {
        assert!(!value_has_empty_env_call("env(test)"));
        assert!(!value_has_empty_env_call("env(test, 10px)"));
        assert!(!value_has_empty_env_call("foobar(env(test))"));
        assert!(!value_has_empty_env_call("env(test, )"));
        assert!(!value_has_empty_env_call("env(test,)"));
        assert!(!value_has_empty_env_call("ENV(test)"));
        assert!(!value_has_empty_env_call("red"));
    }
}
