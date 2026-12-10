//! Тесты `dom.rs`, вынесенные из inline-модуля `mod tests` (дорожка SPLIT,
//! батчи JS-1 и JS-2).
//!
//! Здесь осталась шапка модуля — фикстуры и помощники, которые видят все
//! потомки (`make_doc`, `find_element_by_tag`, `runtime_with_dom` и соседи),
//! плюс два теста самого шима; остальное разложено по файлам-модулям рядом.

#[cfg(feature = "v8-backend")]
use super::*;
#[cfg(feature = "v8-backend")]
use lumen_core::JsRuntime;
#[cfg(feature = "v8-backend")]
use lumen_dom::{Document, NodeData, QualName};

/// BUG-401 split the page shim into five consts so `worker.rs` can evaluate
/// the two `[Exposed=(Window,Worker)]` blocks in a worker scope without a
/// second copy of them. The page program must come out unchanged: the parts
/// have to be spliced back in source order, each exactly once — a wrong
/// order would put `Object.create(EventTarget.prototype)` before
/// `EventTarget` exists, and a duplicate would reset `_perf_entries`
/// halfway through the shim.
#[cfg(feature = "v8-backend")]
#[test]
fn web_api_shim_splices_its_parts_in_source_order() {
    let shim = web_api_shim();
    let mut prev = 0usize;
    for marker in [
        "function _lumen_u2n",
        // Event — своя часть с WORKER-1 срез 3 (её исполняет и воркер).
        "function Event(",
        "function EventTarget()",
        "function UIEvent(",
        // Abort — своя часть с WORKER-1 срез 4 (её исполняет и воркер).
        "function AbortSignal()",
        "AbortSignal.any = ",
        // Streams — своя часть с WORKER-1 срез 2 (её исполняет и воркер).
        "function ReadableStream(",
        "function DecompressionStream(",
        // Headers + Body/Response/Request — общие с воркером с WORKER-1 срез 5.
        "var Headers = (function()",
        "Response = function Response()",
        "Request = function Request(input)",
        // FormData — своя часть с WORKER-1 срез 4 (её исполняет и воркер).
        "function FormData(formEl)",
        "FormData.prototype._toMultipart",
        // Encoding — своя часть с WORKER-1 срез 1 (её исполняет и воркер).
        "function TextEncoder()",
        "function TextDecoder(",
        // WebSocket — своя часть с WORKER-1 срез 3 (её исполняет и воркер).
        "function WebSocket(",
        // Blob/File/FileReader — своя часть с WORKER-1 срез 4, между `btoa`
        // и `URL.createObjectURL` (та осталась странице).
        "function btoa(",
        "function Blob(",
        "function FileReader()",
        "URL.createObjectURL = ",
        "function Performance()",
        "function PerformanceObserver(",
        // BUG-1829: гейт SharedArrayBuffer — между хвостом mc и IDB.
        "BUG-1829: Chrome exposes `SharedArrayBuffer`",
        // IndexedDB — своя часть с 2026-08-17 (её же исполняет область
        // сервис-воркера): в собранном шиме она обязана стоять между
        // хвостом и его продолжением, ровно один раз.
        "function _idb_schedule_flush()",
        "_idl_define(globalThis, 'indexedDB'",
        // Web Crypto — своя часть (BUG-1688; её исполняет и воркер) между IDB и хвостом.
        "function getRandomValues(typedArray)",
        "g._lumen_crypto_expose_secure = exposeSecure",
        // Native-реестр (BUG-1826 / FINGERPRINT-JS-REGISTRY) — самый
        // последний кусок: фасад toString и хуки ставятся, когда страничного
        // кода ещё нет; сам обход делает Rust после всех install_*.
        "Function.prototype.toString = maskedToString",
    ] {
        assert_eq!(
            shim.matches(marker).count(),
            1,
            "{marker} must appear exactly once in the assembled shim"
        );
        let at = shim.find(marker).expect(marker);
        assert!(at > prev, "{marker} is out of source order");
        prev = at;
    }
}

/// The worker-facing subset is literally the same source the page gets —
/// not a paraphrase of it. Comparing the strings (rather than probing the
/// resulting objects) is what actually rules out the drift BUG-401 was
/// filed about.
#[cfg(feature = "v8-backend")]
#[test]
fn worker_exposed_shim_is_a_verbatim_slice_of_the_page_shim() {
    let page = web_api_shim();
    assert!(page.contains(EVENT_TARGET_SHIM));
    assert!(page.contains(PERFORMANCE_SHIM));
    let worker = worker_exposed_shim();
    assert!(worker.starts_with(EVENT_SHIM));
    assert!(worker.contains(EVENT_TARGET_SHIM));
    assert!(page.contains(WEBSOCKET_SHIM));
    assert!(worker.contains(WEBSOCKET_SHIM));
    assert!(worker.contains(PERFORMANCE_SHIM));
    // WORKER-1 срез 5: Headers и Body/Response/Request — тот же текст.
    assert!(page.contains(&format!("{HEADERS_SHIM}{FETCH_BODY_SHIM}")));
    assert!(worker.contains(&format!("{HEADERS_SHIM}{FETCH_BODY_SHIM}")));
    // Интерфейсы `[Exposed=Worker]` в странице появиться не должны: это
    // единственная часть воркерного шима, которой в странице нет (BUG-776).
    assert!(worker.contains(WORKER_LOCATION_NAVIGATOR_SHIM));
    // BUG-1829: гейт SharedArrayBuffer — общий текст страницы и воркера.
    assert!(page.contains(SAB_GATE_SHIM));
    assert!(worker.contains(SAB_GATE_SHIM));
    assert!(!page.contains("globalThis.WorkerLocation"));
    assert!(!page.contains("globalThis.WorkerNavigator"));
    // Console factory (BUG-1782): один и тот же текст на странице и в воркере.
    assert!(page.contains(CONSOLE_SHIM));
    assert!(worker.contains(CONSOLE_SHIM));
}

#[cfg(feature = "v8-backend")]
fn make_doc() -> Arc<Mutex<Document>> {
    let mut doc = Document::new();
    let html = doc.create_element(QualName::html("html"));
    let head = doc.create_element(QualName::html("head"));
    let title = doc.create_element(QualName::html("title"));
    let title_text = doc.create_text("Test Page");
    let body = doc.create_element(QualName::html("body"));
    let div = doc.create_element(QualName::html("div"));
    if let NodeData::Element { attrs, .. } = &mut doc.get_mut(div).data {
        attrs.push(lumen_dom::Attribute {
            name: QualName::html("id"),
            value: "main".into(),
        });
    }
    let span = doc.create_element(QualName::html("span"));
    if let NodeData::Element { attrs, .. } = &mut doc.get_mut(span).data {
        attrs.push(lumen_dom::Attribute {
            name: QualName::html("class"),
            value: "highlight".into(),
        });
    }
    let text = doc.create_text("Hello");
    doc.append_child(doc.root(), html);
    doc.append_child(html, head);
    doc.append_child(head, title);
    doc.append_child(title, title_text);
    doc.append_child(html, body);
    doc.append_child(body, div);
    doc.append_child(div, span);
    doc.append_child(span, text);
    Arc::new(Mutex::new(doc))
}

#[cfg(feature = "v8-backend")]
mod v8_trusted_types;

#[cfg(feature = "v8-backend")]
mod v8_native_tostring;

#[cfg(feature = "v8-backend")]
mod v8_wasm_native;

#[cfg(feature = "v8-backend")]
mod v8_worker1_exposed;

#[cfg(feature = "v8-backend")]
mod v8_fullscreen_locks;

#[cfg(feature = "v8-backend")]
mod v8_compat_webkit_aliases;

#[cfg(feature = "v8-backend")]
mod v8_generic_sensor;

#[cfg(feature = "v8-backend")]
mod v8_selector_syntax_error;

#[cfg(feature = "v8-backend")]
mod v8_shadow_parts;

#[cfg(feature = "v8-backend")]
mod v8_css_storage_nav_misc;

#[cfg(feature = "v8-backend")]
mod v8_perf_typedom_node;

#[cfg(feature = "v8-backend")]
mod v8_dragdrop_scroll_pointer;

#[cfg(feature = "v8-backend")]
mod v8_pointer_lock;

#[cfg(feature = "v8-backend")]
mod v8_core;
#[cfg(feature = "v8-backend")]
mod v8_events_cache;

#[cfg(feature = "v8-backend")]
mod v8_inline_event_handlers;

#[cfg(feature = "v8-backend")]
mod v8_event_propagation;

#[cfg(feature = "v8-backend")]
mod v8_ws_sse;

#[cfg(feature = "v8-backend")]
mod v8_websocket_sse;

#[cfg(feature = "v8-backend")]
mod v8_nav_url_storage;

#[cfg(feature = "v8-backend")]
mod v8_perf_observers;

#[cfg(feature = "v8-backend")]
mod v8_dom_observers;

#[cfg(feature = "v8-backend")]
mod v8_childnode_traversal;

#[cfg(feature = "v8-backend")]
mod v8_matchmedia;

#[cfg(feature = "v8-backend")]
mod v8_elem_geometry_scroll;

#[cfg(feature = "v8-backend")]
mod v8_point_hit_test;

#[cfg(feature = "v8-backend")]
mod v8_lazy_image_io;

#[cfg(feature = "v8-backend")]
mod v8_fontface_shadow_custom;

#[cfg(feature = "v8-backend")]
mod v8_window_anim_compress;

#[cfg(feature = "v8-backend")]
mod v8_idb;

#[cfg(feature = "v8-backend")]
mod v8_idb_events;

#[cfg(feature = "v8-backend")]
mod v8_idb_active;

#[cfg(feature = "v8-backend")]
mod v8_idb_listener_errors;

#[cfg(feature = "v8-backend")]
mod v8_idb_idl;

#[cfg(feature = "v8-backend")]
mod v8_idb_exception_order;

#[cfg(feature = "v8-backend")]
mod v8_formdata;

#[cfg(feature = "v8-backend")]
mod v8_selection_range_editing;

#[cfg(feature = "v8-backend")]
mod v8_bug1447_pseudo_computed;

#[cfg(feature = "v8-backend")]
mod v8_bug1464_utf16_offsets;

#[cfg(feature = "v8-backend")]
mod v8_computedstyle;

#[cfg(feature = "v8-backend")]
mod v8_bug387_computed_style_map;

#[cfg(feature = "v8-backend")]
mod v8_bug732_node_and_collections;
#[cfg(feature = "v8-backend")]
mod v8_bug892_document_collections;

#[cfg(feature = "v8-backend")]
mod v8_bug377_base_uri;

#[cfg(feature = "v8-backend")]
mod v8_bug646_payment_request_ctor;

#[cfg(feature = "v8-backend")]
mod v8_webcrypto;

#[cfg(feature = "v8-backend")]
mod v8_url_abort_clone_blob;

#[cfg(feature = "v8-backend")]
mod v8_native_mask;
#[cfg(feature = "v8-backend")]
mod v8_native_registry;

#[cfg(feature = "v8-backend")]
mod v8_page_visibility_beacon;
#[cfg(feature = "v8-backend")]
mod v8_bug568_document_write;
#[cfg(feature = "v8-backend")]
mod v8_event_classes;
#[cfg(feature = "v8-backend")]
mod v8_whatwg_streams;

#[cfg(feature = "v8-backend")]
mod v8_details_dialog_popover;
#[cfg(feature = "v8-backend")]
mod v8_form_constraint_validation;
#[cfg(feature = "v8-backend")]
mod v8_idle_message_clipboard;

#[cfg(feature = "v8-backend")]
mod v8_webworker;

#[cfg(feature = "v8-backend")]
mod v8_cssom_stylesheets;
#[cfg(feature = "v8-backend")]
mod v8_cssom10_tree;
#[cfg(feature = "v8-backend")]
mod v8_bug1506_iterables;
#[cfg(feature = "v8-backend")]
mod v8_bug1553_media_list;
#[cfg(feature = "v8-backend")]
mod v8_bug1554_sheet_state;
#[cfg(feature = "v8-backend")]
mod v8_bug1880_link_register_retry;
#[cfg(feature = "v8-backend")]
mod v8_bug1552_style_float_shorthand;

#[cfg(feature = "v8-backend")]
mod v8_cssom5_constructed_stylesheets;

#[cfg(feature = "v8-backend")]
mod v8_bug493_sync_flush;

#[cfg(feature = "v8-backend")]
mod v8_gap_hlhittest;
#[cfg(feature = "v8-backend")]
mod v8_range_client_rects;

#[cfg(feature = "v8-backend")]
mod v8_bug493_sheet_registry;

#[cfg(feature = "v8-backend")]
mod v8_bug504_scroll_flush;

#[cfg(feature = "v8-backend")]
mod v8_cq_scroll_state_invalidation;

#[cfg(feature = "v8-backend")]
mod v8_bug1238_scoped_collectors;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s58_has_flush;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s76_stand;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s78_released_evict;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s59_style_skip;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s60_shallow_roots;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s68_attr_local_roots;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s70_scope_prune;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s95_pseudo_custom_scope;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s100_text_frags_scope;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s101_stand;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s74_node_index_cache;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s77_scroll_rollup_cache;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s64_sheet_delta;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s94_shell_attr_writes;
#[cfg(feature = "v8-backend")]
mod v8_shell_control_touch;
#[cfg(feature = "v8-backend")]
mod v8_bug1245_inline_restyle;
#[cfg(feature = "v8-backend")]
mod v8_cssom11_pseudo_element;
#[cfg(feature = "v8-backend")]
mod v8_bug1315_grid_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1391_sizing_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1401_contain_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1561_scroll_behavior_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1541_filter_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1402_multicol_cssom;
#[cfg(feature = "v8-backend")]
mod v8_box_decoration_break_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1459_style_important;
#[cfg(feature = "v8-backend")]
mod v8_bug1476_display_canonical;
#[cfg(feature = "v8-backend")]
mod compat_css_alias;
#[cfg(feature = "v8-backend")]
mod overflow_overlay;
#[cfg(feature = "v8-backend")]
mod v8_bug1325_css_text_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1410_font_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1529_inline_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1535_table_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1297_background_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1408_mask_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1408_mask_shorthand;
#[cfg(feature = "v8-backend")]
mod v8_bug1408_clip_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1408_font_shorthand;
#[cfg(feature = "v8-backend")]
mod v8_bug1408_font_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1551_misc_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1316_document_parentnode;
#[cfg(feature = "v8-backend")]
mod v8_gap_rule_cssom;
#[cfg(feature = "v8-backend")]
mod v8_bug1293_motion_overlay;
#[cfg(feature = "v8-backend")]
mod v8_cssanim_model;
#[cfg(feature = "v8-backend")]
mod v8_paint_worklet;
#[cfg(feature = "v8-backend")]
mod v8_bug1437_text_motion;
#[cfg(feature = "v8-backend")]
mod v8_bug1440_fragment_insertion;
#[cfg(feature = "v8-backend")]
mod v8_gap_rule_interp;
#[cfg(feature = "v8-backend")]
mod v8_bug1305_wa_neutral;
#[cfg(feature = "v8-backend")]
mod v8_bug1504_wa_registered;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s61_positioned_skip;
#[cfg(feature = "v8-backend")]
mod v8_bug935_s62_translated_chain;

#[cfg(feature = "v8-backend")]
mod v8_bug935_s55_content_journal;

#[cfg(feature = "v8-backend")]
mod v8_bug975_scroll_request_sync;
#[cfg(feature = "v8-backend")]
mod v8_smooth_scroll;

#[cfg(feature = "v8-backend")]
mod v8_bug599_get_root_node;

#[cfg(feature = "v8-backend")]
mod v8_bug1055_detached_insert;
#[cfg(feature = "v8-backend")]
mod v8_bug894_insert_before_validity;

#[cfg(feature = "v8-backend")]
mod v8_bug630_image_load_events;

#[cfg(feature = "v8-backend")]
mod v8_bug1118_srez2_subtree_img_load;
#[cfg(feature = "v8-backend")]
mod v8_bug1148_srcset_img_load;

#[cfg(feature = "v8-backend")]
mod v8_bug552_document_metadata;

#[cfg(feature = "v8-backend")]
mod v8_bug1121_document_referrer;

#[cfg(feature = "v8-backend")]
mod v8_bug567_title_text;

#[cfg(feature = "v8-backend")]
mod v8_bug1458_hover_mirror;
#[cfg(feature = "v8-backend")]
mod v8_bug560_sync_focus;

#[cfg(feature = "v8-backend")]
mod v8_bug589_window_exotic_object;
#[cfg(feature = "v8-backend")]
mod v8_bug912_event_class_string;

#[cfg(feature = "v8-backend")]
mod v8_bug602_align_reflection;
#[cfg(feature = "v8-backend")]
mod v8_bug1547_li_reflection;

#[cfg(feature = "v8-backend")]
mod v8_bug605_marquee_reflection;

#[cfg(feature = "v8-backend")]
mod v8_bug612_longdesc_reflection;

#[cfg(feature = "v8-backend")]
mod v8_bug606_legacy_noop_apis;

#[cfg(feature = "v8-backend")]
mod v8_bug1057_document_all_dda;

#[cfg(feature = "v8-backend")]
mod v8_bug607_document_color_attrs;

#[cfg(feature = "v8-backend")]
mod v8_bug608_fetch_priority_reflection;

#[cfg(feature = "v8-backend")]
mod v8_bug609_options_length_growth;

#[cfg(feature = "v8-backend")]
mod v8_bug685_lookup_namespace_apis;

#[cfg(feature = "v8-backend")]
mod v8_bug685_default_namespace_resolver;

#[cfg(feature = "v8-backend")]
mod v8_bug619_inert_shadow_host;

#[cfg(feature = "v8-backend")]
mod v8_bug618_inert_reflection;

#[cfg(feature = "v8-backend")]
mod v8_bug877_895_shadow_root_wrapper;

#[cfg(feature = "v8-backend")]
mod v8_bug930_canvas_currentcolor;

#[cfg(feature = "v8-backend")]
mod v8_bug930_canvas_wide_gamut;

#[cfg(feature = "v8-backend")]
mod v8_bug925_img_iframe_loading_enum;

#[cfg(feature = "v8-backend")]
mod v8_gap_typedom_transform;

#[cfg(feature = "v8-backend")]
mod v8_gap_typedom_color;

#[cfg(feature = "v8-backend")]
mod v8_gap_typedom_numeric;

#[cfg(feature = "v8-backend")]
mod v8_gap_useract;

#[cfg(feature = "v8-backend")]
mod v8_gap_p3gcjsdom_wrapper_refcount;

#[cfg(feature = "v8-backend")]
mod v8_bug951_label_focus;
#[cfg(feature = "v8-backend")]
mod v8_ux_selection_api;

#[cfg(feature = "v8-backend")]
mod v8_bug623_window_find;

#[cfg(feature = "v8-backend")]
mod v8_bug624_navigator_interface;

#[cfg(feature = "v8-backend")]
mod v8_bug637_window_interface;

#[cfg(feature = "v8-backend")]
mod v8_bug639_navigation_api;

#[cfg(feature = "v8-backend")]
mod v8_bug626_io_validation;

#[cfg(feature = "v8-backend")]
mod v8_bug627_io_root;

#[cfg(feature = "v8-backend")]
mod v8_bug628_io_take_records;

#[cfg(feature = "v8-backend")]
mod v8_bug1131_io_entry;

#[cfg(feature = "v8-backend")]
mod v8_bug671_selection_interface;

#[cfg(feature = "v8-backend")]
mod v8_bug1687_selection_across_shadow;

#[cfg(feature = "v8-backend")]
mod v8_bug1137_history_interface;
#[cfg(feature = "v8-backend")]
mod v8_vt_api;
#[cfg(feature = "v8-backend")]
mod v8_soft_navigation_s1;

#[cfg(feature = "v8-backend")]
mod v8_bug1138_html_document;

#[cfg(feature = "v8-backend")]
mod v8_bug1139_message_target;

#[cfg(feature = "v8-backend")]
mod v8_bug1143_barprop;

#[cfg(feature = "v8-backend")]
mod v8_bug863_cdata_section;
#[cfg(feature = "v8-backend")]
mod v8_bug1162_xml_create_element;
#[cfg(feature = "v8-backend")]
mod v8_bug1122_iface_protos;
#[cfg(feature = "v8-backend")]
mod v8_bug1130_shadow_root_members;
#[cfg(feature = "v8-backend")]
mod v8_bug1119_document_cookie;

#[cfg(feature = "v8-backend")]
mod v8_gap_uashadowslot;

#[cfg(feature = "v8-backend")]
mod v8_bug1123_event_target_chain;

#[cfg(feature = "v8-backend")]
mod v8_bug688_touch_events;
#[cfg(feature = "v8-backend")]
mod v8_bug1167_ce_wrapper_gc;
#[cfg(feature = "v8-backend")]
mod v8_bug1207_ce_nested_insert;
#[cfg(feature = "v8-backend")]
mod v8_bug1158_raw_text_inner_html;

#[cfg(feature = "v8-backend")]
mod v8_bug689_attr_nodes;

#[cfg(feature = "v8-backend")]
mod v8_bug1424_alpha_opacity_serialization;

#[cfg(feature = "v8-backend")]
mod v8_bug1713_textdecoder_latin1;

#[cfg(feature = "v8-backend")]
mod v8_bug1775_query_encoding;

#[cfg(feature = "v8-backend")]
mod v8_bug1779_element_class_string;

#[cfg(feature = "v8-backend")]
mod v8_xpath_large_dom;
