//! HTMLAudioElement JS bindings — Phase 1 (real audio playback via `AudioPlaybackProvider`).
//!
//! Upgrades the Phase 0 stub to drive actual audio playback through the platform
//! backend installed by the shell (`lumen_shell::platform::audio_player::PlatformAudioPlayer`).
//!
//! # Architecture
//!
//! Each `<audio>` DOM element gets a unique `handle` (u64) allocated from the
//! `AudioPlaybackProvider`.  All audio operations reference this handle.  The handle
//! is freed when the element's JS wrapper is finalized (GC'd).
//!
//! The JS shim calls `__lumen_audio_load(handle, url_string)` which triggers
//! background loading in the shell.  JS polls `__lumen_audio_ready_state(handle)`
//! on the shared `globalThis._lumen_media_pumps` registry (BUG-1033 — driven by
//! the host's per-tick pump, same fixed page-wide order as `WebSocket`/`EventSource`,
//! not an independent `setInterval` racing the decoder thread's real response
//! time) until the audio is decoded (readyState ≥ 4 = HAVE_ENOUGH_DATA), then
//! fires the loadedmetadata / loadeddata / canplay / canplaythrough sequence.
//!
//! # Registered native bindings
//!
//! | Name | Signature | Description |
//! |---|---|---|
//! | `__lumen_audio_alloc` | `() → f64` | Allocate a new handle |
//! | `__lumen_audio_free` | `(handle: f64)` | Release a handle |
//! | `__lumen_audio_load` | `(handle: f64, url: String)` | Start background load |
//! | `__lumen_audio_play` | `(handle: f64)` | Start/resume playback |
//! | `__lumen_audio_pause` | `(handle: f64)` | Pause |
//! | `__lumen_audio_stop` | `(handle: f64)` | Stop + reset |
//! | `__lumen_audio_seek` | `(handle: f64, secs: f64)` | Seek |
//! | `__lumen_audio_set_volume` | `(handle: f64, vol: f64)` | Set volume |
//! | `__lumen_audio_set_rate` | `(handle: f64, rate: f64)` | Set playback rate |
//! | `__lumen_audio_current_time` | `(handle: f64) → f64` | Current position (s) |
//! | `__lumen_audio_duration` | `(handle: f64) → f64` | Duration (NaN if unknown) |
//! | `__lumen_audio_paused` | `(handle: f64) → bool` | Is paused? |
//! | `__lumen_audio_ended` | `(handle: f64) → bool` | Has ended? |
//! | `__lumen_audio_ready_state` | `(handle: f64) → f64` | W3C readyState (0–4) |
//! | `__lumen_audio_has_error` | `(handle: f64) → bool` | Had load/decode error? |
//! | `__lumen_audio_can_play_type` | `(mime: String) → String` | canPlayType probe |
//! | `__lumen_audio_ui_sync` | `(nid: f64, pos_s: f64, dur_s: f64, paused: bool, now_ms: f64)` | BUG-1719: write provider state into the shared playback store the UA media panel renders |

use std::sync::{Arc, OnceLock, RwLock};

use lumen_core::ext::AudioPlaybackProvider;

// ── Provider registry ─────────────────────────────────────────────────────────

static PROVIDER: OnceLock<RwLock<Option<Arc<dyn AudioPlaybackProvider>>>> = OnceLock::new();

fn provider_lock() -> &'static RwLock<Option<Arc<dyn AudioPlaybackProvider>>> {
    PROVIDER.get_or_init(|| RwLock::new(None))
}

/// Install the platform audio playback backend.
///
/// Must be called once by the shell before any JS context is created.
/// Thread-safe; subsequent calls replace the previous provider.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub fn set_audio_playback_provider(p: Arc<dyn AudioPlaybackProvider>) {
    *provider_lock().write().unwrap() = Some(p);
}

#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn get_provider() -> Option<Arc<dyn AudioPlaybackProvider>> {
    provider_lock().read().unwrap().clone()
}

/// Install `HTMLAudioElement` Phase 1 bindings into a V8 runtime (Ph3 V8
/// migration S5-S7 batch 3; the rquickjs twin was removed in S12b-B21):
/// state is the process-global [`AudioPlaybackProvider`] (installed once via
/// `set_audio_playback_provider`, backend-agnostic), so no new
/// `V8JsRuntime` plumbing is needed — each native captures its own
/// `get_provider()` clone. The JS shim is unchanged.
///
/// Must be called **after** `v8_runtime.rs::install_dom`.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_audio_element_bindings_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
) -> lumen_core::JsResult<()> {
    use crate::v8_compat::{into_v8_fn0, into_v8_fn1, into_v8_fn2, into_v8_fn5};
    use crate::video_gif_store::get_video_gif_store;
    use lumen_core::ext::JsRuntime as _;

    {
        let p = get_provider();
        let alloc = into_v8_fn0(move || -> f64 { p.as_ref().map_or(0.0, |p| p.alloc_handle() as f64) });
        rt.register_native("__lumen_audio_alloc", alloc)?;
    }

    {
        let p = get_provider();
        let free = into_v8_fn1(move |handle: f64| {
            if let Some(p) = &p {
                p.free_handle(handle as u64);
            }
        });
        rt.register_native("__lumen_audio_free", free)?;
    }

    {
        let p = get_provider();
        let load = into_v8_fn2(move |handle: f64, url: String| {
            if let Some(p) = &p {
                p.load(handle as u64, &url);
            }
        });
        rt.register_native("__lumen_audio_load", load)?;
    }

    {
        let p = get_provider();
        let play = into_v8_fn1(move |handle: f64| {
            if let Some(p) = &p {
                p.play(handle as u64);
            }
        });
        rt.register_native("__lumen_audio_play", play)?;
    }

    {
        let p = get_provider();
        let pause = into_v8_fn1(move |handle: f64| {
            if let Some(p) = &p {
                p.pause(handle as u64);
            }
        });
        rt.register_native("__lumen_audio_pause", pause)?;
    }

    {
        let p = get_provider();
        let stop = into_v8_fn1(move |handle: f64| {
            if let Some(p) = &p {
                p.stop(handle as u64);
            }
        });
        rt.register_native("__lumen_audio_stop", stop)?;
    }

    {
        let p = get_provider();
        let seek = into_v8_fn2(move |handle: f64, secs: f64| {
            if let Some(p) = &p {
                p.seek(handle as u64, secs);
            }
        });
        rt.register_native("__lumen_audio_seek", seek)?;
    }

    {
        let p = get_provider();
        let set_volume = into_v8_fn2(move |handle: f64, vol: f64| {
            if let Some(p) = &p {
                p.set_volume(handle as u64, vol);
            }
        });
        rt.register_native("__lumen_audio_set_volume", set_volume)?;
    }

    {
        let p = get_provider();
        let set_rate = into_v8_fn2(move |handle: f64, rate: f64| {
            if let Some(p) = &p {
                p.set_playback_rate(handle as u64, rate);
            }
        });
        rt.register_native("__lumen_audio_set_rate", set_rate)?;
    }

    {
        let p = get_provider();
        let current_time = into_v8_fn1(move |handle: f64| -> f64 {
            p.as_ref().map_or(0.0, |p| p.current_time(handle as u64))
        });
        rt.register_native("__lumen_audio_current_time", current_time)?;
    }

    {
        let p = get_provider();
        let duration = into_v8_fn1(move |handle: f64| -> f64 {
            p.as_ref().map_or(f64::NAN, |p| p.duration(handle as u64))
        });
        rt.register_native("__lumen_audio_duration", duration)?;
    }

    {
        let p = get_provider();
        let paused = into_v8_fn1(move |handle: f64| -> bool {
            p.as_ref().is_none_or(|p| p.is_paused(handle as u64))
        });
        rt.register_native("__lumen_audio_paused", paused)?;
    }

    {
        let p = get_provider();
        let ended = into_v8_fn1(move |handle: f64| -> bool {
            p.as_ref().is_some_and(|p| p.is_ended(handle as u64))
        });
        rt.register_native("__lumen_audio_ended", ended)?;
    }

    {
        let p = get_provider();
        let ready_state = into_v8_fn1(move |handle: f64| -> f64 {
            p.as_ref().map_or(0.0, |p| p.ready_state(handle as u64) as f64)
        });
        rt.register_native("__lumen_audio_ready_state", ready_state)?;
    }

    {
        let p = get_provider();
        let has_error = into_v8_fn1(move |handle: f64| -> bool {
            p.as_ref().is_some_and(|p| p.has_error(handle as u64))
        });
        rt.register_native("__lumen_audio_has_error", has_error)?;
    }

    {
        let p = get_provider();
        let can_play_type = into_v8_fn1(move |mime: String| -> String {
            let audio_side = match p.as_ref() {
                Some(p) => p.can_play_type(&mime),
                None => lumen_core::ext::audio_can_play_type(&mime),
            };
            crate::video_gif_store::can_play_type_union(&mime, audio_side).to_owned()
        });
        rt.register_native("__lumen_audio_can_play_type", can_play_type)?;
    }

    // BUG-1719: write-through of provider-backed `<audio>` state into the
    // shared playback store the shell's UA media panel renders from. The
    // shell never opens a decode session for `<audio>` (its `playback`
    // entries come from video decode sessions only), so without this the
    // panel shows a paused 0:00 stub for the whole life of the element. The
    // shim calls it from the pump/tupdate ticks it already runs; `now_ms`
    // anchors/re-anchors the play epoch exactly like the `__lumen_video_*`
    // natives do for video.
    {
        let sync = into_v8_fn5(
            move |nid: f64, pos_s: f64, dur_s: f64, paused: bool, now_ms: f64| {
                let Some(s) = get_video_gif_store() else {
                    return;
                };
                let nid = nid as u32;
                let now = now_ms.max(0.0) as u64;
                let pos_ms = (pos_s * 1000.0).max(0.0) as u64;
                let dur_ms = if dur_s.is_finite() && dur_s > 0.0 {
                    (dur_s * 1000.0) as u64
                } else {
                    0
                };
                let mut pb = s.playback.lock().unwrap_or_else(|e| e.into_inner());
                let e = pb.entry(nid).or_insert_with(|| crate::video_gif_store::VideoPlaybackState {
                    paused: true,
                    position_ms: 0,
                    play_epoch_ms: None,
                    cycle_ms: 0,
                    // `loop_count: 0` would read as an infinite duration to
                    // `duration_secs()`; one finite cycle matches `<audio>`.
                    loop_count: 1,
                    width: 0,
                    height: 0,
                });
                if dur_ms > 0 {
                    e.cycle_ms = dur_ms;
                }
                let was_paused = e.paused;
                // The provider is the authoritative clock for `<audio>` (loop
                // wrap, buffering stalls): the store just mirrors its position
                // and interpolates from the sync instant between syncs.
                e.position_ms = pos_ms;
                e.play_epoch_ms = if paused { None } else { Some(now) };
                e.paused = paused;
                drop(pb);
                // A paused element syncs on every pump tick with unchanged
                // values — waking the shell's redraw each time would keep the
                // whole page repainting forever. Wake only on a pause↔play
                // transition, or while playing (the panel clock advances).
                if paused != was_paused || !paused {
                    s.note_playback_change(now_ms);
                }
            },
        );
        rt.register_native("__lumen_audio_ui_sync", sync)?;
    }

    rt.eval(AUDIO_ELEMENT_SHIM)?;
    Ok(())
}

// ── JavaScript shim ───────────────────────────────────────────────────────────

/// HTMLAudioElement Phase 1 shim.
///
/// Uses `__lumen_audio_*` native bindings for real playback; falls back
/// gracefully when the provider is absent (headless/CI mode — same as Phase 0).
#[cfg(feature = "v8-backend")]
const AUDIO_ELEMENT_SHIM: &str = r#"(function() {
  'use strict';

  // BUG-1033: shared synchronous pump registry for media load/error polling.
  // Replaces independent per-element `setInterval` timers, whose completion
  // order raced the real wall-clock response time of the background decoder
  // thread instead of following a deterministic, page-wide order. Every
  // registered entry runs once per host-driven event-loop tick (the same
  // tick that already drives `_lumen_pump_websockets`/`_lumen_pump_sse`), in
  // the fixed order elements registered — never independently of each other.
  // `video_element.js` shares this same registry (defined once, whichever
  // shim loads first).
  if (!__lumen_C._lumen_media_pumps) {
    __lumen_C._lumen_media_pumps = [];
    __lumen_C._lumen_pump_media = function() {
      var arr = __lumen_C._lumen_media_pumps;
      for (var i = arr.length - 1; i >= 0; i--) {
        var keep;
        try { keep = arr[i](); } catch (e) { keep = false; }
        if (keep === false) { arr.splice(i, 1); }
      }
    };
  }

  // PRISM-21: mirrors the autoplay site-permission gate in `video_element.js`
  // («defined once, whichever shim loads first»). Blocked `autoplay` starts
  // queue a resume hook the shell's #autoplayBar «Запустить вручную» replays.
  // Same host rule as the video shim: the internal container `__lumen_C`
  // (census-safe, exists in bare runtimes).
  if (typeof __lumen_C.__lumen_media_autoplay !== 'function') {
    __lumen_C.__lumen_media_autoplay = function(el, start) {
      var blocked = typeof _lumen_gesture_required === 'function'
        && _lumen_gesture_required(String(location.origin), 'autoplay');
      if (!blocked) { start(); return; }
      if (el.__lumenAutoplayHooked) return;
      el.__lumenAutoplayHooked = true;
      (__lumen_C.__lumenAutoplayHooks = __lumen_C.__lumenAutoplayHooks || []).push(start);
      if (typeof _lumen_autoplay_blocked === 'function') {
        _lumen_autoplay_blocked(String(location.origin));
      }
    };
  }

  var HAS_PROVIDER = (typeof __lumen_audio_alloc === 'function');
  var TUPDATE_MS   = 250;  // timeupdate interval

  function fireEvent(el, name) {
    try {
      var ev = new Event(name, { bubbles: false, cancelable: false });
      el.dispatchEvent(ev);
    } catch(e) {}
  }

  // Page time origin for the playback-store clock (`video_element.js` uses
  // the same definition; `VideoGifStore` anchors play epochs to it).
  function nowMs() {
    return (typeof performance !== 'undefined' && performance.now)
      ? performance.now()
      : Date.now();
  }

  function patchAudioElement(el) {
    if (el.__lumen_audio_patched) return;
    el.__lumen_audio_patched = true;

    var _handle  = HAS_PROVIDER ? __lumen_audio_alloc() : 0;
    var _src     = (el.getAttribute && el.getAttribute('src')) || '';
    // HTML LS §4.8.11: DOMString, empty until the resource selection
    // algorithm has picked a URL — never `undefined`. Mirrors
    // `video_element.js`'s `_currentSrc` (set from `startFetch`, ahead of
    // the media-src CSP gate so a blocked candidate still names itself).
    var _currentSrc = '';
    var _volume  = 1.0;
    var _muted   = !!(el.hasAttribute && el.hasAttribute('muted'));
    var _loop    = !!(el.hasAttribute && el.hasAttribute('loop'));
    var _autoplay= !!(el.hasAttribute && el.hasAttribute('autoplay'));
    var _rate    = 1.0;
    var _loadStarted  = false;
    var _loadGen      = 0;
    var _tupdateTimer = null;
    // BUG-925: URL a deferred `loading="lazy"` load is waiting on, or null
    // when nothing is pending. Guards against a stale IntersectionObserver
    // callback (superseded by a newer `src`/`load()`) firing `startLoadNow`
    // out of order.
    var _pendingLazyUrl = null;

    // ── loading ──────────────────────────────────────────────────────────────

    // HTML LS §4.8.11 media lazy-loading: `loading="lazy"` defers resource
    // selection until the element is both "being rendered" (connected, not
    // `hidden`/`display:none`, and — `<audio>` only — carries `controls`;
    // BUG-925) and intersects the viewport. Checked by attribute rather than
    // the `loading` IDL getter so a bare `setAttribute`/`removeAttribute`
    // (bypassing the property) is honoured too.
    function startLoad(url) {
      if (!url) return;
      var loadingAttr = (el.getAttribute && el.getAttribute('loading')) || '';
      if (String(loadingAttr).toLowerCase() !== 'lazy') { startLoadNow(url); return; }
      _pendingLazyUrl = url;
      _lumen_defer_lazy_media_load(el, function() {
        if (_pendingLazyUrl !== url) return; // superseded
        if (!_lumen_media_is_rendered(el, /* requiresControls */ true)) return; // stays pending
        _pendingLazyUrl = null;
        startLoadNow(url);
      });
    }

    // Force a deferred load to start now, bypassing the IntersectionObserver
    // wait — HTML LS: switching `loading` away from `lazy` (property,
    // `setAttribute`, or `removeAttribute`) starts the resource selection
    // algorithm immediately if one was pending.
    function _resumeLazyLoadNow() {
      if (_pendingLazyUrl === null) return;
      var url = _pendingLazyUrl;
      _pendingLazyUrl = null;
      _lumen_cancel_lazy_media_load(el);
      startLoadNow(url);
    }

    function startLoadNow(url) {
      if (!HAS_PROVIDER || !url) return;
      // A load already in flight must not keep polling for the url it was
      // started with: bumping the generation makes the previous pump entry's
      // `_myLoadGen !== _loadGen` check drop it on its next turn instead of
      // going on firing events for a resource nobody is waiting for any more.
      _loadGen++;
      _loadStarted = true;
      // HTML §4.8.11.5 fires each of these ONCE per load.  The readyState the
      // provider reports is a level, not an edge, so every tick above a
      // threshold would re-announce it — 40 `loadedmetadata` events for a
      // resource that takes two seconds to arrive.
      var _fired = {};
      function fireOnce(name) {
        if (_fired[name]) return;
        _fired[name] = true;
        fireEvent(el, name);
      }
      // GAP-CSPENF срез 17: `media-src`/`default-src` gate, checked before
      // `__lumen_audio_load` — that binding spawns a background fetch thread in
      // the shell (`PlatformAudioPlayer::load` → `fetch_audio_bytes`), so this
      // is the last synchronous point at which nothing has been requested yet,
      // the same reason срез 12's `sendBeacon` gate sits ahead of its
      // `thread::spawn`. The URL is resolved against the document base for the
      // check: a policy must be matched against an absolute URL to mean
      // anything.
      var _abs = url;
      if (typeof _url_resolve === 'function' && typeof _lumen_document_base_url === 'function') {
        try { var _r = _url_resolve(url, _lumen_document_base_url()); if (_r) _abs = String(_r); }
        catch (e) {}
      }
      _currentSrc = _abs;
      // GAP-CSPENF срез 51: `upgrade-insecure-requests` rewrite, ahead of the
      // `media-src` check per [UIR] §4.1 step 5 before step 6 — same order
      // every other producer uses. `PlatformAudioPlayer::load` has no CSP
      // context of its own (unlike `<video>`'s GIF path, which the shell
      // upgrades natively in `tick_video_gifs`), so this is the one rewrite
      // that has to happen JS-side. Fixes as a side effect the loader's prior
      // "handed the raw attribute" limitation: `__lumen_audio_load` below now
      // gets the resolved, possibly-upgraded absolute URL instead.
      if (typeof _lumen_upgrade_insecure_url === 'function') {
        try { _abs = _lumen_upgrade_insecure_url(_abs); } catch (e) {}
      }
      if (typeof _lumen_check_media_src === 'function' && !_lumen_check_media_src(_abs)) {
        if (typeof _lumen_fire_media_src_violation === 'function') {
          _lumen_fire_media_src_violation(_lumen_media_src_last_csp_block());
        }
        // HTML §4.8.11.5 still owes the page a `loadstart` before the failure —
        // the load algorithm did start, it is the resource fetch that did not.
        fireEvent(el, 'loadstart');
        setTimeout(function() { fireOnce('error'); }, 0);
        return;
      }
      __lumen_audio_load(_handle, _abs);
      fireEvent(el, 'loadstart');
      fireEvent(el, 'progress');

      // BUG-1033: registered on the shared media pump instead of an
      // independent `setInterval` — every media element on the page is
      // polled in the same fixed order on the same host-driven tick, so the
      // relative order of `error`/`canplaythrough` across elements (and thus
      // the resulting `unhandledrejection` timing) no longer depends on the
      // real wall-clock response time of each element's background decoder.
      function pollLoad() {
        if (__lumen_audio_has_error(_handle)) {
          fireOnce('error');
          return false;
        }
        var rs = __lumen_audio_ready_state(_handle);
        if (rs >= 1) { fireOnce('durationchange'); fireOnce('loadedmetadata'); }
        if (rs >= 2) { fireOnce('loadeddata'); }
        if (rs >= 3) { fireOnce('canplay'); }
        if (rs >= 4) {
          fireOnce('canplaythrough');
          if (_autoplay) __lumen_C.__lumen_media_autoplay(el, function() { el.play(); });
          return false;
        }
        return true;
      }
      var _myLoadGen = _loadGen;
      __lumen_C._lumen_media_pumps.push(function() {
        if (_myLoadGen !== _loadGen) return false;
        var keep = pollLoad();
        // BUG-1719: the panel reads the shared store; mirror provider state
        // on the same cadence the pump already polls.
        syncPanelStore();
        return keep;
      });
    }

    // ── timeupdate loop ──────────────────────────────────────────────────────

    function startTupdate() {
      if (_tupdateTimer !== null) return;
      _tupdateTimer = setInterval(function() {
        if (!HAS_PROVIDER || __lumen_audio_paused(_handle)) {
          clearInterval(_tupdateTimer); _tupdateTimer = null; return;
        }
        fireEvent(el, 'timeupdate');
        syncPanelStore();
        if (__lumen_audio_ended(_handle)) {
          clearInterval(_tupdateTimer); _tupdateTimer = null;
          fireEvent(el, 'ended');
          if (_loop) { __lumen_audio_seek(_handle, 0); __lumen_audio_play(_handle); startTupdate(); }
        }
      }, TUPDATE_MS);
    }

    // ── properties ──────────────────────────────────────────────────────────

    Object.defineProperty(el, 'src', {
      get: function() { return _src; },
      set: function(v) {
        var s = String(v || '');
        if (s === _src && _loadStarted) return;
        _src = s; _loadStarted = false;
        if (el.setAttribute) el.setAttribute('src', _src);
        if (_src) startLoad(_src);
      },
      configurable: true,
    });

    Object.defineProperty(el, 'currentSrc', {
      get: function() { return _currentSrc; },
      configurable: true,
    });

    Object.defineProperty(el, 'currentTime', {
      get: function() { return HAS_PROVIDER ? __lumen_audio_current_time(_handle) : 0; },
      set: function(v) {
        if (HAS_PROVIDER) __lumen_audio_seek(_handle, Number(v) || 0);
        fireEvent(el, 'seeking'); fireEvent(el, 'seeked');
      },
      configurable: true,
    });

    Object.defineProperty(el, 'duration', {
      get: function() {
        if (!HAS_PROVIDER) return Infinity;
        var d = __lumen_audio_duration(_handle);
        return isNaN(d) ? Infinity : d;
      },
      configurable: true,
    });

    Object.defineProperty(el, 'paused', {
      get: function() { return HAS_PROVIDER ? __lumen_audio_paused(_handle) : true; },
      configurable: true,
    });

    Object.defineProperty(el, 'ended', {
      get: function() { return HAS_PROVIDER ? __lumen_audio_ended(_handle) : false; },
      configurable: true,
    });

    Object.defineProperty(el, 'readyState', {
      get: function() { return HAS_PROVIDER ? __lumen_audio_ready_state(_handle) : 4; },
      configurable: true,
    });

    Object.defineProperty(el, 'networkState', {
      get: function() {
        if (!HAS_PROVIDER) return 0;
        var rs = __lumen_audio_ready_state(_handle);
        return rs === 0 ? 0 : rs >= 4 ? 1 : 2;
      },
      configurable: true,
    });

    Object.defineProperty(el, 'error', {
      get: function() {
        if (HAS_PROVIDER && __lumen_audio_has_error(_handle))
          return { code: 4, message: 'MEDIA_ERR_SRC_NOT_SUPPORTED' };
        return null;
      },
      configurable: true,
    });

    Object.defineProperty(el, 'volume', {
      get: function() { return _volume; },
      set: function(v) {
        var n = Number(v);
        if (isNaN(n) || n < 0 || n > 1) throw new RangeError('volume must be between 0 and 1');
        _volume = n;
        if (HAS_PROVIDER) __lumen_audio_set_volume(_handle, _muted ? 0 : _volume);
        fireEvent(el, 'volumechange');
      },
      configurable: true,
    });

    Object.defineProperty(el, 'muted', {
      get: function() { return _muted; },
      set: function(v) {
        _muted = !!v;
        if (HAS_PROVIDER) __lumen_audio_set_volume(_handle, _muted ? 0 : _volume);
        fireEvent(el, 'volumechange');
      },
      configurable: true,
    });

    // BUG-1719: hooks for the shell's UA media panel (§4.8.11.13), same
    // contract as `video_element.js` — the panel press never reaches the
    // DOM, so it drives the element through these; every hook goes through
    // the same property/method a script would call, keeping the provider,
    // the element model and the events in sync.
    el.__lumen_media_ui_toggle = function () {
      if (el.paused) { el.play(); } else { el.pause(); }
    };
    el.__lumen_media_ui_seek = function (s) {
      el.currentTime = Number(s) || 0;
    };
    el.__lumen_media_ui_volume = function (v) {
      el.volume = Math.min(1, Math.max(0, Number(v) || 0));
    };
    el.__lumen_media_ui_muted = function (b) { el.muted = !!b; };

    // BUG-1719: mirror provider-backed state into the shared playback store
    // the shell's media panel reads (`VideoGifStore::playback`, keyed by nid
    // exactly like the video path). The shell never opens a session for
    // `<audio>` — the provider handle lives only here — so without this
    // write-through the panel would render a paused 0:00 stub forever and a
    // panel-initiated play would show a fake running clock with no sound.
    // The engine's pump/tupdate ticks already poll the provider; one extra
    // native call on the same cadence keeps the panel honest (position,
    // duration, pause state — including a provider-side end).
    function syncPanelStore() {
      // The store is keyed by the DOM node id (`b.node.index()` shell-side);
      // a detached stub element (unit-test DOM stub, `new Audio()` before the
      // bindings assign one) has no id yet — nothing to sync.
      if (!HAS_PROVIDER || el.__nid__ === undefined) return;
      if (typeof __lumen_audio_ui_sync !== 'function') return;
      var rs = __lumen_audio_ready_state(_handle);
      if (rs < 1) return;  // no metadata yet — the panel stays on 0:00 / 0:00
      __lumen_audio_ui_sync(
        el.__nid__,
        __lumen_audio_current_time(_handle),
        __lumen_audio_duration(_handle),
        __lumen_audio_paused(_handle),
        nowMs()
      );
    }

    Object.defineProperty(el, 'playbackRate', {
      get: function() { return _rate; },
      set: function(v) {
        _rate = Number(v) || 1.0;
        if (HAS_PROVIDER) __lumen_audio_set_rate(_handle, _rate);
        fireEvent(el, 'ratechange');
      },
      configurable: true,
    });

    Object.defineProperty(el, 'defaultPlaybackRate', {
      get: function() { return 1.0; }, set: function() {},
      configurable: true,
    });

    Object.defineProperty(el, 'controls', {
      get: function() { return !!(el.hasAttribute && el.hasAttribute('controls')); },
      set: function(v) {
        if (v) { if (el.setAttribute) el.setAttribute('controls', ''); }
        else   { if (el.removeAttribute) el.removeAttribute('controls'); }
      },
      configurable: true,
    });

    // BUG-925: `loading` (HTML LS §4.8.11) — enumerated reflected attribute,
    // missing/invalid → 'eager'. Defined as an own accessor (like `src`
    // above) rather than through the shared `_lumen_install_reflection`
    // table so the setter can resume a deferred lazy load; routed through
    // the instance's `setAttribute` override below so a bare
    // `el.setAttribute('loading', …)` gets the same resume check.
    Object.defineProperty(el, 'loading', {
      get: function() {
        var v = el.getAttribute && el.getAttribute('loading');
        if (v === null || v === undefined) return 'eager';
        v = String(v).toLowerCase();
        return v === 'lazy' ? 'lazy' : 'eager';
      },
      set: function(v) { if (el.setAttribute) el.setAttribute('loading', String(v)); },
      configurable: true,
    });

    // `setAttribute`/`removeAttribute` are instance-shadowed (not touched
    // for any other attribute) purely to catch a `loading` change made
    // directly through the attribute API — `audio.removeAttribute('loading')`
    // must resume a deferred load exactly like the `loading` setter above.
    if (el.setAttribute) {
      var _origSetAttribute = el.setAttribute.bind(el);
      el.setAttribute = function(name, value) {
        _origSetAttribute(name, value);
        if (String(name).toLowerCase() === 'loading' && String(value).toLowerCase() !== 'lazy') {
          _resumeLazyLoadNow();
        }
      };
    }
    if (el.removeAttribute) {
      var _origRemoveAttribute = el.removeAttribute.bind(el);
      el.removeAttribute = function(name) {
        _origRemoveAttribute(name);
        if (String(name).toLowerCase() === 'loading') _resumeLazyLoadNow();
      };
    }

    Object.defineProperty(el, 'loop', {
      get: function() { return _loop; },
      set: function(v) { _loop = !!v; },
      configurable: true,
    });

    Object.defineProperty(el, 'autoplay', {
      get: function() { return _autoplay; },
      set: function(v) { _autoplay = !!v; },
      configurable: true,
    });

    Object.defineProperty(el, 'preload', {
      get: function() { return (el.getAttribute && el.getAttribute('preload')) || 'auto'; },
      set: function(v) { if (el.setAttribute) el.setAttribute('preload', String(v)); },
      configurable: true,
    });

    Object.defineProperty(el, 'defaultMuted', {
      get: function() { return !!(el.hasAttribute && el.hasAttribute('muted')); },
      configurable: true,
    });

    Object.defineProperty(el, 'preservesPitch', {
      get: function() { return true; }, set: function() {},
      configurable: true,
    });

    var _emptyRanges = {
      length: 0,
      start: function() { return 0; },
      end:   function() { return 0; },
    };

    Object.defineProperty(el, 'buffered', {
      get: function() {
        if (!HAS_PROVIDER) return _emptyRanges;
        var d = __lumen_audio_duration(_handle);
        if (isNaN(d) || d <= 0) return _emptyRanges;
        return { length: 1, start: function() { return 0; }, end: function() { return d; } };
      },
      configurable: true,
    });

    Object.defineProperty(el, 'seekable', {
      get: function() {
        if (!HAS_PROVIDER) return _emptyRanges;
        var d = __lumen_audio_duration(_handle);
        if (isNaN(d) || d <= 0) return _emptyRanges;
        return { length: 1, start: function() { return 0; }, end: function() { return d; } };
      },
      configurable: true,
    });

    Object.defineProperty(el, 'played', {
      get: function() { return _emptyRanges; },
      configurable: true,
    });

    // ── methods ──────────────────────────────────────────────────────────────

    el.play = function() {
      if (!_loadStarted && _src) startLoad(_src);

      if (!HAS_PROVIDER) {
        fireEvent(el, 'play'); fireEvent(el, 'playing');
        return Promise.resolve();
      }

      // BUG-1033: check error state BEFORE entering the poll loop — the
      // background decoder may have already set the error flag by the time
      // play() is called (e.g. unsupported media type detected during load()),
      // and deferring the reject to a random POLL_MS tick makes the
      // unhandledrejection timing non-deterministic.
      if (__lumen_audio_has_error(_handle)) {
        fireEvent(el, 'error');
        return Promise.reject(new DOMException('Media load failed', 'NotSupportedError'));
      }

      var rs = __lumen_audio_ready_state(_handle);
      if (rs < 4) {
        // Wait for load to complete. BUG-1033: driven by the shared media
        // pump (same fixed per-tick order as `pollLoad` above) instead of an
        // independent `setInterval`; the 10s ceiling is now wall-clock based
        // (`Date.now()`) so it keeps its real-world meaning regardless of how
        // often the host actually ticks the pump.
        return new Promise(function(resolve, reject) {
          var deadline = Date.now() + 10000;
          __lumen_C._lumen_media_pumps.push(function() {
            if (__lumen_audio_has_error(_handle)) {
              reject(new DOMException('Media load failed', 'NotSupportedError'));
              return false;
            }
            if (__lumen_audio_ready_state(_handle) >= 4) {
              __lumen_audio_play(_handle);
              fireEvent(el, 'play'); fireEvent(el, 'playing');
              startTupdate();
              resolve();
              return false;
            }
            if (Date.now() > deadline) {
              reject(new DOMException('Playback timed out', 'NotSupportedError'));
              return false;
            }
            return true;
          });
        });
      }

      __lumen_audio_play(_handle);
      fireEvent(el, 'play'); fireEvent(el, 'playing');
      startTupdate();
      return Promise.resolve();
    };

    el.pause = function() {
      if (HAS_PROVIDER) __lumen_audio_pause(_handle);
      if (_tupdateTimer !== null) { clearInterval(_tupdateTimer); _tupdateTimer = null; }
      fireEvent(el, 'pause');
    };

    el.load = function() {
      el.pause();
      if (HAS_PROVIDER) __lumen_audio_stop(_handle);
      _loadStarted = false;
      if (_src) startLoad(_src);
    };

    el.canPlayType = function(mime) {
      if (!mime) return '';
      // Таблица декодеров живёт в Rust (lumen_core::ext::audio_can_play_type);
      // без нативной функции (JS-тесты без привязок) обещать нечего.
      if (typeof __lumen_audio_can_play_type === 'function')
        return __lumen_audio_can_play_type(String(mime));
      return '';
    };

    el.fastSeek = function(t) {
      if (HAS_PROVIDER) __lumen_audio_seek(_handle, Number(t) || 0);
    };

    // Kick off initial load when src attribute is already set.
    if (_src && !_loadStarted) startLoad(_src);
  }

  // ── Patch existing <audio> elements ─────────────────────────────────────────

  if (typeof document !== 'undefined' && document.querySelectorAll) {
    try {
      var els = document.querySelectorAll('audio');
      for (var i = 0; i < els.length; i++) patchAudioElement(els[i]);
    } catch(e) {}
  }

  // ── Intercept document.createElement('audio') ────────────────────────────────

  // Forwards every argument (not just `tag`) — GAP-CEREG срез 2 (BUG-890)
  // added a second `options` parameter (`{customElements: registry}`) to the
  // native `createElement`; an arity-1 wrapper here would silently drop it.
  if (typeof document !== 'undefined' && document.createElement) {
    var _origCreate = document.createElement.bind(document);
    document.createElement = function(tag, options) {
      var el = _origCreate(tag, options);
      if (typeof tag === 'string' && tag.toLowerCase() === 'audio') patchAudioElement(el);
      return el;
    };
  }

  // ── new Audio(src?) ───────────────────────────────────────────────────────────

  if (typeof document !== 'undefined') {
    // HTML LS §4.8.11: `preload` is set to "auto" before `src`.
    var buildAudio = function(src) {
      var el = document.createElement('audio');
      el.setAttribute('preload', 'auto');
      if (src !== undefined) el.src = String(src);
      return el;
    };
    // BUG-923: a legacy factory function needs the full shim's helper and
    // interface; this module's isolated test runtimes have neither.
    if (typeof _lumen_define_legacy_factory === 'function' && typeof HTMLAudioElement === 'function') {
      _lumen_define_legacy_factory('Audio', HTMLAudioElement.prototype, buildAudio);
    } else {
      globalThis.Audio = function Audio(src) { return buildAudio(src); };
    }
  }
})();
"#;

// ── Tests ─────────────────────────────────────────────────────────────────────

/// V8 test coverage for the `HTMLAudioElement` shim (the rquickjs twin was
/// removed in S12b-B21; this module ports its 16 tests to V8 verbatim).
#[cfg(all(test, feature = "v8-backend"))]
mod tests_v8 {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use std::sync::Arc;

    use lumen_core::ext::{JsRuntime as _, NullAudioPlaybackProvider};
    use lumen_core::JsValue;

    use crate::v8_runtime::V8JsRuntime;

    use super::*;

    /// Minimal DOM stub sufficient for the shim to run without errors.
    fn install_dom_stub(rt: &V8JsRuntime) {
        rt.eval(
            r#"
var _events = [];
function Event(name) { this.type = name; }
function DOMException(msg, name) { this.message = msg; this.name = name; }
// Timer stubs: timers are no-ops in unit tests (no real event loop).
var setInterval  = function() { return 0; };
var clearInterval = function() {};
var setTimeout   = function(fn) { return 0; };
var clearTimeout  = function() {};
var document = {
  querySelectorAll: function() { return []; },
  createElement: function(tag) {
    var attrs = {};
    return {
      getAttribute:    function(k)   { return Object.prototype.hasOwnProperty.call(attrs, k) ? attrs[k] : null; },
      setAttribute:    function(k,v) { attrs[k] = v; },
      hasAttribute:    function(k)   { return Object.prototype.hasOwnProperty.call(attrs, k); },
      removeAttribute: function(k)   { delete attrs[k]; },
      dispatchEvent:   function(e)   { _events.push(e.type); return true; },
    };
  },
};
"#,
        )
        .unwrap();
    }

    /// The DOM stub must be installed *before* the bindings: `install_audio_element_bindings_v8`
    /// registers natives AND evals the shim in one call, and the shim's `document`-interception
    /// (createElement patch, `new Audio()`) only runs when `document` already exists.
    fn with_audio() -> V8JsRuntime {
        let rt = V8JsRuntime::new().unwrap();
        install_dom_stub(&rt);
        set_audio_playback_provider(Arc::new(NullAudioPlaybackProvider));
        super::install_audio_element_bindings_v8(&rt).unwrap();
        rt
    }

    fn bool_eval(rt: &V8JsRuntime, expr: &str) -> bool {
        matches!(rt.eval(expr).unwrap(), JsValue::Bool(true))
    }

    #[test]
    fn install_bindings_succeeds() {
        let _rt = with_audio();
    }

    #[test]
    fn alloc_returns_nonzero_handle() {
        let rt = with_audio();
        match rt.eval("__lumen_audio_alloc()").unwrap() {
            JsValue::Number(n) => assert!(n > 0.0),
            other => panic!("expected number, got {other:?}"),
        }
    }

    #[test]
    fn play_returns_promise() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio'); el.play() instanceof Promise",
        );
        assert!(ok);
    }

    #[test]
    fn paused_initially_true() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio'); el.paused === true",
        );
        assert!(ok);
    }

    /// BUG-940: `currentSrc` must be a `DOMString` per HTML LS §4.8.11, never
    /// `undefined` — before `src` is set, after an empty assignment, and once
    /// resource selection has picked a real URL.
    #[test]
    fn current_src_is_empty_string_until_resource_selection_picks_a_url() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio');
             var before = el.currentSrc;
             el.src = '';
             var afterEmpty = el.currentSrc;
             el.src = 'http://example.test/a.mp3';
             before === '' && afterEmpty === '' && el.currentSrc === 'http://example.test/a.mp3'",
        );
        assert!(ok);
    }

    #[test]
    fn volume_range_error() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
var threw = false;
try { el.volume = 2; } catch(e) { threw = true; }
threw"#,
        );
        assert!(ok);
    }

    #[test]
    fn muted_getter_setter() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio'); el.muted = true; el.muted === true",
        );
        assert!(ok);
    }

    #[test]
    fn can_play_type_mp3_probably() {
        let rt = with_audio();
        let r = rt
            .eval("document.createElement('audio').canPlayType('audio/mpeg')")
            .unwrap();
        assert_eq!(r, JsValue::String("probably".into()));
    }

    #[test]
    fn can_play_type_unknown_empty() {
        let rt = with_audio();
        let r = rt
            .eval("document.createElement('audio').canPlayType('video/x-custom')")
            .unwrap();
        assert_eq!(r, JsValue::String(String::new()));
    }

    #[test]
    fn duration_infinity_no_provider() {
        // No provider — natives never registered, shim falls back gracefully.
        let rt = V8JsRuntime::new().unwrap();
        install_dom_stub(&rt);
        rt.eval(super::AUDIO_ELEMENT_SHIM).unwrap();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio'); el.duration === Infinity",
        );
        assert!(ok);
    }

    #[test]
    fn ready_state_zero_null_provider() {
        let rt = with_audio();
        let rs = rt
            .eval("document.createElement('audio').readyState")
            .unwrap();
        // NullAudioPlaybackProvider always returns 0.
        assert_eq!(rs, JsValue::Number(0.0));
    }

    #[test]
    fn playback_rate_setter() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio'); el.playbackRate = 2.0; el.playbackRate === 2.0",
        );
        assert!(ok);
    }

    #[test]
    fn loop_setter() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            "var el = document.createElement('audio'); el.loop = true; el.loop === true",
        );
        assert!(ok);
    }

    #[test]
    fn seek_fires_seeking_seeked() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            r#"_events = [];
var el = document.createElement('audio');
el.currentTime = 5;
_events.indexOf('seeking') >= 0 && _events.indexOf('seeked') >= 0"#,
        );
        assert!(ok);
    }

    #[test]
    fn audio_global_constructor() {
        let rt = with_audio();
        let ok = bool_eval(&rt, "typeof Audio === 'function'");
        assert!(ok);
    }

    #[test]
    fn new_audio_with_src() {
        let rt = with_audio();
        let ok = bool_eval(&rt, "var a = new Audio('test.mp3'); a.src === 'test.mp3'");
        assert!(ok);
    }

    #[test]
    fn buffered_empty_before_load() {
        let rt = with_audio();
        let ok = bool_eval(&rt, "document.createElement('audio').buffered.length === 0");
        assert!(ok);
    }

    #[test]
    fn error_null_when_no_error() {
        let rt = with_audio();
        let ok = bool_eval(&rt, "document.createElement('audio').error === null");
        assert!(ok);
    }

    #[test]
    fn set_provider_function_exists() {
        // Just check the function compiles and runs without panic.
        set_audio_playback_provider(Arc::new(NullAudioPlaybackProvider));
    }

    /// Runtime whose `__lumen_audio_*` natives are JS stubs under the test's
    /// control, and whose `setInterval` records its callback instead of
    /// dropping it.  Lets a test step the load poll by hand; touching the
    /// process-global provider would race the other tests in this module.
    fn with_pumpable_poll(rt: &V8JsRuntime) {
        install_dom_stub(rt);
        rt.eval(
            r#"
var _ticks = [];
setInterval = function(fn) { _ticks.push(fn); return _ticks.length; };
clearInterval = function(id) { if (id) _ticks[id - 1] = null; };
var _readyState = 0;
var _hasError = false;
var __lumen_audio_alloc       = function() { return 1; };
var __lumen_audio_load        = function() {};
var __lumen_audio_ready_state = function() { return _readyState; };
var __lumen_audio_has_error   = function() { return _hasError; };
var __lumen_audio_paused      = function() { return true; };
var __lumen_audio_ended       = function() { return false; };
var __lumen_audio_duration    = function() { return NaN; };
var __lumen_audio_play        = function() {};
var __lumen_audio_pause       = function() {};
var __lumen_audio_seek        = function() {};
var __lumen_audio_set_volume  = function() {};
var __lumen_audio_set_rate    = function() {};
var __lumen_audio_free        = function() {};
function pump(n) {
  for (var i = 0; i < n; i++) {
    for (var j = 0; j < _ticks.length; j++) { if (_ticks[j]) _ticks[j](); }
    if (typeof _lumen_pump_media === 'function') _lumen_pump_media();
  }
}
function countEvents(name) {
  var c = 0;
  for (var i = 0; i < _events.length; i++) { if (_events[i] === name) c++; }
  return c;
}
"#,
        )
        .unwrap();
        rt.eval(super::AUDIO_ELEMENT_SHIM).unwrap();
    }

    /// HTML §4.8.11.5 fires each load event once per load.
    ///
    /// The provider reports `readyState` as a level, not an edge, so a poll
    /// that merely compares it against a threshold re-announces the same event
    /// on every tick — 40 `loadedmetadata` events for a resource that takes two
    /// seconds to arrive.
    #[test]
    fn load_events_fire_once_per_load() {
        let rt = V8JsRuntime::new().unwrap();
        with_pumpable_poll(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.src = 'http://example.test/a.mp3';
_readyState = 1;
pump(4);
countEvents('loadedmetadata') === 1 && countEvents('durationchange') === 1"#,
        );
        assert!(ok);
    }

    /// Reaching HAVE_ENOUGH_DATA after several ticks at a lower level must
    /// still produce one of each event, in order, and stop the poll.
    #[test]
    fn load_events_complete_once_when_ready() {
        let rt = V8JsRuntime::new().unwrap();
        with_pumpable_poll(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.src = 'http://example.test/a.mp3';
_readyState = 1;
pump(3);
_readyState = 4;
pump(3);
countEvents('loadedmetadata') === 1 &&
countEvents('loadeddata') === 1 &&
countEvents('canplay') === 1 &&
countEvents('canplaythrough') === 1"#,
        );
        assert!(ok);
    }

    /// A second `src` must not leave the first load's poll running: two live
    /// intervals would keep firing events for a resource nobody awaits.
    #[test]
    fn new_src_stops_previous_load_poll() {
        let rt = V8JsRuntime::new().unwrap();
        with_pumpable_poll(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.src = 'http://example.test/a.mp3';
el.src = 'http://example.test/b.mp3';
_readyState = 1;
pump(3);
countEvents('loadedmetadata') === 1"#,
        );
        assert!(ok);
    }

    /// BUG-1033: `play()` when the provider already reported an error must
    /// reject synchronously instead of entering the `setInterval` poll — the
    /// poll-based path made the `unhandledrejection` timing non-deterministic.
    #[test]
    fn play_rejects_immediately_when_error_already_set() {
        let rt = V8JsRuntime::new().unwrap();
        with_pumpable_poll(&rt);
        // We cannot observe `.catch()` in a single eval (microtask needs a
        // V8 drain), so verify that `play()` returns a rejected promise by
        // catching it with a second eval that checks the stored name.
        rt.eval(
            r#"var el = document.createElement('audio');
el.src = 'http://example.test/bad.mp3';
_hasError = true;
var _rejName = null;
el.play().catch(function(e) { _rejName = e.name; });"#,
        )
        .unwrap();
        // A second eval drains the microtask queue accumulated by the first.
        let val = rt.eval("_rejName").unwrap();
        let name = match &val {
            JsValue::String(s) => s.as_str(),
            _ => "",
        };
        assert_eq!(
            name, "NotSupportedError",
            "play() should reject immediately when has_error is true, got {val:?}"
        );
    }

    /// BUG-1033: `startLoad()` registers its poll on the shared media pump
    /// (`globalThis._lumen_media_pumps`), so an error that is already set
    /// fires the `error` event on the very first pump tick — deterministic
    /// per-page-tick delivery, not a race against a `POLL_MS` interval.
    #[test]
    fn load_fires_error_on_first_tick_via_settimeout_zero() {
        let rt = V8JsRuntime::new().unwrap();
        with_pumpable_poll(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
_hasError = true;
el.src = 'http://example.test/bad.mp3';
pump(1);
countEvents('error') === 1"#,
        );
        assert!(ok, "startLoad should fire 'error' on the very first pump tick");
    }

    /// BUG-925: minimal stand-ins for the IntersectionObserver-backed helpers
    /// `web_api_shim_tail_mc.js` normally provides (`_lumen_defer_lazy_media_load`
    /// et al.) — this module's isolated runtime never loads the full
    /// `WEB_API_SHIM`, only `AUDIO_ELEMENT_SHIM`, which calls them by name at
    /// runtime. `_lumen_fire_intersect(el)` lets a test simulate the element
    /// becoming visible without a real layout.
    fn with_lazy_media_stub(rt: &V8JsRuntime) {
        rt.eval(
            r#"
var _lazy_pending = {};
var _lazy_nid_seq = 0;
function getComputedStyle(el) { return { display: el.__display || 'inline' }; }
function _lumen_media_is_rendered(el, requiresControls) {
  if (!el.isConnected) return false;
  if (el.hasAttribute && el.hasAttribute('hidden')) return false;
  if (requiresControls && !(el.hasAttribute && el.hasAttribute('controls'))) return false;
  var cs = getComputedStyle(el);
  if (cs && cs.display === 'none') return false;
  return true;
}
function _lumen_defer_lazy_media_load(el, cb) {
  if (el.__nid__ === undefined) el.__nid__ = ++_lazy_nid_seq;
  _lazy_pending[el.__nid__] = cb;
}
function _lumen_cancel_lazy_media_load(el) {
  if (el.__nid__ !== undefined) delete _lazy_pending[el.__nid__];
}
function _lumen_fire_intersect(el) {
  var cb = el.__nid__ !== undefined ? _lazy_pending[el.__nid__] : undefined;
  if (cb) cb();
}
"#,
        )
        .unwrap();
    }

    /// `loading` reflects HTML LS §4.8.11: missing/invalid → `'eager'`, and
    /// the content attribute keeps whatever raw string was assigned even when
    /// the IDL getter normalizes it — same enum contract `referrerPolicy` uses.
    #[test]
    fn loading_reflects_as_enum_default_eager() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
var beforeSet = el.loading === 'eager';
el.loading = 'lazy';
var afterLazy = el.loading === 'lazy' && el.getAttribute('loading') === 'lazy';
el.setAttribute('loading', 'BOGUS');
var afterBogus = el.loading === 'eager' && el.getAttribute('loading') === 'BOGUS';
beforeSet && afterLazy && afterBogus"#,
        );
        assert!(ok);
    }

    /// BUG-925: an `<audio>` element with `loading="lazy"` and no `controls`
    /// attribute must never start loading, even once "visible" — per HTML LS,
    /// a controls-less `<audio>` is never "being rendered".
    #[test]
    fn loading_lazy_without_controls_never_loads() {
        let rt = with_audio();
        with_lazy_media_stub(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.isConnected = true;
el.loading = 'lazy';
el.src = 'http://example.test/a.mp3';
var beforeIntersect = _events.indexOf('loadstart') === -1;
_lumen_fire_intersect(el);
var afterIntersect = _events.indexOf('loadstart') === -1;
beforeIntersect && afterIntersect"#,
        );
        assert!(ok, "controls-less lazy audio must never fire loadstart");
    }

    /// BUG-925: `loading="lazy"` with `controls` defers `loadstart` until the
    /// element intersects the viewport, then loads normally.
    #[test]
    fn loading_lazy_with_controls_defers_until_intersect() {
        let rt = with_audio();
        with_lazy_media_stub(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.isConnected = true;
el.setAttribute('controls', '');
el.loading = 'lazy';
el.src = 'http://example.test/a.mp3';
var beforeIntersect = _events.indexOf('loadstart') === -1;
_lumen_fire_intersect(el);
var afterIntersect = _events.indexOf('loadstart') !== -1;
beforeIntersect && afterIntersect"#,
        );
        assert!(ok, "rendered lazy audio should load once it intersects");
    }

    /// BUG-925: switching `loading` away from `'lazy'` (here via
    /// `removeAttribute`, the one path that bypasses the IDL setter) must
    /// resume a pending deferred load immediately, without waiting for an
    /// intersection callback.
    #[test]
    fn removing_loading_attribute_resumes_pending_load() {
        let rt = with_audio();
        with_lazy_media_stub(&rt);
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.isConnected = true;
el.loading = 'lazy';
el.src = 'http://example.test/a.mp3';
var beforeRemove = _events.indexOf('loadstart') === -1;
el.removeAttribute('loading');
var afterRemove = _events.indexOf('loadstart') !== -1;
beforeRemove && afterRemove"#,
        );
        assert!(
            ok,
            "removeAttribute('loading') should resume a deferred load immediately"
        );
    }

    /// BUG-1719: the shell's UA media panel renders `<audio>` from the shared
    /// playback store; `__lumen_audio_ui_sync` is the shim's write-through of
    /// provider state. Playing anchors the epoch to the sync instant (the
    /// store interpolates between syncs), pausing freezes at the provider's
    /// position with the epoch cleared.
    #[test]
    fn ui_sync_mirrors_provider_state_into_playback_store() {
        use crate::video_gif_store::{
            get_video_gif_store, set_video_gif_store, VideoGifStore, STORE_GUARD,
        };

        let _guard = STORE_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let rt = with_audio();
        set_video_gif_store(Arc::new(VideoGifStore::default()));

        // Playing at 1.5s of a 120s track, synced at page-time 1000ms.
        rt.eval("__lumen_audio_ui_sync(7, 1.5, 120.0, false, 1000)")
            .unwrap();
        let store = get_video_gif_store().unwrap();
        {
            let pb = store.playback.lock().unwrap();
            let e = &pb[&7];
            assert_eq!(e.cycle_ms, 120_000, "duration mirrors cycle_ms");
            assert_eq!(e.position_ms, 1_500);
            assert_eq!(e.play_epoch_ms, Some(1_000), "playing anchors the epoch");
            assert!(!e.paused);
        }

        // Pause at 2.0s, page-time 3000ms: position is provider truth (not
        // 1.5s + interpolated 2s), epoch cleared so the panel holds still.
        rt.eval("__lumen_audio_ui_sync(7, 2.0, 120.0, true, 3000)")
            .unwrap();
        {
            let pb = store.playback.lock().unwrap();
            let e = &pb[&7];
            assert!(e.paused);
            assert_eq!(e.position_ms, 2_000);
            assert_eq!(e.play_epoch_ms, None);
        }

        // A NaN duration (metadata not decoded yet) must not clobber a
        // previously known cycle length.
        rt.eval("__lumen_audio_ui_sync(7, 2.0, NaN, true, 3100)")
            .unwrap();
        {
            let pb = store.playback.lock().unwrap();
            assert_eq!(pb[&7].cycle_ms, 120_000);
        }
    }

    /// BUG-1719: the panel drives `<audio>` through the `__lumen_media_ui_*`
    /// hooks — same contract as `video_element.js`. Volume/mute land in the
    /// element model and fire volumechange even though the panel press never
    /// reaches the DOM; toggle flips playback through `el.play()`/`el.pause()`.
    #[test]
    fn media_ui_hooks_drive_audio_element_model() {
        let rt = with_audio();
        let ok = bool_eval(
            &rt,
            r#"var el = document.createElement('audio');
el.__lumen_media_ui_volume(0.5);
el.__lumen_media_ui_muted(true);
var volMuted = el.volume === 0.5 && el.muted === true;
var vc = 0;
for (var i = 0; i < _events.length; i++) { if (_events[i] === 'volumechange') vc++; }
el.__lumen_media_ui_seek(3.25);
var seeked = el.currentTime === 3.25 || el.currentTime === 0; // provider is null-backed
el.__lumen_media_ui_toggle(); // paused → play()
var hooksPresent = typeof el.__lumen_media_ui_toggle === 'function'
  && typeof el.__lumen_media_ui_seek === 'function'
  && typeof el.__lumen_media_ui_volume === 'function'
  && typeof el.__lumen_media_ui_muted === 'function';
hooksPresent && volMuted && seeked && vc === 2"#,
        );
        assert!(ok, "panel hooks must drive the element model and fire volumechange");
    }
}
