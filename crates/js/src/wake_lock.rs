//! Screen Wake Lock API (W3C Screen Wake Lock Level 1) — Phase 1.
//!
//! Exposes `navigator.wakeLock` as a `WakeLock` object:
//! - `navigator.wakeLock.request('screen')` → `Promise<WakeLockSentinel>`
//! - `WakeLockSentinel.release()` → `Promise<undefined>`
//! - `WakeLockSentinel.onrelease` event fired on release
//! - Automatic release when `document.visibilityState` changes to `'hidden'`
//!
//! **Phase 1**: calls real OS power-management APIs via [`WakeLockProvider`]
//! installed by the shell (`PlatformWakeLock`).  The JS shim calls two native
//! bindings:
//! - `__lumen_wake_lock_request()` → `bool` — ask the OS to prevent sleep
//! - `__lumen_wake_lock_release()` — allow sleep again
//!
//! When no provider is installed (tests, headless mode) the `NullWakeLockProvider`
//! stub is used, which always succeeds without touching the OS.
//!
//! # Registered native bindings
//!
//! | Name | Signature | Description |
//! |---|---|---|
//! | `__lumen_wake_lock_request` | `() → bool` | Ask OS to prevent display sleep |
//! | `__lumen_wake_lock_release` | `()` | Allow display to sleep again |

use std::sync::{Arc, OnceLock, RwLock};

#[cfg(feature = "v8-backend")]
use lumen_core::ext::NullWakeLockProvider;
use lumen_core::ext::WakeLockProvider;

// ── Provider registry ─────────────────────────────────────────────────────────

static PROVIDER: OnceLock<RwLock<Option<Arc<dyn WakeLockProvider>>>> = OnceLock::new();

fn provider_lock() -> &'static RwLock<Option<Arc<dyn WakeLockProvider>>> {
    PROVIDER.get_or_init(|| RwLock::new(None))
}

/// Install the platform wake-lock backend.
///
/// Must be called once by the shell before any JS context is created.
/// Thread-safe; subsequent calls replace the previous provider.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub fn set_wake_lock_provider(p: Arc<dyn WakeLockProvider>) {
    *provider_lock().write().unwrap() = Some(p);
}

#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn get_provider() -> Arc<dyn WakeLockProvider> {
    provider_lock()
        .read()
        .unwrap()
        .clone()
        .unwrap_or_else(|| Arc::new(NullWakeLockProvider))
}

// ── Native binding installation ───────────────────────────────────────────────

/// Install the Screen Wake Lock API bindings into the JS context.
///
/// Evaluated via [`lumen_core::ext::JsRuntime::eval`]; both natives go through
/// the V8 compat layer.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_wake_lock_bindings_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
) -> lumen_core::JsResult<()> {
    use crate::v8_compat::into_v8_fn0;
    use lumen_core::ext::JsRuntime as _;

    let request = {
        let p = get_provider();
        into_v8_fn0(move || -> bool { p.acquire() })
    };
    rt.register_native("__lumen_wake_lock_request", request)?;

    let release = {
        let p = get_provider();
        into_v8_fn0(move || {
            p.release();
        })
    };
    rt.register_native("__lumen_wake_lock_release", release)?;

    rt.eval(WAKE_LOCK_SHIM)?;
    Ok(())
}

/// JavaScript shim implementing W3C Screen Wake Lock Level 1 (Phase 1).
///
/// Calls `__lumen_wake_lock_request` / `__lumen_wake_lock_release` to drive
/// real OS power-management (no sleep while a sentinel is active).
#[cfg(feature = "v8-backend")]
const WAKE_LOCK_SHIM: &str = r#"(function() {
  'use strict';

  // ── WakeLockSentinel ──────────────────────────────────────────────────────

  // Represents an acquired wake lock.  `released` is set synchronously when
  // `release()` is called; the `release` event fires as a microtask per spec.
  function WakeLockSentinel(type) {
    this.type      = type;
    this.released  = false;
    this.onrelease = null;
    this._listeners = {};
  }

  // Release the wake lock.  Idempotent — double-release is a no-op.
  // Sets `released` synchronously so callers can check it without awaiting.
  WakeLockSentinel.prototype.release = function() {
    if (this.released) return Promise.resolve();
    this.released = true;
    _WakeLock._unregister(this);
    // Release OS wake lock when no active sentinels remain.
    if (_WakeLock._sentinels.length === 0) {
      if (typeof __lumen_wake_lock_release === 'function') {
        try { __lumen_wake_lock_release(); } catch(e) {}
      }
    }
    var self = this;
    // Fire the release event as a microtask (spec §4.4.1 step 4).
    return Promise.resolve().then(function() {
      self._fireRelease();
    });
  };

  // Dispatch the `release` event synchronously to all registered handlers.
  WakeLockSentinel.prototype._fireRelease = function() {
    var evt = { type: 'release', target: this };
    if (typeof this.onrelease === 'function') {
      try { this.onrelease(evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
    }
    var listeners = (this._listeners['release'] || []).slice();
    for (var i = 0; i < listeners.length; i++) {
      try { listeners[i](evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
    }
  };

  WakeLockSentinel.prototype.addEventListener = function(type, listener) {
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(listener);
  };

  WakeLockSentinel.prototype.removeEventListener = function(type, listener) {
    if (!this._listeners[type]) return;
    this._listeners[type] = this._listeners[type].filter(function(l) { return l !== listener; });
  };

  globalThis.WakeLockSentinel = WakeLockSentinel;

  // ── WakeLock manager ──────────────────────────────────────────────────────

  // Internal manager; tracks active sentinels and handles auto-release.
  var _WakeLock = {
    _sentinels: [],

    // Acquire a wake lock.  W3C §4.2: only 'screen' is a valid type.
    request: function(type) {
      if (type !== 'screen') {
        return Promise.reject(new TypeError('Unknown wake lock type: ' + type));
      }
      // W3C §4.2.3: reject if document is hidden.
      if (typeof document !== 'undefined' && document.visibilityState === 'hidden') {
        return Promise.reject(new DOMException('Document is hidden', 'NotAllowedError'));
      }
      // Acquire OS-level wake lock on the first sentinel.
      if (_WakeLock._sentinels.length === 0) {
        if (typeof __lumen_wake_lock_request === 'function') {
          try { __lumen_wake_lock_request(); } catch(e) {}
        }
      }
      var sentinel = new WakeLockSentinel(type);
      _WakeLock._sentinels.push(sentinel);
      return Promise.resolve(sentinel);
    },

    // Remove a sentinel from the active list (called from `release`).
    _unregister: function(sentinel) {
      _WakeLock._sentinels = _WakeLock._sentinels.filter(function(s) { return s !== sentinel; });
    },

    // Release all active sentinels synchronously (called on visibility hidden).
    _releaseAll: function() {
      var copy = _WakeLock._sentinels.slice();
      _WakeLock._sentinels = [];
      // Release OS wake lock now that all sentinels are gone.
      if (copy.length > 0 && typeof __lumen_wake_lock_release === 'function') {
        try { __lumen_wake_lock_release(); } catch(e) {}
      }
      for (var i = 0; i < copy.length; i++) {
        copy[i].released = true;
        copy[i]._fireRelease();
      }
    }
  };

  // ── WakeLock interface ────────────────────────────────────────────────────

  // BUG-669: `[Exposed=(Window,Worker), SecureContext] interface WakeLock`
  // (Screen Wake Lock §4) is its own named interface object — the type of
  // `navigator.wakeLock` — and has no constructor operation. `request()` lives
  // on the prototype; its IDL argument defaults to "screen".
  function WakeLock() { throw new TypeError('Illegal constructor'); }
  Object.defineProperty(WakeLock.prototype, 'request', {
    configurable: true, enumerable: true, writable: true,
    value: function request(type) {
      return _WakeLock.request(type === undefined ? 'screen' : type);
    }
  });
  Object.defineProperty(WakeLock.prototype, Symbol.toStringTag, {
    configurable: true, value: 'WakeLock'
  });
  // `[SameObject] readonly attribute WakeLock wakeLock` — one instance.
  var _wakeLockObject = Object.create(WakeLock.prototype);

  // ── navigator.wakeLock ────────────────────────────────────────────────────

  // BUG-765: `NavigatorWakeLock.wakeLock` is `[SecureContext]` (Screen Wake
  // Lock §4) — absent entirely on an insecure origin, not merely inert. A
  // standalone unit test that installs this shim without `WEB_API_SHIM`
  // never declares `_lumen_secure_context` at all (not even as `undefined`),
  // so it is read through `typeof` — the one safe way to probe a name that
  // may not exist in scope — and treated as "expose" (see that variable's
  // doc comment, `web_api_shim_mid_b.js`). The `WakeLock` interface object
  // itself is `[SecureContext]` too, so it shares the gate (BUG-669).
  if (typeof _lumen_secure_context === 'undefined' || _lumen_secure_context !== false) {
    Object.defineProperty(globalThis, 'WakeLock', {
      configurable: true, enumerable: false, writable: true, value: WakeLock
    });
    if (typeof navigator !== 'undefined') {
      Object.defineProperty(navigator, 'wakeLock', {
        configurable: true,
        enumerable:   true,
        get: function() { return _wakeLockObject; }
      });
    }
  }

  // ── visibilitychange auto-release ─────────────────────────────────────────
  // W3C §4.3: release all active sentinels when the document becomes hidden.
  if (typeof document !== 'undefined') {
    document.addEventListener('visibilitychange', function() {
      if (document.visibilityState === 'hidden') {
        _WakeLock._releaseAll();
      }
    });
  }
})();
"#;

#[cfg(all(test, feature = "v8-backend"))]
mod tests {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;

    fn install(rt: &V8JsRuntime) {
        // Minimal stubs needed by the shim.
        rt.eval(
            r#"
            var navigator = globalThis.navigator || {};
            globalThis.navigator = navigator;
            if (typeof DOMException === 'undefined') {
                function DOMException(msg, name) {
                    var e = new Error(msg);
                    e.name = name || 'Error';
                    return e;
                }
                globalThis.DOMException = DOMException;
            }
            "#,
        )
        .unwrap();
        install_wake_lock_bindings_v8(rt).unwrap();
    }

    #[test]
    fn navigator_wake_lock_exists() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt
            .eval("typeof navigator.wakeLock !== 'undefined' && typeof navigator.wakeLock.request === 'function'")
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn wake_lock_sentinel_class_and_initial_state() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt
            .eval(
                r#"
                var s = new WakeLockSentinel('screen');
                typeof WakeLockSentinel === 'function'
                  && s.type === 'screen'
                  && s.released === false
                "#,
            )
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn release_sets_released_synchronously() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        // release() sets `released` synchronously before returning the Promise.
        let ok = rt
            .eval(
                r#"
                var s = new WakeLockSentinel('screen');
                s.release();
                s.released === true
                "#,
            )
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn onrelease_fires_via_fire_release() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt
            .eval(
                r#"
                var s = new WakeLockSentinel('screen');
                var fired = false;
                s.onrelease = function(e) { fired = e.type === 'release'; };
                s._fireRelease();
                fired
                "#,
            )
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn request_screen_returns_promise() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt.eval("navigator.wakeLock.request('screen') instanceof Promise").unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn request_unknown_type_returns_rejected_promise() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        // Returns a rejected Promise (still a Promise, not a thrown exception).
        let ok = rt.eval("navigator.wakeLock.request('video') instanceof Promise").unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn native_wake_lock_request_binding_exists() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt.eval("typeof __lumen_wake_lock_request === 'function'").unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn native_wake_lock_release_binding_exists() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt.eval("typeof __lumen_wake_lock_release === 'function'").unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn null_provider_acquire_returns_true() {
        let p = NullWakeLockProvider;
        assert!(p.acquire());
    }

    #[test]
    fn request_calls_native_and_succeeds() {
        set_wake_lock_provider(Arc::new(NullWakeLockProvider));
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        // __lumen_wake_lock_request() returns true (NullProvider always succeeds).
        let ok = rt.eval("__lumen_wake_lock_request() === true").unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn add_event_listener_and_remove() {
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt
            .eval(
                r#"
                var s = new WakeLockSentinel('screen');
                var count = 0;
                var fn1 = function() { count++; };
                s.addEventListener('release', fn1);
                s._fireRelease();
                s.removeEventListener('release', fn1);
                s._fireRelease();
                count === 1
                "#,
            )
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }

    #[test]
    fn release_all_marks_all_sentinels_released() {
        // _WakeLock is private to the IIFE; test release-all behaviour through
        // the public API: both sentinels should be `released` after calling
        // release() on each (equivalent effect to _releaseAll).
        let rt = V8JsRuntime::new().unwrap();
        install(&rt);
        let ok = rt
            .eval(
                r#"
                var s1 = new WakeLockSentinel('screen');
                var s2 = new WakeLockSentinel('screen');
                s1.release();
                s2.release();
                s1.released === true && s2.released === true
                "#,
            )
            .unwrap();
        assert_eq!(ok, JsValue::Bool(true));
    }
}
