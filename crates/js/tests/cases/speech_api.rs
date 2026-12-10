//! Web Speech API integration tests (W3C Web Speech §3–4).
//!
//! Verifies that `speechSynthesis`, `SpeechSynthesisUtterance`, `SpeechSynthesisVoice`,
//! are properly installed in the full DOM environment; `SpeechRecognition` is not.
//!
//! Ported from `QuickJsRuntime` to `V8JsRuntime` in S12b-B5: the rquickjs side of
//! `speech.rs` was removed, so `speechSynthesis` etc. are only installed under V8.
#![cfg(feature = "v8-backend")]

use lumen_core::JsRuntime as _;
use lumen_dom::Document;
use lumen_js::v8_runtime::V8JsRuntime;
use std::sync::{Arc, Mutex};

fn make_rt() -> V8JsRuntime {
    let rt = V8JsRuntime::new().unwrap();
    let doc = Arc::new(Mutex::new(Document::new()));
    rt.install_dom(doc, "about:blank", None, None, None, None, None, None, None, None, None, false, None)
        .unwrap();
    rt
}

fn bool_eval(rt: &V8JsRuntime, script: &str) -> bool {
    match rt.eval(script) {
        Ok(lumen_core::JsValue::Bool(b)) => b,
        Ok(other) => panic!("expected bool from `{script}`, got {other:?}"),
        Err(e) => panic!("eval error in `{script}`: {e}"),
    }
}

fn str_eval(rt: &V8JsRuntime, script: &str) -> String {
    match rt.eval(script) {
        Ok(lumen_core::JsValue::String(s)) => s,
        Ok(other) => panic!("expected string from `{script}`, got {other:?}"),
        Err(e) => panic!("eval error in `{script}`: {e}"),
    }
}

fn num_eval(rt: &V8JsRuntime, script: &str) -> f64 {
    match rt.eval(script) {
        Ok(lumen_core::JsValue::Number(n)) => n,
        Ok(other) => panic!("expected number from `{script}`, got {other:?}"),
        Err(e) => panic!("eval error in `{script}`: {e}"),
    }
}

// ── speechSynthesis object ────────────────────────────────────────────────────

#[test]
fn speech_synthesis_is_defined() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "typeof speechSynthesis === 'object' && speechSynthesis !== null"
    ));
}

#[test]
fn speech_synthesis_get_voices_is_function() {
    let rt = make_rt();
    assert_eq!(
        str_eval(&rt, "typeof speechSynthesis.getVoices"),
        "function"
    );
}

#[test]
fn get_voices_returns_at_least_one() {
    let rt = make_rt();
    let n = num_eval(&rt, "speechSynthesis.getVoices().length");
    assert!(n >= 1.0, "expected at least one voice, got {n}");
}

#[test]
fn first_voice_is_default() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "speechSynthesis.getVoices()[0].default === true"
    ));
}

#[test]
fn first_voice_lang_en_us() {
    let rt = make_rt();
    assert_eq!(
        str_eval(&rt, "speechSynthesis.getVoices()[0].lang"),
        "en-US"
    );
}

#[test]
fn first_voice_local_service() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "speechSynthesis.getVoices()[0].localService === true"
    ));
}

#[test]
fn speaking_starts_false() {
    let rt = make_rt();
    assert!(bool_eval(&rt, "speechSynthesis.speaking === false"));
}

#[test]
fn pending_starts_false() {
    let rt = make_rt();
    assert!(bool_eval(&rt, "speechSynthesis.pending === false"));
}

#[test]
fn paused_starts_false() {
    let rt = make_rt();
    assert!(bool_eval(&rt, "speechSynthesis.paused === false"));
}

#[test]
fn speak_cancel_pause_resume_are_functions() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "typeof speechSynthesis.speak === 'function' && \
         typeof speechSynthesis.cancel === 'function' && \
         typeof speechSynthesis.pause === 'function' && \
         typeof speechSynthesis.resume === 'function'"
    ));
}

// ── SpeechSynthesisUtterance ──────────────────────────────────────────────────

#[test]
fn utterance_constructor_exists() {
    let rt = make_rt();
    assert!(bool_eval(&rt, "typeof SpeechSynthesisUtterance === 'function'"));
}

#[test]
fn utterance_text_property() {
    let rt = make_rt();
    assert_eq!(
        str_eval(&rt, "new SpeechSynthesisUtterance('hello').text"),
        "hello"
    );
}

#[test]
fn utterance_defaults() {
    let rt = make_rt();
    // rate=1, pitch=1, volume=1 by spec default.
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('x'); \
         u.rate === 1 && u.pitch === 1 && u.volume === 1"
    ));
}

#[test]
fn utterance_lang_defaults_to_empty() {
    let rt = make_rt();
    assert_eq!(str_eval(&rt, "new SpeechSynthesisUtterance('x').lang"), "");
}

// ── speak() behaviour ─────────────────────────────────────────────────────────

#[test]
fn speak_fires_start_event_synchronously() {
    let rt = make_rt();
    // The start event fires synchronously when speak() is called (spec §3.3).
    assert!(bool_eval(
        &rt,
        "var fired = false; \
         var u = new SpeechSynthesisUtterance('test'); \
         u.onstart = function() { fired = true; }; \
         speechSynthesis.speak(u); \
         fired"
    ));
}

#[test]
fn speak_sets_speaking_true() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('hello'); \
         speechSynthesis.speak(u); \
         speechSynthesis.speaking"
    ));
}

#[test]
fn add_event_listener_start_fires() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var fired = false; \
         var u = new SpeechSynthesisUtterance('hi'); \
         u.addEventListener('start', function() { fired = true; }); \
         speechSynthesis.speak(u); \
         fired"
    ));
}

// ── cancel() ─────────────────────────────────────────────────────────────────

#[test]
fn cancel_clears_queue_and_resets_speaking() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('hello'); \
         speechSynthesis.speak(u); \
         speechSynthesis.cancel(); \
         !speechSynthesis.speaking && !speechSynthesis.pending"
    ));
}

// ── pause() / resume() — PRISM-14 read-aloud state ───────────────────────────

#[test]
fn pause_sets_paused_and_keeps_speaking() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('hello'); \
         speechSynthesis.speak(u); \
         speechSynthesis.pause(); \
         speechSynthesis.paused && speechSynthesis.speaking"
    ));
}

#[test]
fn resume_clears_paused_and_stays_speaking() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('hello'); \
         speechSynthesis.speak(u); \
         speechSynthesis.pause(); \
         speechSynthesis.resume(); \
         !speechSynthesis.paused && speechSynthesis.speaking"
    ));
}

#[test]
fn cancel_while_paused_resets_both_flags() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('hello'); \
         speechSynthesis.speak(u); \
         speechSynthesis.pause(); \
         speechSynthesis.cancel(); \
         !speechSynthesis.paused && !speechSynthesis.speaking && !speechSynthesis.pending"
    ));
}

#[test]
fn pause_and_resume_fire_their_events_on_the_utterance() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var seen = []; \
         var u = new SpeechSynthesisUtterance('hello'); \
         u.onpause = function() { seen.push('pause'); }; \
         u.onresume = function() { seen.push('resume'); }; \
         speechSynthesis.speak(u); \
         speechSynthesis.pause(); \
         speechSynthesis.resume(); \
         seen.join(',') === 'pause,resume'"
    ));
}

// ── SpeechRecognition is not exposed (COMPAT-API-01-DEVICE) ──────────────────

#[test]
fn speech_recognition_is_not_exposed() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "!('SpeechRecognition' in window) && !('webkitSpeechRecognition' in window) &&          typeof SpeechRecognition === 'undefined' && typeof webkitSpeechRecognition === 'undefined'"
    ));
}

// ── SpeechSynthesisVoice ──────────────────────────────────────────────────────

#[test]
fn voice_has_required_properties() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var v = speechSynthesis.getVoices()[0]; \
         typeof v.name === 'string' && \
         typeof v.lang === 'string' && \
         typeof v.voiceURI === 'string' && \
         typeof v.localService === 'boolean' && \
         typeof v.default === 'boolean'"
    ));
}

// ── voiceschanged callback ────────────────────────────────────────────────────

#[test]
fn voices_changed_listener_registers() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "speechSynthesis.addEventListener('voiceschanged', function() {}); \
         typeof speechSynthesis.onvoiceschanged === 'function'"
    ));
}

// ── SpeechSynthesisEvent / SpeechSynthesisErrorEvent (BUG-680) ───────────────

#[test]
fn synthesis_event_constructors_are_exposed() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "typeof SpeechSynthesisEvent === 'function' && \
         typeof window.SpeechSynthesisErrorEvent === 'function' && \
         SpeechSynthesisErrorEvent.prototype instanceof SpeechSynthesisEvent && \
         SpeechSynthesisEvent.prototype instanceof Event"
    ));
}

#[test]
fn synthesis_event_requires_utterance() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "function throwsType(f) { try { f(); return false; } catch (e) { return e instanceof TypeError; } } \
         throwsType(function() { new SpeechSynthesisEvent(); }) && \
         throwsType(function() { new SpeechSynthesisEvent('type'); }) && \
         throwsType(function() { new SpeechSynthesisEvent('type', {}); }) && \
         throwsType(function() { new SpeechSynthesisEvent('type', {charIndex: 10, name: 'foo'}); }) && \
         throwsType(function() { new SpeechSynthesisEvent('type', {utterance: {}}); })"
    ));
}

#[test]
fn synthesis_event_init_defaults_and_custom() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var u = new SpeechSynthesisUtterance('foo'); \
         var d = new SpeechSynthesisEvent('type', {utterance: u}); \
         var c = new SpeechSynthesisEvent('type', {utterance: u, charIndex: 5, charLength: 3, \
                                                   elapsedTime: 100, name: 'foo'}); \
         d.utterance === u && d.charIndex === 0 && d.charLength === 0 && \
         d.elapsedTime === 0 && d.name === '' && \
         c.type === 'type' && c.bubbles === false && c.cancelable === false && \
         c.charIndex === 5 && c.charLength === 3 && c.elapsedTime === 100 && c.name === 'foo'"
    ));
}

#[test]
fn synthesis_error_event_requires_valid_error() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "function throwsType(f) { try { f(); return false; } catch (e) { return e instanceof TypeError; } } \
         var u = new SpeechSynthesisUtterance(); \
         throwsType(function() { new SpeechSynthesisErrorEvent('type', {error: 'not-allowed'}); }) && \
         throwsType(function() { new SpeechSynthesisErrorEvent('type', {utterance: u}); }) && \
         throwsType(function() { new SpeechSynthesisErrorEvent('type', {utterance: u, error: ''}); }) && \
         throwsType(function() { new SpeechSynthesisErrorEvent('type', {utterance: u, error: 'foo'}); }) && \
         new SpeechSynthesisErrorEvent('type', {utterance: u, error: 'synthesis-failed', \
                                                charIndex: 5}).error === 'synthesis-failed'"
    ));
}

#[test]
fn delivered_start_event_is_synthesis_event() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var got = null; \
         var u = new SpeechSynthesisUtterance('hi'); \
         u.onstart = function(e) { got = e; }; \
         speechSynthesis.speak(u); \
         speechSynthesis.cancel(); \
         got instanceof SpeechSynthesisEvent && got.type === 'start' && \
         got.utterance === u && got.target === u && got.isTrusted === true"
    ));
}

#[test]
fn delivered_error_event_is_synthesis_error_event() {
    let rt = make_rt();
    assert!(bool_eval(
        &rt,
        "var got = null; \
         var u = new SpeechSynthesisUtterance('hi'); \
         u.addEventListener('error', function(e) { got = e; }); \
         u._fire('error'); \
         got instanceof SpeechSynthesisErrorEvent && got.error === 'synthesis-failed'"
    ));
}
