//! Web Notifications API (W3C Notifications API Level 1).
//!
//! Implements `new Notification(title, opts)`, `Notification.requestPermission()`,
//! and the `Notification.permission` static property.
//!
//! Phase 0 scope:
//! - Full `Notification` constructor and instance API (title/body/icon/tag/data/etc.)
//! - `requestPermission()` → Promise<"granted"|"denied">
//! - Events: `show`, `close`, `click`, `error` via `onclick`/`onclose`/etc.
//! - `close()` method
//! - Shell integration: `_lumen_show_notification` queues requests for OS delivery.
//! - Default permission: `"denied"` (privacy-first). Shell may enable via `allow=true`.

use std::sync::{Arc, Mutex};

/// A notification request queued by `new Notification(...)` in JS.
///
/// Shell drains this queue in `about_to_wait` and delivers each entry to the OS
/// notification subsystem via `notification::show_os_notification`.
pub struct NotificationRequest {
    /// Browser-assigned sequential ID. Matches the `_id` field in the JS object.
    pub id: u32,
    /// Notification title (required, always a non-empty string).
    pub title: String,
    /// Notification body text (`options.body`). Empty string if not provided.
    pub body: String,
}

/// Shared queue of pending notification requests.
///
/// Written by the `_lumen_show_notification` native binding (JS thread);
/// drained by the shell in `about_to_wait` (main thread).
pub type NotificationQueue = Arc<Mutex<Vec<NotificationRequest>>>;

/// Drain all pending notification requests from the queue.
///
/// Called by the shell in `about_to_wait` to retrieve notifications queued
/// by JS since the last drain.  Returns an empty vec when nothing is pending.
pub fn drain_notifications(queue: &NotificationQueue) -> Vec<NotificationRequest> {
    match queue.lock() {
        Ok(mut q) => std::mem::take(&mut *q),
        Err(_) => Vec::new(),
    }
}

/// Install Web Notifications API globals into the JS context (Ph3 V8 migration
/// S5-S7 batch 3; the rquickjs twin was removed in S12b-B19): the three
/// natives capture a clone of `rt`'s queue (accessed via
/// [`crate::v8_runtime::V8JsRuntime::notification_queue`]). Then evaluates
/// `NOTIFICATIONS_SHIM` which defines `window.Notification`.
///
/// `allow` controls the initial `Notification.permission` value:
/// - `false` (default) → `"denied"` — sites cannot show notifications without
///   explicit user opt-in in the permission UI.
/// - `true` → `"granted"` — shell opted in (e.g. user toggled in per-site prefs).
///
/// Must be called after the core DOM install.
#[cfg(all(test, feature = "v8-backend"))]
pub(crate) fn install_notifications_bindings_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
    allow: bool,
) -> lumen_core::JsResult<()> {
    install_notifications_mode(rt, if allow { NotifPermMode::Granted } else { NotifPermMode::Denied })
}

/// How `Notification.permission` / `requestPermission()` are answered.
#[cfg(feature = "v8-backend")]
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum NotifPermMode {
    /// Fixed `denied`.
    Denied,
    /// Fixed `granted`.
    Granted,
    /// UX-PERMISSIONS-2: starts at `default`; `requestPermission()` queues a
    /// prompt for the shell and settles when the user answers.
    Interactive,
}

/// Suffix of a queued prompt name that was raised without a live user
/// activation (UX-USER-ACTIVATION): the shell answers it from a saved decision
/// but never opens the permission popover for it.
pub const NO_GESTURE_SUFFIX: &str = ":nogesture";

/// Queue entry for the prompt `name`: bare when the page acted on a gesture (or
/// the gate is off), `name:nogesture` otherwise.
#[cfg(feature = "v8-backend")]
fn prompt_name(name: &str, gesture: bool) -> String {
    if gesture || !crate::popup_policy::gate_enabled() {
        name.to_string()
    } else {
        format!("{name}{NO_GESTURE_SUFFIX}")
    }
}

/// JS source that settles the page's pending prompt for `name`
/// (`notifications`, `microphone`, `clipboard-read`) with the user's answer
/// (`granted` / `denied` / `default`).
pub fn settle_script(name: &str, state: &str) -> String {
    let s = match state {
        "granted" | "denied" => state,
        _ => "default",
    };
    if name == "notifications" {
        return format!(
            "if (typeof _lumen_notification_settle === 'function') _lumen_notification_settle('{s}');"
        );
    }
    let n: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    format!("if (typeof _lumen_permission_settle === 'function') _lumen_permission_settle('{n}', '{s}');")
}

#[cfg(feature = "v8-backend")]
pub(crate) fn install_notifications_mode(
    rt: &crate::v8_runtime::V8JsRuntime,
    mode: NotifPermMode,
) -> lumen_core::JsResult<()> {
    use crate::v8_compat::{into_v8_fn1, into_v8_fn2, into_v8_fn3};
    use lumen_core::ext::JsRuntime as _;

    let queue = rt.notification_queue();

    let show = {
        let q = Arc::clone(&queue);
        into_v8_fn3(move |id: u32, title: String, body: String| -> bool {
            match q.lock() {
                Ok(mut queue) => {
                    queue.push(NotificationRequest { id, title, body });
                    true
                }
                Err(_) => false,
            }
        })
    };
    rt.register_native("_lumen_show_notification", show)?;

    let close = into_v8_fn1(move |_id: u32| {});
    rt.register_native("_lumen_notification_close", close)?;

    let perm = match mode {
        NotifPermMode::Denied => "denied",
        NotifPermMode::Granted => "granted",
        NotifPermMode::Interactive => "default",
    };
    let prompts = rt.permission_request_queue();
    let request_permission = into_v8_fn1(move |gesture: bool| -> String {
        if mode != NotifPermMode::Interactive {
            return perm.to_string();
        }
        let name = prompt_name("notifications", gesture);
        if let Ok(mut q) = prompts.lock()
            && !q.contains(&name)
        {
            q.push(name);
        }
        "pending".to_string()
    });
    rt.register_native("_lumen_notification_request_permission", request_permission)?;

    // UX-PERMISSIONS-4: the same queue serves the other prompting APIs
    // (`getUserMedia` → "microphone", `clipboard.readText()` → "clipboard-read").
    // Outside the interactive mode the native is absent and `_lumen_ask_permission`
    // grants at once, as those APIs did before they could ask.
    if mode == NotifPermMode::Interactive {
        let prompts = rt.permission_request_queue();
        let prompt = into_v8_fn2(move |name: String, gesture: bool| -> bool {
            let name = prompt_name(&name, gesture);
            if let Ok(mut q) = prompts.lock()
                && !q.contains(&name)
            {
                q.push(name);
            }
            true
        });
        rt.register_native("_lumen_permission_prompt", prompt)?;
    }

    rt.eval(&format!("globalThis.__LUMEN_NOTIF_PERM = '{perm}';"))?;
    rt.eval(NOTIFICATIONS_SHIM)?;
    Ok(())
}

// ─── JavaScript shim ─────────────────────────────────────────────────────────

#[cfg(feature = "v8-backend")]
const NOTIFICATIONS_SHIM: &str = r#"(function() {
  'use strict';

  // Permission state shared by all Notification instances on this page.
  var _permission = (typeof __LUMEN_NOTIF_PERM !== 'undefined')
    ? __LUMEN_NOTIF_PERM : 'default';
  try { delete globalThis.__LUMEN_NOTIF_PERM; } catch(e) {}

  var _next_id = 1;
  // Active (not yet closed) Notification instances keyed by id.
  // Kept so future click/close delivery can find the right instance.
  var _active = {};

  // ── constructor ────────────────────────────────────────────────────────────

  /**
   * Notification(title[, options]) — W3C Notifications API Level 1 §2.
   *
   * Fires 'show' when permission is 'granted'; otherwise fires 'error'
   * and never shows.
   */
  function Notification(title, options) {
    if (!(this instanceof Notification)) {
      throw new TypeError(
        "Failed to construct 'Notification': Please use the 'new' operator."
      );
    }
    if (arguments.length === 0) {
      throw new TypeError(
        "Failed to construct 'Notification': 1 argument required, but 0 present."
      );
    }

    options = (options !== null && typeof options === 'object') ? options : {};

    this._id = _next_id++;
    this._closed = false;
    this._listeners = Object.create(null);

    // Required
    this.title = String(title);

    // Optional option bag
    this.dir           = options.dir   || 'auto';
    this.lang          = options.lang  || '';
    this.body          = (typeof options.body  === 'string') ? options.body  : '';
    this.tag           = (typeof options.tag   === 'string') ? options.tag   : '';
    this.icon          = (typeof options.icon  === 'string') ? options.icon  : '';
    this.badge         = (typeof options.badge === 'string') ? options.badge : '';
    this.image         = (typeof options.image === 'string') ? options.image : '';
    this.data          = (options.data !== undefined)        ? options.data  : null;
    this.requireInteraction = !!options.requireInteraction;
    this.silent        = options.silent === true;
    this.renotify      = !!options.renotify;
    this.timestamp     = (typeof options.timestamp === 'number')
      ? options.timestamp : Date.now();
    this.vibrate       = Array.isArray(options.vibrate) ? options.vibrate : [];

    // Event handlers
    this.onclick  = null;
    this.onclose  = null;
    this.onerror  = null;
    this.onshow   = null;

    _active[this._id] = this;

    // Spec §6: if permission is granted, queue a task to show the notification.
    if (_permission === 'granted') {
      var self = this;
      try {
        _lumen_show_notification(this._id, this.title, this.body);
      } catch(e) {}
      queueMicrotask(function() {
        if (!self._closed) {
          self._fire('show');
        }
      });
    } else {
      // Spec §2.3 constructor step: permission not "granted" (denied, default,
      // or a non-secure context) → queue a task to fire `error` on this and
      // return it unshown. Deferred so handlers assigned right after `new`
      // still hear it (WPT constructor-non-secure.html, BUG-642).
      var failed = this;
      queueMicrotask(function() {
        failed._fire('error');
      });
    }
  }

  // ── instance methods ───────────────────────────────────────────────────────

  /**
   * close() — dismiss the notification and fire the 'close' event.
   */
  Notification.prototype.close = function() {
    if (this._closed) return;
    this._closed = true;
    try { _lumen_notification_close(this._id); } catch(e) {}
    delete _active[this._id];
    this._fire('close');
  };

  Notification.prototype.addEventListener = function(type, fn, _opts) {
    if (typeof fn !== 'function') return;
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
  };

  Notification.prototype.removeEventListener = function(type, fn) {
    var lst = this._listeners[type];
    if (!lst) return;
    this._listeners[type] = lst.filter(function(f) { return f !== fn; });
  };

  Notification.prototype.dispatchEvent = function(event) {
    this._fire(event.type, event);
    return true;
  };

  /** Internal: construct and dispatch a Notification event. */
  Notification.prototype._fire = function(type, eventArg) {
    var ev = eventArg || new Event(type);
    var handler = this['on' + type];
    if (typeof handler === 'function') {
      try { handler.call(this, ev); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
    }
    var lst = this._listeners[type];
    if (lst) {
      var copy = lst.slice();
      for (var i = 0; i < copy.length; i++) {
        try { copy[i].call(this, ev); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
      }
    }
  };

  // ── static members ─────────────────────────────────────────────────────────

  /**
   * Notification.permission — read-only static string.
   * One of: "default" | "granted" | "denied".
   */
  Object.defineProperty(Notification, 'permission', {
    get: function() { return _permission; },
    enumerable: true,
    configurable: false,
  });

  /**
   * Notification.maxActions — maximum number of actions supported.
   * Phase 0: 0 (actions not implemented).
   */
  Object.defineProperty(Notification, 'maxActions', {
    value: 0,
    writable: false,
    enumerable: true,
    configurable: false,
  });

  /**
   * Notification.requestPermission([callback]) → Promise<"granted"|"denied">
   *
   * W3C spec §6.1: asks the shell for the current permission level.
   * Phase 0: no interactive dialog — shell returns a fixed value at init.
   */
  // Calls waiting for the user's answer in the interactive mode.
  var _waiting = [];
  function _apply(result) {
    var moved = (result !== _permission);
    _permission = result;
    // W3C Permissions §"permission state change": navigator.permissions
    // reports 'notifications' straight off Notification.permission, so any
    // PermissionStatus the page holds for it has to hear about the move
    // (BUG-386). Resolved at call time, not captured at install: the
    // Permissions shim installs after this one.
    if (moved && typeof _lumen_permission_state_changed === 'function') {
      try { _lumen_permission_state_changed('notifications'); } catch(e) {}
    }
  }
  function _finish(result, callback, resolve) {
    if (typeof callback === 'function') {
      try { callback(result); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
    }
    resolve(result);
  }
  // UX-USER-ACTIVATION: prompts raised without a live user activation are
  // answered from a saved decision only, never shown.
  function _gesture() {
    return typeof _lumen_user_activation_is_active !== 'function' || _lumen_user_activation_is_active();
  }
  Notification.requestPermission = function(callback) {
    return new Promise(function(resolve) {
      var result;
      try {
        result = _lumen_notification_request_permission(_gesture());
      } catch(e) {
        result = 'denied';
      }
      if (result === 'pending') {
        // Already decided → no prompt; otherwise wait for the shell.
        if (_permission === 'granted' || _permission === 'denied') {
          _finish(_permission, callback, resolve);
        } else {
          _waiting.push(function(r) { _finish(r, callback, resolve); });
        }
        return;
      }
      _apply(result);
      _finish(result, callback, resolve);
    });
  };

  // UX-PERMISSIONS-4: generic prompt for the other powerful APIs. Resolves
  // with 'granted' / 'denied' / 'default' (dismissed); without a shell prompt
  // queue (non-interactive runtime) it grants at once.
  var _asks = {};
  __lumen_C._lumen_ask_permission = function(name) {
    return new Promise(function(resolve) {
      // A decision set through `permissions.setPermission` (WebDriver BiDi)
      // answers at once — no popover for a driver that cannot click it.
      if (typeof _lumen_permission_override === 'function') {
        var forced = _lumen_permission_override(name);
        if (forced) { resolve(forced); return; }
      }
      if (typeof _lumen_permission_prompt !== 'function') { resolve('granted'); return; }
      (_asks[name] = _asks[name] || []).push(resolve);
      try { _lumen_permission_prompt(name, _gesture()); } catch (e) { _lumen_permission_settle(name, 'denied'); }
    });
  };
  __lumen_C._lumen_permission_settle = function(name, state) {
    if (state !== 'granted' && state !== 'denied') state = 'default';
    var w = _asks[name] || []; _asks[name] = [];
    for (var i = 0; i < w.length; i++) w[i](state);
  };

  /**
   * Internal: the shell reports the user's answer to a prompt raised by
   * requestPermission() (UX-PERMISSIONS-2). `default` = dismissed.
   */
  __lumen_C._lumen_notification_settle = function(state) {
    if (state !== 'granted' && state !== 'denied') state = 'default';
    _apply(state);
    var w = _waiting; _waiting = [];
    for (var i = 0; i < w.length; i++) w[i](state);
  };

  /**
   * Internal: the page gives up a grant it holds (WICG Relinquishing
   * Permissions, `navigator.permissions.revoke()`, BUG-652). Only a `granted`
   * moves, and only back to `default`: a page must not be able to lift its own
   * `denied`. The next requestPermission() asks the shell again.
   */
  __lumen_C._lumen_notification_relinquish = function() {
    if (_permission !== 'granted') return;
    _permission = 'default';
    if (typeof _lumen_permission_state_changed === 'function') {
      try { _lumen_permission_state_changed('notifications'); } catch(e) {}
    }
  };

  window.Notification = Notification;

  // ── ServiceWorkerRegistration integration (W3C Notifications API §5) ──────

  // showNotification(title, options) → Promise<undefined>
  // Creates a Notification through the SW registration, delegating to the
  // Notification constructor so it goes through the same permission check and
  // OS queue. Resolves immediately (Phase 0 — no delivery confirmation).
  //
  // getNotifications(filter?) → Promise<Notification[]>
  // Phase 0: returns an empty array. Persistent notification registry and
  // tag-based filtering are deferred to a future phase.
  if (typeof ServiceWorkerRegistration !== 'undefined') {
    ServiceWorkerRegistration.prototype.showNotification = function(title, options) {
      return new Promise(function(resolve) {
        new Notification(title, options);
        resolve(undefined);
      });
    };

    ServiceWorkerRegistration.prototype.getNotifications = function(_filter) {
      return new Promise(function(resolve) { resolve([]); });
    };
  }
})();"#;

// ─── tests ────────────────────────────────────────────────────────────────────

/// V8 test coverage for the Notifications API shim (the rquickjs twin was
/// removed in S12b-B19; this module ports its 26 tests to V8 verbatim).
#[cfg(all(test, feature = "v8-backend"))]
mod tests_v8 {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;

    // `Event`/`window`/`queueMicrotask` stubs — V8 has no DOM, so the shim's
    // `new Event(...)`, `window.Notification = ...` and 'show' dispatch need
    // minimal globals. Real V8 Promises are used as-is: `.then()` callbacks
    // run as microtasks, which V8 auto-drains between separate `eval` calls
    // (not within a single one — tests reading a `.then`-set variable split
    // setup and read into two `eval` calls for that reason).
    const STUBS: &str = r#"
        var window = globalThis;
        globalThis.Event = function(type, _init) { this.type = type; };
        globalThis.queueMicrotask = function(fn) { fn(); };
    "#;

    fn rt_with_notifications(allow: bool) -> V8JsRuntime {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(STUBS).unwrap();
        install_notifications_bindings_v8(&rt, allow).unwrap();
        rt
    }

    fn rt_with_sw_registration(allow: bool) -> V8JsRuntime {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(STUBS).unwrap();
        rt.eval("globalThis.ServiceWorkerRegistration = function() {};")
            .unwrap();
        install_notifications_bindings_v8(&rt, allow).unwrap();
        rt
    }

    #[test]
    fn permission_denied_by_default() {
        let rt = rt_with_notifications(false);
        assert_eq!(
            rt.eval("Notification.permission").unwrap(),
            JsValue::String("denied".to_string())
        );
    }

    #[test]
    fn interactive_request_waits_for_settle() {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(STUBS).unwrap();
        install_notifications_mode(&rt, NotifPermMode::Interactive).unwrap();
        assert_eq!(
            rt.eval("Notification.permission").unwrap(),
            JsValue::String("default".to_string())
        );
        rt.eval("var got = null; Notification.requestPermission().then(function(p) { got = p; });")
            .unwrap();
        assert_eq!(rt.take_permission_requests(), vec!["notifications".to_string()]);
        rt.eval("0").unwrap();
        assert_eq!(rt.eval("got").unwrap(), JsValue::Null);
        rt.eval(&settle_script("notifications", "granted")).unwrap();
        assert_eq!(rt.eval("got").unwrap(), JsValue::String("granted".to_string()));
        assert_eq!(
            rt.eval("Notification.permission").unwrap(),
            JsValue::String("granted".to_string())
        );
    }

    #[test]
    fn generic_prompt_queues_and_settles_per_name() {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(STUBS).unwrap();
        install_notifications_mode(&rt, NotifPermMode::Interactive).unwrap();
        rt.eval("var got = null; _lumen_ask_permission('microphone').then(function(p) { got = p; });")
            .unwrap();
        assert_eq!(rt.take_permission_requests(), vec!["microphone".to_string()]);
        rt.eval(&settle_script("clipboard-read", "granted")).unwrap();
        assert_eq!(rt.eval("got").unwrap(), JsValue::Null);
        rt.eval(&settle_script("microphone", "denied")).unwrap();
        assert_eq!(rt.eval("got").unwrap(), JsValue::String("denied".to_string()));
    }

    /// BUG-1689: a driver-set decision settles the request without queuing a
    /// popover prompt; an unset one still goes to the queue.
    #[test]
    fn generic_prompt_honours_embedder_override() {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(STUBS).unwrap();
        install_notifications_mode(&rt, NotifPermMode::Interactive).unwrap();
        rt.eval("globalThis._lumen_permission_override = function(n) { return n === 'microphone' ? 'denied' : ''; };")
            .unwrap();
        rt.eval("var got = null; _lumen_ask_permission('microphone').then(function(p) { got = p; });")
            .unwrap();
        rt.eval("0").unwrap();
        assert_eq!(rt.eval("got").unwrap(), JsValue::String("denied".to_string()));
        assert!(rt.take_permission_requests().is_empty());
        rt.eval("var got2 = null; _lumen_ask_permission('clipboard-read').then(function(p) { got2 = p; });")
            .unwrap();
        assert_eq!(rt.take_permission_requests(), vec!["clipboard-read".to_string()]);
    }

    #[test]
    fn generic_prompt_grants_without_shell_queue() {
        let rt = rt_with_notifications(false);
        rt.eval("var got = null; _lumen_ask_permission('microphone').then(function(p) { got = p; });")
            .unwrap();
        assert_eq!(rt.eval("got").unwrap(), JsValue::String("granted".to_string()));
    }

    #[test]
    fn permission_granted_when_allowed() {
        let rt = rt_with_notifications(true);
        assert_eq!(
            rt.eval("Notification.permission").unwrap(),
            JsValue::String("granted".to_string())
        );
    }

    #[test]
    fn request_permission_returns_string() {
        // V8 auto-drains microtasks between separate `eval` calls, so the
        // `.then()` scheduled below has already run by the time the second
        // `eval` reads `result` — unlike within a single `eval`.
        let rt = rt_with_notifications(false);
        rt.eval(
            r#"
var result = '';
Notification.requestPermission().then(function(p) { result = p; });
"#,
        )
        .unwrap();
        let perm = rt.eval("result").unwrap();
        assert_eq!(perm, JsValue::String("denied".to_string()));
    }

    #[test]
    fn request_permission_callback_called() {
        let rt = rt_with_notifications(true);
        let perm = rt
            .eval(
                r#"
var cbResult = '';
Notification.requestPermission(function(p) { cbResult = p; });
cbResult
"#,
            )
            .unwrap();
        assert_eq!(perm, JsValue::String("granted".to_string()));
    }

    #[test]
    fn notification_shows_when_granted() {
        let rt = rt_with_notifications(true);
        rt.eval("var n = new Notification('Hello', { body: 'World' });")
            .unwrap();
        let drained = rt.take_notification_requests();
        assert_eq!(drained.len(), 1);
        assert_eq!(drained[0].title, "Hello");
        assert_eq!(drained[0].body, "World");
    }

    #[test]
    fn notification_silent_when_denied() {
        let rt = rt_with_notifications(false);
        rt.eval("var n = new Notification('Hello');").unwrap();
        assert!(rt.take_notification_requests().is_empty());
    }

    #[test]
    fn onerror_fired_when_not_granted() {
        // BUG-642: a deferred microtask queue, so the handler is assigned after
        // `new` exactly as a page (and WPT constructor-non-secure.html) does it.
        let rt = rt_with_notifications(false);
        let fired = rt
            .eval(
                r#"
var q = [];
globalThis.queueMicrotask = function(fn) { q.push(fn); };
var errors = [];
var n = new Notification('x');
n.onerror = function(e) { errors.push('on:' + e.type); };
n.addEventListener('error', function(e) { errors.push('listener:' + e.type); });
while (q.length) q.shift()();
errors.join(',')
"#,
            )
            .unwrap();
        assert_eq!(
            fired,
            JsValue::String("on:error,listener:error".to_string())
        );
    }

    #[test]
    fn onerror_not_fired_when_granted() {
        let rt = rt_with_notifications(true);
        let fired = rt
            .eval(
                r#"
var q = [];
globalThis.queueMicrotask = function(fn) { q.push(fn); };
var errors = 0;
var n = new Notification('x');
n.onerror = function() { errors++; };
while (q.length) q.shift()();
errors
"#,
            )
            .unwrap();
        assert_eq!(fired, JsValue::Number(0.0));
    }

    #[test]
    fn notification_properties() {
        let rt = rt_with_notifications(false);
        rt.eval(
            r#"var n = new Notification('Title', { body: 'Body', tag: 'my-tag', silent: true });"#,
        )
        .unwrap();
        assert_eq!(rt.eval("n.title").unwrap(), JsValue::String("Title".to_string()));
        assert_eq!(rt.eval("n.body").unwrap(), JsValue::String("Body".to_string()));
        assert_eq!(rt.eval("n.tag").unwrap(), JsValue::String("my-tag".to_string()));
        assert_eq!(rt.eval("n.silent").unwrap(), JsValue::Bool(true));
    }

    #[test]
    fn notification_close_fires_event() {
        let rt = rt_with_notifications(false);
        let closed = rt
            .eval(
                r#"
var n = new Notification('Test');
var fired = false;
n.onclose = function() { fired = true; };
n.close();
fired
"#,
            )
            .unwrap();
        assert_eq!(closed, JsValue::Bool(true));
    }

    #[test]
    fn notification_close_idempotent() {
        let rt = rt_with_notifications(false);
        let count = rt
            .eval(
                r#"
var n = new Notification('Test');
var count = 0;
n.onclose = function() { count++; };
n.close();
n.close();
count
"#,
            )
            .unwrap();
        assert_eq!(count, JsValue::Number(1.0));
    }

    #[test]
    fn notification_add_remove_listener() {
        let rt = rt_with_notifications(false);
        let fired = rt
            .eval(
                r#"
var n = new Notification('Test');
var count = 0;
function handler() { count++; }
n.addEventListener('close', handler);
n.removeEventListener('close', handler);
n.close();
count === 0
"#,
            )
            .unwrap();
        assert_eq!(fired, JsValue::Bool(true));
    }

    #[test]
    fn show_queued_when_granted() {
        // Verifies that a notification shown with 'granted' permission is delivered
        // to the OS queue (separate from the JS 'show' event).
        let rt = rt_with_notifications(true);
        rt.eval("new Notification('Queued');").unwrap();
        let items = rt.take_notification_requests();
        assert_eq!(items.len(), 1, "expected 1 queued notification");
        assert_eq!(items[0].title, "Queued");
    }

    #[test]
    fn max_actions_is_zero() {
        let rt = rt_with_notifications(false);
        assert_eq!(
            rt.eval("Notification.maxActions").unwrap(),
            JsValue::Number(0.0)
        );
    }

    #[test]
    fn notification_requires_new() {
        let rt = rt_with_notifications(false);
        let threw = rt
            .eval(
                r#"
var threw = false;
try { Notification('no-new'); } catch(e) { threw = true; }
threw
"#,
            )
            .unwrap();
        assert_eq!(threw, JsValue::Bool(true));
    }

    #[test]
    fn drain_empty_queue_returns_empty() {
        let q: NotificationQueue = Arc::new(Mutex::new(Vec::new()));
        assert!(drain_notifications(&q).is_empty());
    }

    #[test]
    fn multiple_notifications_queued() {
        let rt = rt_with_notifications(true);
        rt.eval(
            r#"
new Notification('First');
new Notification('Second', { body: 'body2' });
new Notification('Third');
"#,
        )
        .unwrap();
        let drained = rt.take_notification_requests();
        assert_eq!(drained.len(), 3);
        assert_eq!(drained[0].title, "First");
        assert_eq!(drained[1].title, "Second");
        assert_eq!(drained[2].title, "Third");
    }

    #[test]
    fn drain_clears_queue() {
        let rt = rt_with_notifications(true);
        rt.eval("new Notification('X');").unwrap();
        let first = rt.take_notification_requests();
        let second = rt.take_notification_requests();
        assert_eq!(first.len(), 1);
        assert!(second.is_empty());
    }

    #[test]
    fn notification_title_coerced_to_string() {
        let rt = rt_with_notifications(false);
        rt.eval("var n = new Notification(42);").unwrap();
        assert_eq!(rt.eval("n.title").unwrap(), JsValue::String("42".to_string()));
    }

    #[test]
    fn no_args_throws_type_error() {
        let rt = rt_with_notifications(false);
        let threw = rt
            .eval(
                r#"
var threw = false;
try { new Notification(); } catch(e) { threw = e instanceof TypeError; }
threw
"#,
            )
            .unwrap();
        assert_eq!(threw, JsValue::Bool(true));
    }

    #[test]
    fn permission_mutation_via_request_permission() {
        let rt = rt_with_notifications(true);
        rt.eval(
            r#"
var result = '';
Notification.requestPermission().then(function(p) { result = p; });
"#,
        )
        .unwrap();
        let perm = rt.eval("result").unwrap();
        assert_eq!(perm, JsValue::String("granted".to_string()));
    }

    /// BUG-386: `navigator.permissions` reads 'notifications' straight off
    /// `Notification.permission`, so a `PermissionStatus` the page is holding
    /// has to be told when `requestPermission()` moves it. The native is
    /// swapped here because the shell currently hands the same value to both
    /// halves of the install, so the value never moves on its own.
    #[test]
    fn request_permission_notifies_the_permissions_api_on_a_move() {
        let rt = rt_with_notifications(false);
        rt.eval(
            r#"
var notified = [];
__lumen_C._lumen_permission_state_changed = function(name) { notified.push(name); };
__lumen_C._lumen_notification_request_permission = function() { return 'granted'; };
Notification.requestPermission();
"#,
        )
        .unwrap();
        assert_eq!(
            rt.eval("notified.join(',')").unwrap(),
            JsValue::String("notifications".to_string())
        );
    }

    /// A second call changes nothing, so nothing is announced — a `change`
    /// event for an unmoved value would misreport the engine's state.
    #[test]
    fn request_permission_is_silent_when_the_value_does_not_move() {
        let rt = rt_with_notifications(false);
        rt.eval(
            r#"
var notified = [];
__lumen_C._lumen_permission_state_changed = function(name) { notified.push(name); };
Notification.requestPermission();
Notification.requestPermission();
"#,
        )
        .unwrap();
        assert_eq!(rt.eval("notified.length === 0").unwrap(), JsValue::Bool(true));
    }

    /// BUG-652: `permissions.revoke()` gives a grant back through this hook —
    /// `granted` falls to `default` and is announced; the move happens once.
    #[test]
    fn relinquish_moves_granted_to_default_once() {
        let rt = rt_with_notifications(true);
        rt.eval(
            r#"
var notified = [];
__lumen_C._lumen_permission_state_changed = function(name) { notified.push(name); };
_lumen_notification_relinquish();
_lumen_notification_relinquish();
"#,
        )
        .unwrap();
        assert_eq!(rt.eval("Notification.permission").unwrap(), JsValue::String("default".to_string()));
        assert_eq!(rt.eval("notified.join(',')").unwrap(), JsValue::String("notifications".to_string()));
    }

    /// A page must not lift its own block: `denied` does not move.
    #[test]
    fn relinquish_leaves_denied_alone() {
        let rt = rt_with_notifications(false);
        rt.eval("_lumen_notification_relinquish();").unwrap();
        assert_eq!(rt.eval("Notification.permission").unwrap(), JsValue::String("denied".to_string()));
    }

    #[test]
    fn onshow_not_fired_when_denied() {
        let rt = rt_with_notifications(false);
        let shown = rt
            .eval(
                r#"
var shown = false;
var n = new Notification('Hi');
n.onshow = function() { shown = true; };
shown
"#,
            )
            .unwrap();
        assert_eq!(shown, JsValue::Bool(false));
    }

    #[test]
    fn notification_data_preserved() {
        let rt = rt_with_notifications(false);
        rt.eval("var n = new Notification('X', { data: 42 });").unwrap();
        assert_eq!(rt.eval("n.data").unwrap(), JsValue::Number(42.0));
    }

    // ── ServiceWorkerRegistration tests ───────────────────────────────────────

    #[test]
    fn sw_show_notification_returns_promise() {
        let rt = rt_with_sw_registration(true);
        let is_promise = rt
            .eval(
                r#"
var reg = new ServiceWorkerRegistration();
var p = reg.showNotification('SW hello', { body: 'world' });
typeof p.then === 'function'
"#,
            )
            .unwrap();
        assert_eq!(
            is_promise,
            JsValue::Bool(true),
            "showNotification() should return a thenable"
        );
    }

    #[test]
    fn sw_show_notification_queues_to_os() {
        let rt = rt_with_sw_registration(true);
        rt.eval(
            r#"
var reg = new ServiceWorkerRegistration();
reg.showNotification('SW push', { body: 'payload' });
"#,
        )
        .unwrap();
        let drained = rt.take_notification_requests();
        assert_eq!(drained.len(), 1, "notification should reach OS queue");
        assert_eq!(drained[0].title, "SW push");
        assert_eq!(drained[0].body, "payload");
    }

    #[test]
    fn sw_show_notification_silent_when_denied() {
        let rt = rt_with_sw_registration(false);
        rt.eval(
            r#"
var reg = new ServiceWorkerRegistration();
reg.showNotification('Silent');
"#,
        )
        .unwrap();
        assert!(
            rt.take_notification_requests().is_empty(),
            "showNotification() must respect denied permission"
        );
    }

    #[test]
    fn sw_get_notifications_returns_empty_array() {
        let rt = rt_with_sw_registration(true);
        rt.eval(
            r#"
var reg = new ServiceWorkerRegistration();
var result = -1;
reg.getNotifications().then(function(list) { result = list.length; });
"#,
        )
        .unwrap();
        let len = rt.eval("result").unwrap();
        assert_eq!(
            len,
            JsValue::Number(0.0),
            "getNotifications() should resolve with empty array"
        );
    }

    #[test]
    fn sw_get_notifications_with_filter_returns_empty_array() {
        let rt = rt_with_sw_registration(true);
        rt.eval(
            r#"
var reg = new ServiceWorkerRegistration();
var result = -1;
reg.getNotifications({ tag: 'news' }).then(function(list) { result = list.length; });
"#,
        )
        .unwrap();
        let len = rt.eval("result").unwrap();
        assert_eq!(
            len,
            JsValue::Number(0.0),
            "getNotifications({{tag}}) should still resolve with empty array in Phase 0"
        );
    }
}
