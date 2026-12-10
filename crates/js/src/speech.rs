//! Web Speech API (W3C Web Speech API §3–4).
//!
//! Implements:
//! - `window.speechSynthesis` — `SpeechSynthesis` object with `speak/cancel/pause/resume/getVoices`.
//! - `SpeechSynthesisUtterance` — text + properties + events (`start/end/error/pause/resume`).
//! - `SpeechSynthesisVoice` — one synthetic voice "Lumen Voice" (en-US, localService=true).
//! - `SpeechSynthesisEvent` / `SpeechSynthesisErrorEvent` — constructible `Event` subclasses;
//!   every event an utterance delivers is an instance of one of them (BUG-680).
//! - `SpeechRecognition` / `webkitSpeechRecognition` are deliberately **not** exposed
//!   (COMPAT-API-01-DEVICE): there is no recognition backend, and a page that sees the
//!   constructor shows a microphone button that can only fail with `service-not-allowed`.
//!
//! Platform TTS backend (synthesis only):
//! - **Windows 10+**: `System.Speech.Synthesis.SpeechSynthesizer` via PowerShell (SAPI 5).
//!   Text and language are passed through env-vars to avoid shell-injection; the SAPI voice is
//!   picked for the utterance's `lang` when one is installed.
//! - **Linux**: `espeak -v <lang>`, fallback to `spd-say`. If neither is installed, silently no-ops.
//! - **macOS**: `say` (built-in system command).
//! - **Other**: silent no-op.
//!
//! One platform process speaks at a time: `speak()` replaces the previous utterance, `cancel()`
//! kills the process, `pause()` kills it and `resume()` speaks what is left — so read-aloud can be
//! interrupted for real, not only in the JS state. The process is spawned (not waited on) on the
//! JS thread, and the JS event loop continues immediately. Events (`start`, `end`, `pause`,
//! `resume`) fire with estimated timing based on text length / utterance rate.

use std::process::Child;
use std::sync::Mutex;

/// The platform TTS process that is speaking right now, if any. One at a time: a new utterance
/// kills the previous one, `cancel()` kills it, and `pause()` kills it so `resume()` can speak the
/// remainder — that is what makes read-aloud interruptible.
#[cfg(feature = "v8-backend")]
static SPEECH_PROCESS: Mutex<Option<Child>> = Mutex::new(None);

#[cfg(feature = "v8-backend")]
fn speech_slot() -> std::sync::MutexGuard<'static, Option<Child>> {
    SPEECH_PROCESS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stop the platform TTS process, if one is speaking. The JS side calls this for
/// `speechSynthesis.cancel()` and (via the shim) `pause()`.
#[cfg(feature = "v8-backend")]
pub(crate) fn cancel_speech() {
    if let Some(mut child) = speech_slot().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// Speak `text` in `lang` (BCP-47, may be empty) — a new utterance replaces whatever was speaking.
///
/// The process is spawned on the JS thread (spawn, not `status`), so the page never waits for the
/// speech itself; the handle is parked for [`cancel_speech`].
#[cfg(feature = "v8-backend")]
fn platform_speak(text: String, lang: String) {
    cancel_speech();
    if let Some(child) = spawn_speaker(&text, &lang) {
        *speech_slot() = Some(child);
    }
}

#[cfg(all(feature = "v8-backend", target_os = "windows"))]
fn spawn_speaker(text: &str, lang: &str) -> Option<Child> {
    // Text and language go through env-vars to avoid any PowerShell quoting/injection issues;
    // `SelectVoiceByHints` picks an installed SAPI voice for the culture when there is one and is
    // a no-op (the default voice) otherwise.
    std::process::Command::new("powershell")
        .env("LUMEN_TTS_TEXT", text)
        .env("LUMEN_TTS_LANG", lang)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            "Add-Type -AssemblyName System.Speech; \
             $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
             try { \
               $c = [System.Globalization.CultureInfo]::GetCultureInfo($env:LUMEN_TTS_LANG); \
               $s.SelectVoiceByHints([System.Speech.Synthesis.VoiceGender]::NotSet, \
                 [System.Speech.Synthesis.VoiceAge]::NotSet, 0, $c) \
             } catch {} ; \
             $s.Speak($env:LUMEN_TTS_TEXT)",
        ])
        .spawn()
        .ok()
}

#[cfg(all(feature = "v8-backend", target_os = "linux"))]
fn spawn_speaker(text: &str, lang: &str) -> Option<Child> {
    // Try espeak first (it takes the language); fall back to spd-say, which keeps its own voice.
    let mut cmd = std::process::Command::new("espeak");
    if !lang.is_empty() {
        cmd.args(["-v", lang]);
    }
    if let Ok(child) = cmd.arg(text).spawn() {
        return Some(child);
    }
    std::process::Command::new("spd-say").arg(text).spawn().ok()
}

#[cfg(all(feature = "v8-backend", target_os = "macos"))]
fn spawn_speaker(text: &str, _lang: &str) -> Option<Child> {
    // `say` wants a voice name, not a language tag — it keeps its default voice.
    std::process::Command::new("say").arg(text).spawn().ok()
}

#[cfg(all(feature = "v8-backend", not(any(target_os = "windows", target_os = "linux", target_os = "macos"))))]
fn spawn_speaker(_text: &str, _lang: &str) -> Option<Child> {
    None
}

/// V8 port of the former rquickjs `install_speech_bindings` (Ph3 V8 migration S5-S7
/// batch 2, rquickjs side removed in S12b-B5): the native goes through the compat
/// layer, the JS shim evaluates unchanged.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_speech_bindings_v8(
    rt: &crate::v8_runtime::V8JsRuntime,
) -> lumen_core::JsResult<()> {
    use crate::v8_compat::{into_v8_fn0, into_v8_fn2};
    use lumen_core::ext::JsRuntime as _;

    let native = into_v8_fn2(move |text: String, lang: String| {
        platform_speak(text, lang);
    });
    rt.register_native("_lumen_speech_speak", native)?;
    rt.register_native("_lumen_speech_cancel", into_v8_fn0(cancel_speech))?;
    rt.eval(SPEECH_SHIM)?;
    Ok(())
}

/// JavaScript shim: Web Speech API (W3C Web Speech §3–4).
#[cfg(feature = "v8-backend")]
const SPEECH_SHIM: &str = r#"(function() {
'use strict';

// ── SpeechSynthesisVoice ──────────────────────────────────────────────────────
function SpeechSynthesisVoice(name, lang, localService) {
    // Chrome's voiceURI is the voice name itself, not a URN.
    this.voiceURI     = name;
    this.name         = name;
    this.lang         = lang;
    this.localService = !!localService;
    this.default      = false;
}

// Chrome-on-Windows voice set: local SAPI voices (localService=true) plus the
// remote Google network voices (localService=false). A single synthetic
// "Lumen Voice" was both self-identifying and unlike any real Chrome output.
var _voices = [
    new SpeechSynthesisVoice('Microsoft David - English (United States)', 'en-US', true),
    new SpeechSynthesisVoice('Microsoft Zira - English (United States)', 'en-US', true),
    new SpeechSynthesisVoice('Microsoft Mark - English (United States)', 'en-US', true),
    new SpeechSynthesisVoice('Google US English', 'en-US', false),
    new SpeechSynthesisVoice('Google UK English Female', 'en-GB', false),
    new SpeechSynthesisVoice('Google UK English Male', 'en-GB', false),
    new SpeechSynthesisVoice('Google Deutsch', 'de-DE', false),
    new SpeechSynthesisVoice('Google español', 'es-ES', false),
    new SpeechSynthesisVoice('Google français', 'fr-FR', false),
    new SpeechSynthesisVoice('Google italiano', 'it-IT', false),
    new SpeechSynthesisVoice('Google ', 'ja-JP', false),
    new SpeechSynthesisVoice('Google 한국의', 'ko-KR', false),
    new SpeechSynthesisVoice('Google Nederlands', 'nl-NL', false),
    new SpeechSynthesisVoice('Google polski', 'pl-PL', false),
    new SpeechSynthesisVoice('Google português do Brasil', 'pt-BR', false),
    new SpeechSynthesisVoice('Google русский', 'ru-RU', false),
    new SpeechSynthesisVoice('Google （）', 'zh-TW', false),
    new SpeechSynthesisVoice('Google （）', 'zh-CN', false),
];
_voices[0].default = true;

// ── SpeechSynthesisUtterance ──────────────────────────────────────────────────
function SpeechSynthesisUtterance(text) {
    this.text    = (text !== undefined) ? String(text) : '';
    this.lang    = '';
    this.voice   = null;
    this.volume  = 1;
    this.rate    = 1;
    this.pitch   = 1;
    this.onstart    = null;
    this.onend      = null;
    this.onerror    = null;
    this.onpause    = null;
    this.onresume   = null;
    this.onmark     = null;
    this.onboundary = null;
    this._listeners = {};
}

SpeechSynthesisUtterance.prototype.addEventListener = function(type, fn) {
    if (!this._listeners[type]) this._listeners[type] = [];
    this._listeners[type].push(fn);
};
SpeechSynthesisUtterance.prototype.removeEventListener = function(type, fn) {
    if (!this._listeners[type]) return;
    this._listeners[type] = this._listeners[type].filter(function(f) { return f !== fn; });
};
SpeechSynthesisUtterance.prototype._fire = function(type, extra) {
    // BUG-680: a delivered event is a real SpeechSynthesis(Error)Event, not a
    // plain literal, so `instanceof` and the Event methods work on it.
    var init = { utterance: this };
    if (extra) {
        for (var k in extra) init[k] = extra[k];
    }
    var ev;
    if (type === 'error') {
        if (init.error === undefined) init.error = 'synthesis-failed';
        ev = new SpeechSynthesisErrorEvent(type, init);
    } else {
        ev = new SpeechSynthesisEvent(type, init);
    }
    ev.isTrusted     = true;
    ev.target        = this;
    ev.currentTarget = this;
    ev.eventPhase    = 2;
    var handler = this['on' + type];
    if (typeof handler === 'function') { try { handler.call(this, ev); } catch (_) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(_); } }
    var ls = this._listeners[type];
    if (ls) ls.forEach(function(f) { try { f(ev); } catch (_) { if (typeof _lumen_report_exception === 'function') _lumen_report_exception(_); } });
    ev.currentTarget = null;
    ev.eventPhase    = 0;
};

// ── SpeechSynthesisEvent / SpeechSynthesisErrorEvent (Web Speech API §4.2.6–4.2.7) ──
// Both dictionaries have required members, so a missing `utterance` (and, for
// the error event, a missing or non-enum `error`) is a WebIDL TypeError.
var _SYNTH_ERROR_CODES = ['canceled', 'interrupted', 'audio-busy', 'audio-hardware',
    'network', 'synthesis-unavailable', 'synthesis-failed', 'language-unavailable',
    'voice-unavailable', 'text-too-long', 'invalid-argument', 'not-allowed'];

function _synthEventInit(ctor, args) {
    if (args.length < 2) {
        throw new TypeError("Failed to construct '" + ctor + "': 2 arguments required, but only " + args.length + ' present.');
    }
    var init = args[1];
    if (init === undefined || init === null) init = {};
    if (typeof init !== 'object' && typeof init !== 'function') {
        throw new TypeError("Failed to construct '" + ctor + "': The provided value is not of type '" + ctor + "Init'.");
    }
    if (!(init.utterance instanceof SpeechSynthesisUtterance)) {
        throw new TypeError("Failed to construct '" + ctor + "': required member utterance is " +
            (init.utterance === undefined ? 'undefined' : "not of type 'SpeechSynthesisUtterance'") + '.');
    }
    var elapsed = init.elapsedTime === undefined ? 0 : Math.fround(Number(init.elapsedTime));
    if (!isFinite(elapsed)) {
        throw new TypeError("Failed to construct '" + ctor + "': The provided float value is non-finite.");
    }
    return {
        utterance:   init.utterance,
        charIndex:   init.charIndex  === undefined ? 0 : Number(init.charIndex)  >>> 0,
        charLength:  init.charLength === undefined ? 0 : Number(init.charLength) >>> 0,
        elapsedTime: elapsed,
        name:        init.name === undefined ? '' : String(init.name),
        raw:         init
    };
}

class SpeechSynthesisEvent extends Event {
    constructor(type, eventInitDict) {
        var d = _synthEventInit(new.target.name, arguments);
        super(type, d.raw);
        Object.defineProperty(this, '_ss', { value: d });
    }
    get utterance()   { return this._ss.utterance; }
    get charIndex()   { return this._ss.charIndex; }
    get charLength()  { return this._ss.charLength; }
    get elapsedTime() { return this._ss.elapsedTime; }
    get name()        { return this._ss.name; }
}

class SpeechSynthesisErrorEvent extends SpeechSynthesisEvent {
    constructor(type, eventInitDict) {
        super(type, eventInitDict);
        var err = this._ss.raw.error;
        if (err === undefined) {
            throw new TypeError("Failed to construct 'SpeechSynthesisErrorEvent': required member error is undefined.");
        }
        err = String(err);
        if (_SYNTH_ERROR_CODES.indexOf(err) < 0) {
            throw new TypeError("Failed to construct 'SpeechSynthesisErrorEvent': The provided value '" + err +
                "' is not a valid enum value of type SpeechSynthesisErrorCode.");
        }
        Object.defineProperty(this, '_ssError', { value: err });
    }
    get error() { return this._ssError; }
}

// ── SpeechSynthesis (singleton) ───────────────────────────────────────────────
var _queue    = [];
var _speaking = false;
var _paused   = false;
var _cur      = null;   // the utterance being spoken now
var _timer    = null;   // estimated end-of-utterance timer
var _estMs    = 0;      // estimate for the current stretch of _cur
var _from     = 0;      // chars of _cur already spoken
var _startedAt = 0;

function _rate(utt) {
    return (typeof utt.rate === 'number' && utt.rate > 0) ? utt.rate : 1;
}

// ~14 characters/second at rate=1 is a rough SAPI/espeak average.
function _estimate(chars, rate) {
    return Math.max(50, Math.round(chars / 14 / rate * 1000));
}

function _clearTimer() {
    if (_timer !== null) { clearTimeout(_timer); _timer = null; }
}

function _schedule(ms, utt) {
    _clearTimer();
    _timer = setTimeout(function() {
        _timer = null;
        if (_queue.length > 0 && _queue[0] === utt) _queue.shift();
        utt._fire('end');
        _processNext();
    }, ms);
}

function _nativeSpeak(text, lang) {
    if (typeof _lumen_speech_speak === 'function') {
        try { _lumen_speech_speak(text, lang || ''); } catch (_) {}
    }
}

// Kills the platform TTS process — this is what makes the audio actually stop.
function _nativeCancel() {
    if (typeof _lumen_speech_cancel === 'function') {
        try { _lumen_speech_cancel(); } catch (_) {}
    }
}

function _processNext() {
    if (_queue.length === 0) { _speaking = false; _cur = null; return; }
    if (_paused) return;
    _speaking = true;
    var utt  = _queue[0];
    var rate = _rate(utt);
    _cur       = utt;
    _from      = 0;
    _estMs     = _estimate(utt.text.length, rate);
    _startedAt = Date.now();

    // Fire start event synchronously so event-order matches browser behaviour.
    utt._fire('start');

    // One platform process speaks at a time; a new utterance replaces the previous one.
    _nativeSpeak(utt.text, utt.lang);
    _schedule(_estMs, utt);
}

var speechSynthesis = {
    get pending()  { return _queue.length > 1 || (_queue.length === 1 && _speaking); },
    get speaking() { return _speaking; },
    get paused()   { return _paused; },

    speak: function(utt) {
        if (!(utt instanceof SpeechSynthesisUtterance)) return;
        _queue.push(utt);
        if (!_speaking) _processNext();
    },

    cancel: function() {
        _queue    = [];
        _speaking = false;
        _paused   = false;
        _cur      = null;
        _clearTimer();
        _nativeCancel();
    },

    pause: function() {
        if (!_speaking || _paused || !_cur) return;
        _paused = true;
        var utt = _cur;
        // Pause really stops the audio: the process is killed, and resume speaks the rest.
        // The character position reached is estimated from the elapsed time.
        var elapsed = Date.now() - _startedAt;
        var frac = (_estMs > 0) ? Math.min(1, Math.max(0, elapsed / _estMs)) : 1;
        _from  = Math.min(utt.text.length, _from + Math.round((utt.text.length - _from) * frac));
        _estMs = _estimate(utt.text.length - _from, _rate(utt));
        _clearTimer();
        _nativeCancel();
        utt._fire('pause');
    },

    resume: function() {
        if (!_paused) return;
        _paused = false;
        var utt = _cur;
        if (!utt) return;
        _startedAt = Date.now();
        _nativeSpeak(utt.text.slice(_from), utt.lang);
        _schedule(_estMs, utt);
        utt._fire('resume');
    },

    getVoices: function() { return _voices.slice(); },

    onvoiceschanged: null,

    addEventListener: function(type, fn) {
        if (type === 'voiceschanged') {
            var prev = this.onvoiceschanged;
            this.onvoiceschanged = prev ? function(e) { prev(e); fn(e); } : fn;
        }
    },
    removeEventListener: function() {}
};

// Fire voiceschanged once after the current microtask drains so that
// code calling getVoices() in the handler sees the populated list.
if (typeof setTimeout === 'function') {
    setTimeout(function() {
        if (typeof speechSynthesis.onvoiceschanged === 'function') {
            speechSynthesis.onvoiceschanged({ type: 'voiceschanged' });
        }
    }, 0);
}

// ── Export to globals ─────────────────────────────────────────────────────────
// In Lumen's QuickJS environment `window` is a plain JS object defined by
// the DOM shim (`var window = { ... }` at top-level).  All Web API globals
// live on it (Blob, Worker, etc.).  We follow the same convention.
if (typeof window !== 'undefined') {
    window.SpeechSynthesisUtterance = SpeechSynthesisUtterance;
    window.SpeechSynthesisVoice     = SpeechSynthesisVoice;
    window.SpeechSynthesisEvent      = SpeechSynthesisEvent;
    window.SpeechSynthesisErrorEvent = SpeechSynthesisErrorEvent;
    window.speechSynthesis          = speechSynthesis;
}
// Also expose on globalThis so Worker contexts and bare-name access work.
globalThis.SpeechSynthesisUtterance = SpeechSynthesisUtterance;
globalThis.SpeechSynthesisVoice     = SpeechSynthesisVoice;
globalThis.SpeechSynthesisEvent      = SpeechSynthesisEvent;
globalThis.SpeechSynthesisErrorEvent = SpeechSynthesisErrorEvent;
globalThis.speechSynthesis          = speechSynthesis;

})();
"#;

