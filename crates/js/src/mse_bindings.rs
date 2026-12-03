//! Media Source Extensions (COMPAT-MSE): нативные привязки `__lumen_mse_*` и шим
//! `MediaSource` / `SourceBuffer` / `SourceBufferList` (`shim/media_source.js`).
//!
//! Страница держит JS-объекты и события; байты, разбор сегментов и `buffered` живут
//! в `lumen-media-mse` (общий реестр `MediaSource` по числовому номеру), а
//! воспроизведение читает те же кадры из оболочки (`lumen_media_native::open_mse`).
//! Как шим связывается с `<video>` — `startMseLoad` в `shim/video_element.js`.
//!
//! | Нативная функция | Назначение |
//! |---|---|
//! | `__lumen_mse_create() → id` | новый `MediaSource` |
//! | `__lumen_mse_add_buffer(id, mime) → index` | `addSourceBuffer`; `-1` — тип не поддержан |
//! | `__lumen_mse_append(id, index, Uint8Array) → string` | `""` — принято; `"init:<сек>"` — принято с init-сегментом (после `:` длительность из него, пусто — нет); `"error:…"` — ошибка разбора |
//! | `__lumen_mse_buffered(id, index) → json` | `[[start, end], …]` в секундах |
//! | `__lumen_mse_remove(id, index, start, end)` | `remove()` |
//! | `__lumen_mse_make_room(id, index, байт, currentTime) → bool` | вытеснение воспроизведённого перед `appendBuffer`; `false` — буфер полон (`QuotaExceededError`) |
//! | `__lumen_mse_abort(id, index)` | `abort()` |
//! | `__lumen_mse_change_type(id, index, mime) → bool` | `changeType()`; `false` — тип не разобран |
//! | `__lumen_mse_set_*` | `timestampOffset`, `mode`, окно добавления, `duration` |
//! | `__lumen_mse_end_of_stream(id, ended)` | `endOfStream()` |
//! | `__lumen_mse_attach(nid, id)` | привязать `MediaSource` к `<video>` (оболочка откроет сессию) |
//! | `__lumen_mse_detach(nid)` | отвязать (оболочка закроет сессию) |
//! | `__lumen_mse_is_type_supported(mime)` | `MediaSource.isTypeSupported` по реестру декодеров |
//! | `__lumen_mse_release(id)` | страница отпустила объект |

#[cfg(feature = "v8-backend")]
use lumen_media_mse::{AppendMode, parse_mime, source};

#[cfg(feature = "v8-backend")]
use crate::video_gif_store::{get_video_decoder, get_video_gif_store};

/// Секунды → микросекунды (NaN и бесконечности — `None`).
#[cfg(feature = "v8-backend")]
fn secs_to_us(secs: f64) -> Option<i64> {
    secs.is_finite().then(|| (secs * 1_000_000.0).round() as i64)
}

/// `isTypeSupported` по факту: контейнер MP4/WebM и (если названы кодеки) каждый из
/// них открывается установленным декодером.
#[cfg(feature = "v8-backend")]
fn type_supported(mime: &str) -> bool {
    let Ok(parsed) = parse_mime(mime) else { return false };
    // `audio/*` не несёт видеокодек (`audio/mp4; codecs="avc1.4d001e"`).
    let video_codec = |c: &String| {
        let head = c.split('.').next().unwrap_or("").to_ascii_lowercase();
        matches!(head.as_str(), "avc1" | "avc3" | "hvc1" | "hev1" | "av01" | "vp8" | "vp9" | "vp09" | "theora")
    };
    if !parsed.is_video && parsed.codecs.iter().any(video_codec) {
        return false;
    }
    let Some(decoder) = get_video_decoder() else { return false };
    let answer = decoder.can_play_type(mime);
    if parsed.codecs.is_empty() { !answer.is_empty() } else { answer == "probably" }
}

/// Тело `__lumen_mse_append`: байты берутся прямо из `Uint8Array`, без пересылки
/// через массив чисел (сегменты весят мегабайты).
#[cfg(feature = "v8-backend")]
fn append_native(scope: &mut v8::PinScope, args: &v8::FunctionCallbackArguments, rv: &mut v8::ReturnValue) {
    let id = args.get(0).number_value(scope).unwrap_or(-1.0);
    let index = args.get(1).number_value(scope).unwrap_or(-1.0);
    let status = match v8::Local::<v8::ArrayBufferView>::try_from(args.get(2)) {
        Ok(view) => {
            let mut bytes = vec![0u8; view.byte_length()];
            view.copy_contents(&mut bytes);
            append_bytes(id, index, &bytes)
        }
        Err(_) => "error:not-bytes".to_string(),
    };
    if let Some(s) = v8::String::new(scope, &status) {
        rv.set(s.into());
    }
}

#[cfg(feature = "v8-backend")]
fn append_bytes(id: f64, index: f64, bytes: &[u8]) -> String {
    let Some(shared) = source(id as u64) else { return "error:no-source".to_string() };
    let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(buffer) = core.buffer_mut(index as usize) else { return "error:no-buffer".to_string() };
    match buffer.append(bytes) {
        Ok(outcome) if outcome.init_received => match outcome.duration_us {
            Some(us) => format!("init:{}", us as f64 / 1_000_000.0),
            None => "init:".to_string(),
        },
        Ok(_) => String::new(),
        Err(e) => format!("error:{e}"),
    }
}

/// Привязки MSE: N нативных функций и шим `MediaSource`.
#[cfg(feature = "v8-backend")]
pub(crate) fn install_mse_bindings_v8(rt: &crate::v8_runtime::V8JsRuntime) -> lumen_core::JsResult<()> {
    use crate::v8_compat::{into_v8_fn0, into_v8_fn1, into_v8_fn2, into_v8_fn3, into_v8_fn4};
    use lumen_core::ext::JsRuntime as _;

    rt.register_native("__lumen_mse_create", into_v8_fn0(|| -> f64 { lumen_media_mse::create_source() as f64 }))?;
    rt.register_native(
        "__lumen_mse_release",
        into_v8_fn1(|id: f64| {
            lumen_media_mse::drop_source(id as u64);
        }),
    )?;
    rt.register_native(
        "__lumen_mse_add_buffer",
        into_v8_fn2(|id: f64, mime: String| -> f64 {
            if !type_supported(&mime) {
                return -1.0;
            }
            let Some(shared) = source(id as u64) else { return -1.0 };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            core.add_buffer(&mime).map_or(-1.0, |i| i as f64)
        }),
    )?;
    rt.register_native_scoped("__lumen_mse_append", Box::new(append_native))?;
    rt.register_native(
        "__lumen_mse_buffered",
        into_v8_fn2(|id: f64, index: f64| -> String {
            let spans = source(id as u64)
                .and_then(|s| {
                    let core = s.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let ended = core.ended();
                    core.buffer(index as usize).map(|b| {
                        let mut spans = b.buffered_us();
                        // MSE §3.1 `buffered`: в `ended` последний диапазон тянется до конца самой дальней дорожки.
                        if let (true, Some(last)) = (ended, spans.last_mut()) {
                            last.1 = last.1.max(b.highest_end_us());
                        }
                        spans
                    })
                })
                .unwrap_or_default();
            let json: Vec<String> =
                spans.iter().map(|&(s, e)| format!("[{},{}]", s as f64 / 1e6, e as f64 / 1e6)).collect();
            format!("[{}]", json.join(","))
        }),
    )?;
    rt.register_native(
        "__lumen_mse_remove",
        into_v8_fn4(|id: f64, index: f64, start: f64, end: f64| {
            let (Some(shared), Some(s)) = (source(id as u64), secs_to_us(start)) else { return };
            let e = secs_to_us(end).unwrap_or(i64::MAX);
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(b) = core.buffer_mut(index as usize) {
                b.remove(s, e);
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_make_room",
        into_v8_fn4(|id: f64, index: f64, incoming: f64, current: f64| -> bool {
            let Some(shared) = source(id as u64) else { return true };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let cur = secs_to_us(current).unwrap_or(0);
            core.buffer_mut(index as usize).is_none_or(|b| b.make_room(incoming.max(0.0) as usize, cur))
        }),
    )?;
    rt.register_native(
        "__lumen_mse_abort",
        into_v8_fn2(|id: f64, index: f64| {
            let Some(shared) = source(id as u64) else { return };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(b) = core.buffer_mut(index as usize) {
                b.abort();
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_change_type",
        into_v8_fn3(|id: f64, index: f64, mime: String| -> bool {
            let Some(shared) = source(id as u64) else { return false };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            core.buffer_mut(index as usize).is_some_and(|b| b.change_type(&mime).is_ok())
        }),
    )?;
    rt.register_native(
        "__lumen_mse_set_timestamp_offset",
        into_v8_fn3(|id: f64, index: f64, secs: f64| {
            let Some(shared) = source(id as u64) else { return };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let (Some(b), Some(us)) = (core.buffer_mut(index as usize), secs_to_us(secs)) {
                b.set_timestamp_offset_us(us);
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_set_sequence_mode",
        into_v8_fn3(|id: f64, index: f64, sequence: bool| {
            let Some(shared) = source(id as u64) else { return };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(b) = core.buffer_mut(index as usize) {
                b.set_mode(if sequence { AppendMode::Sequence } else { AppendMode::Segments });
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_set_append_window",
        into_v8_fn4(|id: f64, index: f64, start: f64, end: f64| {
            let Some(shared) = source(id as u64) else { return };
            let mut core = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(b) = core.buffer_mut(index as usize) {
                b.set_append_window_us(secs_to_us(start).unwrap_or(0), secs_to_us(end).unwrap_or(i64::MAX));
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_set_duration",
        into_v8_fn2(|id: f64, secs: f64| {
            if let Some(shared) = source(id as u64) {
                shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner).set_duration_us(secs_to_us(secs));
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_end_of_stream",
        into_v8_fn2(|id: f64, ended: bool| {
            if let Some(shared) = source(id as u64) {
                shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner).set_ended(ended);
            }
        }),
    )?;
    rt.register_native(
        "__lumen_mse_is_type_supported",
        into_v8_fn1(|mime: String| -> bool { type_supported(&mime) }),
    )?;
    {
        let store = get_video_gif_store();
        rt.register_native(
            "__lumen_mse_attach",
            into_v8_fn2(move |nid: f64, id: f64| {
                if let Some(s) = &store {
                    s.mse_attached
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(nid as u32, id as u64);
                }
            }),
        )?;
    }
    {
        let store = get_video_gif_store();
        rt.register_native(
            "__lumen_mse_detach",
            into_v8_fn1(move |nid: f64| {
                if let Some(s) = &store {
                    s.mse_attached.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&(nid as u32));
                }
            }),
        )?;
    }
    rt.eval(MEDIA_SOURCE_SHIM)?;
    Ok(())
}

/// Шим `MediaSource` / `SourceBuffer` / `SourceBufferList`, как есть из `shim/media_source.js`.
#[cfg(feature = "v8-backend")]
const MEDIA_SOURCE_SHIM: &str = include_str!("shim/media_source.js");

#[cfg(all(test, feature = "v8-backend"))]
mod tests {
    // Хелперы тестового модуля: исключение из clippy.toml покрывает только тело `#[test]`
    // (docs/how-to-work/lint-policy.md §10).
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use std::sync::{Arc, Mutex};

    use lumen_core::JsValue;
    use lumen_core::ext::{JsRuntime as _, VideoDecodeSession, VideoDecoder};
    use lumen_dom::{Document, QualName};

    use crate::v8_runtime::V8JsRuntime;
    use crate::video_gif_store::{DECODER_TEST_LOCK, clear_video_decoder, set_video_decoder};

    /// Декодер-пустышка: отвечает на `canPlayType`, открывать ему нечего.
    struct Stub;

    impl VideoDecoder for Stub {
        fn decoder_name(&self) -> &'static str {
            "stub"
        }
        fn mime_types(&self) -> &'static [&'static str] {
            &["video/mp4", "video/webm"]
        }
        fn can_play_type(&self, mime: &str) -> &'static str {
            if mime.contains("video/mp4") || mime.contains("video/webm") { "probably" } else { "" }
        }
        fn open(&self, _bytes: &[u8]) -> Result<Box<dyn VideoDecodeSession>, String> {
            Err("stub".to_string())
        }
    }

    fn rt_with_dom() -> V8JsRuntime {
        let mut doc = Document::new();
        let html = doc.create_element(QualName::html("html"));
        let body = doc.create_element(QualName::html("body"));
        doc.append_child(doc.root(), html);
        doc.append_child(html, body);
        let rt = V8JsRuntime::new().unwrap();
        rt.install_dom(Arc::new(Mutex::new(doc)), "", None, None, None, None, None, None, None, None, None, false, None)
            .unwrap();
        rt
    }

    fn settle(rt: &V8JsRuntime) {
        for _ in 0..8 {
            rt.eval("_lumen_tick_timers()").unwrap();
        }
    }

    /// Как оболочка: тик таймеров и насосы медиа-элементов.
    fn pump(rt: &V8JsRuntime) {
        for _ in 0..6 {
            rt.eval("_lumen_tick_timers(); if (typeof _lumen_pump_media === 'function') _lumen_pump_media();").unwrap();
        }
    }

    fn frag_mp4_as_js() -> String {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../engine/media-demux/tests/data/frag.mp4");
        let bytes = std::fs::read(path).unwrap();
        let list: Vec<String> = bytes.iter().map(u8::to_string).collect();
        format!("new Uint8Array([{}])", list.join(","))
    }

    #[test]
    fn append_buffer_fills_buffered_and_fires_events() {
        let _g = DECODER_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        set_video_decoder(Arc::new(Stub));
        let rt = rt_with_dom();
        rt.eval(&format!(
            "var log = []; var bytes = {}; var ms = new MediaSource(); \
             ms.addEventListener('sourceopen', function () {{ log.push('open'); }}); \
             _lumen_mse_attach_element(ms, {{}}); \
             var sb = ms.addSourceBuffer('video/mp4'); \
             sb.addEventListener('updateend', function () {{ log.push('updateend'); }}); \
             var activeBefore = ms.activeSourceBuffers.length;              sb.appendBuffer(bytes); var updatingNow = sb.updating;",
            frag_mp4_as_js()
        ))
        .unwrap();
        settle(&rt);
        assert_eq!(rt.eval("updatingNow").unwrap(), JsValue::Bool(true));
        // §3.5.8: активным буфер становится после init-сегмента, duration берётся из него.
        assert_eq!(rt.eval("activeBefore").unwrap(), JsValue::Number(0.0));
        assert_eq!(rt.eval("ms.sourceBuffers.length").unwrap(), JsValue::Number(1.0));
        assert_eq!(rt.eval("ms.activeSourceBuffers.length").unwrap(), JsValue::Number(1.0));
        assert_eq!(rt.eval("ms.duration === ms.duration").unwrap(), JsValue::Bool(true));
        assert_eq!(rt.eval("sb.updating").unwrap(), JsValue::Bool(false));
        assert_eq!(rt.eval("sb.buffered.length").unwrap(), JsValue::Number(1.0));
        assert_eq!(rt.eval("sb.buffered.start(0) < sb.buffered.end(0)").unwrap(), JsValue::Bool(true));
        assert_eq!(rt.eval("log.join()").unwrap(), JsValue::String("open,updateend".to_string()));
        clear_video_decoder();
    }

    #[test]
    fn is_type_supported_follows_the_decoder() {
        let _g = DECODER_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        set_video_decoder(Arc::new(Stub));
        let rt = rt_with_dom();
        assert_eq!(rt.eval("MediaSource.isTypeSupported('video/mp4')").unwrap(), JsValue::Bool(true));
        assert_eq!(rt.eval("MediaSource.isTypeSupported('video/x-unknown')").unwrap(), JsValue::Bool(false));
        assert_eq!(rt.eval("MediaSource.isTypeSupported('')").unwrap(), JsValue::Bool(false));
        clear_video_decoder();
        assert_eq!(rt.eval("MediaSource.isTypeSupported('video/mp4')").unwrap(), JsValue::Bool(false));
    }

    /// Роль оболочки (`mse_sessions.rs`): завести `playback` для привязанного узла.
    fn shell_attach(store: &crate::video_gif_store::VideoGifStore) -> (u32, u64) {
        let (nid, id) = store
            .mse_attached
            .lock()
            .unwrap()
            .iter()
            .next()
            .map(|(n, i)| (*n, *i))
            .expect("узел привязан к MediaSource");
        let shared = lumen_media_mse::source(id).expect("источник в реестре");
        let core = shared.lock().unwrap();
        let tracks = core.tracks();
        let t = tracks.iter().find(|t| t.width > 0).expect("видеодорожка");
        store.playback.lock().unwrap().insert(
            nid,
            crate::video_gif_store::VideoPlaybackState {
                paused: true,
                position_ms: 0,
                play_epoch_ms: None,
                cycle_ms: u64::try_from(core.effective_duration_us() / 1000).unwrap_or(0),
                loop_count: 1,
                width: t.width,
                height: t.height,
            },
        );
        (nid, id)
    }

    #[test]
    fn video_element_follows_media_source_buffer() {
        use crate::video_bindings::tests_v8::STORE_GUARD;
        use crate::video_gif_store::{VideoGifStore, set_video_gif_store};

        let _s = STORE_GUARD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _g = DECODER_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        set_video_decoder(Arc::new(Stub));
        let store = Arc::new(VideoGifStore::default());
        set_video_gif_store(store.clone());
        let rt = rt_with_dom();
        rt.eval(&format!(
            "var log = []; var bytes = {}; var ms = new MediaSource(); \
             var v = document.createElement('video'); document.body.appendChild(v); \
             ['loadedmetadata','loadeddata','canplay','waiting','playing','seeked'].forEach(function (e) {{ \
               v.addEventListener(e, function () {{ log.push(e); }}); }}); \
             ms.addEventListener('sourceopen', function () {{ \
               var sb = ms.addSourceBuffer('video/mp4'); sb.appendBuffer(bytes); }}); \
             v.src = URL.createObjectURL(ms);",
            frag_mp4_as_js()
        ))
        .unwrap();
        pump(&rt);
        assert_eq!(store.mse_attached.lock().unwrap().len(), 1, "узел привязан");
        assert_eq!(rt.eval("ms.readyState").unwrap(), JsValue::String("open".to_string()));
        assert_eq!(rt.eval("ms.sourceBuffers.length").unwrap(), JsValue::Number(1.0));

        let (nid, _) = shell_attach(&store);
        pump(&rt);
        let log = rt.eval("log.join()").unwrap();
        let JsValue::String(log) = log else { panic!("log не строка") };
        assert!(log.contains("loadedmetadata"), "log = {log}");
        assert!(log.contains("canplay"), "log = {log}");
        assert_eq!(rt.eval("v.readyState >= 3").unwrap(), JsValue::Bool(true));
        assert_eq!(rt.eval("v.buffered.length").unwrap(), JsValue::Number(1.0));

        // play(): часы нативной сессии тикают, пока есть данные.
        rt.eval("v.play()").unwrap();
        pump(&rt);
        assert!(!store.playback.lock().unwrap().get(&nid).unwrap().paused, "play() снимает паузу");

        // Перемотка за буфер: waiting, часы встают.
        rt.eval("v.currentTime = 100;").unwrap();
        pump(&rt);
        assert_eq!(rt.eval("v.readyState < 3").unwrap(), JsValue::Bool(true));
        assert!(store.playback.lock().unwrap().get(&nid).unwrap().paused, "без данных часы стоят");
        let JsValue::String(log) = rt.eval("log.join()").unwrap() else { panic!("log не строка") };
        assert!(log.contains("waiting"), "log = {log}");

        rt.eval("v.src = ''; v.load();").unwrap();
        pump(&rt);
        assert!(store.mse_attached.lock().unwrap().is_empty(), "отвязка при смене src");
        assert_eq!(rt.eval("ms.readyState").unwrap(), JsValue::String("closed".to_string()));
        clear_video_decoder();
    }

    #[test]
    fn garbage_append_is_a_decode_error() {
        let _g = DECODER_TEST_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        set_video_decoder(Arc::new(Stub));
        let rt = rt_with_dom();
        rt.eval(
            "var errs = []; var ms = new MediaSource(); _lumen_mse_attach_element(ms, {}); \
             ms.addEventListener('sourceended', function () { errs.push('ended'); }); \
             var sb = ms.addSourceBuffer('video/mp4'); \
             sb.addEventListener('error', function () { errs.push('error'); }); \
             sb.appendBuffer(new Uint8Array(64));",
        )
        .unwrap();
        settle(&rt);
        assert_eq!(rt.eval("errs.indexOf('error') >= 0").unwrap(), JsValue::Bool(true));
        clear_video_decoder();
    }
}
