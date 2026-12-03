//! MediaRecorder API stub (W3C MediaStream Recording L2).
//!
//! Phase 0: state machine (inactive/recording/paused), `mimeType` reflection,
//! events `onstart`/`onstop`/`onpause`/`onresume`/`onerror`/`ondataavailable`,
//! `BlobEvent` class. No encoder exists, so `SUPPORTED_TYPES` is empty:
//! `MediaRecorder.isTypeSupported()` → false and `new MediaRecorder()` throws
//! `NotSupportedError` instead of recording empty Blobs (BUG-1621).

/// V8 port of the former rquickjs `init_media_stream_recording` (Ph3 V8
/// migration S12b-G4, rquickjs side removed in the same batch): identical JS
/// shim, evaluated via [`lumen_core::ext::JsRuntime::eval`] instead of
/// `rquickjs::Ctx::eval`.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_media_stream_recording_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
) -> lumen_core::JsResult<()> {
    use lumen_core::ext::JsRuntime as _;
    rt.eval(MEDIA_STREAM_RECORDING_SHIM)?;
    Ok(())
}

/// JavaScript shim implementing W3C MediaStream Recording L2 (Phase 0).
#[cfg(feature = "v8-backend")]
const MEDIA_STREAM_RECORDING_SHIM: &str = r#"(function() {
  'use strict';

  // ── BlobEvent ──────────────────────────────────────────────────────────────
  // W3C MediaStream Recording §4.2. IDL:
  //   constructor(DOMString type, BlobEventInit eventInitDict);
  //   dictionary BlobEventInit : EventInit {
  //     required Blob data; DOMHighResTimeStamp timecode; };
  // A required dictionary argument and a required member both throw
  // TypeError when absent (WebIDL §3.2.2 / §3.10.23) — the shim used to
  // substitute an empty Blob and 0 instead (BUG-634).
  function BlobEvent(type, init) {
    if (!new.target) {
      throw new TypeError("Failed to construct 'BlobEvent': Please use the 'new' operator.");
    }
    if (arguments.length < 2) {
      throw new TypeError("Failed to construct 'BlobEvent': 2 arguments required, but only " +
        arguments.length + ' present.');
    }
    // WebIDL dictionary conversion: only undefined/null/object are accepted,
    // and undefined/null become an empty dictionary — which then fails on
    // the required `data` member below.
    if (init !== undefined && init !== null && typeof init !== 'object' && typeof init !== 'function') {
      throw new TypeError("Failed to construct 'BlobEvent': parameter 2 is not of type 'BlobEventInit'.");
    }
    var dict = init || {};
    var data = dict.data;
    if (data === undefined) {
      throw new TypeError("Failed to construct 'BlobEvent': required member data is undefined.");
    }
    if (!(typeof Blob === 'function' && data instanceof Blob)) {
      throw new TypeError("Failed to construct 'BlobEvent': member data is not of type 'Blob'.");
    }
    // DOMHighResTimeStamp is a restricted `double`: non-finite input throws.
    // An absent member has no IDL default, and the attribute reports NaN.
    var timecode = NaN;
    if (dict.timecode !== undefined) {
      timecode = Number(dict.timecode);
      if (!isFinite(timecode)) {
        throw new TypeError("Failed to construct 'BlobEvent': member timecode is not a finite floating-point value.");
      }
    }
    if (typeof Event === 'function') {
      Event.call(this, type, dict);
    }
    this.type = String(type);
    this.bubbles = !!dict.bubbles;
    this.cancelable = !!dict.cancelable;
    this.data = data;
    this.timecode = timecode;
  }
  if (typeof Event === 'function') {
    BlobEvent.prototype = Object.create(Event.prototype);
  }
  BlobEvent.prototype.constructor = BlobEvent;

  // ── MediaRecorder ──────────────────────────────────────────────────────────
  // Container/codec types an encoder can produce. Empty: Lumen has none.
  var SUPPORTED_TYPES = [];
  function isTypeSupported(mimeType) {
    var t = String(mimeType).toLowerCase().replace(/\s+/g, '');
    return SUPPORTED_TYPES.some(function(s) { return s === t; });
  }

  // W3C MediaStream Recording §4.1
  function MediaRecorder(stream, options) {
    if (!stream) {
      throw new TypeError('MediaRecorder: stream argument is required');
    }
    options = options || {};

    // §4.1 constructor steps: an unsupported mimeType — and, for an empty
    // one, the absence of any default container/codec — throws
    // NotSupportedError. Lumen has no encoder, so a recorder that could only
    // emit empty Blobs is never constructed (BUG-1621).
    var requested = (typeof options.mimeType === 'string') ? options.mimeType : '';
    if (requested === '' ? SUPPORTED_TYPES.length === 0 : !isTypeSupported(requested)) {
      throw new DOMException(
        requested === ''
          ? "Failed to construct 'MediaRecorder': No supported MIME type is available."
          : "Failed to construct 'MediaRecorder': The MIME type '" + requested + "' is not supported.",
        'NotSupportedError');
    }

    // §4.1.1 mimeType
    this.mimeType = requested !== '' ? requested : SUPPORTED_TYPES[0];

    // §4.1.2 state — inactive | recording | paused
    this.state = 'inactive';

    this.stream = stream;
    this._timeslice = undefined;
    this._chunks = [];

    // Event handler attributes
    this.ondataavailable = null;
    this.onerror = null;
    this.onpause = null;
    this.onresume = null;
    this.onstart = null;
    this.onstop = null;

    this._listeners = {};
  }

  // addEventListener / removeEventListener / dispatchEvent (minimal)
  MediaRecorder.prototype.addEventListener = function(type, listener) {
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(listener);
  };
  MediaRecorder.prototype.removeEventListener = function(type, listener) {
    if (!this._listeners[type]) return;
    this._listeners[type] = this._listeners[type].filter(function(l) { return l !== listener; });
  };
  MediaRecorder.prototype._dispatch = function(evt) {
    var type = evt.type;
    var handler = this['on' + type];
    if (typeof handler === 'function') { try { handler.call(this, evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } }
    var listeners = this._listeners[type];
    if (listeners) {
      listeners.forEach(function(l) { try { l(evt); } catch (e) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(e); } });
    }
  };

  // §4.1.4 start(timeslice?)
  MediaRecorder.prototype.start = function(timeslice) {
    if (this.state !== 'inactive') {
      throw new DOMException('MediaRecorder.start: already active', 'InvalidStateError');
    }
    this.state = 'recording';
    this._timeslice = (typeof timeslice === 'number') ? timeslice : undefined;
    this._chunks = [];
    var evt = { type: 'start', target: this };
    this._dispatch(evt);
  };

  // §4.1.5 stop()
  MediaRecorder.prototype.stop = function() {
    if (this.state === 'inactive') {
      throw new DOMException('MediaRecorder.stop: not recording', 'InvalidStateError');
    }
    this.state = 'inactive';
    // Fire ondataavailable with an empty Blob (Phase 0: no real audio/video data)
    var blob = new Blob(this._chunks, { type: this.mimeType || 'application/octet-stream' });
    var dataEvt = new BlobEvent('dataavailable', { data: blob, timecode: Date.now() });
    this._dispatch(dataEvt);
    this._chunks = [];
    var stopEvt = { type: 'stop', target: this };
    this._dispatch(stopEvt);
  };

  // §4.1.6 pause()
  MediaRecorder.prototype.pause = function() {
    if (this.state !== 'recording') {
      throw new DOMException('MediaRecorder.pause: not recording', 'InvalidStateError');
    }
    this.state = 'paused';
    var evt = { type: 'pause', target: this };
    this._dispatch(evt);
  };

  // §4.1.7 resume()
  MediaRecorder.prototype.resume = function() {
    if (this.state !== 'paused') {
      throw new DOMException('MediaRecorder.resume: not paused', 'InvalidStateError');
    }
    this.state = 'recording';
    var evt = { type: 'resume', target: this };
    this._dispatch(evt);
  };

  // §4.1.8 requestData() — flush collected data as ondataavailable
  MediaRecorder.prototype.requestData = function() {
    if (this.state === 'inactive') {
      throw new DOMException('MediaRecorder.requestData: inactive', 'InvalidStateError');
    }
    var blob = new Blob(this._chunks, { type: this.mimeType || 'application/octet-stream' });
    this._chunks = [];
    var dataEvt = new BlobEvent('dataavailable', { data: blob, timecode: Date.now() });
    this._dispatch(dataEvt);
  };

  // §4.1.3 static isTypeSupported(mimeType): true only for a type listed in
  // SUPPORTED_TYPES (no encoder exists yet, so the list is empty).
  MediaRecorder.isTypeSupported = function(mimeType) {
    return isTypeSupported(mimeType);
  };

  // Export to global scope
  globalThis.BlobEvent = BlobEvent;
  globalThis.MediaRecorder = MediaRecorder;
})();"#;

#[cfg(all(test, feature = "v8-backend"))]
mod tests {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает
    // только тело `#[test]` (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::v8_runtime::V8JsRuntime;
    use lumen_core::ext::JsRuntime as _;
    use lumen_core::JsValue;

    /// Среда без кодировщиков — как в реальном браузере сейчас.
    fn with_media_recorder(f: impl FnOnce(&V8JsRuntime)) {
        with_media_recorder_types("[]", f);
    }

    /// Среда с подставным кодировщиком `video/webm`: машина состояний
    /// недостижима иначе, пока настоящих кодировщиков нет.
    fn with_fake_encoder(f: impl FnOnce(&V8JsRuntime)) {
        with_media_recorder_types("['video/webm']", f);
    }

    fn with_media_recorder_types(types: &str, f: impl FnOnce(&V8JsRuntime)) {
        let rt = V8JsRuntime::new().unwrap();
        rt.eval(
            "globalThis.Blob = function(parts, opts) { \
               this.parts = parts || []; \
               this.type = (opts && opts.type) || ''; \
               this.size = 0; \
             }; \
             globalThis.DOMException = function(msg, name) { \
               this.message = msg; this.name = name; \
             }; \
             globalThis.Date = { now: function() { return 0; } };",
        )
        .unwrap();
        let shim = MEDIA_STREAM_RECORDING_SHIM.replace(
            "var SUPPORTED_TYPES = [];",
            &format!("var SUPPORTED_TYPES = {types};"),
        );
        rt.eval(&shim).unwrap();
        f(&rt);
    }

    #[test]
    fn media_recorder_class_exists() {
        with_media_recorder(|rt| {
            let res = rt
                .eval("typeof MediaRecorder === 'function' ? 'yes' : 'no'")
                .unwrap();
            assert_eq!(res, JsValue::String("yes".to_string()));
        });
    }

    #[test]
    fn blob_event_class_exists() {
        with_media_recorder(|rt| {
            let res = rt
                .eval("typeof BlobEvent === 'function' ? 'yes' : 'no'")
                .unwrap();
            assert_eq!(res, JsValue::String("yes".to_string()));
        });
    }

    /// BUG-634: mirrors `mediacapture-record/BlobEvent-constructor.html` —
    /// the init dictionary and its `data` member are required, `timecode`
    /// defaults to NaN.
    #[test]
    fn blob_event_constructor_validates_init() {
        with_media_recorder(|rt| {
            let res = rt
                .eval(
                    "function throwsType(f) { try { f(); return false; } \
                       catch (e) { return e instanceof TypeError; } } \
                     var b = new Blob([]); \
                     [ BlobEvent.length === 2, \
                       throwsType(function() { new BlobEvent('t'); }), \
                       throwsType(function() { new BlobEvent('t', null); }), \
                       throwsType(function() { new BlobEvent('t', undefined); }), \
                       throwsType(function() { new BlobEvent('t', {}); }), \
                       throwsType(function() { new BlobEvent('t', {data: null}); }), \
                       throwsType(function() { new BlobEvent('t', {data: undefined}); }), \
                       throwsType(function() { new BlobEvent('t', {data: {}}); }), \
                       throwsType(function() { new BlobEvent('t', {data: b, timecode: NaN}); }), \
                       throwsType(function() { BlobEvent('t', {data: b}); }), \
                       new BlobEvent('t', {data: b}).data === b, \
                       new BlobEvent('t', {data: b}).type === 't', \
                       Number.isNaN(new BlobEvent('t', {data: b}).timecode), \
                       new BlobEvent('t', {data: b, timecode: 42.5}).timecode === 42.5 \
                     ].join(',')",
                )
                .unwrap();
            assert_eq!(
                res,
                JsValue::String(
                    "true,true,true,true,true,true,true,true,true,true,true,true,true,true"
                        .to_string()
                )
            );
        });
    }

    #[test]
    fn is_type_supported_returns_false_without_encoder() {
        with_media_recorder(|rt| {
            let res = rt
                .eval("MediaRecorder.isTypeSupported('video/webm')")
                .unwrap();
            assert_eq!(res, JsValue::Bool(false));
        });
    }

    #[test]
    fn initial_state_is_inactive() {
        with_fake_encoder(|rt| {
            let res = rt.eval("var r = new MediaRecorder({}); r.state").unwrap();
            assert_eq!(res, JsValue::String("inactive".to_string()));
        });
    }

    #[test]
    fn start_changes_state_to_recording() {
        with_fake_encoder(|rt| {
            let res = rt
                .eval("var r = new MediaRecorder({}); r.start(); r.state")
                .unwrap();
            assert_eq!(res, JsValue::String("recording".to_string()));
        });
    }

    #[test]
    fn stop_fires_dataavailable_and_stop_events() {
        with_fake_encoder(|rt| {
            let res = rt
                .eval(
                    "var r = new MediaRecorder({}); \
                     var got = []; \
                     r.ondataavailable = function(e) { got.push('data:' + (e.data instanceof Blob ? 'blob' : 'bad')); }; \
                     r.onstop = function() { got.push('stop'); }; \
                     r.start(); r.stop(); got.join(',');",
                )
                .unwrap();
            assert_eq!(res, JsValue::String("data:blob,stop".to_string()));
        });
    }

    #[test]
    fn pause_and_resume_state_transitions() {
        with_fake_encoder(|rt| {
            let res = rt
                .eval(
                    "var r = new MediaRecorder({}); \
                     r.start(); \
                     r.pause(); \
                     var s1 = r.state; \
                     r.resume(); \
                     var s2 = r.state; \
                     s1 + ',' + s2",
                )
                .unwrap();
            assert_eq!(res, JsValue::String("paused,recording".to_string()));
        });
    }

    #[test]
    fn mime_type_reflected_from_options() {
        with_fake_encoder(|rt| {
            let res = rt
                .eval("var r = new MediaRecorder({}, {mimeType: 'video/webm'}); r.mimeType")
                .unwrap();
            assert_eq!(res, JsValue::String("video/webm".to_string()));
        });
    }

    /// BUG-1621: без кодировщика конструктор не создаёт «записывающий»
    /// объект, который отдаст пустой Blob, — NotSupportedError для любого
    /// mimeType, в том числе пустого.
    #[test]
    fn constructor_throws_not_supported_without_encoder() {
        with_media_recorder(|rt| {
            let res = rt
                .eval(
                    "function nameOf(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }                      [ nameOf(function() { new MediaRecorder({}); }),                        nameOf(function() { new MediaRecorder({}, {mimeType: 'video/webm'}); }),                        nameOf(function() { new MediaRecorder({}, {mimeType: 'audio/ogg;codecs=opus'}); }),                        MediaRecorder.isTypeSupported('audio/webm')                      ].join(',')",
                )
                .unwrap();
            assert_eq!(
                res,
                JsValue::String(
                    "NotSupportedError,NotSupportedError,NotSupportedError,false".to_string()
                )
            );
        });
    }

    /// С кодировщиком: неподдержанный тип отклоняется, поддержанный
    /// принимается, пустой берёт тип по умолчанию.
    #[test]
    fn constructor_checks_mime_type_against_encoders() {
        with_fake_encoder(|rt| {
            let res = rt
                .eval(
                    "function nameOf(f) { try { f(); return 'ok'; } catch (e) { return e.name; } }                      [ nameOf(function() { new MediaRecorder({}, {mimeType: 'audio/ogg'}); }),                        nameOf(function() { new MediaRecorder({}, {mimeType: 'Video/WebM'}); }),                        new MediaRecorder({}).mimeType,                        MediaRecorder.isTypeSupported('video/webm'),                        MediaRecorder.isTypeSupported('audio/ogg')                      ].join(',')",
                )
                .unwrap();
            assert_eq!(
                res,
                JsValue::String("NotSupportedError,ok,video/webm,true,false".to_string())
            );
        });
    }
}
