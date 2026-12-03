//! MediaDevices API (W3C Media Capture and Streams §4).
//!
//! Installs `navigator.mediaDevices` and related interfaces so that pages can
//! probe device capability and capture audio.
//!
//! **Phase 1** (PH3-3): `getUserMedia({audio:true})` resolves with a live
//! `MediaStream` when `AudioCaptureProvider` is installed via
//! `lumen_js::set_audio_capture_provider`.  All video requests and audio
//! requests when no provider is registered still reject with `NotAllowedError`.
//! `enumerateDevices()` returns real devices from the provider.
//!
//! The shim calls the `__lumen_*_audio_capture` natives installed by
//! `media_capture::install_media_capture_bindings` (must run first).
//!
//! Installed interfaces:
//! - `navigator.mediaDevices` — `MediaDevices` EventTarget
//! - `MediaStream` — stream class, `window.MediaStream` exported
//! - `MediaStreamTrack` — track class, `window.MediaStreamTrack` exported
//! - `MediaDeviceInfo` — device descriptor, `window.MediaDeviceInfo` exported
//! - `InputDeviceInfo` (subclass) — `window.InputDeviceInfo` exported

/// Install MediaDevices API shim into the JS context.
///
/// Adds `navigator.mediaDevices` with all W3C Media Capture §4 methods and
/// exports `MediaStream`, `MediaStreamTrack`, `MediaDeviceInfo`, and
/// `InputDeviceInfo` as globals on `window`. All getUserMedia / getDisplayMedia
/// calls reject with `NotAllowedError` (privacy-first).
///
/// Must be called **after** the DOM/`navigator` install so that `navigator`,
/// `Promise`, `DOMException`, `EventTarget`, and `Event` already exist.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_media_devices_bindings_v8(rt: &crate::v8_runtime::V8JsRuntime) -> lumen_core::JsResult<()> {
    use lumen_core::ext::JsRuntime as _;
    rt.eval(MEDIA_DEVICES_SHIM)?;
    Ok(())
}

/// JavaScript shim implementing the MediaDevices API.
#[cfg(feature = "v8-backend")]
const MEDIA_DEVICES_SHIM: &str = r#"(function() {
  'use strict';
  if (typeof navigator === 'undefined') return;

  // ── MediaStreamTrack ────────────────────────────────────────────────────────
  // Represents a single audio or video track within a MediaStream.
  function MediaStreamTrack(kind, label, id) {
    this.kind        = kind || 'audio';
    this.id          = id   || _lumen_random_uuid();
    this.label       = label || '';
    this.enabled     = true;
    this.muted       = false;
    this.readyState  = 'ended';  // tracks from Phase-0 stubs are always ended
    this._listeners  = {};
  }
  MediaStreamTrack.prototype.stop = function() { this.readyState = 'ended'; };
  MediaStreamTrack.prototype.clone = function() {
    var t = new MediaStreamTrack(this.kind, this.label);
    t.enabled = this.enabled;
    return t;
  };
  MediaStreamTrack.prototype.getCapabilities  = function() { return {}; };
  MediaStreamTrack.prototype.getConstraints   = function() { return {}; };
  MediaStreamTrack.prototype.getSettings      = function() { return {}; };
  MediaStreamTrack.prototype.applyConstraints = function() {
    return Promise.resolve();
  };
  MediaStreamTrack.prototype.addEventListener = function(type, fn) {
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
  };
  MediaStreamTrack.prototype.removeEventListener = function(type, fn) {
    if (!this._listeners[type]) return;
    this._listeners[type] = this._listeners[type].filter(function(f) { return f !== fn; });
  };
  MediaStreamTrack.prototype.dispatchEvent = function(evt) {
    var fns = this._listeners[evt.type] || [];
    fns.forEach(function(f) { try { f(evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } });
    return true;
  };
  globalThis.MediaStreamTrack = MediaStreamTrack;
  if (typeof window !== 'undefined') window.MediaStreamTrack = MediaStreamTrack;

  // ── MediaStream ─────────────────────────────────────────────────────────────
  // Represents a stream of media content (audio and/or video tracks).
  function MediaStream(tracksOrStream) {
    this.id       = _lumen_random_uuid();
    this.active   = false;
    this._tracks  = [];
    this._listeners = {};
    if (Array.isArray(tracksOrStream)) {
      for (var i = 0; i < tracksOrStream.length; i++) {
        this._tracks.push(tracksOrStream[i]);
      }
      this.active = this._tracks.length > 0;
    } else if (tracksOrStream instanceof MediaStream) {
      var src = tracksOrStream;
      for (var j = 0; j < src._tracks.length; j++) {
        this._tracks.push(src._tracks[j].clone());
      }
      this.active = this._tracks.length > 0;
    }
  }
  MediaStream.prototype.getAudioTracks = function() {
    return this._tracks.filter(function(t) { return t.kind === 'audio'; });
  };
  MediaStream.prototype.getVideoTracks = function() {
    return this._tracks.filter(function(t) { return t.kind === 'video'; });
  };
  MediaStream.prototype.getTracks = function() { return this._tracks.slice(); };
  MediaStream.prototype.getTrackById = function(id) {
    for (var i = 0; i < this._tracks.length; i++) {
      if (this._tracks[i].id === id) return this._tracks[i];
    }
    return null;
  };
  MediaStream.prototype.addTrack = function(track) {
    if (this.getTrackById(track.id)) return;
    this._tracks.push(track);
    this.active = true;
  };
  MediaStream.prototype.removeTrack = function(track) {
    this._tracks = this._tracks.filter(function(t) { return t.id !== track.id; });
    this.active  = this._tracks.length > 0;
  };
  MediaStream.prototype.clone = function() {
    return new MediaStream(this);
  };
  MediaStream.prototype.addEventListener = function(type, fn) {
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
  };
  MediaStream.prototype.removeEventListener = function(type, fn) {
    if (!this._listeners[type]) return;
    this._listeners[type] = this._listeners[type].filter(function(f) { return f !== fn; });
  };
  MediaStream.prototype.dispatchEvent = function(evt) {
    var fns = this._listeners[evt.type] || [];
    fns.forEach(function(f) { try { f(evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } });
    return true;
  };
  globalThis.MediaStream = MediaStream;
  if (typeof window !== 'undefined') window.MediaStream = MediaStream;

  // ── MediaDeviceInfo ─────────────────────────────────────────────────────────
  // Describes a media input or output device.
  function MediaDeviceInfo(deviceId, groupId, kind, label) {
    this.deviceId = deviceId || '';
    this.groupId  = groupId  || '';
    this.kind     = kind     || 'audioinput';
    this.label    = label    || '';
  }
  MediaDeviceInfo.prototype.toJSON = function() {
    return {
      deviceId: this.deviceId,
      groupId:  this.groupId,
      kind:     this.kind,
      label:    this.label,
    };
  };
  globalThis.MediaDeviceInfo = MediaDeviceInfo;
  if (typeof window !== 'undefined') window.MediaDeviceInfo = MediaDeviceInfo;

  // ── InputDeviceInfo ─────────────────────────────────────────────────────────
  // Subclass of MediaDeviceInfo for input devices; adds getCapabilities().
  function InputDeviceInfo(deviceId, groupId, kind, label) {
    MediaDeviceInfo.call(this, deviceId, groupId, kind, label);
  }
  InputDeviceInfo.prototype = Object.create(MediaDeviceInfo.prototype);
  InputDeviceInfo.prototype.constructor = InputDeviceInfo;
  InputDeviceInfo.prototype.getCapabilities = function() { return {}; };
  globalThis.InputDeviceInfo = InputDeviceInfo;
  if (typeof window !== 'undefined') window.InputDeviceInfo = InputDeviceInfo;

  // ── MediaDevices object ─────────────────────────────────────────────────────
  // navigator.mediaDevices is a singleton MediaDevices EventTarget.
  var _md_listeners = {};

  var mediaDevices = {
    // W3C Media Capture §4.3.1 — getSupportedConstraints
    // Returns a map of all recognised constraint names to true.
    getSupportedConstraints: function() {
      return {
        width:            true,
        height:           true,
        aspectRatio:      true,
        frameRate:        true,
        facingMode:       true,
        resizeMode:       true,
        sampleRate:       true,
        sampleSize:       true,
        echoCancellation: true,
        autoGainControl:  true,
        noiseSuppression: true,
        latency:          true,
        channelCount:     true,
        deviceId:         true,
        groupId:          true,
      };
    },

    // W3C Media Capture §4.3.2 — getUserMedia
    // Phase 1: audio capture supported when AudioCaptureProvider is installed.
    // Video capture still rejects (Phase 2+).
    getUserMedia: function(constraints) {
      var wantAudio = constraints && constraints.audio;
      var wantVideo = constraints && constraints.video;

      // Video is not yet supported.
      if (wantVideo) {
        return Promise.reject(
          new DOMException(
            'Video capture is not available in Lumen Phase 1',
            'NotAllowedError'
          )
        );
      }

      if (wantAudio && typeof __lumen_start_audio_capture === 'function') {
        // UX-PERMISSIONS-4: ask the user (or replay the saved answer) first.
        var _capture = function() {
        // Parse audio constraints.
        var deviceId = '';
        var sampleRate = 0;
        var channelCount = 0;
        if (typeof wantAudio === 'object' && wantAudio !== null) {
          deviceId = wantAudio.deviceId || '';
          sampleRate = wantAudio.sampleRate || 0;
          channelCount = wantAudio.channelCount || 0;
        }

        var handleId = __lumen_start_audio_capture(deviceId, sampleRate, channelCount);
        if (handleId < 0) {
          throw new DOMException(
            'Permission denied: audio capture failed or no microphone available',
            'NotAllowedError'
          );
        }
        // Media Capture §9.1: после grant'а enumerateDevices вправе отдавать
        // реальные deviceId/label — фиксируем факт разрешения (BUG-1835).
        window.__lumen_media_granted = true;

        // Get device info from the native handle.
        var info = {};
        try { info = JSON.parse(__lumen_audio_capture_info(handleId)); } catch(e) {}

        // Build a live audio MediaStreamTrack.
        var track = new MediaStreamTrack('audio', info.label || 'Microphone');
        track.readyState = 'live';
        track.muted = false;
        track._captureHandleId = handleId;
        track._captureInfo = info;

        // Override getSettings() to return real capture parameters.
        track.getSettings = function() {
          var ci = this._captureInfo || {};
          return {
            sampleRate:       ci.sample_rate    || 0,
            channelCount:     ci.channel_count  || 1,
            deviceId:         ci.device_id      || '',
            echoCancellation: false,
            noiseSuppression: false,
            autoGainControl:  false,
            latency:          0,
          };
        };

        // Override stop() to release the OS device.
        var _origStop = track.stop.bind(track);
        track.stop = function() {
          if (this.readyState === 'ended') return;
          this.readyState = 'ended';
          this.muted = true;
          if (typeof __lumen_stop_audio_capture === 'function' && this._captureHandleId >= 0) {
            __lumen_stop_audio_capture(this._captureHandleId);
            this._captureHandleId = -1;
          }
        };

        // readPcm(maxSamples) — non-standard Lumen extension for Web Audio wiring.
        // Returns a Float32Array of interleaved PCM samples captured since the last call.
        track.readPcm = function(maxSamples) {
          if (this.readyState === 'ended' || this._captureHandleId < 0) {
            return new Float32Array(0);
          }
          if (typeof __lumen_read_audio_pcm !== 'function') return new Float32Array(0);
          try {
            var json = __lumen_read_audio_pcm(this._captureHandleId, maxSamples || 4096);
            var arr = JSON.parse(json);
            return new Float32Array(arr);
          } catch(e) {
            return new Float32Array(0);
          }
        };

        return new MediaStream([track]);
        };
        if (typeof _lumen_ask_permission !== 'function') return Promise.resolve().then(_capture);
        return _lumen_ask_permission('microphone').then(function(state) {
          if (state !== 'granted') {
            throw new DOMException('Permission denied by user', 'NotAllowedError');
          }
          return _capture();
        });
      }

      // No audio constraints or no capture provider — reject.
      return Promise.reject(
        new DOMException(
          'Permission denied: getUserMedia requires audio constraints and a platform audio backend',
          'NotAllowedError'
        )
      );
    },

    // W3C Media Capture §4.3.3 — enumerateDevices
    // Phase 1: returns real audio input devices when AudioCaptureProvider is installed.
    // Labels are populated after a getUserMedia grant (privacy-first, ADR-007 Layer 4).
    // Без grant'а deviceId/groupId/label обязаны быть пустыми (§9.1), при этом
    // Chrome всё равно перечисляет по одной записи на kind — отдаём те же
    // три placeholder'а, что и headless Chrome (BUG-1835).
    enumerateDevices: function() {
      if (window.__lumen_media_granted !== true) {
        return Promise.resolve([
          new MediaDeviceInfo('', '', 'audioinput', ''),
          new MediaDeviceInfo('', '', 'videoinput', ''),
          new MediaDeviceInfo('', '', 'audiooutput', '')
        ]);
      }
      if (typeof __lumen_enumerate_audio_devices === 'function') {
        try {
          var devs = JSON.parse(__lumen_enumerate_audio_devices());
          if (Array.isArray(devs)) {
            var list = devs.map(function(d) {
              return new MediaDeviceInfo(d.device_id, d.group_id, d.kind, d.label);
            });
            // Провайдер отдаёт только audioinput — video/audiooutput
            // добиваем placeholder'ами, чтобы набор kind'ов совпадал с Chrome.
            ['videoinput', 'audiooutput'].forEach(function(kind) {
              if (!list.some(function(d) { return d.kind === kind; })) {
                list.push(new MediaDeviceInfo('', '', kind, ''));
              }
            });
            return Promise.resolve(list);
          }
        } catch(e) {}
      }
      return Promise.resolve([
        new MediaDeviceInfo('', '', 'audioinput', ''),
        new MediaDeviceInfo('', '', 'videoinput', ''),
        new MediaDeviceInfo('', '', 'audiooutput', '')
      ]);
    },

    // Screen Capture API §4.1 — getDisplayMedia
    // Phase 1 (PH3-17): resolves with a live MediaStream when ScreenCaptureProvider
    // is installed. Rejects with NotAllowedError when no provider is registered or
    // the provider denies access.
    getDisplayMedia: function(options) {
      // §4.1 step 1 — transient activation is required; `navigator.userActivation`
      // is the engine's own answer to that question, same source `showOpenFilePicker`/
      // `queryLocalFonts` consult (filesystem_access.rs::requireUserActivation,
      // local_font_access.rs::requireTransientActivation). Must reject synchronously
      // (not inside a `.then()`) so an already-rejected promise wins a `Promise.race`
      // against a freshly created `Promise.resolve()`.
      var activation = navigator.userActivation;
      if (activation && activation.isActive === false) {
        return Promise.reject(
          new DOMException('getDisplayMedia() requires transient activation.', 'InvalidStateError')
        );
      }
      // Screen Capture §4.1 — consume user activation once the check passes
      // (GAP-USERACT).
      if (typeof _lumen_consume_user_activation === 'function') {
        _lumen_consume_user_activation();
      }
      // §4.1 step 3 — an explicit falsy `video` constraint must fail with TypeError.
      // Absent/undefined `video` defaults to `true` per spec and must NOT reject
      // (confirmed by the vendored tests/wpt/screen-capture/getdisplaymedia.https.html,
      // whose `{}` / `undefined` / `{audio:false}` cases are all "must succeed with video").
      if (options && options.video === false) {
        return Promise.reject(
          new TypeError('getDisplayMedia() requires a truthy video constraint.')
        );
      }
      if (typeof __lumen_screen_capture_start !== 'function') {
        return Promise.reject(
          new DOMException('Screen capture is not available', 'NotAllowedError')
        );
      }
      var handleId = __lumen_screen_capture_start('');
      if (handleId < 0) {
        return Promise.reject(
          new DOMException('Screen capture permission denied', 'NotAllowedError')
        );
      }
      var info = {};
      try { info = JSON.parse(__lumen_screen_capture_info(handleId)); } catch(e) {}

      // Build a live video MediaStreamTrack backed by the OS capture session.
      var track = new MediaStreamTrack('video', info.label || 'Screen');
      track.readyState = 'live';
      track.muted = false;
      track._screenHandleId = handleId;
      track._screenInfo = info;

      // Override getSettings() to return real capture dimensions.
      track.getSettings = function() {
        var si = this._screenInfo || {};
        return {
          width: si.width || 0,
          height: si.height || 0,
          frameRate: 0,
          displaySurface: 'monitor',
          logicalSurface: true,
          cursor: 'always',
        };
      };

      // Override stop() to release the OS capture session.
      track.stop = function() {
        if (this.readyState === 'ended') return;
        this.readyState = 'ended';
        this.muted = true;
        if (typeof __lumen_screen_capture_stop === 'function' &&
            this._screenHandleId >= 0) {
          __lumen_screen_capture_stop(this._screenHandleId);
          this._screenHandleId = -1;
        }
      };

      // readVideoFrame() — non-standard Lumen extension for MediaRecorder/canvas capture.
      // Returns parsed {width, height, data:[u8,…]} or null.
      track.readVideoFrame = function() {
        if (this.readyState === 'ended' || this._screenHandleId < 0) return null;
        if (typeof __lumen_screen_capture_read_frame !== 'function') return null;
        try {
          var raw = __lumen_screen_capture_read_frame(this._screenHandleId);
          return raw ? JSON.parse(raw) : null;
        } catch(e) { return null; }
      };

      var stream = new MediaStream([track]);
      return Promise.resolve(stream);
    },

    // EventTarget methods for 'devicechange' event.
    addEventListener: function(type, fn, opts) {
      if (!_md_listeners[type]) _md_listeners[type] = [];
      _md_listeners[type].push(fn);
    },
    removeEventListener: function(type, fn) {
      if (!_md_listeners[type]) return;
      _md_listeners[type] = _md_listeners[type].filter(function(f) { return f !== fn; });
    },
    dispatchEvent: function(evt) {
      var fns = _md_listeners[evt.type] || [];
      fns.forEach(function(f) { try { f(evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } });
      return true;
    },

    // ondevicechange handler property.
    get ondevicechange() { return this._ondevicechange || null; },
    set ondevicechange(fn) {
      if (this._ondevicechange) {
        this.removeEventListener('devicechange', this._ondevicechange);
      }
      this._ondevicechange = fn;
      if (fn) this.addEventListener('devicechange', fn);
    },
  };

  // Install on navigator.
  navigator.mediaDevices = mediaDevices;

  // Helper: generate a random UUID for MediaStream/MediaStreamTrack IDs.
  // Falls back to crypto.randomUUID() if available; otherwise uses Math.random.
  function _lumen_random_uuid() {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
      return crypto.randomUUID();
    }
    // RFC 4122 v4 fallback.
    return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, function(c) {
      var r = Math.random() * 16 | 0;
      var v = c === 'x' ? r : (r & 0x3 | 0x8);
      return v.toString(16);
    });
  }
})();
"#;

#[cfg(all(test, feature = "v8-backend"))]
mod tests {
    // `panic!` — штатный способ провалить тест; исключение из clippy.toml не
    // достаёт до хелперов модуля (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::panic, clippy::unwrap_used)]
    use super::*;
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;

    /// Set up minimal globals needed before installing the shim.
    ///
    /// Note: `crypto.randomUUID` is deliberately omitted so that `_lumen_random_uuid()`
    /// falls through to the `Math.random`-based fallback — each call produces a distinct
    /// value, enabling clone-ID-inequality tests without a stateful mock.
    fn install_prereqs(rt: &V8JsRuntime) {
        rt.eval(
            "var navigator = {}; \
             var window = {}; \
             function DOMException(msg, name) { this.message = msg; this.name = name; } \
             DOMException.prototype = Object.create(Error.prototype);",
        )
        .unwrap();
    }

    fn s(rt: &V8JsRuntime, code: &str) -> String {
        match rt.eval(code).unwrap() {
            JsValue::String(s) => s,
            other => panic!("expected string, got {other:?}"),
        }
    }

    fn b(rt: &V8JsRuntime, code: &str) -> bool {
        match rt.eval(code).unwrap() {
            JsValue::Bool(b) => b,
            other => panic!("expected bool, got {other:?}"),
        }
    }

    /// Resolves `expr` (a promise) and reports `"resolved"` or `"rejected|<name>|<message>"`.
    fn settle(rt: &V8JsRuntime, expr: &str) -> String {
        rt.eval(&format!(
            r#"
            var __out = 'never settled';
            ({expr}).then(
              function() {{ __out = 'resolved'; }},
              function(e) {{ __out = 'rejected|' + e.name + '|' + e.message; }});
            "#
        ))
        .unwrap();
        s(rt, "String(__out)")
    }

    #[test]
    fn install_succeeds_without_navigator() {
        let rt = V8JsRuntime::new().unwrap();
        install_media_devices_bindings_v8(&rt).expect("install must succeed");
    }

    #[test]
    fn install_succeeds_with_prereqs() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).expect("install must succeed");
    }

    #[test]
    fn navigator_media_devices_is_object() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof navigator.mediaDevices"), "object");
    }

    #[test]
    fn get_user_media_is_function() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof navigator.mediaDevices.getUserMedia"), "function");
    }

    #[test]
    fn get_user_media_returns_promise() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var p = navigator.mediaDevices.getUserMedia({video:true}); \
               return typeof p === 'object' && typeof p.then === 'function'; \
             })()",
        ));
    }

    #[test]
    fn get_display_media_is_function() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof navigator.mediaDevices.getDisplayMedia"), "function");
    }

    #[test]
    fn get_display_media_returns_promise() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var p = navigator.mediaDevices.getDisplayMedia({video:true}); \
               return typeof p === 'object' && typeof p.then === 'function'; \
             })()",
        ));
    }

    /// BUG-666 — §4.1 step 1: without transient activation the call must reject
    /// with `InvalidStateError`, mirroring `filesystem_access.rs`/`local_font_access.rs`.
    #[test]
    fn get_display_media_requires_transient_activation() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        rt.eval("navigator.userActivation = { isActive: false };").unwrap();
        assert_eq!(
            settle(&rt, "navigator.mediaDevices.getDisplayMedia({video:true})"),
            "rejected|InvalidStateError|getDisplayMedia() requires transient activation."
        );
    }

    /// BUG-666 — §4.1 step 3: an explicit falsy `video` constraint must fail with
    /// `TypeError`. Confirmed against the vendored
    /// `tests/wpt/screen-capture/getdisplaymedia.https.html` (`{video: false}` case).
    #[test]
    fn get_display_media_rejects_explicit_false_video() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        rt.eval("navigator.userActivation = { isActive: true };").unwrap();
        assert_eq!(
            settle(&rt, "navigator.mediaDevices.getDisplayMedia({video:false})"),
            "rejected|TypeError|getDisplayMedia() requires a truthy video constraint."
        );
    }

    /// BUG-666 — absent/undefined `video` must default to `true`, not reject.
    /// Per the same vendored test, `{}` / `undefined` / `{audio:false}` must all
    /// succeed with video; here there is no capture provider installed, so the
    /// call still rejects, but it must reach the provider-missing branch
    /// (`NotAllowedError`), never `TypeError`.
    #[test]
    fn get_display_media_defaults_video_when_unspecified() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        rt.eval("navigator.userActivation = { isActive: true };").unwrap();
        for expr in [
            "navigator.mediaDevices.getDisplayMedia({})",
            "navigator.mediaDevices.getDisplayMedia()",
            "navigator.mediaDevices.getDisplayMedia({audio:false})",
        ] {
            assert_eq!(
                settle(&rt, expr),
                "rejected|NotAllowedError|Screen capture is not available"
            );
        }
    }

    #[test]
    fn enumerate_devices_is_function() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof navigator.mediaDevices.enumerateDevices"), "function");
    }

    #[test]
    fn enumerate_devices_returns_promise() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var p = navigator.mediaDevices.enumerateDevices(); \
               return typeof p === 'object' && typeof p.then === 'function'; \
             })()",
        ));
    }

    #[test]
    fn get_supported_constraints_returns_object() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof navigator.mediaDevices.getSupportedConstraints()"), "object");
    }

    #[test]
    fn get_supported_constraints_has_common_keys() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(&rt, "navigator.mediaDevices.getSupportedConstraints().width === true"));
        assert!(b(&rt, "navigator.mediaDevices.getSupportedConstraints().frameRate === true"));
    }

    #[test]
    fn media_stream_is_class() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof window.MediaStream"), "function");
    }

    #[test]
    fn media_stream_instance_has_id_and_active() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var s = new MediaStream(); \
               return typeof s.id === 'string' && s.active === false; \
             })()",
        ));
    }

    #[test]
    fn media_stream_get_tracks_empty() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        match rt.eval("(new MediaStream()).getTracks().length").unwrap() {
            JsValue::Number(n) => assert_eq!(n, 0.0),
            other => panic!("expected number, got {other:?}"),
        }
    }

    #[test]
    fn media_stream_add_remove_track() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var s = new MediaStream(); \
               var t = new MediaStreamTrack('video', 'cam'); \
               s.addTrack(t); \
               if (s.getTracks().length !== 1) return false; \
               if (!s.active) return false; \
               s.removeTrack(t); \
               return s.getTracks().length === 0 && !s.active; \
             })()",
        ));
    }

    #[test]
    fn media_stream_clone_is_independent() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var s = new MediaStream([new MediaStreamTrack('audio','mic')]); \
               var c = s.clone(); \
               return c.id !== s.id && c.getTracks().length === 1; \
             })()",
        ));
    }

    #[test]
    fn media_stream_track_is_class() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof window.MediaStreamTrack"), "function");
    }

    #[test]
    fn media_stream_track_properties() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var t = new MediaStreamTrack('video', 'camera'); \
               return t.kind === 'video' \
                   && t.label === 'camera' \
                   && typeof t.id === 'string' \
                   && t.enabled === true \
                   && t.muted === false \
                   && t.readyState === 'ended'; \
             })()",
        ));
    }

    #[test]
    fn media_stream_track_clone() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var t = new MediaStreamTrack('audio', 'mic'); \
               var c = t.clone(); \
               return c.kind === 'audio' && c.id !== t.id; \
             })()",
        ));
    }

    #[test]
    fn media_device_info_is_class() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert_eq!(s(&rt, "typeof window.MediaDeviceInfo"), "function");
    }

    #[test]
    fn media_device_info_to_json() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var d = new MediaDeviceInfo('id1','g1','audioinput','Mic'); \
               var j = d.toJSON(); \
               return j.deviceId === 'id1' && j.kind === 'audioinput' && j.label === 'Mic'; \
             })()",
        ));
    }

    #[test]
    fn input_device_info_is_subclass() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var d = new InputDeviceInfo('id2','g2','videoinput','Cam'); \
               return d instanceof MediaDeviceInfo \
                   && typeof d.getCapabilities === 'function'; \
             })()",
        ));
    }

    #[test]
    fn on_device_change_setter() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(b(
            &rt,
            "(function() { \
               var called = false; \
               navigator.mediaDevices.ondevicechange = function() { called = true; }; \
               return typeof navigator.mediaDevices.ondevicechange === 'function'; \
             })()",
        ));
    }

    #[test]
    fn add_remove_event_listener() {
        let rt = V8JsRuntime::new().unwrap();
        install_prereqs(&rt);
        install_media_devices_bindings_v8(&rt).unwrap();
        assert!(
            b(
                &rt,
                "(function() { \
                   var count = 0; \
                   var fn = function() { count++; }; \
                   navigator.mediaDevices.addEventListener('devicechange', fn); \
                   navigator.mediaDevices.removeEventListener('devicechange', fn); \
                   navigator.mediaDevices.dispatchEvent({type:'devicechange'}); \
                   return count === 0; \
                 })()",
            ),
            "listener should have been removed"
        );
    }
}
