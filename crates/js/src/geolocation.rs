//! Geolocation API stub (W3C Geolocation API Level 2, §5).
//!
//! Implements `navigator.geolocation` with three methods:
//! - `getCurrentPosition(success[, error[, options]])` — calls `success` once
//! - `watchPosition(success[, error[, options]])` — calls `success` on a timer loop
//! - `clearWatch(id)` — cancels a watch
//!
//! Default behaviour (no fake coords): both `getCurrentPosition` and
//! `watchPosition` immediately call the error callback with
//! `GeolocationPositionError.PERMISSION_DENIED` (code 1), matching the browser
//! behaviour when the user denies the location prompt.
//!
//! Opt-in fake coordinates: pass `Some(FakeCoords { latitude, longitude,
//! accuracy })` to `install_geolocation_bindings_v8`.  Shell code can obtain these
//! from a `FingerprintProfile` configuration field.
//!
//! Arguments of `getCurrentPosition`/`watchPosition` go through WebIDL
//! conversion first (`_checkArgs` in the shim): a missing or non-callable
//! success callback, a non-callable non-null error callback, or a
//! non-object `options` all throw `TypeError` synchronously.  `clearWatch`
//! takes no callbacks and, per spec, never throws.
//!
//! BUG-762: `options.timeout`/`options.maximumAge` are read and clamped as
//! WebIDL `[Clamp] unsigned long` (NaN/negative → 0), so `{timeout: 0}`
//! fires the error callback with `GeolocationPositionError.TIMEOUT` (3)
//! instead of resolving instantly, and a successful position is cached so a
//! later call within `maximumAge` ms reuses it. `enableHighAccuracy` is
//! parsed but has no effect (single synthetic `FakeCoords` source, nothing
//! to trade accuracy for) — like all dictionary members it is never
//! type-checked, matching the vendored `PositionOptions.https.html`.
//!
//! BUG-765: fake coordinates are only ever handed to the success callback on
//! a secure context (`window.isSecureContext`, computed once by
//! `WEB_API_SHIM`) — an insecure origin always gets `PERMISSION_DENIED`
//! regardless of the configured `FakeCoords`, matching the vendored
//! `non-secure-contexts.http.html`. Unlike the Generic Sensor family or
//! `navigator.clipboard`, the interface itself is *not* `[SecureContext]` —
//! `navigator.geolocation` stays present, only the success path is gated.

/// Fake geographic coordinates injected into the Geolocation API.
///
/// When `Some`, `getCurrentPosition` and `watchPosition` call their success
/// callbacks with a synthetic `GeolocationPosition` built from these values.
/// When `None`, both methods call the error callback with `PERMISSION_DENIED`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FakeCoords {
    /// WGS-84 latitude in decimal degrees (−90 … +90).
    pub latitude: f64,
    /// WGS-84 longitude in decimal degrees (−180 … +180).
    pub longitude: f64,
    /// Estimated accuracy radius in metres (positive).
    pub accuracy: f64,
}

/// Install the Geolocation API stub into the JS context (Ph3 V8 migration S5-S7 batch 3):
/// no natives at all — `fake_coords` is only baked into an injected JS global,
/// the shim is unchanged. Must be called after the core DOM install.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_geolocation_bindings_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
    fake_coords: Option<FakeCoords>,
) -> lumen_core::JsResult<()> {
    use lumen_core::ext::JsRuntime as _;

    let init = match fake_coords {
        Some(c) => format!(
            "__lumen_C._LUMEN_GEO_COORDS = {{lat:{},lon:{},acc:{}}};",
            c.latitude, c.longitude, c.accuracy
        ),
        None => "__lumen_C._LUMEN_GEO_COORDS = null;".to_string(),
    };
    rt.eval(&init)?;
    rt.eval(GEO_SHIM)?;
    Ok(())
}

/// JavaScript shim implementing the W3C Geolocation API Level 2.
#[cfg(feature = "v8-backend")]
const GEO_SHIM: &str = r#"(function() {
  if (typeof navigator === 'undefined') return;

  var _coords = _LUMEN_GEO_COORDS;

  // Clean up injected global.
  try { delete __lumen_C._LUMEN_GEO_COORDS; } catch(_) {}

  var _watches = {};
  var _nextId = 1;

  // Polyfill for environments (tests) where setTimeout may be absent.
  var _defer = typeof setTimeout === 'function'
    ? function(fn) { setTimeout(fn, 0); }
    : function(fn) { fn(); };

  function GeolocationPositionError(code, msg) {
    this.code = code;
    this.message = msg;
  }
  GeolocationPositionError.prototype.PERMISSION_DENIED    = 1;
  GeolocationPositionError.prototype.POSITION_UNAVAILABLE = 2;
  GeolocationPositionError.prototype.TIMEOUT              = 3;
  GeolocationPositionError.PERMISSION_DENIED    = 1;
  GeolocationPositionError.POSITION_UNAVAILABLE = 2;
  GeolocationPositionError.TIMEOUT              = 3;

  function makePosition(c) {
    return {
      timestamp: typeof Date !== 'undefined' ? Date.now() : 0,
      coords: {
        latitude:         c.lat,
        longitude:        c.lon,
        accuracy:         c.acc,
        altitude:         null,
        altitudeAccuracy: null,
        heading:          null,
        speed:            null
      }
    };
  }

  function permDenied() {
    return new GeolocationPositionError(1, 'User denied Geolocation');
  }

  function timeoutExpired() {
    return new GeolocationPositionError(3, 'Timeout expired');
  }

  var _lastPosition = null;
  var _lastPositionTime = 0;

  function _now() {
    return typeof Date !== 'undefined' ? Date.now() : 0;
  }

  // WebIDL `[Clamp] unsigned long`: NaN and negative values clamp to 0,
  // values above 2^32-1 clamp to 2^32-1 (spec's `timeout` default).
  function _clampToUint32(v) {
    var n = Number(v);
    if (isNaN(n) || n < 0) return 0;
    if (n > 4294967295) return 4294967295;
    return Math.floor(n);
  }

  // `PositionOptions` dictionary: `timeout` defaults to 2^32-1 (effectively
  // "no timeout" for our synchronous acquisition), `maximumAge` defaults to 0
  // (never reuse a cached position). Members are never type-checked (WPT
  // `PositionOptions.https.html`: passing garbage `enableHighAccuracy` must
  // not throw); only `timeout`/`maximumAge` are read, per BUG-762.
  function _parseOptions(options) {
    var timeout = 4294967295;
    var maximumAge = 0;
    if (options !== null && options !== undefined
        && (typeof options === 'object' || typeof options === 'function')) {
      if (options.timeout !== undefined) timeout = _clampToUint32(options.timeout);
      if (options.maximumAge !== undefined) maximumAge = _clampToUint32(options.maximumAge);
    }
    return { timeout: timeout, maximumAge: maximumAge };
  }

  // BUG-765: Geolocation is not itself `[SecureContext]` — real browsers keep
  // `navigator.geolocation` present on an insecure origin — but per spec text
  // (and the vendored `non-secure-contexts.http.html`) both entry points
  // must still reject with `PERMISSION_DENIED`, asynchronously, regardless of
  // any grant. A standalone unit test that installs this shim without
  // `WEB_API_SHIM` never declares `_lumen_secure_context` at all, so it is
  // read through `typeof` — the one safe way to probe a name that may not
  // exist in scope — and treated as "secure" (see that variable's doc
  // comment, `web_api_shim_mid_b.js`); real pages always get an explicit
  // `true`/`false` from `WEB_API_SHIM`, so this only matters to those tests.
  function _lumen_geo_is_secure() {
    return typeof _lumen_secure_context === 'undefined' || _lumen_secure_context !== false;
  }

  // WebIDL argument conversion for
  //   undefined getCurrentPosition(PositionCallback successCallback,
  //                                optional PositionErrorCallback? errorCallback = null,
  //                                optional PositionOptions options = {});
  // and the identically-typed watchPosition.  Runs synchronously, before any
  // observable side effect (no watch id is consumed on a rejected call).
  function _checkArgs(name, args) {
    var where = "Failed to execute '" + name + "' on 'Geolocation': ";
    if (args.length < 1) {
      throw new TypeError(where + '1 argument required, but only 0 present.');
    }
    // A callback function type accepts only callables: a legacy event handler
    // object ({handleEvent}) is not one.
    if (typeof args[0] !== 'function') {
      throw new TypeError(where + "parameter 1 is not of type 'Function'.");
    }
    // Nullable callback, defaulting to null: null/undefined mean "not given".
    var error = args.length > 1 ? args[1] : undefined;
    if (error !== undefined && error !== null && typeof error !== 'function') {
      throw new TypeError(where + "parameter 2 is not of type 'Function'.");
    }
    // Dictionary type: only undefined/null/Object convert (a function is an
    // Object too); members themselves are never type-checked.
    var options = args.length > 2 ? args[2] : undefined;
    if (options !== undefined && options !== null
        && typeof options !== 'object' && typeof options !== 'function') {
      throw new TypeError(where + "parameter 3 is not of type 'PositionOptions'.");
    }
  }

  var _geo = {
    getCurrentPosition: function(success, error) {
      _checkArgs('getCurrentPosition', arguments);
      var opts = _parseOptions(arguments.length > 2 ? arguments[2] : undefined);
      if (!(_coords && _lumen_geo_is_secure())) {
        var denied = permDenied();
        _defer(function() { if (typeof error === 'function') error(denied); });
        return;
      }
      if (opts.maximumAge > 0 && _lastPosition !== null
          && (_now() - _lastPositionTime) <= opts.maximumAge) {
        var cached = _lastPosition;
        _defer(function() { success(cached); });
        return;
      }
      if (opts.timeout === 0) {
        var expired = timeoutExpired();
        _defer(function() { if (typeof error === 'function') error(expired); });
        return;
      }
      var pos = makePosition(_coords);
      _lastPosition = pos;
      _lastPositionTime = _now();
      _defer(function() { success(pos); });
    },

    watchPosition: function(success, error) {
      _checkArgs('watchPosition', arguments);
      var opts = _parseOptions(arguments.length > 2 ? arguments[2] : undefined);
      var id = _nextId++;
      if (_coords && _lumen_geo_is_secure()) {
        var fire = function() {
          if (!_watches.hasOwnProperty(id)) return;
          if (opts.maximumAge > 0 && _lastPosition !== null
              && (_now() - _lastPositionTime) <= opts.maximumAge) {
            success(_lastPosition);
          } else if (opts.timeout === 0) {
            if (typeof error === 'function') error(timeoutExpired());
          } else {
            var pos = makePosition(_coords);
            _lastPosition = pos;
            _lastPositionTime = _now();
            success(pos);
          }
          _watches[id] = _defer(fire);
        };
        _watches[id] = true;
        _defer(fire);
      } else {
        var err = permDenied();
        _watches[id] = null;
        _defer(function() { if (typeof error === 'function') error(err); });
      }
      return id;
    },

    clearWatch: function(id) {
      delete _watches[id];
    }
  };

  try {
    Object.defineProperty(navigator, 'geolocation', {
      value: _geo,
      writable: false,
      configurable: true,
      enumerable: true
    });
  } catch(_) {}

  globalThis.GeolocationPositionError = GeolocationPositionError;
})();
"#;

#[cfg(all(test, feature = "v8-backend"))]
mod tests {
    // `panic!` — штатный способ провалить тест; исключение из clippy.toml не
    // достаёт до хелперов модуля (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]
    use super::*;
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;

    /// Minimal stubs so tests don't require the full DOM shim: `navigator` plus
    /// a synchronous `setTimeout` so `_defer`-scheduled callbacks fire inline
    /// (matches the rquickjs-era harness — avoids depending on V8's real timer
    /// queue for a test that only cares about callback ordering, not timing).
    fn with_geo(fake_coords: Option<FakeCoords>, f: impl FnOnce(&V8JsRuntime)) {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(
            "var navigator = {}; \
             function setTimeout(fn) { fn(); return 0; } \
             function clearTimeout(id) {}",
        )
        .unwrap();
        install_geolocation_bindings_v8(&rt, fake_coords).expect("install must succeed");
        f(&rt);
    }

    #[test]
    fn install_succeeds_no_nav() {
        // No navigator stub — the shim's `typeof navigator === 'undefined'` guard
        // must make install a no-op rather than error.
        let rt = V8JsRuntime::new().unwrap();
        install_geolocation_bindings_v8(&rt, None).expect("should succeed without navigator");
    }

    #[test]
    fn install_succeeds_with_nav() {
        with_geo(None, |_rt| {});
    }

    #[test]
    fn geolocation_is_object() {
        with_geo(None, |rt| {
            let ty = rt.eval("typeof navigator.geolocation").unwrap();
            assert_eq!(ty, JsValue::String("object".to_string()));
        });
    }

    #[test]
    fn methods_are_functions() {
        with_geo(None, |rt| {
            let ok = rt
                .eval(
                    "typeof navigator.geolocation.getCurrentPosition === 'function' && \
                     typeof navigator.geolocation.watchPosition === 'function' && \
                     typeof navigator.geolocation.clearWatch === 'function'",
                )
                .unwrap();
            assert_eq!(ok, JsValue::Bool(true));
        });
    }

    #[test]
    fn permission_denied_no_fake_coords() {
        with_geo(None, |rt| {
            // setTimeout is synchronous in our stub, so the callback fires immediately.
            let code = rt
                .eval(
                    "(function() { \
                       var code = -1; \
                       navigator.geolocation.getCurrentPosition( \
                         function() { code = 0; }, \
                         function(e) { code = e.code; } \
                       ); \
                       return code; \
                     })()",
                )
                .unwrap();
            assert_eq!(code, JsValue::Number(1.0), "must call error with PERMISSION_DENIED=1");
        });
    }

    #[test]
    fn permission_denied_message() {
        with_geo(None, |rt| {
            let empty = rt
                .eval(
                    "(function() { \
                       var m = ''; \
                       navigator.geolocation.getCurrentPosition( \
                         function() {}, \
                         function(e) { m = e.message; } \
                       ); \
                       return m === ''; \
                     })()",
                )
                .unwrap();
            assert_eq!(empty, JsValue::Bool(false), "error must have a message");
        });
    }

    #[test]
    fn fake_coords_success_callback() {
        let coords = FakeCoords { latitude: 51.5074, longitude: -0.1278, accuracy: 100.0 };
        with_geo(Some(coords), |rt| {
            let lat = rt
                .eval(
                    "(function() { \
                       var lat = 0; \
                       navigator.geolocation.getCurrentPosition( \
                         function(pos) { lat = pos.coords.latitude; }, \
                         function() {} \
                       ); \
                       return lat; \
                     })()",
                )
                .unwrap();
            match lat {
                JsValue::Number(n) => assert!((n - 51.5074).abs() < 1e-6, "latitude must match fake coords"),
                other => panic!("expected number, got {other:?}"),
            }
        });
    }

    #[test]
    fn fake_coords_longitude() {
        let coords = FakeCoords { latitude: 48.8566, longitude: 2.3522, accuracy: 50.0 };
        with_geo(Some(coords), |rt| {
            let lon = rt
                .eval(
                    "(function() { \
                       var lon = 0; \
                       navigator.geolocation.getCurrentPosition( \
                         function(pos) { lon = pos.coords.longitude; }, \
                         function() {} \
                       ); \
                       return lon; \
                     })()",
                )
                .unwrap();
            match lon {
                JsValue::Number(n) => assert!((n - 2.3522).abs() < 1e-6, "longitude must match fake coords"),
                other => panic!("expected number, got {other:?}"),
            }
        });
    }

    #[test]
    fn fake_coords_has_null_altitude() {
        let coords = FakeCoords { latitude: 0.0, longitude: 0.0, accuracy: 1.0 };
        with_geo(Some(coords), |rt| {
            let alt_null = rt
                .eval(
                    "(function() { \
                       var r = false; \
                       navigator.geolocation.getCurrentPosition( \
                         function(pos) { r = pos.coords.altitude === null; }, \
                         function() {} \
                       ); \
                       return r; \
                     })()",
                )
                .unwrap();
            assert_eq!(alt_null, JsValue::Bool(true), "altitude must be null");
        });
    }

    #[test]
    fn position_has_timestamp() {
        let coords = FakeCoords { latitude: 0.0, longitude: 0.0, accuracy: 1.0 };
        with_geo(Some(coords), |rt| {
            let is_number = rt
                .eval(
                    "(function() { \
                       var t = ''; \
                       navigator.geolocation.getCurrentPosition( \
                         function(pos) { t = typeof pos.timestamp; }, \
                         function() {} \
                       ); \
                       return t === 'number'; \
                     })()",
                )
                .unwrap();
            assert_eq!(is_number, JsValue::Bool(true), "timestamp must be a number");
        });
    }

    #[test]
    fn watch_position_returns_number() {
        with_geo(None, |rt| {
            let ty = rt
                .eval(
                    "typeof navigator.geolocation.watchPosition(\
                       function(){}, function(){})",
                )
                .unwrap();
            assert_eq!(ty, JsValue::String("number".to_string()), "watchPosition must return a numeric ID");
        });
    }

    #[test]
    fn watch_ids_are_unique() {
        with_geo(None, |rt| {
            let same = rt
                .eval(
                    "(function() { \
                       var g = navigator.geolocation; \
                       var id1 = g.watchPosition(function(){}, function(){}); \
                       var id2 = g.watchPosition(function(){}, function(){}); \
                       return id1 === id2; \
                     })()",
                )
                .unwrap();
            assert_eq!(same, JsValue::Bool(false), "consecutive watch IDs must differ");
        });
    }

    #[test]
    fn clear_watch_does_not_throw() {
        with_geo(None, |rt| {
            let ok = rt
                .eval(
                    "(function() { \
                       try { \
                         var id = navigator.geolocation.watchPosition(function(){}, function(){}); \
                         navigator.geolocation.clearWatch(id); \
                         navigator.geolocation.clearWatch(999); \
                         return true; \
                       } catch(e) { return false; } \
                     })()",
                )
                .unwrap();
            assert_eq!(ok, JsValue::Bool(true), "clearWatch must not throw");
        });
    }

    #[test]
    fn error_constants_on_prototype() {
        with_geo(None, |rt| {
            let ok = rt
                .eval(
                    "GeolocationPositionError.PERMISSION_DENIED === 1 && \
                     GeolocationPositionError.POSITION_UNAVAILABLE === 2 && \
                     GeolocationPositionError.TIMEOUT === 3",
                )
                .unwrap();
            assert_eq!(ok, JsValue::Bool(true));
        });
    }

    #[test]
    fn watch_permission_denied_no_coords() {
        with_geo(None, |rt| {
            let code = rt
                .eval(
                    "(function() { \
                       var code = -1; \
                       navigator.geolocation.watchPosition( \
                         function() {}, \
                         function(e) { code = e.code; } \
                       ); \
                       return code; \
                     })()",
                )
                .unwrap();
            assert_eq!(code, JsValue::Number(1.0), "watchPosition must error with PERMISSION_DENIED");
        });
    }

    #[test]
    fn coords_global_cleaned_up() {
        with_geo(None, |rt| {
            // _LUMEN_GEO_COORDS must be deleted after install.
            let ty = rt.eval("typeof _LUMEN_GEO_COORDS").unwrap();
            assert_eq!(ty, JsValue::String("undefined".to_string()), "_LUMEN_GEO_COORDS must be cleaned up");
        });
    }

    /// Evaluate `expr` and report whether it threw a `TypeError`.
    ///
    /// Returns `"TypeError"`, `"no-throw"`, or the constructor name of whatever
    /// else was thrown, so a wrong exception type is distinguishable from none.
    fn throw_kind(rt: &V8JsRuntime, expr: &str) -> String {
        let js = format!(
            "(function() {{ try {{ {expr}; return 'no-throw'; }} \
             catch (e) {{ return e instanceof TypeError ? 'TypeError' : String(e && e.constructor && e.constructor.name); }} }})()"
        );
        match rt.eval(&js).unwrap() {
            JsValue::String(s) => s,
            other => panic!("expected string, got {other:?}"),
        }
    }

    /// Every `assert_throws_js(TypeError, …)` case of the vendored
    /// `getCurrentPosition_TypeError.https.html` / `watchPosition_TypeError.https.html`.
    #[test]
    fn callback_webidl_type_errors() {
        // Both fake-coords modes: validation must precede the coords branch.
        for coords in [None, Some(FakeCoords { latitude: 1.0, longitude: 2.0, accuracy: 3.0 })] {
            with_geo(coords, |rt| {
                for method in ["getCurrentPosition", "watchPosition"] {
                    for args in [
                        "",                        // no arguments
                        "null",                    // null success callback
                        "null, null",              // null success and error callbacks
                        "3",                       // non-callable success callback
                        "()=>{}, 4",               // non-callable error callback
                        "()=>{}, ()=>{}, 4",       // non-object options
                        "{ handleEvent: ()=>{} }", // legacy event handler object as success
                        "()=>{}, { handleEvent: ()=>{} }", // ditto as error callback
                    ] {
                        let expr = format!("navigator.geolocation.{method}({args})");
                        assert_eq!(
                            throw_kind(rt, &expr),
                            "TypeError",
                            "{expr} must throw TypeError (coords: {coords:?})"
                        );
                    }
                }
            });
        }
    }

    /// Forms the spec accepts must keep working — in particular an omitted or
    /// explicitly null/undefined error callback and an omitted/null/object
    /// `options`, none of which may be turned into a `TypeError` by the check.
    #[test]
    fn valid_callback_forms_do_not_throw() {
        with_geo(None, |rt| {
            for method in ["getCurrentPosition", "watchPosition"] {
                for args in [
                    "()=>{}",
                    "()=>{}, null",
                    "()=>{}, undefined",
                    "()=>{}, ()=>{}",
                    "()=>{}, null, {}",
                    "()=>{}, null, null",
                    "()=>{}, null, undefined",
                    // Dictionary members are never type-checked (WPT
                    // `PositionOptions.https.html`: "No exception expected").
                    "()=>{}, null, { enableHighAccuracy: 'boom' }",
                ] {
                    let expr = format!("navigator.geolocation.{method}({args})");
                    assert_eq!(throw_kind(rt, &expr), "no-throw", "{expr} must not throw");
                }
            }
        });
    }

    /// `clearWatch` has no callback arguments: per spec (and the vendored
    /// `clearWatch_TypeError.https.html`) every invalid id is silently ignored.
    #[test]
    fn clear_watch_never_throws_on_invalid_id() {
        with_geo(None, |rt| {
            for id in ["", "NaN", "-1", "0", "1", "2147483648", "Infinity", "-Infinity", "null", "'x'"] {
                let expr = format!("navigator.geolocation.clearWatch({id})");
                assert_eq!(throw_kind(rt, &expr), "no-throw", "{expr} must not throw");
            }
        });
    }

    /// Validation happens before any side effect: a rejected `watchPosition`
    /// call must not consume a watch id.
    #[test]
    fn rejected_watch_does_not_consume_id() {
        with_geo(None, |rt| {
            let consecutive = rt
                .eval(
                    "(function() { \
                       var g = navigator.geolocation; \
                       var id1 = g.watchPosition(function(){}); \
                       try { g.watchPosition(3); } catch(_) {} \
                       var id2 = g.watchPosition(function(){}); \
                       return id2 - id1; \
                     })()",
                )
                .unwrap();
            assert_eq!(consecutive, JsValue::Number(1.0), "throwing call must not burn a watch id");
        });
    }

    /// Vendored `PositionOptions.https.html`: `{timeout: 0, maximumAge: 0}`
    /// must raise `TIMEOUT`, not resolve with a position, when a fake
    /// position is otherwise available.
    #[test]
    fn zero_timeout_gives_timeout_error() {
        let coords = FakeCoords { latitude: 1.0, longitude: 2.0, accuracy: 3.0 };
        with_geo(Some(coords), |rt| {
            let code = rt
                .eval(
                    "(function() { \
                       var code = -1; \
                       navigator.geolocation.getCurrentPosition( \
                         function() { code = 0; }, \
                         function(e) { code = e.code; }, \
                         { timeout: 0, maximumAge: 0 } \
                       ); \
                       return code; \
                     })()",
                )
                .unwrap();
            assert_eq!(code, JsValue::Number(3.0), "must call error with TIMEOUT=3");
        });
    }

    /// Same as above for `watchPosition`. With this test's synchronous
    /// `setTimeout` stub, `_defer(fire)` re-enters `fire` immediately on
    /// every tick, so an unguarded watch recurses forever (`id` is not even
    /// assigned yet on the first tick to call `clearWatch(id)` from inside
    /// the callback). A one-shot `setTimeout` override lets exactly one
    /// tick run before the watch loop reschedules itself.
    #[test]
    fn watch_zero_timeout_gives_timeout_error() {
        let coords = FakeCoords { latitude: 1.0, longitude: 2.0, accuracy: 3.0 };
        with_geo(Some(coords), |rt| {
            let code = rt
                .eval(
                    "(function() { \
                       var code = -1; \
                       var fired = false; \
                       var origSetTimeout = setTimeout; \
                       setTimeout = function(fn, t) { \
                         if (fired) return 0; \
                         fired = true; \
                         return origSetTimeout(fn, t); \
                       }; \
                       navigator.geolocation.watchPosition( \
                         function() { code = 0; }, \
                         function(e) { code = e.code; }, \
                         { timeout: 0, maximumAge: 0 } \
                       ); \
                       setTimeout = origSetTimeout; \
                       return code; \
                     })()",
                )
                .unwrap();
            assert_eq!(code, JsValue::Number(3.0), "must call error with TIMEOUT=3");
        });
    }

    /// Vendored `PositionOptions.https.html`: a negative `timeout` clamps to
    /// 0 (WebIDL `[Clamp] unsigned long`), so it must also raise `TIMEOUT`.
    #[test]
    fn negative_timeout_clamps_to_zero() {
        let coords = FakeCoords { latitude: 1.0, longitude: 2.0, accuracy: 3.0 };
        with_geo(Some(coords), |rt| {
            let code = rt
                .eval(
                    "(function() { \
                       var code = -1; \
                       navigator.geolocation.getCurrentPosition( \
                         function() { code = 0; }, \
                         function(e) { code = e.code; }, \
                         { timeout: -100, maximumAge: -100 } \
                       ); \
                       return code; \
                     })()",
                )
                .unwrap();
            assert_eq!(code, JsValue::Number(3.0), "negative timeout must clamp to 0 and raise TIMEOUT");
        });
    }

    /// Without `timeout`/`maximumAge`, the default `timeout` (2^32-1) must
    /// not spuriously trigger `TIMEOUT` — the pre-existing success path must
    /// keep working (regression guard for the options-parsing change).
    #[test]
    fn no_options_still_succeeds() {
        let coords = FakeCoords { latitude: 9.0, longitude: 8.0, accuracy: 7.0 };
        with_geo(Some(coords), |rt| {
            let lat = rt
                .eval(
                    "(function() { \
                       var lat = -1; \
                       navigator.geolocation.getCurrentPosition( \
                         function(pos) { lat = pos.coords.latitude; }, \
                         function() { lat = -1; } \
                       ); \
                       return lat; \
                     })()",
                )
                .unwrap();
            match lat {
                JsValue::Number(n) => assert!((n - 9.0).abs() < 1e-6),
                other => panic!("expected number, got {other:?}"),
            }
        });
    }

    /// A cached position within `maximumAge` is reused instead of raising
    /// `TIMEOUT` even when `timeout: 0` — the cache check runs first, as in
    /// the spec's acquisition algorithm.
    #[test]
    fn cached_position_within_max_age_skips_timeout() {
        let coords = FakeCoords { latitude: 5.0, longitude: 6.0, accuracy: 1.0 };
        with_geo(Some(coords), |rt| {
            let lat = rt
                .eval(
                    "(function() { \
                       var g = navigator.geolocation; \
                       var lat = -1; \
                       g.getCurrentPosition(function() {}, function() {}); \
                       g.getCurrentPosition( \
                         function(pos) { lat = pos.coords.latitude; }, \
                         function() { lat = -1; }, \
                         { timeout: 0, maximumAge: 60000 } \
                       ); \
                       return lat; \
                     })()",
                )
                .unwrap();
            match lat {
                JsValue::Number(n) => assert!((n - 5.0).abs() < 1e-6, "must reuse cached position, not TIMEOUT"),
                other => panic!("expected number, got {other:?}"),
            }
        });
    }

    #[test]
    fn geolocation_is_non_writable() {
        with_geo(None, |rt| {
            let same = rt
                .eval(
                    "(function() { \
                       var orig = navigator.geolocation; \
                       try { navigator.geolocation = {}; } catch(_) {} \
                       return navigator.geolocation === orig; \
                     })()",
                )
                .unwrap();
            assert_eq!(same, JsValue::Bool(true), "navigator.geolocation must be non-writable");
        });
    }
}
