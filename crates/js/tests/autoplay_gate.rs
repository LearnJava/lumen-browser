//! PRISM-21: an `autoplay` media start passes only with the site permission.
//! The gate itself lives in the shim helper `__lumen_C.__lumen_media_autoplay`
//! (mirrored in `video_element.js` and `audio_element.rs`); a blocked start
//! queues a resume hook and reports the origin through `_lumen_autoplay_blocked`
//! for the shell's `#autoplayBar`. `RESUME_BLOCKED_SCRIPT` — what the shell
//! evals on «Запустить вручную» — replays the hooks exactly once.
//!
//! Own test binary on purpose: the gate flag and the site resolver are
//! process-wide, like in `popup_gate.rs`.
#![cfg(feature = "v8-backend")]
#![allow(clippy::panic, clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use lumen_core::{JsRuntime, JsValue};
use lumen_dom::{Document, QualName};
use lumen_js::popup_policy::{RESUME_BLOCKED_SCRIPT, set_gate_enabled, set_site_resolver};
use lumen_js::v8_runtime::V8JsRuntime;

fn runtime() -> V8JsRuntime {
    let mut doc = Document::new();
    let html = doc.create_element(QualName::html("html"));
    let body = doc.create_element(QualName::html("body"));
    doc.append_child(doc.root(), html);
    doc.append_child(html, body);
    let rt = V8JsRuntime::new().unwrap();
    rt.install_dom(
        Arc::new(Mutex::new(doc)),
        "https://example.com/doc",
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        false,
        None,
    )
    .unwrap();
    rt
}

fn truthy(rt: &V8JsRuntime, expr: &str) -> bool {
    rt.eval(&format!("({expr}) === true")).unwrap() == JsValue::Bool(true)
}

// One test: the gate and the resolver are process-wide, so the scenarios
// cannot run in parallel with each other.
#[test]
fn autoplay_needs_the_site_permission() {
    // ── gate off (the default): WPT/dump/unit embeds keep unrestricted autoplay
    set_gate_enabled(false);
    set_site_resolver(None);
    let rt = runtime();
    rt.eval("var started = 0; var el = {}; __lumen_C.__lumen_media_autoplay(el, function() { started++; });")
        .unwrap();
    assert!(
        truthy(&rt, "started === 1 && (!__lumen_C.__lumenAutoplayHooks || __lumen_C.__lumenAutoplayHooks.length === 0)"),
        "gate off: autoplay starts"
    );
    assert!(rt.take_autoplay_blocks().is_empty(), "gate off: nothing reported");

    // ── gate on, no saved answer: the start is blocked and reported
    set_gate_enabled(true);
    let rt = runtime();
    rt.eval("var started = 0; var el = {}; __lumen_C.__lumen_media_autoplay(el, function() { started++; });")
        .unwrap();
    assert!(
        truthy(&rt, "started === 0 && __lumen_C.__lumenAutoplayHooks.length === 1"),
        "no permission: start queued, not played"
    );
    assert_eq!(rt.take_autoplay_blocks(), vec!["https://example.com".to_string()], "origin reported");

    // A second blocked start of the SAME element queues nothing new.
    rt.eval("__lumen_C.__lumen_media_autoplay(el, function() { started += 100; });").unwrap();
    assert!(truthy(&rt, "__lumen_C.__lumenAutoplayHooks.length === 1 && started === 0"), "one hook per element");

    // «Запустить вручную»: the resume script plays the hook once and clears it.
    rt.eval(RESUME_BLOCKED_SCRIPT).unwrap();
    assert!(truthy(&rt, "started === 1 && __lumen_C.__lumenAutoplayHooks.length === 0"), "resume plays the blocked element");
    rt.eval(RESUME_BLOCKED_SCRIPT).unwrap();
    assert!(truthy(&rt, "started === 1"), "resume is one-shot");

    // A different element starts fresh: blocked again until the next resume.
    rt.eval("var b = 0; __lumen_C.__lumen_media_autoplay({}, function() { b++; });").unwrap();
    assert!(
        truthy(&rt, "b === 0 && __lumen_C.__lumenAutoplayHooks.length === 1"),
        "the queue re-arms for the next element"
    );
    assert!(!rt.take_autoplay_blocks().is_empty());

    // ── the site was allowed: starts pass without touching the queue
    set_site_resolver(Some(Arc::new(|origin, kind| origin == "https://example.com" && kind == "autoplay")));
    rt.eval("var c = 0; __lumen_C.__lumen_media_autoplay({}, function() { c++; });").unwrap();
    assert!(truthy(&rt, "c === 1"), "allowed site: autoplay starts");
    assert!(rt.take_autoplay_blocks().is_empty(), "allowed: nothing reported");

    // Other kinds do not unlock autoplay.
    set_site_resolver(Some(Arc::new(|_, kind| kind == "popups")));
    rt.eval("var d = 0; __lumen_C.__lumen_media_autoplay({}, function() { d++; });").unwrap();
    assert!(truthy(&rt, "d === 0"), "popups allow is not autoplay allow");

    set_gate_enabled(false);
    set_site_resolver(None);
}
