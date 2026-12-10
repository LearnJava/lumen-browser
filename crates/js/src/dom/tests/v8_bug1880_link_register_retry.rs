//! BUG-1880 — the JS `<link>` loader must not report `load` for a sheet that
//! never joined the registry: `register_loaded_link` declines while the
//! document lock is held longer than its 20 ms budget, which the live window's
//! layout does routinely (headless has no concurrent holder — hence «headless
//! styled, live window not»). The loader retries on the next task and fires
//! `load` only once the sheet is registered.
//!
//! The decline is reproduced deterministically by wrapping the registration
//! native: the first two attempts answer `false` the way a busy document does,
//! later ones delegate to the real registry.

use super::v8_bug935_s55_content_journal::page;
use super::*;
use crate::v8_runtime::V8JsRuntime;

struct CssFetch;

impl CssFetch {
    fn result(url: &str) -> lumen_core::ext::JsFetchResult {
        lumen_core::ext::JsFetchResult {
            status: 200,
            status_text: "OK".into(),
            headers: vec![],
            body: b"#p { color: green }".to_vec(),
            url: url.to_string(),
        }
    }
}

impl lumen_core::ext::JsFetchProvider for CssFetch {
    fn fetch_sync(&self, url: &str, _method: &str) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        Ok(Self::result(url))
    }
    fn fetch_with_body_sync(&self, url: &str, _method: &str, _content_type: &str, _body: &[u8]) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        Ok(Self::result(url))
    }
    fn fetch_cancellable(&self, url: &str, _method: &str, _token: &lumen_core::ext::AbortToken) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        Ok(Self::result(url))
    }
    fn fetch_with_body_cancellable(&self, url: &str, _method: &str, _content_type: &str, _body: &[u8], _token: &lumen_core::ext::AbortToken) -> lumen_core::error::Result<lumen_core::ext::JsFetchResult> {
        Ok(Self::result(url))
    }
}

#[test]
fn link_load_waits_for_registration_and_retries_a_declined_one() {
    let doc = page();
    let rt = V8JsRuntime::new().unwrap();
    let provider: Arc<dyn lumen_core::ext::JsFetchProvider> = Arc::new(CssFetch);
    rt.install_dom(Arc::clone(&doc), "https://example.com/", Some(provider), None, None, None, None, None, None, None, None, false, None).unwrap();
    rt.update_stylesheet(Arc::new(lumen_css_parser::parse("")));
    rt.update_viewport_size(800.0, 600.0);
    rt.eval(
        "var p = document.createElement('p'); p.id = 'p'; document.body.appendChild(p);
         globalThis.__loads = 0; globalThis.__left = 2;
         var real = _lumen_stylesheet_register_link;
         _lumen_stylesheet_register_link = function(nid, text) {
             if (globalThis.__left > 0) { globalThis.__left--; return false; }
             return real(nid, text);
         };
         var l = document.createElement('link');
         l.setAttribute('rel', 'stylesheet'); l.setAttribute('href', '/a.css');
         l.addEventListener('load', function() { globalThis.__loads++; });
         document.body.appendChild(l); globalThis.__l = l;",
    )
    .unwrap();

    // The fetch settles and the first registration attempt declines: no
    // `load`, no sheet — a retry task is pending instead.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let _ = rt.eval("_lumen_fetch_pump(); _lumen_tick_timers();");
        if rt.eval("__left").unwrap() == lumen_core::JsValue::Number(1.0) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fetch never settled: {:?}",
            rt.eval("JSON.stringify({left: __left, loads: __loads, inflight: (typeof _lumen_fetch_inflight === 'object' ? _lumen_fetch_inflight.length : -1), wrap: String(_lumen_stylesheet_register_link).slice(0, 60), sheet: !!__l.sheet})").unwrap()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(rt.eval("__loads").unwrap(), lumen_core::JsValue::Number(0.0));
    assert_eq!(rt.eval("__l.sheet === null").unwrap(), lumen_core::JsValue::Bool(true));

    // Second attempt declines too — still no `load`.
    let _ = rt.eval("_lumen_tick_timers();");
    assert_eq!(rt.eval("__left").unwrap(), lumen_core::JsValue::Number(0.0));
    assert_eq!(rt.eval("__loads").unwrap(), lumen_core::JsValue::Number(0.0));

    // Third attempt registers: only now `load`, and the cascade picks the
    // sheet up.
    let _ = rt.eval("_lumen_tick_timers();");
    assert_eq!(rt.eval("__loads").unwrap(), lumen_core::JsValue::Number(1.0));
    let out = rt
        .eval("[__l.sheet !== null, __l.sheet.cssRules.length, getComputedStyle(p).color].join()")
        .unwrap();
    assert_eq!(out, lumen_core::JsValue::String("true,1,rgb(0, 128, 0)".into()));
}
