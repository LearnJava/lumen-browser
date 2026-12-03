//! Shared Worker implementation (WHATWG HTML §10.2, stub).
//!
//! `new SharedWorker(url, name)` connects to a single worker that is **shared**
//! between all same-process clients with the same identity key (name, or URL
//! when the name is empty).  Unlike a dedicated [`crate::worker`], a shared
//! worker is **not** spawned per call: the first connection spawns one
//! `std::thread` running its own [`V8JsRuntime`]; later connections (from any
//! page) reuse it and only register a fresh `MessagePort`. The rquickjs
//! backend was removed in S12b-B18 — V8 is now the only backend.
//!
//! Identity & lifetime are therefore process-global: a [`HUB_V8`] keyed by the
//! identity string maps to the live worker thread.  Each connection is assigned
//! a globally-unique **port id** ([`PORT_COUNTER`]).
//!
//! **Client → worker:** `port.postMessage(data)` → `_lumen_sw_post(key, pid,
//! json)` → [`SwInMsg::Post`] over the worker's `mpsc` channel.
//!
//! **Worker → client:** inside the worker, `connectEvent.ports[0].postMessage`
//! → `_lumen_sw_port_reply(pid, json)`, which looks up the *connecting client's*
//! outbox (registered at connect time) and pushes `(pid, json)`.  Each page
//! runtime owns one outbox; it drains its own messages on every event-loop
//! tick via `pump_shared_workers()`, which calls
//! `_lumen_deliver_shared_worker_messages(msgs)` to route each payload to the
//! matching client `port` by id.
//!
//! External (`http(s):`) script URLs are fetched synchronously via the shared
//! `JsFetchProvider` bridge (BUG-364, `crate::worker::fetch_worker_script`),
//! resolved against the document base URL in the JS shim; `blob:` / `data:`
//! scripts still resolve locally (identical to the dedicated-worker
//! resolver). If the fetch fails, the worker never connects and `onerror`
//! fires once instead of running an empty script.
//!
//! **Uncaught-exception reporting (BUG-905, corrects BUG-591's original
//! shape):** a *runtime* exception anywhere in the shared worker's global
//! scope (top-level script body, `onconnect`, a port's `onmessage`, a flushed
//! timer callback) runs HTML LS "report the exception" **at that scope only**
//! and stops there — logged to the console, never forwarded — because a
//! shared worker has no single owning client the way a dedicated
//! [`crate::worker`] does (HTML LS §10.2.6). A top-level *parse/load* failure
//! is the one case that still reaches every connected client, as a plain
//! `error` `Event` rather than an `ErrorEvent`: the script body never ran, so
//! there is no scope to report at in the first place.
//! [`run_shared_worker_thread_v8`] pushes that failure straight into every
//! live port's [`crate::worker::WorkerErrorQueue`] entry tracked by
//! `error_ports` (and replays it to a client that connects afterwards); each
//! client's `V8JsRuntime::pump_shared_workers` drains its own queue and fires
//! the event at the matching `SharedWorker` instance via
//! `_lumen_deliver_shared_worker_errors`.

use std::sync::{Arc, Mutex};

#[cfg(feature = "v8-backend")]
use std::collections::HashMap;
#[cfg(feature = "v8-backend")]
use std::sync::OnceLock;
#[cfg(feature = "v8-backend")]
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
#[cfg(feature = "v8-backend")]
use std::sync::mpsc::{self, Receiver, Sender};
#[cfg(feature = "v8-backend")]
use std::thread;

#[cfg(feature = "v8-backend")]
use crate::v8_compat::{into_v8_fn0, into_v8_fn1, into_v8_fn2, into_v8_fn3, into_v8_fn4};
#[cfg(feature = "v8-backend")]
use crate::v8_runtime::V8JsRuntime;
#[cfg(feature = "v8-backend")]
use lumen_core::JsResult;
#[cfg(feature = "v8-backend")]
use lumen_core::ext::JsRuntime as _;

// ─── shared types ───────────────────────────────────────────────────────────────

/// Outbound queue owned by a single page runtime.
///
/// Worker threads push `(port_id, json_string)` pairs destined for that
/// runtime's client ports; the runtime drains it via `drain_messages`.
pub type SharedWorkerOutbox = Arc<Mutex<Vec<(u32, String)>>>;

/// Message sent from a client (main JS thread) to a shared-worker thread.
#[cfg(feature = "v8-backend")]
enum SwInMsg {
    /// A new client connected: register `port_id` → its `outbox`/`errors`,
    /// then fire the `connect` event in the worker with a worker-side port
    /// for `port_id`. `errors` is the connecting client's own
    /// [`crate::worker::WorkerErrorQueue`], registered so a later uncaught
    /// exception in the worker can be broadcast to this client too (BUG-591).
    Connect {
        port_id: u32,
        outbox: SharedWorkerOutbox,
        errors: crate::worker::WorkerErrorQueue,
    },
    /// JSON-serialised data from `port.postMessage(data)` on the client side.
    Post { port_id: u32, json: String },
    /// The client closed its port — drop the worker-side mapping.
    Close { port_id: u32 },
}

/// Live shared-worker thread plus its inbound channel.
#[cfg(feature = "v8-backend")]
struct SharedWorkerThread {
    /// Channel used to deliver `Connect` / `Post` / `Close` to the worker loop.
    tx: Sender<SwInMsg>,
    /// Join handle, kept so the thread is joined when the hub entry is dropped.
    _thread: thread::JoinHandle<()>,
}

/// Monotonic source of globally-unique port ids (one per `SharedWorker`).
#[cfg(feature = "v8-backend")]
static PORT_COUNTER: AtomicU32 = AtomicU32::new(1);

/// Per-page record of `SharedWorker` client ports it has connected (port id →
/// identity key) — a `V8JsRuntime` field, read only by its own `Drop` (BUG-1000).
/// The hub (`HUB_V8`) is process-global and has no notion of "this page went
/// away"; this map is what lets a page's teardown reach it anyway.
#[cfg(feature = "v8-backend")]
pub type SharedWorkerClientPorts = Arc<Mutex<HashMap<u32, String>>>;

/// Close every port a page ever opened (BUG-1000, called from
/// `V8JsRuntime::drop`) — same effect as that page's script calling
/// `port.close()` on each, so a worker left with no other client notices via
/// the same emptied-`ports`-map check as an explicit close and terminates
/// itself rather than outliving the page indefinitely.
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn close_all_client_ports_v8(ports: &SharedWorkerClientPorts) {
    let drained: Vec<(u32, String)> = std::mem::take(&mut *ports.lock().unwrap()).into_iter().collect();
    for (port_id, key) in drained {
        close_shared_worker_port_v8(&key, port_id);
    }
}

/// Drain all messages a runtime's shared-worker ports have received.
///
/// Returns the drained `(port_id, json)` list and clears the queue atomically.
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub fn drain_messages(outbox: &SharedWorkerOutbox) -> Vec<(u32, String)> {
    std::mem::take(&mut outbox.lock().unwrap())
}

// ─── JS shims ────────────────────────────────────────────────────────────────

/// Worker-thread global scope shim (evaluated inside each shared-worker context).
#[cfg(feature = "v8-backend")]
const SHARED_WORKER_GLOBAL_SHIM: &str = r#"(function() {
  var _connectListeners = [];
  var _onconnect = null;
  var _ports = {};   // port_id → worker-side MessagePort

  globalThis.self = globalThis;

  // `SharedWorkerGlobalScope` (BUG-777) — see the factory's own comment in
  // `crate::dom::WORKER_LOCATION_NAVIGATOR_SHIM`.
  if (typeof _lumen_define_worker_scope === 'function') {
    _lumen_define_worker_scope('SharedWorkerGlobalScope');
  }

  // `location` — HTML LS §10.2.4, built from the Rust-set
  // `_lumen_worker_location_url` (BUG-776). Same two lines as the dedicated
  // worker's shim; the `WorkerLocation` class and the `navigator` singleton
  // are shared (`crate::dom::WORKER_LOCATION_NAVIGATOR_SHIM`).
  if (typeof _lumen_make_worker_location === 'function') {
    globalThis.location = _lumen_make_worker_location(
      typeof _lumen_worker_location_url === 'string' ? _lumen_worker_location_url : '');
  }
  // BUG-1208: `WindowOrWorkerGlobalScope.origin` — same URL as `location`
  // above.
  if (typeof _lumen_make_worker_origin === 'function') {
    globalThis.origin = _lumen_make_worker_origin(
      typeof _lumen_worker_location_url === 'string' ? _lumen_worker_location_url : '');
  }

  // `isSecureContext` (BUG-766) — same rule as the dedicated-worker twin
  // (`worker.rs`'s `worker_global_shim`), computed from the same
  // `_lumen_worker_location_url` `location` was just built from.
  if (typeof _lumen_worker_secure_context_for === 'function') {
    Object.defineProperty(globalThis, 'isSecureContext', {
      value: _lumen_worker_secure_context_for(
        typeof _lumen_worker_location_url === 'string' ? _lumen_worker_location_url : ''),
      enumerable: true, configurable: true,
    });
  }
  // BUG-1688: `crypto.subtle`/`CryptoKey` are `[SecureContext]`; the crypto shim leaves
  // them to this point, where `isSecureContext` is known.
  if (typeof _lumen_crypto_expose_secure === 'function') {
    if (globalThis.isSecureContext !== false) _lumen_crypto_expose_secure();
    delete globalThis._lumen_crypto_expose_secure;
  }

  // Report an uncaught exception from onconnect/onmessage/a flushed timer.
  // HTML LS §8.1.3.6 then §10.2.6: it fires `error` at this global scope and
  // stops there — a shared worker's runtime error has no single owning
  // client to forward to (unlike a dedicated worker, BUG-905), so a report
  // that nothing cancelled goes to the console, never to
  // `_lumen_sw_report_error`/any connected `SharedWorker.onerror`.
  // `filename`/`lineno`/`colno` are best-effort-parsed from `.stack`, same
  // technique as the dedicated-worker twin (`worker.rs`'s
  // `_lumen_report_worker_exception`), whose long comment covers the
  // re-entrancy guard and the `<anonymous>` fallback too.
  var _onerror = null;
  var _errListeners = [];
  var _reportingError = false;

  function _lumen_sw_report_exception(err, argFile, argLine, argCol) {
    var message = (err instanceof Error) ? String(err.message) : String(err);
    var filename = (typeof argFile === 'string') ? argFile : '';
    var lineno = (typeof argLine === 'number') ? argLine : 0;
    var colno = (typeof argCol === 'number') ? argCol : 0;
    if (!filename && err && typeof err.stack === 'string') {
      var lines = err.stack.split('\n');
      for (var i = 0; i < lines.length; i++) {
        var m = /at (?:.*\()?([^\s()]+):(\d+):(\d+)\)?\s*$/.exec(lines[i]);
        if (m) { filename = m[1]; lineno = +m[2]; colno = +m[3]; break; }
      }
    }
    if (!filename || filename === '<anonymous>') {
      filename = (globalThis.location && globalThis.location.href) || '';
    }
    // Read by `run_shared_worker_thread_v8` for the top-level script only, to
    // tell a runtime failure (this function ran, so the global is now a
    // boolean) apart from a compile/parse failure (never reaches this
    // function at all, so the global stays `undefined`) — see
    // `eval_and_report_via_runtime_only`. The value itself no longer gates
    // anything: cancelled or not, a runtime error stops at this scope.
    __lumen_C._lumen_worker_error_cancelled = false;
    if (_reportingError) { _lumen_sw_console_log('[ERR]  ' + message); return; }
    _reportingError = true;
    var cancelled = false;
    try {
      if (typeof _onerror === 'function') {
        try {
          if (_onerror.call(globalThis, message, filename, lineno, colno, err) === true) {
            cancelled = true;
          }
        } catch (e) { _lumen_sw_report_exception(e); }
      }
      if (_errListeners.length) {
        var ev = new ErrorEvent('error', {
          message: message, filename: filename, lineno: lineno, colno: colno,
          error: err, bubbles: false, cancelable: true,
        });
        ev.target = globalThis;
        for (var i = 0; i < _errListeners.length; i++) {
          try { _errListeners[i].call(globalThis, ev); }
          catch (e) { _lumen_sw_report_exception(e); }
        }
        if (ev.defaultPrevented) cancelled = true;
      }
    } finally { _reportingError = false; }
    __lumen_C._lumen_worker_error_cancelled = cancelled;
    if (!cancelled) _lumen_sw_console_log('[ERR]  ' + message);
  }

  Object.defineProperty(globalThis, 'onconnect', {
    get: function() { return _onconnect; },
    set: function(fn) { _onconnect = typeof fn === 'function' ? fn : null; },
    configurable: true,
  });

  Object.defineProperty(globalThis, 'onerror', {
    get: function() { return _onerror; },
    set: function(fn) { _onerror = typeof fn === 'function' ? fn : null; },
    configurable: true,
  });

  globalThis.addEventListener = function(type, fn, _opts) {
    if (typeof fn !== 'function') return;
    if (type === 'connect') _connectListeners.push(fn);
    else if (type === 'error') _errListeners.push(fn);   // BUG-813
  };
  globalThis.removeEventListener = function(type, fn) {
    var list = type === 'connect' ? _connectListeners : (type === 'error' ? _errListeners : null);
    if (!list) return;
    var i = list.indexOf(fn);
    if (i !== -1) list.splice(i, 1);
  };

  // Worker-side MessagePort for a single client connection.
  function _makePort(pid) {
    var port = {
      _pid: pid,
      _onmessage: null,
      _listeners: [],
      postMessage: function(data) { _lumen_sw_port_reply(pid, JSON.stringify(data)); },
      start: function() {},
      close: function() {},
      addEventListener: function(type, fn) {
        if (type === 'message' && typeof fn === 'function') this._listeners.push(fn);
      },
      removeEventListener: function(type, fn) {
        if (type === 'message') {
          var i = this._listeners.indexOf(fn);
          if (i !== -1) this._listeners.splice(i, 1);
        }
      },
      _deliver: function(data) {
        // Lumen's MessageEvent constructor takes (data, init) — see dom.rs shim.
        var ev;
        try { ev = new MessageEvent(data, { bubbles: false, cancelable: false, ports: [] }); }
        catch (e) { ev = { type: 'message', data: data, bubbles: false, cancelable: false, ports: [] }; }
        ev.target = this;
        if (this._onmessage) { try { this._onmessage(ev); } catch(e) { _lumen_sw_report_exception(e); } }
        for (var i = 0; i < this._listeners.length; i++) {
          try { this._listeners[i](ev); } catch(e) { _lumen_sw_report_exception(e); }
        }
      },
    };
    Object.defineProperty(port, 'onmessage', {
      get: function() { return this._onmessage; },
      set: function(fn) { this._onmessage = typeof fn === 'function' ? fn : null; },
      configurable: true,
    });
    return port;
  }

  // Called by the Rust loop when a new client connects.
  __lumen_C._lumen_sw_dispatch_connect = function(pid) {
    var port = _makePort(pid);
    _ports[pid] = port;
    var ev = { type: 'connect', target: globalThis, source: port,
               ports: [port], bubbles: false, cancelable: false };
    if (_onconnect) { try { _onconnect(ev); } catch(e) { _lumen_sw_report_exception(e); } }
    for (var i = 0; i < _connectListeners.length; i++) {
      try { _connectListeners[i](ev); } catch(e) { _lumen_sw_report_exception(e); }
    }
  };

  // Called by the Rust loop for each client port.postMessage.
  __lumen_C._lumen_sw_dispatch_port_message = function(pid, data) {
    var port = _ports[pid];
    if (port) port._deliver(data);
  };

  // Called by the Rust loop when a client closes its port.
  __lumen_C._lumen_sw_dispatch_port_close = function(pid) {
    delete _ports[pid];
  };

  // Console (BUG-1782): the full standard surface from `CONSOLE_SHIM`'s
  // factory, one prefixed stderr native as the sink.
  globalThis.console = _lumen_make_console(function(level, text) {
    _lumen_sw_console_log(level === 'warn' ? '[WARN] ' + text : level === 'error' ? '[ERR]  ' + text : text);
  });

  // importScripts(url1[, url2, …]) — WHATWG Web Workers §4.2.3 (BUG-778:
  // previously an unconditional throw for every URL, including `data:`; now
  // matches the dedicated worker's own resolution — `data:` inline, and
  // anything else resolved against the worker's own script URL
  // (`_lumen_worker_base_url`, empty for a blob:/data: worker) and fetched
  // over the network. `blob:` still fails — see
  // `install_shared_worker_globals_v8`'s doc comment on why.
  globalThis.importScripts = function() {
    // HTML LS §10.2.3: unavailable in a module worker, unconditionally and
    // before any URL is looked at (BUG-777) — the module graph is the only
    // way such a scope may pull code in.
    if (typeof _lumen_worker_is_module !== 'undefined' && _lumen_worker_is_module) {
      throw new TypeError('importScripts() is not available in a module worker');
    }
    for (var i = 0; i < arguments.length; i++) {
      var u = String(arguments[i]);
      var resolved = u;
      if (u.indexOf('://') === -1 && u.slice(0, 5) !== 'data:' && u.slice(0, 5) !== 'blob:'
          && typeof _lumen_worker_base_url === 'string' && _lumen_worker_base_url) {
        try { resolved = new URL(u, _lumen_worker_base_url).href; } catch (e) { resolved = u; }
      }
      var script = _lumen_import_scripts_resolve(resolved);
      if (script === null || script === undefined) {
        throw new Error('importScripts: cannot load script: ' + resolved);
      }
      _lumen_import_script(script);
    }
  };

  // Timers come from the shim shared with the dedicated-worker scope
  // (`crate::worker_shims::WORKER_TIMERS_SHIM`, evaluated as its own IIFE right
  // after this one) — deadline-ordered and driven by this thread's own wait
  // rather than only by an incoming port message (BUG-815).

  // Exposed so the shared net shim (`crate::worker_net::WORKER_NET_SHIM`,
  // evaluated as a separate IIFE after this one) routes a throwing
  // fetch/XHR listener through the same reporting path (BUG-591 shape,
  // BUG-778 scope).
  __lumen_C._lumen_worker_exception_reporter = _lumen_sw_report_exception;

  // close() — HTML LS §10.2.4 "close a worker" for a shared worker
  // (BUG-778): discard further queued tasks, including a not-yet-delivered
  // `connect`. `_lumen_worker_self_close` flips the shared flag
  // `run_shared_worker_thread_v8`'s message loop polls.
  // `_lumen_worker_closed` is the JS-visible half of the same flag, read by
  // `WORKER_TIMERS_SHIM`'s task loop so a `close()` from inside a timer stops
  // the remaining due timers of that very flush (BUG-815).
  globalThis.close = function() {
    __lumen_C._lumen_worker_closed = true;
    _lumen_worker_self_close();
  };
})();
"#;

/// Main-thread `SharedWorker` class shim (evaluated in the page JS context).
///
/// Depends on the `_lumen_sw_connect` / `_lumen_sw_post` / `_lumen_sw_close`
/// native bindings, plus `_lumen_blob_url_entry` / `TextDecoder` / `atob` from the
/// core DOM shim for blob-/data-URL script resolution.
#[cfg(feature = "v8-backend")]
const SHARED_WORKER_SHIM: &str = r#"(function() {
  var _clientPorts = {};            // port_id → client-side MessagePort
  var _sharedWorkerInstances = {};  // port_id → owning SharedWorker instance

  // Returns { script, url }: `script` is a String, or `null` when an
  // external URL's network fetch failed (BUG-364) — the caller must not
  // spawn a worker thread in that case, only fire `error` on the
  // SharedWorker instance. `url` is the worker's own script URL (the opaque
  // URL itself for a blob:/data: worker) — threaded down to the worker thread,
  // where it becomes `location` (BUG-776) and the base its `importScripts()`/
  // `fetch()`/`XMLHttpRequest` resolve a relative target against (BUG-778).
  function _resolveScript(url) {
    var u = String(url || '');
    if (u.startsWith('blob:')) {
      var blob = (typeof _lumen_blob_url_entry === 'function') ? _lumen_blob_url_entry(u) : null;
      if (blob && blob._bytes) {
        try { return { script: new TextDecoder().decode(blob._bytes), url: u }; }
        catch(e) { return { script: '', url: u }; }
      }
      return { script: '', url: u };
    }
    if (u.startsWith('data:')) {
      var comma = u.indexOf(',');
      if (comma === -1) return { script: '', url: u };
      var meta = u.slice(5, comma), content = u.slice(comma + 1);
      if (meta.indexOf('base64') !== -1) {
        try { return { script: atob(content), url: u }; } catch(e) { return { script: '', url: u }; }
      }
      try { return { script: decodeURIComponent(content), url: u }; }
      catch(e) { return { script: content, url: u }; }
    }
    // External URL: resolve against the document base and fetch the script
    // body synchronously (previously never hit the network at all).
    var abs = _url_resolve(u, _lumen_document_base_url());
    var fetched = _lumen_sw_fetch_script(abs);
    var ok = (typeof fetched === 'string');
    // BUG-984: `location` inside the shared worker must report the final
    // URL after redirects, not the constructor URL the fetch was issued for.
    var finalUrl = (ok && typeof _lumen_sw_fetch_script_url === 'function')
      ? (_lumen_sw_fetch_script_url() || abs) : abs;
    return { script: ok ? fetched : null, url: finalUrl };
  }

  // A port for a SharedWorker whose script failed to fetch: never delivers
  // or accepts anything, matching the "worker never started" outcome.
  function _makeDeadClientPort() {
    return {
      onmessage: null,
      postMessage: function() {},
      start: function() {},
      close: function() {},
      addEventListener: function() {},
      removeEventListener: function() {},
    };
  }

  function _makeClientPort(pid, key) {
    var port = {
      _pid: pid,
      _key: key,
      _onmessage: null,
      _listeners: [],
      postMessage: function(data) { _lumen_sw_post(this._key, this._pid, JSON.stringify(data)); },
      start: function() {},   // auto-started: Lumen always delivers
      close: function() { _lumen_sw_close(this._key, this._pid); },
      addEventListener: function(type, fn) {
        if (type === 'message' && typeof fn === 'function') this._listeners.push(fn);
      },
      removeEventListener: function(type, fn) {
        if (type === 'message') {
          var i = this._listeners.indexOf(fn);
          if (i !== -1) this._listeners.splice(i, 1);
        }
      },
      // `data` is the already parsed structured-clone value — parsing it again
      // would turn a JSON-text string payload into an object (BUG-1814).
      _deliver: function(data) {
        // Lumen's MessageEvent constructor takes (data, init) — see dom.rs shim.
        var ev;
        try { ev = new MessageEvent(data, { bubbles: false, cancelable: false, ports: [] }); }
        catch (e) { ev = { type: 'message', data: data, bubbles: false, cancelable: false, ports: [] }; }
        ev.target = this;
        if (this._onmessage) { try { this._onmessage(ev); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } }
        for (var i = 0; i < this._listeners.length; i++) {
          try { this._listeners[i](ev); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
        }
      },
    };
    Object.defineProperty(port, 'onmessage', {
      get: function() { return this._onmessage; },
      set: function(fn) { this._onmessage = typeof fn === 'function' ? fn : null; },
      configurable: true,
    });
    return port;
  }

  function SharedWorker(url, options) {
    // `optional (DOMString or WorkerOptions) options` (HTML LS §10.3): a
    // string is still the legacy name, an object is a full `WorkerOptions`
    // dictionary. Before BUG-777 every value went through `String(options)`,
    // so `{name: 'x'}` opened a worker keyed `name:[object Object]` — two
    // clients passing the same dictionary shared a worker that a third,
    // passing the same name as a string, could not reach.
    var opts = _lumen_parse_shared_worker_options(options);
    var nm = opts.name;
    // Identity key: name when present, else the URL (single-origin process).
    // The worker type joins the key because a classic and a module worker are
    // different global scopes — reusing one for the other would run the second
    // client's script in the wrong mode instead of starting its own worker.
    var key = (nm ? ('name:' + nm) : ('url:' + String(url || ''))) +
              (opts.type === 'module' ? '|module' : '');
    this._onerror = null;
    this._errorListeners = [];
    var resolved = _resolveScript(url);
    if (resolved.script === null) {
      // Script fetch failed (BUG-364): never connect, only fire `error`.
      //
      // GAP-CSPENF срез 13: `_lumen_sw_fetch_script` (called by
      // `_resolveScript` above) returning undefined can mean an ordinary
      // fetch failure or a `worker-src` refusal — read the side channel now,
      // before it is overwritten by the next `new SharedWorker(url)` call.
      var _swCsp = (typeof _lumen_sw_last_csp_block === 'function')
        ? _lumen_sw_last_csp_block() : null;
      this.port = _makeDeadClientPort();
      var self = this;
      var u = String(url || '');
      setTimeout(function() {
        if (typeof _lumen_fire_worker_src_violation === 'function') {
          _lumen_fire_worker_src_violation(_swCsp);
        }
        self._deliverError({
          message: 'SharedWorker script failed to load: ' + u,
          filename: u, lineno: 0, colno: 0,
        });
      }, 0);
      return;
    }
    var pid = _lumen_sw_connect(key, resolved.script, resolved.url, opts.type === 'module');
    this.port = _makeClientPort(pid, key);
    _clientPorts[pid] = this.port;
    _sharedWorkerInstances[pid] = this;
  }

  Object.defineProperty(SharedWorker.prototype, 'onerror', {
    get: function() { return this._onerror; },
    set: function(fn) { this._onerror = typeof fn === 'function' ? fn : null; },
    configurable: true,
  });

  SharedWorker.prototype.addEventListener = function(type, fn, _opts) {
    if (type === 'error' && typeof fn === 'function') this._errorListeners.push(fn);
  };

  SharedWorker.prototype.removeEventListener = function(type, fn) {
    if (type === 'error') {
      var i = this._errorListeners.indexOf(fn);
      if (i !== -1) this._errorListeners.splice(i, 1);
    }
  };

  // Internal: fire `error` at this SharedWorker instance — used both for the
  // script-fetch-failure case above and for a top-level parse/load failure
  // reported via `_lumen_deliver_shared_worker_errors` below (BUG-905: a
  // *runtime* exception no longer reaches here at all — HTML LS §10.2.6 stops
  // it at the worker's own scope). `info` is a plain object
  // ({message, filename, lineno, colno[, plain]}) — neither remaining case's
  // script body ever ran, so per HTML LS ("Script parse error dispatches
  // plain Event", `shared-worker-runtime-error-is-not-parse-error.html`) this
  // fires a bare `Event`, not an `ErrorEvent`, when `plain` is set.
  SharedWorker.prototype._deliverError = function(info) {
    var ev = (info && info.plain)
      ? new Event('error', { bubbles: false, cancelable: true })
      : new ErrorEvent('error', {
          message: String((info && info.message) || ''),
          filename: String((info && info.filename) || ''),
          lineno: (info && info.lineno) | 0,
          colno: (info && info.colno) | 0,
          bubbles: false, cancelable: true,
        });
    if (typeof this._onerror === 'function') { try { this._onerror(ev); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } }
    for (var i = 0; i < this._errorListeners.length; i++) {
      try { this._errorListeners[i](ev); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); }
    }
  };

  globalThis.SharedWorker = SharedWorker;
  if (typeof window !== 'undefined') window.SharedWorker = SharedWorker;

  // Called by the page runtime's pump_shared_workers() with [{ id, json }, …].
  __lumen_C._lumen_deliver_shared_worker_messages = function(msgs) {
    for (var i = 0; i < msgs.length; i++) {
      var m = msgs[i];
      var p = _clientPorts[m.id];
      if (p) p._deliver(m.json);
    }
  };

  // Called by the page runtime's pump_shared_workers() with [{ id, json }, …]
  // of uncaught-exception reports (BUG-591 SharedWorker parent-side
  // reporting) — `json` is the `{message, filename, lineno, colno}` object
  // literal `_lumen_sw_report_error` built on the worker side.
  __lumen_C._lumen_deliver_shared_worker_errors = function(errs) {
    for (var i = 0; i < errs.length; i++) {
      var m = errs[i];
      var w = _sharedWorkerInstances[m.id];
      if (w) w._deliverError(m.json);
    }
  };
})();
"#;

// ─── V8 backend port (Ph3 V8 migration S10) ──────────────────────────────────
//
// Mirrors `worker.rs`'s V8 port: each shared-worker thread owns a full
// `V8JsRuntime` (its own OS thread + isolate). The rquickjs twin (`HUB`,
// `connect_shared_worker`, `run_shared_worker_thread`, …) was removed in
// S12b-B18 — `HUB_V8` below is now the only registry.

/// Process-global registry of live shared workers, keyed by identity string.
///
/// The identity key is `name` when a non-empty name is given, otherwise the
/// resolved script URL — matching the WHATWG "name or URL" identity rule for
/// a single-origin process.
#[cfg(feature = "v8-backend")]
static HUB_V8: OnceLock<Mutex<HashMap<String, SharedWorkerThread>>> = OnceLock::new();

#[cfg(feature = "v8-backend")]
fn hub_v8() -> &'static Mutex<HashMap<String, SharedWorkerThread>> {
    HUB_V8.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Connect a new client to the shared worker identified by `key`.
///
/// Spawns the worker thread (evaluating `script`) on first connection; reuses
/// the existing thread on later connections.  `outbox` is the connecting
/// runtime's outbound queue: the worker pushes replies for this port into it.
/// `errors` is the connecting runtime's uncaught-exception queue (BUG-591):
/// registered the same way so a later worker-scope exception can be
/// broadcast to this client too.
///
/// Returns the freshly-allocated, process-unique port id.
#[cfg(feature = "v8-backend")]
#[allow(clippy::expect_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
#[allow(clippy::too_many_arguments)]  // spawn-time state threaded to a fresh worker thread, same shape as worker.rs's spawn_worker_v8
fn connect_shared_worker_v8(
    key: String,
    script: String,
    script_url: String,
    is_module: bool,
    outbox: SharedWorkerOutbox,
    errors: crate::worker::WorkerErrorQueue,
    fetch_provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    ws_provider: Option<Arc<dyn lumen_core::ext::JsWebSocketProvider>>,
    determinism: Option<crate::worker::WorkerDeterminism>,
) -> u32 {
    let port_id = PORT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut map = hub_v8().lock().unwrap();

    let spawn = |key: String, script: String, script_url: String| -> SharedWorkerThread {
        let (tx, rx) = mpsc::channel::<SwInMsg>();
        let (fp, wp) = (fetch_provider.clone(), ws_provider.clone());
        let det = determinism.clone();
        let thread = thread::Builder::new()
            .name(format!("lumen-shared-worker-v8-{key}"))
            .spawn(move || run_shared_worker_thread_v8(script, script_url, is_module, rx, fp, wp, det))
            .expect("failed to spawn SharedWorker thread (v8)");
        SharedWorkerThread { tx, _thread: thread }
    };

    let entry = map
        .entry(key.clone())
        .or_insert_with(|| spawn(key.clone(), script.clone(), script_url.clone()));

    let connect = SwInMsg::Connect { port_id, outbox: Arc::clone(&outbox), errors: Arc::clone(&errors) };
    if entry.tx.send(connect).is_err() {
        let fresh = spawn(key.clone(), script, script_url);
        let _ = fresh.tx.send(SwInMsg::Connect { port_id, outbox, errors });
        *entry = fresh;
    }
    port_id
}

/// Forward a client `port.postMessage(data)` to the shared-worker thread.
///
/// No-op if `key` has no live worker (e.g. it already exited).
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn post_to_shared_worker_v8(key: &str, port_id: u32, json: String) {
    if let Some(t) = hub_v8().lock().unwrap().get(key) {
        let _ = t.tx.send(SwInMsg::Post { port_id, json });
    }
}

/// Notify the shared worker that a client closed its port.
///
/// The worker-side port mapping is dropped; the worker thread itself stays
/// alive as long as another client still holds a port open (shared workers
/// outlive an individual connection) — but once the last one closes,
/// `run_shared_worker_thread_v8`'s message loop notices its `ports` map went
/// empty and terminates itself (BUG-1000), instead of idling in `HUB_V8`
/// until the process exits.
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn close_shared_worker_port_v8(key: &str, port_id: u32) {
    if let Some(t) = hub_v8().lock().unwrap().get(key) {
        let _ = t.tx.send(SwInMsg::Close { port_id });
    }
}

/// Install the `_lumen_sw_connect` / `_lumen_sw_post` / `_lumen_sw_close`
/// native bindings and the `SharedWorker` JS class into a V8 context.
///
/// Must be called after the core DOM shim so that `TextDecoder`,
/// `_lumen_blob_url_entry`, and `atob` are available for blob-/data-URL
/// resolution in the constructor.  `outbox` is this runtime's outbound queue;
/// `errors` is this runtime's shared-worker uncaught-exception queue
/// (BUG-591), drained by [`crate::v8_runtime::V8JsRuntime::pump_shared_workers`].
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
pub(crate) fn install_shared_worker_bindings_v8(
    rt: &V8JsRuntime,
    outbox: &SharedWorkerOutbox,
    errors: &crate::worker::WorkerErrorQueue,
    client_ports: &SharedWorkerClientPorts,
    fetch_provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    ws_provider: Option<Arc<dyn lumen_core::ext::JsWebSocketProvider>>,
    determinism: Option<crate::worker::WorkerDeterminism>,
) -> JsResult<()> {
    // GAP-CSPENF срез 13: same one-slot `(blocked_uri, original_policy)` side
    // channel as `worker.rs::install_worker_bindings_v8`'s `last_csp_block` —
    // `SharedWorker`'s classic script fetch is synchronous and one at a time
    // from the JS thread, same as `Worker`'s.
    let last_csp_block: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    // BUG-984: single-slot side channel carrying the final URL (after
    // redirects) of the last `_lumen_sw_fetch_script` success — same shape
    // and justification as `worker.rs::install_worker_bindings_v8`'s
    // `last_fetch_url`.
    let last_fetch_url: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    // _lumen_sw_connect(key, script, script_url) → u32
    //
    // `script_url` is the resolved worker script URL (the opaque URL itself
    // for a blob:/data: worker) — it becomes the scope's `location` (BUG-776)
    // and, reduced by [`crate::worker::worker_base_url`], the base its
    // `importScripts()`/`fetch()`/XHR resolve against (BUG-778). Only used for
    // the connection that actually spawns the thread; later reconnects to an
    // already-live worker ignore it, matching the pre-existing
    // `script`-is-ignored-on-reuse contract.
    {
        let out = Arc::clone(outbox);
        let errs = Arc::clone(errors);
        let fp = fetch_provider.clone();
        let det = determinism.clone();
        // BUG-1000: recorded so this page's `Drop` can close every port it
        // ever opened — see `SharedWorkerClientPorts`'s doc comment.
        let cports = Arc::clone(client_ports);
        rt.register_native(
            "_lumen_sw_connect",
            into_v8_fn4(
                move |key: String, script: String, script_url: String, is_module: bool| -> u32 {
                    let port_id = connect_shared_worker_v8(
                        key.clone(),
                        script,
                        script_url,
                        is_module,
                        Arc::clone(&out),
                        Arc::clone(&errs),
                        fp.clone(),
                        ws_provider.clone(),
                        det.clone(),
                    );
                    cports.lock().unwrap().insert(port_id, key);
                    port_id
                },
            ),
        )?;
    }

    // _lumen_sw_fetch_script(url: String) → String | undefined
    //
    // Synchronous GET for an external SharedWorker script (BUG-364), mirroring
    // `worker.rs::fetch_worker_script`. `undefined` on network error / non-2xx
    // status tells the JS shim to fire `error` instead of connecting.
    //
    // GAP-CSPENF срез 13: `worker-src`/`default-src` checked first via the
    // I/O-free `check_worker_src`, same as `worker.rs`'s twin — a blocked URL
    // never reaches `fetch_worker_script`. The refusal is stashed in
    // `last_csp_block` for `_lumen_sw_last_csp_block` below.
    {
        let fp = fetch_provider.clone();
        let lcb = Arc::clone(&last_csp_block);
        let lfu = Arc::clone(&last_fetch_url);
        rt.register_native(
            "_lumen_sw_fetch_script",
            into_v8_fn1(move |url: String| -> Option<String> {
                if let Some(provider) = fp.as_deref()
                    && let Err(lumen_core::error::Error::CspWorkerSrcBlocked {
                        blocked_uri,
                        original_policy,
                    }) = provider.check_worker_src(&url)
                {
                    *lcb.lock().unwrap() = Some((blocked_uri, original_policy));
                    return None;
                }
                let (body, final_url) =
                    crate::worker::fetch_worker_script(fp.as_deref(), &url, "sharedworker")?;
                *lfu.lock().unwrap() = Some(final_url);
                Some(body)
            }),
        )?;
    }

    // _lumen_sw_fetch_script_url() → String
    //
    // Read-and-clear contract, same shape as `worker.rs`'s
    // `_lumen_worker_fetch_script_url` (BUG-984).
    {
        let lfu = Arc::clone(&last_fetch_url);
        rt.register_native(
            "_lumen_sw_fetch_script_url",
            into_v8_fn0(move || -> String {
                lfu.lock().unwrap().take().unwrap_or_default()
            }),
        )?;
    }

    // _lumen_sw_last_csp_block() → [blockedUri, originalPolicy] | []
    //
    // Read-and-clear contract, same shape as `worker.rs`'s
    // `_lumen_worker_last_csp_block`.
    {
        let lcb = Arc::clone(&last_csp_block);
        rt.register_native(
            "_lumen_sw_last_csp_block",
            into_v8_fn0(move || -> Vec<String> {
                match lcb.lock().unwrap().take() {
                    Some((blocked_uri, original_policy)) => vec![blocked_uri, original_policy],
                    None => Vec::new(),
                }
            }),
        )?;
    }

    rt.register_native(
        "_lumen_sw_post",
        into_v8_fn3(move |key: String, port_id: u32, json: String| {
            post_to_shared_worker_v8(&key, port_id, json);
        }),
    )?;

    rt.register_native(
        "_lumen_sw_close",
        into_v8_fn2(move |key: String, port_id: u32| {
            close_shared_worker_port_v8(&key, port_id);
        }),
    )?;

    // BUG-777: same `WorkerOptions` conversion the dedicated worker uses. It
    // guards on its own global, so evaluating it here as well costs nothing
    // when `install_worker_bindings_v8` already ran — and keeps the
    // shared-worker unit tests (which install these bindings alone) working.
    rt.eval(crate::worker_shims::WORKER_OPTIONS_SHIM)?;
    rt.eval(SHARED_WORKER_SHIM)?;
    Ok(())
}

/// Worker-thread event loop: installs the worker global scope, evaluates the
/// worker script, then services `Connect`/`Post`/`Close` messages until the
/// channel closes.
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn run_shared_worker_thread_v8(
    script: String,
    script_url: String,
    is_module: bool,
    rx: Receiver<SwInMsg>,
    fetch_provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    ws_provider: Option<Arc<dyn lumen_core::ext::JsWebSocketProvider>>,
    determinism: Option<crate::worker::WorkerDeterminism>,
) {
    let rt = match V8JsRuntime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[shared-worker] v8 runtime init failed: {e}");
            return;
        }
    };

    let ports: Arc<Mutex<HashMap<u32, SharedWorkerOutbox>>> = Arc::new(Mutex::new(HashMap::new()));
    // Target for a top-level parse/load failure (BUG-905: no longer a
    // broadcast target for a *runtime* exception, which now stops at the
    // scope's own `onerror`/`'error'` listeners) — every currently connected
    // client's own error queue, keyed the same way as `ports`.
    let error_ports: Arc<Mutex<HashMap<u32, crate::worker::WorkerErrorQueue>>> =
        Arc::new(Mutex::new(HashMap::new()));
    // BUG-778 `self.close()`: flipped from inside the worker script; polled
    // below to stop servicing further Connect/Post tasks (HTML LS §10.2.4).
    let close_flag: crate::worker::WorkerCloseFlag = Arc::new(AtomicBool::new(false));

    // BUG-777: the module graph is fetched on this thread — see the twin
    // comment in `worker.rs::run_worker_thread_v8`.
    let fp_esm = fetch_provider.clone();

    if let Err(e) = install_shared_worker_globals_v8(
        &rt,
        Arc::clone(&ports),
        fetch_provider,
        &script_url,
        is_module,
        Arc::clone(&close_flag),
        determinism,
    ) {
        eprintln!("[shared-worker] v8 globals install failed: {e:?}");
        return;
    }
    // WORKER-1 срез 3 (BUG-1071): the twin of `worker.rs::run_worker_thread_v8`.
    if let Some(wp) = ws_provider
        && let Err(e) = crate::dom::bind_worker_websocket_v8(&rt, wp)
    {
        eprintln!("[shared-worker] v8 websocket bind failed: {e:?}");
    }
    // FINGERPRINT-JS-REGISTRY: единственный обход реестра нативных этого
    // реалма — после всех install, до worker-скрипта.
    if let Err(e) = rt.eval(crate::dom::NATIVE_REGISTRY_SWEEP) {
        eprintln!("[shared-worker] v8 native registry sweep failed: {e:?}");
    }

    // BUG-905: the top-level script goes through the runtime-only reporting
    // variants so an uncaught RUNTIME exception fires `error` at this scope's
    // own handlers (which the very same script may have installed a line
    // earlier) and stops there — HTML LS §10.2.6 gives a shared worker no
    // owning client to forward it to, cancelled or not. A PARSE/load failure
    // never reaches the reporter at all (the body never started), which is
    // exactly the branch below that still replays to clients.
    let outcome = if is_module {
        rt.set_module_context(&script_url, fp_esm);
        rt.eval_module_at_and_report_via(&script_url, &script, "_lumen_worker_exception_reporter")
    } else {
        rt.eval_and_report_via_runtime_only(&script, "_lumen_worker_exception_reporter")
            .map(|_| ())
    };
    // A top-level *parse/load* failure that nobody was connected to hear yet.
    // The worker thread is spawned by the *first* client's connect, so this
    // eval always runs before any `Connect` arrives and
    // `broadcast_shared_worker_error` below reaches an empty map — which is
    // why a shared worker whose script failed to load used to leave its
    // client waiting for the run's timeout rather than firing `error`
    // (BUG-777: a module worker makes this the common case, since every
    // failed `import` in the graph lands here). Replayed to each client as it
    // connects, matching HTML LS "fire an event named error" at every
    // `SharedWorker` object owning a port.
    let mut pending_error: Option<String> = None;

    if let Err(e) = outcome {
        eprintln!("[shared-worker] v8 script error: {e:?}");
        // BUG-905: `eval_and_report_via_runtime_only`/`eval_module_at_and_report_via`
        // both call the reporter only for a runtime failure — so "the reporter
        // never ran" (the global stays `undefined`, not a `bool`) is exactly a
        // parse/load failure, the only case that still reaches a client.
        let reporter_ran = matches!(
            rt.eval("typeof __lumen_C._lumen_worker_error_cancelled === 'boolean'"),
            Ok(lumen_core::JsValue::Bool(true))
        );
        if !reporter_ran {
            let message = match &e {
                lumen_core::JsError::Parse(m) | lumen_core::JsError::Runtime(m) => m.clone(),
                lumen_core::JsError::NotImplemented => "not implemented".to_string(),
            };
            broadcast_shared_worker_error(&error_ports, &message, "", 0, 0);
            pending_error = Some(message);
        }
        // A runtime failure already fired at the worker's own scope above —
        // nothing more to do for it here. Either way, the worker may still
        // service connections if the failure was partial.
    }

    // BUG-778 "close a worker": discard further queued tasks (including a
    // connect from a fresh client) once `self.close()` ran, same shape as
    // `worker.rs::run_worker_thread_v8`'s dedicated-worker loop.
    //
    // BUG-815: like the dedicated worker's loop, the wait is bounded by this
    // scope's own next timer deadline instead of being an unconditional
    // `recv()` — a shared worker whose clients stay quiet still has to run its
    // timers, and the top-level script's are due before the first `connect`.
    loop {
        if close_flag.load(Ordering::Relaxed) {
            break;
        }
        let wait = crate::worker::run_worker_tasks(&rt);
        if close_flag.load(Ordering::Relaxed) {
            break;
        }
        let msg = match wait {
            Some(d) => match rx.recv_timeout(d) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match rx.recv() {
                Ok(m) => m,
                Err(_) => break,
            },
        };
        match msg {
            SwInMsg::Connect { port_id, outbox, errors } => {
                ports.lock().unwrap().insert(port_id, outbox);
                error_ports.lock().unwrap().insert(port_id, Arc::clone(&errors));
                if let Some(message) = pending_error.as_deref() {
                    errors
                        .lock()
                        .unwrap()
                        .push((port_id, crate::worker::error_info_json_plain(message, "", 0, 0)));
                }
                let _ = rt.eval(&format!(
                    "if(typeof _lumen_sw_dispatch_connect==='function')\
                     {{_lumen_sw_dispatch_connect({port_id});\
                      if(typeof _lumen_flush_timers==='function')_lumen_flush_timers();}}"
                ));
            }
            SwInMsg::Post { port_id, json } => {
                if rt
                    .set_global("_sw_msg__", lumen_core::JsValue::String(json))
                    .is_ok()
                {
                    let _ = rt.eval(&format!(
                        "if(typeof _lumen_sw_dispatch_port_message==='function')\
                         {{_lumen_sw_dispatch_port_message({port_id},JSON.parse(_sw_msg__));\
                          if(typeof _lumen_flush_timers==='function')_lumen_flush_timers();}}"
                    ));
                }
            }
            SwInMsg::Close { port_id } => {
                let now_empty = {
                    let mut live = ports.lock().unwrap();
                    live.remove(&port_id);
                    live.is_empty()
                };
                error_ports.lock().unwrap().remove(&port_id);
                let _ = rt.eval(&format!(
                    "if(typeof _lumen_sw_dispatch_port_close==='function')\
                     _lumen_sw_dispatch_port_close({port_id});"
                ));
                // BUG-1000: no client has a port left — nothing can reach
                // this worker anymore (a fresh `new SharedWorker(key)` spawns
                // its own thread once this one is gone, `connect_shared_worker_v8`
                // above already handles a dead `tx`), so keeping the thread
                // alive only leaks it until process exit.
                if now_empty {
                    close_flag.store(true, Ordering::Relaxed);
                }
            }
        }
    }
    // `rt` drops here: `V8JsRuntime::drop` sends `Shutdown` and joins its thread.
}

/// Push a top-level *parse/load* failure onto every currently-connected
/// client's error queue (BUG-905: the only remaining caller — a runtime
/// failure now stops at the worker's own scope, HTML LS §10.2.6 — so this
/// always builds the "plain `Event`, not `ErrorEvent`" shape via
/// [`crate::worker::error_info_json_plain`]).
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn broadcast_shared_worker_error(
    error_ports: &Mutex<HashMap<u32, crate::worker::WorkerErrorQueue>>,
    message: &str,
    filename: &str,
    lineno: i32,
    colno: i32,
) {
    let info = crate::worker::error_info_json_plain(message, filename, lineno, colno);
    for (port_id, errors) in error_ports.lock().unwrap().iter() {
        errors.lock().unwrap().push((*port_id, info.clone()));
    }
}

/// Install the shared-worker global scope (`SharedWorkerGlobalScope`-like).
///
/// Registers `_lumen_sw_port_reply` / `_lumen_sw_console_log` (both plain
/// String/u32 natives — no scoped mechanism needed, unlike `worker.rs`'s
/// throwing `atob`/`btoa`), `_lumen_worker_self_close`/
/// `_lumen_import_scripts_resolve` (BUG-778 — the same natives the
/// dedicated worker registers, reusing [`crate::worker::resolve_import_url`] rather than a second implementation),
/// sets the `_lumen_worker_base_url` (BUG-778) and `_lumen_worker_location_url`
/// (BUG-776) globals, both derived from `script_url`, plus
/// `_lumen_worker_is_module` (BUG-777, gates `importScripts`), and evaluates
/// [`SHARED_WORKER_GLOBAL_SHIM`] followed by
/// [`crate::worker_shims::WORKER_TIMERS_SHIM`] and the network surface of
/// [`crate::worker_net::install_worker_net_v8`].
///
/// No native here reaches `error_ports` (BUG-905): a runtime exception now
/// stops at the scope's own `onerror`/`'error'` listeners (logged to the
/// console instead of broadcast), so the only remaining producer of a
/// client-visible error report is [`run_shared_worker_thread_v8`]'s top-level
/// parse/load-failure branch, which writes into `error_ports` directly.
///
/// `importScripts('blob:…')` is not supported here (`None` is passed as
/// the blob store — always empty): unlike a dedicated [`crate::worker`], a
/// shared worker has no per-instance blob mirroring from the connecting
/// page's `_object_url_store`. `data:`/`http(s):` targets — the shape that
/// matters for the WPT-RUN-6 `.any.sharedworker.html` wrapper's own
/// `importScripts("/resources/testharness.js")` — work either way.
#[cfg(feature = "v8-backend")]
#[allow(clippy::unwrap_used)]  // унаследовано, docs/how-to-work/lint-policy.md §10
fn install_shared_worker_globals_v8(
    rt: &V8JsRuntime,
    ports: Arc<Mutex<HashMap<u32, SharedWorkerOutbox>>>,
    fetch_provider: Option<Arc<dyn lumen_core::ext::JsFetchProvider>>,
    script_url: &str,
    is_module: bool,
    close_flag: crate::worker::WorkerCloseFlag,
    determinism: Option<crate::worker::WorkerDeterminism>,
) -> JsResult<()> {
    rt.register_native(
        "_lumen_sw_port_reply",
        into_v8_fn2(move |port_id: u32, json: String| {
            if let Some(outbox) = ports.lock().unwrap().get(&port_id) {
                outbox.lock().unwrap().push((port_id, json));
            }
        }),
    )?;

    rt.register_native(
        "_lumen_sw_console_log",
        into_v8_fn1(move |msg: String| {
            eprintln!("[shared-worker] {msg}");
        }),
    )?;

    // _lumen_worker_self_close() — BUG-778 `self.close()`.
    {
        let flag = Arc::clone(&close_flag);
        rt.register_native(
            "_lumen_worker_self_close",
            into_v8_fn0(move || {
                flag.store(true, Ordering::Relaxed);
            }),
        )?;
    }

    // BUG-778: `fetch()`/`XMLHttpRequest` — `crate::worker_net`, installed last below.
    let net_provider = fetch_provider.clone();

    // `importScripts('blob:…')` is not supported here (always-empty store —
    // see this function's doc comment) and the same store answers a
    // `fetch`/`XHR` of a `blob:` URL (BUG-1781's shared-store path; it
    // misses, i.e. a network error, exactly like a revoked URL).
    let no_blobs: crate::worker::WorkerBlobStore = Arc::new(Mutex::new(HashMap::new()));

    // _lumen_import_scripts_resolve(url) → String | undefined — BUG-778, see
    // this function's own doc comment on the `blob:` limitation.
    //
    // GAP-CSPENF срез 28: same `worker-src`/`default-src` gate that
    // `worker.rs`'s twin registration now applies — a `SharedWorker` shares
    // the classic-script `worker-src` fetch gate (срез 13), so its
    // `importScripts()` must reuse it for the same reason (CSP3 §6.4:
    // `worker-src` governs both).
    {
        let no_blobs = Arc::clone(&no_blobs);
        let fp = fetch_provider;
        rt.register_native(
            "_lumen_import_scripts_resolve",
            into_v8_fn1(move |url: String| -> Option<String> {
                if crate::worker::import_scripts_csp_blocked(fp.as_deref(), &url) {
                    return None;
                }
                crate::worker::resolve_import_url(&url, &no_blobs, fp.as_deref())
            }),
        )?;
    }

    // `SharedWorkerGlobalScope` is a `WorkerGlobalScope` too, so it gets the
    // same `EventTarget`/`performance` surface as the dedicated worker (BUG-401).
    crate::worker::install_worker_scope_globals_v8(rt, determinism)?;

    // BUG-778: read by both `SHARED_WORKER_GLOBAL_SHIM`'s `importScripts` and
    // `WORKER_NET_SHIM`'s `fetch`/`XMLHttpRequest` — set before either evaluates.
    rt.set_global(
        "_lumen_worker_base_url",
        lumen_core::JsValue::String(crate::worker::worker_base_url(script_url).to_string()),
    )?;
    // BUG-776: read by `SHARED_WORKER_GLOBAL_SHIM` to build `location` — the
    // unreduced URL, so a blob:/data: shared worker still reports its own href.
    rt.set_global(
        "_lumen_worker_location_url",
        lumen_core::JsValue::String(script_url.to_string()),
    )?;
    // BUG-777: read by `SHARED_WORKER_GLOBAL_SHIM`'s `importScripts`, which
    // HTML LS §10.2.3 requires to throw `TypeError` in a module worker.
    rt.set_global(
        "_lumen_worker_is_module",
        lumen_core::JsValue::Bool(is_module),
    )?;

    rt.eval(SHARED_WORKER_GLOBAL_SHIM)?;
    rt.eval(crate::worker_shims::WORKER_TIMERS_SHIM)?;   // BUG-815
    crate::worker_net::install_worker_net_v8(rt, net_provider, &no_blobs)?;
    // FINGERPRINT-JS-REGISTRY: обход реестра нативных здесь НЕ делаем —
    // run-путь после этой функции биндит WebSocket, и единственный
    // `_lumen_native_sweep()` идёт последним шагом перед worker-скриптом.
    Ok(())
}

/// Percent-encode the few characters that break a `data:` URL passed inline
/// in an `eval` string (spaces, `+`, `%`, `&`, `#`). Used by [`tests_v8`].
#[cfg(all(test, feature = "v8-backend"))]
fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => out.push_str("%20"),
            b'+' => out.push_str("%2B"),
            b'%' => out.push_str("%25"),
            b'&' => out.push_str("%26"),
            b'#' => out.push_str("%23"),
            b'\'' => out.push_str("%27"),
            _ => out.push(b as char),
        }
    }
    out
}

/// V8 test coverage for shared workers (the rquickjs twin was removed in
/// S12b-B18; this module ports its 6 tests to V8). Covers the shim install
/// and the behaviors specific to shared workers: identity-keyed thread reuse
/// (two clients share one worker) and isolation across distinct names — both
/// exercised end-to-end through a real `V8JsRuntime` per client and per
/// worker thread.
#[cfg(all(test, feature = "v8-backend"))]
mod tests_v8 {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use super::*;
    use lumen_core::JsValue;

    fn as_num(v: &JsValue) -> f64 {
        match v {
            JsValue::Number(n) => *n,
            JsValue::Bool(b) => i32::from(*b) as f64,
            _ => f64::NAN,
        }
    }

    /// BUG-401: `SharedWorkerGlobalScope` is a `WorkerGlobalScope`, so it gets
    /// the same `performance` the dedicated worker and the page do — the same
    /// shim source, hence the same prototype chain, not a look-alike.
    #[test]
    fn shared_worker_global_scope_has_performance() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(&rt, ports, None, "", false, Arc::new(AtomicBool::new(false)), None).unwrap();
        for expr in [
            "typeof performance.now === 'function'",
            "performance instanceof Performance",
            "Object.getPrototypeOf(Performance.prototype) === EventTarget.prototype",
        ] {
            assert_eq!(rt.eval(expr).unwrap(), JsValue::Bool(true), "{expr}");
        }
    }

    /// BUG-1782: the shared-worker console carries the full Console Standard
    /// surface from `CONSOLE_SHIM`'s factory — the same text the page runs
    /// (sibling test `v8_bug1782_console_standard_surface` in `dom.rs`).
    #[test]
    fn shared_worker_console_has_standard_surface() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(&rt, ports, None, "", false, Arc::new(AtomicBool::new(false)), None)
            .unwrap();
        for expr in [
            "typeof console.assert === 'function'",
            "typeof console.clear === 'function'",
            "typeof console.count === 'function'",
            "typeof console.dir === 'function'",
            "typeof console.group === 'function'",
            "typeof console.table === 'function'",
            "typeof console.time === 'function'",
            "typeof console.timeEnd === 'function'",
            "typeof console.trace === 'function'",
        ] {
            assert_eq!(rt.eval(expr).unwrap(), JsValue::Bool(true), "{expr}");
        }
        // The stateful paths run through the flavour's own emit without crashing.
        rt.eval("console.time('t'); console.count('c'); console.timeEnd('t'); console.assert(false, 'boom');")
            .unwrap();
    }

    /// FINGERPRINT-JS-REGISTRY: в shared-worker реалме тот же единый реестр —
    /// шимовые функции печатаются `[native code]` после единственного обхода
    /// в конце `install_shared_worker_globals_v8`.
    #[test]
    fn shared_worker_shim_functions_print_as_native() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(&rt, ports, None, "", false, Arc::new(AtomicBool::new(false)), None)
            .unwrap();
        // BUG-1833: sweep живёт в run-пути (после бинда WebSocket, перед
        // worker-скриптом), а не внутри install — тест повторяет run-путь.
        rt.eval(crate::dom::NATIVE_REGISTRY_SWEEP).unwrap();
        let r = rt
            .eval(
                "[TextEncoder.prototype.encode.toString(),\
                  performance.now.toString(), fetch.toString()].join('|')",
            )
            .unwrap();
        let s = match r {
            JsValue::String(s) => s,
            other => panic!("unexpected: {other:?}"),
        };
        assert!(s.contains("[native code]"), "shared worker toString: {s}");
        assert_eq!(s.matches("[native code]").count(), 3, "{s}");
    }

    /// BUG-766: `SharedWorkerGlobalScope.isSecureContext` follows the same
    /// rule as the dedicated worker's — see `worker.rs`'s
    /// `v8_worker_has_is_secure_context_true_on_https` for the sibling test.
    #[test]
    fn shared_worker_global_scope_has_is_secure_context() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(
            &rt, ports, None, "https://example.com/sw.js", false,
            Arc::new(AtomicBool::new(false)), None,
        )
        .unwrap();
        assert_eq!(rt.eval("self.isSecureContext").unwrap(), JsValue::Bool(true));
    }

    /// [BUG-815] The shared scope gets the same deadline-ordered timers the
    /// dedicated one does — a separate assertion because it evaluates its own
    /// flavour shim, and its half of the bug (`shared_worker.rs:207,512,523`)
    /// was the same stub duplicated rather than the same code. The behaviour
    /// tests live next to the shim in `worker.rs`; what matters here is that
    /// this scope is wired to it and that its loop's steering value is right —
    /// a shared worker whose clients stay quiet still has to tick.
    #[test]
    fn shared_worker_scope_timers_are_driven_by_the_task_loop() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(
            &rt,
            ports,
            None,
            "http://example.test/sw.js",
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();
        assert!(crate::worker::run_worker_tasks(&rt).is_none());
        rt.eval("var n = 0; setInterval(function() { n++; }, 5);").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let wait = crate::worker::run_worker_tasks(&rt);
            if as_num(&rt.eval("n").unwrap()) >= 3.0 {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "interval never repeated");
            let d = wait.expect("a live interval must bound the wait");
            std::thread::sleep(d.min(std::time::Duration::from_millis(20)));
        }
    }

    /// [BUG-905] A `SharedWorkerGlobalScope` fires `error` at itself, and —
    /// unlike the dedicated twin — that is where a runtime exception ends:
    /// HTML LS §10.2.6 gives a shared worker no single owning client to
    /// forward an uncancelled report to, so neither handler form reaches any
    /// connected client's error queue, cancelled or not.
    /// `globalThis._lumen_worker_error_cancelled` still records which way the
    /// scope's own handlers went — `run_shared_worker_thread_v8` reads it only
    /// to tell a runtime failure (this ran) from a parse failure (it never
    /// runs at all), not to gate a broadcast that no longer exists.
    #[test]
    fn shared_worker_scope_reports_the_exception_to_itself_first() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(
            &rt,
            ports,
            None,
            "http://example.test/sw.js",
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();

        let seen = rt
            .eval(
                "var seen = ''; var thrown = new Error('boom'); \
                 onerror = function(message, filename, lineno, colno, error) { \
                   seen += 'h:' + message + '@' + filename + ';'; \
                   return false; \
                 }; \
                 addEventListener('error', function(e) { seen += 'l:' + (e.error === thrown) + ';'; }); \
                 _lumen_worker_exception_reporter(thrown); \
                 seen",
            )
            .unwrap();
        assert_eq!(
            seen,
            JsValue::String("h:boom@http://example.test/sw.js;l:true;".to_string())
        );
        assert_eq!(
            rt.eval("__lumen_C._lumen_worker_error_cancelled").unwrap(),
            JsValue::Bool(false)
        );

        // Cancelling changes only the recorded flag — the scope was already
        // the end of the line either way.
        rt.eval(
            "onerror = function() { return true; }; \
             _lumen_worker_exception_reporter(new Error('cancelled'));",
        )
        .unwrap();
        assert_eq!(
            rt.eval("__lumen_C._lumen_worker_error_cancelled").unwrap(),
            JsValue::Bool(true)
        );
    }

    #[test]
    fn shared_worker_import_scripts_preserves_globals_and_exceptions() {
        let rt = V8JsRuntime::new().unwrap();
        install_shared_worker_globals_v8(
            &rt,
            Arc::new(Mutex::new(HashMap::new())),
            None,
            "http://example.test/worker.js",
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();
        let helper = "'use strict'; function importedHelper() { return 40; } let importedLexical = 2;";
        let url = serde_json::to_string(&format!("data:text/javascript,{}", urlencode(helper))).unwrap();
        assert_eq!(
            rt.eval(&format!("importScripts({url}); importedHelper() + importedLexical"))
                .unwrap(),
            JsValue::Number(42.0)
        );
        assert_eq!(
            rt.eval(
                "var sentinel = {}; var caughtSame = false; var ranLater = false; \
                 try { importScripts('data:text/javascript,throw sentinel;', \
                 'data:text/javascript,ranLater = true;'); } \
                 catch (e) { caughtSame = e === sentinel; } caughtSame && !ranLater"
            )
            .unwrap(),
            JsValue::Bool(true)
        );
        assert_eq!(
            rt.eval(
                "var caughtSyntax = false; try { importScripts('data:text/javascript,function ('); } \
                 catch (e) { caughtSyntax = e instanceof SyntaxError; } caughtSyntax"
            )
            .unwrap(),
            JsValue::Bool(true)
        );
    }

    fn runtime_with_shared_worker() -> (V8JsRuntime, SharedWorkerOutbox) {
        let (rt, outbox, _errors) = runtime_with_shared_worker_errors();
        (rt, outbox)
    }

    /// [`runtime_with_shared_worker`] keeping the client-side error queue —
    /// the one `run_shared_worker_thread_v8` replays a top-level failure into
    /// as each client connects (BUG-813).
    fn runtime_with_shared_worker_errors(
    ) -> (V8JsRuntime, SharedWorkerOutbox, crate::worker::WorkerErrorQueue) {
        let rt = V8JsRuntime::new().unwrap();
        let outbox: SharedWorkerOutbox = Arc::new(Mutex::new(Vec::new()));
        let errors: crate::worker::WorkerErrorQueue = Arc::new(Mutex::new(Vec::new()));
        let client_ports = rt.shared_worker_client_ports_for_test();
        install_shared_worker_bindings_v8(&rt, &outbox, &errors, &client_ports, None, None, None).unwrap();
        (rt, outbox, errors)
    }

    /// Wait until `errors` has something, or the budget runs out. A shared
    /// worker's top-level script runs on its own thread before the loop reads
    /// the `Connect` that replays the failure, so the queue fills late.
    fn wait_for_error(errors: &crate::worker::WorkerErrorQueue) -> Vec<(u32, String)> {
        for _ in 0..400 {
            let drained = crate::worker::drain_errors(errors);
            if !drained.is_empty() {
                return drained;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        Vec::new()
    }

    /// [BUG-905] A shared worker's *top-level* exception is evaluated by Rust,
    /// so it reaches the scope's own `onerror` only because
    /// `run_shared_worker_thread_v8` routes it through
    /// `eval_and_report_via_runtime_only`. HTML LS §10.2.6: a runtime error
    /// (the script compiled and started running) stops at the worker's own
    /// scope for a *shared* worker — unlike a dedicated worker's single
    /// client, there is no owning `SharedWorker` to forward it to, cancelled
    /// or not. Asserted through the client's error queue rather than through
    /// a `postMessage`, because at top-level time no client is connected yet.
    #[test]
    fn v8_shared_worker_top_level_throw_runs_the_scopes_own_onerror() {
        let (rt, _outbox, errors) = runtime_with_shared_worker_errors();
        let cancelling = format!(
            "data:text/javascript,{}",
            urlencode("onerror=function(m,f,l,c,e){return true;};throw new Error('boom');")
        );
        rt.eval(&format!(
            "new SharedWorker('{cancelling}','v8-toplevel-cancelled');"
        ))
        .unwrap();
        assert!(
            wait_for_error(&errors).is_empty(),
            "a cancelling scope handler must stop the report to every client"
        );

        let (rt2, _outbox2, errors2) = runtime_with_shared_worker_errors();
        let plain = format!(
            "data:text/javascript,{}",
            urlencode("throw new Error('boom');")
        );
        rt2.eval(&format!(
            "new SharedWorker('{plain}','v8-toplevel-reported');"
        ))
        .unwrap();
        assert!(
            wait_for_error(&errors2).is_empty(),
            "uncancelled runtime error still must not reach a shared worker's clients"
        );
    }

    /// [BUG-905] Counterpart of the above: a top-level *parse* failure never
    /// starts the script body, so there is no scope for it to be cancelled at
    /// — HTML LS routes it straight to every owning `SharedWorker` as a plain
    /// `error` Event, which `eval_and_report_via_runtime_only` leaves outside
    /// its runtime-only reporting (the reporter never runs, so
    /// `run_shared_worker_thread_v8` falls into its "load failure" branch).
    #[test]
    fn v8_shared_worker_top_level_parse_failure_reaches_the_client() {
        let (rt, _outbox, errors) = runtime_with_shared_worker_errors();
        let broken = format!("data:text/javascript,{}", urlencode("function ("));
        rt.eval(&format!("new SharedWorker('{broken}','v8-toplevel-parse-error');"))
            .unwrap();
        let reported = wait_for_error(&errors);
        assert_eq!(reported.len(), 1, "a parse failure must still reach the client");
        assert!(reported[0].1.contains("\"plain\":true"), "got {}", reported[0].1);
    }

    /// Pump `rt`'s outbox until `count_expr` evaluates to `>= expected`, or the
    /// budget is exhausted (worker threads are async; give them time).
    fn pump_until(rt: &V8JsRuntime, outbox: &SharedWorkerOutbox, count_expr: &str, expected: f64) {
        for _ in 0..400 {
            let msgs = drain_messages(outbox);
            if !msgs.is_empty() {
                let json = crate::build_worker_messages_json(&msgs);
                let _ = rt.eval(&format!(
                    "if(typeof _lumen_deliver_shared_worker_messages==='function')\
                     _lumen_deliver_shared_worker_messages({json})"
                ));
            }
            let n = rt.eval(count_expr).map(|v| as_num(&v)).unwrap_or(0.0);
            if n >= expected {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn v8_shared_worker_class_exists() {
        let (rt, _outbox) = runtime_with_shared_worker();
        assert_eq!(
            rt.eval("typeof SharedWorker === 'function'").unwrap(),
            JsValue::Bool(true)
        );
    }

    #[test]
    fn v8_port_is_messageport_like() {
        let (rt, _outbox) = runtime_with_shared_worker();
        let v = rt
            .eval(
                "var w = new SharedWorker('data:text/javascript,/*noop*/', 'v8-idle');\
                 (typeof w.port.postMessage==='function' && \
                  typeof w.port.start==='function' && \
                  typeof w.port.close==='function')",
            )
            .unwrap();
        assert_eq!(v, JsValue::Bool(true));
    }

    #[test]
    fn v8_connect_event_and_echo() {
        let (rt, outbox) = runtime_with_shared_worker();
        let script = "onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(ev){p.postMessage('echo:'+ev.data);};};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__got=null;\
             var w=new SharedWorker('{data_url}','v8-echo-1');\
             w.port.onmessage=function(ev){{globalThis.__got=ev.data;}};\
             w.port.postMessage('hello');"
        ))
        .unwrap();

        pump_until(&rt, &outbox, "globalThis.__got===null?0:1", 1.0);
        assert_eq!(
            rt.eval("String(globalThis.__got)").unwrap(),
            JsValue::String("echo:hello".into())
        );
    }

    #[test]
    fn v8_two_clients_share_one_worker() {
        let (rt, outbox) = runtime_with_shared_worker();
        let script = "var n=0;onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(){n+=1;p.postMessage(n);};};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__a=0;globalThis.__b=0;\
             globalThis.__a2=new SharedWorker('{data_url}','v8-shared-counter');\
             globalThis.__b2=new SharedWorker('{data_url}','v8-shared-counter');\
             __a2.port.onmessage=function(ev){{globalThis.__a=ev.data;}};\
             __b2.port.onmessage=function(ev){{globalThis.__b=ev.data;}};\
             __a2.port.postMessage(0);"
        ))
        .unwrap();
        pump_until(&rt, &outbox, "globalThis.__a", 1.0);
        rt.eval("__b2.port.postMessage(0);").unwrap();
        pump_until(&rt, &outbox, "globalThis.__b", 2.0);

        assert_eq!(as_num(&rt.eval("globalThis.__a").unwrap()), 1.0);
        assert_eq!(as_num(&rt.eval("globalThis.__b").unwrap()), 2.0);
    }

    /// BUG-1000: a page that never called `port.close()` must still take its
    /// `SharedWorker` connection down with it once its `V8JsRuntime` drops
    /// (navigation, tab close) — the worker's own `n` counter resets, proving
    /// a fresh worker thread was spawned rather than the original one
    /// (which, left alone, used to run until the whole process exited).
    #[test]
    fn v8_dropping_the_page_runtime_closes_its_shared_worker_ports() {
        let (rt1, outbox1) = runtime_with_shared_worker();
        let script = "var n=0;onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(){n+=1;p.postMessage(n);};};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        let key = "v8-bug1000-drop";
        rt1.eval(&format!(
            "globalThis.__got=0;\
             var w=new SharedWorker('{data_url}','{key}');\
             w.port.onmessage=function(ev){{globalThis.__got=ev.data;}};\
             w.port.postMessage('x');"
        ))
        .unwrap();
        pump_until(&rt1, &outbox1, "globalThis.__got", 1.0);
        assert_eq!(as_num(&rt1.eval("globalThis.__got").unwrap()), 1.0);

        drop(rt1);

        // The old thread only notices its last port closed, and exits,
        // asynchronously — each retry opens a brand-new `SharedWorker`
        // (a fresh `_lumen_sw_connect` call, so a still-live-but-dying old
        // thread losing this particular attempt just means the next retry
        // tries again) until one lands on either a respawned worker or the
        // moment the old thread has fully exited.
        let mut got = 0.0;
        for _ in 0..50 {
            let (rt2, outbox2) = runtime_with_shared_worker();
            rt2.eval(&format!(
                "globalThis.__got=0;\
                 var w2=new SharedWorker('{data_url}','{key}');\
                 w2.port.onmessage=function(ev){{globalThis.__got=ev.data;}};\
                 w2.port.postMessage('x');"
            ))
            .unwrap();
            pump_until(&rt2, &outbox2, "globalThis.__got", 1.0);
            got = as_num(&rt2.eval("globalThis.__got").unwrap());
            if got == 1.0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            got, 1.0,
            "a fresh SharedWorker (n starting over at 1) must be reachable once \
             the only page that held it open has dropped — BUG-1000"
        );
    }

    #[test]
    fn v8_distinct_names_are_isolated() {
        let (rt, outbox) = runtime_with_shared_worker();
        let script = "var n=0;onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(){n+=1;p.postMessage(n);};};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__x=0;globalThis.__y=0;\
             globalThis.__x2=new SharedWorker('{data_url}','v8-iso-x');\
             globalThis.__y2=new SharedWorker('{data_url}','v8-iso-y');\
             __x2.port.onmessage=function(ev){{globalThis.__x=ev.data;}};\
             __y2.port.onmessage=function(ev){{globalThis.__y=ev.data;}};\
             __x2.port.postMessage(0);__x2.port.postMessage(0);__y2.port.postMessage(0);"
        ))
        .unwrap();
        pump_until(&rt, &outbox, "globalThis.__x", 2.0);
        pump_until(&rt, &outbox, "globalThis.__y", 1.0);

        // x bumped twice (=2), y bumped once (=1): separate counters.
        assert_eq!(as_num(&rt.eval("globalThis.__x").unwrap()), 2.0);
        assert_eq!(as_num(&rt.eval("globalThis.__y").unwrap()), 1.0);
    }

    #[test]
    fn v8_drain_messages_empties_outbox() {
        let outbox: SharedWorkerOutbox = Arc::new(Mutex::new(vec![(1, "\"a\"".into())]));
        let drained = drain_messages(&outbox);
        assert_eq!(drained.len(), 1);
        assert!(drain_messages(&outbox).is_empty());
    }

    // ── BUG-778: close() / fetch() / XMLHttpRequest / importScripts(http) ──────

    /// Minimal `JsFetchProvider` double, mirroring `worker::tests_v8::TestNet`
    /// (kept local rather than shared — small, and the two test modules have
    /// no other coupling).
    struct SwTestNet {
        bodies: HashMap<String, String>,
    }
    impl SwTestNet {
        fn new(bodies: &[(&str, &str)]) -> Arc<Self> {
            Arc::new(Self {
                bodies: bodies.iter().map(|(u, b)| ((*u).to_string(), (*b).to_string())).collect(),
            })
        }
    }
    impl lumen_core::ext::JsFetchProvider for SwTestNet {
        fn fetch_sync(&self, url: &str, _method: &str) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
            match self.bodies.get(url) {
                Some(body) => Ok(lumen_core::ext::JsFetchResult {
                    status: 200,
                    status_text: "OK".into(),
                    headers: vec![],
                    body: body.clone().into_bytes(),
                    url: url.to_string(),
                }),
                None => Ok(lumen_core::ext::JsFetchResult {
                    status: 404,
                    status_text: "Not Found".into(),
                    headers: vec![],
                    body: Vec::new(),
                    url: url.to_string(),
                }),
            }
        }
    }

    fn runtime_with_shared_worker_net(fp: Arc<SwTestNet>) -> (V8JsRuntime, SharedWorkerOutbox) {
        let rt = V8JsRuntime::new().unwrap();
        let outbox: SharedWorkerOutbox = Arc::new(Mutex::new(Vec::new()));
        let errors: crate::worker::WorkerErrorQueue = Arc::new(Mutex::new(Vec::new()));
        let client_ports = rt.shared_worker_client_ports_for_test();
        install_shared_worker_bindings_v8(&rt, &outbox, &errors, &client_ports, Some(fp), None, None).unwrap();
        (rt, outbox)
    }

    /// `self.close()` — HTML LS §10.2.4 "close a worker" for a shared
    /// worker: a message sent to an already-connected port after the worker
    /// closes itself gets no further reply.
    #[test]
    fn v8_shared_worker_close_stops_further_messages() {
        use std::time::Duration;
        let (rt, outbox) = runtime_with_shared_worker();
        let script = "onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(ev){p.postMessage('got:'+ev.data);self.close();};};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__got=[];\
             var wc=new SharedWorker('{data_url}','v8-close-1');\
             wc.port.onmessage=function(ev){{globalThis.__got.push(ev.data);}};\
             wc.port.postMessage('1');"
        ))
        .unwrap();
        pump_until(&rt, &outbox, "globalThis.__got.length", 1.0);

        rt.eval("wc.port.postMessage('2');").unwrap();
        std::thread::sleep(Duration::from_millis(200));

        assert!(drain_messages(&outbox).is_empty(), "no reply expected after close");
        assert_eq!(as_num(&rt.eval("globalThis.__got.length").unwrap()), 1.0);
    }

    /// `typeof fetch/XMLHttpRequest/close === 'function'` inside a
    /// `SharedWorkerGlobalScope` (BUG-778: previously `importScripts` was the
    /// only one of the four even attempted, and it unconditionally threw).
    #[test]
    fn v8_shared_worker_global_scope_has_fetch_xhr_close() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        install_shared_worker_globals_v8(&rt, ports, None, "", false, Arc::new(AtomicBool::new(false)), None).unwrap();
        for expr in ["typeof fetch", "typeof XMLHttpRequest", "typeof close", "typeof Headers", "typeof Response"] {
            assert_eq!(rt.eval(expr).unwrap(), JsValue::String("function".into()), "{expr}");
        }
    }

    /// End-to-end `fetch()` from inside a connected client's `onmessage`
    /// handler, real network bridge via [`SwTestNet`].
    #[test]
    fn v8_shared_worker_fetch_reaches_provider() {
        let net = SwTestNet::new(&[("https://example.test/shared-fetch", "shared fetch body")]);
        let (rt, outbox) = runtime_with_shared_worker_net(net);
        let script = "onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(ev){\
              fetch('https://example.test/shared-fetch').then(function(r){return r.text();})\
                .then(function(t){p.postMessage(t);});\
            };};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__got=null;\
             var wf=new SharedWorker('{data_url}','v8-net-fetch-1');\
             wf.port.onmessage=function(ev){{globalThis.__got=ev.data;}};\
             wf.port.postMessage('go');"
        ))
        .unwrap();
        pump_until(&rt, &outbox, "globalThis.__got===null?0:1", 1.0);
        assert_eq!(
            rt.eval("String(globalThis.__got)").unwrap(),
            JsValue::String("shared fetch body".into())
        );
    }

    /// Synchronous `XMLHttpRequest` from inside a connected client's
    /// `onmessage` handler, over the same bridge.
    #[test]
    fn v8_shared_worker_xhr_reaches_provider() {
        let net = SwTestNet::new(&[("https://example.test/shared-xhr", "shared xhr body")]);
        let (rt, outbox) = runtime_with_shared_worker_net(net);
        let script = "onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(ev){\
              var x=new XMLHttpRequest();\
              x.open('GET','https://example.test/shared-xhr');\
              x.onload=function(){p.postMessage(x.status+':'+x.responseText);};\
              x.send();\
            };};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__got=null;\
             var wx=new SharedWorker('{data_url}','v8-net-xhr-1');\
             wx.port.onmessage=function(ev){{globalThis.__got=ev.data;}};\
             wx.port.postMessage('go');"
        ))
        .unwrap();
        pump_until(&rt, &outbox, "globalThis.__got===null?0:1", 1.0);
        assert_eq!(
            rt.eval("String(globalThis.__got)").unwrap(),
            JsValue::String("200:shared xhr body".into())
        );
    }

    /// BUG-778's WPT-RUN-6 extension for `.any.sharedworker.html`:
    /// `importScripts()` with a path-absolute URL, resolved against the
    /// worker's own `base_url` and fetched over the network.
    #[test]
    fn v8_shared_worker_import_scripts_path_absolute_resolves_against_base_url() {
        let rt = V8JsRuntime::new().unwrap();
        let ports = Arc::new(Mutex::new(HashMap::new()));
        let net = SwTestNet::new(&[("https://example.test/resources/testharness.js", "globalThis._sms1 = 40;")]);
        install_shared_worker_globals_v8(
            &rt, ports, Some(net), "https://example.test/worker.js", false, Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();
        rt.eval("importScripts('/resources/testharness.js')").unwrap();
        assert_eq!(rt.eval("_sms1").unwrap(), JsValue::Number(40.0));
    }

    /// BUG-776: a `SharedWorkerGlobalScope` is a `WorkerGlobalScope`, so it
    /// gets the same `location`/`navigator` the dedicated one does — the gap
    /// was in both flavours, and the shim that closes it is shared, so the
    /// thing worth pinning here is that this flavour really evaluates it.
    #[test]
    fn v8_shared_worker_scope_has_location_and_navigator() {
        let rt = V8JsRuntime::new().unwrap();
        install_shared_worker_globals_v8(
            &rt,
            Arc::new(Mutex::new(HashMap::new())),
            None,
            "https://example.test/a/sw.js?x=1",
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();

        assert_eq!(
            rt.eval("location.href").unwrap(),
            JsValue::String("https://example.test/a/sw.js?x=1".to_string())
        );
        assert_eq!(
            rt.eval("location.pathname").unwrap(),
            JsValue::String("/a/sw.js".to_string())
        );
        assert_eq!(rt.eval("location instanceof WorkerLocation").unwrap(), JsValue::Bool(true));
        assert_eq!(
            rt.eval("navigator.userAgent === _lumen_navigator_id.userAgent").unwrap(),
            JsValue::Bool(true)
        );
    }

    // ── BUG-777: module shared workers + the options dictionary ──────────────

    /// End-to-end module shared worker: `import` in the script body (a parse
    /// error for a classic script) and the imported binding read from
    /// `onconnect`, which is the shape every `workers/modules/shared-worker-*`
    /// resource uses.
    #[test]
    fn v8_module_shared_worker_evaluates_static_import() {
        // The worker script itself is served over the same bridge, so it has a
        // real URL for `./sw-dep.js` to resolve against — a `data:` worker has
        // no base at all (BUG-778).
        let net = SwTestNet::new(&[
            ("https://example.test/sw-dep.js", "export const answer = 7;"),
            (
                "https://example.test/sw-mod.js",
                "import { answer } from './sw-dep.js';\n\
                 self.onconnect = function(e) { e.ports[0].postMessage(answer); };",
            ),
        ]);
        let (rt, outbox) = runtime_with_shared_worker_net(net);

        // `_url_resolve`/`_lumen_document_base_url` live in the page shim, which
        // this bare runtime does not install; the constructor only needs them to
        // turn the (already absolute) URL into itself.
        rt.eval(
            "globalThis._url_resolve=function(u){return String(u);};\
             __lumen_C._lumen_document_base_url=function(){return '';};",
        )
        .unwrap();
        rt.eval(
            "globalThis.__m=0;\
             globalThis.__w=new SharedWorker('https://example.test/sw-mod.js',{type:'module'});\
             __w.port.onmessage=function(ev){globalThis.__m=ev.data;};",
        )
        .unwrap();
        pump_until(&rt, &outbox, "globalThis.__m", 7.0);

        assert_eq!(as_num(&rt.eval("globalThis.__m").unwrap()), 7.0);
    }

    /// A `SharedWorkerGlobalScope` must answer its own interface check and not
    /// the dedicated worker's — the WPT resources branch on exactly that pair
    /// to decide whether to reply through `postMessage` or through a port.
    #[test]
    fn v8_shared_worker_scope_exposes_its_own_global_scope_interface() {
        let rt = V8JsRuntime::new().unwrap();
        install_shared_worker_globals_v8(
            &rt,
            Arc::new(Mutex::new(HashMap::new())),
            None,
            "https://example.test/sw.js",
            false,
            Arc::new(AtomicBool::new(false)),
            None,
        )
        .unwrap();

        for (expr, want) in [
            ("'SharedWorkerGlobalScope' in self", true),
            ("self instanceof SharedWorkerGlobalScope", true),
            ("self instanceof WorkerGlobalScope", true),
            ("'DedicatedWorkerGlobalScope' in self", false),
        ] {
            assert_eq!(rt.eval(expr).unwrap(), JsValue::Bool(want), "{expr}");
        }
    }

    /// The dictionary spelling of the name must key the same worker as the
    /// string spelling: before BUG-777 `{name: 'n'}` went through
    /// `String(options)` and opened a *separate* worker under the identity
    /// `name:[object Object]`, so two clients written the two different ways
    /// never met.
    #[test]
    fn v8_shared_worker_dictionary_name_keys_the_same_worker_as_the_string() {
        let (rt, outbox) = runtime_with_shared_worker();
        let script = "var n=0;onconnect=function(e){var p=e.ports[0];\
            p.onmessage=function(){n+=1;p.postMessage(n);};};";
        let data_url = format!("data:text/javascript,{}", urlencode(script));
        rt.eval(&format!(
            "globalThis.__d=0;\
             globalThis.__s1=new SharedWorker('{data_url}','v8-dict-name');\
             globalThis.__s2=new SharedWorker('{data_url}',{{name:'v8-dict-name'}});\
             __s2.port.onmessage=function(ev){{globalThis.__d=ev.data;}};\
             __s1.port.postMessage(0);__s2.port.postMessage(0);"
        ))
        .unwrap();
        // The second connection sees the counter already bumped by the first,
        // which can only happen if both landed in one worker.
        pump_until(&rt, &outbox, "globalThis.__d", 2.0);
        assert_eq!(as_num(&rt.eval("globalThis.__d").unwrap()), 2.0);
    }

    /// A shared worker whose top-level script fails must tell the client that
    /// asked for it. The thread is spawned *by* the first connect, so the eval
    /// always runs before any client is registered — before BUG-777 the report
    /// was broadcast into an empty map and the page waited forever, which is
    /// what a module worker turns into the common case (every failed `import`
    /// in the graph ends here).
    #[test]
    fn v8_shared_worker_top_level_failure_reaches_the_first_client() {
        use std::time::Duration;
        let outbox: SharedWorkerOutbox = Arc::new(Mutex::new(Vec::new()));
        let errors: crate::worker::WorkerErrorQueue = Arc::new(Mutex::new(Vec::new()));

        // A *parse* failure (BUG-905: not a runtime `throw`, which now stops
        // at the worker's own scope and never reaches any client — see
        // `v8_shared_worker_top_level_throw_runs_the_scopes_own_onerror`).
        let port_id = connect_shared_worker_v8(
            "v8-toplevel-fail".to_string(),
            "function (".to_string(),
            "https://example.test/sw.js".to_string(),
            false,
            Arc::clone(&outbox),
            Arc::clone(&errors),
            None,
            None,
            None,
        );
        std::thread::sleep(Duration::from_millis(300));

        let drained = std::mem::take(&mut *errors.lock().unwrap());
        assert_eq!(drained.len(), 1, "client never heard the failure: {drained:?}");
        assert_eq!(drained[0].0, port_id);
        assert!(drained[0].1.contains("\"plain\":true"), "unexpected report: {}", drained[0].1);
    }
}
